//! Notifications of the phone, shown by the system of this computer. They are only in memory.
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// How many the window lists.
pub const MAX: usize = 50;

/// Leaves that many of each phone, so that a busy one does not push out the others. The newest are first.
pub fn limit<T>(all: &mut Vec<T>, phone: impl Fn(&T) -> &str) {
    let mut counts = std::collections::HashMap::<String, usize>::new();
    all.retain(|n| {
        let c = counts.entry(phone(n).to_owned()).or_default();
        *c += 1;
        *c <= MAX
    });
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Action {
    pub name: String,
    /// It wants a text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reply: bool,
}

/// What the phone says about one of its notifications. A later one with the same id replaces it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub ts: u64,
    /// It is no longer on the phone. The rest is empty then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub text: String,
    /// Without a sound, because it only changes what was there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<Action>,
}

impl Note {
    /// Another device should not be able to fill the screen or the memory.
    pub fn trimmed(mut self) -> Self {
        let cut = |s: &mut String, n: usize| if let Some((at, _)) = s.char_indices().nth(n) { s.truncate(at); s.push('…') };
        cut(&mut self.app, 60);
        cut(&mut self.title, 200);
        cut(&mut self.text, 2000);
        self.actions.truncate(4);
        self.actions.iter_mut().for_each(|a| cut(&mut a.name, 60));
        if self.title.is_empty() { self.title = self.app.clone() }
        self
    }
}

/// What the user did with a notification.
#[derive(Debug, Clone, PartialEq)]
pub enum Did {
    Open,
    Dismiss,
    /// Pressed this button, perhaps with a text.
    Act(usize, Option<String>),
    /// The system does not show notifications of Titip, or does so again.
    Blocked(bool),
}

/// Gets the key of the notification, from any thread.
pub type Tell = Arc<dyn Fn(String, Did) + Send + Sync>;

/// Names a notification among those of all devices.
pub fn key(device: &str, id: &str) -> String { format!("{device}.{id}") }

/// For the end-to-end checks: writes down what would be shown, and shows nothing.
#[cfg(debug_assertions)]
fn instead(line: &str) -> bool {
    use std::io::Write;
    let Some(f) = std::env::var_os("TITIP_NOTES") else { return std::env::var_os("TITIP_TEST_JS").is_some() && std::env::var_os("TITIP_SHOW").is_none() };
    let _ = std::fs::OpenOptions::new().append(true).create(true).open(f).and_then(|mut f| writeln!(f, "{line}"));
    true
}
#[cfg(not(debug_assertions))]
fn instead(_: &str) -> bool { false }

#[cfg(target_os = "macos")]
use crate::mac_notes as system;
#[cfg(target_os = "linux")]
use crate::linux::notes as system;
#[cfg(windows)]
use crate::win::notes as system;

/// Shows one. `from` is the name of the phone.
pub fn show(device: &str, from: &str, n: &Note, tell: &Tell) {
    let key = key(device, &n.id);
    if instead(&format!("show {key} {}", serde_json::to_string(n).unwrap_or_default())) { return }
    system::show(&key, &below(n, from), n, tell);
}

/// After a restart or a break: `new` were not known here, and `keys` are all that the phone still shows.
pub fn restore(device: &str, from: &str, new: &[Note], keys: Vec<String>, tell: &Tell) {
    if instead(&format!("restore {device} {} of {}", new.len(), keys.len())) { return }
    let new = new.iter().map(|n| (key(device, &n.id), below(n, from), Note { quiet: true, ..n.clone() })).collect();
    system::restore(&format!("{device}."), new, keys, tell);
}

fn below(n: &Note, from: &str) -> String {
    if n.app.is_empty() || n.app == n.title { from.to_owned() } else { format!("{}, {from}", n.app) }
}

pub fn remove(key: &str) {
    if !instead(&format!("remove {key}")) { system::remove(key) }
}

/// Finds out whether the system still shows none, and tells it with `Did::Blocked`.
pub fn check(tell: &Tell) { system::check(tell) }

/// Opens the place where the user can allow notifications again.
pub fn open_settings() { system::open_settings() }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_cannot_be_endless() {
        let a = || Action { name: "x".repeat(99), reply: false };
        let n = Note { app: "é".repeat(100), text: "ü".repeat(9000), actions: vec![a(), a(), a(), a(), a()], ..Note::default() }.trimmed();
        assert_eq!((n.app.chars().count(), n.text.chars().count(), n.actions.len(), n.actions[0].name.len()), (61, 2001, 4, 63));
        assert_eq!(n.title, n.app);
    }

    #[test]
    fn a_busy_phone_leaves_the_others_alone() {
        let mut all: Vec<(&str, usize)> = (0..70).map(|i| ("busy", i)).chain([("quiet", 0)]).collect();
        limit(&mut all, |n| n.0);
        assert_eq!((all.len(), all[MAX - 1], all[MAX]), (MAX + 1, ("busy", MAX - 1), ("quiet", 0)));
    }

    #[test]
    fn gone_needs_nothing_else() {
        let n: Note = serde_json::from_str(r#"{"id":"a","ts":1,"gone":true}"#).unwrap();
        assert!(n.gone && n.actions.is_empty());
    }
}
