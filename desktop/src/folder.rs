//! Downloads a folder, or a file that is too large for one transfer, from a phone.
//! It is cut into batches, which arrive as bundles and are put together in a hidden folder.
use crate::files::{place, safe_name};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File},
    io::{BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

const BATCH: u64 = 48 * 1024 * 1024;
const BATCH_FILES: usize = 300;
const AT_ONCE: usize = 2;
const MAX_TRIES: u32 = 20;

struct Item {
    path: String,
    size: u64,
    time: u64,
    got: u64,
}

/// Part of a file: its index, and which bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    item: usize,
    offset: u64,
    len: u64,
}

struct Batch {
    pieces: Vec<Piece>,
    tries: u32,
    not_before: u64,
}

struct Running {
    batch: Batch,
    /// When the phone last gave news, or nothing once the bundle is being fetched from the relay.
    news: Option<u64>,
    uploaded: u64,
    downloaded: u64,
}

/// What the phone is asked for: path, size of the whole file, offset, and length.
pub type Wanted = Vec<(String, u64, u64, u64)>;

pub struct Job {
    pub id: String,
    pub on: String,
    pub name: String,
    /// The folder on the phone that all paths start from.
    pub base: String,
    /// Whether the last bundle came over the local network.
    pub direct: Option<bool>,
    single: bool,
    dir: PathBuf,
    work: PathBuf,
    items: Vec<Item>,
    /// The open question for the list of files.
    pub listing: Option<String>,
    listed: u64,
    todo: VecDeque<Batch>,
    running: HashMap<String, Running>,
}

/// Files from this size on are cut up, too.
pub fn batch_size() -> u64 {
    // Lets the end-to-end check cut small files.
    #[cfg(debug_assertions)]
    if let Some(n) = std::env::var("TITIP_BATCH").ok().and_then(|n| n.parse().ok()) {
        return n;
    }
    BATCH
}

fn plan(items: &[Item], batch: u64) -> VecDeque<Batch> {
    let mut all = VecDeque::new();
    let (mut pieces, mut bytes) = (vec![], 0);
    for (item, f) in items.iter().enumerate() {
        let mut offset = 0;
        loop {
            let len = (f.size - offset).min(batch - bytes);
            pieces.push(Piece { item, offset, len });
            (offset, bytes) = (offset + len, bytes + len);
            if bytes >= batch || pieces.len() >= BATCH_FILES {
                all.push_back(Batch { pieces: std::mem::take(&mut pieces), tries: 0, not_before: 0 });
                bytes = 0;
            }
            if offset >= f.size {
                break;
            }
        }
    }
    if !pieces.is_empty() {
        all.push_back(Batch { pieces, tries: 0, not_before: 0 });
    }
    all
}

/// Where a path from the phone goes below the working folder, or nothing if it is not a plain path.
fn local(path: &str) -> Option<PathBuf> {
    path.split('/').map(|p| match p {
        "" | "." | ".." => None,
        p => Some(p.chars().map(|c| if c.is_control() || "\\<>:\"|?*".contains(c) { '_' } else { c })
            .collect::<String>()),
    }).collect()
}

impl Job {
    pub fn folder(id: String, on: String, path: String, dir: PathBuf) -> Result<Self> {
        let name = path.rsplit('/').next().unwrap_or_default().to_owned();
        let name = if name.is_empty() { "Phone".into() } else { name };
        Self::new(id, on, name, path, dir, false)
    }

    pub fn large_file(id: String, on: String, path: String, size: u64, time: u64, dir: PathBuf) -> Result<Self> {
        let (base, name) = path.rsplit_once('/').unwrap_or(("", &path));
        let mut job = Self::new(id, on, name.into(), base.into(), dir, true)?;
        job.items = vec![Item { path: name.into(), size, time, got: 0 }];
        job.todo = plan(&job.items, batch_size());
        Ok(job)
    }

