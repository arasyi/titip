import { DurableObject } from "cloudflare:workers";

interface RelayEnv {
  ROOMS: DurableObjectNamespace<Room>;
  RELAY_KEY: string;
}

const MAX_FRAME = 1_000_000;
const MAX_TTL = 90 * 24 * 3600;
const MAX_SLOTS = 64;
const MAX_DEVICES = 16;
// Files: SQLite rows hold at most 2 MB, and the free plan stores 5 GB in total.
const CHUNK = 1024 * 1024;
const SEAL = 28; // nonce and tag around every encrypted chunk
const MAX_FILE = 200 * CHUNK;
const MAX_STORED = 1024 * CHUNK;
const FILE_TTL = 24 * 3600 * 1000;
const HOLD = 8000; // phones give up on an answer that takes 10 seconds to begin
const STALLED = 180_000; // a sender has usually given up long before
const DEVICE = /^[0-9a-f]{16}$/;
const HEX32 = /^[0-9a-f]{64}$/;

const digest = (s: string) => crypto.subtle.digest("SHA-256", new TextEncoder().encode(s));
const sha256hex = async (s: string) =>
  [...new Uint8Array(await digest(s))].map((b) => b.toString(16).padStart(2, "0")).join("");

export default {
  async fetch(req: Request, env: RelayEnv): Promise<Response> {
    const url = new URL(req.url);
    if (url.pathname === "/health") return new Response("ok");

    const m = url.pathname.match(
      /^\/v1\/rooms\/([0-9a-f]{32})\/(ws|files\/[0-9a-f]{32}(\/\d{1,4})?)$/);
    if (!m) return new Response("not found", { status: 404 });
    if (m[2] === "ws" && req.headers.get("Upgrade")?.toLowerCase() !== "websocket")
      return new Response("expected websocket", { status: 426 });
    if (!DEVICE.test(url.searchParams.get("device") ?? ""))
      return new Response("bad device id", { status: 400 });
    // Only the holder of the relay key can create rooms. The room trusts this header's presence.
    const key = req.headers.get("X-Relay-Key");
    if (key !== null &&
        (!env.RELAY_KEY || !crypto.subtle.timingSafeEqual(await digest(key), await digest(env.RELAY_KEY))))
      return new Response("bad relay key", { status: 401 });

    return env.ROOMS.get(env.ROOMS.idFromName(m[1])).fetch(req);
  },
} satisfies ExportedHandler<RelayEnv>;

export class Room extends DurableObject<RelayEnv> {
  private sql = this.ctx.storage.sql;
  // About files that are fetched while they are still being uploaded. Not stored, so it can be lost at any time.
  private active = new Map<string, number>(); // when something last arrived
  private taken = new Set<string>(); // confirmed by all recipients before the upload ended
  private waiters = new Map<string, Set<() => void>>();

  constructor(ctx: DurableObjectState, env: RelayEnv) {
    super(ctx, env);
    // Answered without waking the room, so checking a connection costs nothing.
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
    if (this.exists()) {
      this.createFileTables(); // rooms made before files existed
      if (!this.sql.exec("PRAGMA table_info(devices)").toArray().some((c) => c.name === "guest"))
        this.sql.exec("ALTER TABLE devices ADD COLUMN guest INTEGER NOT NULL DEFAULT 0");
    }
  }

