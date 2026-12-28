//! Titip is one file. It puts itself in the user's folder for programs, and starts from there.
use super::wide;
use anyhow::{Context, Result, ensure};
use std::{fs, os::windows::process::CommandExt, path::{Path, PathBuf}, process::Command, ptr::null_mut};
use windows_sys::Win32::{
    Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW},
    System::{Console::{STD_ERROR_HANDLE, SetStdHandle}, Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW}},
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NO_WINDOW: u32 = 0x0800_0000;

pub fn hide(p: &Path) {
    // SAFETY: the path ends with a zero.
    unsafe { SetFileAttributesW(wide(p).as_ptr(), FILE_ATTRIBUTE_HIDDEN) };
}

/// Starts Titip when the user logs in.
pub mod autostart {
    use super::*;

    fn command() -> Result<String> {
        Ok(format!("\"{}\"", std::env::current_exe()?.display()))
    }

    pub fn is_on() -> bool {
        // SAFETY: only asks whether the value is there.
        unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide("Titip").as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), null_mut()) == 0 }
    }

    pub fn set(on: bool) -> Result<()> {
        let (key, name) = (wide(RUN), wide("Titip"));
        // SAFETY: the texts end with a zero, and the value is as long as it says.
        let code = if on {
            let v = wide(command()?);
            unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, v.as_ptr().cast(), v.len() as u32 * 2) }
        } else if is_on() {
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) }
        } else { 0 };
        ensure!(code == 0, "Windows refused it ({code})");
        Ok(())
    }
}

/// Where Titip belongs.
fn home() -> Result<PathBuf> {
    Ok(dirs::data_local_dir().context("no folder for programs")?.join("Programs").join("Titip").join("Titip.exe"))
}

/// Puts a program in the place of one that may be running: that can be renamed, but not replaced.
pub fn replace(exe: &Path, new: &Path) -> Result<()> {
    let old = exe.with_extension("old");
    let _ = fs::remove_file(&old);
    let there = exe.exists();
    if there { fs::rename(exe, &old).context("cannot move the old version away")? }
    if let Err(e) = fs::rename(new, exe) {
        if there { fs::rename(&old, exe)? }
        return Err(e).context("cannot put the new version in its place");
    }
    Ok(())
}

pub fn start(exe: &Path) -> Result<()> {
    Command::new(exe).arg("restarted").spawn()?;
    Ok(())
}

/// Offers to install a copy that was just downloaded. Returns true if that one goes on.
pub fn install() -> Result<bool> {
    let (me, to) = (std::env::current_exe()?, home()?);
    let _ = fs::remove_file(to.with_extension("old"));
    if cfg!(debug_assertions) || me.canonicalize().ok() == to.canonicalize().ok() { return Ok(false) }
    let text = if to.exists() { "Replace the installed Titip with this version?" } else { "Install Titip for this user? It then starts with Windows, and is in the Start menu." };
    let answer = rfd::MessageDialog::new().set_title("Titip").set_description(text).set_buttons(rfd::MessageButtons::YesNo).show();
    if answer != rfd::MessageDialogResult::Yes { return Ok(false) }
    let first = !to.exists();
    fs::create_dir_all(to.parent().unwrap())?;
    let new = to.with_extension("new");
    fs::copy(&me, &new)?;
    replace(&to, &new)?;
    shortcut(&to).unwrap_or_else(|e| eprintln!("no entry in the Start menu: {e:#}"));
    signal("quit"); // an older one that is running
    Command::new(&to).arg(if first { "installed" } else { "restarted" }).spawn()?;
    Ok(true)
}

fn shortcut(exe: &Path) -> Result<()> {
    let link = dirs::data_dir().context("no Start menu")?.join(r"Microsoft\Windows\Start Menu\Programs\Titip.lnk");
    let script = "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:TITIP_LINK); $s.TargetPath = $env:TITIP_EXE; $s.Save()";
    let done = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("TITIP_LINK", link).env("TITIP_EXE", exe).creation_flags(NO_WINDOW).status()?;
    ensure!(done.success(), "PowerShell refused it");
    Ok(())
}

/// Asks the copy that is running for something: "open" or "quit".
pub fn signal(what: &str) {
    if let Err(e) = crate::config::write_private("signal", what.as_bytes()) { eprintln!("cannot reach the other copy: {e:#}") }
}

pub fn signalled() -> Option<String> {
    let f = crate::config::dir().ok()?.join("signal");
    let what = fs::read_to_string(&f).ok()?;
    let _ = fs::remove_file(f);
    Some(what)
}

/// Shows a file in its folder.
pub fn reveal(p: &Path) {
    // Explorer has its own rules for quotes.
    let _ = Command::new("explorer").raw_arg(format!("/select,\"{}\"", p.display())).spawn();
}

/// A program with windows has nowhere to write its messages.
pub fn log() -> Result<()> {
    use std::os::windows::io::IntoRawHandle;
    let f = crate::config::dir()?.join("Titip.log");
    fs::create_dir_all(f.parent().unwrap())?;
    let long = fs::metadata(&f).is_ok_and(|m| m.len() > 1_000_000);
    let file = fs::OpenOptions::new().create(true).write(true).append(!long).truncate(long).open(f)?;
    // SAFETY: the file stays open until the program ends.
    unsafe { SetStdHandle(STD_ERROR_HANDLE, file.into_raw_handle()) };
    Ok(())
}
