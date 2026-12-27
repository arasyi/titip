import { DurableObject } from "cloudflare:workers";

interface RelayEnv {
  ROOMS: DurableObjectNamespace<Room>;
  RELAY_KEY: string;
}

const MAX_FRAME = 1_000_000;
const MAX_TTL = 24 * 3600;
const MAX_SLOTS = 32;

async function sha256(s: string): Promise<ArrayBuffer> {
  return crypto.subtle.digest("SHA-256", new TextEncoder().encode(s));
}

async function safeEqual(a: string, b: string): Promise<boolean> {
  return crypto.subtle.timingSafeEqual(await sha256(a), await sha256(b));
}

export default {
  async fetch(req: Request, env: RelayEnv): Promise<Response> {
    const url = new URL(req.url);
    if (url.pathname === "/health") return new Response("ok");

    const m = url.pathname.match(/^\/v1\/rooms\/([0-9a-f]{32})\/ws$/);
    if (!m) return new Response("not found", { status: 404 });
    if (req.headers.get("Upgrade")?.toLowerCase() !== "websocket")
      return new Response("expected websocket", { status: 426 });
    // Checked before touching the room, so strangers cannot create rooms.
    if (!env.RELAY_KEY || !(await safeEqual(req.headers.get("X-Relay-Key") ?? "", env.RELAY_KEY)))
      return new Response("bad relay key", { status: 401 });
    if (!/^[0-9a-f]{16}$/.test(url.searchParams.get("device") ?? ""))
      return new Response("bad device id", { status: 400 });

    return env.ROOMS.get(env.ROOMS.idFromName(m[1])).fetch(req);
  },
} satisfies ExportedHandler<RelayEnv>;

export class Room extends DurableObject<RelayEnv> {
  constructor(ctx: DurableObjectState, env: RelayEnv) {
    super(ctx, env);
    ctx.storage.sql.exec(`
      CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS slots (
        slot TEXT PRIMARY KEY, id TEXT NOT NULL, sender TEXT NOT NULL,
        body TEXT NOT NULL, expires INTEGER NOT NULL);
    `);
  }

  async fetch(req: Request): Promise<Response> {
    const token = req.headers.get("Authorization")?.replace(/^Bearer /, "") ?? "";
    if (!/^[0-9a-f]{64}$/.test(token)) return new Response("bad token", { status: 401 });
    const hash = [...new Uint8Array(await sha256(token))]
      .map((b) => b.toString(16).padStart(2, "0")).join("");
    const sql = this.ctx.storage.sql;
    sql.exec("INSERT OR IGNORE INTO meta VALUES ('token', ?)", hash);
    if (sql.exec("SELECT v FROM meta WHERE k = 'token'").one().v !== hash)
      return new Response("bad token", { status: 401 });

    const device = new URL(req.url).searchParams.get("device")!;
    for (const old of this.ctx.getWebSockets(device)) old.close(4000, "replaced");

    const { 0: client, 1: server } = new WebSocketPair();
    this.ctx.acceptWebSocket(server, [device]);

    const stored = sql.exec(
      "SELECT id, sender, body FROM slots WHERE sender != ? AND expires > ?", device, Date.now());
    for (const r of stored)
      server.send(JSON.stringify({ t: "msg", id: r.id, from: r.sender, body: r.body }));
    return new Response(null, { status: 101, webSocket: client });
  }

  async webSocketMessage(ws: WebSocket, data: string | ArrayBuffer): Promise<void> {
    if (typeof data !== "string") return ws.close(1003, "text only");
    if (data.length > MAX_FRAME) return ws.close(1009, "too large");
    let f: any;
    try { f = JSON.parse(data); } catch { return ws.close(1007, "bad json"); }
    if (f?.t !== "msg") return;

    const err = (code: string) => ws.send(JSON.stringify({ t: "err", id: f.id, code }));
    if (typeof f.id !== "string" || !/^[0-9a-f]{32}$/.test(f.id)) return err("bad_id");
    if (typeof f.body !== "string") return err("bad_body");

    const from = this.ctx.getTags(ws)[0];
    if (f.slot !== undefined) {
      if (typeof f.slot !== "string" || !/^[a-z0-9_-]{1,32}$/.test(f.slot)) return err("bad_slot");
      const ttl = Math.min(Math.max(Number(f.ttl) || 0, 1), MAX_TTL);
      const now = Date.now();
      const sql = this.ctx.storage.sql;
      sql.exec("DELETE FROM slots WHERE expires <= ?", now);
      const full = sql.exec("SELECT count(*) AS n FROM slots WHERE slot != ?", f.slot).one().n as number;
      if (full >= MAX_SLOTS) return err("too_many_slots");
      sql.exec("INSERT OR REPLACE INTO slots VALUES (?, ?, ?, ?, ?)",
        f.slot, f.id, from, f.body, now + ttl * 1000);
      // Delete stored content on time even if nobody connects again.
      await this.scheduleCleanup();
    }

    const out = JSON.stringify({ t: "msg", id: f.id, from, body: f.body });
    for (const peer of this.ctx.getWebSockets()) {
      if (peer === ws || this.ctx.getTags(peer)[0] === from) continue;
      try { peer.send(out); } catch { /* closing; stored slots are replayed on reconnect */ }
    }
    ws.send(JSON.stringify({ t: "ack", id: f.id }));
  }

  async webSocketClose(ws: WebSocket, code: number): Promise<void> {
    try { ws.close(code === 1005 || code === 1006 ? 1000 : code); } catch { /* already closed */ }
  }

  async alarm(): Promise<void> {
    this.ctx.storage.sql.exec("DELETE FROM slots WHERE expires <= ?", Date.now());
    await this.scheduleCleanup();
  }

  private async scheduleCleanup(): Promise<void> {
    const next = this.ctx.storage.sql.exec("SELECT min(expires) AS e FROM slots").one().e;
    if (next !== null) await this.ctx.storage.setAlarm(next as number);
  }
}
