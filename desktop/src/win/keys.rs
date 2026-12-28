//! Presses keys for another device: slides, music and volume. Moves the pointer and types for it, too.
//! Windows allows this without asking, except in programs that run as administrator.
use serde_json::Value;
use std::{io::Write, path::Path, sync::Mutex, time::{Duration, Instant}};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, POINT},
    Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
    System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, SetCursorPos}},
};

const CTRL: u16 = VK_CONTROL;
const ALT: u16 = VK_MENU;
const WIN: u16 = VK_LWIN;
const SHIFT: u16 = VK_SHIFT;

type Key = (u16, &'static [u16]);

/// `front` is the program that gets the keys, such as "chrome".
fn key(name: &str, front: &str) -> Option<Key> {
    let browser = ["chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc"].contains(&front);
    Some(match name {
        "next" => (VK_RIGHT, &[]),
        "previous" => (VK_LEFT, &[]),
        // Google Slides. F5 alone would load the page again.
        "start" if browser => (VK_F5, &[CTRL, SHIFT]),
        "resume" if browser => (VK_F5, &[CTRL]),
        // PowerPoint and LibreOffice
        "start" => (VK_F5, &[]),
        "resume" => (VK_F5, &[SHIFT]),
        "end" => (VK_ESCAPE, &[]),
        "black" => (VK_B, &[]),
        "louder" => (VK_VOLUME_UP, &[]),
        "quieter" => (VK_VOLUME_DOWN, &[]),
        "mute" => (VK_VOLUME_MUTE, &[]),
        "play" => (VK_MEDIA_PLAY_PAUSE, &[]),
        "next-track" => (VK_MEDIA_NEXT_TRACK, &[]),
        "previous-track" => (VK_MEDIA_PREV_TRACK, &[]),
        _ => return None,
    })
}

/// Keys that share their number with one on the number pad.
fn is_extended(k: u16) -> bool {
    [VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_HOME, VK_END, VK_PRIOR, VK_NEXT, VK_DELETE, VK_LWIN].contains(&k) || (VK_VOLUME_MUTE..=VK_MEDIA_PLAY_PAUSE).contains(&k)
}

fn stroke(k: u16, down: bool) -> INPUT {
    // SAFETY: takes numbers. Some programs look at the place of the key instead of its meaning.
    let scan = unsafe { MapVirtualKeyW(k.into(), MAPVK_VK_TO_VSC) } as u16;
    let flags = if down { 0 } else { KEYEVENTF_KEYUP } | if is_extended(k) { KEYEVENTF_EXTENDEDKEY } else { 0 };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: k, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

fn letter(c: u16, down: bool) -> INPUT {
    let flags = KEYEVENTF_UNICODE | if down { 0 } else { KEYEVENTF_KEYUP };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0, wScan: c, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

fn mouse(flags: u32, data: i32) -> INPUT {
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

/// Something done while other keys are held.
fn holding(keys: &[u16], act: impl IntoIterator<Item = INPUT>) -> Vec<INPUT> {
    keys.iter().map(|k| stroke(*k, true)).chain(act).chain(keys.iter().rev().map(|k| stroke(*k, false))).collect()
}

fn send(all: &[INPUT]) -> bool {
    // SAFETY: the list is as long as it says.
    all.is_empty() || unsafe { SendInput(all.len() as u32, all.as_ptr(), size_of::<INPUT>() as i32) } == all.len() as u32
}

/// Tests write the keys to a file. They must never reach the programs of the user.
fn test_file() -> Option<std::ffi::OsString> {
    std::env::var_os("TITIP_KEYS")
}

fn note(what: impl std::fmt::Display) -> Option<Result<(), String>> {
    test_file().map(|f| std::fs::OpenOptions::new().append(true).create(true).open(f)
        .and_then(|mut f| writeln!(f, "{what}")).map_err(|e| e.to_string()))
}

pub fn allowed() -> bool { true }
pub fn request() {}
pub fn open_settings() {}

/// Whether a program runs as administrator. One that does not even tell does.
fn is_admin(process: HANDLE) -> bool {
    // SAFETY: the sizes are right, and the handle is closed.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 { return true }
        let (mut e, mut n) = (TOKEN_ELEVATION::default(), 0);
        let ok = GetTokenInformation(token, TokenElevation, (&raw mut e).cast(), size_of::<TOKEN_ELEVATION>() as u32, &mut n);
        CloseHandle(token);
        ok != 0 && e.TokenIsElevated != 0
    }
}

#[derive(Default)]
struct Front {
    /// Its name for people.
    name: String,
    /// The name of its file.
    file: String,
    /// Windows drops keys and clicks for it, and does not say so.
    blocked: bool,
}

fn blocked(name: &str) -> String {
    format!("{name} runs as administrator on that computer, so Windows does not let Titip control it. Start {name} without that.")
}

/// The program that gets the keys.
fn front() -> Front {
    let mut buffer = [0u16; 1024];
    let mut n = buffer.len() as u32;
    // SAFETY: the buffer is as long as it says, and the handle is closed.
    let (ok, blocked) = unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), &mut id);
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if p.is_null() { return Default::default() }
        let ok = QueryFullProcessImageNameW(p, 0, buffer.as_mut_ptr(), &mut n);
        let blocked = is_admin(p) && !is_admin(GetCurrentProcess());
        CloseHandle(p);
        (ok != 0, blocked)
    };
    if !ok { return Default::default() }
    let file = Path::new(&String::from_utf16_lossy(&buffer[..n as usize])).file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    let name = match file.as_str() {
        "powerpnt" => "PowerPoint".into(),
        "winword" => "Word".into(),
        "msedge" => "Edge".into(),
        "windowsterminal" => "Terminal".into(),
        "soffice" => "LibreOffice".into(),
        "vlc" => "VLC".into(),
        // Windows shows its own apps, such as Settings, through this one.
        "applicationframehost" => "Windows".into(),
        f => f.chars().take(1).flat_map(char::to_uppercase).chain(f.chars().skip(1)).collect(),
    };
    Front { name, file, blocked }
}

