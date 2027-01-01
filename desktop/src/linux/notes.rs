//! Notifications of the desktop, over D-Bus. KDE has a field for an answer. Elsewhere, as in GNOME, the
//! button opens one in the window of Titip.
use crate::notes::{Did, Note, Tell};
use std::{collections::HashMap, sync::{Arc, Mutex, OnceLock, mpsc}};
use zbus::{blocking::{Connection, Proxy}, zvariant::Value};

const NAME: &str = "org.freedesktop.Notifications";

enum Job { Show { key: String, below: String, note: Note }, Remove(String) }

/// Wayland brings a window to the front only with a permit, which comes with a pressed button.
static PERMIT: Mutex<Option<String>> = Mutex::new(None);

unsafe extern "C" { fn gdk_wayland_display_set_startup_notification_id(display: *mut std::ffi::c_void, id: *const std::ffi::c_char); }

/// Lets the next window that asks for it come to the front. On the main thread.
pub fn use_permit() {
    use gtk::{gdk::Display, glib::{prelude::*, translate::ToGlibPtr}};
    let Some(id) = PERMIT.lock().unwrap().take().and_then(|p| std::ffi::CString::new(p).ok()) else { return };
    let Some(display) = Display::default().filter(|d| d.type_().name() == "GdkWaylandDisplay") else { return };
    let d: *mut gtk::gdk::ffi::GdkDisplay = display.to_glib_none().0;
    // SAFETY: it is a display of this kind, and the function copies the text.
    unsafe { gdk_wayland_display_set_startup_notification_id(d.cast(), id.as_ptr()) };
}

/// The desktop gives every notification a number.
#[derive(Default)]
struct Known { numbers: HashMap<String, u32>, keys: HashMap<u32, (String, Option<usize>)> }

impl Known {
    fn forget(&mut self, number: u32) -> Option<(String, Option<usize>)> {
        let k = self.keys.remove(&number)?;
        self.numbers.remove(&k.0);
        Some(k)
    }
}

fn work(jobs: mpsc::Receiver<Job>, tell: Tell) -> zbus::Result<()> {
    let bus = Connection::session()?;
    let proxy = Proxy::new(&bus, NAME, "/org/freedesktop/Notifications", NAME)?;
    let can: Vec<String> = proxy.call("GetCapabilities", &()).unwrap_or_default();
    let has = |c: &str| can.iter().any(|x| x == c);
    let known = Arc::new(Mutex::new(Known::default()));
    let (heard, listener, own) = (proxy.clone(), known.clone(), tell.clone());
    std::thread::spawn(move || {
        let Ok(signals) = heard.receive_all_signals() else { return };
        for m in signals {
            let (body, member) = (m.body(), m.header().member().map(|m| m.to_string()).unwrap_or_default());
            if member == "ActivationToken" {
                if let Ok((_, permit)) = body.deserialize::<(u32, String)>() { *PERMIT.lock().unwrap() = Some(permit) }
                continue;
            }
            let mut known = listener.lock().unwrap();
            // GNOME also reports the end of one whose button was pressed. That must not dismiss it on the phone, so it is forgotten first.
            let did = match member.as_str() {
                "ActionInvoked" => body.deserialize::<(u32, String)>().ok().and_then(|(n, a)| {
                    let (key, reply) = known.forget(n)?;
                    Some((key, match a.as_str() { "default" => Did::Open, "inline-reply" => Did::Act(reply?, None), a => Did::Act(a.parse().ok()?, None) }))
                }),
                "NotificationReplied" => body.deserialize::<(u32, String)>().ok().and_then(|(n, text)| {
                    let (key, reply) = known.forget(n)?;
                    Some((key, Did::Act(reply?, Some(text))))
                }),
                // 2: the user has dismissed it.
                "NotificationClosed" => body.deserialize::<(u32, u32)>().ok().and_then(|(n, why)| known.forget(n).filter(|_| why == 2).map(|k| (k.0, Did::Dismiss))),
                _ => None,
            };
            drop(known);
            if let Some((key, did)) = did { own(key, did) }
        }
    });
    for job in jobs {
        match job {
            Job::Remove(key) => {
                let number = { let mut k = known.lock().unwrap(); let n = k.numbers.get(&key).copied(); if let Some(n) = n { k.forget(n); } n };
                if let Some(n) = number { let _ = proxy.call::<_, _, ()>("CloseNotification", &(n,)); }
            }
            Job::Show { key, below, note } => {
                let inline = has("inline-reply");
                let mut actions = vec!["default".to_owned(), "Open Titip".into()];
                let reply = note.actions.iter().position(|a| a.reply);
                if has("actions") {
                    for (i, a) in note.actions.iter().enumerate() {
                        actions.extend([if a.reply && inline { "inline-reply".into() } else { i.to_string() }, if a.reply && !inline { format!("{}…", a.name) } else { a.name.clone() }]);
                    }
                }
                let text = if note.text.is_empty() { below } else { format!("{}\n{below}", note.text) };
                let text = if has("body-markup") { text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") } else { text };
                let mut hints: HashMap<&str, Value> = HashMap::from([("desktop-entry", Value::from(super::setup::ID)), ("urgency", Value::from(if note.quiet { 0u8 } else { 1 }))]);
                if note.quiet { hints.insert("suppress-sound", Value::from(true)); }
                // Held until the number is known, because an answer can come at once.
                let mut k = known.lock().unwrap();
                let before = k.numbers.get(&key).copied().unwrap_or(0);
                match proxy.call::<_, _, u32>("Notify", &("Titip", before, super::setup::ID, &note.title, text, actions, hints, -1i32)) {
                    Ok(n) => {
                        k.forget(before);
                        k.numbers.insert(key.clone(), n);
                        k.keys.insert(n, (key, reply));
                        tell(String::new(), Did::Blocked(false));
                    }
                    Err(e) => { eprintln!("no notification: {e}"); tell(String::new(), Did::Blocked(true)) }
                }
            }
        }
    }
    Ok(())
}

static WORKER: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();

pub fn show(key: &str, below: &str, n: &Note, tell: &Tell) {
    let worker = WORKER.get_or_init(|| {
        let ((send, jobs), tell) = (mpsc::channel(), tell.clone());
        std::thread::spawn(move || if let Err(e) = work(jobs, tell.clone()) { eprintln!("no notifications: {e}"); tell(String::new(), Did::Blocked(true)) });
        Mutex::new(send)
    });
    let _ = worker.lock().unwrap().send(Job::Show { key: key.into(), below: below.into(), note: n.clone() });
}

pub fn remove(key: &str) {
    if let Some(w) = WORKER.get() { let _ = w.lock().unwrap().send(Job::Remove(key.into())); }
}

/// The list in the window is enough: the desktop has forgotten them with the last run, and could show them as new.
pub fn restore(_: &str, _: Vec<(String, String, Note)>, _: Vec<String>, _: &Tell) {}

/// Only showing one tells.
pub fn check(_: &Tell) {}

pub fn open_settings() {}
