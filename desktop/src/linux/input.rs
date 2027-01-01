//! The real mouse and keyboard of this computer, for `share`. On Wayland only the desktop sees them. It hands them over
//! when the pointer hits a barrier at the edge of a screen, after it has asked the user.
//! The pointer is moved with the portal that `keys` uses, which does not tell where it is.
use super::keys::{self, Do, Options, PORTAL_NAME, PORTAL_PATH, ask};
use crate::{hid, share::{self, Did, Edge, Screen}};
use anyhow::{Context, Result, anyhow};
use reis::{ei, event::{DeviceCapability, EiEvent}};
use std::{
    collections::HashMap,
    os::{fd::OwnedFd, unix::net::UnixStream},
    sync::{Mutex, MutexGuard, mpsc::{Receiver, RecvTimeoutError, Sender, channel}},
    time::{Duration, Instant},
};
use zbus::{blocking::{Connection, Proxy}, zvariant::{OwnedFd as BusFd, OwnedObjectPath, OwnedValue, Value as Var}};

const CAPTURE: &str = "org.freedesktop.portal.InputCapture";
const SESSION: &str = "org.freedesktop.portal.Session";
/// Newer desktops remember the answer of the user.
const TOKEN: &str = "mouse-token";
/// Corners do something else on many computers.
const CORNER: i32 = 12;
/// The desktop takes the pointer as soon as it touches the edge. Without a push it goes back after this.
const TOUCH: Duration = Duration::from_millis(200);
const LOOK: Duration = Duration::from_millis(500);
const AGAIN: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq)]
enum State { New, Asking, Allowed, Refused, Missing }

struct Shared { state: State, on: bool, screens: Vec<Screen>, tell: Option<Sender<Heard>> }
static SHARED: Mutex<Shared> = Mutex::new(Shared { state: State::New, on: false, screens: vec![], tell: None });

fn shared() -> MutexGuard<'static, Shared> { SHARED.lock().unwrap_or_else(|e| e.into_inner()) }

/// What the thread that owns the session hears, in this order.
enum Heard {
    /// The pointer hit a barrier: the number of this time, of the barrier, and where.
    Hit(u32, u32, (f64, f64)),
    /// The desktop took the mouse back.
    Over,
    Disabled,
    Zones,
    /// What the user did, and the number of the time it belongs to.
    Did(u32, Did),
    /// The mouse goes back to this computer, with the pointer here.
    Give((f64, f64)),
    Closed,
}

// ---- For another computer that uses this one ----

/// Where the pointer is. Nobody tells, so this counts from where it was put.
static AT: Mutex<Option<(f64, f64)>> = Mutex::new(None);
const FAR: f64 = 30_000.0;

pub fn ready() -> bool { keys::allowed() }

/// Somebody may have moved the pointer since.
pub fn forget() { *AT.lock().unwrap_or_else(|e| e.into_inner()) = None }
pub fn position() -> (f64, f64) { AT.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or_default() }

pub fn go(to: (f64, f64), _: Option<u8>) {
    let mut at = AT.lock().unwrap_or_else(|e| e.into_inner());
    let from = at.unwrap_or_else(|| {
        let (way, end) = find(&screens());
        // Two each, so that they are not joined.
        for (x, y) in way { keys::soon(vec![Do::Move(x, y), Do::Move(0.0, 0.0)]) }
        end
    });
    *at = Some(to);
    keys::soon(vec![Do::Move(to.0 - from.0, to.1 - from.1)]);
}

/// Movements after which the pointer is at a known place, wherever it was. It stops at the edges of the screens.
fn find(screens: &[Screen]) -> (Vec<(f64, f64)>, (f64, f64)) {
    // The last corner, because the first one opens something in GNOME.
    let first = (FAR, FAR);
    let corners: Vec<_> = screens.iter().map(|s| s.nearest(first)).collect();
    let Some(&end) = corners.first() else { return (vec![first], (0.0, 0.0)) };
    let mut steps = vec![(FAR, 0.0), (0.0, FAR), (-FAR, 0.0), (0.0, -FAR)];
    for s in screens { steps.extend([(s.w / 2.0, 0.0), (-s.w / 2.0, 0.0), (0.0, s.h / 2.0), (0.0, -s.h / 2.0)]) }
    let mut seen = vec![corners.clone()];
    let mut all = std::collections::VecDeque::from([(vec![first], corners)]);
    while let Some((way, places)) = all.pop_front() {
        if places.iter().all(|p| *p == places[0]) { return (way, places[0]) }
        if seen.len() > 3000 { break }
        for s in &steps {
            let next: Vec<_> = places.iter().map(|p| share::stay(screens, *p, (p.0 + s.0, p.1 + s.1))).collect();
            if seen.contains(&next) { continue }
            seen.push(next.clone());
            all.push_back((way.iter().copied().chain([*s]).collect(), next));
        }
    }
    (vec![first], end)
}

