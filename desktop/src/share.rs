//! One mouse and keyboard for several computers. The pointer leaves this computer over an edge of its screen,
//! and then everything goes to the computer on that side, until the pointer comes back over the same edge.
//! PROTOCOL.md describes what goes over the network. `input` reads and moves the real mouse.
use crate::{
    config::{Config, Key32, random_hex},
    crypto::{kdf, open_bytes, pair_key, seal_bytes},
    hid, lan,
    near::Near,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    sync::{Arc, Condvar, Mutex, MutexGuard, atomic::{AtomicU64, Ordering}, mpsc},
    time::{Duration, Instant},
};

/// How far the pointer is pushed against an edge before it goes over, so that this does not happen by accident.
const PUSH: f64 = 40.0;
const PUSH_BACK: f64 = 15.0;
/// A pause this long starts the push again.
const PAUSE: Duration = Duration::from_millis(400);
/// Corners do something else on many computers.
const CORNER: f64 = 12.0;
const RETRY: Duration = Duration::from_secs(5);
const PING: Duration = Duration::from_secs(1);
const PING_IDLE: Duration = Duration::from_secs(5);
/// Without an answer for this long, the mouse comes back.
const LOST: Duration = Duration::from_secs(3);
/// How long the other side waits for news before it lets go of everything.
const SILENCE: Duration = Duration::from_secs(4);
const SILENCE_IDLE: Duration = Duration::from_secs(20);
const MAX_FRAME: usize = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge { Left, Right, Above, Below }

impl Edge {
    pub fn parse(s: &str) -> Option<Self> {
        serde_json::from_value(s.into()).ok()
    }

    fn opposite(self) -> Self {
        match self { Edge::Left => Edge::Right, Edge::Right => Edge::Left, Edge::Above => Edge::Below, Edge::Below => Edge::Above }
    }

    /// How far a movement goes over this edge.
    pub fn outward(self, x: f64, y: f64) -> f64 {
        match self { Edge::Left => -x, Edge::Right => x, Edge::Above => -y, Edge::Below => y }
    }
}

/// A screen, in the units of the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen { pub x: f64, pub y: f64, pub w: f64, pub h: f64 }

impl Screen {
    fn has(&self, (x, y): (f64, f64)) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn nearest(&self, (x, y): (f64, f64)) -> (f64, f64) {
        (x.clamp(self.x, self.x + self.w - 1.0), y.clamp(self.y, self.y + self.h - 1.0))
    }

    /// Where the side on `edge` is, how long it is, and where it begins.
    fn side(&self, edge: Edge) -> (f64, f64, f64) {
        match edge {
            Edge::Left => (self.x, self.h, self.y),
            Edge::Right => (self.x + self.w, self.h, self.y),
            Edge::Above => (self.y, self.w, self.x),
            Edge::Below => (self.y + self.h, self.w, self.x),
        }
    }
}

/// How far along `edge` the pointer is, from 0 to 1, if it touches that edge and no other screen is behind it.
fn touches(screens: &[Screen], (x, y): (f64, f64), edge: Edge, corner: f64) -> Option<f64> {
    let s = screens.iter().find(|s| s.has((x, y))).or_else(|| screens.iter().find(|s| {
        let n = s.nearest((x, y));
        (n.0 - x).abs() <= 2.0 && (n.1 - y).abs() <= 2.0
    }))?;
    let (at, length, from) = s.side(edge);
    let (across, along) = if matches!(edge, Edge::Left | Edge::Right) { (x, y) } else { (y, x) };
    if (across - at).abs() > 2.0 || along - from < corner || from + length - along < corner { return None }
    let behind = match edge { Edge::Left => (at - 4.0, y), Edge::Right => (at + 4.0, y), Edge::Above => (x, at - 4.0), Edge::Below => (x, at + 4.0) };
    if screens.iter().any(|s| s.has(behind)) { return None }
    Some((along - from) / length)
}

/// Where the pointer comes in over `edge`.
fn entry(screens: &[Screen], edge: Edge, along: f64) -> (f64, f64) {
    let outer = |s: &Screen| { let at = s.side(edge).0; if matches!(edge, Edge::Left | Edge::Above) { -at } else { at } };
    // The first one is the main screen, so it wins if several are as far out.
    let Some(s) = screens.iter().copied().reduce(|a, b| if outer(&b) > outer(&a) { b } else { a }) else { return (0.0, 0.0) };
    let (at, length, from) = s.side(edge);
    let along = from + length * along.clamp(0.0, 1.0);
    s.nearest(match edge { Edge::Left => (at + 1.0, along), Edge::Right => (at - 2.0, along), Edge::Above => (along, at + 1.0), Edge::Below => (along, at - 2.0) })
}

