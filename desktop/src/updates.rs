//! Finds and installs new versions. PROTOCOL.md describes the file that announces them.
#[cfg(target_os = "macos")]
use anyhow::bail;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use p256::{ecdsa::{Signature, VerifyingKey, signature::Verifier}, pkcs8::DecodePublicKey};
use reqwest::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, time::Duration};
#[cfg(target_os = "macos")]
use std::{os::unix::process::CommandExt, path::{Path, PathBuf}, process::Command};

const PAGE: &str = "https://arasyi.github.io/titip/";
/// Its other half never leaves the computer that makes releases.
const KEY: &str = include_str!("../../update-key.pub");
const MAX_SIZE: u64 = 200_000_000;
const PLATFORM: &str = if cfg!(windows) { "windows" } else if cfg!(target_os = "linux") { "linux" } else { "mac" };

#[derive(Deserialize)]
struct Signed { data: String, sig: String }

#[derive(Deserialize)]
struct Release { version: String, notes: String, files: HashMap<String, File> }

#[derive(Clone, Debug, Deserialize)]
struct File { path: String, size: u64, sha256: String }

#[derive(Clone, Debug)]
pub struct Update { pub version: String, pub notes: String, file: File }

fn number(v: &str) -> Option<[u32; 3]> {
    let n: Vec<u32> = v.split('.').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    n.try_into().ok()
}

/// Returns the release if it is genuine, newer than `mine`, and made for this system.
fn read(text: &str, key: &str, mine: &str) -> Result<Option<Update>> {
    let s: Signed = serde_json::from_str(text).context("the update page is not readable")?;
    let key = VerifyingKey::from_public_key_der(&STANDARD.decode(key.trim())?).ok().context("bad update key")?;
    let sig = Signature::from_der(&STANDARD.decode(&s.sig)?).ok().context("bad signature")?;
    key.verify(s.data.as_bytes(), &sig).ok().context("the update is not signed by Titip")?;
    let mut r: Release = serde_json::from_str(&s.data)?;
    if number(&r.version).context("bad version")? <= number(mine).context("bad own version")? { return Ok(None) }
    Ok(r.files.remove(PLATFORM).map(|file| Update { version: r.version, notes: r.notes, file }))
}

/// Tests use another page. The signature is checked all the same.
fn page() -> String {
    std::env::var("TITIP_UPDATES").unwrap_or_else(|_| PAGE.into())
}

fn client() -> Result<Client> {
    Ok(Client::builder().connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(300)).build()?)
}

pub async fn check() -> Result<Option<Update>> {
    let r = client()?.get(page() + "latest.json").send().await?.error_for_status()?;
    read(&r.text().await?, KEY, env!("CARGO_PKG_VERSION"))
}

/// The app bundle that is running.
#[cfg(target_os = "macos")]
fn bundle() -> Result<PathBuf> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let app = exe.ancestors().nth(3).filter(|a| a.extension().is_some_and(|e| e == "app"));
    Ok(app.context("only the installed app can update itself")?.into())
}

#[cfg(target_os = "macos")]
fn run(c: &mut Command) -> Result<()> {
    let o = c.output()?;
    ensure!(o.status.success(), "{:?}: {}", c.get_program(), String::from_utf8_lossy(&o.stderr).trim());
    Ok(())
}

/// Puts the new version in the place of this one, which keeps running until it is restarted.
pub async fn install(u: &Update) -> Result<()> {
    ensure!(u.file.size <= MAX_SIZE, "the update is too large");
    let mut r = client()?.get(page() + &u.file.path).send().await?.error_for_status()?;
    let mut data = Vec::new();
    while let Some(c) = r.chunk().await? {
        data.extend_from_slice(&c);
        ensure!(data.len() as u64 <= u.file.size, "the download is larger than announced");
    }
    ensure!(hex::encode(Sha256::digest(&data)) == u.file.sha256, "the download is damaged; try again later");
    put(&data)
}

