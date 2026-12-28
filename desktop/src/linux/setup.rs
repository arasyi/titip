//! How Titip fits into the desktop. A package installs it, so there is nothing to copy.
use anyhow::{Context, Result, ensure};
use std::{fs, path::{Path, PathBuf}, process::Command};

/// The name of its entry in the menu, which also gives the window its icon.
pub const ID: &str = "id.titip.Titip";
pub const PROGRAM: &str = "/usr/bin/titip";

/// Starts Titip when the user logs in.
pub mod autostart {
    use super::*;

    fn file() -> Result<PathBuf> { Ok(dirs::config_dir().context("no folder for settings")?.join("autostart").join(format!("{ID}.desktop"))) }

    pub fn is_on() -> bool { file().is_ok_and(|f| f.exists()) }

    pub fn set(on: bool) -> Result<()> {
        let f = file()?;
        if !on { return if f.exists() { Ok(fs::remove_file(f)?) } else { Ok(()) } }
        // In quotes, these need a backslash, which needs one itself.
        let exe = std::env::current_exe()?.to_string_lossy().chars().flat_map(|c| {
            let mark = if "\"`$\\".contains(c) { "\\\\" } else { "" };
            mark.chars().chain(if c == '%' { "%%".chars().collect::<Vec<_>>() } else { vec![c] })
        }).collect::<String>();
        fs::create_dir_all(f.parent().unwrap())?;
        fs::write(f, format!("[Desktop Entry]\nType=Application\nName=Titip\nComment=Clipboard and files between your devices\nExec=\"{exe}\" run\nIcon={ID}\nX-GNOME-Autostart-enabled=true\n"))?;
        Ok(())
    }
}

/// Installs a package that was checked already. The desktop asks for the password.
pub fn update(data: &[u8]) -> Result<()> {
    ensure!(std::env::current_exe()?.starts_with("/usr/bin"), "only the installed app can update itself");
    let dir = crate::config::dir()?;
    let f = dir.join("update.rpm");
    crate::config::write_private("update.rpm", data)?;
    let done = Command::new("pkexec").args(["/usr/bin/dnf", "install", "-y"]).arg(&f).output();
    let _ = fs::remove_file(&f);
    let done = done.context("cannot ask for the password")?;
    match done.status.code() {
        Some(0) => Ok(()),
        Some(126 | 127) => anyhow::bail!("it was not allowed"),
        _ => anyhow::bail!("{}", String::from_utf8_lossy(&done.stderr).lines().last().unwrap_or("dnf did not work")),
    }
}

/// Starts the new version, which waits until this process has ended.
pub fn restart() -> Result<()> {
    Command::new(PROGRAM).arg("restarted").spawn()?;
    Ok(())
}

/// Shows a file in its folder.
pub fn reveal(p: &Path) {
    let p = p.to_owned();
    std::thread::spawn(move || {
        let show = || -> Result<()> {
            let uri = url::Url::from_file_path(&p).ok().context("bad path")?;
            zbus::blocking::Connection::session()?.call_method(Some("org.freedesktop.FileManager1"), "/org/freedesktop/FileManager1",
                Some("org.freedesktop.FileManager1"), "ShowItems", &(vec![uri.as_str()], ""))?;
            Ok(())
        };
        if show().is_err() && let Some(d) = p.parent() { let _ = Command::new("xdg-open").arg(d).status(); }
    });
}