/// Presses a key, and returns the name of the app in front. With the name `hello` it presses nothing.
pub fn press(name: &str) -> Result<String, String> {
    let Front { name: app, file, blocked: no } = if test_file().is_some() { Front { name: "Test".into(), ..Front::default() } } else { front() };
    // The keys for music and volume are for Windows itself.
    if no && !["louder", "quieter", "mute", "play", "next-track", "previous-track"].contains(&name) { return Err(blocked(&app)) }
    if name == "hello" { return Ok(app) }
    let (k, held) = key(name, &file).ok_or("This key needs a newer Titip on the computer.")?;
    if let Some(r) = note(name) { return r.map(|()| app) }
    if send(&holding(held, [stroke(k, true), stroke(k, false)])) { Ok(app) } else { Err("The key could not be pressed.".into()) }
}

/// What a finger on the touchpad of another device does.
#[derive(Clone, Debug, PartialEq)]
enum Act {
    Move(f64, f64),
    Scroll(f64, f64),
    /// With the right button if true, and with these modifiers.
    Click(bool, Vec<u16>),
    /// Holds the left button, to drag something.
    Down,
    Up,
    Type(String),
    Press(u16, Vec<u16>),
}

fn modifiers(v: &Value) -> Vec<u16> {
    v.as_array().into_iter().flatten().filter_map(|m| Some(match m.as_str()? {
        "control" => CTRL,
        "option" => ALT,
        "command" => WIN,
        "shift" => SHIFT,
        _ => return None,
    })).collect()
}