pub fn button(n: u8, down: bool) { keys::soon(vec![Do::Button(0x110 + i32::from(n), down)]) }
pub fn scroll(x: f64, y: f64) { keys::soon(vec![Do::Scroll(-x, -y)]) }

pub fn key(hid: u16, down: bool) -> bool {
    let Some(k) = hid::to_linux(hid) else { return false };
    keys::soon(vec![Do::Code(k as i32, down)]);
    true
}

/// The desktop already counts in points.
pub fn scale(_: (f64, f64)) -> f64 { 1.0 }

// ---- The mouse of this computer ----

/// Wayland does not tell.
pub fn held() -> Vec<u16> { vec![] }

/// Why this computer cannot share its mouse now.
pub fn blocked() -> Option<&'static str> {
    match shared().state { State::Refused => Some("here"), State::Missing => Some("desktop"), _ => None }
}

/// Whether the user still has to answer.
pub fn asking() -> bool { matches!(shared().state, State::New | State::Asking) }

/// The user wants it after all, so the desktop may ask again.
pub fn allow_again() {
    let mut s = shared();
    if s.state == State::Refused { s.state = State::New }
}

/// From the desktop if the mouse is shared, otherwise from the thread with the window.
pub fn screens() -> Vec<Screen> {
    {
        let s = shared();
        if s.state == State::Allowed && !s.screens.is_empty() { return s.screens.clone() }
    }
    use gtk::gdk::prelude::*;
    let (tell, all) = channel();
    gtk::glib::MainContext::default().invoke(move || {
        let Some(d) = gtk::gdk::Display::default() else { return };
        let _ = tell.send((0..d.n_monitors()).filter_map(|n| d.monitor(n)).map(|m| {
            let g = m.geometry();
            Screen { x: g.x().into(), y: g.y().into(), w: g.width().into(), h: g.height().into() }
        }).collect());
    });
    all.recv_timeout(Duration::from_secs(1)).unwrap_or_default()
}

/// The session stays when nobody needs the mouse, because the desktop would ask for a new one.
pub fn stop() { shared().on = false }

pub fn start() {
    let mut s = shared();
    s.on = true;
    if s.state != State::New { return }
    s.state = State::Asking;
    drop(s);
    std::thread::Builder::new().name("mouse-capture".into()).spawn(|| {
        let how = match capture() {
            Ok(how) => how,
            Err(e) => { eprintln!("the desktop does not hand over the mouse: {e:#}"); State::Refused }
        };
        {
            let mut s = shared();
            (s.state, s.tell) = (how, None);
        }
        share::interrupted();
    }).expect("a new thread");
}

pub fn grab(on: bool, to: (f64, f64)) {
    // The desktop has already taken it away from this computer.
    if !on && let Some(t) = &shared().tell { let _ = t.send(Heard::Give(to)); }
}

// ---- The session with the desktop ----

struct Barrier { edge: Edge, screen: Screen, line: (i32, i32, i32, i32) }

/// The parts of the edges that have no other screen behind them.
fn barriers(screens: &[Screen], edges: &[Edge]) -> Vec<Barrier> {
    let mut all = vec![];
    for s in screens {
        for &edge in edges {
            let upright = matches!(edge, Edge::Left | Edge::Right);
            let at = match edge { Edge::Left => s.x, Edge::Right => s.x + s.w, Edge::Above => s.y, Edge::Below => s.y + s.h };
            let span = |o: &Screen| if upright { (o.y as i32, (o.y + o.h) as i32) } else { (o.x as i32, (o.x + o.w) as i32) };
            let mut free = vec![{ let (a, b) = span(s); (a + CORNER, b - CORNER) }];
            for o in screens {
                let side = match edge { Edge::Left => o.x + o.w, Edge::Right => o.x, Edge::Above => o.y + o.h, Edge::Below => o.y };
                if o == s || side != at { continue }
                let (from, to) = span(o);
                free = free.into_iter().flat_map(|(a, b)| [(a, b.min(from)), (a.max(to), b)]).filter(|(a, b)| a < b).collect();
            }
            let at = at as i32;
            all.extend(free.into_iter().filter(|(a, b)| b - a > 1).map(|(a, b)| Barrier { edge, screen: *s, line: if upright { (at, a, at, b - 1) } else { (a, at, b - 1, at) } }));
        }
    }
    all
}