    fn new(id: String, on: String, name: String, base: String, dir: PathBuf, single: bool) -> Result<Self> {
        let work = dir.join(format!(".{id}.titip"));
        fs::create_dir_all(&work).with_context(|| format!("cannot use {}", dir.display()))?;
        Ok(Job { id, on, name, base, direct: None, single, dir, work, items: vec![], listing: None, listed: 0,
            todo: VecDeque::new(), running: HashMap::new() })
    }

    /// Takes one page of the list. Returns where the next one starts, if there is one.
    pub fn list(&mut self, answer: &Value) -> Result<Option<u64>> {
        if let Some(e) = answer["error"].as_str() {
            bail!("{e}");
        }
        let files: Vec<(String, i64, u64)> = serde_json::from_value(answer["files"].clone())?;
        self.listed += files.len() as u64;
        let more = !files.is_empty() && self.listed < answer["total"].as_u64().unwrap_or(0);
        for (path, size, time) in files {
            let to = local(&path).with_context(|| format!("cannot save {path}"))?;
            match u64::try_from(size) {
                Ok(size) => self.items.push(Item { path, size, time, got: 0 }),
                Err(_) => fs::create_dir_all(self.work.join("files").join(to))?, // a folder
            }
        }
        if !more {
            self.listing = None;
            self.todo = plan(&self.items, batch_size());
        }
        Ok(more.then_some(self.listed))
    }

    pub fn size(&self) -> u64 {
        self.items.iter().map(|i| i.size).sum()
    }

    /// Each byte is moved twice: to the relay and from there.
    pub fn done(&self) -> u64 {
        let running: u64 = self.running.values().map(|r| r.uploaded + r.downloaded).sum();
        (self.items.iter().map(|i| i.got).sum::<u64>() + running / 2).min(self.size())
    }

    /// The next batch to ask for, if it is time for one.
    pub fn next(&mut self, now: u64, id: impl Fn() -> String) -> Option<(String, Wanted)> {
        if self.listing.is_some() || self.running.len() >= AT_ONCE {
            return None;
        }
        let at = self.todo.iter().position(|b| b.not_before <= now)?;
        let batch = self.todo.remove(at)?;
        let wanted = batch.pieces.iter().map(|p| {
            let f = &self.items[p.item];
            (f.path.clone(), f.size, p.offset, p.len)
        }).collect();
        let id = id();
        self.running.insert(id.clone(), Running { batch, news: Some(now), uploaded: 0, downloaded: 0 });
        Some((id, wanted))
    }

    pub fn has(&self, file: &str) -> bool {
        self.running.contains_key(file)
    }

    pub fn uploaded(&mut self, file: &str, bytes: u64, now: u64) {
        if let Some(r) = self.running.get_mut(file).filter(|r| r.news.is_some()) {
            (r.uploaded, r.news) = (bytes, Some(now));
        }
    }

    pub fn downloaded(&mut self, file: &str, bytes: u64) {
        if let Some(r) = self.running.get_mut(file) {
            r.downloaded = bytes;
        }
    }

    /// The bundle is on the relay: where to keep it, and where its parts go.
    pub fn arrived(&mut self, file: &str) -> Option<(PathBuf, Vec<(PathBuf, u64, u64)>)> {
        let r = self.running.get_mut(file).filter(|r| r.news.is_some())?;
        r.news = None;
        r.uploaded = r.batch.pieces.iter().map(|p| p.len).sum();
        let to = r.batch.pieces.iter().map(|p| {
            let path = local(&self.items[p.item].path).unwrap_or_else(|| "_".into());
            (self.work.join("files").join(path), p.offset, p.len)
        }).collect();
        Some((self.work.join(file), to))
    }

    /// The bundle did not come directly after all, so the other device puts it on the relay.
    pub fn lost(&mut self, file: &str, now: u64) {
        if let Some(r) = self.running.get_mut(file) {
            (r.news, r.uploaded, r.downloaded) = (Some(now), 0, 0);
        }
    }

