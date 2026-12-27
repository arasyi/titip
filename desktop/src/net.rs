//! The relay connection: reconnects by itself, resends what was not accepted yet, and keeps
//! the roster up to date.
use crate::{
    config::{Config, Device, Key32, Perm, random_hex},
    crypto::{self, Plain},
    files::{Gone, Http, Outgoing},
    folder::{self, Job},
    lan::{self, Lan},
};
use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Semaphore, sync::mpsc::{UnboundedReceiver, UnboundedSender, WeakUnboundedSender, unbounded_channel}, time::timeout};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error as WsError, Message, client::IntoClientRequest},
};

pub const MAX_TEXT: usize = 256 * 1024;
const CLIP_TTL_S: u64 = 3600;
const FILE_TTL_S: u64 = 24 * 3600;
const ROSTER_TTL_S: u64 = 90 * 24 * 3600;
pub const INVITE_TTL_S: u64 = 300;
const REMOVED: u16 = 4001;
const TICK: Duration = Duration::from_secs(5);
const PING_EVERY: Duration = Duration::from_secs(25);
const DEAD_AFTER: Duration = Duration::from_secs(40);
const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// How long another device may be silent after it was asked for something.
const ANSWER_MS: u64 = 12_000;
const FETCH_MS: u64 = 45_000;
/// How long to wait for a device to take a file directly, before it starts and between two parts.
const OFFER_START: Duration = Duration::from_secs(4);
const OFFER_STALL: Duration = Duration::from_secs(12);
/// How long a device may take to say how it is connected.
const CHECK_MS: u64 = 8000;
const ADDRESS_TTL_S: u64 = 24 * 3600;
const SEEN: usize = 1000;
const SILENT: &str = "The device does not answer. It may be offline, or need a newer Titip.";

/// How files get to another device now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Route {
    Lan,
    Relay,
    Offline,
}