struct Session { bus: Connection, path: OwnedObjectPath }

/// The mouse belongs to Titip since the pointer hit a barrier.
struct Hold { n: u32, edge: Edge, screen: Screen, at: (f64, f64), since: Instant }

fn get<T: TryFrom<OwnedValue>>(all: &HashMap<String, OwnedValue>, name: &str) -> Option<T> {
    T::try_from(all.get(name)?.try_clone().ok()?).ok()
}

impl Session {
    fn portal(&self) -> zbus::Result<Proxy<'_>> { Proxy::new(&self.bus, PORTAL_NAME, PORTAL_PATH, CAPTURE) }

    /// Asks the user, unless the desktop remembers the answer.
    fn open(bus: Connection, version: u32) -> Result<Self> {
        let portal = Proxy::new(&bus, PORTAL_NAME, PORTAL_PATH, CAPTURE)?;
        let what = 3u32; // keyboard and pointer
        let handle = |made: &HashMap<String, OwnedValue>| -> Result<OwnedObjectPath> {
            let v = made.get("session_handle").context("no session")?;
            if let Ok(p) = OwnedObjectPath::try_from(v.try_clone()?) { return Ok(p) }
            Ok(OwnedObjectPath::try_from(String::try_from(v.try_clone()?)?)?)
        };
        if version < 2 {
            let made = ask(&bus, "capture", |o| {
                o.insert("session_handle_token", "titip_mouse".into());
                o.insert("capabilities", what.into());
                Ok(portal.call("CreateSession", &("", o))?)
            })?;
            return Ok(Session { path: handle(&made)?, bus });
        }
        let made: HashMap<String, OwnedValue> = portal.call("CreateSession2", &(Options::from([("session_handle_token", "titip_mouse".into())]),))?;
        let path = handle(&made)?;
        let file = crate::config::dir()?.join(TOKEN);
        let old = std::fs::read_to_string(&file).ok().filter(|t| !t.is_empty());
        let started = ask(&bus, "capture", |o| {
            o.insert("capabilities", what.into());
            o.insert("persist_mode", 2u32.into()); // until the user takes it back
            if let Some(t) = &old { o.insert("restore_token", t.clone().into()); }
            Ok(portal.call("Start", &(&path, "", o))?)
        })?;
        // Each one works once.
        if let Some(t) = get::<String>(&started, "restore_token") { crate::config::write_private(TOKEN, t.as_bytes())? }
        Ok(Session { bus, path })
    }

    /// Puts the barriers where they belong now.
    fn arm(&self, edges: &[Edge]) -> Result<Vec<Barrier>> {
        let portal = self.portal()?;
        let _ = portal.call::<_, _, ()>("Disable", &(&self.path, Options::new()));
        let zones = ask(&self.bus, "zones", |o| Ok(portal.call("GetZones", &(&self.path, o))?))?;
        let set: u32 = get(&zones, "zone_set").context("no zones")?;
        let all: Vec<(u32, u32, i32, i32)> = get(&zones, "zones").context("no zones")?;
        let screens: Vec<_> = all.into_iter().map(|(w, h, x, y)| Screen { x: x.into(), y: y.into(), w: w.into(), h: h.into() }).collect();
        let all = barriers(&screens, edges);
        shared().screens = screens;
        let lines: Vec<HashMap<&str, Var>> = all.iter().zip(1u32..).map(|(b, n)| HashMap::from([("barrier_id", n.into()), ("position", b.line.into())])).collect();
        let set = ask(&self.bus, "barriers", |o| Ok(portal.call("SetPointerBarriers", &(&self.path, o, lines, set))?))?;
        if let Some(bad) = get::<Vec<u32>>(&set, "failed_barriers").filter(|b| !b.is_empty()) { eprintln!("the desktop does not watch {} of {} edges", bad.len(), all.len()) }
        if !all.is_empty() { portal.call::<_, _, ()>("Enable", &(&self.path, Options::new()))? }
        Ok(all)
    }

    fn release(&self, n: u32, to: (f64, f64)) {
        let o = Options::from([("activation_id", n.into()), ("cursor_position", to.into())]);
        let r = self.portal().and_then(|p| p.call::<_, _, ()>("Release", &(&self.path, o)));
        if let Err(e) = r && cfg!(debug_assertions) { eprintln!("mouse: not given back: {e}") }
    }