    /// `got` are the parts that were in the bundle. The phone leaves out files that have changed.
    pub fn unpacked(&mut self, file: &str, got: &[usize]) {
        let Some(r) = self.running.remove(file) else { return };
        for p in got.iter().filter_map(|&i| r.batch.pieces.get(i)) {
            self.items[p.item].got += p.len;
        }
    }

    /// Puts a batch back. Fails when it was tried too often; `weight` is how much this time counts.
    pub fn failed(&mut self, file: &str, why: &str, weight: u32, now: u64) -> Result<()> {
        let Some(mut r) = self.running.remove(file) else { return Ok(()) };
        r.batch.tries += weight;
        if r.batch.tries >= MAX_TRIES {
            bail!("{why}");
        }
        r.batch.not_before = now + (3000 * r.batch.tries as u64).min(30_000);
        self.todo.push_front(r.batch);
        Ok(())
    }

    /// Batches the phone has not said anything about for a while.
    pub fn silent(&self, now: u64, after: u64) -> Vec<String> {
        self.running.iter().filter(|(_, r)| r.news.is_some_and(|n| now.saturating_sub(n) > after))
            .map(|(f, _)| f.clone()).collect()
    }

    pub fn is_complete(&self) -> bool {
        self.listing.is_none() && self.todo.is_empty() && self.running.is_empty()
    }

    /// Moves the result to its final place. Returns that, and how many files are missing.
    pub fn finish(&self) -> Result<(PathBuf, usize)> {
        let files = self.work.join("files");
        fs::create_dir_all(&files)?;
        let mut missing = 0;
        for i in &self.items {
            let Some(path) = local(&i.path).map(|p| files.join(p)) else { continue };
            if i.got != i.size || !path.exists() {
                missing += 1;
                let _ = fs::remove_file(path);
            } else if let Ok(f) = File::options().write(true).open(path) {
                let _ = f.set_modified(UNIX_EPOCH + Duration::from_millis(i.time));
            }
        }
        let name = safe_name(&self.name);
        let to = if self.single {
            if missing > 0 {
                bail!("the file has changed or is gone");
            }
            place(&files.join(local(&self.name).context("bad name")?), &self.dir, &name)?
        } else {
            let to = (1..1000)
                .map(|i| self.dir.join(if i == 1 { name.clone() } else { format!("{name} ({i})") }))
                .find(|p| !p.exists()).context("too many folders have this name")?;
            fs::rename(&files, &to)?;
            to
        };
        Ok((to, missing))
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.work);
    }
}

/// Writes the parts in a bundle to their files. Returns which parts there were.
pub fn unpack(bundle: &Path, to: &[(PathBuf, u64, u64)]) -> Result<Vec<usize>> {
    let mut r = BufReader::new(File::open(bundle)?);
    let mut got = vec![];
    loop {
        let mut item = [0; 4];
        if r.read(&mut item[..1])? == 0 {
            return Ok(got);
        }
        r.read_exact(&mut item[1..])?;
        let i = u32::from_be_bytes(item) as usize;
        let (path, offset, len) = to.get(i).filter(|_| !got.contains(&i)).context("a damaged bundle")?;
        fs::create_dir_all(path.parent().context("bad path")?)?;
        let mut f = File::options().write(true).create(true).truncate(false).open(path)?;
        f.seek(SeekFrom::Start(*offset))?;
        if std::io::copy(&mut r.by_ref().take(*len), &mut f)? != *len {
            bail!("an incomplete bundle");
        }
        f.flush()?;
        got.push(i);
    }
}

