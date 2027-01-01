//! Preferences of this computer, and starting at login.
use crate::{config, share::{Edge, Places}};
#[cfg(target_os = "macos")]
use anyhow::Context;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::PathBuf};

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
    /// Move files directly when both devices are on the same network.
    pub lan: bool,
    /// Look for a new version every day.
    pub updates: bool,
    /// Keep a list of what was copied last.
    pub history: bool,
    /// On which side other computers are, that the mouse and keyboard of this one can control.
    pub places: BTreeMap<String, Edge>,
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
        Settings { auto_send: true, receive_dir: dir, view: "icons".into(), sort: "time".into(), reverse: false, lan: true, updates: true, history: true, places: BTreeMap::new(), swap: true, speeds: BTreeMap::new(), theme: "auto".into() }
    }
}

impl Settings {
    pub fn load() -> Self {
        let read = || serde_json::from_slice(&fs::read(config::dir().ok()?.join("settings.json")).ok()?).ok();
        read().unwrap_or_default()
    }
    pub fn mouse(&self) -> Places {
        (self.places.clone(), self.swap, self.speeds.clone())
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
