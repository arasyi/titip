//! The relay connection: reconnects by itself, resends what was not accepted yet, and keeps
//! the roster up to date.
use crate::{
    config::{Config, Device, Key32, random_hex},
    crypto::{self, Plain},
};
use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::mpsc::UnboundedReceiver, time::timeout};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error as WsError, Message, client::IntoClientRequest},
};

pub const MAX_TEXT: usize = 256 * 1024;
const CLIP_TTL_S: u64 = 3600;
const ROSTER_TTL_S: u64 = 90 * 24 * 3600;
pub const INVITE_TTL_S: u64 = 300;
const REMOVED: u16 = 4001;
const TICK: Duration = Duration::from_secs(5);
const PING_EVERY: Duration = Duration::from_secs(25);
const DEAD_AFTER: Duration = Duration::from_secs(40);
const IO_TIMEOUT: Duration = Duration::from_secs(10);

pub enum Cmd {
    Clip(String),
    /// Answered with `Event::Invite`.
    Invite,
    CancelInvite,
    Remove(String),
    /// Stop once the relay has accepted everything.
    Finish,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Connecting,
    Connected,
    Offline(String),
    /// The relay does not know this device. Retrying soon will not help.
    Rejected,
    Clip { id: String, ts: u64, text: String },
    Sent,
    /// The relay has accepted everything.
    Idle,
    /// The pairing code for one new device.
    Invite(String),
    /// Another device joined through this one, or this device was accepted by the group.
    Joined(String),
    /// The other members, after any change.
    Peers(Vec<Device>),
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

struct Invite {
    secret: Key32,
    expires: u64,
    used_by: Option<String>,
}

pub struct Client<F> {
    cfg: Config,
    /// Frames the relay has not accepted yet. A newer frame for the same purpose replaces an older one.
    outbox: BTreeMap<String, (String, String)>,
    invite: Option<Invite>,
    seen: VecDeque<String>,
    removed: bool,
    finish: bool,
    emit: F,
}

impl<F: Fn(Event)> Client<F> {
    /// `last_seen` is the newest clip already applied before a restart.
    pub fn new(cfg: Config, last_seen: Option<String>, emit: F) -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        Client {
            cfg,
            outbox: BTreeMap::new(),
            invite: None,
            seen: last_seen.into_iter().collect(),
            removed: false,
            finish: false,
            emit,
        }
    }

    /// Runs until `Cmd::Finish`, or until the sending side of `cmds` is dropped.
    pub async fn run(mut self, mut cmds: UnboundedReceiver<Cmd>) {
        self.emit_peers();
        let mut failures = 0u32;
        loop {
            (self.emit)(Event::Connecting);
            let mut wait = match self.session(&mut cmds, &mut failures).await {
                Ok(()) => return,
                Err(e) => {
                    let unknown = matches!(e.downcast_ref::<WsError>(),
                        Some(WsError::Http(r)) if r.status() == 401);
                    if unknown || self.removed {
                        (self.emit)(Event::Rejected);
                        Duration::from_secs(300)
                    } else {
                        (self.emit)(Event::Offline(format!("{e:#}")));
                        let ms = (500u64 << failures.min(6)).min(30_000);
                        failures += 1;
                        // Jitter, so devices do not all return at once.
                        let r = u64::from_str_radix(&random_hex::<2>(), 16).unwrap();
                        Duration::from_millis(ms / 2 + ms * r / 65536 / 2)
                    }
                }
            };
            // Wait in short steps on the wall clock, so waking from sleep ends the wait.
            while !wait.is_zero() {
                let step = wait.min(Duration::from_secs(1));
                let before = now_ms();
                tokio::select! {
                    c = cmds.recv() => match c {
                        Some(c) => { self.command(c); break }
                        None => return,
                    },
                    _ = tokio::time::sleep(step) => {}
                }
                let passed = Duration::from_millis(now_ms().saturating_sub(before)).max(step);
                wait = wait.saturating_sub(passed);
            }
        }
    }

    fn emit_peers(&self) {
        (self.emit)(Event::Peers(self.cfg.peers().cloned().collect()));
    }

    fn save(&self) {
        if let Err(e) = self.cfg.save() {
            eprintln!("cannot save the config: {e:#}");
        }
    }

    /// Keep a frame until the relay accepts it. `session` sends it.
    fn queue(&mut self, purpose: String, id: String, mut frame: Value) {
        frame["id"] = id.clone().into();
        self.outbox.insert(purpose, (id, frame.to_string()));
    }