    /// Signals of the desktop.
    fn listen(&self, tell: &Sender<Heard>) -> Result<()> {
        let all = self.portal()?.receive_all_signals()?;
        let (t, path) = (tell.clone(), self.path.clone());
        std::thread::spawn(move || for m in all {
            let Ok((of, o)) = m.body().deserialize::<(OwnedObjectPath, HashMap<String, OwnedValue>)>() else { continue };
            if of != path { continue }
            let heard = match m.header().member().map(|m| m.as_str()) {
                Some("Activated") => Heard::Hit(get(&o, "activation_id").unwrap_or(0), get(&o, "barrier_id").unwrap_or(0), get(&o, "cursor_position").unwrap_or_default()),
                Some("Deactivated") => Heard::Over,
                Some("Disabled") => Heard::Disabled,
                Some("ZonesChanged") => Heard::Zones,
                _ => continue,
            };
            if t.send(heard).is_err() { return }
        });
        let mut closed = Proxy::new(&self.bus, PORTAL_NAME, self.path.clone(), SESSION)?.receive_signal("Closed")?;
        let t = tell.clone();
        std::thread::spawn(move || { closed.next(); let _ = t.send(Heard::Closed); });
        Ok(())
    }

    /// What the user does comes over a connection of its own.
    fn follow(&self, tell: &Sender<Heard>) -> Result<()> {
        let fd: BusFd = self.portal()?.call("ConnectToEIS", &(&self.path, Options::new()))?;
        let socket = UnixStream::from(OwnedFd::from(fd));
        let (t, (done, made)) = (tell.clone(), channel());
        std::thread::spawn(move || { // the events cannot change their thread
            let open = || -> Result<_> { ei::Context::new(socket)?.handshake_blocking("Titip", ei::handshake::ContextType::Receiver).map_err(|e| anyhow!("{e}")) };
            let (connection, events) = match open() {
                Ok(c) => { let _ = done.send(Ok(())); c }
                Err(e) => { let _ = done.send(Err(e)); return }
            };
            let mut n = 0;
            for e in events {
                let did = match e {
                    Ok(EiEvent::SeatAdded(s)) => {
                        s.seat.bind_capabilities(DeviceCapability::Pointer | DeviceCapability::Button | DeviceCapability::Scroll | DeviceCapability::Keyboard);
                        let _ = connection.flush();
                        continue;
                    }
                    Ok(EiEvent::DeviceStartEmulating(s)) => { n = s.sequence; continue }
                    Ok(EiEvent::PointerMotion(m)) => Did::Move(m.dx.into(), m.dy.into(), false),
                    Ok(EiEvent::Button(b)) => match b.button {
                        k @ 0x110..=0x114 => Did::Button((k - 0x110) as u8, b.state == ei::button::ButtonState::Press),
                        _ => continue,
                    },
                    Ok(EiEvent::ScrollDelta(s)) => Did::Scroll(-f64::from(s.dx), -f64::from(s.dy)),
                    Ok(EiEvent::ScrollDiscrete(s)) => Did::Scroll(-f64::from(s.discrete_dx) / 1.2, -f64::from(s.discrete_dy) / 1.2),
                    Ok(EiEvent::KeyboardKey(k)) => match hid::from_linux(k.key) {
                        Some(h) => Did::Key(h, k.state == ei::keyboard::KeyState::Press),
                        None => continue,
                    },
                    Ok(EiEvent::Disconnected(_)) => break,
                    Ok(_) => continue,
                    Err(e) => { eprintln!("the mouse is gone: {e}"); break }
                };
                if cfg!(debug_assertions) && std::env::var_os("TITIP_EVENTS").is_some() { eprintln!("mouse {n}: {did:?}") }
                if t.send(Heard::Did(n, did)).is_err() { return }
            }
            let _ = t.send(Heard::Closed);
        });
        made.recv_timeout(Duration::from_secs(10)).context("no events")?
    }
}

/// Runs until the desktop or the user ends it.
fn capture() -> Result<State> {
    let bus = Connection::session()?;
    let _ = bus.call_method(Some(PORTAL_NAME), PORTAL_PATH, Some("org.freedesktop.host.portal.Registry"), "Register", &(super::setup::ID, Options::new()));
    let Ok(version) = Proxy::new(&bus, PORTAL_NAME, PORTAL_PATH, CAPTURE)?.get_property::<u32>("version") else { return Ok(State::Missing) };
    let s = Session::open(bus, version)?;
    let (tell, heard) = channel();
    s.listen(&tell)?;
    s.follow(&tell)?;
    {
        let mut all = shared();
        (all.state, all.tell) = (State::Allowed, Some(tell));
    }
    work(&s, &heard);
    let _ = s.bus.call_method(Some(PORTAL_NAME), &s.path, Some(SESSION), "Close", &());
    Ok(State::Refused)
}

