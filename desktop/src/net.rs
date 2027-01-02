//! The relay connection: reconnects by itself, resends what was not accepted yet, and keeps
//! the roster up to date.
use crate::{
    keys, browse::{self, Shares},
    config::{Config, Device, Key32, Perm, random_hex},
    crypto::{self, Plain, State},
    files::{MAX_FILE, MAX_IMAGE, Picture, Gone, Http, Outgoing},
    folder::{self, Job},
    lan::{self, Lan},
    near::Near,
    notes::Note,
    share::{Places, Share},
};
use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::{Notify, Semaphore, oneshot}, sync::mpsc::{UnboundedReceiver, UnboundedSender, WeakUnboundedSender, unbounded_channel}, time::timeout};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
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
/// The relay is not needed for a file that came directly, so this does not hold it up when it cannot be reached.
const CONFIRM: Duration = Duration::from_secs(4);
/// How long another device may be silent after it was asked for something.
const ANSWER_MS: u64 = 12_000;
const FETCH_MS: u64 = 45_000;
/// How long to wait for a device to take a file directly, before it starts and between two parts.
const OFFER_START: Duration = Duration::from_secs(4);
const OFFER_START_IMAGE: Duration = Duration::from_millis(1500);
const OFFER_STALL: Duration = Duration::from_secs(12);
/// The same for a file that is too large for the relay.
const LARGE_START: Duration = Duration::from_secs(10);
const LARGE_STALL: Duration = Duration::from_secs(80);
/// How long a device may take to say how it is connected.
const CHECK_MS: u64 = 8000;
/// A question to a computer nearby goes through the relay after this.
const DIRECT_ANSWER: Duration = Duration::from_secs(10);
const ADDRESS_TTL_S: u64 = 24 * 3600;
/// When the relay has not confirmed a message after this, it also goes directly.
const UNCONFIRMED_MS: u64 = 3000;
/// How long a device counts as cut off from the relay after it sent something directly.
const CUT_OFF_MS: u64 = 60_000;
const SEEN: usize = 1000;
/// How old a change may be when it arrives.
const CHANGE_MS: u64 = 120_000;
/// A key that arrives later than this would surprise everybody.
const PRESS_MS: u64 = 10_000;
/// A question that was refused because of the time is asked again if it is not older than this.
const AGAIN: Duration = Duration::from_secs(4);
const SILENT: &str = "The device does not answer. It may be offline, or need a newer Titip.";

/// How files get to another device now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Route {
    Lan,
    Relay,
    Offline,
}

/// Where a file waits for this computer.
#[derive(Clone, Copy, PartialEq)]
enum At {
    Relay,
    /// On its own file server, where the other device has put it.
    Here,
    /// On the file server of the other computer.
    There,
}

/// Why another device is looked for on the local network.
#[derive(Clone, Copy)]
pub enum Then {
    /// It has asked.
    Answer,
    /// It has just answered through the relay.
    Show,
    Nothing,
}

/// Lets only one task at a time save a file, and remembers whether that was done: it can come
/// directly and through the relay.
type Turn = Arc<tokio::sync::Mutex<bool>>;

