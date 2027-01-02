//! Lets chosen devices see, and maybe change, the folders that this computer shares.
//! PROTOCOL.md describes the questions. Nothing here knows who asks: `net` checks that first.
use crate::{config, files::Outgoing};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    fs::{self, File, Metadata},
    io::{Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    sync::{Mutex, atomic::{AtomicU64, Ordering}, Arc},
    time::UNIX_EPOCH,
};

const PAGE: usize = 1000;
const TRASH: &str = ".Titip Trash";
const KEEP_DELETED_MS: u64 = 7 * 24 * 3600 * 1000;
const MAX_PREVIEW: usize = 600_000; // bytes; with its encoding it must fit in one message
const MAX_LIST: usize = 400_000;

/// Checks a folder before it is shared.
pub fn can_share(folder: &Path) -> Result<PathBuf> {
    let f = real(folder).with_context(|| format!("cannot use {}", folder.display()))?;
    if !f.is_dir() {
        bail!("{} is not a folder", f.display());
    }
    // Titip's own folder has this device's key, and it is next to the settings of other apps.
    let own = config::dir()?;
    let own = real(&own).unwrap_or(own);
    if own.starts_with(&f) || f.starts_with(&own) {
        bail!("“{}” also holds the settings of your apps. Choose a folder inside it instead.", name_of(&f));
    }
    if hidden(&name_of(&f)) {
        bail!("hidden folders cannot be shared");
    }
    Ok(f)
}

