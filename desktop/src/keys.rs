//! Presses keys for another device: slides, music and volume. Moves the pointer and types for it, too.
//! macOS allows this only after the user has turned on Titip under Accessibility.
use objc2::{encode::{Encoding, RefEncode}, msg_send, rc::Retained};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSWorkspace};
use objc2_foundation::{NSDictionary, NSNumber, NSPoint, NSRect, NSString};
use serde_json::Value;
use std::{ffi::c_void, io::Write, process::Command, sync::{Mutex, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};

#[repr(C)]
pub struct CGEvent { _p: [u8; 0] }
// SAFETY: this is how the Objective-C runtime describes a CGEventRef.
unsafe impl RefEncode for CGEvent {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CGEvent", &[]));
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> *mut CGEvent;
    fn CGEventCreate(source: *const c_void) -> *mut CGEvent;
    fn CGEventCreateMouseEvent(source: *const c_void, kind: u32, at: NSPoint, button: u32) -> *mut CGEvent;
    fn CGEventCreateScrollWheelEvent2(source: *const c_void, units: u32, wheels: u32, y: i32, x: i32, z: i32) -> *mut CGEvent;
    fn CGEventKeyboardSetUnicodeString(e: *mut CGEvent, length: usize, text: *const u16);
    fn CGEventSetIntegerValueField(e: *mut CGEvent, field: u32, value: i64);
    fn CGEventGetLocation(e: *mut CGEvent) -> NSPoint;
    fn CGGetDisplaysWithPoint(at: NSPoint, max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> NSRect;
    fn CGEventSetFlags(e: *mut CGEvent, flags: u64);
    fn CGEventPost(tap: u32, e: *mut CGEvent);
    fn CFRelease(o: *const c_void);
}

const NONE: u64 = 0;
const SHIFT: u64 = 0x2_0000;
const COMMAND: u64 = 0x10_0000;
const OPTION: u64 = 0x8_0000;
const CONTROL: u64 = 0x4_0000;
const FN: u64 = 0x80_0000;
const ARROW: u64 = 0xA0_0000; // what a real arrow key has: on the number pad, with fn

#[derive(Clone, Copy, Debug, PartialEq)]
enum Key {
    /// A key code and the modifiers held with it.
    Plain(u16, u64),
    /// A key such as play or louder, which works in any app.
    Media(isize),
}

const HOME: Key = Key::Plain(115, 0x80_0000);
/// Keynote needs a moment before a show that has just started takes keys.
const SHOW_STARTS: Duration = Duration::from_millis(1500);

fn is_keynote(front: &str) -> bool {
    front.starts_with("com.apple.") && front.contains("Keynote")
}

/// `front` is the bundle id of the app that gets the keys.
fn key(name: &str, front: &str) -> Option<Key> {
    Some(match name {
        "next" => Key::Plain(124, ARROW),
        "previous" => Key::Plain(123, ARROW),
        // Keynote always plays from the chosen slide. For "start", `press` then goes to the first one.
        "start" | "resume" if is_keynote(front) => Key::Plain(35, COMMAND | OPTION),
        // PowerPoint and Google Slides
        "start" => Key::Plain(36, COMMAND | SHIFT),
        "resume" => Key::Plain(36, COMMAND),
        "end" => Key::Plain(53, NONE),
        "black" => Key::Plain(11, NONE), // B, in all of them
        "louder" => Key::Media(0),
        "quieter" => Key::Media(1),
        "mute" => Key::Media(7),
        "play" => Key::Media(16),
        "next-track" => Key::Media(17),
        "previous-track" => Key::Media(18),
        _ => return None,
    })
}

fn media(code: isize, down: bool) -> Option<Retained<NSEvent>> {
    let state = if down { 0xA } else { 0xB };
    NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
        NSEventType::SystemDefined, NSPoint::new(0.0, 0.0), NSEventModifierFlags(state << 8), 0.0, 0, None,
        8, (code << 16) | ((state as isize) << 8), -1)
}

/// Makes the event, and passes it on if `post`.
fn event(k: Key, down: bool, post: bool) -> bool {
    // SAFETY: the events are valid while they are used, and only what was created here is released.
    unsafe {
        match k {
            Key::Plain(code, flags) => {
                let e = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
                if e.is_null() { return false }
                CGEventSetFlags(e, flags); // not those that somebody holds on the keyboard
                if post { CGEventPost(0, e) }
                CFRelease(e.cast());
            }
            Key::Media(code) => {
                let Some(n) = media(code, down) else { return false };
                let e: *mut CGEvent = msg_send![&*n, CGEvent];
                if e.is_null() { return false }
                if post { CGEventPost(0, e) }
            }
        }
    }
    true
}

/// Tests write the keys to a file. They must never reach the apps of the user.
fn test_file() -> Option<std::ffi::OsString> {
    std::env::var_os("TITIP_KEYS")
}

/// Whether macOS lets Titip press keys.
pub fn allowed() -> bool {
    // SAFETY: takes no arguments.
    test_file().is_some() || unsafe { AXIsProcessTrusted() }
}

/// Lets macOS ask the user, if that is needed.
pub fn request() {
    if allowed() { return }
    let options = NSDictionary::from_slices(
        &[&*NSString::from_str("AXTrustedCheckOptionPrompt")], &[&*NSNumber::new_bool(true)]);
    // SAFETY: an NSDictionary is a CFDictionary.
    unsafe { AXIsProcessTrustedWithOptions(Retained::as_ptr(&options).cast()) };
}

pub fn open_settings() {
    let _ = Command::new("open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility").spawn();
}

/// The name and bundle id of the app that gets the keys.
fn front() -> (String, String) {
    let s = |s: Option<Retained<NSString>>| s.map(|s| s.to_string()).unwrap_or_default();
    objc2::rc::autoreleasepool(|_| NSWorkspace::sharedWorkspace().frontmostApplication()
        .map(|a| (s(a.localizedName()), s(a.bundleIdentifier()))).unwrap_or_default())
}

/// Why no key can be pressed now, if so. Asks the user once.
fn refused() -> Option<String> {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if allowed() { return None }
    if !ASKED.swap(true, Ordering::Relaxed) { request() }
    Some("macOS does not let Titip press keys yet. On the computer, open System Settings, Privacy & \
        Security, Accessibility, and turn on Titip. If it is already on, remove it there and add it again.".into())
}

/// Presses a key, and returns the name of the app in front. With the name `hello` it presses nothing.
pub fn press(name: &str) -> Result<String, String> {
    let (app, id) = if test_file().is_some() { ("Test".into(), String::new()) } else { front() };
    let k = key(name, &id);
    if k.is_none() && name != "hello" {
        return Err("This key needs a newer Titip on the computer.".into());
    }
    if let Some(why) = refused() { return Err(why) }
    let Some(k) = k else { return Ok(app) };
    if let Some(f) = test_file() {
        let done = std::fs::OpenOptions::new().append(true).create(true).open(f).and_then(|mut f| writeln!(f, "{name}"));
        return done.map(|_| app).map_err(|e| e.to_string());
    }
    let tap = |k| objc2::rc::autoreleasepool(|_| event(k, true, true) && event(k, false, true));
    let done = tap(k);
    if name == "start" && is_keynote(&id) {
        std::thread::spawn(move || {
            std::thread::sleep(SHOW_STARTS);
            if is_keynote(&front().1) { tap(HOME); }
        });
    }
    if done { Ok(app) } else { Err("The key could not be pressed.".into()) }
}

/// What a finger on the touchpad of another device does.
#[derive(Clone, Debug, PartialEq)]
enum Act {
    Move(f64, f64),
    Scroll(f64, f64),
    /// With the right button if true, as the first, second or third click in a row, and with these modifiers.
    Click(bool, i64, u64),
    /// Holds the left button, to drag something.
    Down,
    Up,
    Type(String),
    Press(u16, u64),
}

/// The key of a letter or sign on an American keyboard. Shortcuts go by the key.
fn code(c: &str) -> Option<(u16, u64)> {
    const KEYS: [&str; 51] = ["a", "s", "d", "f", "h", "g", "z", "x", "c", "v", "", "b", "q", "w", "e", "r", "y", "t", "1", "2", "3", "4", "6",
        "5", "=", "9", "7", "-", "8", "0", "]", "o", "u", "[", "i", "p", "", "l", "j", "'", "k", ";", "\\", ",", "/", "n", "m", ".", "", "space", "`"];
    match c {
        "" => None,
        "+" => Some((24, SHIFT)),
        "?" => Some((44, SHIFT)),
        _ => KEYS.iter().position(|k| *k == c).map(|i| (i as u16, NONE)),
    }
}

/// Modifiers by name, as flags.
fn modifiers(v: &Value) -> u64 {
    v.as_array().map_or(NONE, |a| a.iter().fold(NONE, |f, m| f | match m.as_str() {
        Some("control") => CONTROL,
        Some("option") => OPTION,
        Some("command") => COMMAND,
        Some("shift") => SHIFT,
        _ => NONE,
    }))
}

/// Does something while modifiers are held. Some things, such as switching apps, only work if they are really pressed.
fn holding(flags: u64, post: bool, act: impl FnOnce() -> bool) -> bool {
    let keys: Vec<_> = [(59, CONTROL), (58, OPTION), (55, COMMAND), (56, SHIFT)].into_iter().filter(|k| flags & k.1 != 0).collect();
    let mut on = NONE;
    let mut ok = true;
    for (code, flag) in &keys {
        on |= flag;
        ok &= event(Key::Plain(*code, on), true, post);
    }
    ok &= act();
    for (code, flag) in keys.iter().rev() {
        on &= !flag;
        ok &= event(Key::Plain(*code, on), false, post);
    }
    ok
}

fn act(v: &Value) -> Option<Act> {
    let n = |i: usize| v[i].as_f64().filter(|n| n.is_finite()).map(|n| n.clamp(-5000.0, 5000.0));
    Some(match v[0].as_str()? {
        "move" => Act::Move(n(1)?, n(2)?),
        "scroll" => Act::Scroll(n(1)?, n(2)?),
        "click" => Act::Click(v[1] == "right", v[2].as_i64().unwrap_or(1).clamp(1, 3), modifiers(&v[3])),
        "down" => Act::Down,
        "up" => Act::Up,
        "type" => Act::Type(v[1].as_str()?.chars().take(5000).collect()),
        "press" => {
            let (code, flags) = match v[1].as_str()? {
                "return" => (36, NONE),
                "tab" => (48, NONE),
                "delete" => (51, NONE),
                "escape" => (53, NONE),
                "home" => (115, FN),
                "page-up" => (116, FN),
                "end" => (119, FN),
                "page-down" => (121, FN),
                "left" => (123, ARROW),
                "right" => (124, ARROW),
                "down" => (125, ARROW),
                "up" => (126, ARROW),
                c => code(c)?,
            };
            Act::Press(code, flags | modifiers(&v[2]))
        }
        _ => return None,
    })
}

/// Keeps the pointer on the screens. `from` is where it is now.
fn on_screen(from: NSPoint, to: NSPoint) -> NSPoint {
    let display = |p| {
        let (mut d, mut n) = (0, 0);
        // SAFETY: there is room for the one display that is asked for.
        unsafe { CGGetDisplaysWithPoint(p, 1, &mut d, &mut n) };
        (n > 0).then_some(d)
    };
    if display(to).is_some() { return to }
    let Some(d) = display(from) else { return from };
    // SAFETY: takes a number.
    let b = unsafe { CGDisplayBounds(d) };
    NSPoint::new(to.x.clamp(b.origin.x, b.origin.x + b.size.width - 1.0), to.y.clamp(b.origin.y, b.origin.y + b.size.height - 1.0))
}

fn pointer() -> NSPoint {
    // SAFETY: an event that is made here, and released after its use.
    unsafe {
        let e = CGEventCreate(std::ptr::null());
        if e.is_null() { return NSPoint::new(0.0, 0.0) }
        let p = CGEventGetLocation(e);
        CFRelease(e.cast());
        p
    }
}

/// The parts of a text that fit in one event each, and where a line ends, nothing.
fn pieces(text: &str) -> Vec<Vec<u16>> {
    let mut all = vec![];
    for (i, line) in text.replace("\r\n", "\n").split('\n').enumerate() {
        if i > 0 { all.push(vec![]) }
        let mut part = vec![];
        for c in line.chars() {
            if part.len() + c.len_utf16() > 20 { all.push(std::mem::take(&mut part)) }
            part.extend_from_slice(c.encode_utf16(&mut [0; 2]));
        }
        if !part.is_empty() { all.push(part) }
    }
    all
}

/// Since when the left button is held, and when the finger was last heard of.
static HELD: Mutex<Option<Instant>> = Mutex::new(None);
/// A phone that drags something says every few seconds that it is still there.
const LOST: Duration = Duration::from_secs(12);

/// Makes the events of an act, and passes them on if `post`. `at` is where the pointer is.
fn perform(a: &Act, at: &mut NSPoint, held: bool, post: bool) -> bool {
    // SAFETY: the events are valid while they are used, and only what was created here is released.
    let send = |e: *mut CGEvent, fields: &[(u32, i64)], flags: u64| unsafe {
        if e.is_null() { return false }
        for (f, v) in fields { CGEventSetIntegerValueField(e, *f, *v) }
        CGEventSetFlags(e, flags);
        if post { CGEventPost(0, e) }
        CFRelease(e.cast());
        true
    };
    let give = |e, fields: &[(u32, i64)]| send(e, fields, NONE);
    // SAFETY: these take numbers only.
    let mouse = |kind, at, button| unsafe { CGEventCreateMouseEvent(std::ptr::null(), kind, at, button) };
    const CLICKS: u32 = 1;
    match a {
        Act::Move(x, y) => {
            let to = on_screen(*at, NSPoint::new(at.x + x, at.y + y));
            let by = [(4, (to.x - at.x) as i64), (5, (to.y - at.y) as i64)];
            *at = to;
            give(mouse(if held { 6 } else { 5 }, to, 0), &by)
        }
        // Like a wheel: macOS turns this around for natural scrolling, so that it follows the fingers.
        // SAFETY: takes numbers only.
        Act::Scroll(x, y) => give(unsafe { CGEventCreateScrollWheelEvent2(std::ptr::null(), 0, 2, -y.round() as i32, -x.round() as i32, 0) }, &[]),
        Act::Click(right, n, flags) => {
            let (down, up, button) = if *right { (3, 4, 1) } else { (1, 2, 0) };
            holding(*flags, post, || [down, up].iter().all(|kind| send(mouse(*kind, *at, button), &[(CLICKS, *n)], *flags)))
        }
        Act::Down => give(mouse(1, *at, 0), &[(CLICKS, 1)]),
        Act::Up => give(mouse(2, *at, 0), &[(CLICKS, 1)]),
        Act::Press(code, flags) => holding(*flags, post, || [true, false].iter().all(|down| event(Key::Plain(*code, *flags), *down, post))),
        Act::Type(text) => pieces(text).iter().all(|p| {
            if p.is_empty() { return perform(&Act::Press(36, NONE), at, held, post) }
            [true, false].iter().all(|down| {
                // SAFETY: the text is as long as it says, and is copied.
                let e = unsafe { CGEventCreateKeyboardEvent(std::ptr::null(), 0, *down) };
                if !e.is_null() { unsafe { CGEventKeyboardSetUnicodeString(e, p.len(), p.as_ptr()) } }
                give(e, &[])
            })
        }),
    }
}

/// Lets go of the left button if the device that held it is gone.
fn watch_held() {
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(1));
        let mut held = HELD.lock().unwrap();
        match *held {
            None => return,
            Some(t) if t.elapsed() > LOST => {
                *held = None;
                if note(&Act::Up).is_none() { perform(&Act::Up, &mut pointer(), true, true); }
                return;
            }
            _ => {}
        }
    });
}

