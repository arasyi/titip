//! Presses keys for another device: slides, music and volume. Moves the pointer and types for it, too.
//! Wayland only allows this through the desktop portal, which asks the user once.
use serde_json::Value;
use std::{
    collections::HashMap,
    io::Write,
    sync::{LazyLock, atomic::{AtomicBool, Ordering::Relaxed}, mpsc::{Receiver, RecvTimeoutError, Sender, channel}},
    time::{Duration, Instant},
};
use zbus::{blocking::{Connection, Proxy}, zvariant::{OwnedObjectPath, OwnedValue, Value as Var}};

const CTRL: i32 = 0xffe3;
const ALT: i32 = 0xffe9;
const SUPER: i32 = 0xffeb;
const SHIFT: i32 = 0xffe1;
const RETURN: i32 = 0xff0d;

/// Something that happens. Keys have the numbers of X11, buttons those of the kernel.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Do {
    Key(i32, bool),
    /// A key by its place, with the number of the kernel.
    Code(i32, bool),
    Button(i32, bool),
    Move(f64, f64),
    Scroll(f64, f64),
}
const LEFT: i32 = 0x110;
const RIGHT: i32 = 0x111;

/// Wayland does not say which program is in front, so these are the keys of PowerPoint and LibreOffice.
fn key(name: &str) -> Option<(i32, &'static [i32])> {
    Some(match name {
        "next" => (0xff53, &[]),
        "previous" => (0xff51, &[]),
        "start" => (0xffc2, &[]), // F5
        "resume" => (0xffc2, &[SHIFT]),
        "end" => (0xff1b, &[]),
        "black" => (b'b'.into(), &[]),
        "louder" => (0x1008_ff13, &[]),
        "quieter" => (0x1008_ff11, &[]),
        "mute" => (0x1008_ff12, &[]),
        "play" => (0x1008_ff14, &[]),
        "next-track" => (0x1008_ff17, &[]),
        "previous-track" => (0x1008_ff16, &[]),
        _ => return None,
    })
}

fn stroke(k: i32, held: &[i32]) -> Vec<Do> { holding(held, [Do::Key(k, true), Do::Key(k, false)]) }

/// Something done while other keys are held.
fn holding(keys: &[i32], act: impl IntoIterator<Item = Do>) -> Vec<Do> {
    keys.iter().map(|k| Do::Key(*k, true)).chain(act).chain(keys.iter().rev().map(|k| Do::Key(*k, false))).collect()
}

/// The number of the key that types a sign.
fn sign(c: char) -> i32 {
    match c as u32 {
        10 => RETURN,
        9 => 0xff09,
        n @ 0..=0xff => n as i32,
        n => 0x0100_0000 + n as i32,
    }
}

/// GNOME drops signs that are not on the keyboard, without saying so. Phones like to write some that have a simple form.
/// Returns what can be typed, and the first sign that cannot.
fn typeable(text: &str) -> (String, Option<char>) {
    let (mut out, mut lost) = (String::new(), None);
    for c in text.replace("\r\n", "\n").chars().take(5000) {
        match c {
            '\n' | '\t' | ' '..='~' => out.push(c),
            '‘' | '’' | '‚' | '′' => out.push('\''),
            '“' | '”' | '„' | '″' => out.push('"'),
            '–' | '—' | '−' | '‐' | '‑' => out.push('-'),
            '…' => out.push_str("..."),
            '\u{a0}' | '\u{202f}' => out.push(' '),
            '\u{200b}'..='\u{200d}' | '\u{fe0f}' => {} // cannot be seen
            _ => lost = lost.or(Some(c)),
        }
    }
    (out, lost)
}

fn modifiers(v: &Value) -> Vec<i32> {
    v.as_array().into_iter().flatten().filter_map(|m| Some(match m.as_str()? {
        "control" => CTRL,
        "option" => ALT,
        "command" => SUPER,
        "shift" => SHIFT,
        _ => return None,
    })).collect()
}