fn name_of(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn hidden(name: &str) -> bool {
    // In Windows, a colon leads to something else inside or outside of the file.
    name.starts_with('.') || (cfg!(windows) && name.contains(':'))
}

/// Windows marks hidden files instead of naming them.
#[cfg(windows)]
fn marked(m: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & 6 != 0 // hidden, or part of the system
}
#[cfg(not(windows))]
fn marked(_: &Metadata) -> bool {
    false
}

/// The real place of a file, without the prefix that Windows adds and many programs do not understand.
pub fn real(p: &Path) -> std::io::Result<PathBuf> {
    let r = p.canonicalize()?;
    if cfg!(windows) && let Some(s) = r.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        return Ok(match s.strip_prefix(r"UNC\") { Some(s) => format!(r"\\{s}").into(), None => s.into() });
    }
    Ok(r)
}

struct Entry {
    name: String,
    dir: bool,
    size: u64,
    time: u64,
}

fn entry(name: String, m: &Metadata) -> Entry {
    let time = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
    Entry { name, dir: m.is_dir(), size: if m.is_dir() { 0 } else { m.len() }, time }
}

/// Everything below a folder, without hidden names. Links are left out: they can lead anywhere.
fn walk(dir: &Path, prefix: &str, each: &mut dyn FnMut(String, &Path, &Metadata) -> bool) -> bool {
    let mut all: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().collect();
    all.sort_by_key(|e| e.file_name());
    for e in all {
        let Ok(name) = e.file_name().into_string() else { continue };
        let Ok(m) = e.metadata() else { continue }; // of a link itself
        if hidden(&name) || marked(&m) || m.is_symlink() {
            continue;
        }
        let path = format!("{prefix}{name}");
        if !each(path.clone(), &e.path(), &m) || (m.is_dir() && !walk(&e.path(), &format!("{path}/"), each)) {
            return false;
        }
    }
    true
}

fn tree_size(dir: &Path) -> u64 {
    fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| Some((e.path(), e.metadata().ok()?)))
        .map(|(p, m)| if m.is_dir() { tree_size(&p) } else { m.len() }).sum()
}

fn free(folder: &Path, name: &str, dir: bool) -> PathBuf {
    let (stem, ext) = match name.rfind('.').filter(|&i| i > 0 && !dir) {
        Some(i) => name.split_at(i),
        None => (name, ""),
    };
    (1..).map(|i| folder.join(if i == 1 { name.to_owned() } else { format!("{stem} ({i}){ext}") }))
        .find(|p| p.symlink_metadata().is_err()).unwrap()
}

fn new_name(s: &str) -> Result<&str> {
    let name = s.trim();
    if name.is_empty() {
        bail!("Enter a name");
    }
    if hidden(name) {
        bail!("A name that starts with a dot would hide it");
    }
    if name.chars().any(|c| c.is_control() || "/\\:*?\"<>|".contains(c)) {
        bail!("A name cannot contain / \\ : * ? \" < > |");
    }
    if name.len() > 240 {
        bail!("This name is too long");
    }
    Ok(name)
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    let m = from.symlink_metadata()?;
    if m.is_dir() {
        fs::create_dir(to)?;
        for e in fs::read_dir(from)? {
            let e = e?;
            copy(&e.path(), &to.join(e.file_name()))?;
        }
    } else if m.is_file() {
        fs::copy(from, to)?;
        if let (Ok(t), Ok(f)) = (m.modified(), File::options().write(true).open(to)) {
            let _ = f.set_modified(t);
        }
    }
    Ok(())
}

/// The shared folders. Each one is a folder at the top level, under its own name.
pub struct Shares {
    folders: Vec<(String, PathBuf)>,
    /// The newest question for a list. An older one that still searches stops.
    newest: AtomicU64,
    /// The folder that is being listed for a download, page by page.
    tree: Mutex<(String, Vec<Value>)>,
    changing: Arc<Mutex<()>>,
}

/// A place in a shared folder.
struct Place {
    share: String,
    root: PathBuf,
    path: PathBuf,
}

impl Place {
    fn relative(&self) -> &Path {
        self.path.strip_prefix(&self.root).unwrap_or(Path::new(""))
    }
}

impl Shares {
    pub fn new(folders: &[PathBuf]) -> Self {
        let mut all: Vec<(String, PathBuf)> = vec![];
        for f in folders {
            let name = name_of(f);
            let unique = (1..).map(|i| if i == 1 { name.clone() } else { format!("{name} ({i})") })
                .find(|n| !all.iter().any(|(m, _)| m.eq_ignore_ascii_case(n))).unwrap();
            all.push((unique, f.clone()));
        }
        Shares { folders: all, newest: AtomicU64::new(0), tree: Mutex::default(), changing: Arc::default() }
    }

    /// For a device that may see only some of the folders. They keep their names, and it has nothing in common with
    /// the others but the turn for changes, so it cannot get what was listed for them.
    pub fn only(&self, folders: &[PathBuf]) -> Self {
        Shares { folders: self.folders.iter().filter(|(_, f)| folders.contains(f)).cloned().collect(),
            newest: AtomicU64::new(0), tree: Mutex::default(), changing: self.changing.clone() }
    }

    pub fn is_empty(&self) -> bool {
        self.folders.is_empty()
    }

    fn root(&self, share: &str) -> Result<PathBuf> {
        let (_, f) = self.folders.iter().find(|(n, _)| n == share).context("This folder is not shared any more")?;
        real(f).with_context(|| format!("“{share}” is not there now"))
    }

    /// The file or folder at a path. Fails if the path leads out of the shared folder, or to something hidden.
    fn find(&self, path: &str) -> Result<Place> {
        let mut parts = Path::new(path).components();
        let Some(Component::Normal(share)) = parts.next() else { bail!("This cannot be opened") };
        let share = share.to_string_lossy().into_owned();
        let root = self.root(&share)?;
        let mut at = root.clone();
        for p in parts {
            match p {
                Component::Normal(p) if !hidden(&p.to_string_lossy()) => at.push(p),
                _ => bail!("This cannot be opened"),
            }
        }
        let name = name_of(&at);
        let path = real(&at).with_context(|| format!("{name} does not exist any more"))?;
        // A link can lead to a hidden place, too.
        let inside = path.strip_prefix(&root).is_ok_and(|r| !r.components().any(|c| hidden(&c.as_os_str().to_string_lossy())));
        let marked = path.ancestors().take_while(|p| *p != root).any(|p| p.symlink_metadata().is_ok_and(|m| marked(&m)));
        if !inside || marked {
            bail!("{name} is not in a shared folder");
        }
        Ok(Place { share, root, path })
    }

    fn folder_at(&self, path: &str) -> Result<Place> {
        if path.is_empty() {
            bail!("Open one of the shared folders first");
        }
        let p = self.find(path)?;
        if !p.path.is_dir() {
            bail!("This folder does not exist any more");
        }
        Ok(p)
    }

    /// Something that may be changed: not a shared folder itself.
    fn item(&self, path: &str) -> Result<Place> {
        let p = self.find(path)?;
        if p.path == p.root {
            bail!("“{}” is shared, so it cannot be changed from here", p.share);
        }
        Ok(p)
    }

    /// Where another device wants a file to be saved.
    pub fn folder(&self, path: &str) -> Option<PathBuf> {
        self.folder_at(path).ok().map(|p| p.path)
    }

    /// Answers a question. Slow, so not for the thread with the connection.
    pub fn answer(&self, ask: &Value, readonly: bool) -> Value {
        let r = match ask["what"].as_str().unwrap_or_default() {
            "list" => self.list(ask, readonly),
            "tree" => self.tree(ask),
            "pictures" => self.pictures(ask),
            "change" if readonly => Err(anyhow::anyhow!("This device may only look at these files")),
            "change" => self.change(ask),
            _ => Err(anyhow::anyhow!("Update Titip on this computer")),
        };
        r.unwrap_or_else(|e| json!({ "error": e.to_string() }))
    }

    fn list(&self, ask: &Value, readonly: bool) -> Result<Value> {
        let path = ask["path"].as_str().unwrap_or_default();
        let find = ask["find"].as_str().unwrap_or_default().trim().to_lowercase();
        let me = self.newest.fetch_add(1, Ordering::SeqCst) + 1;
        let mut all = vec![];
        if !find.is_empty() {
            let roots = if path.is_empty() {
                self.folders.iter().filter_map(|(n, _)| Some((format!("{n}/"), self.root(n).ok()?))).collect()
            } else {
                vec![(String::new(), self.folder_at(path)?.path)]
            };
            for (prefix, dir) in roots {
                walk(&dir, &prefix, &mut |name, _, m| {
                    if name.rsplit('/').next().unwrap_or_default().to_lowercase().contains(&find) {
                        all.push(entry(name, m));
                    }
                    self.newest.load(Ordering::SeqCst) == me
                });
            }
        } else if path.is_empty() {
            for (name, dir) in &self.folders {
                if let Ok(m) = fs::metadata(dir) {
                    all.push(entry(name.clone(), &m));
                }
            }
        } else {
            let at = self.folder_at(path)?;
            for e in fs::read_dir(&at.path).context("This computer does not let Titip open this folder")?.flatten() {
                let Ok(name) = e.file_name().into_string() else { continue };
                // Follows links, but only shows what can be opened.
                let link = e.file_type().is_ok_and(|t| t.is_symlink());
                if hidden(&name) || (link && self.find(&format!("{path}/{name}")).is_err()) {
                    continue;
                }
                if let Ok(m) = fs::metadata(e.path()) && !marked(&m) {
                    all.push(entry(name, &m));
                }
            }
        }
        all.sort_by_cached_key(|e| e.name.to_lowercase());
        match ask["sort"].as_str() {
            Some("time") => all.sort_by_key(|e| Reverse(e.time)),
            Some("size") => all.sort_by_key(|e| Reverse(e.size)),
            _ => {}
        }
        if ask["reverse"] == true {
            all.reverse();
        }
        all.sort_by_key(|e| !e.dir);
        let from = ask["from"].as_u64().unwrap_or(0) as usize;
        let entries: Vec<_> = all.iter().skip(from).take(PAGE)
            .map(|e| json!({ "name": e.name, "dir": e.dir, "size": e.size, "time": e.time })).collect();
        let trash: u64 = if readonly { 0 } else { self.folders.iter().map(|(_, f)| tree_size(&f.join(TRASH))).sum() };
        let places: Vec<_> = self.folders.iter().map(|(n, _)| json!([n, n])).collect();
        Ok(json!({ "total": all.len(), "entries": entries, "places": places, "trash": trash,
            // The list of shared folders itself is not for others to change.
            "readonly": readonly || path.is_empty() }))
    }

    /// Everything in a folder, for downloading it.
    fn tree(&self, ask: &Value) -> Result<Value> {
        let path = ask["path"].as_str().unwrap_or_default();
        let from = ask["from"].as_u64().unwrap_or(0) as usize;
        let mut tree = self.tree.lock().unwrap_or_else(|e| e.into_inner());
        if from == 0 || tree.0 != path {
            let mut all = vec![];
            walk(&self.folder_at(path)?.path, "", &mut |name, _, m| {
                let e = entry(name, m);
                all.push(json!([e.name, if e.dir { -1 } else { e.size as i64 }, e.time]));
                true
            });
            *tree = (path.to_owned(), all);
        }
        let mut length = 0; // the answer must fit in one message
        let files: Vec<_> = tree.1.iter().skip(from)
            .take_while(|f| { length += f.to_string().len() + 1; length <= MAX_LIST }).cloned().collect();
        Ok(json!({ "total": tree.1.len(), "files": files }))
    }

    fn pictures(&self, ask: &Value) -> Result<Value> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let size = ask["size"].as_u64().unwrap_or(256).clamp(64, 1600) as u32;
        let paths: Vec<String> = serde_json::from_value(ask["paths"].clone())?;
        let out: serde_json::Map<_, _> = paths.into_iter().take(12).map(|p| {
            let made = self.find(&p).and_then(|f| preview(&f.path, size));
            (p, made.map(|b| STANDARD.encode(b)).unwrap_or_default().into())
        }).collect();
        Ok(json!({ "pictures": out }))
    }

    fn change(&self, ask: &Value) -> Result<Value> {
        let _turn = self.changing.lock().unwrap_or_else(|e| e.into_inner());
        let s = |k: &str| ask[k].as_str().unwrap_or_default();
        let paths: Vec<String> = serde_json::from_value(ask["paths"].clone()).unwrap_or_default();
        let (to, mut done, mut undo, mut name) = (s("to"), 0, None, None);
        let r = (|| {
            match s("op") {
                "folder" => {
                    let f = self.folder_at(to)?.path.join(new_name(s("name"))?);
                    if f.symlink_metadata().is_ok() {
                        bail!("{} already exists", name_of(&f));
                    }
                    fs::create_dir(&f)?;
                    name = Some(name_of(&f));
                }
                "rename" => {
                    let [p] = &paths[..] else { bail!("Rename one thing at a time") };
                    name = Some(name_of(&self.rename(p, s("name"))?));
                }
                "empty" => {
                    for (_, f) in &self.folders {
                        let trash = f.join(TRASH);
                        if trash.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                            fs::remove_dir_all(trash)?;
                        }
                    }
                }
                "delete" => {
                    self.purge();
                    let batch = crate::net::now_ms().to_string();
                    undo = Some(batch.clone());
                    for p in &paths {
                        let f = self.item(p)?;
                        let to = f.root.join(TRASH).join(&batch).join(f.relative());
                        fs::create_dir_all(to.parent().context("bad path")?)?;
                        #[cfg(windows)]
                        crate::win::setup::hide(&f.root.join(TRASH));
                        fs::rename(&f.path, to).with_context(|| format!("Cannot delete {}", name_of(&f.path)))?;
                        done += 1;
                    }
                }
                op @ ("move" | "copy") => for p in &paths {
                    let (f, dir) = (self.item(p)?.path, self.folder_at(to)?.path);
                    let (n, is_dir) = (name_of(&f), f.is_dir());
                    if dir.starts_with(&f) {
                        bail!("{n} cannot be put inside itself");
                    }
                    if op == "copy" || f.parent() != Some(&dir) {
                        self.put(&f, &free(&dir, &n, is_dir), op == "move")?;
                    }
                    done += 1;
                },
                "restore" => for p in &paths {
                    self.restore(p, to)?;
                    done += 1;
                },
                _ => bail!("Update Titip on this computer"),
            }
            Ok(())
        })();
        let mut a = json!({ "done": done });
        if let Some(u) = undo { a["undo"] = u.into(); }
        if let Some(n) = name { a["name"] = n.into(); }
        // What was already done stays, and can still be undone.
        if let Err(e) = r { a["problem"] = e.to_string().into(); }
        Ok(a)
    }

    fn put(&self, from: &Path, to: &Path, moved: bool) -> Result<()> {
        if moved && fs::rename(from, to).is_ok() {
            return Ok(());
        }
        // Shared folders can be on different disks.
        let r = copy(from, to).with_context(|| format!("Cannot {} {}", if moved { "move" } else { "copy" }, name_of(from)));
        if r.is_err() {
            let _ = if to.is_dir() { fs::remove_dir_all(to) } else { fs::remove_file(to) };
        } else if moved {
            if from.is_dir() { fs::remove_dir_all(from)? } else { fs::remove_file(from)? }
        }
        r
    }

    fn rename(&self, path: &str, name: &str) -> Result<PathBuf> {
        let f = self.item(path)?.path;
        let to = f.parent().context("bad path")?.join(new_name(name)?);
        // Many disks ignore case, so a name that differs only in case is the file itself.
        let same = name_of(&to).to_lowercase() == name_of(&f).to_lowercase();
        if to.symlink_metadata().is_ok() && !(same && real(&to).is_ok_and(|t| t == f)) {
            bail!("{} already exists", name_of(&to));
        }
        fs::rename(&f, &to).with_context(|| format!("Cannot rename {}", name_of(&f)))?;
        Ok(to)
    }

    fn restore(&self, path: &str, batch: &str) -> Result<()> {
        if batch.is_empty() || batch.len() > 16 || !batch.bytes().all(|b| b.is_ascii_digit()) {
            bail!("Nothing to undo");
        }
        let (share, rest) = path.split_once('/').context("Nothing to undo")?;
        if Path::new(rest).components().any(|c| !matches!(c, Component::Normal(n) if !hidden(&n.to_string_lossy()))) {
            bail!("Nothing to undo");
        }
        let root = self.root(share)?;
        let kept = root.join(TRASH).join(batch).join(rest);
        let name = name_of(&kept);
        let m = kept.symlink_metadata().ok().with_context(|| format!("{name} is no longer in the trash"))?;
        let dir = root.join(rest).parent().context("bad path")?.to_owned();
        fs::create_dir_all(&dir)?;
        if !real(&dir)?.starts_with(&root) {
            bail!("Nothing to undo");
        }
        fs::rename(&kept, free(&dir, &name, m.is_dir())).with_context(|| format!("Cannot put back {name}"))
    }

    /// Forgets what was deleted a week ago.
    fn purge(&self) {
        for (_, f) in &self.folders {
            for e in fs::read_dir(f.join(TRASH)).into_iter().flatten().flatten() {
                let at = e.file_name().to_string_lossy().parse::<u64>();
                if at.is_ok_and(|at| crate::net::now_ms().saturating_sub(at) > KEEP_DELETED_MS) {
                    let _ = fs::remove_dir_all(e.path());
                }
            }
        }
    }

    /// The file that another device asked for, under the id that it chose.
    pub fn file(&self, path: &str, id: &str) -> Result<Outgoing> {
        let p = self.find(path)?.path;
        if !p.is_file() {
            bail!("This file does not exist any more");
        }
        Ok(Outgoing { id: id.into(), ..Outgoing::new(p)? })
    }

    /// Parts of files below a folder as one file. Leaves out what was changed since it was listed.
    pub fn bundle(&self, path: &str, items: &[(String, u64, u64, u64)], id: &str) -> Result<Outgoing> {
        let dir = outgoing()?;
        fs::create_dir_all(&dir)?;
        let to = dir.join(id);
        let write = || -> Result<()> {
            let mut out = std::io::BufWriter::new(File::create(&to)?);
            for (i, (name, size, offset, len)) in items.iter().enumerate() {
                let whole = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
                let Ok(p) = self.find(&whole) else { continue };
                let Ok(mut f) = File::open(&p.path) else { continue };
                let m = f.metadata()?;
                if !m.is_file() || m.len() != *size || offset.checked_add(*len).is_none_or(|end| end > *size) {
                    continue;
                }
                f.seek(SeekFrom::Start(*offset))?;
                out.write_all(&(i as u32).to_be_bytes())?;
                if std::io::copy(&mut f.take(*len), &mut out)? != *len {
                    bail!("{name} changed while it was being read");
                }
            }
            Ok(out.flush()?)
        };
        let r = write().and_then(|()| Outgoing::new(to.clone()));
        if r.is_err() {
            let _ = fs::remove_file(&to);
        }
        Ok(Outgoing { id: id.into(), bundle: true, ..r? })
    }
}