pub enum Cmd {
    Clip(String),
    /// To one device, whether or not it is part of the shared clipboard.
    ClipTo { to: String, text: String },
    /// The same for a picture, to one device or to the shared clipboard.
    Image { path: PathBuf, format: String, to: Option<String> },
    /// Answered with `Event::Invite`.
    /// `true` for a device of somebody else, which `InviteAs` can still change.
    Invite(bool),
    InviteAs(bool),
    CancelInvite,
    Remove(String),
    Role { id: String, guest: bool },
    /// What this device shares with another one: "clipboard", "files", "browse" or "readonly".
    Allow { id: String, what: String, on: bool },
    /// Stop once the relay has accepted everything.
    Finish,
    /// Let the devices that may browse this computer see a folder, or not any more.
    Share(PathBuf),
    Unshare(PathBuf),
    /// Which shared folders a device may see, or all.
    ShowOnly { id: String, folders: Option<Vec<PathBuf>> },
    /// Send a file to one device, or to all others. A device that can be browsed saves it in `dir`.
    SendFile { path: PathBuf, to: Option<String>, dir: Option<String> },
    /// Ask a device about its files. Answered with `Event::Answer`.
    Ask { on: String, req: String, ask: Value },
    /// For the checks: shows a notification on another computer, as a phone does.
    #[cfg(debug_assertions)]
    Note { to: String, note: Note },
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
    /// Use another address of the relay, and tell the others.
    Move(String),
    /// What came out when the new address was tried. `tell` if it was entered here.
    Moved { url: String, got: Result<(), String>, tell: bool },
    /// Leave the group. Answered with `Event::Left`.
    Leave,
    /// From a device on the local network.
    /// `cut_off` if the sender may not be able to use the relay.
    Message { from: String, id: String, text: String, cut_off: bool },
    /// Whether a device got a message directly.
    Delivered { to: String, id: String, ok: bool },
    /// A phone waits for news on the local network.
    Linked,
    /// The same, for something that is answered at once.
    Question { from: String, id: String, text: String, reply: oneshot::Sender<String> },
    /// Find out how each device is connected.
    Check,
    /// Use the local network when possible.
    Lan(bool),
    Places(Places),
    /// From the client's own transfer tasks.
    Offer { file: Arc<Outgoing>, to: Vec<String>, dir: Option<String> },
    /// `to` are the devices that did not take it directly, and `near` whether it was put on the one that is left.
    /// The relay has begun to take a file, and its recipients can already fetch it.
    Uploading { file: Arc<Outgoing>, to: Vec<String>, dir: Option<String> },
    /// `told`: the recipients have heard of it.
    Uploaded { file: Arc<Outgoing>, to: Vec<String>, dir: Option<String>, near: bool, ok: bool, told: bool },
    /// Whether a file that was offered has been fetched.
    Taken { from: String, file: String, ok: bool, bundle: bool },
    /// Whether a device can be reached directly.
    Near { device: String, ok: bool, then: Then },
    /// A question that was not answered directly.
    AskAgain { on: String, p: Plain },
    Downloaded { message: String, done: bool },
    BundleProgress { file: String, bytes: u64 },
    Unpacked { file: String, got: Result<Vec<usize>, String> },
    Worked { req: String, answer: Value },
    /// A file that another device asked for can be sent, or not.
    Serve { to: String, file: String, got: Result<Outgoing, String> },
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
    /// Whether devices nearby can be reached although the relay cannot.
    Local(bool),
    /// The relay does not know this device. Retrying soon will not help.
    Rejected,
    Clip { id: String, ts: u64, from: String, text: String, secret: bool },
    /// Without `id`, the relay has not told about it yet.
    Image { id: String, ts: u64, from: String, path: PathBuf, format: String },
    /// A clip that was already here has this id on the relay.
    Seen(String),
    Sent,
    /// The relay has accepted everything.
    Idle,
    /// The pairing code for one new device.
    Invite(String),
    /// Another device joined through this one, or this device was accepted by the group.
    Joined(String),
    /// All members, after any change.
    Devices { me: Device, others: Vec<(Device, Perm)>, shares: Vec<PathBuf>, only: BTreeMap<String, Vec<PathBuf>> },
    /// How files reach a device now. Only sent when it changes.
    Route { device: String, route: Route },
    /// A device can be browsed, or not.
    Phone { device: String, phone: bool, computer: bool, state: State },
    Transfer(Transfer),
    /// How it goes with the mouse and keyboard of this computer on another one.
    Mouse { device: String, how: &'static str },
    /// A notification of a phone is new, has changed or is gone.
    Note { from: String, note: Note },
    /// `direct` if it came over the local network.
    Answer { req: String, answer: Value, direct: bool },
    Left,
    /// The address of the relay is another one now. `here` if it was entered on this computer.
    Moved { url: String, here: bool },
    MoveFailed(String),
}

pub fn now_ms() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    // Lets the end-to-end checks have a clock that is wrong by some milliseconds.
    #[cfg(debug_assertions)]
    if let Some(n) = std::env::var("TITIP_CLOCK").ok().and_then(|n| n.parse().ok()) { return now.saturating_add_signed(n) }
    now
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

/// An open question to another device.
struct Asking {
    on: String,
    /// When to give up.
    until: u64,
    /// To ask again if the clocks differ, and since when, unless that was done already.
    again: Option<(Value, Instant)>,
    /// The question, unless its answer comes back on the same request.
    open: Option<Plain>,
}

/// A refusal because of the time, with the own time, so that the other device can correct its question.
fn wrong_time(why: &str) -> Value { json!({ "error": why, "now": now_ms() }) }

/// A question that is being worked on.
struct Working {
    by: String,
    /// Open while the device waits for the answer on the local network.
    reply: Option<oneshot::Sender<String>>,
}

/// A file on its way to a device that asked for it.
struct Serving {
    by: String,
    done: u64,
    direct: Option<bool>,
}

pub type Emit = Arc<dyn Fn(Event) + Send + Sync>;

fn file_slot(id: &str) -> String {
    format!("file-{}", &id[..27])
}

/// The id becomes part of a path and a URL.
fn is_file_id(file: &str) -> bool {
    file.len() == 32 && file.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reports progress and the result of a transfer that runs beside the connection.
fn transfer(emit: Emit, mut t: Transfer) -> impl Fn(Result<(u64, bool), Result<(Option<PathBuf>, bool), String>>) {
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
        t.can_cancel &= t.state == Progress::Active;
        emit(Event::Transfer(t));
    }
}

/// Something for the relay that it has not accepted yet.
struct Frame {
    id: String,
    text: String,
    since: u64,
    /// For a message: its content, and the devices that get it.
    body: Value,
    keys: Vec<(String, Value)>,
    /// The devices that got it directly, and those it is on its way to.
    got: HashSet<String>,
    trying: HashSet<String>,
}

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// Whether it is worth trying the relay at once because of this, instead of waiting for the next time.
fn is_urgent(c: &Cmd) -> bool {
    matches!(c, Cmd::Clip(_) | Cmd::ClipTo { .. } | Cmd::Image { .. } | Cmd::Invite(_) | Cmd::Remove(_) | Cmd::Role { .. }
        | Cmd::Allow { .. } | Cmd::SendFile { .. } | Cmd::Fetch { .. } | Cmd::FetchFolder { .. } | Cmd::Rename(_) | Cmd::Moved { .. } | Cmd::Leave | Cmd::Finish)
}

/// The last messages that came directly.
fn came_directly() -> Vec<String> {
    crate::config::dir().ok().and_then(|d| std::fs::read(d.join("seen.json")).ok())
        .and_then(|s| serde_json::from_slice(&s).ok()).unwrap_or_default()
}

fn remember_direct(change: impl FnOnce(&mut Vec<String>)) {
    let old = came_directly();
    let mut ids = old.clone();
    change(&mut ids);
    ids.drain(..ids.len().saturating_sub(100));
    if ids != old && let Err(e) = crate::config::write_private("seen.json", &serde_json::to_vec(&ids).unwrap()) {
        eprintln!("cannot remember a message: {e:#}");
    }
}

pub struct Client {
    cfg: Config,
    /// Connected to the relay.
    online: bool,
    local: bool,
    /// When the regular work was done last.
    ticked: u64,
    /// When a device last sent something directly because it may not reach the relay.
    cut_off: HashMap<String, u64>,
    /// Frames the relay has not accepted yet. A newer frame for the same purpose replaces an older one.
    outbox: BTreeMap<String, Frame>,
    invite: Option<Invite>,
    seen: VecDeque<String>,
    removed: bool,
    finish: bool,
    /// The connection is to be made anew, because the relay has another address.
    moving: bool,
    leaving: bool,
    active: usize, // running transfers
    asking: HashMap<String, Asking>,
    /// How far the clocks of other devices are ahead of this one, if that got in the way.
    clocks: HashMap<String, i64>,
    /// Files asked for: the device, the state, and when it last gave news.
    fetching: HashMap<String, (String, Transfer, u64)>,
    jobs: Vec<Job>,
    lan: Option<Lan>,
    near: Near,
    mouse: Share,
    places: Places,
    saving: HashMap<String, Turn>,
    /// The addresses the others know, and since when.
    published: Option<(Vec<String>, u64)>,
    /// What is being sent to the shared clipboard.
    clip: Option<Plain>,
    /// The picture that was copied last, unless a text came after it, and the one that the relay keeps.
    newest: Option<String>,
    kept: Option<String>,
    /// Pictures that wait for a connection.
    unsent: Vec<Arc<Outgoing>>,
    /// The roster that was sent last.
    telling: String,
    /// How each device is connected, and since when it has not answered a check.
    routes: HashMap<String, (Option<Route>, Option<u64>)>,
    /// The answer that is being handled came over the local network.
    near_answer: bool,
    offers: Arc<Semaphore>, // the phone takes two files at a time
    shares: Arc<Shares>,
    /// For the devices that may see only some of them.
    limited: BTreeMap<String, Arc<Shares>>,
    working: HashMap<String, Working>,
    /// Changes that must not be made twice, with their answers.
    changed: VecDeque<(String, Option<Value>)>,
    /// The answers to the last keys and movements.
    pressed: VecDeque<(String, Value)>,
    serving: Arc<Mutex<HashMap<String, Serving>>>,
    serves: Arc<Semaphore>,
    /// Large files take long, so the others do not wait for them.
    large: Arc<Semaphore>,
    /// Parts of a folder that came another way while this computer still tried to get them directly.
    /// They are used, or dropped, after that.
    late: HashMap<String, (String, u64, Key32, At)>,
    /// To stop files that are on their way out.
    sending: HashMap<String, Arc<Notify>>,
    pictures: Arc<Semaphore>,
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
        let mut client = Client {
            shares: Arc::new(Shares::new(&cfg.shares)),
            limited: BTreeMap::new(), // filled below, before anybody can ask
            working: HashMap::new(),
            changed: VecDeque::new(),
            pressed: VecDeque::new(),
            serving: Arc::default(),
            serves: Arc::new(Semaphore::new(3)),
            large: Arc::new(Semaphore::new(1)),
            late: HashMap::new(),
            sending: HashMap::new(),
            pictures: Arc::new(Semaphore::new(4)),
            near: Near::load(&cfg),
            cfg,
            online: false,
            local: false,
            ticked: 0,
            cut_off: HashMap::new(),
            outbox: BTreeMap::new(),
            invite: None,
            seen: came_directly().into_iter().chain(last_seen).collect(),
            removed: false,
            finish: false,
            moving: false, leaving: false,
            active: 0,
            asking: HashMap::new(),
            clocks: HashMap::new(),
            fetching: HashMap::new(),
            jobs: vec![],
            lan: None, mouse: Share::new(), places: Places::default(),
            saving: HashMap::new(),
            published: None,
            routes: HashMap::new(),
            clip: None,
            newest: None,
            kept: None,
            unsent: vec![],
            telling: String::new(),
            near_answer: false,
            offers: Arc::new(Semaphore::new(2)),
            dir,
            cmds: Some(rx),
            own: tx.downgrade(),
            emit,
        };
        client.limit();
        (client, tx)
    }