#[cfg(target_os = "linux")]
fn put(data: &[u8]) -> Result<()> { crate::linux::setup::update(data) }

#[cfg(target_os = "linux")]
pub fn restart_after_exit() -> Result<()> { crate::linux::setup::restart() }

#[cfg(windows)]
fn put(data: &[u8]) -> Result<()> {
    let exe = std::env::current_exe()?;
    let new = exe.with_extension("new");
    std::fs::write(&new, data).context("cannot write to the folder of the app")?;
    crate::win::setup::replace(&exe, &new)
}

/// Starts the new version, which waits until this process has ended.
#[cfg(windows)]
pub fn restart_after_exit() -> Result<()> {
    crate::win::setup::start(&std::env::current_exe()?)
}

#[cfg(target_os = "macos")]
fn put(data: &[u8]) -> Result<()> {
    let app = bundle()?;
    // Next to the app, so that moving it is one step on the same disk.
    let parent = app.parent().context("no folder")?;
    let tmp = parent.join(format!(".titip-update-{}", std::process::id()));
    std::fs::create_dir(&tmp).context("cannot write to the folder of the app")?;
    let done = replace(&app, &tmp, data);
    let _ = std::fs::remove_dir_all(&tmp);
    done
}

#[cfg(target_os = "macos")]
fn replace(app: &Path, tmp: &Path, data: &[u8]) -> Result<()> {
    let (zip, new, old) = (tmp.join("new.zip"), tmp.join("new/Titip.app"), tmp.join("old.app"));
    std::fs::write(&zip, data)?;
    run(Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(&zip).arg(tmp.join("new")))?;
    run(Command::new("/usr/bin/codesign").args(["--verify", "--strict"]).arg(&new))?;
    ensure!(new.join("Contents/MacOS/titip").is_file(), "the update is incomplete");
    std::fs::rename(app, &old)?;
    if let Err(e) = std::fs::rename(&new, app) {
        std::fs::rename(&old, app)?;
        bail!("cannot replace the app: {e}");
    }
    Ok(())
}

/// Starts the app again as soon as this process has ended.
#[cfg(target_os = "macos")]
pub fn restart_after_exit() -> Result<()> {
    // The launch agent if there is one, so that it keeps watching over the app.
    Command::new("/bin/sh").arg("-c")
        .arg(r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done
launchctl kickstart "gui/$(id -u)/$3" 2>/dev/null || open "$2""#)
        .arg("sh").arg(std::process::id().to_string()).arg(bundle()?).arg(crate::settings::autostart::LABEL)
        .process_group(0) // launchd ends the group of this process
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::{ecdsa::{SigningKey, signature::Signer}, pkcs8::EncodePublicKey};

    #[test]
    fn only_a_newer_and_signed_version_is_taken() {
        let k = SigningKey::from_slice(&[7; 32]).unwrap();
        let public = STANDARD.encode(k.verifying_key().to_public_key_der().unwrap().as_bytes());
        let data = r#"{"version":"0.10.0","notes":"n","files":{"mac":{"path":"a.zip","size":1,"sha256":"00"},"windows":{"path":"a.zip","size":1,"sha256":"00"},"linux":{"path":"a.zip","size":1,"sha256":"00"}}}"#;
        let sig: Signature = k.sign(data.as_bytes());
        let text = |data: &str| serde_json::json!({ "data": data, "sig": STANDARD.encode(sig.to_der()) }).to_string();
        assert_eq!(read(&text(data), &public, "0.9.1").unwrap().unwrap().version, "0.10.0");
        assert!(read(&text(data), &public, "0.10.0").unwrap().is_none());
        assert!(read(&text(data), &public, "1.0.0").unwrap().is_none());
        assert!(read(&text(&data.replace("a.zip", "b.zip")), &public, "0.9.1").is_err());
        assert!(read(&text(data), KEY, "0.9.1").is_err());
    }
}