/// Where bundles wait until they are sent.
fn outgoing() -> Result<PathBuf> {
    Ok(config::dir()?.join("outgoing"))
}

/// Removes what an earlier run has left there.
pub fn clean() {
    if let Ok(d) = outgoing() {
        let _ = fs::remove_dir_all(d);
    }
}

#[cfg(target_os = "macos")]
const PICTURES: [&str; 9] = ["jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "bmp", "avif"];
#[cfg(target_os = "macos")]
const OTHERS: [&str; 9] = ["mp4", "mov", "m4v", "pdf", "mp3", "m4a", "flac", "tif", "tiff"];

/// A small JPEG of an image, a video or a document, made by the tools that come with macOS.
#[cfg(target_os = "macos")]
pub fn preview(f: &Path, size: u32) -> Result<Vec<u8>> {
    use std::process::{Command, Stdio};
    let ext = f.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let work = std::env::temp_dir().join(format!("titip-{}", config::random_hex::<8>()));
    fs::create_dir(&work)?;
    let run = |c: &mut Command| -> Result<()> {
        let mut p = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        for _ in 0..500 {
            match p.try_wait()? {
                Some(s) if s.success() => return Ok(()),
                Some(_) => bail!("no preview"),
                None => std::thread::sleep(std::time::Duration::from_millis(20)),
            }
        }
        let _ = p.kill();
        let _ = p.wait();
        bail!("the preview takes too long")
    };
    let make = || -> Result<Vec<u8>> {
        let mut from = f.to_owned();
        if OTHERS.contains(&ext.as_str()) {
            run(Command::new("/usr/bin/qlmanage").args(["-t", "-s", &size.to_string(), "-o"]).arg(&work).arg(f))?;
            from = fs::read_dir(&work)?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "png"))
                .context("no preview")?;
        } else if !PICTURES.contains(&ext.as_str()) {
            bail!("not a picture");
        }
        let to = work.join("out.jpg");
        for quality in ["75", "50", "25"] {
            // Never larger than the picture itself.
            run(Command::new("/usr/bin/sips").args(["-s", "format", "jpeg", "-s", "formatOptions", quality,
                "--resampleHeightWidthMax", &size.min(longest(&from)?).to_string()]).arg(&from).arg("--out").arg(&to))?;
            let b = fs::read(&to)?;
            if b.len() <= MAX_PREVIEW {
                return Ok(b);
            }
        }
        bail!("too large")
    };
    let r = make();
    let _ = fs::remove_dir_all(&work);
    r
}