/// What a finger on the touchpad of another device does. Newer phones may know more than this computer.
fn act(v: &Value) -> Option<Vec<Do>> {
    let n = |i: usize| v[i].as_f64().filter(|n| n.is_finite()).map(|n| n.clamp(-5000.0, 5000.0));
    Some(match v[0].as_str()? {
        "move" => vec![Do::Move(n(1)?, n(2)?)],
        "scroll" => vec![Do::Scroll(-n(1)?, -n(2)?)], // the content follows the fingers
        "click" => {
            let b = if v[1] == "right" { RIGHT } else { LEFT };
            holding(&modifiers(&v[3]), [Do::Button(b, true), Do::Button(b, false)])
        }
        "down" => vec![Do::Button(LEFT, true)],
        "up" => vec![Do::Button(LEFT, false)],
        "type" => typeable(v[1].as_str()?).0.chars().flat_map(|c| stroke(sign(c), &[])).collect(),
        "press" => {
            let k = match v[1].as_str()? {
                "return" => RETURN,
                "tab" => 0xff09,
                "delete" => 0xff08,
                "escape" => 0xff1b,
                "home" => 0xff50,
                "end" => 0xff57,
                "page-up" => 0xff55,
                "page-down" => 0xff56,
                "left" => 0xff51,
                "up" => 0xff52,
                "right" => 0xff53,
                "down" => 0xff54,
                "space" => 0x20,
                c => {
                    let mut all = c.chars();
                    let (Some(one), None) = (all.next(), all.next()) else { return None };
                    sign(one)
                }
            };
            stroke(k, &modifiers(&v[2]))
        }
        _ => return None,
    })
}

/// Tests write the keys to a file. They must never reach the programs of the user.
fn note(what: impl std::fmt::Display) -> Option<Result<(), String>> {
    std::env::var_os("TITIP_KEYS").map(|f| std::fs::OpenOptions::new().append(true).create(true).open(f)
        .and_then(|mut f| writeln!(f, "{what}")).map_err(|e| e.to_string()))
}

const TOKEN: &str = "control-token";
/// Whether the user has allowed it, as far as Titip knows.
static ALLOWED: LazyLock<AtomicBool> = LazyLock::new(|| AtomicBool::new(token().is_some()));

fn token() -> Option<String> { std::fs::read_to_string(crate::config::dir().ok()?.join(TOKEN)).ok().filter(|t| !t.is_empty()) }

pub fn allowed() -> bool { ALLOWED.load(Relaxed) }

/// Lets the desktop ask the user, if it has not done that yet.
pub fn request() { let _ = PORTAL.send(Job { what: vec![], at: Instant::now(), done: channel().0 }); }
pub fn open_settings() { request() }

/// Presses a key. Wayland does not tell which app gets it.
pub fn press(name: &str) -> Result<String, String> {
    if name == "hello" { return if std::env::var_os("TITIP_KEYS").is_some() { Ok("Test".into()) } else { Ok(String::new()) } }
    let (k, held) = key(name).ok_or("This key needs a newer Titip on the computer.")?;
    if let Some(r) = note(name) { return r.map(|()| "Test".into()) }
    send(stroke(k, held)).map(|()| String::new())
}

/// Moves the pointer, clicks and types.
pub fn point(acts: &[Value]) -> Result<String, String> {
    let mut all = vec![];
    for a in acts.iter().take(500).filter_map(act) {
        match note(format!("{a:?}")) { Some(r) => r?, None => all.extend(a) }
    }
    if std::env::var_os("TITIP_KEYS").is_some() { return Ok("Test".into()) }
    if !all.is_empty() { send(all)? }
    match acts.iter().filter(|a| a[0] == "type").find_map(|a| typeable(a[1].as_str()?).1) {
        Some(c) => Err(format!("“{c}” is not on the keyboard of that computer, so it was left out. Copy it here, and paste it there.")),
        None => Ok(String::new()),
    }
}

struct Job { what: Vec<Do>, at: Instant, done: Sender<Result<(), String>> }

/// Does this soon, and does not wait for it.
pub(super) fn soon(what: Vec<Do>) { let _ = PORTAL.send(Job { what, at: Instant::now(), done: channel().0 }); }

