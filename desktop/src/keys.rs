//! Presses keys for another device: slides, music and volume.
//! macOS allows this only after the user has turned on Titip under Accessibility.
use objc2::{encode::{Encoding, RefEncode}, msg_send, rc::Retained};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSWorkspace};
use objc2_foundation::{NSDictionary, NSNumber, NSPoint, NSString};
use std::{ffi::c_void, io::Write, process::Command, sync::atomic::{AtomicBool, Ordering}, time::Duration};

#[repr(C)]
struct CGEvent { _p: [u8; 0] }
// SAFETY: this is how the Objective-C runtime describes a CGEventRef.
unsafe impl RefEncode for CGEvent {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CGEvent", &[]));
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> *mut CGEvent;
    fn CGEventSetFlags(e: *mut CGEvent, flags: u64);
    fn CGEventPost(tap: u32, e: *mut CGEvent);
    fn CFRelease(o: *const c_void);
}

const NONE: u64 = 0;
const SHIFT: u64 = 0x2_0000;
const COMMAND: u64 = 0x10_0000;
const OPTION: u64 = 0x8_0000;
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

/// Presses a key, and returns the name of the app in front. With the name `hello` it presses nothing.
pub fn press(name: &str) -> Result<String, String> {
    static ASKED: AtomicBool = AtomicBool::new(false);
    let (app, id) = if test_file().is_some() { ("Test".into(), String::new()) } else { front() };
    let k = key(name, &id);
    if k.is_none() && name != "hello" {
        return Err("This key needs a newer Titip on the computer.".into());
    }
    if !allowed() {
        if !ASKED.swap(true, Ordering::Relaxed) { request() }
        return Err("macOS does not let Titip press keys yet. On the computer, open System Settings, Privacy & \
            Security, Accessibility, and turn on Titip. If it is already on, remove it there and add it again.".into());
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