    fn queue_message(&mut self, slot: String, ttl: u64, p: &Plain) {
        if self.cfg.peers().next().is_none() {
            return;
        }
        let id = random_hex::<16>();
        let (body, keys) = crypto::seal_message(&self.cfg, &id, p);
        let frame = json!({"t": "msg", "slot": slot, "ttl": ttl, "body": body, "keys": keys});
        self.queue(slot, id, frame);
    }

    fn queue_roster(&mut self) {
        let p = Plain::Roster { v: self.cfg.version, devices: self.cfg.devices.clone() };
        self.queue_message(format!("roster-{}", self.cfg.device), ROSTER_TTL_S, &p);
    }

    fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Finish => self.finish = true,
            Cmd::Clip(text) => {
                self.queue_message("clip".into(), CLIP_TTL_S, &Plain::Clip { ts: now_ms(), text });
            }
            Cmd::Invite => {
                let secret = Key32::random();
                let token = hex::encode(crypto::kdf(&secret, "titip/v2/invite-token").0);
                let hash = hex::encode(Sha256::digest(token));
                self.queue("invite".into(), random_hex::<16>(),
                    json!({"t": "invite", "hash": hash, "ttl": INVITE_TTL_S}));
                (self.emit)(Event::Invite(self.cfg.pairing(&secret)));
                let expires = now_ms() + INVITE_TTL_S * 1000;
                self.invite = Some(Invite { secret, expires, used_by: None });
            }
            Cmd::CancelInvite => {
                // Keep a used invite: the new device may have missed the roster.
                if self.invite.as_ref().is_some_and(|i| i.used_by.is_none()) {
                    self.invite = None;
                }
            }
            Cmd::Remove(id) => {
                if id == self.cfg.device || !self.cfg.devices.iter().any(|d| d.id == id) {
                    return;
                }
                self.cfg.devices.retain(|d| d.id != id);
                self.cfg.version += 1;
                self.save();
                // Whatever is still waiting was also encrypted for the removed device.
                self.outbox.remove("clip");
                self.outbox.remove(&format!("approve-{id}"));
                self.queue(format!("remove-{id}"), random_hex::<16>(),
                    json!({"t": "remove", "device": id}));
                self.queue_roster();
                self.emit_peers();
            }
        }
    }

    async fn session(&mut self, cmds: &mut UnboundedReceiver<Cmd>, failures: &mut u32) -> Result<()> {
        let c = &self.cfg;
        let url = format!("{}/v1/rooms/{}/ws?device={}",
            c.relay.replacen("http", "ws", 1), c.room, c.device);
        let mut req = url.into_client_request()?;
        let h = req.headers_mut();
        h.insert("Authorization", format!("Bearer {}", c.token).parse()?);
        if let Some(k) = &c.create {
            h.insert("X-Relay-Key", k.parse()?);
        }
        if let Some(i) = &c.invite {
            h.insert("X-Invite", hex::encode(crypto::kdf(i, "titip/v2/invite-token").0).parse()?);
        }
        let (ws, _) = timeout(IO_TIMEOUT, connect_async(req)).await.context("connect timed out")??;
        let (mut tx, mut rx) = ws.split();
        *failures = 0;
        if self.cfg.create.take().is_some() {
            self.save();
        }
        (self.emit)(Event::Connected);

        let mut sent = VecDeque::new(); // ids sent on this connection
        let mut tick = tokio::time::interval(TICK);
        // Wall-clock times: monotonic clocks can stop while the computer sleeps.
        let (mut last_tick, mut last_rx, mut last_ping) = (now_ms(), now_ms(), now_ms());
        loop {
            let due: Vec<_> =
                self.outbox.values().filter(|(id, _)| !sent.contains(id)).cloned().collect();
            for (id, frame) in due {
                timeout(IO_TIMEOUT, tx.send(Message::text(frame))).await??;
                sent.push_back(id);
                if sent.len() > 256 { sent.pop_front(); }
            }
            if self.finish && self.outbox.is_empty() {
                let _ = timeout(IO_TIMEOUT, tx.close()).await;
                return Ok(());
            }
            tokio::select! {
                c = cmds.recv() => match c {
                    Some(c) => self.command(c),
                    None => {
                        let _ = timeout(IO_TIMEOUT, tx.close()).await;
                        return Ok(());
                    }
                },
                m = rx.next() => {
                    last_rx = now_ms();
                    match m.context("connection ended")?? {
                        Message::Text(t) => self.receive(&t),
                        Message::Close(c) => {
                            self.removed = c.as_ref().is_some_and(|c| u16::from(c.code) == REMOVED);
                            bail!("closed by relay: {c:?}")
                        }
                        _ => {}
                    }
                }
                _ = tick.tick() => {
                    let now = now_ms();
                    let since = |t: u64| Duration::from_millis(now.saturating_sub(t));
                    if since(last_tick) > TICK * 4 { bail!("woke from sleep"); }
                    if since(last_rx) > DEAD_AFTER { bail!("no answer from relay"); }
                    if since(last_ping) >= PING_EVERY {
                        last_ping = now;
                        timeout(IO_TIMEOUT, tx.send(Message::Ping(Default::default()))).await??;
                    }
                    last_tick = now;
                    self.ask_to_join();
                }
            }
        }
    }

    /// Repeated until the inviting device answers with a roster.
    fn ask_to_join(&mut self) {
        let (Some(invite), Some(host)) = (self.cfg.invite, self.cfg.peers().next()) else { return };
        let (host, me) = (host.id.clone(), &self.cfg.devices[0]);
        let id = random_hex::<16>();
        let p = Plain::Join { name: me.name.clone(), public: me.public };
        let body = crypto::seal(&crypto::kdf(&invite, "titip/v2/invite-key"),
            &format!("v2|{id}|{}", me.id), &serde_json::to_vec(&p).unwrap());
        self.queue("join".into(), id, json!({"t": "msg", "body": body, "keys": {host: "join"}}));
    }

    fn receive(&mut self, text: &str) {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return };
        let s = |k: &str| v[k].as_str().unwrap_or_default();
        let id = s("id");
        match s("t") {
            t @ ("ack" | "err") => {
                let Some(purpose) =
                    self.outbox.iter().find(|(_, (i, _))| i == id).map(|(p, _)| p.clone())
                else { return };
                self.outbox.remove(&purpose);
                if t == "err" {
                    eprintln!("relay refused {purpose}: {}", s("code"));
                } else if purpose == "clip" {
                    (self.emit)(Event::Sent);
                }
                if self.outbox.is_empty() {
                    (self.emit)(Event::Idle);
                }
            }
            "msg" if !self.seen.iter().any(|x| x == id) => {
                let r = if s("key") == "join" {
                    self.on_join(id, s("from"), s("body"))
                } else {
                    crypto::open_message(&self.cfg, id, s("from"), s("body"), s("key"))
                        .map(|p| self.on_message(id, p))
                };
                match r {
                    Ok(()) => {
                        self.seen.push_back(id.to_owned());
                        if self.seen.len() > 64 { self.seen.pop_front(); }
                    }
                    Err(e) => eprintln!("ignored a message: {e:#}"),
                }
            }
            _ => {}
        }
    }

    fn on_message(&mut self, id: &str, p: Plain) {
        match p {
            Plain::Clip { ts, text } => {
                if now_ms().saturating_sub(ts) <= CLIP_TTL_S * 1000 {
                    (self.emit)(Event::Clip { id: id.into(), ts, text });
                }
            }
            Plain::Roster { v, devices } => {
                // A roster without this device means it was removed; the relay reports that.
                if v <= self.cfg.version || !devices.iter().any(|d| d.id == self.cfg.device) {
                    return;
                }
                self.cfg.version = v;
                self.cfg.devices = devices;
                let joined = self.cfg.invite.take().is_some();
                self.save();
                self.emit_peers();
                if joined {
                    let name = self.cfg.peers().next().map(|d| d.name.clone());
                    (self.emit)(Event::Joined(name.unwrap_or_default()));
                }
            }
            Plain::Join { .. } => {}
        }
    }

    fn on_join(&mut self, id: &str, from: &str, body: &str) -> Result<()> {
        let i = self.invite.as_ref().filter(|i| now_ms() < i.expires).context("no open invite")?;
        if i.used_by.as_ref().is_some_and(|d| d != from) {
            bail!("the invite was already used");
        }
        let raw = crypto::open(&crypto::kdf(&i.secret, "titip/v2/invite-key"),
            &format!("v2|{id}|{from}"), body)?;
        let Plain::Join { name, public } = serde_json::from_slice(&raw)? else {
            bail!("expected a join message")
        };
        if !self.cfg.devices.iter().any(|d| d.id == from) {
            let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
            self.invite.as_mut().unwrap().used_by = Some(from.into());
            self.cfg.devices.push(Device { id: from.into(), name: name.clone(), public });
            self.cfg.version += 1;
            self.save();
            self.queue(format!("approve-{from}"), random_hex::<16>(),
                json!({"t": "approve", "device": from}));
            self.emit_peers();
            (self.emit)(Event::Joined(name));
        }
        self.queue_roster();
        Ok(())
    }
}