/// The key that types a sign, and what has to be held for it. This knows the layout of the keyboard.
fn code(c: &str) -> Option<(u16, Vec<u16>)> {
    if c == "space" { return Some((VK_SPACE, vec![])) }
    let mut all = c.encode_utf16();
    let (Some(one), None) = (all.next(), all.next()) else { return None };
    // SAFETY: takes a number.
    let found = unsafe { VkKeyScanW(one) };
    if found == -1 { return None }
    let held = [(1, SHIFT), (2, CTRL), (4, ALT)].into_iter().filter(|h| (found >> 8) & h.0 != 0).map(|h| h.1).collect();
    Some(((found & 0xff) as u16, held))
}

fn act(v: &Value) -> Option<Act> {
    let n = |i: usize| v[i].as_f64().filter(|n| n.is_finite()).map(|n| n.clamp(-5000.0, 5000.0));
    Some(match v[0].as_str()? {
        "move" => Act::Move(n(1)?, n(2)?),
        "scroll" => Act::Scroll(n(1)?, n(2)?),
        "click" => Act::Click(v[1] == "right", modifiers(&v[3])), // Windows counts the clicks itself
        "down" => Act::Down,
        "up" => Act::Up,
        "type" => Act::Type(v[1].as_str()?.chars().take(5000).collect()),
        "press" => {
            let (k, mut held) = match v[1].as_str()? {
                "return" => (VK_RETURN, vec![]),
                "tab" => (VK_TAB, vec![]),
                "delete" => (VK_BACK, vec![]),
                "escape" => (VK_ESCAPE, vec![]),
                "home" => (VK_HOME, vec![]),
                "end" => (VK_END, vec![]),
                "page-up" => (VK_PRIOR, vec![]),
                "page-down" => (VK_NEXT, vec![]),
                "left" => (VK_LEFT, vec![]),
                "right" => (VK_RIGHT, vec![]),
                "up" => (VK_UP, vec![]),
                "down" => (VK_DOWN, vec![]),
                c => code(c)?,
            };
            for m in modifiers(&v[2]) { if !held.contains(&m) { held.push(m) } }
            Act::Press(k, held)
        }
        _ => return None,
    })
}

/// Since when the left button is held, and when the finger was last heard of. With it, what is left of small movements.
static STATE: Mutex<(Option<Instant>, [f64; 4])> = Mutex::new((None, [0.0; 4]));
/// A phone that drags something says every few seconds that it is still there.
const LOST: Duration = Duration::from_secs(12);

/// The whole part of a movement. The rest is kept for the next one.
fn whole(rest: &mut f64, by: f64) -> i32 {
    *rest += by;
    let n = rest.trunc();
    *rest -= n;
    n as i32
}

/// The events of an act, except for a movement.
fn events(a: &Act, rest: &mut [f64; 4]) -> Vec<INPUT> {
    match a {
        Act::Move(..) => vec![],
        // One step of a wheel is 120, and moves about 100 pixels. The content follows the fingers.
        Act::Scroll(x, y) => {
            let (x, y) = (whole(&mut rest[2], -x * 1.2), whole(&mut rest[3], y * 1.2));
            [(MOUSEEVENTF_WHEEL, y), (MOUSEEVENTF_HWHEEL, x)].into_iter().filter(|e| e.1 != 0).map(|e| mouse(e.0, e.1)).collect()
        }
        Act::Click(right, held) => {
            let (down, up) = if *right { (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP) } else { (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP) };
            holding(held, [mouse(down, 0), mouse(up, 0)])
        }
        Act::Down => vec![mouse(MOUSEEVENTF_LEFTDOWN, 0)],
        Act::Up => vec![mouse(MOUSEEVENTF_LEFTUP, 0)],
        Act::Press(k, held) => holding(held, [stroke(*k, true), stroke(*k, false)]),
        Act::Type(text) => text.replace("\r\n", "\n").encode_utf16().flat_map(|c| if c == b'\n' as u16 {
            [stroke(VK_RETURN, true), stroke(VK_RETURN, false)]
        } else {
            [letter(c, true), letter(c, false)]
        }).collect(),
    }
}