#[cfg(target_os = "macos")]
fn longest(f: &Path) -> Result<u32> {
    let o = std::process::Command::new("/usr/bin/sips").args(["-g", "pixelWidth", "-g", "pixelHeight"]).arg(f).output()?;
    String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| l.split_once(": ")?.1.trim().parse().ok()).max()
        .filter(|&n: &u32| n > 0).context("not a picture")
}

#[cfg(not(target_os = "macos"))]
pub fn preview(f: &Path, size: u32) -> Result<Vec<u8>> {
    crate::pictures::preview(f, size, MAX_PREVIEW)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn setup() -> (Dir, Shares, PathBuf) {
        let dir = std::env::temp_dir().join(format!("titip-{}", config::random_hex::<8>()));
        fs::create_dir(&dir).unwrap();
        let dir = real(&dir).unwrap();
        for d in ["Docs/sub", "Docs/.secret", "other/Docs", "outside"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in ["Docs/a.txt", "Docs/b.txt", "Docs/sub/c.txt", "Docs/.secret/key", "Docs/.hidden", "other/Docs/z.txt", "outside/x.txt"] {
            fs::write(dir.join(f), f).unwrap();
        }
        (Dir(dir.clone()), Shares::new(&[dir.join("Docs"), dir.join("other/Docs")]), dir)
    }

    fn names(a: &Value) -> Vec<String> {
        a["entries"].as_array().unwrap_or_else(|| panic!("{a}")).iter().map(|e| e["name"].as_str().unwrap().into()).collect()
    }

    #[cfg(windows)]
    #[test]
    fn what_windows_hides_stays_hidden() {
        let (_keep, s, dir) = setup();
        crate::win::setup::hide(&dir.join("Docs/sub"));
        let list = |p: &str, find: &str| s.answer(&json!({"what": "list", "path": p, "sort": "name", "find": find}), true);
        assert_eq!(names(&list("Docs", "")), ["a.txt", "b.txt"]);
        assert_eq!(names(&list("Docs", "txt")), ["a.txt", "b.txt"]);
        for bad in ["Docs/sub", "Docs/sub/c.txt", "Docs/a.txt:x", "Docs/a.txt::$DATA", "Docs\\..\\outside", "Docs/../outside", "C:/Windows", "Docs/.hidden", "\\\\localhost\\c$"] {
            assert!(list(bad, "")["error"].is_string() && s.find(bad).is_err(), "{bad}");
        }
        assert!(!s.find("Docs/a.txt").ok().unwrap().path.to_string_lossy().contains('?'));
    }

    #[cfg(unix)]
    #[test]
    fn only_shared_folders_can_be_seen() {
        let (_keep, s, dir) = setup();
        std::os::unix::fs::symlink(dir.join("outside"), dir.join("Docs/out")).unwrap();
        std::os::unix::fs::symlink(dir.join("Docs/.secret"), dir.join("Docs/peek")).unwrap();
        let list = |p: &str, find: &str| s.answer(&json!({"what": "list", "path": p, "sort": "name", "find": find}), true);
        assert_eq!(names(&list("", "")), ["Docs", "Docs (2)"]);
        assert_eq!(list("", "")["readonly"], true);
        assert_eq!(names(&list("Docs", "")), ["sub", "a.txt", "b.txt"]);
        assert_eq!(names(&list("Docs (2)", "")), ["z.txt"]);
        assert_eq!(names(&list("", "TXT")), ["Docs (2)/z.txt", "Docs/a.txt", "Docs/b.txt", "Docs/sub/c.txt"]);
        assert_eq!(names(&list("Docs", "c.t")), ["sub/c.txt"]);
        for bad in ["..", "/", "/etc", "Docs/..", "Docs/../outside", "Docs/out", "Docs/out/x.txt", "Docs/.secret",
            "Docs/.secret/key", "Docs/.hidden", "Docs/peek/key", "Docs/./.secret", "outside", "None"] {
            assert!(list(bad, "")["error"].is_string(), "{bad}");
            assert!(s.file(bad, "1").is_err(), "{bad}");
            assert!(s.folder(bad).is_none(), "{bad}");
        }
        assert_eq!(s.file("Docs/sub/c.txt", "7").unwrap().id, "7");
        let t = s.answer(&json!({"what": "tree", "path": "Docs"}), true);
        assert_eq!((t["total"].as_u64(), &t["files"][2][0], &t["files"][2][1]), (Some(4), &json!("sub"), &json!(-1)));
        // Only looking
        let c = s.answer(&json!({"what": "change", "op": "delete", "paths": ["Docs/a.txt"]}), true);
        assert!(c["error"].is_string() && dir.join("Docs/a.txt").exists());
    }

    #[test]
    fn changes_never_replace_and_can_be_undone() {
        let (_keep, s, dir) = setup();
        let c = |v: Value| { let mut v = v; v["what"] = "change".into(); s.answer(&v, false) };
        let read = |p: &str| fs::read_to_string(dir.join(p)).unwrap_or_default();
        assert_eq!(c(json!({"op": "copy", "paths": ["Docs/a.txt", "Docs/sub"], "to": "Docs (2)"}))["done"], 2);
        assert_eq!((read("other/Docs/a.txt"), read("other/Docs/sub/c.txt")), ("Docs/a.txt".into(), "Docs/sub/c.txt".into()));
        assert_eq!(c(json!({"op": "copy", "paths": ["Docs/a.txt"], "to": "Docs"}))["done"], 1);
        assert_eq!(read("Docs/a (2).txt"), "Docs/a.txt");
        assert_eq!(c(json!({"op": "move", "paths": ["Docs/a.txt"], "to": "Docs (2)"}))["done"], 1);
        assert!(!dir.join("Docs/a.txt").exists() && read("other/Docs/a (2).txt") == "Docs/a.txt");
        assert_eq!(c(json!({"op": "rename", "paths": ["Docs/b.txt"], "name": "B.txt"}))["name"], "B.txt");
        for bad in ["", ".x", "a/b", "../c", "a (2).txt"] {
            assert!(c(json!({"op": "rename", "paths": ["Docs/B.txt"], "name": bad}))["problem"].is_string(), "{bad}");
        }
        for bad in ["Docs", "", "..", "Docs/..", "Docs/none", "Docs/.secret", "outside/x.txt"] {
            assert!(c(json!({"op": "delete", "paths": [bad]}))["problem"].is_string(), "{bad}");
        }
        assert!(c(json!({"op": "move", "paths": ["Docs/sub"], "to": "Docs/sub"}))["problem"].is_string());
        assert_eq!(c(json!({"op": "folder", "to": "Docs", "name": "new"}))["name"], "new");
        assert!(c(json!({"op": "folder", "to": "Docs", "name": "new"}))["problem"].is_string());
        assert!(c(json!({"op": "folder", "to": "", "name": "new"}))["problem"].is_string());
        // Deleting, with one that does not exist
        let d = c(json!({"op": "delete", "paths": ["Docs/sub", "Docs/none"]}));
        assert!(d["done"] == 1 && d["problem"].is_string() && !dir.join("Docs/sub").exists());
        for bad in ["../..", "1/..", ""] {
            assert!(c(json!({"op": "restore", "paths": ["Docs/sub"], "to": bad}))["problem"].is_string());
        }
        assert!(c(json!({"op": "restore", "paths": ["Docs/../../outside/x.txt"], "to": d["undo"]}))["problem"].is_string());
        assert_eq!(c(json!({"op": "restore", "paths": ["Docs/sub"], "to": d["undo"]}))["done"], 1);
        assert_eq!(read("Docs/sub/c.txt"), "Docs/sub/c.txt");
        c(json!({"op": "delete", "paths": ["Docs/sub"]}));
        assert!(dir.join("Docs").join(TRASH).exists() && c(json!({"op": "empty"}))["problem"].is_null());
        assert!(!dir.join("Docs").join(TRASH).exists());
    }

    #[test]
    fn a_folder_with_settings_is_not_shared() {
        let own = config::dir().unwrap();
        for bad in [own.clone(), own.parent().unwrap().to_owned(), PathBuf::from("/"), PathBuf::from("/none")] {
            assert!(can_share(&bad).is_err(), "{}", bad.display());
        }
        let (_keep, _, dir) = setup();
        assert!(can_share(&dir.join("Docs")).is_ok() && can_share(&dir.join("Docs/.secret")).is_err());
    }
}
