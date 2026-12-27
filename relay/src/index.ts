import { DurableObject } from "cloudflare:workers";

interface RelayEnv {
  ROOMS: DurableObjectNamespace<Room>;
  RELAY_KEY: string;
}

const MAX_FRAME = 1_000_000;
const MAX_TTL = 90 * 24 * 3600;
const MAX_SLOTS = 64;
const MAX_DEVICES = 16;
const DEVICE = /^[0-9a-f]{16}$/;
const HEX32 = /^[0-9a-f]{64}$/;

const digest = (s: string) => crypto.subtle.digest("SHA-256", new TextEncoder().encode(s));
const sha256hex = async (s: string) =>
  [...new Uint8Array(await digest(s))].map((b) => b.toString(16).padStart(2, "0")).join("");

export default {
  async fetch(req: Request, env: RelayEnv): Promise<Response> {
    const url = new URL(req.url);
    if (url.pathname === "/health") return new Response("ok");

    const m = url.pathname.match(/^\/v1\/rooms\/([0-9a-f]{32})\/ws$/);
    if (!m) return new Response("not found", { status: 404 });
    if (req.headers.get("Upgrade")?.toLowerCase() !== "websocket")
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

  constructor(ctx: DurableObjectState, env: RelayEnv) {
    super(ctx, env);
    // Answered without waking the room, so checking a connection costs nothing.
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  /** Nothing is stored for rooms that were never created. */
  private exists(): boolean {
    return this.sql.exec("SELECT 1 FROM sqlite_master WHERE name = 'devices'").toArray().length > 0;
  }

  private create(): void {
    this.sql.exec(`
      CREATE TABLE devices (id TEXT PRIMARY KEY, token TEXT NOT NULL, approved INTEGER NOT NULL);
      CREATE TABLE invite (hash TEXT NOT NULL, expires INTEGER NOT NULL);
      CREATE TABLE slots (
        seq INTEGER PRIMARY KEY AUTOINCREMENT, slot TEXT UNIQUE NOT NULL, id TEXT NOT NULL,
        sender TEXT NOT NULL, body TEXT NOT NULL, keys TEXT NOT NULL, expires INTEGER NOT NULL);
    `);
  }

  private device(id: string): { token: string; approved: number } | undefined {
    return this.sql.exec("SELECT token, approved FROM devices WHERE id = ?", id).toArray()[0] as any;
  }

  async fetch(req: Request): Promise<Response> {
    const denied = () => new Response("unknown device", { status: 401 });
    const token = req.headers.get("Authorization")?.replace(/^Bearer /, "") ?? "";
    if (!HEX32.test(token)) return denied();
    const hash = await sha256hex(token);
    const invite = await sha256hex(req.headers.get("X-Invite") ?? "");
    const id = new URL(req.url).searchParams.get("device")!;

    // No awaits from here on, so two requests cannot interleave.
    if (!this.exists()) {
      if (!req.headers.has("X-Relay-Key")) return denied();
      this.create();
      this.sql.exec("INSERT INTO devices VALUES (?, ?, 1)", id, hash);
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
      this.sql.exec("INSERT INTO devices VALUES (?, ?, 0)", id, hash);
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
      ? await this.handle(f, from, !!me.approved) : "bad_id";
    ws.send(JSON.stringify(code ? { t: "err", id: f?.id, code } : { t: "ack", id: f.id }));
  }

  /** Returns an error code, or nothing on success. */
  private async handle(f: any, from: string, approved: boolean): Promise<string | undefined> {
    if (!approved && (f.t !== "msg" || f.slot !== undefined)) return "not_approved";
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
        this.sql.exec("UPDATE devices SET approved = 1 WHERE id = ?", String(f.device));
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
    await this.scheduleCleanup();
  }

  private async scheduleCleanup(): Promise<void> {
    const next = this.sql.exec("SELECT min(expires) AS e FROM slots").one().e;
    if (next !== null) await this.ctx.storage.setAlarm(next as number);
  }
}