fn perform(a: &Act, rest: &mut [f64; 4]) -> bool {
    if let Act::Move(x, y) = a {
        let (x, y) = (whole(&mut rest[0], *x), whole(&mut rest[1], *y));
        let mut p = POINT::default();
        // SAFETY: fills in the point. Windows keeps the pointer on the screens.
        return (x, y) == (0, 0) || unsafe { GetCursorPos(&mut p) != 0 && SetCursorPos(p.x + x, p.y + y) != 0 };
    }
    send(&events(a, rest))
}

/// Lets go of the left button if the device that held it is gone.
fn watch_held() {
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(1));
        let mut s = STATE.lock().unwrap();
        match s.0 {
            None => return,
            Some(t) if t.elapsed() > LOST => {
                s.0 = None;
                if note("Up").is_none() { perform(&Act::Up, &mut s.1); }
                return;
            }
            _ => {}
        }
    });
}

/// Moves the pointer, clicks and types, and returns the name of the app in front.
pub fn point(acts: &[Value]) -> Result<String, String> {
    let mut s = STATE.lock().unwrap();
    if s.0.is_some() { s.0 = Some(Instant::now()) }
    // Newer phones may know more than this computer.
    for a in acts.iter().take(500).filter_map(act) {
        match a {
            Act::Down if s.0.is_some() => continue,
            Act::Up if s.0.is_none() => continue,
            _ => {}
        }
        match note(format!("{a:?}")) {
            Some(r) => r?,
            None => if !perform(&a, &mut s.1) {
                return Err("Windows did not allow this. The program in front may run as administrator.".into());
            }
        }
        match a {
            Act::Down => { s.0 = Some(Instant::now()); watch_held() }
            Act::Up => s.0 = None,
            _ => {}
        }
    }
    if test_file().is_some() { return Ok("Test".into()) }
    let f = front();
    if f.blocked { Err(blocked(&f.name)) } else { Ok(f.name) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_finger_can_do_everything() {
        assert_eq!(act(&json!(["click", "right"])), Some(Act::Click(true, vec![])));
        assert_eq!(act(&json!(["press", "c", ["control"]])), Some(Act::Press(b'C' as u16, vec![CTRL])));
        assert_eq!(act(&json!(["press", "tab", ["option"]])), Some(Act::Press(VK_TAB, vec![ALT])));
        assert_eq!(act(&json!(["press", "space", ["command", "shift"]])), Some(Act::Press(VK_SPACE, vec![WIN, SHIFT])));
        for bad in [json!(["move", "far", 1]), json!(["format"]), json!("move"), json!(["press", "nothing"])] {
            assert_eq!(act(&bad), None, "{bad}");
        }
        let mut rest = [0.0; 4];
        assert_eq!(events(&Act::Click(false, vec![CTRL]), &mut rest).len(), 4);
        assert_eq!(events(&Act::Type("a👋\nb".into()), &mut rest).len(), 10);
        assert_eq!(events(&Act::Scroll(0.0, 0.5), &mut rest).len(), 0);
        assert_eq!(events(&Act::Scroll(0.0, 0.5), &mut rest).len(), 1);
    }

    #[test]
    fn small_movements_add_up() {
        let mut rest = 0.0;
        assert_eq!([0.4, 0.4, 0.4, -2.0].map(|x| whole(&mut rest, x)), [0, 0, 1, -1]);
    }

    #[test]
    fn slides_start_in_each_program() {
        for k in ["next", "previous", "start", "resume", "end", "black", "louder", "quieter", "mute", "play", "next-track", "previous-track"] {
            assert!(key(k, "").is_some(), "{k}");
        }
        assert_ne!(key("start", "chrome"), key("start", "powerpnt"));
        assert_eq!(key("rm", ""), None);
    }
}