/// Keeps the pointer on the screens.
pub fn stay(screens: &[Screen], from: (f64, f64), to: (f64, f64)) -> (f64, f64) {
    if screens.iter().any(|s| s.has(to)) { return to }
    screens.iter().find(|s| s.has(from)).or(screens.first()).map_or(from, |s| s.nearest(to))
}

#[cfg(any(target_os = "linux", test))]
const FAR: f64 = 30_000.0;

/// Movements after which the pointer is at a known place, wherever it was. It stops at the edges of the screens.
#[cfg(any(target_os = "linux", test))]
pub fn find(screens: &[Screen]) -> (Vec<(f64, f64)>, (f64, f64)) {
    let go = |p: (f64, f64), by: (f64, f64)| stay(screens, p, (p.0 + by.0, p.1 + by.1));
    // The last corner, because the first one opens something in GNOME.
    let mut way = vec![(FAR, FAR)];
    let mut places: Vec<_> = screens.iter().map(|s| s.nearest(way[0])).collect();
    let mut steps = vec![(FAR, 0.0), (0.0, FAR), (-FAR, 0.0), (0.0, -FAR)];
    for s in screens { steps.extend([(s.w / 2.0, 0.0), (-s.w / 2.0, 0.0), (0.0, s.h / 2.0), (0.0, -s.h / 2.0)]) }
    // Brings two of them together at a time.
    while let Some(&other) = places.iter().find(|p| **p != places[0]) {
        let mut seen = vec![((places[0], other), 0, (0.0, 0.0))]; // and from where, with which step
        let mut i = 0;
        let met = loop {
            let Some(&((a, b), ..)) = seen.get(i).filter(|_| seen.len() < 5000) else { break None };
            if a == b { break Some(i) }
            for &s in &steps {
                let next = (go(a, s), go(b, s));
                if !seen.iter().any(|x| x.0 == next) { seen.push((next, i, s)) }
            }
            i += 1;
        };
        let Some(mut i) = met else { break };
        let mut part = vec![];
        while i > 0 { part.push(seen[i].2); i = seen[i].1 }
        part.reverse();
        for p in &mut places { for s in &part { *p = go(*p, *s) } }
        way.extend(part);
    }
    (way, places.first().copied().unwrap_or_default())
}

/// What the mouse and the keyboard of this computer do.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Did {
    /// By this much, and with a button held if true.
    Move(f64, f64, bool),
    /// The content moves by this much, in points.
    Scroll(f64, f64),
    /// Left, right, middle, and then the others.
    Button(u8, bool),
    Key(u16, bool),
}

/// What one computer tells the other. Some of these in a row make a frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Msg {
    /// The first one from the computer that is controlled.
    Hello { os: String, ready: bool },
    /// The pointer comes in over this edge.
    Enter { edge: Edge, at: f64 },
    Move(f64, f64),
    Scroll(f64, f64),
    Button(u8, bool),
    Key(u16, bool),
    Leave,
    Ping,
    Pong,
    /// The pointer went back over the edge where it came in. Without `at`, somebody else took over.
    Out { at: Option<f64> },
}

const OS: &str = if cfg!(target_os = "macos") { "mac" } else if cfg!(windows) { "windows" } else { "linux" };

/// Counts the frames in one direction, so that none can be repeated or left out.
struct Seal { key: Key32, from: &'static str, n: u64 }

impl Seal {
    fn aad(&mut self) -> String {
        self.n += 1;
        format!("titip/v2/input|{}|{}", self.from, self.n)
    }

    fn write(&mut self, to: &mut impl Write, all: &[Msg]) -> Result<()> {
        let aad = self.aad();
        let sealed = seal_bytes(&self.key, &aad, &serde_json::to_vec(all)?);
        let mut frame = u16::try_from(sealed.len())?.to_be_bytes().to_vec();
        frame.extend(sealed);
        Ok(to.write_all(&frame)?)
    }