  private createFileTables(): void {
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS files (id TEXT PRIMARY KEY, sender TEXT NOT NULL,
        size INTEGER NOT NULL, waiting TEXT NOT NULL, expires INTEGER NOT NULL);
      CREATE TABLE IF NOT EXISTS chunks (file TEXT NOT NULL, n INTEGER NOT NULL,
        data BLOB NOT NULL, PRIMARY KEY (file, n)) WITHOUT ROWID;
    `);
  }

  /** Nothing is stored for rooms that were never created. */
  private exists(): boolean {
    return this.sql.exec("SELECT 1 FROM sqlite_master WHERE name = 'devices'").toArray().length > 0;
  }

  private create(): void {
    this.sql.exec(`
      CREATE TABLE devices (id TEXT PRIMARY KEY, token TEXT NOT NULL, approved INTEGER NOT NULL,
        guest INTEGER NOT NULL DEFAULT 0);
      CREATE TABLE invite (hash TEXT NOT NULL, expires INTEGER NOT NULL);
      CREATE TABLE slots (
        seq INTEGER PRIMARY KEY AUTOINCREMENT, slot TEXT UNIQUE NOT NULL, id TEXT NOT NULL,
        sender TEXT NOT NULL, body TEXT NOT NULL, keys TEXT NOT NULL, expires INTEGER NOT NULL);
    `);
    this.createFileTables();
  }

  private device(id: string): { token: string; approved: number; guest: number } | undefined {
    return this.sql.exec("SELECT token, approved, guest FROM devices WHERE id = ?", id).toArray()[0] as any;
  }

  async fetch(req: Request): Promise<Response> {
    const denied = () => new Response("unknown device", { status: 401 });
    const token = req.headers.get("Authorization")?.replace(/^Bearer /, "") ?? "";
    if (!HEX32.test(token)) return denied();
    const hash = await sha256hex(token);
    const invite = await sha256hex(req.headers.get("X-Invite") ?? "");
    const url = new URL(req.url);
    const id = url.searchParams.get("device")!;
    const [file, chunk] = url.pathname.split("/").slice(5);
    if (file) {
      const me = this.exists() ? this.device(id) : undefined;
      if (me?.token !== hash || !me.approved) return denied();
      return this.file(req, id, file, chunk);
    }

    // No awaits from here on, so two requests cannot interleave.
    if (!this.exists()) {
      if (!req.headers.has("X-Relay-Key")) return denied();
      this.create();
      this.sql.exec("INSERT INTO devices (id, token, approved) VALUES (?, ?, 1)", id, hash);
    }
    const known = this.device(id);
    if (known) {
      if (known.token !== hash) return denied();
    } else {
      const ok = this.sql.exec(
        "SELECT 1 FROM invite WHERE hash = ? AND expires > ?", invite, Date.now()).toArray().length;
      const n = this.sql.exec("SELECT count(*) AS n FROM devices").one().n as number;
      if (!ok || n >= MAX_DEVICES) return denied();
      this.sql.exec("DELETE FROM invite");
      this.sql.exec("INSERT INTO devices (id, token, approved) VALUES (?, ?, 0)", id, hash);
    }

    for (const old of this.ctx.getWebSockets(id)) old.close(4000, "replaced");
    const { 0: client, 1: server } = new WebSocketPair();
    this.ctx.acceptWebSocket(server, [id]);
    const stored = this.sql.exec(
      "SELECT id, sender, body, keys FROM slots WHERE sender != ? AND expires > ? ORDER BY seq",
      id, Date.now());
    for (const r of stored) {
      const key = JSON.parse(r.keys as string)[id];
      if (key) server.send(JSON.stringify({ t: "msg", id: r.id, from: r.sender, body: r.body, key }));
    }
    return new Response(null, { status: 101, webSocket: client });
  }

  /** Encrypted file chunks, kept until every recipient has fetched them or a day has passed. */
  private async file(req: Request, me: string, id: string, chunk?: string): Promise<Response> {
    const fail = (status: number, why: string) => new Response(why, { status });
    const find = () => this.sql.exec("SELECT sender, size, waiting FROM files WHERE id = ? AND expires > ?",
      id, Date.now()).toArray()[0] as { sender: string; size: number; waiting: string } | undefined;

    if (req.method === "POST" && !chunk) {
      const f = await req.json().catch(() => null) as any;
      const to = Array.isArray(f?.to) ? [...new Set(f.to)].filter((d) => d !== me) : [];
      if (!to.length || !to.every((d) => typeof d === "string" && this.device(d)?.approved))
        return fail(400, "unknown recipient");
      if (!Number.isSafeInteger(f.size) || f.size < 0) return fail(400, "bad size");
      if (f.size > MAX_FILE) return fail(413, "file too large");
      if (find()) return fail(409, "exists");
      const used = this.sql.exec("SELECT coalesce(sum(size), 0) AS n FROM files").one().n as number;
      if (used + f.size > MAX_STORED) return fail(507, "too many files are waiting");
      this.sql.exec("INSERT INTO files VALUES (?, ?, ?, ?, ?)",
        id, me, f.size, JSON.stringify(to), Date.now() + FILE_TTL);
      await this.scheduleCleanup();
      this.active.set(id, Date.now());
      // Tells the sender that the recipients may already hear about the file.
      return new Response("early", { status: 201 });
    }

    const f = find();
    if (!f && req.method === "DELETE" && !chunk) {
      // The file went directly from device to device, and only its announcement is here.
      this.forgetSlot(id, me);
      return new Response(null, { status: 204 });
    }
    const waiting: string[] = f ? JSON.parse(f.waiting) : [];
    if (!f && req.method === "PUT" && this.taken.has(id)) return fail(410, "every recipient has it");
    if (!f || (f.sender !== me && !waiting.includes(me))) return fail(404, "no such file");

    if (req.method === "DELETE" && !chunk) {
      if (f.sender === me) this.dropFile(id);
      else this.fileDone(id, waiting, me);
      return new Response(null, { status: 204 });
    }
    if (!chunk) return fail(405, "bad method");
    const n = Number(chunk);
    if (req.method === "PUT") {
      if (f.sender !== me) return fail(403, "not the sender");
      this.active.set(id, Date.now());
      const data = await req.arrayBuffer();
      if (n >= Math.max(1, Math.ceil(f.size / CHUNK)) || data.byteLength > CHUNK + SEAL)
        return fail(413, "bad chunk");
      if (!find()) // removed while the body arrived
        return this.taken.has(id) ? fail(410, "every recipient has it") : fail(404, "no such file");
      this.sql.exec("INSERT OR REPLACE INTO chunks VALUES (?, ?, ?)", id, n, data);
      this.active.set(id, Date.now());
      this.wake(id);
      return new Response(null, { status: 204 });
    }
    if (req.method === "GET") {
      if (n >= Math.max(1, Math.ceil(f.size / CHUNK))) return fail(404, "no such chunk");
      const until = Date.now() + HOLD;
      while (true) {
        const row = this.sql.exec("SELECT data FROM chunks WHERE file = ? AND n = ?", id, n).toArray()[0];
        if (row) return new Response(row.data as ArrayBuffer);
        if (!find()) return fail(404, "no such file");
        // Without a memory of it, the sender has probably been away for long already.
        if (!this.active.has(id)) this.active.set(id, Date.now() - STALLED + 30_000);
        if (Date.now() - this.active.get(id)! > STALLED) {
          this.dropFile(id);
          return fail(404, "no such file");
        }
        if (Date.now() >= until) return fail(503, "not here yet");
        await this.arrival(id, until - Date.now());
      }
    }
    return fail(405, "bad method");
  }

  private static fileSlot = (id: string) => "file-" + id.slice(0, 27);

  private fileDone(id: string, waiting: string[], device: string): void {
    const left = waiting.filter((d) => d !== device);
    if (!left.length) {
      this.taken.add(id);
      if (this.taken.size > 100) this.taken.delete(this.taken.values().next().value!);
      return this.dropFile(id);
    }
    this.sql.exec("UPDATE files SET waiting = ? WHERE id = ?", JSON.stringify(left), id);
    this.forgetSlot(id, device);
  }

  /** Does not announce a file to this device again. */
  private forgetSlot(id: string, device: string): void {
    const slot = Room.fileSlot(id);
    this.sql.exec("UPDATE slots SET keys = json_remove(keys, ?) WHERE slot = ?", `$."${device}"`, slot);
    this.sql.exec("DELETE FROM slots WHERE slot = ? AND keys = '{}'", slot);
  }

  /** Waits until a chunk of a file arrives or the file is removed, but not longer than [ms]. */
  private arrival(id: string, ms: number): Promise<void> {
    return new Promise((done) => {
      const all = this.waiters.get(id) ?? new Set();
      this.waiters.set(id, all);
      const timer = setTimeout(() => { all.delete(go); done(); }, ms);
      const go = () => { clearTimeout(timer); done(); };
      all.add(go);
    });
  }

  private wake(id: string): void {
    const all = this.waiters.get(id);
    this.waiters.delete(id);
    all?.forEach((go) => go());
  }

  private dropFile(id: string): void {
    this.active.delete(id);
    this.sql.exec("DELETE FROM files WHERE id = ?", id);
    this.sql.exec("DELETE FROM chunks WHERE file = ?", id);
    this.sql.exec("DELETE FROM slots WHERE slot = ?", Room.fileSlot(id));
    this.wake(id);
  }

  async webSocketMessage(ws: WebSocket, data: string | ArrayBuffer): Promise<void> {
    if (typeof data !== "string") return ws.close(1003, "text only");
    if (data.length > MAX_FRAME) return ws.close(1009, "too large");
    let f: any;
    try { f = JSON.parse(data); } catch { return ws.close(1007, "bad json"); }
    const from = this.ctx.getTags(ws)[0];
    // A removed device may still have frames on the way.
    const me = this.device(from);
    if (!me) return ws.close(4001, "removed");

    const code = typeof f?.id === "string" && /^[0-9a-f]{32}$/.test(f.id)
      ? await this.handle(f, from, !!me.approved, !!me.guest) : "bad_id";
    try { // a device that removed itself is already disconnected
      ws.send(JSON.stringify(code ? { t: "err", id: f?.id, code } : { t: "ack", id: f.id }));
    } catch { }
  }

  /** Returns an error code, or nothing on success. */
  private async handle(f: any, from: string, approved: boolean, guest: boolean): Promise<string | undefined> {
    if (!approved && (f.t !== "msg" || f.slot !== undefined)) return "not_approved";
    // Somebody else's device takes part, but does not decide who else does.
    if (guest && f.t !== "msg" && !(f.t === "remove" && f.device === from)) return "guest";
    const now = Date.now();
    const ttl = Math.min(Math.max(Number(f.ttl) || 0, 1), MAX_TTL) * 1000;
    switch (f.t) {
      case "msg": {
        if (typeof f.body !== "string") return "bad_body";
        const keys = f.keys;
        if (typeof keys !== "object" || !keys || !Object.entries(keys)
          .every(([d, k]) => DEVICE.test(d) && typeof k === "string" && k.length <= 200))
          return "bad_keys";
        if (f.slot !== undefined) {
          if (typeof f.slot !== "string" || !/^[a-z0-9_-]{1,32}$/.test(f.slot)) return "bad_slot";
          if (guest) {
            if (f.slot === "clip") f.slot += "-" + from; // all other devices share one
            else if (this.sql.exec("SELECT 1 FROM slots WHERE slot = ? AND sender != ?", f.slot, from).toArray().length)
              return "slot_taken";
          }
          this.sql.exec("DELETE FROM slots WHERE expires <= ? OR slot = ?", now, f.slot);
          if ((this.sql.exec("SELECT count(*) AS n FROM slots").one().n as number) >= MAX_SLOTS)
            return "too_many_slots";
          this.sql.exec(
            "INSERT INTO slots (slot, id, sender, body, keys, expires) VALUES (?, ?, ?, ?, ?, ?)",
            f.slot, f.id, from, f.body, JSON.stringify(keys), now + ttl);
          await this.scheduleCleanup();
        }
        for (const [to, key] of Object.entries(keys)) {
          if (to === from) continue;
          const out = JSON.stringify({ t: "msg", id: f.id, from, body: f.body, key });
          for (const peer of this.ctx.getWebSockets(to))
            try { peer.send(out); } catch { /* closing; stored messages are replayed */ }
        }
        return;
      }
      case "invite":
        if (typeof f.hash !== "string" || !HEX32.test(f.hash)) return "bad_hash";
        for (const d of this.sql.exec("SELECT id FROM devices WHERE approved = 0").toArray())
          this.forget(d.id as string);
        this.sql.exec("DELETE FROM invite");
        this.sql.exec("INSERT INTO invite VALUES (?, ?)", f.hash, now + ttl);
        return;
      case "approve":
        // Also changes later whether it is a guest.
        this.sql.exec("UPDATE devices SET approved = 1, guest = ? WHERE id = ?", f.guest ? 1 : 0, String(f.device));
        if (f.guest) this.sql.exec("DELETE FROM slots WHERE slot = ?", "roster-" + String(f.device));
        // A text that still waits for it must not arrive after the clipboard was turned off.
        if (f.clip === false && DEVICE.test(f.device)) {
          this.sql.exec("DELETE FROM slots WHERE slot LIKE 'clip%' AND sender = ?", f.device);
          this.sql.exec("UPDATE slots SET keys = json_remove(keys, ?) WHERE slot LIKE 'clip%'", `$."${f.device}"`);
        }
        return;
      case "remove":
        if (typeof f.device !== "string" || !DEVICE.test(f.device)) return "bad_device";
        this.forget(f.device);
        return;
      default:
        return "bad_type";
    }
  }

  private forget(id: string): void {
    this.sql.exec("DELETE FROM devices WHERE id = ?", id);
    this.sql.exec("DELETE FROM slots WHERE sender = ?", id);
    for (const f of this.sql.exec("SELECT id, sender, waiting FROM files").toArray()) {
      const waiting = JSON.parse(f.waiting as string) as string[];
      if (f.sender === id) this.dropFile(f.id as string);
      else if (waiting.includes(id)) this.fileDone(f.id as string, waiting, id);
    }
    for (const s of this.ctx.getWebSockets(id)) s.close(4001, "removed");
  }

  async webSocketClose(ws: WebSocket, code: number): Promise<void> {
    try { ws.close(code === 1005 || code === 1006 ? 1000 : code); } catch { /* already closed */ }
  }

  /** Deletes stored content on time even if nobody connects again. */
  async alarm(): Promise<void> {
    // Rooms from protocol version 1 have no device table and are no longer reachable.
    if (!this.exists()) return this.ctx.storage.deleteAll();
    this.sql.exec("DELETE FROM slots WHERE expires <= ?", Date.now());
    for (const f of this.sql.exec("SELECT id FROM files WHERE expires <= ?", Date.now()).toArray())
      this.dropFile(f.id as string);
    await this.scheduleCleanup();
  }

  private async scheduleCleanup(): Promise<void> {
    const next = this.sql.exec(
      "SELECT min(expires) AS e FROM (SELECT expires FROM slots UNION ALL SELECT expires FROM files)").one().e;
    if (next !== null) await this.ctx.storage.setAlarm(next as number);
  }
}
