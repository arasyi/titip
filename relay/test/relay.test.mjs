// Runs the real Worker locally under wrangler dev.
import { describe, test, before, after } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import WebSocket from "ws";

const PORT = 8791, KEY = "test-key";
const hex = (n) => randomBytes(n).toString("hex");
const state = mkdtempSync(join(tmpdir(), "titip-relay-"));
let proc;
const open = [];

before(async () => {
  proc = spawn("npx", ["wrangler", "dev", "--port", PORT, "--var", `RELAY_KEY:${KEY}`,
    "--persist-to", state], { stdio: "ignore", detached: true });
  for (let i = 0; i < 120; i++) {
    try { if ((await fetch(`http://127.0.0.1:${PORT}/health`)).ok) return; } catch {}
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error("relay did not start");
});
after(() => { for (const w of open) w.terminate(); process.kill(-proc.pid); rmSync(state, { recursive: true, force: true }); });

const sha = (t) => createHash("sha256").update(t).digest("hex");

function connect(room, { device = hex(8), token = hex(32), key, invite } = {}) {
  const headers = { Authorization: `Bearer ${token}` };
  if (key) headers["X-Relay-Key"] = key;
  if (invite) headers["X-Invite"] = invite;
  const ws = new WebSocket(`ws://127.0.0.1:${PORT}/v1/rooms/${room}/ws?device=${device}`,
    { closeTimeout: 200, headers });
  open.push(ws);
  const inbox = [], waiters = [];
  ws.on("message", (d) => {
    const m = d == "pong" ? "pong" : JSON.parse(d); const w = waiters.shift(); w ? w(m) : inbox.push(m);
  });
  const next = (ms = 3000) => inbox.length ? Promise.resolve(inbox.shift())
    : new Promise((res, rej) => {
        const w = (m) => { clearTimeout(t); res(m); };
        const t = setTimeout(() => { waiters.splice(waiters.indexOf(w), 1); rej(new Error("timeout")); }, ms);
        waiters.push(w);
      });
  return new Promise((res, rej) => {
    ws.on("open", () => res({ ws, next, device, token,
      closed: new Promise((r) => ws.on("close", r)),
      // Sends a frame and waits for the answer to it.
      ask: async (o) => { const id = o.id ?? hex(16); ws.send(JSON.stringify({ id, ...o }));
        const a = await next(); assert.equal(a.id, id); return a.code ?? a.t; } }));
    ws.on("unexpected-response", (_, r) => rej(new Error(String(r.statusCode))));
    ws.on("error", rej);
  });
}

/** A room with its creator and one approved member. */
async function pair() {
  const room = hex(16), a = await connect(room, { key: KEY });
  const b = await add(room, a);
  return { room, a, b };
}
async function add(room, a) {
  const invite = hex(32);
  assert.equal(await a.ask({ t: "invite", hash: sha(invite), ttl: 60 }), "ack");
  const b = await connect(room, { invite });
  assert.equal(await a.ask({ t: "approve", device: b.device }), "ack");
  return b;
}
const http = (room, c, method, path, body) =>
  fetch(`http://127.0.0.1:${PORT}/v1/rooms/${room}/files/${path}?device=${c.device}`,
    { method, body, headers: { Authorization: `Bearer ${c.token}` } });
const quiet = (c) => assert.rejects(c.next(300), /timeout/);

// Every test uses its own room, so they can run side by side.
describe("relay", { concurrency: true }, () => {
test("only the relay key creates rooms; only known devices connect", async () => {
  const room = hex(16);
  await assert.rejects(connect(room), /401/);
  await assert.rejects(connect(room, { key: "nope" }), /401/);
  const a = await connect(room, { key: KEY });
  await assert.rejects(connect(room), /401/);
  await assert.rejects(connect(room, { key: KEY }), /401/);
  await assert.rejects(connect(room, { device: a.device }), /401/);
  await connect(room, { device: a.device, token: a.token });
});

test("an invite works once, and expires", async () => {
  const room = hex(16), a = await connect(room, { key: KEY }), invite = hex(32);
  await a.ask({ t: "invite", hash: sha(invite), ttl: 60 });
  await assert.rejects(connect(room, { invite: hex(32) }), /401/);
  const b = await connect(room, { invite });
  await assert.rejects(connect(room, { invite }), /401/);
  // The same device may retry if it missed the first answer.
  await connect(room, { invite, device: b.device, token: b.token });
  await a.ask({ t: "invite", hash: sha(invite), ttl: 1 });
  await new Promise((r) => setTimeout(r, 1200));
  await assert.rejects(connect(room, { invite }), /401/);
});

test("an unapproved device cannot store, invite, approve or remove", async () => {
  const room = hex(16), a = await connect(room, { key: KEY }), invite = hex(32);
  await a.ask({ t: "invite", hash: sha(invite), ttl: 60 });
  const b = await connect(room, { invite });
  for (const f of [{ t: "msg", slot: "clip", ttl: 9, body: "x", keys: {} }, { t: "approve", device: b.device },
    { t: "invite", hash: sha("x"), ttl: 9 }, { t: "remove", device: a.device }])
    assert.equal(await b.ask(f), "not_approved");
  assert.equal(await b.ask({ t: "msg", body: "hi", keys: { [a.device]: "join" } }), "ack");
  assert.equal((await a.next()).key, "join");
  // A new invite forgets it.
  await a.ask({ t: "invite", hash: sha(hex(32)), ttl: 60 });
  assert.equal(await b.closed, 4001);
});

test("delivers only to the addressed devices, each with its own key", async () => {
  const { room, a, b } = await pair(), c = await add(room, a);
  const id = hex(16);
  assert.equal(await a.ask({ t: "msg", id, body: "x", keys: { [b.device]: "kb" } }), "ack");
  assert.deepEqual(await b.next(), { t: "msg", id, from: a.device, body: "x", key: "kb" });
  await Promise.all([quiet(a), quiet(b), quiet(c)]);
});

test("replays the newest stored message, only to addressed devices", async () => {
  const { room, a, b } = await pair(), c = await add(room, a);
  b.ws.close(); c.ws.close();
  for (const body of ["old", "new"])
    await a.ask({ t: "msg", slot: "clip", ttl: 60, body, keys: { [b.device]: "k" } });
  await a.ask({ t: "msg", body: "not stored", keys: { [b.device]: "k" } });
  const b2 = await connect(room, b), c2 = await connect(room, c);
  assert.equal((await b2.next()).body, "new");
  await Promise.all([quiet(b2), quiet(c2)]);
});

test("expired messages are not replayed", async () => {
  const { room, a, b } = await pair();
  b.ws.close();
  await a.ask({ t: "msg", slot: "clip", ttl: 1, body: "x", keys: { [b.device]: "k" } });
  await new Promise((r) => setTimeout(r, 1300));
  await quiet(await connect(room, b));
});

test("a removed device is cut off and its stored messages are gone", async () => {
  const { room, a, b } = await pair(), c = await add(room, a);
  c.ws.close();
  await b.ask({ t: "msg", slot: "clip", ttl: 60, body: "x", keys: { [c.device]: "k" } });
  assert.equal(await a.ask({ t: "remove", device: b.device }), "ack");
  assert.equal(await b.closed, 4001);
  await assert.rejects(connect(room, b), /401/);
  await quiet(await connect(room, c));
});

test("a guest cannot invite, approve or remove others, nor replace what they stored", async () => {
  const { room, a, b } = await pair(), g = await add(room, a);
  assert.equal(await a.ask({ t: "approve", device: g.device, guest: true }), "ack");
  for (const f of [{ t: "invite", hash: sha("x"), ttl: 9 }, { t: "approve", device: g.device },
    { t: "remove", device: b.device }]) assert.equal(await g.ask(f), "guest");
  const store = (c, slot, body) => c.ask({ t: "msg", slot, ttl: 60, body, keys: { [b.device]: "k" } });
  b.ws.close();
  await store(a, "clip", "mine");
  await store(a, "roster-1", "roster");
  assert.equal(await store(g, "clip", "theirs"), "ack");
  assert.equal(await store(g, "roster-1", "evil"), "slot_taken");
  const b2 = await connect(room, b);
  assert.deepEqual([await b2.next(), await b2.next(), await b2.next()].map((m) => m.body), ["mine", "roster", "theirs"]);
  // It can become a full member again, or leave.
  assert.equal(await a.ask({ t: "approve", device: g.device, guest: false }), "ack");
  assert.equal(await g.ask({ t: "invite", hash: sha("x"), ttl: 9 }), "ack");
  await a.ask({ t: "approve", device: g.device, guest: true });
  await g.ask({ t: "remove", device: g.device }).catch(() => {});
  assert.equal(await g.closed, 4001);
});

test("a waiting text is withdrawn when the clipboard is turned off for a device", async () => {
  const { room, a, b } = await pair(), c = await add(room, a);
  b.ws.close(); c.ws.close();
  await a.ask({ t: "msg", slot: "clip", ttl: 60, body: "x", keys: { [b.device]: "k", [c.device]: "k" } });
  await a.ask({ t: "approve", device: b.device, clip: false });
  await quiet(await connect(room, b));
  assert.equal((await (await connect(room, c)).next()).body, "x");
});

test("a reconnect replaces the old connection; both kinds of ping are answered", async () => {
  const room = hex(16), a = await connect(room, { key: KEY }), a2 = await connect(room, a);
  assert.equal(await a.closed, 4000);
  await new Promise((r) => { a2.ws.on("pong", r); a2.ws.ping(); });
  a2.ws.send("ping");
  assert.equal(await a2.next(), "pong");
});

test("a file reaches each recipient once and is then deleted", async () => {
  const { room, a, b } = await pair(), c = await add(room, a), d = await add(room, a), f = hex(16);
  const st = async (...x) => (await http(room, ...x)).status;
  const big = randomBytes(1024 * 1024 + 28), slot = "file-" + f.slice(0, 27);
  assert.equal(await st(a, "POST", f, JSON.stringify({ to: [b.device, c.device], size: 1024 * 1024 + 5 })), 201);
  assert.equal(await st(a, "PUT", `${f}/0`, big), 204);
  assert.equal(await st(a, "PUT", `${f}/1`, "tail"), 204);
  assert.equal(await st(a, "PUT", `${f}/2`, "x"), 413);
  assert.equal(await st(a, "PUT", `${f}/1`, Buffer.concat([big, big])), 413);
  assert.equal(await st(b, "PUT", `${f}/0`, "evil"), 403);
  assert.equal(await st(d, "GET", `${f}/0`), 404);
  await a.ask({ t: "msg", slot, ttl: 60, body: "x", keys: { [b.device]: "k", [c.device]: "k" } });
  assert.equal((await b.next()).key, "k");
  const got = await http(room, b, "GET", `${f}/0`);
  assert.ok(big.equals(Buffer.from(await got.arrayBuffer())));
  assert.equal(await st(b, "DELETE", f), 204);
  assert.equal(await st(b, "GET", `${f}/0`), 404);
  await quiet(await connect(room, b)); // not announced again
  assert.equal(await (await http(room, c, "GET", `${f}/1`)).text(), "tail");
  assert.equal(await st(c, "DELETE", f), 204);
  assert.equal(await st(a, "PUT", `${f}/1`, "x"), 410);
});

test("a file can be fetched while it is still being uploaded", async () => {
  const { room, a, b } = await pair(), f = hex(16), g = hex(16), size = 2 * 1024 * 1024 + 5;
  const said = await http(room, a, "POST", f, JSON.stringify({ to: [b.device], size }));
  assert.equal(await said.text(), "early");
  let here = false;
  const parts = [2, 1].map(async (n) => {
    const r = await http(room, b, "GET", `${f}/${n}`);
    assert.ok(here, "it waited");
    return r.text();
  });
  await new Promise((r) => setTimeout(r, 500));
  here = true;
  await http(room, a, "PUT", `${f}/1`, "one");
  await http(room, a, "PUT", `${f}/2`, "two");
  assert.deepEqual(await Promise.all(parts), ["two", "one"]);
  // Phones wait 10 seconds for an answer to begin, so this one says in time that nothing has come.
  const start = Date.now(), none = await http(room, b, "GET", `${f}/0`);
  assert.equal(none.status, 503);
  assert.equal(await none.text(), "not here yet");
  assert.ok(Date.now() - start > 7000 && Date.now() - start < 9500);
  assert.equal((await http(room, b, "GET", `${f}/3`)).status, 404); // beyond the end

  // Whoever waits is told when the sender cancels.
  await http(room, a, "POST", g, JSON.stringify({ to: [b.device], size }));
  const wait = http(room, b, "GET", `${g}/0`), began = Date.now();
  await new Promise((r) => setTimeout(r, 300));
  await http(room, a, "DELETE", g);
  assert.equal((await wait).status, 404);
  assert.ok(Date.now() - began < 3000);
});

test("a file that went directly is not announced again once it is confirmed", async () => {
  const { room, a, b } = await pair(), c = await add(room, a), f = hex(16), slot = "file-" + f.slice(0, 27);
  await a.ask({ t: "msg", slot, ttl: 60, body: "x", keys: { [b.device]: "k", [c.device]: "k" } });
  assert.equal((await b.next()).key, "k");
  assert.equal((await http(room, b, "DELETE", f)).status, 204);
  await quiet(await connect(room, b));
  assert.equal((await (await connect(room, c)).next()).key, "k"); // still waiting for the other one
});

test("file limits and access", async () => {
  const { room, a, b } = await pair(), f = () => hex(16);
  const post = async (c, body) => (await http(room, c, "POST", f(), JSON.stringify(body))).status;
  assert.equal(await post(a, { to: [b.device], size: 201 * 1024 * 1024 }), 413);
  assert.equal(await post(a, { to: [hex(8)], size: 1 }), 400);
  assert.equal(await post(a, { to: [a.device], size: 1 }), 400);
  assert.equal(await post({ device: a.device, token: hex(32) }, { to: [b.device], size: 1 }), 401);
  for (let i = 0; i < 5; i++) assert.equal(await post(a, { to: [b.device], size: 200 * 1024 * 1024 }), 201);
  assert.equal(await post(a, { to: [b.device], size: 200 * 1024 * 1024 }), 507);
  await a.ask({ t: "remove", device: b.device });
  const c = await add(room, a);
  assert.equal(await post(a, { to: [c.device], size: 200 * 1024 * 1024 }), 201); // space is free again
});
});