/// Movements that wait are made in one go, because each one takes a moment.
fn join(mut job: Job, jobs: &Receiver<Job>, later: &mut Option<Job>) -> Job {
    while let [Do::Move(x, y)] = &mut job.what[..] {
        let Ok(next) = jobs.try_recv() else { break };
        let [Do::Move(a, b)] = next.what[..] else { *later = Some(next); break };
        (*x, *y, job.at) = (*x + a, *y + b, next.at);
        let _ = next.done.send(Ok(()));
    }
    job
}

/// The portal needs its own thread, because the user can take long to answer.
static PORTAL: LazyLock<Sender<Job>> = LazyLock::new(|| {
    let (send, jobs) = channel();
    std::thread::spawn(move || work(jobs));
    send
});

fn send(what: Vec<Do>) -> Result<(), String> {
    let (done, answer) = channel();
    PORTAL.send(Job { what, at: Instant::now(), done }).map_err(|e| e.to_string())?;
    answer.recv_timeout(OLD).unwrap_or_else(|_| Err("The other computer asks whether Titip may control it. Allow it there first.".into()))
}

/// What waited longer than this would only surprise.
const OLD: Duration = Duration::from_millis(2500);
/// The desktop shows that it is controlled, so the session ends when nobody uses it.
const IDLE: Duration = Duration::from_secs(300);
/// A phone that drags something says every few seconds that it is still there.
const LOST: Duration = Duration::from_secs(12);

fn work(jobs: Receiver<Job>) {
    let (mut session, mut held, mut later): (Option<Session>, bool, Option<Job>) = (None, false, None);
    loop {
        let job = match later.take().map_or_else(|| jobs.recv_timeout(if held { LOST } else { IDLE }), Ok) {
            Ok(j) => join(j, &jobs, &mut later),
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                if std::mem::take(&mut held) { if let Some(s) = &session { let _ = s.perform(&Do::Button(LEFT, false)); } }
                else if let Some(s) = session.take() { s.close() }
                continue;
            }
        };
        if session.is_none() {
            match Session::open() {
                Ok(s) => session = Some(s),
                Err(e) => {
                    eprintln!("cannot control this computer: {e:#}");
                    let _ = job.done.send(Err("That computer does not allow Titip to control it. Turn the permission off and on again there.".into()));
                    continue;
                }
            }
        }
        let Some(s) = &session else { continue };
        if job.at.elapsed() > OLD { continue }
        let mut r = Ok(());
        for d in &job.what {
            if let Do::Button(LEFT, down) = d {
                if *down == held { continue }
                held = *down;
            }
            r = s.perform(d);
            if r.is_err() { break }
        }
        if let Err(e) = &r {
            eprintln!("the desktop ended the control: {e}");
            (session, held) = (None, false);
        }
        let _ = job.done.send(r.map_err(|_| "The computer has ended the control. Try again.".into()));
    }
}

pub(super) const PORTAL_NAME: &str = "org.freedesktop.portal.Desktop";
pub(super) const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const REMOTE: &str = "org.freedesktop.portal.RemoteDesktop";
pub(super) type Options<'a> = HashMap<&'a str, Var<'a>>;

struct Session { bus: Connection, path: OwnedObjectPath }

impl Session {
    fn open() -> anyhow::Result<Session> {
        let bus = Connection::session()?;
        // The portal wants to know which app this is. Older ones cannot be told.
        let _ = bus.call_method(Some(PORTAL_NAME), PORTAL_PATH, Some("org.freedesktop.host.portal.Registry"), "Register", &(super::setup::ID, Options::new()));
        let portal = Proxy::new(&bus, PORTAL_NAME, PORTAL_PATH, REMOTE)?;
        let made = ask(&bus, "create", |o| {
            o.insert("session_handle_token", "titip".into());
            Ok(portal.call("CreateSession", &(o,))?)
        })?;
        let path = OwnedObjectPath::try_from(String::try_from(made.get("session_handle").ok_or_else(|| anyhow::anyhow!("no session"))?.try_clone()?)?)?;
        let old = token();
        ask(&bus, "devices", |o| {
            o.insert("types", 3u32.into()); // keyboard and pointer
            o.insert("persist_mode", 2u32.into()); // until the user takes it back
            if let Some(t) = &old { o.insert("restore_token", t.clone().into()); }
            Ok(portal.call("SelectDevices", &(&path, o))?)
        })?;
        let started = ask(&bus, "start", |o| Ok(portal.call("Start", &(&path, "", o))?)).inspect_err(|_| {
            // Refused, so do not say anything else until it is allowed again.
            let _ = crate::config::write_private(TOKEN, b"");
            ALLOWED.store(false, Relaxed);
        })?;
        // Each one works once.
        if let Some(t) = started.get("restore_token").and_then(|t| String::try_from(t.try_clone().ok()?).ok()) {
            crate::config::write_private(TOKEN, t.as_bytes())?;
        }
        ALLOWED.store(true, Relaxed);
        Ok(Session { bus, path })
    }

