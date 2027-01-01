//! The real mouse and keyboard of this Mac, for `share`: watches them, takes them away, and moves them for another computer.
//! The mouse is watched only while another computer is connected, and the keys only while that one has the mouse.
use crate::{hid, keys, share::{self, Did, Screen}};
use objc2_foundation::{NSNumber, NSPoint, NSRect, NSString};
use std::{ffi::{CStr, c_char, c_void}, ptr::{null, null_mut}, sync::{Mutex, atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering}}, time::{Duration, Instant}};

type Event = *mut keys::CGEvent;
type Port = *mut c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(tap: u32, place: u32, options: u32, mask: u64, f: extern "C" fn(*mut c_void, u32, Event, *mut c_void) -> Event, info: *mut c_void) -> Port;
    fn CGEventTapEnable(port: Port, on: bool);
    fn CGEventGetIntegerValueField(e: Event, field: u32) -> i64;
    fn CGEventSetIntegerValueField(e: Event, field: u32, value: i64);
    fn CGEventGetLocation(e: Event) -> NSPoint;
    fn CGEventGetFlags(e: Event) -> u64;
    fn CGEventSetFlags(e: Event, flags: u64);
    fn CGEventCreate(source: *const c_void) -> Event;
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> Event;
    fn CGEventCreateMouseEvent(source: *const c_void, kind: u32, at: NSPoint, button: u32) -> Event;
    fn CGEventCreateScrollWheelEvent2(source: *const c_void, units: u32, wheels: u32, y: i32, x: i32, z: i32) -> Event;
    fn CGEventPost(tap: u32, e: Event);
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    fn CGAssociateMouseAndMouseCursorPosition(on: bool) -> i32;
    fn CGWarpMouseCursorPosition(to: NSPoint) -> i32;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayHideCursor(display: u32) -> i32;
    fn CGDisplayShowCursor(display: u32) -> i32;
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> NSRect;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: *const c_void;
    fn CFMachPortCreateRunLoopSource(a: *const c_void, port: Port, order: isize) -> *mut c_void;
    fn CFMachPortInvalidate(port: Port);
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopAddSource(l: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopRun();
    fn CFRunLoopStop(l: *mut c_void);
    fn CFRelease(o: *const c_void);
}

unsafe extern "C" { fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void; }

const LEFT: [u32; 3] = [1, 2, 6]; // down, up, and moved while down
const RIGHT: [u32; 3] = [3, 4, 7];
const OTHER: [u32; 3] = [25, 26, 27];
const MOVED: u32 = 5;
const WHEEL: u32 = 22;
const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const FLAGS: u32 = 12;
const STOPPED: [u32; 2] = [0xFFFF_FFFE, 0xFFFF_FFFF]; // too slow, or by the user
const CLICKS: u32 = 1;
const BUTTON: u32 = 3;
const KEY: u32 = 9;
const REPEAT: u32 = 8;
const FROM: u32 = 41;

/// Modifiers: the number of the key, and what is set in an event while it is held.
const MODIFIERS: [(u16, u64); 8] = [(0xE0, 0x4_0001), (0xE1, 0x2_0002), (0xE2, 0x8_0020), (0xE3, 0x10_0008),
    (0xE4, 0x4_2000), (0xE5, 0x2_0004), (0xE6, 0x8_0040), (0xE7, 0x10_0010)];

static MOUSE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static KEYS: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static LOOP: Mutex<Option<usize>> = Mutex::new(None);
static GRABBED: AtomicBool = AtomicBool::new(false);
static HELD: AtomicU64 = AtomicU64::new(0);

pub fn ready() -> bool { keys::allowed() }

extern "C" fn tapped(_: *mut c_void, kind: u32, e: Event, _: *mut c_void) -> Event {
    // SAFETY: macOS gives a valid event, which stays its own.
    unsafe {
        if STOPPED.contains(&kind) {
            share::interrupted();
            let m = MOUSE.load(Ordering::Relaxed);
            if !m.is_null() { CGEventTapEnable(m, true) }
            return e;
        }
        let n = |f| CGEventGetIntegerValueField(e, f);
        if n(FROM) == i64::from(std::process::id()) { return e } // made by Titip
        let button = |down| Some(Did::Button(n(BUTTON).clamp(0, 9) as u8, down));
        let by = |held| Some(Did::Move(n(4) as f64, n(5) as f64, held));
        let did = match kind {
            MOVED => by(false),
            k if k == LEFT[2] || k == RIGHT[2] || k == OTHER[2] => by(true),
            k if k == LEFT[0] || k == RIGHT[0] || k == OTHER[0] => button(true),
            k if k == LEFT[1] || k == RIGHT[1] || k == OTHER[1] => button(false),
            WHEEL => Some(Did::Scroll(n(97) as f64, n(96) as f64)),
            KEY_DOWN | KEY_UP => hid::from_mac(n(KEY) as u16).map(|k| Did::Key(k, kind == KEY_DOWN)),
            FLAGS => match hid::from_mac(n(KEY) as u16) {
                // It only says that it was switched, so the other computer gets a whole press.
                Some(hid::CAPS) => { share::did(Did::Key(hid::CAPS, true), (0.0, 0.0)); Some(Did::Key(hid::CAPS, false)) }
                Some(k) => MODIFIERS.iter().find(|m| m.0 == k).map(|m| Did::Key(k, CGEventGetFlags(e) & m.1 & 0xFFFF != 0)),
                None => None,
            },
            _ => None,
        };
        let at = CGEventGetLocation(e);
        if did.is_some_and(|d| share::did(d, (at.x, at.y))) { null_mut() } else { e }
    }
}

