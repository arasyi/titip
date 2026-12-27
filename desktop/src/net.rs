//! The relay connection: reconnects by itself and resends the last clip until it is accepted.
use crate::{
    config::{Config, random_hex},
    crypto::{Keys, Plain},
};
use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::mpsc::UnboundedReceiver, time::timeout};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error as WsError, Message, client::IntoClientRequest},
};

pub const MAX_TEXT: usize = 256 * 1024;
const CLIP_TTL_S: u64 = 3600;
const TICK: Duration = Duration::from_secs(5);
const PING_EVERY: Duration = Duration::from_secs(25);
const DEAD_AFTER: Duration = Duration::from_secs(40);
const IO_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Connecting,
    Connected,
    Offline(String),
    /// The relay refused this device's key or token. Retrying soon will not help.
    Rejected,
    Clip { id: String, ts: u64, text: String },
    Sent,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

struct Pending {
    id: String,
    frame: String,
}

pub struct Client<F> {
    cfg: Config,
    keys: Keys,
    pending: Option<Pending>,
    seen: VecDeque<String>,
    emit: F,
}

impl<F: Fn(Event)> Client<F> {
    /// `last_seen` is the newest clip already applied before a restart.
    pub fn new(cfg: Config, last_seen: Option<String>, emit: F) -> Result<Self> {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let keys = Keys::derive(&cfg.secret_bytes()?);
        Ok(Client { cfg, keys, pending: None, seen: last_seen.into_iter().collect(), emit })
    }

    /// Runs until the sending side of `clips` is dropped.
    pub async fn run(mut self, mut clips: UnboundedReceiver<String>) {
        let mut failures = 0u32;
        loop {
            (self.emit)(Event::Connecting);
            let mut wait = match self.session(&mut clips, &mut failures).await {
                Ok(()) => return,
                Err(e) => {
                    let rejected = matches!(e.downcast_ref::<WsError>(),
                        Some(WsError::Http(r)) if r.status() == 401);
                    if rejected {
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
                    c = clips.recv() => match c {
                        Some(t) => { self.queue(t); break }
                        None => return,
                    },
                    _ = tokio::time::sleep(step) => {}
                }
                let passed = Duration::from_millis(now_ms().saturating_sub(before)).max(step);
                wait = wait.saturating_sub(passed);
            }
        }
    }

    fn queue(&mut self, text: String) {
        let id = random_hex::<16>();
        let body = self.keys.seal(&id, &self.cfg.device, &Plain::Clip { ts: now_ms(), text });
        let frame =
            json!({"t": "msg", "id": id, "slot": "clip", "ttl": CLIP_TTL_S, "body": body});
        self.pending = Some(Pending { id, frame: frame.to_string() });
    }

    async fn session(
        &mut self,
        clips: &mut UnboundedReceiver<String>,
        failures: &mut u32,
    ) -> Result<()> {
        let url = format!(
            "{}/v1/rooms/{}/ws?device={}",
            self.cfg.relay.replacen("http", "ws", 1),
            self.keys.room,
            self.cfg.device
        );
        let mut req = url.into_client_request()?;
        let h = req.headers_mut();
        h.insert("X-Relay-Key", self.cfg.key.parse()?);
        h.insert("Authorization", format!("Bearer {}", self.keys.token).parse()?);
        let (ws, _) = timeout(IO_TIMEOUT, connect_async(req)).await.context("connect timed out")??;
        let (mut tx, mut rx) = ws.split();
        *failures = 0;
        (self.emit)(Event::Connected);

        if let Some(p) = &self.pending {
            timeout(IO_TIMEOUT, tx.send(Message::text(p.frame.clone()))).await??;
        }
        let mut tick = tokio::time::interval(TICK);
        // Wall-clock times: monotonic clocks can stop while the computer sleeps.
        let (mut last_tick, mut last_rx, mut last_ping) = (now_ms(), now_ms(), now_ms());
        loop {
            tokio::select! {
                c = clips.recv() => {
                    let Some(text) = c else {
                        let _ = timeout(IO_TIMEOUT, tx.close()).await;
                        return Ok(());
                    };
                    self.queue(text);
                    let f = self.pending.as_ref().unwrap().frame.clone();
                    timeout(IO_TIMEOUT, tx.send(Message::text(f))).await??;
                }
                m = rx.next() => {
                    last_rx = now_ms();
                    match m.context("connection ended")?? {
                        Message::Text(t) => self.receive(&t),
                        Message::Close(c) => bail!("closed by relay: {c:?}"),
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
                }
            }
        }
    }

    fn receive(&mut self, text: &str) {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return };
        let s = |k: &str| v[k].as_str().unwrap_or_default();
        match s("t") {
            t @ ("ack" | "err") => {
                if self.pending.as_ref().is_some_and(|p| p.id == s("id")) {
                    self.pending = None;
                    if t == "ack" {
                        (self.emit)(Event::Sent);
                    } else {
                        eprintln!("relay refused a message: {}", s("code"));
                    }
                }
            }
            "msg" => {
                let id = s("id").to_owned();
                if self.seen.contains(&id) {
                    return;
                }
                match self.keys.open(&id, s("from"), s("body")) {
                    Ok(Plain::Clip { ts, text }) => {
                        self.seen.push_back(id.clone());
                        if self.seen.len() > 64 {
                            self.seen.pop_front();
                        }
                        if now_ms().saturating_sub(ts) <= CLIP_TTL_S * 1000 {
                            (self.emit)(Event::Clip { id, ts, text });
                        }
                    }
                    Err(e) => eprintln!("ignored a message: {e:#}"),
                }
            }
            _ => {}
        }
    }
}
