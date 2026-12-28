//! What was copied last, here and on the other devices. It stays on this computer.
use crate::{config, files::MAX_IMAGE};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const KEEP: usize = 20;
/// Pictures that are still being sent, or are only on the clipboard, may be used for this long.
const UNUSED: Duration = Duration::from_secs(3600);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    Text(String),
    Image(Image),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Image {
    /// Its name in the folder of the history.
    pub file: String,
    pub width: u32,
    pub height: u32,
    pub size: u64,
    pub hash: String,
}

impl Image {
    /// Looks at a picture that is in the folder.
    pub fn read(path: &Path) -> Result<Self> {
        let size = fs::metadata(path)?.len();
        if size > MAX_IMAGE {
            bail!("the picture is larger than 20 MB");
        }
        let data = fs::read(path)?;
        let (width, height) = dimensions(&data).context("not a picture")?;
        let file = path.file_name().context("no name")?.to_string_lossy().into_owned();
        Ok(Image { file, width, height, size, hash: hex::encode(Sha256::digest(&data)) })
    }

    pub fn path(&self) -> Result<PathBuf> {
        Ok(dir()?.join(&self.file))
    }

    pub fn format(&self) -> &'static str {
        if self.file.ends_with(".png") { "image/png" } else { "image/jpeg" }
    }
}

impl What {
    fn same(&self, other: &What) -> bool {
        match (self, other) {
            (What::Text(a), What::Text(b)) => a == b,
            (What::Image(a), What::Image(b)) => a.hash == b.hash,
            _ => false,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub ts: u64,
    /// The name of the device it came from, or nothing if it was copied here.
    pub from: String,
    pub what: What,
}

/// The folder for the list and its pictures. Only this user can open it.
pub fn dir() -> Result<PathBuf> {
    let d = config::dir()?.join("clips");
    if !d.exists() {
        fs::create_dir_all(&d)?;
        #[cfg(unix)]
        fs::set_permissions(&d, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    }
    Ok(d)
}

/// Whether a text is just where something is, as browsers add to a copied picture.
pub fn is_address(text: &str) -> bool {
    let t = text.trim();
    !t.contains(char::is_whitespace) && ["http://", "https://", "data:", "file:"].iter().any(|p| t.starts_with(p))
}

/// Width and height of a PNG or JPEG file, or nothing if it is something else.
fn dimensions(b: &[u8]) -> Option<(u32, u32)> {
    let two = |i: usize| Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32);
    let size = if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        let four = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
        (four(16)?, four(20)?)
    } else if b.starts_with(&[0xff, 0xd8]) {
        let mut i = 2;
        loop {
            match (b.get(i)?, *b.get(i + 1)?) {
                (0xff, 0xff) => i += 1,
                (0xff, m @ 0xc0..=0xcf) if ![0xc4, 0xc8, 0xcc].contains(&m) => break (two(i + 7)?, two(i + 5)?),
                (0xff, _) => i += 2 + two(i + 2)? as usize,
                _ => return None,
            }
        }
    } else {
        return None;
    };
    (size.0 > 0 && size.1 > 0).then_some(size)
}

pub struct History {
    pub items: Vec<Item>,
    on: bool,
}

impl History {
    pub fn load(on: bool) -> Self {
        let read = || serde_json::from_slice(&fs::read(dir().ok()?.join("history.json")).ok()?).ok();
        let h = History { items: if on { read().unwrap_or_default() } else { vec![] }, on };
        h.sweep(Duration::ZERO);
        h
    }