pub enum Cmd {
    Clip(String),
    /// Answered with `Event::Invite`.
    /// `true` for a device of somebody else, which `InviteAs` can still change.
    Invite(bool),
    InviteAs(bool),
    CancelInvite,
    Remove(String),
    Role { id: String, guest: bool },
    /// What this device shares with another one: "clipboard" or "files".
    Allow { id: String, what: String, on: bool },
    /// Stop once the relay has accepted everything.
    Finish,
    /// Send a file to one device, or to all others. A phone can save it in the folder `dir`.
    SendFile { path: PathBuf, to: Option<String>, dir: Option<String> },
    /// Ask a phone about its files. Answered with `Event::Answer`.
    Ask { on: String, req: String, ask: Value },
    /// Get a file from another device.
    Fetch { on: String, path: String, size: u64, time: u64 },
    /// Get a folder with everything in it.
    FetchFolder { on: String, path: String },
    /// Stop getting a folder or a large file.
    Cancel(String),
    /// Where received files go.
    ReceiveIn(PathBuf),
    /// Rename this device.
    Rename(String),
    /// Leave the group. Answered with `Event::Left`.
    Leave,
    /// From a device on the local network.
    Message { from: String, id: String, text: String },
    /// Find out how each device is connected.
    Check,
    /// Use the local network when possible.
    Lan(bool),
    /// From the client's own transfer tasks.
    Offer { file: Arc<Outgoing>, to: Vec<String>, dir: Option<String> },
    Uploaded { ok: Option<(Arc<Outgoing>, Vec<String>, Option<String>)> },
    Downloaded { message: String, done: bool },
    BundleProgress { file: String, bytes: u64 },
    Unpacked { file: String, got: Result<Vec<usize>, String> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    /// The other device is still uploading it.
    Waiting,
    Active,
    Done,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transfer {
    pub id: String,
    pub name: String,
    pub incoming: bool,
    pub size: u64,
    pub done: u64,
    pub state: Progress,
    pub path: Option<PathBuf>,
    /// Something to know about a finished transfer.
    pub note: String,
    pub can_cancel: bool,
    /// Whether it goes over the local network, once that is known.
    pub direct: Option<bool>,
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
    /// All members, after any change.
    Devices { me: Device, others: Vec<(Device, Perm)> },
    /// How files reach a device now. Only sent when it changes.
    Route { device: String, route: Route },
    /// A device can be browsed, or not.
    Phone { device: String, phone: bool },
    Transfer(Transfer),
    /// `direct` if it came over the local network.
    Answer { req: String, answer: Value, direct: bool },
    Left,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn clean_name(name: &str) -> String {
    let s: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    s.trim().to_owned()
}

struct Invite {
    secret: Key32,
    expires: u64,
    used_by: Option<String>,
    /// For a device of somebody else.
    guest: bool,
}

pub type Emit = Arc<dyn Fn(Event) + Send + Sync>;

pub struct Client {
    cfg: Config,
    /// Frames the relay has not accepted yet. A newer frame for the same purpose replaces an older one.
    outbox: BTreeMap<String, (String, String)>,
    invite: Option<Invite>,
    seen: VecDeque<String>,
    removed: bool,
    finish: bool,
    leaving: bool,
    active: usize, // running transfers
    asking: HashMap<String, (String, u64)>, // open questions: the device, and when to give up
    /// Files asked for: the device, the state, and when it last gave news.
    fetching: HashMap<String, (String, Transfer, u64)>,
    jobs: Vec<Job>,
    lan: Option<Lan>,
    /// The addresses the others know, and since when.
    published: Option<(Vec<String>, u64)>,
    /// The text that is being sent, and when it was copied.
    clip: Option<(u64, String)>,
    /// The roster that was sent last.
    telling: String,
    /// How each device is connected, and since when it has not answered a check.
    routes: HashMap<String, (Option<Route>, Option<u64>)>,
    /// The answer that is being handled came over the local network.
    near_answer: bool,
    offers: Arc<Semaphore>, // the phone takes two files at a time
    dir: PathBuf,
    cmds: Option<UnboundedReceiver<Cmd>>,
    own: WeakUnboundedSender<Cmd>,
    emit: Emit,
}

impl Client {
    /// `last_seen` is the newest clip already applied before a restart.
    pub fn new(cfg: Config, last_seen: Option<String>, dir: PathBuf, emit: Emit)
        -> (Self, UnboundedSender<Cmd>) {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let (tx, rx) = unbounded_channel();
        let client = Client {
            cfg,
            outbox: BTreeMap::new(),
            invite: None,
            seen: last_seen.into_iter().collect(),
            removed: false,
            finish: false,
            leaving: false,
            active: 0,
            asking: HashMap::new(),
            fetching: HashMap::new(),
            jobs: vec![],
            lan: None,
            published: None,
            routes: HashMap::new(),
            clip: None,
            telling: String::new(),
            near_answer: false,
            offers: Arc::new(Semaphore::new(2)),
            dir,
            cmds: Some(rx),
            own: tx.downgrade(),
            emit,
        };
        (client, tx)
    }

    /// Runs until `Cmd::Finish`, or until the sender from `new` is dropped.
    pub async fn run(mut self) {
        let mut cmds = self.cmds.take().expect("run is called once");
        if self.cfg.create.is_none() && self.cfg.invite.is_none()
            && (!self.cfg.untold.is_empty() || self.cfg.told != self.cfg.roster()) {
            self.tell_changes();
        }
        self.emit_devices();
        let mut failures = 0u32;
        loop {
            (self.emit)(Event::Connecting);
            let mut wait = match self.session(&mut cmds, &mut failures).await {
                Ok(()) => return,
                Err(_) if self.leaving && self.removed => {
                    (self.emit)(Event::Left);
                    return;
                }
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

    /// Tells the others where this computer can be reached, when that has changed.
    fn publish_addresses(&mut self) {
        let urls: Vec<_> = match &self.lan {
            Some(l) => lan::addresses().iter().map(|a| format!("http://{a}:{}", l.port)).collect(),
            None => vec![],
        };
        let known = match &self.published {
            Some((u, at)) => *u == urls && now_ms().saturating_sub(*at) < ADDRESS_TTL_S * 500,
            None => false,
        };
        if !known && self.cfg.peers().next().is_some() && self.cfg.invite.is_none() {
            self.queue_message(format!("lan-{}", self.cfg.device), ADDRESS_TTL_S, &Plain::Lan { urls: urls.clone() }, None);
            self.published = Some((urls, now_ms()));
        }
    }

    fn check_routes(&mut self) {
        self.publish_addresses();
        let peers: Vec<_> = self.cfg.peers().map(|d| d.id.clone()).collect();
        for d in peers {
            self.routes.entry(d.clone()).or_default().1.get_or_insert(now_ms());
            // Sorted after "lan-…", so the device knows the addresses when it gets this.
            self.queue_live(format!("near-{d}"), &d, &Plain::Check {});
        }
    }

    fn set_route(&mut self, device: &str, route: Route) {
        let r = self.routes.entry(device.to_owned()).or_default();
        r.1 = None;
        if r.0.replace(route) != Some(route) {
            (self.emit)(Event::Route { device: device.to_owned(), route });
        }
    }

    /// Where a received file is: on the relay, or already on this computer.
    fn source(&self, direct: bool) -> Result<Http> {
        match &self.lan {
            Some(l) if direct => Http::lan(&self.cfg, l.port, l.own),
            _ => Http::new(&self.cfg),
        }
    }

    /// The relay also keeps the announcement of a file that came directly, until it is told.
    fn announced(&self, direct: bool) -> Option<Http> {
        if direct { Http::new(&self.cfg).ok() } else { None }
    }

    fn emit_devices(&mut self) {
        if let Some(l) = &self.lan {
            l.set_group(&self.cfg);
            self.published = None; // a new device needs the addresses too
        }
        let Some(me) = self.cfg.devices.iter().find(|d| d.id == self.cfg.device) else { return };
        (self.emit)(Event::Devices { me: me.clone(),
            others: self.cfg.peers().map(|d| (d.clone(), self.cfg.perm(&d.id))).collect() });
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

    fn queue_message(&mut self, slot: String, ttl: u64, p: &Plain, to: Option<&[String]>) {
        if self.cfg.peers().next().is_none() {
            return;
        }
        let id = random_hex::<16>();
        let (body, keys) = crypto::seal_message(&self.cfg, &id, p, to);
        let frame = json!({"t": "msg", "slot": slot, "ttl": ttl, "body": body, "keys": keys});
        self.queue(slot, id, frame);
    }

    /// For one device, and only if it is connected now.
    fn queue_live(&mut self, purpose: String, to: &str, p: &Plain) {
        let id = random_hex::<16>();
        let (body, keys) = crypto::seal_message(&self.cfg, &id, p, Some(&[to.to_owned()]));
        self.queue(purpose, id, json!({"t": "msg", "body": body, "keys": keys}));
    }

    /// Gives up on devices that do not answer. A fetched file that arrives later is still accepted.
    fn check_answers(&mut self) {
        let now = now_ms();
        let gone: Vec<_> = self.routes.iter().filter(|(_, r)| r.1.is_some_and(|t| now > t + CHECK_MS))
            .map(|(d, _)| d.clone()).collect();
        for d in gone {
            self.set_route(&d, Route::Offline);
        }
        let late: Vec<_> = self.asking.iter().filter(|(_, a)| now > a.1).map(|(r, _)| r.clone()).collect();
        for req in late {
            self.asking.remove(&req);
            // Must not be carried out much later, when nobody expects it any more.
            self.outbox.remove(&format!("ask-{req}"));
            self.answered(req, json!({"error": SILENT}));
        }
        for i in 0..self.jobs.len() {
            for file in self.jobs[i].silent(now, FETCH_MS) {
                self.outbox.remove(&format!("fetch-{file}"));
                self.batch_failed(&file, SILENT, 1);
            }
        }
        self.continue_jobs();
        for (_, t, news) in self.fetching.values_mut() {
            if t.state == Progress::Waiting && now.saturating_sub(*news) > FETCH_MS {
                t.state = Progress::Failed(SILENT.into());
                (self.emit)(Event::Transfer(t.clone()));
            }
        }
    }

    fn ask(&mut self, on: &str, req: String, ask: Value) {
        self.asking.insert(req.clone(), (on.to_owned(), now_ms() + ANSWER_MS));
        self.queue_live(format!("ask-{req}"), on, &Plain::Ask { req, ts: now_ms(), ask });
    }

    fn answered(&mut self, req: String, answer: Value) {
        let Some(i) = self.jobs.iter().position(|j| j.listing.as_ref() == Some(&req)) else {
            return (self.emit)(Event::Answer { req, answer, direct: std::mem::take(&mut self.near_answer) });
        };
        match self.jobs[i].list(&answer) {
            Ok(Some(from)) => self.list_folder(i, from),
            Ok(None) => self.continue_jobs(),
            Err(e) => self.end_job(i, Err(format!("{e:#}"))),
        }
    }

    fn list_folder(&mut self, i: usize, from: u64) {
        let req = random_hex::<16>();
        let j = &mut self.jobs[i];
        j.listing = Some(req.clone());
        let (on, ask) = (j.on.clone(), json!({"what": "tree", "path": j.base, "from": from}));
        self.ask(&on, req, ask);
    }

    fn start_job(&mut self, job: Result<Job>, name: &str) -> bool {
        match job {
            Ok(j) => {
                self.jobs.push(j);
                self.show_job(self.jobs.len() - 1, Progress::Waiting, None, "");
                true
            }
            Err(e) => {
                (self.emit)(Event::Transfer(Transfer { id: random_hex::<16>(), name: name.into(), incoming: true,
                    size: 0, done: 0, state: Progress::Failed(format!("{e:#}")), path: None,
                    note: String::new(), can_cancel: false, direct: None }));
                false
            }
        }
    }

    fn show_job(&self, i: usize, state: Progress, path: Option<PathBuf>, note: &str) {
        let j = &self.jobs[i];
        let can_cancel = matches!(state, Progress::Waiting | Progress::Active);
        let done = if state == Progress::Done { j.size() } else { j.done() };
        (self.emit)(Event::Transfer(Transfer { id: j.id.clone(), name: j.name.clone(), incoming: true,
            size: j.size(), done, state, path, note: note.into(), can_cancel, direct: j.direct }));
    }

    fn end_job(&mut self, i: usize, r: Result<(PathBuf, usize), String>) {
        match r {
            Ok((path, 0)) => self.show_job(i, Progress::Done, Some(path), ""),
            Ok((path, n)) => {
                let note = format!("{n} {} changed or gone meanwhile", if n == 1 { "file was" } else { "files were" });
                self.show_job(i, Progress::Done, Some(path), &note);
            }
            Err(why) => self.show_job(i, Progress::Failed(why), None, ""),
        }
        self.jobs.remove(i); // also deletes what is unfinished
    }

    fn batch_failed(&mut self, file: &str, why: &str, weight: u32) {
        let Some(i) = self.jobs.iter().position(|j| j.has(file)) else { return };
        eprintln!("a batch will be tried again: {why}");
        if let Err(e) = self.jobs[i].failed(file, why, weight, now_ms()) {
            self.end_job(i, Err(format!("{e:#}")));
        }
    }

    /// Asks for the next batches, and finishes what is complete.
    fn continue_jobs(&mut self) {
        let mut i = 0;
        while i < self.jobs.len() {
            while let Some((file, items)) = self.jobs[i].next(now_ms(), random_hex::<16>) {
                let (on, path) = (self.jobs[i].on.clone(), self.jobs[i].base.clone());
                self.queue_live(format!("fetch-{file}"), &on, &Plain::Fetch { file, path, items: Some(items) });
            }
            if self.jobs[i].is_complete() {
                let r = self.jobs[i].finish().map_err(|e| format!("{e:#}"));
                self.end_job(i, r);
            } else {
                if self.jobs[i].listing.is_none() {
                    self.show_job(i, Progress::Active, None, "");
                }
                i += 1;
            }
        }
    }

    fn receive_bundle(&mut self, from: &str, file: String, size: u64, key: Key32, direct: bool) {
        let (Some(own), Ok(http)) = (self.own.upgrade(), self.source(direct)) else { return };
        let relay = self.announced(direct);
        let job = self.jobs.iter_mut().find(|j| j.on == from && j.has(&file));
        let Some((part, to)) = job.and_then(|j| { j.direct = Some(direct); j.arrived(&file) }) else {
            // Cancelled, or from before a restart.
            tokio::spawn(async move {
                http.drop_file(&file).await;
                if let Some(relay) = relay {
                    relay.drop_file(&file).await;
                }
            });
            return;
        };
        self.active += 1;
        tokio::spawn(async move {
            let progress = |bytes| drop(own.send(Cmd::BundleProgress { file: file.clone(), bytes }));
            let got = http.download_to(&part, &file, &key, size, progress).await
                .and_then(|()| folder::unpack(&part, &to)).map_err(|e| format!("{e:#}"));
            let _ = std::fs::remove_file(part);
            let _ = own.send(Cmd::Unpacked { file: file.clone(), got });
            http.drop_file(&file).await;
            if let Some(relay) = relay {
                relay.drop_file(&file).await;
            }
        });
    }

    /// Tells the relay and the others what has changed. Repeated after a restart until it is confirmed.
    fn tell_changes(&mut self) {
        self.save();
        self.renew_clip();
        for id in self.cfg.untold.clone() {
            if self.cfg.is_guest() || id == self.cfg.device && self.cfg.removed.contains(&id) {
                continue;
            }
            self.outbox.remove(&format!("approve-{id}"));
            if let Some(d) = self.cfg.devices.iter().find(|d| d.id == id) {
                let frame = json!({"t": "approve", "device": id, "guest": d.guest, "clip": d.clip()});
                self.queue(format!("approve-{id}"), random_hex::<16>(), frame);
            } else {
                self.queue(format!("remove-{id}"), random_hex::<16>(), json!({"t": "remove", "device": id}));
            }
        }
        if self.cfg.told != self.cfg.roster() {
            self.queue_roster();
        }
        self.emit_devices();
    }

    fn queue_clip(&mut self, ts: u64, text: String) {
        let to: Vec<_> = self.cfg.peers().map(|d| d.id.clone())
            .filter(|d| self.cfg.perm(d).clipboard).collect();
        if !to.is_empty() {
            self.queue_message("clip".into(), CLIP_TTL_S, &Plain::Clip { ts, text: text.clone() }, Some(&to));
            self.clip = Some((ts, text));
        }
    }

    /// A text that has not been sent yet was encrypted for the devices that shared the clipboard before.
    fn renew_clip(&mut self) {
        if let (Some(_), Some((ts, text))) = (self.outbox.remove("clip"), self.clip.take()) {
            self.queue_clip(ts, text);
        }
    }

    fn queue_roster(&mut self) {
        let p = Plain::Roster { v: self.cfg.version, devices: self.cfg.devices.clone(),
            removed: Some(self.cfg.removed.clone()) };
        self.telling = self.cfg.roster();
        self.queue_message(format!("roster-{}", self.cfg.device), ROSTER_TTL_S, &p, None);
    }

    fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Finish => self.finish = true,
            Cmd::ReceiveIn(dir) => self.dir = dir,
            Cmd::Check => self.check_routes(),
            // Only answers come this way. They fit a question that is open, so an old one does nothing.
            Cmd::Message { from, id, text } => {
                let v: Value = serde_json::from_str(&text).unwrap_or_default();
                let s = |k: &str| v[k].as_str().unwrap_or_default();
                match crypto::open_message(&self.cfg, &id, &from, s("body"), s("key")) {
                    Ok(p @ Plain::Answer { .. }) => {
                        self.near_answer = true;
                        self.on_message(&id, &from, p);
                        self.near_answer = false;
                    }
                    Ok(_) => {}
                    Err(e) => eprintln!("ignored a message: {e:#}"),
                }
            }
            Cmd::Lan(on) => {
                self.lan = None;
                if on {
                    self.lan = Lan::start(&self.cfg, Some(self.own.clone()))
                        .map_err(|e| eprintln!("cannot use the local network: {e:#}")).ok();
                }
                self.publish_addresses();
            }
            Cmd::Offer { file: f, to, dir } => {
                for d in to {
                    let p = Plain::Offer { file: f.id.clone(), name: f.name.clone(), size: f.size, key: f.key,
                        dir: dir.clone() };
                    self.queue_live(format!("offer-{}-{d}", f.id), &d, &p);
                }
            }
            Cmd::Rename(name) => {
                let name = clean_name(&name);
                let me = self.cfg.device.clone();
                if !name.is_empty() && self.cfg.devices.iter().any(|d| d.id == me && d.name != name) {
                    self.cfg.edit(&me, |d| d.name = name);
                    self.tell_changes();
                }
            }
            Cmd::Leave => {
                self.leaving = true;
                self.outbox.clear();
                let rest = self.cfg.peers().cloned().collect();
                let mut removed = self.cfg.removed.clone();
                removed.push(self.cfg.device.clone());
                let p = Plain::Roster { v: self.cfg.version + 1, devices: rest, removed: Some(removed) };
                self.queue_message(format!("roster-{}", self.cfg.device), ROSTER_TTL_S, &p, None);
                // Sent after the roster, because the outbox is in order of purpose.
                self.queue("~leave".into(), random_hex::<16>(),
                    json!({"t": "remove", "device": self.cfg.device}));
            }
            Cmd::SendFile { path, to, dir } => self.send_file(path, to, dir),
            Cmd::Ask { on, req, ask } => {
                self.ask(&on, req, ask);
            }
            Cmd::FetchFolder { on, path } => {
                let job = Job::folder(random_hex::<16>(), on, path.clone(), self.dir.clone());
                if self.start_job(job, &path) {
                    self.list_folder(self.jobs.len() - 1, 0);
                }
            }
            Cmd::Cancel(id) => {
                if let Some(i) = self.jobs.iter().position(|j| j.id == id) {
                    self.end_job(i, Err("cancelled".into()));
                }
            }
            Cmd::BundleProgress { file, bytes } => {
                if let Some(i) = self.jobs.iter().position(|j| j.has(&file)) {
                    self.jobs[i].downloaded(&file, bytes);
                    self.show_job(i, Progress::Active, None, "");
                }
            }
            Cmd::Unpacked { file, got } => {
                self.active -= 1;
                match got {
                    Ok(got) => {
                        if let Some(j) = self.jobs.iter_mut().find(|j| j.has(&file)) {
                            j.unpacked(&file, &got);
                        }
                    }
                    Err(why) => self.batch_failed(&file, &why, 1),
                }
                self.continue_jobs();
            }
            Cmd::Fetch { on, path, size, time } if size >= folder::batch_size() => {
                let job = Job::large_file(random_hex::<16>(), on, path.clone(), size, time, self.dir.clone());
                if self.start_job(job, &path) {
                    self.continue_jobs();
                }
            }
            Cmd::Fetch { on, path, size, time: _ } => {
                let file = random_hex::<16>();
                let name = path.rsplit('/').next().unwrap_or_default().to_owned();
                let t = Transfer { id: file.clone(), name, incoming: true, size, done: 0,
                    state: Progress::Waiting, path: None, note: String::new(), can_cancel: false, direct: None };
                (self.emit)(Event::Transfer(t.clone()));
                self.fetching.insert(file.clone(), (on.clone(), t, now_ms()));
                self.queue_live(format!("fetch-{file}"), &on, &Plain::Fetch { file, path, items: None });
            }
            Cmd::Uploaded { ok } => {
                self.active -= 1;
                if let Some((f, to, dir)) = ok.filter(|x| !x.1.is_empty()) {
                    let slot = format!("file-{}", &f.id[..27]);
                    let p = Plain::File { file: f.id.clone(), name: f.name.clone(), size: f.size, key: f.key, dir,
                        bundle: false, lan: false };
                    self.queue_message(slot, FILE_TTL_S, &p, Some(&to));
                }
            }
            Cmd::Downloaded { message, done } => {
                self.active -= 1;
                if !done {
                    // Let the relay announce it again on the next connection.
                    self.seen.retain(|x| *x != message);
                }
            }
            Cmd::Clip(text) => {
                self.outbox.remove("clip");
                self.queue_clip(now_ms(), text);
            }
            Cmd::InviteAs(guest) => {
                if let Some(i) = &mut self.invite {
                    i.guest = guest;
                }
            }
            Cmd::Invite(_) | Cmd::Remove(_) | Cmd::Role { .. } if self.cfg.is_guest() => {}
            Cmd::Role { id, guest } => {
                if self.cfg.peers().any(|d| d.id == id && d.guest != guest) {
                    self.cfg.edit(&id, |d| (d.guest, d.clip) = (guest, None));
                    self.tell_changes();
                }
            }
            Cmd::Allow { id, what, on } => {
                if self.cfg.allow(&id, &what, on) {
                    self.tell_changes();
                }
            }
            Cmd::Invite(guest) => {
                let secret = Key32::random();
                let token = hex::encode(crypto::kdf(&secret, "titip/v2/invite-token").0);
                let hash = hex::encode(Sha256::digest(token));
                self.queue("invite".into(), random_hex::<16>(),
                    json!({"t": "invite", "hash": hash, "ttl": INVITE_TTL_S}));
                (self.emit)(Event::Invite(self.cfg.pairing(&secret)));
                let expires = now_ms() + INVITE_TTL_S * 1000;
                self.invite = Some(Invite { secret, expires, used_by: None, guest });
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
                self.cfg.remove(&id);
                self.tell_changes();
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
        for r in self.routes.values_mut() {
            r.1 = None; // the time without a connection does not count
        }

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
            if self.finish && self.outbox.is_empty() && self.active == 0 {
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
                    self.check_answers();
                    self.publish_addresses();
                }
            }
        }
    }

    /// Reports progress and the result of a transfer that runs beside the connection.
    fn transfer(&self, mut t: Transfer) -> impl Fn(Result<(u64, bool), Result<(Option<PathBuf>, bool), String>>) + use<> {
        let emit = self.emit.clone();
        emit(Event::Transfer(t.clone()));
        t.done = 0;
        move |r| {
            let mut t = t.clone();
            match r {
                Ok((done, direct)) => (t.done, t.direct) = (done, Some(direct)),
                Err(Ok((path, direct))) => {
                    (t.done, t.path, t.direct, t.state) = (t.size, path, Some(direct), Progress::Done);
                }
                Err(Err(why)) => t.state = Progress::Failed(why),
            }
            emit(Event::Transfer(t));
        }
    }

    fn send_file(&mut self, path: PathBuf, to: Option<String>, dir: Option<String>) {
        let to: Vec<String> = self.cfg.peers().map(|d| d.id.clone())
            .filter(|d| to.as_ref().is_none_or(|t| t == d) && self.cfg.perm(d).files).collect();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let failed = |why: String| Transfer { id: random_hex::<16>(), name: name.clone(), incoming: false,
            size: 0, done: 0, state: Progress::Failed(why), path: Some(path.clone()),
            note: String::new(), can_cancel: false, direct: None };
        if to.is_empty() {
            return (self.emit)(Event::Transfer(failed("no device exchanges files with this one".into())));
        }
        let (f, http) = match Outgoing::new(path.clone()).and_then(|f| Ok((Arc::new(f), Http::new(&self.cfg)?))) {
            Ok(x) => x,
            Err(e) => return (self.emit)(Event::Transfer(failed(format!("{e:#}")))),
        };
        let Some(own) = self.own.upgrade() else { return };
        let offer = self.lan.as_ref().map(|l| (l.offer(f.clone(), &to), self.offers.clone()));
        let report = self.transfer(Transfer { id: f.id.clone(), name: f.name.clone(), incoming: false,
            size: f.size, done: 0, state: Progress::Active, path: Some(f.path.clone()),
            note: String::new(), can_cancel: false, direct: None });
        self.active += 1;
        tokio::spawn(async move {
            // First directly, then through the relay for those that did not take it.
            let mut to = to;
            if let Some((offer, turn)) = offer {
                let _turn = turn.acquire_owned().await;
                let _ = own.send(Cmd::Offer { file: f.clone(), to: to.clone(), dir: dir.clone() });
                let start = tokio::time::Instant::now().into_std();
                loop {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let taken = offer.taken();
                    let waits = |t: &lan::Taken| t.result.is_none() && match t.last {
                        Some(last) => last.elapsed() < OFFER_STALL,
                        None => start.elapsed() < OFFER_START,
                    };
                    if !taken.values().any(waits) {
                        to.retain(|d| taken.get(d).is_none_or(|t| t.result != Some(true)));
                        break;
                    }
                    if let Some(n) = taken.values().filter(|t| waits(t)).map(|t| t.bytes).min().filter(|&n| n > 0) {
                        report(Ok((n, true)));
                    }
                }
            }
            let direct = to.is_empty();
            let r = if direct { Ok(()) } else {
                http.upload(&f.path, &f.id, &f.key, &to, f.size, |n| report(Ok((n, false)))).await
            };
            report(Err(r.as_ref().map(|()| (Some(f.path.clone()), direct)).map_err(|e| format!("{e:#}"))));
            let _ = own.send(Cmd::Uploaded { ok: r.is_ok().then_some((f, to, dir)) });
        });
    }

    fn receive_file(&mut self, message: &str, file: String, name: String, size: u64, key: Key32, direct: bool) {
        // The id becomes part of a path and a URL.
        if file.len() != 32 || !file.bytes().all(|b| b.is_ascii_hexdigit()) {
            return;
        }
        let (Some(own), Ok(http)) = (self.own.upgrade(), self.source(direct)) else { return };
        self.fetching.remove(&file);
        let report = self.transfer(Transfer { id: file.clone(), name: name.clone(), incoming: true,
            size, done: 0, state: Progress::Active, path: None, note: String::new(), can_cancel: false, direct: None });
        let (dir, message) = (self.dir.clone(), message.to_owned());
        let relay = self.announced(direct);
        self.active += 1;
        tokio::spawn(async move {
            let r = http.download(&dir, &name, &file, &key, size, |n| report(Ok((n, direct)))).await;
            if let Some(relay) = relay.filter(|_| r.is_ok()) {
                relay.drop_file(&file).await;
            }
            let done = r.as_ref().map_or_else(|e| e.is::<Gone>(), |_| true);
            report(Err(r.map(|p| (Some(p), direct)).map_err(|e| format!("{e:#}"))));
            let _ = own.send(Cmd::Downloaded { message, done });
        });
    }

    /// Repeated until the inviting device answers with a roster.
    fn ask_to_join(&mut self) {
        let (Some(invite), Some(host)) = (self.cfg.invite, self.cfg.peers().next()) else { return };
        let host = host.id.clone();
        let Some(me) = self.cfg.devices.iter().find(|d| d.id == self.cfg.device) else { return };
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
                // Refused changes are not tried again either.
                if let Some(d) = purpose.strip_prefix("approve-").or(purpose.strip_prefix("remove-")) {
                    self.cfg.untold.retain(|x| x != d);
                    self.save();
                } else if t == "ack" && purpose.starts_with("roster-") && !self.leaving {
                    self.cfg.told = self.telling.clone();
                    self.save();
                }
                if t == "err" {
                    eprintln!("relay refused {purpose}: {}", s("code"));
                } else if purpose == "clip" {
                    self.clip = None;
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
                    match crypto::open_message(&self.cfg, id, s("from"), s("body"), s("key")) {
                        // These are never stored and come often, so they are not worth remembering.
                        Ok(p @ (Plain::Ask { .. } | Plain::Answer { .. } | Plain::Progress { .. }
                            | Plain::Check {} | Plain::Route { .. })) => {
                            return self.on_message(id, s("from"), p);
                        }
                        r => r.map(|p| self.on_message(id, s("from"), p)),
                    }
                };
                match r {
                    Ok(()) => {
                        self.seen.push_back(id.to_owned());
                        if self.seen.len() > SEEN { self.seen.pop_front(); }
                    }
                    Err(e) => eprintln!("ignored a message: {e:#}"),
                }
            }
            _ => {}
        }
    }

    fn on_message(&mut self, id: &str, from: &str, p: Plain) {
        match p {
            Plain::Clip { ts, text } => {
                if self.cfg.perm(from).clipboard && now_ms().saturating_sub(ts) <= CLIP_TTL_S * 1000 {
                    (self.emit)(Event::Clip { id: id.into(), ts, text });
                }
            }
            // What was asked for is always welcome.
            Plain::File { file, lan, .. } if !self.cfg.perm(from).files && !self.fetching.contains_key(&file)
                && !self.jobs.iter().any(|j| j.has(&file)) => {
                if let Ok(http) = self.source(lan) {
                    tokio::spawn(async move { http.drop_file(&file).await });
                }
            }
            Plain::File { file, size, key, bundle: true, lan, .. } => self.receive_bundle(from, file, size, key, lan),
            Plain::File { file, name, size, key, lan, .. } => self.receive_file(id, file, name, size, key, lan),
            Plain::Offered { file, ok } => {
                if let Some(l) = &self.lan {
                    l.answered(&file, from, ok);
                }
            }
            // Computers only serve files directly so far; they do not fetch them.
            Plain::Offer { file, .. } => {
                self.queue_live(format!("offered-{file}"), from, &Plain::Offered { file, ok: false });
            }
            Plain::Lan { .. } => {}
            // This computer never connects to another device by itself.
            Plain::Check {} => self.queue_live(format!("route-{from}"), from, &Plain::Route { lan: false, phone: false }),
            Plain::Route { lan, phone } => {
                (self.emit)(Event::Phone { device: from.into(), phone });
                self.set_route(from, if lan && self.lan.is_some() { Route::Lan } else { Route::Relay });
            }
            // A guest only speaks for itself: it can leave, or change its name.
            Plain::Roster { devices, .. } if self.cfg.peers().any(|d| d.id == from && d.guest) => {
                match devices.iter().find(|d| d.id == from) {
                    None => self.cfg.merge(vec![], vec![from.into()]),
                    Some(new) => {
                        // Every member does the same, so the entries stay equal.
                        let (name, rev) = (clean_name(&new.name), new.rev);
                        let Some(d) = self.cfg.devices.iter_mut()
                            .find(|d| d.id == from && d.name != name && rev > d.rev) else { return };
                        (d.name, d.rev) = (name, d.rev + 1);
                    }
                }
                self.save();
                self.emit_devices();
            }
            Plain::Roster { v, devices, removed } => {
                if self.cfg.invite.is_some() {
                    // The first one replaces the little that is known about the inviting device.
                    if !devices.iter().any(|d| d.id == self.cfg.device) {
                        return;
                    }
                    self.cfg.invite = None;
                    self.cfg.told = Config::roster_id(&devices, removed.as_deref().unwrap_or_default());
                    (self.cfg.version, self.cfg.devices, self.cfg.removed) = (v, devices, removed.unwrap_or_default());
                    self.save();
                    self.emit_devices();
                    let name = self.cfg.peers().next().map(|d| d.name.clone());
                    return (self.emit)(Event::Joined(name.unwrap_or_default()));
                }
                let removed = match removed {
                    Some(r) => r,
                    None if v <= self.cfg.version => return,
                    None => self.cfg.peers().map(|d| d.id.clone())
                        .filter(|id| !devices.iter().any(|d| d.id == *id)).collect(),
                };
                let (theirs, before) = (Config::roster_id(&devices, &removed), self.cfg.roster());
                self.cfg.merge(devices, removed);
                self.cfg.version = self.cfg.version.max(v);
                let now = self.cfg.roster();
                if now == theirs {
                    self.cfg.told = now.clone(); // the sender has told everybody
                } else if now != self.cfg.told && !self.cfg.is_guest() {
                    self.queue_roster(); // the sender did not know everything
                }
                self.save();
                if now != before {
                    self.renew_clip();
                    self.emit_devices();
                }
            }
            Plain::Answer { req, done, answer } => {
                let Some(open) = self.asking.get_mut(&req).filter(|a| a.0 == from) else { return };
                if done {
                    self.asking.remove(&req);
                    self.answered(req, answer);
                } else {
                    open.1 = now_ms() + ANSWER_MS;
                }
            }
            Plain::Progress { files, lan } => {
                for (file, done) in files {
                    if let Some((_, t, news)) = self.fetching.get_mut(&file).filter(|f| f.0 == from) {
                        *news = now_ms();
                        (t.done, t.state) = (done.min(t.size), Progress::Waiting);
                        t.direct = lan.get(&file).copied().or(t.direct);
                        (self.emit)(Event::Transfer(t.clone()));
                    } else if let Some(i) = self.jobs.iter().position(|j| j.on == from && j.has(&file)) {
                        self.jobs[i].direct = lan.get(&file).copied().or(self.jobs[i].direct);
                        self.jobs[i].uploaded(&file, done, now_ms());
                        self.show_job(i, Progress::Active, None, "");
                    }
                }
            }
            Plain::Refused { file, error } => {
                if self.jobs.iter().any(|j| j.on == from && j.has(&file)) {
                    self.batch_failed(&file, &error, 5);
                } else if self.fetching.get(&file).is_some_and(|f| f.0 == from) {
                    let (_, mut t, _) = self.fetching.remove(&file).unwrap();
                    t.state = Progress::Failed(error);
                    (self.emit)(Event::Transfer(t));
                }
            }
            // Only phones let others see their files.
            Plain::Ask { req, .. } => {
                let answer = json!({"error": "This device does not share its files."});
                self.queue_live(format!("answer-{req}"), from, &Plain::Answer { req, done: true, answer });
            }
            Plain::Fetch { file, .. } => {
                let error = "This device does not share its files.".into();
                self.queue_live(format!("refused-{file}"), from, &Plain::Refused { file, error });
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
            let name = clean_name(&name);
            let i = self.invite.as_mut().unwrap();
            i.used_by = Some(from.into());
            let guest = i.guest;
            self.cfg.devices.push(Device { id: from.into(), name: name.clone(), public, guest, clip: None, rev: 0 });
            self.cfg.version += 1;
            self.save();
            self.queue(format!("approve-{from}"), random_hex::<16>(),
                json!({"t": "approve", "device": from, "guest": guest}));
            self.emit_devices();
            (self.emit)(Event::Joined(name));
        }
        self.queue_roster();
        Ok(())
    }
}