fn mask(kinds: &[u32]) -> u64 { kinds.iter().fold(0, |m, k| m | 1 << k) }

pub fn start() {
    let mut now = LOOP.lock().unwrap();
    if now.is_some() { return }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("mouse-tap".into()).spawn(move || {
        // SAFETY: the ports live until the loop has ended, and are released once.
        unsafe {
            let tap = |kinds: &[u32]| CGEventTapCreate(1, 0, 0, mask(kinds), tapped, null_mut());
            let mouse = tap(&[&LEFT[..], &RIGHT, &OTHER, &[MOVED, WHEEL]].concat());
            let keys = tap(&[KEY_DOWN, KEY_UP, FLAGS]);
            if mouse.is_null() || keys.is_null() {
                eprintln!("macOS does not let Titip watch the mouse");
                for p in [mouse, keys] { if !p.is_null() { CFMachPortInvalidate(p); CFRelease(p) } }
                let _ = tx.send(None);
                return;
            }
            CGEventTapEnable(keys, false);
            let l = CFRunLoopGetCurrent();
            for p in [mouse, keys] {
                let s = CFMachPortCreateRunLoopSource(null(), p, 0);
                CFRunLoopAddSource(l, s, kCFRunLoopCommonModes);
                CFRelease(s);
            }
            MOUSE.store(mouse, Ordering::Relaxed);
            KEYS.store(keys, Ordering::Relaxed);
            let _ = tx.send(Some(l as usize));
            CFRunLoopRun();
            for (at, p) in [(&MOUSE, mouse), (&KEYS, keys)] {
                at.store(null_mut(), Ordering::Relaxed);
                CFMachPortInvalidate(p);
                CFRelease(p);
            }
        }
    }).expect("a new thread");
    *now = rx.recv_timeout(Duration::from_secs(5)).ok().flatten();
}

pub fn stop() {
    // SAFETY: the loop runs until it is stopped here.
    if let Some(l) = LOOP.lock().unwrap().take() { unsafe { CFRunLoopStop(l as *mut c_void) } }
}

/// Without this, macOS hides the pointer only for the app in front. It is not documented, so it may be missing.
fn allow_hiding() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        // SAFETY: these are the types that other programs use for the two functions, and both are checked to exist.
        let find = |name: &CStr| dlsym(-2isize as *mut c_void, name.as_ptr());
        let (own, set) = (find(c"_CGSDefaultConnection"), find(c"CGSSetConnectionProperty"));
        if own.is_null() || set.is_null() { return }
        let own: extern "C" fn() -> i32 = std::mem::transmute(own);
        let set: extern "C" fn(i32, i32, *const c_void, *const c_void) -> i32 = std::mem::transmute(set);
        let (name, yes) = (NSString::from_str("SetsCursorInBackground"), NSNumber::new_bool(true));
        set(own(), own(), (&raw const *name).cast(), (&raw const *yes).cast());
    });
}

pub fn grab(on: bool, to: (f64, f64)) {
    if GRABBED.swap(on, Ordering::Relaxed) == on { return }
    allow_hiding();
    // SAFETY: takes numbers, and ports that are checked.
    unsafe {
        let keys = KEYS.load(Ordering::Relaxed);
        if !keys.is_null() { CGEventTapEnable(keys, on) }
        if on {
            CGAssociateMouseAndMouseCursorPosition(false);
            CGDisplayHideCursor(CGMainDisplayID());
        } else {
            CGWarpMouseCursorPosition(NSPoint::new(to.0, to.1));
            CGAssociateMouseAndMouseCursorPosition(true);
            CGDisplayShowCursor(CGMainDisplayID());
        }
    }
}

pub fn held() -> Vec<u16> {
    // SAFETY: takes numbers.
    hid::all().filter(|h| hid::to_mac(*h).is_some_and(|k| unsafe { CGEventSourceKeyState(0, k) })).collect()
}

/// The main screen is the first one.
pub fn screens() -> Vec<Screen> {
    let (mut all, mut n) = ([0; 16], 0);
    // SAFETY: there is room for as many as it says.
    unsafe {
        CGGetActiveDisplayList(16, all.as_mut_ptr(), &mut n);
        all[..n.min(16) as usize].iter().map(|d| CGDisplayBounds(*d)).map(|b| Screen { x: b.origin.x, y: b.origin.y, w: b.size.width, h: b.size.height }).collect()
    }
}