    fn perform(&self, d: &Do) -> zbus::Result<()> {
        let portal = Proxy::new(&self.bus, PORTAL_NAME, PORTAL_PATH, REMOTE)?;
        let (s, o) = (&self.path, Options::new());
        match *d {
            Do::Key(k, down) => portal.call("NotifyKeyboardKeysym", &(s, o, k, down as u32)),
            Do::Code(k, down) => portal.call("NotifyKeyboardKeycode", &(s, o, k, down as u32)),
            Do::Button(b, down) => portal.call("NotifyPointerButton", &(s, o, b, down as u32)),
            Do::Move(x, y) => portal.call("NotifyPointerMotion", &(s, o, x, y)),
            Do::Scroll(x, y) => portal.call("NotifyPointerAxis", &(s, o, x, y)),
        }
    }

    fn close(self) { let _ = self.bus.call_method(Some(PORTAL_NAME), &self.path, Some("org.freedesktop.portal.Session"), "Close", &()); }
}

/// Asks the portal, and waits for its answer, which comes as a signal.
pub(super) fn ask(bus: &Connection, name: &str, call: impl FnOnce(&mut Options) -> anyhow::Result<OwnedObjectPath>) -> anyhow::Result<HashMap<String, OwnedValue>> {
    let token = format!("titip_{name}_{}", crate::config::random_hex::<4>());
    let me = bus.unique_name().map(|n| n.trim_start_matches(':').replace('.', "_")).unwrap_or_default();
    let request = Proxy::new(bus, PORTAL_NAME, format!("{PORTAL_PATH}/request/{me}/{token}"), "org.freedesktop.portal.Request")?;
    let mut answers = request.receive_signal("Response")?; // before asking, so that it cannot be missed
    let mut o = Options::from([("handle_token", token.as_str().into())]);
    call(&mut o)?;
    let answer = answers.next().ok_or_else(|| anyhow::anyhow!("the desktop portal is gone"))?;
    let (code, got): (u32, HashMap<String, OwnedValue>) = answer.body().deserialize()?;
    anyhow::ensure!(code == 0, "the desktop refused it ({name}, {code})");
    Ok(got)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_finger_can_do_everything() {
        assert_eq!(act(&json!(["click", "right"])), Some(vec![Do::Button(RIGHT, true), Do::Button(RIGHT, false)]));
        assert_eq!(act(&json!(["press", "c", ["control"]])), Some(vec![Do::Key(CTRL, true), Do::Key(99, true), Do::Key(99, false), Do::Key(CTRL, false)]));
        assert_eq!(act(&json!(["scroll", 0, 5])), Some(vec![Do::Scroll(-0.0, -5.0)]));
        assert_eq!(act(&json!(["type", "a’👋\n"])).unwrap().iter().filter_map(|d| match d { Do::Key(k, true) => Some(*k), _ => None }).collect::<Vec<_>>(),
            [97, 39, RETURN]);
        assert_eq!(typeable("Hi… é"), ("Hi... ".into(), Some('é')));
        for bad in [json!(["move", "far", 1]), json!(["format"]), json!("move"), json!(["press", "nothing"])] { assert_eq!(act(&bad), None, "{bad}") }
    }

    #[test]
    fn every_key_of_the_phone_is_known() {
        for k in ["next", "previous", "start", "resume", "end", "black", "louder", "quieter", "mute", "play", "next-track", "previous-track"] { assert!(key(k).is_some(), "{k}") }
        assert_eq!(key("rm"), None);
    }
}