fn work(s: &Session, heard: &Receiver<Heard>) {
    let (mut edges, mut lines): (Vec<Edge>, Vec<Barrier>) = (vec![], vec![]);
    let mut stale: Option<Instant> = None; // when the barriers have to be put up again
    let mut hold: Option<Hold> = None;
    let mut early: Vec<(u32, Did)> = vec![]; // the two connections are not in step
    let mut last = 0;
    loop {
        let now = if shared().on { share::edges() } else { vec![] };
        if hold.is_none() && (now != edges || stale.is_some_and(|t| t <= Instant::now())) {
            match s.arm(&now) {
                Ok(l) => (lines, edges, stale) = (l, now, None),
                Err(e) => { eprintln!("the edges cannot be watched: {e:#}"); (edges, stale) = (now, Some(Instant::now() + AGAIN)) }
            }
        }
        let away = share::is_away();
        // A touch is not a push.
        if !away && let Some(h) = hold.take_if(|h| h.since.elapsed() >= TOUCH) { s.release(h.n, h.at) }
        let mut all = match heard.recv_timeout(if hold.is_some() && !away { TOUCH / 4 } else { LOOK }) {
            Ok(Heard::Did(n, d)) => vec![(n, d)],
            Ok(Heard::Hit(n, barrier, at)) => {
                last = n;
                // Another computer moved the pointer there.
                let Some(b) = lines.get((barrier as usize).wrapping_sub(1)).filter(|_| !share::is_used()) else { s.release(n, at); continue };
                let at = b.screen.nearest(at);
                hold = Some(Hold { n, edge: b.edge, screen: b.screen, at, since: Instant::now() });
                share::did(push(b.edge), at); // the movement that came here
                early.drain(..).filter(|e| e.0 == n).collect()
            }
            Ok(Heard::Give(to)) => { if let Some(h) = hold.take() { s.release(h.n, to) } continue }
            Ok(Heard::Over) => { hold = None; share::interrupted(); continue }
            Ok(Heard::Disabled) => { (hold, stale) = (None, Some(Instant::now() + AGAIN)); share::interrupted(); continue }
            Ok(Heard::Zones) => { stale = Some(Instant::now()); continue }
            Ok(Heard::Closed) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => continue,
        };
        for (n, d) in all.drain(..) {
            let Some(h) = &mut hold else {
                if n > last && early.len() < 1000 { early.push((n, d)) }
                continue;
            };
            if h.n != n { continue }
            if share::did(d, h.at) { continue }
            let Did::Move(x, y, _) = d else { continue };
            h.at = h.screen.nearest((h.at.0 + x, h.at.1 + y));
            if h.edge.outward(x, y) > 0.0 { h.since = Instant::now() } else if h.edge.outward(x, y) < -1.0 {
                let (n, at) = (h.n, h.at);
                hold = None;
                s.release(n, at);
            }
        }
    }
}

/// The smallest movement over an edge.
fn push(edge: Edge) -> Did {
    match edge { Edge::Left => Did::Move(-0.1, 0.0, false), Edge::Right => Did::Move(0.1, 0.0, false), Edge::Above => Did::Move(0.0, -0.1, false), Edge::Below => Did::Move(0.0, 0.1, false) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_outer_edges_are_watched() {
        let (a, b) = (Screen { x: 0.0, y: 0.0, w: 1000.0, h: 800.0 }, Screen { x: 1000.0, y: 200.0, w: 500.0, h: 400.0 });
        let lines = |s: &[Screen], e| barriers(s, &[e]).iter().map(|b| b.line).collect::<Vec<_>>();
        assert_eq!(lines(&[a], Edge::Right), [(1000, 12, 1000, 787)]);
        assert_eq!(lines(&[a], Edge::Below), [(12, 800, 987, 800)]);
        assert_eq!(lines(&[a, b], Edge::Right), [(1000, 12, 1000, 199), (1000, 600, 1000, 787), (1500, 212, 1500, 587)]);
        assert_eq!(lines(&[a, b], Edge::Left), [(0, 12, 0, 787)]);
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