    /// Runs until `Cmd::Finish`, or until the sender from `new` is dropped.
    pub async fn run(mut self) {
        let mut cmds = self.cmds.take().expect("run is called once");
        browse::clean();
        if self.cfg.create.is_none() && self.cfg.invite.is_none()
            && (!self.cfg.untold.is_empty() || self.cfg.told != self.cfg.roster()) {
            self.tell_changes();
        }
        self.emit_devices();
        let mut failures = 0u32;
        loop {
            (self.emit)(Event::Connecting);
            let r = match self.connect(&mut cmds).await {
                Ok(Some(ws)) => {
                    failures = 0;
                    self.set_online(true);
                    self.session(ws, &mut cmds).await
                }
                Ok(None) => return,
                Err(e) => Err(e),
            };
            self.set_online(false);
            if std::mem::take(&mut self.moving) { continue }
            let mut wait = match r {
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
            let began = now_ms();
            while !wait.is_zero() {
                if self.is_finished() { return }
                let step = wait.min(Duration::from_secs(1));
                let before = now_ms();
                tokio::select! {
                    c = cmds.recv() => match c {
                        Some(c) => {
                            let urgent = is_urgent(&c);
                            self.command(c);
                            // But not again and again.
                            if urgent && now_ms() > began + 1000 { break }
                            if urgent { wait = wait.min(Duration::from_secs(1)) }
                        }
                        None => return,
                    },
                    _ = tokio::time::sleep(step) => {}
                }
                self.offline_work();
                let passed = Duration::from_millis(now_ms().saturating_sub(before)).min(Duration::from_secs(3600));
                wait = wait.saturating_sub(passed);
            }
        }
    }

    fn is_finished(&self) -> bool {
        self.finish && self.outbox.is_empty() && self.active == 0
    }

    fn set_online(&mut self, on: bool) {
        self.online = on;
        if let Some(l) = &self.lan { l.set_online(on) }
        self.go_direct();
        self.tell_local();
    }

    /// Says whether devices nearby can be reached while the relay cannot.
    fn tell_local(&mut self) {
        let local = !self.online && self.lan.as_ref().is_some_and(|l|
            self.cfg.peers().any(|d| l.is_linked(&d.id) || self.near.now(&d.id).is_some()));
        if std::mem::replace(&mut self.local, local) != local {
            (self.emit)(Event::Local(local));
        }
    }

    /// What is done all the time, also without the relay.
    fn offline_work(&mut self) {
        if now_ms().saturating_sub(self.ticked) >= TICK.as_millis() as u64 {
            self.ticked = now_ms();
            self.check_answers();
            self.tell_progress();
            self.publish_addresses();
            let peers: Vec<_> = self.cfg.peers().map(|d| d.id.clone()).filter(|d| self.near.knows(d)).collect();
            for d in peers {
                self.look_near(&d, Then::Nothing);
            }
            self.sweep_links();
        }
        self.go_direct();
        self.tell_local();
    }

    fn sweep_links(&mut self) {
        for (to, id) in self.lan.as_ref().map(Lan::sweep).unwrap_or_default() {
            self.delivered(&to, &id, false);
        }
    }

    /// Sends messages to devices nearby when they may not come through the relay. They keep their ids,
    /// so a device that gets one both ways ignores the second one.
    fn go_direct(&mut self) {
        let Some(lan) = &self.lan else { return };
        let now = now_ms();
        for f in self.outbox.values_mut() {
            for (to, key) in &f.keys {
                let cut_off = !self.online || now > f.since + UNCONFIRMED_MS || lan.is_cut_off(to)
                    || self.cut_off.get(to).is_some_and(|t| now < t + CUT_OFF_MS);
                if !cut_off || f.got.contains(to) || f.trying.contains(to) {
                    continue;
                }
                let mut text = json!({ "body": f.body, "key": key });
                if lan.is_linked(to) {
                    text["from"] = self.cfg.device.clone().into();
                    lan.post(to, &f.id, text.to_string());
                } else if let (Some(http), Some(own)) = (self.near.now(to), self.own.upgrade()) {
                    let (near, to, id) = (self.near.clone(), to.clone(), f.id.clone());
                    tokio::spawn(async move {
                        let ok = http.once(reqwest::Method::POST, &format!("deliver/{id}"), text.to_string().into_bytes(), DIRECT_ANSWER).await.is_ok();
                        if ok { near.worked(&to) } else { near.failed(&to) }
                        let _ = own.send(Cmd::Delivered { to, id, ok });
                    });
                } else {
                    continue;
                }
                f.trying.insert(to.clone());
            }
        }
    }

    fn delivered(&mut self, to: &str, id: &str, ok: bool) {
        let Some((purpose, f)) = self.outbox.iter_mut().find(|(_, f)| f.id == id) else { return };
        f.trying.remove(to);
        // The relay keeps these for devices that come later.
        if !ok || !f.got.insert(to.into()) || purpose.starts_with("roster-") || purpose.starts_with("lan-") {
            return;
        }
        let (purpose, all) = (purpose.clone(), f.keys.iter().all(|(d, _)| f.got.contains(d)));
        if f.got.len() == 1 && (purpose == "clip" || purpose.starts_with("one-")) {
            (self.emit)(Event::Sent);
        }
        if all {
            self.outbox.remove(&purpose);
            if purpose == "clip" { self.clip = None }
            if self.outbox.is_empty() { (self.emit)(Event::Idle) }
        }
    }

    /// Tells the others where this computer can be reached, when that has changed.
    fn publish_addresses(&mut self) {
        #[allow(unused_mut)]
        let mut urls: Vec<_> = match &self.lan {
            Some(l) => lan::addresses().iter().map(|a| format!("http://{a}:{}", l.port)).collect(),
            None => vec![],
        };
        // For the check of how long a phone looks at addresses that do not answer.
        #[cfg(debug_assertions)]
        if let Ok(dead) = std::env::var("TITIP_DEAD") { urls.splice(0..0, dead.split(' ').map(String::from)); }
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

    /// Only among the devices of one person.
    fn takes_notes(&self, from: &str) -> bool {
        let p = self.cfg.perm(from);
        p.notes && !p.guest && !self.cfg.is_guest()
    }

    fn set_route(&mut self, device: &str, route: Route) {
        let r = self.routes.entry(device.to_owned()).or_default();
        r.1 = None;
        if r.0.replace(route) != Some(route) {
            (self.emit)(Event::Route { device: device.to_owned(), route });
        }
    }

    /// Where a received file is: on the relay, or already on this computer.
    fn source(&self, at: At) -> Result<Http> {
        match &self.lan {
            Some(l) if at == At::Here => Http::lan(&self.cfg, l.port, l.own),
            _ => Http::new(&self.cfg),
        }
    }

    /// The relay also keeps the announcement of a file that was put here, until it is told.
    fn announced(&self, at: At) -> Option<Http> {
        if at == At::Here { Http::new(&self.cfg).ok() } else { None }
    }

    fn turn(&mut self, file: &str) -> Turn {
        if self.saving.len() > SEEN {
            self.saving.retain(|_, t| Arc::strong_count(t) > 1);
        }
        self.saving.entry(file.into()).or_default().clone()
    }

    /// Finds out whether a device can be reached directly, and then says so with `Cmd::Near`.
    fn look_near(&self, device: &str, then: Then) {
        let Some(own) = self.own.upgrade() else { return };
        let (near, device, on) = (self.near.clone(), device.to_owned(), self.lan.is_some());
        tokio::spawn(async move {
            let ok = on && near.find(&device).await.is_some();
            let _ = own.send(Cmd::Near { device, ok, then });
        });
    }

    fn try_address(&self, url: String, tell: bool) {
        let Some(own) = self.own.upgrade() else { return };
        let cfg = self.cfg.clone();
        tokio::spawn(async move {
            let got = Http::check_address(&cfg, &url).await.map_err(|e| format!("{e:#}"));
            let _ = own.send(Cmd::Moved { url, got, tell });
        });
    }

    fn emit_devices(&mut self) {
        self.near.keep(&self.cfg);
        if let Some(l) = &self.lan {
            l.set_group(&self.cfg);
            self.published = None; // a new device needs the addresses too
        }
        self.place();
        let Some(me) = self.cfg.devices.iter().find(|d| d.id == self.cfg.device) else { return };
        (self.emit)(Event::Devices { me: me.clone(),
            others: self.cfg.peers().map(|d| (d.clone(), self.cfg.perm(&d.id))).collect(),
            shares: self.cfg.shares.clone(), only: self.cfg.only.clone() });
    }

    /// Connects the mouse to the computers that have a place, if they are nearby.
    fn place(&self) {
        if self.lan.is_none() { return self.mouse.clear() }
        let emit = self.emit.clone();
        self.mouse.set(&self.cfg, &self.near, &self.places, Arc::new(move |id, how| emit(Event::Mouse { device: id.into(), how })));
    }

    fn save(&self) {
        if let Err(e) = self.cfg.save() {
            eprintln!("cannot save the config: {e:#}");
        }
    }

    /// Keep a frame until the relay accepts it. `session` sends it.
    fn queue(&mut self, purpose: String, id: String, mut frame: Value) {
        frame["id"] = id.clone().into();
        let keys = if frame["t"] == "msg" && purpose != "join" { frame["keys"].as_object().cloned().unwrap_or_default() } else { Default::default() };
        self.outbox.insert(purpose, Frame { id, text: frame.to_string(), since: now_ms(), body: frame["body"].clone(),
            keys: keys.into_iter().collect(), got: HashSet::new(), trying: HashSet::new() });
        self.go_direct();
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
        let late: Vec<_> = self.asking.iter().filter(|(_, a)| now > a.until).map(|(r, _)| r.clone()).collect();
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
        self.ask_once(on, req, ask.clone(), Some((ask, Instant::now())));
    }

    fn ask_once(&mut self, on: &str, req: String, ask: Value, again: Option<(Value, Instant)>) {
        self.asking.insert(req.clone(), Asking { on: on.to_owned(), until: now_ms() + ANSWER_MS, again, open: None });
        let ts = now_ms().saturating_add_signed(self.clocks.get(on).copied().unwrap_or(0));
        let p = Plain::Ask { req: req.clone(), ts, ask };
        let way = self.near.now(on).filter(|_| self.lan.is_some());
        let (Some(http), Some(own)) = (way, self.own.upgrade()) else {
            if self.lan.is_some() && self.near.knows(on) {
                self.look_near(on, Then::Nothing); // for the next time
            }
            return self.ask_open(&req, on, p);
        };
        let id = random_hex::<16>();
        let (body, keys) = crypto::seal_message(&self.cfg, &id, &p, Some(&[on.to_owned()]));
        let text = json!({ "body": body, "key": keys.get(on) }).to_string();
        let (near, on) = (self.near.clone(), on.to_owned());
        tokio::spawn(async move {
            let got = http.once(reqwest::Method::POST, &format!("ask/{id}"), text.into_bytes(), DIRECT_ANSWER).await;
            let answer = got.ok().and_then(|a| String::from_utf8(a).ok());
            let id = answer.as_ref().and_then(|a| Some(serde_json::from_str::<Value>(a).ok()?["id"].as_str()?.to_owned()));
            let _ = own.send(match (answer, id) {
                (Some(text), Some(id)) => {
                    near.worked(&on);
                    Cmd::Message { from: on, id, text, cut_off: false }
                }
                _ => {
                    near.failed(&on);
                    Cmd::AskAgain { on, p }
                }
            });
        });
    }

    fn ask_open(&mut self, req: &str, on: &str, p: Plain) {
        self.queue_live(format!("ask-{req}"), on, &p);
        if let Some(a) = self.asking.get_mut(req) { a.open = Some(p) }
    }

    /// The relay does not keep answers, so one can be lost when the question went directly before this computer
    /// was connected, or when the connection broke. The other device does nothing twice for the same question.
    fn ask_open_again(&mut self) {
        let open: Vec<_> = self.asking.iter().filter(|(r, _)| !self.outbox.contains_key(&format!("ask-{r}")))
            .filter_map(|(r, a)| Some((r.clone(), a.on.clone(), a.open.clone()?))).collect();
        for (req, on, p) in open {
            self.queue_live(format!("ask-{req}"), &on, &p);
        }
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

    fn receive_bundle(&mut self, from: &str, file: String, size: u64, key: Key32, at: At) {
        let (Some(own), Ok(http)) = (self.own.upgrade(), self.source(at)) else { return };
        let (relay, direct) = (self.announced(at), at != At::Relay);
        let mut job = self.jobs.iter_mut().find(|j| j.on == from && j.has(&file));
        let Some((part, to)) = job.as_mut().and_then(|j| { let a = j.arrived(&file)?; j.direct = Some(direct); Some(a) }) else {
            if job.is_some() && at != At::There {
                self.late.insert(file, (from.to_owned(), size, key, at));
                return;
            }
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
        let (near, from) = (self.near.clone(), from.to_owned());
        tokio::spawn(async move {
            let progress = |bytes| drop(own.send(Cmd::BundleProgress { file: file.clone(), bytes }));
            if at == At::There {
                let got = match near.find(&from).await {
                    Some(http) => http.download_to(&part, &file, &key, size, progress).await,
                    None => Err(anyhow::anyhow!("no way there")),
                };
                let ok = got.is_ok();
                // Before the files are written, which can take long: the other device must not send them again meanwhile.
                let _ = own.send(Cmd::Taken { from: from.clone(), file: file.clone(), ok, bundle: true });
                if ok {
                    let got = folder::unpack(&part, &to).map_err(|e| format!("{e:#}"));
                    let _ = own.send(Cmd::Unpacked { file: file.clone(), got });
                } else {
                    near.failed(&from);
                }
                let _ = std::fs::remove_file(part);
                return;
            }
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

    /// Where a device may save a file that is meant for a folder of this computer.
    fn folder_for(&self, from: &str, dir: Option<&str>) -> Option<PathBuf> {
        let p = self.cfg.perm(from);
        dir.filter(|_| p.browse && !p.readonly).and_then(|d| self.shares_for(from).folder(d))
    }

    /// What a device can see here, if it may see anything.
    fn shares_for(&self, id: &str) -> Arc<Shares> {
        if !self.cfg.only.contains_key(id) { return self.shares.clone() }
        self.limited.get(id).cloned().unwrap_or_else(|| Arc::new(self.shares.only(&[])))
    }

    /// Why a device cannot see the files here, if so.
    fn refusal(&self, from: &str) -> Option<String> {
        let me = self.cfg.devices.iter().find(|d| d.id == self.cfg.device).map(|d| d.name.as_str()).unwrap_or_default();
        if !self.cfg.perm(from).browse {
            Some(format!("This device may not see the files on “{me}” yet. Open Titip there, and turn on \
                “Browse files” in the settings of this device."))
        } else if self.shares.is_empty() {
            Some(format!("“{me}” shares no folders yet. Open Titip there, and add one under Shared folders."))
        } else if self.shares_for(from).is_empty() {
            Some(format!("“{me}” shares no folder with this device. Open Titip there, and choose some in the settings of this device."))
        } else {
            None
        }
    }

    fn on_ask(&mut self, from: &str, req: String, ts: u64, ask: Value, reply: Option<oneshot::Sender<String>>) {
        if ask["what"] == "control" {
            let answer = self.on_control(from, &req, ts, &ask);
            return self.give(from, req, answer, reply);
        }
        if ask["what"] == "ring" {
            return self.give(from, req, json!({ "error": "Only phones can ring." }), reply);
        }
        if ask["what"] == "note" {
            #[cfg(debug_assertions)] // `titip note` stands in for a phone
            if std::env::var_os("TITIP_PHONE").is_some() {
                println!("asked: {ask}");
                if ask["do"] == "list" && std::env::var("TITIP_PHONE").is_ok_and(|v| v == "deaf") {
                    // Loses the first question, also when that is sent again.
                    static LOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
                    if *LOST.get_or_init(|| req.clone()) == req { return }
                    let note = json!({ "id": "l", "ts": now_ms(), "app": "Chat", "title": "Lena", "text": "Later", "actions": [] });
                    return self.give(from, req, json!({ "notes": [note] }), reply);
                }
                return self.give(from, req, json!({}), reply);
            }
            return self.give(from, req, json!({ "error": "Only phones show their notifications elsewhere." }), reply);
        }
        if let Some(why) = self.refusal(from) {
            return self.give(from, req, json!({ "error": why }), reply);
        }
        if ask["what"] == "change" {
            // It can arrive again, and deleting twice can hit a newer file.
            if let Some((_, answer)) = self.changed.iter().find(|c| c.0 == req) {
                if let Some(a) = answer.clone() {
                    self.give(from, req, a, reply);
                }
                return;
            }
            if now_ms().abs_diff(ts) > CHANGE_MS {
                let why = "Nothing was changed, because the clocks of the two devices differ.";
                return self.give(from, req, wrong_time(why), reply);
            }
            self.changed.push_back((req.clone(), None));
            if self.changed.len() > SEEN { self.changed.pop_front(); }
        }
        // Asked again, because the connection was new.
        if let Some(w) = self.working.get_mut(&req).filter(|w| w.by == from) {
            if reply.is_some() { w.reply = reply }
            return;
        }
        let Some(own) = self.own.upgrade() else { return };
        self.working.insert(req.clone(), Working { by: from.into(), reply });
        let (shares, readonly) = (self.shares_for(from), self.cfg.perm(from).readonly);
        let turn = (ask["what"] == "pictures").then(|| self.pictures.clone());
        tokio::spawn(async move {
            let _turn = match turn { Some(t) => t.acquire_owned().await.ok(), None => None };
            let answer = tokio::task::spawn_blocking(move || shares.answer(&ask, readonly)).await
                .unwrap_or_else(|_| json!({ "error": "This did not work" }));
            let _ = own.send(Cmd::Worked { req, answer });
        });
    }

    /// Presses a key for another device. The same press can arrive directly and through the relay.
    fn on_control(&mut self, from: &str, req: &str, ts: u64, ask: &Value) -> Value {
        let key = ask["key"].as_str().unwrap_or_default();
        let (p, pointer) = (self.cfg.perm(from), key == "pointer");
        if !(if pointer { p.pointer } else { p.control }) {
            let me = self.cfg.devices.iter().find(|d| d.id == self.cfg.device).map(|d| d.name.as_str()).unwrap_or_default();
            return json!({ "error": format!("This device may not control “{me}” yet. Open Titip there, and turn on \
                “{}” in the settings of this device.", if pointer { "Touchpad and keyboard" } else { "Control slides and music" }) });
        }
        if let Some(a) = self.pressed.iter().find(|c| c.0 == req) {
            return a.1.clone();
        }
        if now_ms().abs_diff(ts) > PRESS_MS {
            return wrong_time("The key came too late, so it was not pressed. If this happens every time, the clocks of the two devices differ.");
        }
        let answer = match if pointer { keys::point(ask["acts"].as_array().map_or(&[], |a| a)) } else { keys::press(key) } {
            Ok(app) => json!({ "app": app, "windows": cfg!(not(target_os = "macos")) }),
            Err(e) => json!({ "error": e }),
        };
        // Kept apart from the changes, which must not be pushed out by the many movements of a finger.
        self.pressed.push_back((req.into(), answer.clone()));
        if self.pressed.len() > SEEN { self.pressed.pop_front(); }
        answer
    }

    /// Answers a question, directly if the device still waits for that.
    fn give(&mut self, to: &str, req: String, answer: Value, reply: Option<oneshot::Sender<String>>) {
        let p = Plain::Answer { req: req.clone(), done: true, answer };
        if let Some(reply) = reply {
            let id = random_hex::<16>();
            let (body, keys) = crypto::seal_message(&self.cfg, &id, &p, Some(&[to.to_owned()]));
            if reply.send(json!({ "id": id, "body": body, "key": keys.get(to) }).to_string()).is_ok() {
                if cfg!(debug_assertions) {
                    eprintln!("answered directly");
                }
                return;
            }
        }
        self.queue_live(format!("answer-{req}"), to, &p);
    }

    fn on_fetch(&mut self, from: &str, file: String, path: String, items: Option<folder::Wanted>) {
        if !is_file_id(&file) || self.serving.lock().unwrap().contains_key(&file) {
            return;
        }
        if let Some(error) = self.refusal(from) {
            return self.queue_live(format!("refused-{file}"), from, &Plain::Refused { file, error });
        }
        let Some(own) = self.own.upgrade() else { return };
        self.serving.lock().unwrap().insert(file.clone(), Serving { by: from.into(), done: 0, direct: None });
        let (shares, to) = (self.shares_for(from), from.to_owned());
        tokio::task::spawn_blocking(move || {
            let got = match items {
                Some(items) => shares.bundle(&path, &items, &file),
                None => shares.file(&path, &file),
            }.map_err(|e| e.to_string());
            let _ = own.send(Cmd::Serve { to, file, got });
        });
    }

    /// Says how far everything is that others wait for. What waits for its turn must not look lost.
    fn tell_progress(&mut self) {
        let mut news: BTreeMap<String, (BTreeMap<String, u64>, BTreeMap<String, bool>)> = BTreeMap::new();
        for (file, s) in self.serving.lock().unwrap().iter() {
            let n = news.entry(s.by.clone()).or_default();
            n.0.insert(file.clone(), s.done);
            if let Some(d) = s.direct { n.1.insert(file.clone(), d); }
        }
        for (by, (files, lan)) in news {
            self.queue_live(format!("progress-{by}"), &by, &Plain::Progress { files, lan });
        }
        let working: Vec<_> = self.working.iter().map(|(r, w)| (r.clone(), w.by.clone())).collect();
        for (req, by) in working {
            self.queue_live(format!("working-{req}"), &by, &Plain::Answer { req, done: false, answer: Value::Null });
        }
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

    fn sharing(&self) -> Vec<String> {
        self.cfg.peers().map(|d| d.id.clone()).filter(|d| self.cfg.perm(d).clipboard).collect()
    }

    fn queue_clip(&mut self, p: Plain) {
        let to = self.sharing();
        if !to.is_empty() {
            self.queue_message("clip".into(), CLIP_TTL_S, &p, Some(&to));
            self.clip = Some(p);
        }
    }

    /// Something else was copied, so what came before is not wanted any more.
    fn new_clip(&mut self, picture: Option<String>) {
        self.outbox.remove("clip");
        self.clip = None;
        self.newest = picture;
        self.unsent.retain(|f| f.image.as_ref().is_some_and(|p| p.one));
        if let Some(old) = self.kept.take() { self.forget_file(old) }
    }

    /// Takes a file off the relay.
    /// Tells the recipients where they get a file.
    fn tell_file(&mut self, f: &Outgoing, to: &[String], dir: Option<String>, near: bool) {
        let p = Plain::File { file: f.id.clone(), name: f.name.clone(), size: f.size, key: f.key, dir,
            bundle: f.bundle, lan: near };
        self.queue_message(file_slot(&f.id), FILE_TTL_S, &p, Some(to));
    }

    fn forget_file(&self, file: String) {
        if let Ok(http) = Http::new(&self.cfg) {
            tokio::spawn(async move { http.drop_file(&file).await });
        }
    }

    fn send_image(&mut self, path: PathBuf, format: String, to: Option<String>) {
        let one = to.is_some();
        let to = match to {
            Some(d) => self.cfg.peers().filter(|p| p.id == d).map(|p| p.id.clone()).collect(),
            None => self.sharing(),
        };
        let f = match Outgoing::new(path) {
            Ok(f) if !to.is_empty() && f.size <= MAX_IMAGE => f,
            Ok(_) => return,
            Err(e) => return eprintln!("cannot send a picture: {e:#}"),
        };
        if !one { self.new_clip(Some(f.id.clone())) }
        let image = Some(Picture { ts: now_ms(), format, to: to.clone(), one });
        self.deliver(Arc::new(Outgoing { image, ..f }), to, None, false);
    }

    /// A picture has arrived where the others can get it, so they are told.
    fn image_sent(&mut self, f: &Outgoing, i: &Picture, near: bool, on_relay: bool) {
        if !i.one && self.newest.as_ref() != Some(&f.id) {
            if on_relay { self.forget_file(f.id.clone()) }
            return;
        }
        let p = Plain::Image { ts: i.ts, file: f.id.clone(), size: f.size, key: f.key, format: i.format.clone(),
            one: i.one, lan: near, offer: false };
        if i.one {
            let to = &i.to[0];
            self.queue_message(format!("one-{}-{}", &self.cfg.device[..13], &to[..13]), CLIP_TTL_S, &p, Some(&i.to));
        } else {
            // Also to those that have it, because it replaces the last clip on the relay.
            if on_relay { self.kept = Some(f.id.clone()) }
            self.queue_clip(p);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn receive_image(&mut self, id: &str, from: &str, ts: u64, file: String, size: u64, key: Key32, format: String, at: At) {
        let (Some(own), Ok(http)) = (self.own.upgrade(), self.source(at)) else { return };
        let ext = if format == "image/jpeg" { "jpg" } else { "png" };
        let (turn, near, emit, relay) = (self.turn(&file), self.near.clone(), self.emit.clone(), self.announced(at));
        let (id, from) = (id.to_owned(), from.to_owned());
        self.active += 1;
        tokio::spawn(async move {
            let mut saved = turn.lock().await;
            let get = async {
                let http = if at == At::There { near.find(&from).await.context("no way there")? } else { http.clone() };
                let dir = crate::history::dir()?;
                let (part, path) = (dir.join(format!("{file}.part")), dir.join(format!("{file}.{ext}")));
                let got = http.download_to(&part, &file, &key, size, |_| {}).await;
                if got.is_err() { let _ = std::fs::remove_file(&part); }
                got?;
                std::fs::rename(part, &path)?;
                anyhow::Ok(path)
            };
            // The relay has another id for the same picture than the offer had.
            let seen = if at == At::There { String::new() } else { id.clone() };
            let mut done = true;
            if *saved {
                if !seen.is_empty() { emit(Event::Seen(seen)) }
            } else {
                match get.await {
                    Ok(path) => {
                        *saved = true;
                        if cfg!(debug_assertions) {
                            eprintln!("picture {}", if at == At::Relay { "through the relay" } else { "over the local network" });
                        }
                        emit(Event::Image { id: seen, ts, from: from.clone(), path, format });
                    }
                    Err(e) => {
                        // Gone means that there is something newer.
                        done = e.is::<Gone>();
                        if !done { eprintln!("cannot get a picture: {e:#}") }
                    }
                }
            }
            if at == At::There {
                if !*saved { near.failed(&from) }
                let _ = own.send(Cmd::Taken { from: from.clone(), file: file.clone(), ok: *saved, bundle: false });
                done = true;
            } else if *saved {
                http.drop_file(&file).await;
                if let Some(relay) = relay { let _ = timeout(CONFIRM, relay.drop_file(&file)).await; }
            }
            let _ = own.send(Cmd::Downloaded { message: id, done });
        });
    }

    /// A text that has not been sent yet was encrypted for the devices that shared the clipboard before.
    fn renew_clip(&mut self) {
        if let (Some(_), Some(p)) = (self.outbox.remove("clip"), self.clip.take()) {
            self.queue_clip(p);
        }
    }

    fn queue_roster(&mut self) {
        let p = Plain::Roster { v: self.cfg.version, devices: self.cfg.devices.clone(),
            removed: Some(self.cfg.removed.clone()) };
        self.telling = self.cfg.roster();
        self.queue_message(format!("roster-{}", self.cfg.device), ROSTER_TTL_S, &p, None);
    }

    fn limit(&mut self) {
        self.limited = self.cfg.only.iter().map(|(id, f)| (id.clone(), Arc::new(self.shares.only(f)))).collect();
    }

    fn shares_changed(&mut self) {
        self.shares = Arc::new(Shares::new(&self.cfg.shares));
        self.limit();
        self.save();
        self.emit_devices();
    }

    fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Finish => self.finish = true,
            Cmd::ReceiveIn(dir) => self.dir = dir,
            Cmd::Check => self.check_routes(),
            Cmd::Message { from, id, text, cut_off } => {
                let v: Value = serde_json::from_str(&text).unwrap_or_default();
                let s = |k: &str| v[k].as_str().unwrap_or_default();
                if cut_off {
                    self.cut_off.insert(from.clone(), now_ms());
                }
                self.near_answer = true;
                self.take(&id, &from, s("body"), s("key"));
                self.near_answer = false;
            }
            Cmd::Delivered { to, id, ok } => {
                self.delivered(&to, &id, ok);
                self.go_direct();
            }
            Cmd::Linked => {
                self.go_direct();
                self.tell_local();
            }
            Cmd::Question { from, id, text, reply } => {
                let v: Value = serde_json::from_str(&text).unwrap_or_default();
                let s = |k: &str| v[k].as_str().unwrap_or_default();
                match crypto::open_message(&self.cfg, &id, &from, s("body"), s("key")) {
                    Ok(Plain::Ask { req, ts, ask }) => self.on_ask(&from, req, ts, ask, Some(reply)),
                    Ok(_) => {}
                    Err(e) => eprintln!("ignored a question: {e:#}"),
                }
            }
            Cmd::Near { device, ok, then: Then::Answer } => {
                let state = match crate::battery::read() {
                    Some((level, plugged)) if !self.cfg.perm(&device).guest => State { battery: Some(level), plugged, ..State::default() },
                    _ => State::default(),
                };
                let state = State { notes: self.takes_notes(&device), at: Some(crate::config::address_id(&self.cfg.relay)), ..state };
                #[cfg(debug_assertions)]
                if std::env::var("TITIP_PHONE").is_ok_and(|v| v == "deaf") {
                    let state = State { notes: true, since: 1, ..state };
                    return self.queue_live(format!("route-{device}"), &device, &Plain::Route { lan: ok, phone: true, control: false, state });
                }
                self.queue_live(format!("route-{device}"), &device, &Plain::Route { lan: ok, phone: true, control: true, state });
            }
            Cmd::Near { device, ok, then: Then::Show } => self.set_route(&device, if ok { Route::Lan } else { Route::Relay }),
            Cmd::Near { .. } => {
                self.go_direct();
                self.tell_local();
            }
            Cmd::AskAgain { on, p } => {
                if let Plain::Ask { req, .. } = &p && self.asking.contains_key(req) {
                    self.ask_open(&req.clone(), &on, p);
                }
            }
            Cmd::Taken { from, file, ok, bundle } => {
                if bundle && !ok {
                    self.active -= 1; // otherwise `Unpacked` has counted it
                    if let Some(j) = self.jobs.iter_mut().find(|j| j.has(&file)) { j.lost(&file, now_ms()) }
                }
                if let Some((from, size, key, at)) = self.late.remove(&file) { self.receive_bundle(&from, file.clone(), size, key, at) }
                self.queue_live(format!("offered-{file}"), &from, &Plain::Offered { file, ok });
            }
            Cmd::Worked { req, answer } => {
                let Some(w) = self.working.remove(&req) else { return };
                self.outbox.remove(&format!("working-{req}"));
                if let Some(c) = self.changed.iter_mut().find(|c| c.0 == req) {
                    c.1 = Some(answer.clone());
                }
                self.give(&w.by, req, answer, w.reply);
            }
            Cmd::Serve { to, file, got } => match got {
                Ok(f) => self.deliver(Arc::new(f), vec![to], None, true),
                Err(error) => {
                    self.serving.lock().unwrap().remove(&file);
                    self.queue_live(format!("refused-{file}"), &to, &Plain::Refused { file, error });
                }
            },
            Cmd::Share(f) => {
                match browse::can_share(&f) {
                    Ok(f) if !self.cfg.shares.contains(&f) => self.cfg.shares.push(f),
                    Ok(_) => return,
                    Err(e) => return eprintln!("not shared: {e:#}"),
                }
                self.shares_changed();
            }
            Cmd::ShowOnly { id, folders } => {
                self.cfg.show_only(&id, folders);
                self.shares_changed();
            }
            Cmd::Unshare(f) => {
                self.cfg.unshare(|x| *x == f);
                self.shares_changed();
            }
            Cmd::Lan(on) => {
                self.lan = None;
                if on {
                    self.lan = Lan::start(&self.cfg, Some(self.own.clone()))
                        .map_err(|e| eprintln!("cannot use the local network: {e:#}")).ok();
                }
                if let Some(l) = &self.lan { l.set_online(self.online) }
                self.publish_addresses();
                self.place();
            }
            Cmd::Places(places) => {
                self.places = places;
                self.place();
            }
            Cmd::Offer { file: f, to, dir } => {
                for d in to {
                    let p = match &f.image {
                        Some(i) => Plain::Image { ts: i.ts, file: f.id.clone(), size: f.size, key: f.key,
                            format: i.format.clone(), one: i.one, lan: false, offer: true },
                        None => Plain::Offer { file: f.id.clone(), name: f.name.clone(), size: f.size, key: f.key,
                            dir: dir.clone(), bundle: f.bundle },
                    };
                    self.queue_live(format!("offer-{}-{d}", f.id), &d, &p);
                }
            }
            Cmd::Move(url) => match crate::config::check_relay(&url) {
                _ if self.cfg.is_guest() => {}
                Ok(url) if url == self.cfg.relay => (self.emit)(Event::MoveFailed("This computer already uses this address.".into())),
                Ok(url) => self.try_address(url, true),
                Err(e) => (self.emit)(Event::MoveFailed(format!("{e:#}"))),
            },
            Cmd::Moved { url, got: Ok(()), tell } => {
                if url == self.cfg.relay { return }
                (self.cfg.relay, self.cfg.moved) = (url.clone(), true);
                self.save();
                if tell {
                    // Kept for devices that are off now.
                    self.queue_message("relay".into(), ROSTER_TTL_S, &Plain::Relay { url: url.clone() }, None);
                }
                self.moving = true;
                (self.emit)(Event::Moved { url, here: tell });
            }
            Cmd::Moved { got: Err(why), tell, .. } => {
                eprintln!("the new address of the relay is not used: {why}");
                if tell { (self.emit)(Event::MoveFailed(why)) }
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
                // Sent after the roster: what is queued first goes first, and then what comes first by purpose.
                self.queue("~leave".into(), random_hex::<16>(),
                    json!({"t": "remove", "device": self.cfg.device}));
            }
            Cmd::SendFile { path, to, dir } => self.send_file(path, to, dir),
            #[cfg(debug_assertions)]
            Cmd::Note { to, note } => self.queue_live(format!("note-{}", note.id), &to, &Plain::Note(note)),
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
                if let Some(s) = self.sending.get(&id) { s.notify_one() }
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
            Cmd::Uploading { file, to, dir } => self.tell_file(&file, &to, dir, false),
            Cmd::Uploaded { file: f, to, dir, near, ok, told } => {
                self.active -= 1;
                self.sending.remove(&f.id);
                if let Some(i) = &f.image {
                    if ok {
                        self.image_sent(&f, i, near, !near && !to.is_empty());
                    } else if (i.one || self.newest.as_ref() == Some(&f.id)) && now_ms() < i.ts + CLIP_TTL_S * 1000 {
                        self.unsent.push(f);
                    }
                } else if told {
                    if !ok { self.outbox.remove(&file_slot(&f.id)); }
                } else if ok && !to.is_empty() {
                    self.tell_file(&f, &to, dir, near);
                }
            }
            Cmd::Downloaded { message, done } => {
                self.active -= 1;
                if !done {
                    // Let the relay announce it again on the next connection.
                    self.seen.retain(|x| *x != message);
                    remember_direct(|ids| ids.retain(|x| *x != message));
                }
            }
            Cmd::Clip(text) => {
                self.new_clip(None);
                self.queue_clip(Plain::Clip { ts: now_ms(), text, one: false, secret: false });
            }
            Cmd::Image { path, format, to } => self.send_image(path, format, to),
            Cmd::ClipTo { to, text } => {
                if self.cfg.peers().any(|d| d.id == to) {
                    let slot = format!("one-{}-{}", &self.cfg.device[..13], &to[..13]);
                    self.queue_message(slot, CLIP_TTL_S, &Plain::Clip { ts: now_ms(), text, one: true, secret: false }, Some(&[to]));
                }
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

    /// Connects to the relay, and goes on with everything else meanwhile. `None` if there is nothing left to do.
    async fn connect(&mut self, cmds: &mut UnboundedReceiver<Cmd>) -> Result<Option<Socket>> {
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
        let mut ws = std::pin::pin!(timeout(IO_TIMEOUT, async move {
            if crate::config::is_cut_off() { return Err(WsError::ConnectionClosed) }
            // Lets the end-to-end check ask something before the relay is connected.
            #[cfg(debug_assertions)]
            if let Some(ms) = std::env::var("TITIP_SLOW_RELAY").ok().and_then(|s| s.parse().ok()) { tokio::time::sleep(Duration::from_millis(ms)).await }
            connect_async(req).await
        }));
        self.offline_work();
        loop {
            tokio::select! {
                r = &mut ws => return Ok(Some(r.context("connect timed out")??.0)),
                c = cmds.recv() => match c {
                    Some(c) => self.command(c),
                    None => return Ok(None),
                },
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
            self.offline_work();
        }
    }

    async fn session(&mut self, ws: Socket, cmds: &mut UnboundedReceiver<Cmd>) -> Result<()> {
        let (mut tx, mut rx) = ws.split();
        if self.cfg.create.take().is_some() {
            self.save();
        }
        (self.emit)(Event::Connected);
        for r in self.routes.values_mut() {
            r.1 = None; // the time without a connection does not count
        }
        self.ask_open_again();
        for f in std::mem::take(&mut self.unsent) {
            let to = f.image.as_ref().map(|i| i.to.clone()).unwrap_or_default();
            self.deliver(f, to, None, false);
        }

        // The answer comes after all stored messages. A text must wait for that, because one of them
        // can say that a device does not share the clipboard any more.
        timeout(IO_TIMEOUT, tx.send(Message::text("ping"))).await??;
        let mut current = false;
        let mut sent = VecDeque::new(); // ids sent on this connection
        let mut tick = tokio::time::interval(TICK);
        // Wall-clock times: monotonic clocks can stop while the computer sleeps.
        let (mut last_tick, mut last_rx, mut last_ping) = (now_ms(), now_ms(), now_ms());
        loop {
            let mut due: Vec<_> =
                self.outbox.iter().filter(|(p, f)| !sent.contains(&f.id) && (current || *p != "clip"))
                    .map(|(_, f)| (f.since, f.id.clone(), f.text.clone())).collect();
            due.sort_by_key(|f| f.0); // others need to know the address before they can use it
            for (_, id, frame) in due {
                timeout(IO_TIMEOUT, tx.send(Message::text(frame))).await??;
                sent.push_back(id);
                if sent.len() > 256 { sent.pop_front(); }
            }
            if self.moving { bail!("the relay has another address") }
            if self.is_finished() {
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
                        Message::Text(t) if t.as_str() == "pong" => current = true,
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
                    if crate::config::is_cut_off() { bail!("no internet in this test"); }
                    if since(last_tick) > TICK * 4 { bail!("woke from sleep"); }
                    if since(last_rx) > DEAD_AFTER { bail!("no answer from relay"); }
                    if since(last_ping) >= PING_EVERY {
                        last_ping = now;
                        timeout(IO_TIMEOUT, tx.send(Message::Ping(Default::default()))).await??;
                    }
                    last_tick = now;
                    self.ask_to_join();
                    self.check_answers();
                    self.tell_progress();
                    self.publish_addresses();
                    self.sweep_links();
                    self.go_direct();
                }
            }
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
        match Outgoing::new(path.clone()) {
            Ok(f) => self.deliver(Arc::new(f), to, dir, false),
            Err(e) => (self.emit)(Event::Transfer(failed(format!("{e:#}")))),
        }
    }

    /// Sends a file: `asked` if the other device has asked for it.
    fn deliver(&mut self, f: Arc<Outgoing>, to: Vec<String>, dir: Option<String>, asked: bool) {
        let (Some(own), Ok(http)) = (self.own.upgrade(), Http::new(&self.cfg)) else { return };
        let near = self.near.clone();
        let large = f.is_large();
        let offer = self.lan.as_ref()
            .map(|l| (l.offer(f.clone(), &to), if large { self.large.clone() } else { self.offers.clone() }));
        // A picture is wanted at once, so it does not wait for files, or long for a device that may be off.
        let quick = f.image.is_some();
        let patience = if quick { OFFER_START_IMAGE } else if large { LARGE_START } else { OFFER_START };
        let stall = if large { LARGE_STALL } else { OFFER_STALL };
        let names: HashMap<String, String> = self.cfg.peers().map(|d| (d.id.clone(), d.name.clone())).collect();
        let nearby = offer.is_some();
        let show = (!f.bundle && f.image.is_none()).then(|| transfer(self.emit.clone(), Transfer { id: f.id.clone(), name: f.name.clone(), incoming: false,
            size: f.size, done: 0, state: Progress::Active, path: Some(f.path.clone()),
            note: String::new(), can_cancel: true, direct: None }));
        let stop = Arc::new(Notify::new());
        if show.is_some() { self.sending.insert(f.id.clone(), stop.clone()); }
        let (serving, id) = (self.serving.clone(), f.id.clone());
        let report = move |r: Result<(u64, bool), Result<(Option<PathBuf>, bool), String>>| {
            if let (Ok((done, direct)), Some(s)) = (&r, serving.lock().unwrap().get_mut(&id)) {
                (s.done, s.direct) = (*done, Some(*direct));
            }
            if let Some(show) = &show { show(r) }
        };
        let (serving, turns) = (self.serving.clone(), asked.then(|| self.serves.clone()));
        self.active += 1;
        tokio::spawn(async move {
            let _turn = match turns { Some(t) => t.acquire_owned().await.ok(), None => None };
            let all = to.clone();
            let told = AtomicBool::new(false);
            // First directly, then through the relay for those that did not take it.
            let work = async {
            let (mut to, mut began) = (to, false);
            if let Some((offer, turn)) = offer {
                let _turn = if quick { None } else { turn.acquire_owned().await.ok() };
                let _ = own.send(Cmd::Offer { file: f.clone(), to: to.clone(), dir: dir.clone() });
                let start = tokio::time::Instant::now().into_std();
                loop {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let taken = offer.taken();
                    let waits = |t: &lan::Taken| t.result.is_none() && match t.last {
                        Some(last) => last.elapsed() < stall,
                        None => start.elapsed() < patience,
                    };
                    if !taken.values().any(waits) {
                        to.retain(|d| taken.get(d).is_none_or(|t| t.result != Some(true)));
                        began = to.iter().any(|d| taken.get(d).is_some_and(|t| t.last.is_some()));
                        break;
                    }
                    if let Some(n) = taken.values().filter(|t| waits(t)).map(|t| t.bytes).min().filter(|&n| n > 0) {
                        report(Ok((n, true)));
                    }
                }
            }
            let direct = to.is_empty();
            let mut put = false;
            // It may not get through to this computer, but the other way round.
            // One that had begun to take a large file could not go on, for example because its disk is full.
            if let (true, [d]) = (nearby && !(large && began), &to[..]) && let Some(http) = near.find(d).await {
                let http = if large { http.patient() } else { http };
                put = http.upload(&f.path, &f.id, &f.key, &to, f.size, || (), |n| report(Ok((n, true)))).await.is_ok();
                if !put { near.failed(d) }
            }
            let r = if direct || put { Ok(()) } else if large {
                let who = to.iter().filter_map(|d| names.get(d)).map(|n| format!("“{n}”")).collect::<Vec<_>>().join(", ");
                Err(anyhow::anyhow!(if began { format!("{who} could not take all of it. Check its connection and its free space.") }
                    else { format!("{who} did not take it. Files over 200 MB need the same network, and the newest Titip there.") }))
            } else {
                let early = || if f.image.is_none() {
                    told.store(true, Ordering::Relaxed);
                    let _ = own.send(Cmd::Uploading { file: f.clone(), to: to.clone(), dir: dir.clone() });
                };
                http.upload(&f.path, &f.id, &f.key, &to, f.size, early, |n| report(Ok((n, false)))).await
            };
            (r, to, put, direct || put)
            };
            let (r, to, put, direct) = tokio::select! {
                r = work => r,
                _ = stop.notified() => {
                    // What is already there would stay for a day.
                    if let [d] = &all[..] && let Some(there) = near.find(d).await {
                        let _ = timeout(CONFIRM, there.once(reqwest::Method::DELETE, &f.id, vec![], CONFIRM)).await;
                    }
                    if !large { let _ = timeout(CONFIRM, http.once(reqwest::Method::DELETE, &f.id, vec![], CONFIRM)).await; }
                    (Err(anyhow::anyhow!("cancelled")), all, false, false)
                }
            };
            report(Err(r.as_ref().map(|()| (Some(f.path.clone()), direct)).map_err(|e| format!("{e:#}"))));
            if f.bundle {
                let _ = std::fs::remove_file(&f.path);
            }
            if let (true, Err(e), Some(d)) = (asked, &r, to.first()) {
                let _ = own.send(Cmd::Serve { to: d.clone(), file: f.id.clone(), got: Err(format!("{e:#}")) });
            }
            serving.lock().unwrap().remove(&f.id);
            let _ = own.send(Cmd::Uploaded { ok: r.is_ok(), file: f, to, dir, near: put, told: told.into_inner() });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn receive_file(&mut self, message: &str, file: String, name: String, size: u64, key: Key32, at: At,
        from: &str, dir: Option<PathBuf>) {
        if !is_file_id(&file) {
            return;
        }
        let (Some(own), Ok(http)) = (self.own.upgrade(), self.source(at)) else { return };
        let (turn, shown) = (self.turn(&file), Transfer { id: file.clone(), name: name.clone(), incoming: true,
            size, done: 0, state: Progress::Active, path: None, note: String::new(), can_cancel: false, direct: None });
        let (dir, message) = (dir.unwrap_or_else(|| self.dir.clone()), message.to_owned());
        self.active += 1;
        if at == At::There {
            let (near, emit, from, asked) = (self.near.clone(), self.emit.clone(), from.to_owned(), self.fetching.contains_key(&file));
            tokio::spawn(async move {
                let mut saved = turn.lock().await;
                if !*saved && let Some(http) = near.find(&from).await {
                    let large = size > MAX_FILE;
                    let http = if large { http.patient() } else { http };
                    let report = transfer(emit.clone(), shown.clone());
                    match http.download(&dir, &name, &file, &key, size, |n| report(Ok((n, true)))).await {
                        Ok(p) => {
                            *saved = true;
                            report(Err(Ok((Some(p), true))));
                        }
                        Err(e) => {
                            eprintln!("not possible directly: {e:#}");
                            near.failed(&from);
                            // Until it comes through the relay.
                            let state = if asked { Progress::Waiting } else if large { Progress::Failed(format!("{e:#}")) } else { Progress::Failed("The direct connection was lost".into()) };
                            emit(Event::Transfer(Transfer { state, ..shown }));
                        }
                    }
                }
                let _ = own.send(Cmd::Taken { from, file, ok: *saved, bundle: false });
                let _ = own.send(Cmd::Downloaded { message, done: true });
            });
            return;
        }
        let (relay, direct, emit) = (self.announced(at), at != At::Relay, self.emit.clone());
        self.fetching.remove(&file);
        tokio::spawn(async move {
            let mut saved = turn.lock().await;
            if *saved {
                http.drop_file(&file).await;
                let _ = own.send(Cmd::Downloaded { message, done: true });
                return;
            }
            let report = transfer(emit, shown);
            let r = http.download(&dir, &name, &file, &key, size, |n| report(Ok((n, direct)))).await;
            if let Some(relay) = relay.filter(|_| r.is_ok()) {
                let _ = timeout(CONFIRM, relay.drop_file(&file)).await;
            }
            *saved = r.is_ok();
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
                    self.outbox.iter().find(|(_, f)| f.id == id).map(|(p, _)| p.clone())
                else { return };
                let told = self.outbox.remove(&purpose).is_some_and(|f| !f.got.is_empty());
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
                } else if purpose == "invite" {
                    // Not earlier: a device that is quick would be refused.
                    if let Some(i) = self.invite.as_mut().filter(|i| i.used_by.is_none()) {
                        i.expires = now_ms() + INVITE_TTL_S * 1000;
                        (self.emit)(Event::Invite(self.cfg.pairing(&i.secret)));
                    }
                } else if purpose == "clip" {
                    self.clip = None;
                    if !told { (self.emit)(Event::Sent) }
                } else if purpose.starts_with("one-") && !told {
                    (self.emit)(Event::Sent);
                }
                if self.outbox.is_empty() {
                    (self.emit)(Event::Idle);
                }
            }
            "msg" => self.take(id, s("from"), s("body"), s("key")),
            _ => {}
        }
    }

    /// A sealed message, through the relay or directly.
    fn take(&mut self, id: &str, from: &str, body: &str, key: &str) {
        if self.seen.iter().any(|x| x == id) || (self.near_answer && key == "join") {
            return;
        }
        let r = if key == "join" {
            self.on_join(id, from, body)
        } else {
            match crypto::open_message(&self.cfg, id, from, body, key) {
                // These are never stored and come often, so they are not worth remembering.
                Ok(p @ (Plain::Ask { .. } | Plain::Answer { .. } | Plain::Progress { .. }
                    | Plain::Check {} | Plain::Route { .. } | Plain::Relay { .. })) => {
                    return self.on_message(id, from, p);
                }
                r => r.map(|p| self.on_message(id, from, p)),
            }
        };
        match r {
            Ok(()) => {
                self.seen.push_back(id.to_owned());
                if self.seen.len() > SEEN { self.seen.pop_front(); }
                if self.near_answer {
                    // The relay may bring it again, perhaps after a restart.
                    remember_direct(|ids| ids.push(id.to_owned()));
                }
            }
            Err(e) => eprintln!("ignored a message: {e:#}"),
        }
    }

    fn on_message(&mut self, id: &str, from: &str, p: Plain) {
        match p {
            Plain::Clip { ts, text, one, secret } => {
                // Somebody else's device cannot put a text here by itself.
                let p = self.cfg.perm(from);
                if (p.clipboard || (one && !p.guest)) && now_ms().saturating_sub(ts) <= CLIP_TTL_S * 1000 {
                    (self.emit)(Event::Clip { id: id.into(), ts, from: from.into(), text, secret });
                }
            }
            Plain::Image { ts, file, size, key, format, one, lan, offer } => {
                let p = self.cfg.perm(from);
                let wanted = (p.clipboard || (one && !p.guest)) && now_ms().saturating_sub(ts) <= CLIP_TTL_S * 1000
                    && is_file_id(&file) && size <= MAX_IMAGE && ["image/png", "image/jpeg"].contains(&format.as_str());
                if offer && !(wanted && self.lan.is_some() && self.near.knows(from)) {
                    self.queue_live(format!("offered-{file}"), from, &Plain::Offered { file, ok: false });
                } else if wanted {
                    let at = if offer { At::There } else if lan { At::Here } else { At::Relay };
                    self.receive_image(id, from, ts, file, size, key, format, at);
                }
            }
            // What was asked for is always welcome.
            Plain::File { file, lan, dir, .. } if !self.cfg.perm(from).files && !self.fetching.contains_key(&file)
                && self.folder_for(from, dir.as_deref()).is_none()
                && !self.jobs.iter().any(|j| j.has(&file)) => {
                if let Ok(http) = self.source(if lan { At::Here } else { At::Relay }) {
                    tokio::spawn(async move { http.drop_file(&file).await });
                }
            }
            Plain::File { file, size, key, bundle: true, lan, .. } => {
                self.receive_bundle(from, file, size, key, if lan { At::Here } else { At::Relay });
            }
            Plain::File { file, name, size, key, lan, dir, .. } => {
                let dir = self.folder_for(from, dir.as_deref());
                self.receive_file(id, file, name, size, key, if lan { At::Here } else { At::Relay }, from, dir);
            }
            Plain::Offered { file, ok } => {
                if let Some(l) = &self.lan {
                    l.answered(&file, from, ok);
                }
            }
            Plain::Offer { file, name, size, key, dir, bundle } => {
                let dir = self.folder_for(from, dir.as_deref());
                // Parts of something that was cancelled are not files.
                let wanted = !bundle && (self.cfg.perm(from).files || dir.is_some() || self.fetching.contains_key(&file));
                let part = self.jobs.iter().any(|j| j.on == from && j.has(&file));
                // Nothing is lost by saying no: it then comes through the relay, or is refused there.
                if !is_file_id(&file) || self.lan.is_none() || !self.near.knows(from) || !(wanted || part) {
                    self.queue_live(format!("offered-{file}"), from, &Plain::Offered { file, ok: false });
                } else if part {
                    self.receive_bundle(from, file, size, key, At::There);
                } else {
                    self.receive_file(id, file, name, size, key, At::There, from, dir);
                }
            }
            Plain::Lan { urls } => {
                self.near.set(&self.cfg, from, &urls);
                if self.lan.is_some() && self.near.knows(from) {
                    self.look_near(from, Then::Nothing); // so that the first file can already go directly
                }
            }
            // Not from somebody else's device. If it does not work now, it comes again with the next connection.
            Plain::Relay { url } => if self.cfg.peers().any(|d| d.id == from && !d.guest) {
                if let Ok(url) = crate::config::check_relay(&url) && url != self.cfg.relay { self.try_address(url, false) }
            },
            Plain::Note(note) => if self.takes_notes(from) {
                (self.emit)(Event::Note { from: from.into(), note: note.trimmed() });
            },
            Plain::Check {} => self.look_near(from, Then::Answer),
            Plain::Route { lan, phone, control, state } => {
                (self.emit)(Event::Phone { device: from.into(), phone, computer: control, state });
                // One direction is enough.
                if !lan && self.lan.is_some() && self.near.knows(from) {
                    return self.look_near(from, Then::Show);
                }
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
                let Some(open) = self.asking.get_mut(&req).filter(|a| a.on == from) else { return };
                if done {
                    let again = self.asking.remove(&req).and_then(|a| a.again);
                    if let Some(theirs) = answer["now"].as_i64() {
                        self.clocks.insert(from.to_owned(), theirs.saturating_sub(now_ms() as i64));
                        // One that was really late must not be carried out even later.
                        if let Some((ask, _)) = again.filter(|(_, since)| since.elapsed() < AGAIN) {
                            return self.ask_once(from, req, ask, None);
                        }
                    }
                    self.answered(req, answer);
                } else {
                    open.until = now_ms() + ANSWER_MS;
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
            Plain::Ask { req, ts, ask } => self.on_ask(from, req, ts, ask, None),
            Plain::Fetch { file, path, items } => self.on_fetch(from, file, path, items),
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