    fn read(&mut self, from: &mut impl Read) -> Result<Vec<Msg>> {
        let mut n = [0; 2];
        from.read_exact(&mut n)?;
        let mut sealed = vec![0; u16::from_be_bytes(n) as usize];
        if sealed.len() > MAX_FRAME { bail!("too long") }
        from.read_exact(&mut sealed)?;
        let aad = self.aad();
        let all: Vec<serde_json::Value> = serde_json::from_slice(&open_bytes(&self.key, &aad, &sealed)?)?;
        // A newer version may know more.
        Ok(all.into_iter().filter_map(|m| serde_json::from_value(m).ok()).collect())
    }
}

/// Both choose a part, so an old connection that somebody recorded is of no use.
fn seals(pair: &Key32, theirs: &str, ours: &str) -> (Seal, Seal) {
    let key = kdf(pair, &format!("titip/v2/input|{theirs}|{ours}"));
    (Seal { key, from: "controls", n: 0 }, Seal { key, from: "controlled", n: 0 })
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The mouse and the keyboard, or a file and a screen that does not exist in the tests.
mod pad {
    use super::*;
    use crate::input;

    static TEST: Mutex<(f64, f64)> = Mutex::new((500.0, 400.0));

    fn test() -> Option<std::ffi::OsString> { std::env::var_os("TITIP_KEYS") }

    fn note(what: std::fmt::Arguments) -> bool {
        let Some(f) = test() else { return false };
        let _ = std::fs::OpenOptions::new().append(true).create(true).open(f).and_then(|mut f| writeln!(f, "{what}"));
        true
    }

    pub fn ready() -> bool { test().is_some() || input::ready() }

    /// Why this computer cannot share its mouse now.
    pub fn blocked() -> Option<&'static str> {
        if test().is_some() { return None }
        #[cfg(target_os = "linux")]
        return input::blocked();
        #[cfg(not(target_os = "linux"))]
        (!input::ready()).then_some("here")
    }

    /// Whether the user has to allow it first. Only Linux asks that late.
    pub fn asking() -> bool {
        #[cfg(target_os = "linux")]
        return test().is_none() && input::asking();
        #[cfg(not(target_os = "linux"))]
        false
    }

    pub fn screens() -> Vec<Screen> {
        static SEEN: Mutex<Option<(Instant, Vec<Screen>)>> = Mutex::new(None);
        if test().is_some() { return vec![Screen { x: 0.0, y: 0.0, w: 1000.0, h: 800.0 }] }
        let mut seen = lock(&SEEN);
        if let Some((at, s)) = &*seen && at.elapsed() < Duration::from_secs(2) { return s.clone() }
        let s = input::screens();
        *seen = Some((Instant::now(), s.clone()));
        s
    }

    pub fn position() -> (f64, f64) { if test().is_some() { *lock(&TEST) } else { input::position() } }

    pub fn go(to: (f64, f64), buttons: &BTreeSet<u8>) {
        if note(format_args!("at {:.0} {:.0}", to.0, to.1)) { *lock(&TEST) = to } else { input::go(to, buttons.first().copied()) }
    }

    /// How many units of the pointer are a point at this place.
    pub fn scale(at: (f64, f64)) -> f64 {
        if test().is_none() { return input::scale(at) }
        std::env::var("TITIP_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0)
    }

    pub fn button(n: u8, down: bool) { if !note(format_args!("button {n} {down}")) { input::button(n, down) } }
    pub fn scroll(x: f64, y: f64) { if !note(format_args!("scroll {x:.0} {y:.0}")) { input::scroll(x, y) } }
    pub fn key(hid: u16, down: bool) { if !note(format_args!("key {hid:x} {down}")) { let _ = input::key(hid, down); } }
    pub fn held() -> Vec<u16> { if test().is_some() { vec![] } else { input::held() } }

    /// Takes the mouse and the keyboard away from this computer, or gives them back with the pointer at `to`.
    pub fn grab(on: bool, to: (f64, f64)) {
        if note(format_args!("{}", if on { "grabbed" } else { "given back" })) { if !on { *lock(&TEST) = to } } else { input::grab(on, to) }
    }

    /// Begins or ends to watch the mouse.
    pub fn watch(on: bool) {
        if test().is_none() { return if on { input::start() } else { input::stop() } }
        if !cfg!(debug_assertions) { return }
        static ONCE: std::sync::Once = std::sync::Once::new();
        let Some(from) = std::env::var_os("TITIP_MOUSE").filter(|_| on) else { return };
        // Each new line in this file is something the user does.
        ONCE.call_once(|| drop(std::thread::spawn(move || {
            let mut done = 0;
            loop {
                let all = std::fs::read_to_string(&from).unwrap_or_default();
                for l in all.lines().skip(done) {
                    done += 1;
                    let Ok(d) = serde_json::from_str::<Did>(l) else { eprintln!("not understood: {l}"); continue };
                    let mut at = position();
                    if let Did::Move(x, y, _) = d { at = stay(&screens(), at, (at.0 + x, at.1 + y)) }
                    if !did(d, at) { *lock(&TEST) = at }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        })));
    }
}

// ---- The computer with the mouse ----

/// A computer that can be reached now.
struct Other {
    id: String,
    edge: Edge,
    swap: bool,
    speed: f64,
    send: mpsc::Sender<Msg>,
}

struct Engine {
    others: Vec<Other>,
    /// The one that has the mouse now, and where the pointer left.
    active: Option<(String, Edge, f64)>,
    pushed: (f64, Option<Instant>),
    /// Keys that were held here before. Their end belongs here, too.
    before: HashSet<u16>,
    keys: HashSet<u16>,
    buttons: HashSet<u8>,
}

static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);

impl Engine {
    fn enter(&mut self, i: usize, at: f64) {
        let o = &self.others[i];
        if o.send.send(Msg::Enter { edge: o.edge.opposite(), at }).is_err() { return }
        self.active = Some((o.id.clone(), o.edge, at));
        (self.pushed, self.before) = ((0.0, None), pad::held().into_iter().collect());
        self.keys.clear();
        self.buttons.clear();
        pad::grab(true, (0.0, 0.0));
    }

    /// Gives the mouse back to this computer.
    fn leave(&mut self, at: Option<f64>, tell: bool) {
        let Some((id, edge, left)) = self.active.take() else { return };
        if tell && let Some(o) = self.others.iter().find(|o| o.id == id) { let _ = o.send.send(Msg::Leave); }
        pad::grab(false, entry(&pad::screens(), edge, at.unwrap_or(left)));
    }

    fn did(&mut self, d: Did, at: (f64, f64)) -> bool {
        let Some((id, ..)) = &self.active else {
            let Did::Move(x, y, dragging) = d else { return false };
            if dragging || self.others.is_empty() { self.pushed = (0.0, None); return false }
            let screens = pad::screens();
            let over = self.others.iter().enumerate().find_map(|(i, o)| {
                let by = o.edge.outward(x, y);
                let along = o.edge.outward(y, x).abs(); // mostly along the edge is no push
                (by > 0.0 && by >= along * 0.5).then(|| touches(&screens, at, o.edge, CORNER)).flatten().map(|a| (i, by, a))
            });
            let Some((i, by, along)) = over else { self.pushed = (0.0, None); return false };
            // The way to the edge is no push.
            let before = self.pushed.1.filter(|t| t.elapsed() < PAUSE).map(|_| self.pushed.0 + by);
            self.pushed = (before.unwrap_or(0.0), Some(Instant::now()));
            if self.pushed.0 >= PUSH { self.enter(i, along) }
            return self.active.is_some();
        };
        let Some(o) = self.others.iter().find(|o| o.id == *id) else { self.leave(None, false); return false };
        let msg = match d {
            Did::Move(x, y, _) => Msg::Move(x * o.speed, y * o.speed),
            Did::Scroll(x, y) => Msg::Scroll(x, y),
            Did::Button(n, down) => {
                if down { self.buttons.insert(n); } else if !self.buttons.remove(&n) { return false }
                Msg::Button(n, down)
            }
            Did::Key(k, down) => {
                if down { self.before.remove(&k); self.keys.insert(k); } else {
                    self.keys.remove(&k);
                    if self.before.remove(&k) { return false }
                }
                let held = |is: fn(u16) -> bool| self.keys.iter().chain(&self.before).any(|k| is(*k));
                if down && k == hid::ESCAPE && held(hid::is_control) && held(hid::is_alt) { self.leave(None, true); return true }
                Msg::Key(if o.swap { hid::swapped(k) } else { k }, down)
            }
        };
        if o.send.send(msg).is_err() { self.leave(None, false) }
        true
    }
}

fn engine<T>(f: impl FnOnce(&mut Engine) -> T) -> T {
    f(lock(&ENGINE).get_or_insert_with(|| Engine { others: vec![], active: None, pushed: (0.0, None), before: HashSet::new(), keys: HashSet::new(), buttons: HashSet::new() }))
}

/// `input` tells what the user does, and where the pointer is. True means that it is not for this computer.
pub fn did(d: Did, at: (f64, f64)) -> bool {
    engine(|e| e.did(d, at))
}

/// Where the pointer ends up. Windows says where it would be without the edges.
#[cfg(windows)]
pub fn lands(from: (f64, f64), to: (f64, f64)) -> (f64, f64) {
    stay(&pad::screens(), from, to)
}

/// The edges that lead to another computer now.
#[cfg(target_os = "linux")]
pub fn edges() -> Vec<Edge> {
    if is_used() { return vec![] }
    engine(|e| e.others.iter().map(|o| o.edge).collect())
}

/// Whether another computer uses this one.
#[cfg(target_os = "linux")]
pub fn is_used() -> bool {
    lock(&GUEST).as_ref().is_some_and(|g| g.edge.is_some())
}

/// Whether another computer has the mouse.
#[cfg(target_os = "linux")]
pub fn is_away() -> bool {
    engine(|e| e.active.is_some())
}

/// The system stopped telling what the user does, for example because the screen is locked.
pub fn interrupted() {
    engine(|e| e.leave(None, true));
}

/// A computer that should get the mouse when the pointer goes over an edge.
#[derive(Clone)]
struct Wanted { edge: Edge, key: Key32, room: String, me: String, near: Near, swap: bool, speed: f64 }

/// On which side other computers are, whether command and control trade places, and how fast the pointer is there if not as usual.
pub type Places = (BTreeMap<String, Edge>, bool, BTreeMap<String, f64>);

type Tell = Arc<dyn Fn(&str, &'static str) + Send + Sync>;

#[derive(Default)]
struct Plan { owner: u64, all: BTreeMap<String, Wanted>, running: BTreeSet<String>, tell: Option<Tell> }

static PLAN: Mutex<Option<Plan>> = Mutex::new(None);
static CHANGED: Condvar = Condvar::new();
static COUNT: AtomicU64 = AtomicU64::new(1);

/// The plans of one connection to the group. They end with it.
pub struct Share(u64);

impl Share {
    pub fn new() -> Self { Share(COUNT.fetch_add(1, Ordering::Relaxed)) }

    /// `tell` hears how it goes with each computer: on, away, refused, old, blocked, here, asking, desktop or system (Linux has to allow it there).
    pub fn set(&self, cfg: &Config, near: &Near, (places, swap, speeds): &Places, tell: Tell) {
        let all: BTreeMap<_, _> = cfg.peers().filter_map(|d| Some((d.id.clone(), Wanted { edge: *places.get(&d.id)?, key: pair_key(&cfg.private, &d.public),
            room: cfg.room.clone(), me: cfg.device.clone(), near: near.clone(), swap: *swap,
            speed: speeds.get(&d.id).map_or(1.0, |s| s.clamp(0.2, 5.0)) }))).collect();
        let mut plan = lock(&PLAN);
        let p = plan.get_or_insert_default();
        if p.owner > self.0 { return }
        for id in all.keys() {
            if p.running.insert(id.clone()) {
                let id = id.clone();
                std::thread::Builder::new().name("mouse".into()).spawn(move || keep(&id)).expect("a new thread");
            }
        }
        (p.owner, p.all, p.tell) = (self.0, all, Some(tell));
        CHANGED.notify_all();
    }

    pub fn clear(&self) {
        if let Some(p) = lock(&PLAN).as_mut().filter(|p| p.owner == self.0) { p.all.clear() }
        CHANGED.notify_all();
    }
}

impl Drop for Share {
    fn drop(&mut self) { self.clear() }
}

fn wanted(id: &str) -> Option<Wanted> {
    lock(&PLAN).as_ref()?.all.get(id).cloned()
}

fn tell(id: &str, how: &'static str) {
    let t = lock(&PLAN).as_ref().and_then(|p| p.tell.clone());
    if let Some(t) = t { t(id, how) }
}

/// Keeps a connection to a computer for as long as it is wanted.
fn keep(id: &str) {
    loop {
        {
            let mut plan = lock(&PLAN);
            let Some(p) = plan.as_mut() else { return };
            if !p.all.contains_key(id) { p.running.remove(id); return }
        }
        let Some(w) = wanted(id) else { continue };
        let how = if let Some(how) = pad::blocked() { how } else {
            match connect(&w, id) {
                Ok(how) => how,
                Err(e) => { if cfg!(debug_assertions) { eprintln!("mouse: {e:#}") } "away" }
            }
        };
        tell(id, how);
        let plan = lock(&PLAN);
        drop(CHANGED.wait_timeout(plan, RETRY));
    }
}

/// Connects and stays until something changes. Returns why there is no connection.
fn connect(w: &Wanted, id: &str) -> Result<&'static str> {
    let mut how = "away";
    for url in w.near.urls(id) {
        let Ok(at) = url.trim_start_matches("http://").parse() else { continue };
        let Ok(mut s) = TcpStream::connect_timeout(&at, Duration::from_secs(1)) else { continue };
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(LOST))?;
        s.set_write_timeout(Some(LOST))?;
        let mine = random_hex::<16>();
        let token = lan::token(&w.key, "POST", &format!("input/{mine}"));
        write!(s, "POST /v1/rooms/{}/files/input/{mine}?device={} HTTP/1.1\r\nHost: titip\r\nAuthorization: Bearer {token}\r\n\
            Connection: Upgrade\r\nUpgrade: titip-input\r\nContent-Length: 0\r\n\r\n", w.room, w.me)?;
        let Ok(head) = head(&mut s) else { continue };
        match head.split(' ').nth(1) {
            Some("101") => {}
            Some("403") => { how = "refused"; continue }
            Some("400" | "404") => { how = "old"; continue }
            _ => continue,
        }
        let Some(theirs) = head.lines().find_map(|l| l.split_once(':').filter(|h| h.0.eq_ignore_ascii_case("titip-input")).map(|h| h.1.trim().to_owned())) else { continue };
        let (out, mut back) = seals(&w.key, &mine, &theirs);
        // Only the real one can write this.
        let Some(Msg::Hello { os, ready }) = back.read(&mut s)?.into_iter().next() else { bail!("no hello") };
        if !ready { return Ok(if os == "linux" { "system" } else { "blocked" }) }
        control(w, id, &os, s, out, back)?;
        return Ok(pad::blocked().unwrap_or("away"));
    }
    Ok(how)
}

/// The head of an answer. What comes after it stays in the stream.
fn head(s: &mut TcpStream) -> Result<String> {
    let mut all = vec![];
    while !all.ends_with(b"\r\n\r\n") {
        let mut one = [0];
        s.read_exact(&mut one)?;
        all.push(one[0]);
        if all.len() > 4000 { bail!("no answer") }
    }
    Ok(String::from_utf8(all)?)
}

/// Joins movements that wait. Nothing else may change its place.
fn join(all: &mut Vec<Msg>, m: Msg) {
    match (all.last_mut(), &m) {
        (Some(Msg::Move(a, b)), Msg::Move(x, y)) | (Some(Msg::Scroll(a, b)), Msg::Scroll(x, y)) => { *a += x; *b += y }
        _ => all.push(m),
    }
}

fn control(w: &Wanted, id: &str, os: &str, mut s: TcpStream, mut out: Seal, mut back: Seal) -> Result<()> {
    let (send, news) = mpsc::channel();
    let asked: Arc<Mutex<Option<Instant>>> = Arc::default();
    let swap = |w: &Wanted| w.swap && (OS == "mac") != (os == "mac");
    s.set_read_timeout(None)?; // `asked` notices when it is gone
    let (mut r, a, from, tx) = (s.try_clone()?, asked.clone(), id.to_owned(), send.clone());
    let reader = std::thread::spawn(move || {
        while let Ok(all) = back.read(&mut r) {
            for m in all {
                match m {
                    Msg::Pong => *lock(&a) = None,
                    Msg::Out { at } => engine(|e| if e.active.as_ref().is_some_and(|x| x.0 == from) { e.leave(at, false) }),
                    _ => {}
                }
            }
        }
        let _ = r.shutdown(Shutdown::Both);
        let _ = tx.send(Msg::Ping); // wakes the other half
    });
    engine(|e| {
        e.others.retain(|o| o.id != id);
        e.others.push(Other { id: id.into(), edge: w.edge, swap: swap(w), speed: w.speed, send });
    });
    pad::watch(true);
    let mut told = if pad::asking() { "asking" } else { "on" };
    tell(id, told);
    let mut pinged = Instant::now() - PING_IDLE;
    let mut work = || -> Result<()> {
        loop {
            let active = engine(|e| e.active.as_ref().is_some_and(|a| a.0 == id));
            let mut all = vec![];
            match news.recv_timeout(if active { PING } else { PING_IDLE.min(Duration::from_secs(1)) }) {
                Ok(m) => {
                    join(&mut all, m);
                    while all.len() < 200 && let Ok(m) = news.try_recv() { join(&mut all, m) }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Ok(()),
            }
            if pad::blocked().is_some() { return Ok(()) }
            let how = if pad::asking() { "asking" } else { "on" };
            if how != told { tell(id, how); told = how }
            if reader.is_finished() { bail!("the other computer closed the connection") }
            match wanted(id) {
                Some(n) if n.key == w.key && n.me == w.me => engine(|e| for o in e.others.iter_mut().filter(|o| o.id == id) { (o.edge, o.swap, o.speed) = (n.edge, swap(&n), n.speed) }),
                _ => return Ok(()),
            }
            let mut a = lock(&asked);
            if a.is_some_and(|t| t.elapsed() > LOST) { bail!("no answer") }
            if a.is_none() && pinged.elapsed() >= if active { PING } else { PING_IDLE } {
                (*a, pinged) = (Some(Instant::now()), Instant::now());
                all.push(Msg::Ping);
            }
            drop(a);
            if !all.is_empty() { out.write(&mut s, &all)? }
        }
    };
    let done = work();
    let none = engine(|e| {
        if e.active.as_ref().is_some_and(|a| a.0 == id) { e.leave(None, false) }
        e.others.retain(|o| o.id != id);
        e.others.is_empty()
    });
    if none { pad::watch(false) }
    let _ = s.shutdown(Shutdown::Both);
    let _ = reader.join();
    done
}

// ---- The computer that is controlled ----

#[derive(Default)]
struct Guest {
    /// Who has the pointer, and over which edge it came.
    by: u64,
    edge: Option<Edge>,
    pushed: f64,
    /// Where the pointer was put last. The system needs a moment to say so itself.
    at: Option<((f64, f64), Instant)>,
    keys: BTreeSet<u16>,
    buttons: BTreeSet<u8>,
}

static GUEST: Mutex<Option<Guest>> = Mutex::new(None);

impl Guest {
    fn let_go(&mut self) {
        for k in std::mem::take(&mut self.keys) { pad::key(k, false) }
        for b in std::mem::take(&mut self.buttons) { pad::button(b, false) }
    }

    fn end(&mut self) {
        self.let_go();
        *self = Guest::default();
    }

    fn go(&mut self, to: (f64, f64)) {
        pad::go(to, &self.buttons);
        self.at = Some((to, Instant::now()));
    }

    /// Returns what the other computer should know.
    fn on(&mut self, by: u64, m: Msg) -> Option<Msg> {
        let small = |n: f64| n.clamp(-5000.0, 5000.0);
        if let Msg::Enter { edge, at } = m {
            self.end();
            (self.by, self.edge) = (by, Some(edge));
            #[cfg(target_os = "linux")]
            crate::input::forget();
            self.go(entry(&pad::screens(), edge, at));
            return None;
        }
        if m == Msg::Ping { return Some(Msg::Pong) }
        if self.by != by { return None }
        match m {
            Msg::Move(x, y) => {
                let (x, y, screens) = (small(x), small(y), pad::screens());
                let from = self.at.filter(|a| a.1.elapsed() < Duration::from_millis(100)).map_or_else(pad::position, |a| a.0);
                let edge = self.edge?;
                let by = edge.outward(x, y);
                if self.buttons.is_empty() && by > 0.0 && let Some(along) = touches(&screens, from, edge, 0.0) {
                    self.pushed += by;
                    if self.pushed >= PUSH_BACK {
                        self.end();
                        return Some(Msg::Out { at: Some(along) });
                    }
                } else if by < 0.0 {
                    self.pushed = 0.0;
                }
                let k = pad::scale(from);
                self.go(stay(&screens, from, (from.0 + x * k, from.1 + y * k)));
            }
            Msg::Scroll(x, y) => pad::scroll(small(x), small(y)),
            Msg::Button(n @ 0..=4, down) => {
                if down { self.buttons.insert(n); } else if !self.buttons.remove(&n) { return None }
                pad::button(n, down);
            }
            Msg::Key(k, down) => {
                if down { self.keys.insert(k); } else if !self.keys.remove(&k) { return None }
                pad::key(k, down);
            }
            Msg::Leave => self.end(),
            _ => {}
        }
        None
    }
}

/// The other half of the secret of a connection.
pub fn nonce() -> String { random_hex::<16>() }

/// Does what the other computer says, for as long as it `may`. `early` came together with its request.
pub fn serve(s: TcpStream, early: &[u8], pair: &Key32, theirs: &str, ours: &str, may: impl Fn() -> bool) {
    let by = COUNT.fetch_add(1, Ordering::Relaxed);
    if let Err(e) = follow(s, early, by, seals(pair, theirs, ours), may) && cfg!(debug_assertions) { eprintln!("mouse from there: {e:#}") }
    let mut g = lock(&GUEST);
    if let Some(g) = g.as_mut().filter(|g| g.by == by) { g.end() }
}

fn follow(mut s: TcpStream, early: &[u8], by: u64, (mut from, mut back): (Seal, Seal), may: impl Fn() -> bool) -> Result<()> {
    s.set_nonblocking(false)?;
    s.set_nodelay(true)?;
    s.set_write_timeout(Some(LOST))?;
    s.set_read_timeout(Some(SILENCE_IDLE))?;
    let ready = pad::ready();
    back.write(&mut s, &[Msg::Hello { os: OS.into(), ready }])?;
    if !ready { return Ok(()) }
    let mut r = early.chain(s.try_clone().context("no second half")?);
    let mut had = false;
    loop {
        let all = from.read(&mut r)?;
        if !may() { bail!("not allowed any more") }
        // Somebody who controls this computer takes it back from where it was.
        if all.iter().any(|m| matches!(m, Msg::Enter { .. })) { interrupted() }
        let (answers, has) = {
            let mut g = lock(&GUEST);
            let g = g.get_or_insert_default();
            let mut answers: Vec<_> = all.into_iter().filter_map(|m| g.on(by, m)).collect();
            let has = g.by == by;
            // Another computer came in meanwhile.
            if had && !has && !answers.iter().any(|a| matches!(a, Msg::Out { .. })) { answers.push(Msg::Out { at: None }) }
            (answers, has)
        };
        if had != has { s.set_read_timeout(Some(if has { SILENCE } else { SILENCE_IDLE }))? }
        had = has;
        if !answers.is_empty() { back.write(&mut s, &answers)? }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Screen = Screen { x: 0.0, y: 0.0, w: 1000.0, h: 800.0 };
    const SECOND: Screen = Screen { x: 1000.0, y: 200.0, w: 500.0, h: 400.0 };

    #[test]
    fn the_pointer_leaves_only_over_the_outer_edge() {
        assert_eq!(touches(&[MAIN], (999.0, 400.0), Edge::Right, CORNER), Some(0.5));
        assert_eq!(touches(&[MAIN], (999.9, 200.0), Edge::Right, CORNER), Some(0.25));
        assert_eq!(touches(&[MAIN], (0.0, 400.0), Edge::Left, CORNER), Some(0.5));
        assert_eq!(touches(&[MAIN], (500.0, 0.0), Edge::Above, CORNER), Some(0.5));
        assert_eq!(touches(&[MAIN], (500.0, 799.0), Edge::Below, CORNER), Some(0.5));
        assert_eq!(touches(&[MAIN], (990.0, 400.0), Edge::Right, CORNER), None);
        assert_eq!(touches(&[MAIN], (999.0, 3.0), Edge::Right, CORNER), None, "a corner");
        assert!(touches(&[MAIN], (0.0, 0.0), Edge::Left, 0.0).is_some(), "but it can come back there");
        let two = [MAIN, SECOND];
        assert_eq!(touches(&two, (999.0, 400.0), Edge::Right, CORNER), None, "another screen is there");
        assert_eq!(touches(&two, (999.0, 100.0), Edge::Right, CORNER), Some(0.125), "nothing is next to this part");
        assert_eq!(touches(&two, (1499.0, 400.0), Edge::Right, CORNER), Some(0.5));
    }

    #[test]
    fn it_comes_in_where_it_can_go_back() {
        for screens in [&[MAIN][..], &[MAIN, SECOND]] {
            for edge in [Edge::Left, Edge::Right, Edge::Above, Edge::Below] {
                let p = entry(screens, edge, 0.5);
                assert!(screens.iter().any(|s| s.has(p)));
                assert!(touches(screens, p, edge, CORNER).is_some_and(|a| (a - 0.5).abs() < 0.01), "{edge:?} {p:?}");
            }
        }
        assert_eq!(entry(&[MAIN, SECOND], Edge::Right, 0.5), (1498.0, 400.0));
        assert_eq!(stay(&[MAIN], (990.0, 5.0), (1200.0, -40.0)), (999.0, 0.0));
        assert_eq!(stay(&[MAIN, SECOND], (990.0, 300.0), (1200.0, 300.0)), (1200.0, 300.0));
    }

    #[test]
    fn only_movements_are_joined() {
        let mut all = vec![];
        for m in [Msg::Move(1.0, 2.0), Msg::Move(3.0, -1.0), Msg::Button(0, true), Msg::Move(1.0, 1.0), Msg::Scroll(0.0, 1.0), Msg::Scroll(0.0, 2.0)] { join(&mut all, m) }
        assert_eq!(all, [Msg::Move(4.0, 1.0), Msg::Button(0, true), Msg::Move(1.0, 1.0), Msg::Scroll(0.0, 3.0)]);
    }

    #[test]
    fn a_recorded_frame_is_of_no_use() {
        let pair = Key32::random();
        let (mut a, _) = seals(&pair, "x", "y");
        let (mut b, _) = seals(&pair, "x", "y");
        let (mut other, _) = seals(&pair, "x", "z");
        let mut wire = vec![];
        a.write(&mut wire, &[Msg::Key(4, true)]).unwrap();
        assert!(other.read(&mut &wire[..]).is_err(), "another connection");
        assert_eq!(b.read(&mut &wire[..]).unwrap(), [Msg::Key(4, true)]);
        assert!(b.read(&mut &wire[..]).is_err(), "twice");
    }

    #[test]
    fn the_pointer_is_found_on_any_screen() {
        let s = |x, y, w, h| Screen { x, y, w, h };
        let (a, b, c) = (s(0.0, 0.0, 1000.0, 800.0), s(1000.0, 200.0, 500.0, 400.0), s(-600.0, -100.0, 600.0, 1000.0));
        assert_eq!(find(&[a]), (vec![(FAR, FAR)], (999.0, 799.0)));
        for screens in [&[a, b][..], &[b, a], &[a, b, c], &[a, s(0.0, 800.0, 1000.0, 800.0)], &[a, s(0.0, -1440.0, 2560.0, 1440.0)]] {
            let (way, end) = find(screens);
            for from in screens.iter().flat_map(|s| [(s.x, s.y), (s.x + s.w / 2.0, s.y + s.h / 3.0), (s.x + s.w - 1.0, s.y + 5.0)]) {
                assert_eq!(way.iter().fold(from, |p, m| share::stay(screens, p, (p.0 + m.0, p.1 + m.1))), end, "{screens:?} {from:?} {way:?}");
            }
        }
    }
}
