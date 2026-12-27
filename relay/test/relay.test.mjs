// Runs the real Worker locally under wrangler dev.
import { describe, test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import WebSocket from "ws";

const PORT = 8791, KEY = "test-key";
const hex = (n) => randomBytes(n).toString("hex");
const state = mkdtempSync(join(tmpdir(), "titip-relay-"));
let proc;

before(async () => {
  proc = spawn("npx", ["wrangler", "dev", "--port", PORT, "--var", `RELAY_KEY:${KEY}`,
    "--persist-to", state], { stdio: "ignore", detached: true });
  for (let i = 0; i < 120; i++) {
    try { if ((await fetch(`http://127.0.0.1:${PORT}/health`)).ok) return; } catch {}
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error("relay did not start");
});
after(() => { process.kill(-proc.pid); rmSync(state, { recursive: true, force: true }); });

function connect(room, token, device = hex(8), key = KEY) {
  const ws = new WebSocket(`ws://127.0.0.1:${PORT}/v1/rooms/${room}/ws?device=${device}`,
    { closeTimeout: 200, headers: { "X-Relay-Key": key, Authorization: `Bearer ${token}` } });
  const inbox = [], waiters = [];
  ws.on("message", (d) => {
    const m = JSON.parse(d); const w = waiters.shift(); w ? w(m) : inbox.push(m);
  });
  const next = (ms = 3000) => inbox.length ? Promise.resolve(inbox.shift())
    : new Promise((res, rej) => {
        const w = (m) => { clearTimeout(t); res(m); };
        const t = setTimeout(() => { waiters.splice(waiters.indexOf(w), 1); rej(new Error("timeout")); }, ms);
        waiters.push(w);
      });
  return new Promise((res, rej) => {
    ws.on("open", () => res({ ws, next, device, send: (o) => ws.send(JSON.stringify(o)) }));
    ws.on("unexpected-response", (_, r) => rej(new Error(String(r.statusCode))));
    ws.on("error", rej);
  });
}

// Every test uses its own room, so they can run side by side.
describe("relay", { concurrency: true }, () => {
test("rejects a wrong relay key and a wrong room token", async () => {
  const room = hex(16), token = hex(32);
  await assert.rejects(connect(room, token, undefined, "nope"), /401/);
  const a = await connect(room, token);
  await assert.rejects(connect(room, hex(32)), /401/);
  a.ws.close();
});

test("forwards to peers, acks the sender, does not echo", async () => {
  const room = hex(16), token = hex(32), id = hex(16);
  const a = await connect(room, token), b = await connect(room, token);
  a.send({ t: "msg", id, body: "x" });
  assert.deepEqual(await b.next(), { t: "msg", id, from: a.device, body: "x" });
  assert.deepEqual(await a.next(), { t: "ack", id });
  await assert.rejects(a.next(300), /timeout/);
  a.ws.close(); b.ws.close();
});

test("replays only the newest stored message to a device that was offline", async () => {
  const room = hex(16), token = hex(32), id = hex(16);
  const a = await connect(room, token);
  a.send({ t: "msg", id: hex(16), slot: "clip", ttl: 60, body: "old" }); await a.next();
  a.send({ t: "msg", id, slot: "clip", ttl: 60, body: "new" }); await a.next();
  a.send({ t: "msg", id: hex(16), body: "not stored" }); await a.next();
  const b = await connect(room, token);
  assert.equal((await b.next()).body, "new");
  await assert.rejects(b.next(300), /timeout/);
  a.ws.close(); b.ws.close();
});

test("expired messages are not replayed", async () => {
  const room = hex(16), token = hex(32);
  const a = await connect(room, token);
  a.send({ t: "msg", id: hex(16), slot: "clip", ttl: 1, body: "x" }); await a.next();
  await new Promise((r) => setTimeout(r, 1300));
  const b = await connect(room, token);
  await assert.rejects(b.next(300), /timeout/);
  a.ws.close(); b.ws.close();
});

test("a reconnect replaces the old connection; protocol pings are answered", async () => {
  const room = hex(16), token = hex(32), device = hex(8);
  const a = await connect(room, token, device);
  const closed = new Promise((r) => a.ws.on("close", r));
  const a2 = await connect(room, token, device);
  assert.equal(await closed, 4000);
  await new Promise((r) => { a2.ws.on("pong", r); a2.ws.ping(); });
  a2.ws.close();
});
});
