//! Notifications of Windows, with its field for an answer.
use super::wide;
use crate::notes::{Did, Note, Tell};
use std::{collections::HashMap, sync::{Arc, Mutex, OnceLock, mpsc}};
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::{IReference, TypedEventHandler},
    UI::Notifications::{NotificationSetting, ToastActivatedEventArgs, ToastDismissalReason, ToastDismissedEventArgs, ToastNotification, ToastNotificationManager},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize},
    core::{HSTRING, IInspectable, Interface, Result},
};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};

/// The name under which Windows knows who sends a notification.
const ID: &str = if cfg!(debug_assertions) { "Titip.Test" } else { "Titip.Titip" };
const GROUP: &str = "phone";

enum Job { Show { key: String, below: String, note: Note }, Remove(String), Check }

fn register() {
    let set = |name: &str, value: &str| {
        let (key, name, v) = (wide(format!(r"Software\Classes\AppUserModelId\{ID}")), wide(name), wide(value));
        // SAFETY: the texts end with a zero, and the value is as long as it says.
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, v.as_ptr().cast(), v.len() as u32 * 2) };
    };
    set("DisplayName", "Titip");
    if let Ok(icon) = crate::config::dir().map(|d| d.join("icon.png"))
        && (icon.exists() || std::fs::write(&icon, include_bytes!("../../../packaging/titip.png")).is_ok()) { set("IconUri", &icon.to_string_lossy()) }
}

fn escaped(s: &str) -> String {
    s.chars().filter(|&c| !c.is_control() || c == '\n').map(|c| match c {
        '&' => "&amp;".into(), '<' => "&lt;".into(), '>' => "&gt;".into(), '"' => "&quot;".into(), c => c.to_string(),
    }).collect()
}

fn page(below: &str, n: &Note) -> String {
    let mut actions = String::new();
    for (i, a) in n.actions.iter().enumerate() {
        let name = escaped(&a.name);
        if a.reply { actions.insert_str(0, &format!("<input id=\"text\" type=\"text\" placeHolderContent=\"{name}\"/>")) }
        actions += &format!("<action content=\"{name}\" arguments=\"{i}\"{}/>", if a.reply { " hint-inputId=\"text\"" } else { "" });
    }
    format!("<toast launch=\"open\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text><text placement=\"attribution\">{}</text></binding></visual><actions>{actions}</actions>{}</toast>",
        escaped(&n.title), escaped(&n.text), escaped(below), if n.quiet { "<audio silent=\"true\"/>" } else { "" })
}