/// In tests, writes down what would happen.
fn note(a: &Act) -> Option<std::io::Result<()>> {
    test_file().map(|f| std::fs::OpenOptions::new().append(true).create(true).open(f).and_then(|mut f| writeln!(f, "{a:?}")))
}

/// Moves the pointer, clicks and types, and returns the name of the app in front.
pub fn point(acts: &[Value]) -> Result<String, String> {
    if let Some(why) = refused() { return Err(why) }
    let mut held = HELD.lock().unwrap();
    if held.is_some() { *held = Some(Instant::now()) }
    let mut at = pointer();
    // Newer phones may know more than this computer.
    for a in acts.iter().take(500).filter_map(act) {
        match a {
            Act::Down if held.is_some() => continue,
            Act::Up if held.is_none() => continue,
            _ => {}
        }
        match note(&a) {
            Some(r) => r.map_err(|e| e.to_string())?,
            None => if !objc2::rc::autoreleasepool(|_| perform(&a, &mut at, held.is_some(), true)) {
                return Err("This did not work on the computer.".into());
            }
        }
        match a {
            Act::Down => { *held = Some(Instant::now()); watch_held() }
            Act::Up => *held = None,
            _ => {}
        }
    }
    Ok(if test_file().is_some() { "Test".into() } else { front().0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_finger_can_do_everything() {
        let acts = [json!(["move", 3, -4.5]), json!(["scroll", 0, 12]), json!(["click", "left", 2]), json!(["click", "right"]), json!(["down"]),
            json!(["up"]), json!(["type", "Grüße 👋, a long text with more than twenty letters\nand a line"]), json!(["press", "delete"]), json!(["press", "tab", ["command"]]), json!(["click", "left", 1, ["command"]])];
        let mut at = pointer();
        for a in &acts {
            assert!(perform(&act(a).unwrap(), &mut at, false, false), "{a}"); // made, but not carried out
        }
        assert_eq!(act(&json!(["click", "right"])), Some(Act::Click(true, 1, NONE)));
        assert_eq!(act(&json!(["press", "c", ["control"]])), Some(Act::Press(8, CONTROL)));
        assert_eq!(act(&json!(["press", "space", ["command", "shift"]])), Some(Act::Press(49, COMMAND | SHIFT)));
        assert_eq!((code("0"), code("k"), code("."), code("`"), code("é"), code("")), (Some((29, 0)), Some((40, 0)), Some((47, 0)), Some((50, 0)), None, None));
        assert_eq!(act(&json!(["move", "far", 1])), None);
        assert_eq!(act(&json!(["format"])), None);
        assert_eq!(act(&json!("move")), None);
    }

    #[test]
    fn texts_are_split_between_characters() {
        let p = pieces("1234567890123456789👋\n\nx");
        assert_eq!(p.iter().map(Vec::len).collect::<Vec<_>>(), [19, 2, 0, 0, 1]);
        assert_eq!(String::from_utf16(&p[1]).unwrap(), "👋");
    }

    #[test]
    fn the_pointer_stays_on_the_screens() {
        let at = pointer();
        let p = on_screen(at, NSPoint::new(1e6, -1e6));
        assert!(p.x < 1e5 && p.y > -1e5);
        assert_eq!(on_screen(at, at), at);
    }

    #[test]
    fn every_key_can_be_made() {
        for k in ["next", "previous", "start", "resume", "end", "black", "louder", "quieter", "mute", "play", "next-track", "previous-track"] {
            let k = key(k, "").unwrap();
            assert!(event(k, true, false) && event(k, false, false), "{k:?}"); // made, but not pressed
        }
        assert!(event(HOME, true, false));
        assert_ne!(key("start", ""), key("resume", ""));
        assert_eq!(key("start", "com.apple.iWork.Keynote"), Some(Key::Plain(35, COMMAND | OPTION)));
        assert_eq!(key("rm", ""), None);
    }
}