    /// Turning it off also forgets what is there.
    pub fn set(&mut self, on: bool) {
        self.on = on;
        if !on { self.clear() }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Puts something on top. What is there already moves up.
    pub fn add(&mut self, what: What, from: &str, ts: u64) {
        if self.on {
            self.items.retain(|i| !i.what.same(&what));
            self.items.insert(0, Item { id: config::random_hex::<8>(), ts, from: from.into(), what });
            self.items.truncate(KEEP);
            self.save();
        }
        self.sweep(UNUSED);
    }

    pub fn get(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn remove(&mut self, id: &str) {
        if let Some(What::Image(p)) = self.get(id).map(|i| &i.what) {
            let _ = p.path().map(fs::remove_file);
        }
        self.items.retain(|i| i.id != id);
        self.save();
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.save();
        self.sweep(Duration::ZERO);
    }

    fn save(&self) {
        let write = || config::write_private("clips/history.json", &serde_json::to_vec(&self.items)?);
        if let Err(e) = dir().and_then(|_| write()) {
            eprintln!("cannot save the clipboard history: {e:#}");
        }
    }

    /// Deletes pictures that nothing refers to.
    fn sweep(&self, age: Duration) {
        let used = |n: &str| n == "history.json" || self.items.iter().any(|i| matches!(&i.what, What::Image(p) if p.file == n));
        for f in dir().ok().and_then(|d| fs::read_dir(d).ok()).into_iter().flatten().flatten() {
            let time = f.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            let name = f.file_name().to_string_lossy().into_owned();
            // One that is just arriving is not from the past.
            let arriving = name.ends_with(".part") && time.elapsed().unwrap_or_default() < UNUSED;
            if !used(&name) && !arriving && time.elapsed().unwrap_or_default() >= age {
                let _ = fs::remove_file(f.path());
            }
        }
    }
}

/// The picture in the form that goes on the clipboard.
#[cfg(not(target_os = "macos"))]
pub fn png(p: &Image) -> Result<Vec<u8>> {
    let data = fs::read(p.path()?)?;
    if p.format() == "image/png" { Ok(data) } else { crate::pictures::to_png(&data) }
}

/// Keeps copied data as a picture in the folder: `ext` is "png" or another format.
#[cfg(not(target_os = "macos"))]
pub fn keep(data: &[u8], ext: &str) -> Result<Image> {
    let to = dir()?.join(format!("{}.png", config::random_hex::<16>()));
    if ext == "png" { fs::write(&to, data)? } else { fs::write(&to, crate::pictures::to_png(data)?)? }
    Image::read(&to).inspect_err(|_| drop(fs::remove_file(&to)))
}

/// The picture in the form that every Mac program can paste.
#[cfg(target_os = "macos")]
pub fn png(p: &Image) -> Result<Vec<u8>> {
    let from = p.path()?;
    if p.format() == "image/png" {
        return Ok(fs::read(from)?);
    }
    let to = dir()?.join(format!("{}.tmp.png", config::random_hex::<8>()));
    let data = convert(&from, &to).and_then(|()| Ok(fs::read(&to)?));
    let _ = fs::remove_file(to);
    data
}

/// Keeps copied data as a picture in the folder: `ext` is "png" or "tiff".
#[cfg(target_os = "macos")]
pub fn keep(data: &[u8], ext: &str) -> Result<Image> {
    let id = config::random_hex::<16>();
    let (raw, png) = (dir()?.join(format!("{id}.{ext}")), dir()?.join(format!("{id}.png")));
    fs::write(&raw, data)?;
    if ext != "png" {
        let done = convert(&raw, &png);
        let _ = fs::remove_file(&raw);
        done?;
    }
    Image::read(&png).inspect_err(|_| drop(fs::remove_file(&png)))
}

/// Writes a picture in another format, with a tool that comes with macOS.
#[cfg(target_os = "macos")]
pub fn convert(from: &Path, to: &Path) -> Result<()> {
    use std::process::{Command, Stdio};
    let done = Command::new("/usr/bin/sips").args(["-s", "format", "png"]).arg(from).arg("--out").arg(to)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
    if !done.success() || !to.exists() {
        bail!("the picture cannot be converted");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_of_pictures() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 1, 0, 0, 0, 0, 9, 8, 6]);
        assert_eq!(dimensions(&png), Some((256, 9)));
        let jpeg = [0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 1, 0xff, 0xc0, 0, 11, 8, 0, 2, 1, 1, 3];
        assert_eq!(dimensions(&jpeg), Some((257, 2)));
        for bad in [&b"GIF89a"[..], &png[..20], &jpeg[..12], &[0xff, 0xd8, 0xff, 0xe0, 0, 0], b""] {
            assert_eq!(dimensions(bad), None);
        }
    }
}