fn work(jobs: mpsc::Receiver<Job>, tell: Tell) -> Result<()> {
    // SAFETY: once, on this thread.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    register();
    // Windows only answers as long as they are kept.
    let known: Arc<Mutex<HashMap<String, ToastNotification>>> = Arc::default();
    let drop_ = |key: &str| {
        known.lock().unwrap().remove(key);
        ToastNotificationManager::History().and_then(|h| h.RemoveGroupedTagWithId(&HSTRING::from(key), &HSTRING::from(GROUP), &HSTRING::from(ID)))
    };
    // Their buttons belong to the last run, and do nothing any more. `restore` brings back what is still on the phone.
    let _ = ToastNotificationManager::History().and_then(|h| h.ClearWithId(&HSTRING::from(ID)));
    // Each time anew, so that it is not what was true at the start.
    let notifier = || ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(ID));
    let blocked = || notifier().and_then(|n| n.Setting()).is_ok_and(|s| s != NotificationSetting::Enabled);
    for job in jobs {
        let (key, below, note) = match job {
            Job::Remove(key) => { let _ = drop_(&key); continue }
            Job::Check => {
                let began = std::time::Instant::now();
                let b = blocked();
                if cfg!(debug_assertions) { eprintln!("asked Windows: blocked {b}, {:?} after {:?}", notifier().and_then(|n| n.Setting()), began.elapsed()) }
                tell(String::new(), Did::Blocked(b));
                continue
            }
            Job::Show { key, below, note } => (key, below, note),
        };
        let shown = (|| {
            let xml = XmlDocument::new()?;
            xml.LoadXml(&HSTRING::from(page(&below, &note)))?;
            let t = ToastNotification::CreateToastNotification(&xml)?;
            t.SetTag(&HSTRING::from(&key))?;
            t.SetGroup(&HSTRING::from(GROUP))?;
            t.SetSuppressPopup(note.quiet)?;
            let (k, all, own) = (key.clone(), known.clone(), tell.clone());
            t.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, e| {
                let Some(e) = e.as_ref().and_then(|e| e.cast::<ToastActivatedEventArgs>().ok()) else { return Ok(()) };
                all.lock().unwrap().remove(&k); // what follows is not a dismissal
                let text = e.UserInput().and_then(|i| i.Lookup(&HSTRING::from("text"))).and_then(|v| v.cast::<IReference<HSTRING>>()?.Value()).ok().map(|t| t.to_string());
                own(k.clone(), e.Arguments()?.to_string().parse().map_or(Did::Open, |n| Did::Act(n, text)));
                Ok(())
            }))?;
            let (k, all, own) = (key.clone(), known.clone(), tell.clone());
            t.Dismissed(&TypedEventHandler::<ToastNotification, ToastDismissedEventArgs>::new(move |t, e| {
                let mine = all.lock().unwrap().get(&k).is_some_and(|x| t.as_ref() == Some(x)); // and not one that was replaced
                if mine && e.as_ref().is_some_and(|e| e.Reason() == Ok(ToastDismissalReason::UserCanceled)) {
                    all.lock().unwrap().remove(&k);
                    own(k.clone(), Did::Dismiss);
                }
                Ok(())
            }))?;
            known.lock().unwrap().insert(key.clone(), t.clone());
            notifier()?.Show(&t)
        })();
        if let Err(e) = &shown { eprintln!("no notification: {e}") }
        tell(String::new(), Did::Blocked(shown.is_err() || blocked()));
    }
    Ok(())
}

static WORKER: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();

fn send(job: Job, tell: &Tell) {
    let worker = WORKER.get_or_init(|| {
        let ((send, jobs), tell) = (mpsc::channel(), tell.clone());
        std::thread::spawn(move || if let Err(e) = work(jobs, tell.clone()) { eprintln!("no notifications: {e}"); tell(String::new(), Did::Blocked(true)) });
        Mutex::new(send)
    });
    let _ = worker.lock().unwrap().send(job);
}

pub fn show(key: &str, below: &str, n: &Note, tell: &Tell) {
    send(Job::Show { key: key.into(), below: below.into(), note: n.clone() }, tell);
}

/// Puts them into the list again, without a pop-up.
pub fn restore(_: &str, new: Vec<(String, String, Note)>, _: Vec<String>, tell: &Tell) {
    check(tell); // starts the thread, which clears the list
    for (key, below, note) in new.into_iter().rev() { send(Job::Show { key, below, note }, tell) }
}

pub fn check(tell: &Tell) { send(Job::Check, tell) }

pub fn remove(key: &str) {
    if let Some(w) = WORKER.get() { let _ = w.lock().unwrap().send(Job::Remove(key.into())); }
}

pub fn open_settings() {
    let _ = std::process::Command::new("explorer").arg("ms-settings:notifications").spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::Action;

    #[test]
    fn windows_can_read_any_text() {
        let n = Note { title: "A & B <x>\u{7}".into(), text: "one\ntwo \"three\" 👋".into(), actions: vec![Action { name: "Mark \"read\"".into(), reply: false }, Action { name: "Reply".into(), reply: true }], ..Note::default() };
        let xml = XmlDocument::new().unwrap();
        xml.LoadXml(&HSTRING::from(page("Chat, Phone", &n))).unwrap();
        assert_eq!(xml.SelectNodes(&HSTRING::from("//action")).unwrap().Length().unwrap(), 2);
    }
}