/// Removes what an earlier run left unfinished.
pub fn clean(dir: &Path, before: std::time::SystemTime) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let id = name.strip_prefix('.').and_then(|n| n.strip_suffix(".titip")).unwrap_or_default();
        let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < before);
        if old && id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
            let _ = if e.path().is_dir() { fs::remove_dir_all(e.path()) } else { fs::remove_file(e.path()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_removes_only_old_leftovers() {
        let dir = std::env::temp_dir().join(format!("titip-{}", random_hex::<8>()));
        let part = |c: &str| dir.join(format!(".{}.titip", c.repeat(32)));
        fs::create_dir_all(part("a")).unwrap();
        fs::write(dir.join("mine.titip"), "x").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let start = std::time::SystemTime::now();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(part("b"), "x").unwrap();
        clean(&dir, start);
        assert!(!part("a").exists() && part("b").exists() && dir.join("mine.titip").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    use crate::config::random_hex;
    use serde_json::json;

    fn item(size: u64) -> Item {
        Item { path: "x".into(), size, time: 0, got: 0 }
    }

    #[test]
    fn batches_cover_every_byte_once() {
        let items: Vec<_> = [0, 5, 10, 25, 0, 1].into_iter().map(item).collect();
        let mut next = vec![0; items.len()];
        for b in plan(&items, 10) {
            assert!(b.pieces.iter().map(|p| p.len).sum::<u64>() <= 10);
            for p in b.pieces {
                assert_eq!(p.offset, next[p.item]);
                next[p.item] += p.len;
            }
        }
        assert_eq!(next, [0, 5, 10, 25, 0, 1]);
        let many: Vec<_> = (0..1000).map(|_| item(0)).collect();
        assert_eq!(plan(&many, 10).iter().map(|b| b.pieces.len()).sum::<usize>(), 1000);
    }

    #[test]
    fn a_folder_is_put_together() {
        let dir = std::env::temp_dir().join(format!("titip-{}", random_hex::<8>()));
        fs::create_dir_all(dir.join("Trip")).unwrap();
        let mut job = Job::folder(random_hex::<16>(), "p".into(), "DCIM/Trip".into(), dir.clone()).unwrap();
        job.listing = Some("r".into());
        assert!(job.list(&json!({"total": 1, "files": [["../x", 1, 0]]})).is_err());
        job.listed = 0;
        let page = json!({"total": 5, "files": [["a/b.txt", 3, 1000], ["empty", -1, 0], ["gone.txt", 2, 0]]});
        assert_eq!(job.list(&page).unwrap(), Some(3));
        assert!(job.next(0, random_hex::<16>).is_none());
        assert_eq!(job.list(&json!({"total": 5, "files": [["nil", 0, 0], ["a/c", 1, 0]]})).unwrap(), None);
        let (file, wanted) = job.next(0, random_hex::<16>).unwrap();
        assert_eq!(wanted[0], ("a/b.txt".into(), 3, 0, 3));
        // It fails once, then arrives without the file that is gone.
        job.failed(&file, "x", 1, 0).unwrap();
        assert!(job.next(0, random_hex::<16>).is_none());
        let (file, _) = job.next(5000, random_hex::<16>).unwrap();
        let (part, to) = job.arrived(&file).unwrap();
        fs::write(&part, b"\0\0\0\0abc\0\0\0\x02\0\0\0\x03z").unwrap();
        job.unpacked(&file, &unpack(&part, &to).unwrap());
        fs::remove_file(part).unwrap();
        assert!(job.is_complete());
        let (at, missing) = job.finish().unwrap();
        assert_eq!((at.clone(), missing), (dir.join("Trip (2)"), 1));
        assert_eq!(fs::read_to_string(at.join("a/b.txt")).unwrap(), "abc");
        assert!(at.join("empty").is_dir() && at.join("nil").exists() && !at.join("gone.txt").exists());
        let time = fs::metadata(at.join("a/b.txt")).unwrap().modified().unwrap();
        assert_eq!(time, UNIX_EPOCH + Duration::from_secs(1));
        drop(job);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(dir).unwrap();
    }
}
