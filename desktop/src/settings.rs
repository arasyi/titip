//! Preferences of this computer, and starting at login.
use crate::{config, share::{Edge, Places}};
#[cfg(target_os = "macos")]
use anyhow::Context;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, BTreeSet}, fs, path::PathBuf};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Send what is copied here without being asked.
    pub auto_send: bool,
    pub receive_dir: PathBuf,
    /// How the files of a phone are shown: "icons" or "list", and their order.
    pub view: String,
    pub sort: String,
    pub reverse: bool,
    /// How wide the columns "Size" and "Modified" are, in pixels. 0 is as wide as they need.
    pub columns: [u16; 2],
    /// Move files directly when both devices are on the same network.
    pub lan: bool,
    /// Look for a new version every day.
    pub updates: bool,
    /// Keep a list of what was copied last.
    pub history: bool,
    /// On which side other computers are, that the mouse and keyboard of this one can control.
    pub places: BTreeMap<String, Edge>,
    /// Those that keep their side, but do not get the mouse now.
    pub mouse_off: BTreeSet<String>,
    /// For all of them, without forgetting which ones are on.
    pub mouse_paused: bool,
    /// Command and control trade places between a Mac and another system.
    pub swap: bool,
    /// How fast the pointer is on another computer, if not as usual.
    pub speeds: BTreeMap<String, f64>,
    /// "light", "dark", or "auto" to do as the system does.
    pub theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| ".".into());
        Settings { auto_send: true, receive_dir: dir, view: "icons".into(), sort: "time".into(), reverse: false, columns: [0; 2], lan: true, updates: true, history: true, places: BTreeMap::new(), mouse_off: BTreeSet::new(), mouse_paused: false, swap: true, speeds: BTreeMap::new(), theme: "auto".into() }
    }
}

impl Settings {
    pub fn load() -> Self {
        let read = || serde_json::from_slice(&fs::read(config::dir().ok()?.join("settings.json")).ok()?).ok();
        read().unwrap_or_default()
    }
    pub fn mouse(&self) -> Places {
        let on = self.places.iter().filter(|p| !self.mouse_paused && !self.mouse_off.contains(p.0)).map(|(d, e)| (d.clone(), *e)).collect();
        (on, self.swap, self.speeds.clone())
    }
    /// Returns the computer on the same side, which is off then. Only one can be there at a time.
    pub fn share_mouse(&mut self, id: &str, on: bool) -> Option<String> {
        if !on { self.mouse_off.insert(id.into()); return None }
        self.mouse_paused = false;
        // The first time, it gets a side that is free.
        let free = || [Edge::Right, Edge::Left, Edge::Above, Edge::Below].into_iter().find(|e| !self.places.values().any(|p| p == e)).unwrap_or(Edge::Right);
        let edge = self.places.get(id).copied().unwrap_or_else(free);
        self.places.insert(id.into(), edge);
        self.mouse_off.remove(id);
        let other = self.places.iter().find(|(d, e)| *d != id && **e == edge && !self.mouse_off.contains(*d))?.0.clone();
        self.mouse_off.insert(other.clone());
        Some(other)
    }
    /// A computer with a new place gets the mouse at once. One that was off stays off when it only moves.
    pub fn place(&mut self, id: &str, edge: Option<Edge>) -> Option<String> {
        let Some(e) = edge else {
            self.places.remove(id);
            self.mouse_off.remove(id);
            return None;
        };
        let paused = self.places.insert(id.into(), e).is_some() && self.mouse_paused;
        if self.mouse_off.contains(id) { return None }
        let other = self.share_mouse(id, true);
        self.mouse_paused = paused; // moving it is no reason to go on
        other
    }
    /// None means as the system does.
    pub fn theme(&self) -> Option<tao::window::Theme> {
        match self.theme.as_str() {
            "light" => Some(tao::window::Theme::Light),
            "dark" => Some(tao::window::Theme::Dark),
            _ => None,
        }
    }
    pub fn save(&self) -> Result<()> {
        config::write_private("settings.json", &serde_json::to_vec_pretty(self)?)
    }
}

#[cfg(target_os = "linux")]
pub use crate::linux::setup::autostart;
#[cfg(windows)]
pub use crate::win::setup::autostart;

/// A launch agent starts Titip at login, and again after a crash but not after "Quit".
#[cfg(target_os = "macos")]
pub mod autostart {
    use super::*;

    pub const LABEL: &str = "id.titip.desktop";

    fn plist() -> Result<PathBuf> {
        let name = format!("Library/LaunchAgents/{LABEL}.plist");
        Ok(dirs::home_dir().context("no home directory")?.join(name))
    }

    pub fn is_on() -> bool {
        plist().is_ok_and(|p| p.exists())
    }

    pub fn set(on: bool) -> Result<()> {
        let p = plist()?;
        if !on {
            // The running copy stays; it just does not start at the next login.
            return if p.exists() { Ok(fs::remove_file(p)?) } else { Ok(()) };
        }
        let xml = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let exe = xml(&std::env::current_exe()?.to_string_lossy());
        let log = dirs::home_dir().context("no home directory")?.join("Library/Logs/Titip.log");
        fs::create_dir_all(p.parent().unwrap())?;
        fs::write(p, format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key><array><string>{exe}</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardErrorPath</key><string>{}</string>
</dict></plist>
"#, xml(&log.to_string_lossy())))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_computer_on_each_side_has_the_mouse() {
        let on = |s: &Settings| s.mouse().0.into_keys().collect::<Vec<_>>();
        let mut s = Settings::default();
        assert_eq!(s.place("pc", Some(Edge::Right)), None);
        assert_eq!(s.place("fedora", Some(Edge::Left)), None);
        assert_eq!(on(&s), ["fedora", "pc"]);
        assert_eq!(s.place("fedora", Some(Edge::Right)), Some("pc".into()));
        assert_eq!((on(&s), s.places.len()), (vec!["fedora".into()], 2), "the other one keeps its side");
        assert_eq!(s.share_mouse("pc", true), Some("fedora".into()));
        assert_eq!(s.share_mouse("pc", false), None);
        assert_eq!(s.place("pc", Some(Edge::Above)), None);
        assert!(on(&s).is_empty(), "moving it does not turn it on");
        s.share_mouse("fedora", true);
        s.mouse_paused = true;
        assert!(on(&s).is_empty());
        s.place("fedora", Some(Edge::Below));
        s.place("fedora", Some(Edge::Right));
        assert!(s.mouse_paused, "moving one does not go on");
        s.mouse_paused = false;
        assert_eq!(on(&s), ["fedora"], "as before");
        s.mouse_paused = true;
        s.share_mouse("fedora", false);
        assert!(s.mouse_paused, "turning one off does not go on with the others");
        assert_eq!(s.share_mouse("new", true), None);
        assert_eq!(s.places["new"], Edge::Left, "the first free side");
        s.place("new", None);
        s.place("pc", None);
        assert_eq!(s.place("pc", Some(Edge::Above)), None);
        assert_eq!(on(&s), ["pc"]);
    }
}