/// macOS counts in points itself.
pub fn scale(_: (f64, f64)) -> f64 { 1.0 }

pub fn position() -> (f64, f64) {
    // SAFETY: an event that is made here, and released after its use.
    unsafe {
        let e = CGEventCreate(null());
        if e.is_null() { return (0.0, 0.0) }
        let p = CGEventGetLocation(e);
        CFRelease(e.cast());
        (p.x, p.y)
    }
}

/// Passes on an event that was made here.
fn give(e: Event, fields: &[(u32, i64)], more: u64) -> bool {
    if e.is_null() { return false }
    // SAFETY: it is valid, and released once.
    unsafe {
        for (f, v) in fields { CGEventSetIntegerValueField(e, *f, *v) }
        CGEventSetFlags(e, HELD.load(Ordering::Relaxed) | more);
        if !cfg!(test) { CGEventPost(0, e) }
        CFRelease(e.cast());
    }
    true
}

fn of(button: u8) -> ([u32; 3], u32) {
    match button { 0 => (LEFT, 0), 1 => (RIGHT, 1), n => (OTHER, n.into()) }
}

pub fn go(to: (f64, f64), button: Option<u8>) {
    let from = position();
    let (kind, n) = button.map_or((MOVED, 0), |b| { let (k, n) = of(b); (k[2], n) });
    // SAFETY: takes numbers.
    let e = unsafe { CGEventCreateMouseEvent(null(), kind, NSPoint::new(to.0, to.1), n) };
    give(e, &[(4, (to.0 - from.0).round() as i64), (5, (to.1 - from.1).round() as i64)], 0);
}

pub fn button(n: u8, down: bool) {
    /// The button, when and where it was pressed last, and how often in a row. macOS does not count this itself.
    static LAST: Mutex<Option<(u8, Instant, (f64, f64), i64)>> = Mutex::new(None);
    let at = position();
    let mut last = LAST.lock().unwrap();
    let count = match *last {
        Some((b, _, _, c)) if !down && b == n => c,
        Some((b, t, p, c)) if b == n && t.elapsed() < Duration::from_millis(500) && (p.0 - at.0).abs() < 5.0 && (p.1 - at.1).abs() < 5.0 => c % 3 + 1,
        _ => 1,
    };
    if down { *last = Some((n, Instant::now(), at, count)) }
    let (kinds, number) = of(n);
    // SAFETY: takes numbers.
    let e = unsafe { CGEventCreateMouseEvent(null(), kinds[usize::from(!down)], NSPoint::new(at.0, at.1), number) };
    give(e, &[(CLICKS, count)], 0);
}

pub fn scroll(x: f64, y: f64) {
    // SAFETY: takes numbers. The unit is a pixel.
    give(unsafe { CGEventCreateScrollWheelEvent2(null(), 0, 2, y.round() as i32, x.round() as i32, 0) }, &[], 0);
}

/// What a real key has besides the modifiers: the arrows are on the number pad, and some count as held with fn.
fn extra(hid: u16) -> u64 {
    match hid {
        0x4F..=0x52 => 0xA0_0000,
        0x3A..=0x45 | 0x49..=0x4E | 0x68..=0x6A => 0x80_0000,
        0x53..=0x63 => 0x20_0000,
        _ => 0,
    }
}

pub fn key(hid: u16, down: bool) -> bool {
    static DOWN: Mutex<Vec<u16>> = Mutex::new(vec![]);
    let Some(code) = hid::to_mac(hid) else { return false };
    let mut all = DOWN.lock().unwrap();
    let again = down && all.contains(&hid);
    all.retain(|k| *k != hid);
    if down { all.push(hid) }
    HELD.store(MODIFIERS.iter().filter(|m| all.contains(&m.0)).fold(0, |f, m| f | m.1), Ordering::Relaxed);
    // SAFETY: takes numbers.
    give(unsafe { CGEventCreateKeyboardEvent(null(), code, down) }, &[(REPEAT, again.into())], extra(hid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_can_be_made() { // made, but not pressed
        for h in hid::all().filter(|h| hid::to_mac(*h).is_some()) { assert!(key(h, true) && key(h, false), "{h:x}") }
        key(0xE3, true);
        assert_eq!(HELD.load(Ordering::Relaxed), 0x10_0008);
        key(0xE3, false);
        assert_eq!(HELD.load(Ordering::Relaxed), 0);
        assert!(!key(0x46, true)); // a Mac has no such key
    }

    #[test]
    fn there_is_a_screen_with_the_pointer() {
        let p = position();
        let all = screens();
        assert!(all.is_empty() || all.iter().any(|s| p.0 >= s.x - 1.0 && p.0 <= s.x + s.w + 1.0), "{p:?} {all:?}");
    }
}
