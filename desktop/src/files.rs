//! Encrypted file transfer through the relay. PROTOCOL.md describes the format.
use crate::{
    config::{Config, Key32, random_hex},
    crypto, lan,
};
use anyhow::{Context, Result, bail};
use futures_util::{StreamExt, stream::FuturesOrdered};
use reqwest::{Client, Method, StatusCode};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};

pub const CHUNK: u64 = 1024 * 1024;
/// For the relay. Directly, a file can have any size.
pub const MAX_FILE: u64 = 200 * CHUNK;
pub const MAX_IMAGE: u64 = 20 * CHUNK;
const PARALLEL: usize = 3;
/// On the way to the relay, which is far away, if the line is fast enough.
const PARALLEL_RELAY: usize = 8;
const TRIES: u32 = 9;

/// The file is no longer on the relay: expired, or removed by its sender.
#[derive(Debug)]
pub struct Gone;
impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("the file is no longer available")
    }
}
impl std::error::Error for Gone {}

/// Every recipient has confirmed the file, although its upload has not ended.
#[derive(Debug)]
struct Taken;
impl std::fmt::Display for Taken {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("every recipient has it")
    }
}
impl std::error::Error for Taken {}

#[derive(Clone)]
pub struct Http {
    client: Client,
    /// For questions, whose answer can take a while to begin.
    patient: Client,
    base: String,
    query: String,
    auth: Auth,
    tries: u32,
}

#[derive(Clone)]
enum Auth {
    Relay(String),
    /// The pair key, which proves each request on the local network.
    Lan(Key32),
}

pub fn chunks(size: u64) -> u64 {
    size.div_ceil(CHUNK).max(1)
}

/// On a slow line, many chunks at once would each take too long.
fn next_limit(now: usize, most: usize, took: Duration) -> usize {
    match took.as_millis() {
        ..1500 => (now + 1).min(most),
        1500..6000 => now,
        _ => PARALLEL,
    }
}

pub fn aad(file: &str, n: u64) -> String {
    format!("v2|file|{file}|{n}")
}

impl Http {
    pub fn new(cfg: &Config) -> Result<Self> {
        let client = Client::builder().connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(120)).build()?;
        Ok(Http {
            patient: client.clone(),
            client,
            base: format!("{}/v1/rooms/{}/files", cfg.relay, cfg.room),
            query: format!("?device={}", cfg.device),
            auth: Auth::Relay(cfg.token.clone()),
            tries: TRIES,
        })
    }

    /// Whether the relay at this address knows this device. One with the same storage does, whatever its name is.
    pub async fn check_address(cfg: &Config, url: &str) -> Result<()> {
        let client = Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(15)).build()?;
        // A file that does not exist. Only a member is told that.
        let r = client.get(format!("{url}/v1/rooms/{}/files/{}?device={}", cfg.room, random_hex::<16>(), cfg.device))
            .bearer_auth(&cfg.token).send().await.map_err(|_| anyhow::anyhow!("The server at the new address cannot be reached."))?;
        match (r.status().as_u16(), r.text().await.unwrap_or_default().as_str()) {
            (404, "no such file") => Ok(()),
            (401, _) => bail!("The server at the new address does not know this group. It must be another address of the same server."),
            _ => bail!("There is no Titip server at the new address."),
        }
    }

    /// For the file server on this computer.
    pub fn lan(cfg: &Config, port: u16, key: Key32) -> Result<Self> {
        let client = Client::builder().no_proxy().timeout(Duration::from_secs(30)).build()?;
        Ok(Http {
            patient: client.clone(),
            client,
            base: format!("http://127.0.0.1:{port}/v1/rooms/{}/files", cfg.room),
            query: format!("?device={}", cfg.device),
            auth: Auth::Lan(key),
            tries: TRIES,
        })
    }

    /// For the file server of another computer. It gives up early, because there is still the relay.
    pub fn at(cfg: &Config, url: &str, key: Key32) -> Result<Self> {
        let client = || Client::builder().no_proxy().connect_timeout(Duration::from_millis(1500)).timeout(Duration::from_secs(30));
        Ok(Http {
            patient: client().build()?,
            client: client().read_timeout(Duration::from_secs(5)).build()?,
            base: format!("{url}/v1/rooms/{}/files", cfg.room),
            query: format!("?device={}", cfg.device),
            auth: Auth::Lan(key),
            tries: 2,
        })
    }

    /// For a file that cannot take the other way: it waits about a minute for a network that comes back.
    pub fn patient(mut self) -> Self {
        self.tries = TRIES;
        self
    }

    pub fn same(&self, other: &Http) -> bool {
        self.base == other.base
    }

    /// Whether the right computer answers.
    pub async fn is_there(&self, nonce: String) -> bool {
        let Auth::Lan(key) = &self.auth else { return false };
        let got = self.once(Method::GET, &format!("ping/{nonce}"), vec![], Duration::from_secs(2)).await;
        got.is_ok_and(|a| a == lan::token(key, "PONG", &nonce).into_bytes())
    }

    /// One request that is not repeated.
    pub async fn once(&self, method: Method, path: &str, body: Vec<u8>, limit: Duration) -> Result<Vec<u8>> {
        let sent = self.patient.request(method.clone(), format!("{}/{path}{}", self.base, self.query))
            .bearer_auth(self.token(&method, path)).body(body).timeout(limit).send().await;
        Ok(sent.map_err(|e| e.without_url())?.error_for_status().map_err(|e| e.without_url())?.bytes().await?.to_vec())
    }

    fn token(&self, method: &Method, path: &str) -> String {
        match &self.auth {
            Auth::Relay(t) => t.clone(),
            Auth::Lan(key) => lan::token(key, method.as_str(), path),
        }
    }

    /// Repeats a request while the network or the relay has a problem.
    async fn call(&self, method: Method, path: &str, body: Vec<u8>) -> Result<Vec<u8>> {
        let url = format!("{}/{path}{}", self.base, self.query);
        let token = self.token(&method, path);
        let mut attempt = 0;
        loop {
            // The relay is the only one with https.
            let url = if url.starts_with("https:") && crate::config::is_cut_off() { "https://127.0.0.1:1" } else { &url };
            let sent = self.client.request(method.clone(), url)
                .bearer_auth(&token).body(body.clone()).send().await;
            let error = match sent {
                Ok(r) if r.status().is_success() => match r.bytes().await {
                    Ok(b) => return Ok(b.to_vec()),
                    Err(e) => e.into(),
                },
                Ok(r) if r.status() == StatusCode::NOT_FOUND => return Err(Gone.into()),
                Ok(r) if r.status() == StatusCode::GONE => return Err(Taken.into()),
                Ok(r) if r.status().is_client_error() || r.status() == StatusCode::INSUFFICIENT_STORAGE => {
                    let code = r.status();
                    let why = r.text().await.unwrap_or_default();
                    bail!("{}", if why.is_empty() { code.to_string() } else { why })
                }
                Ok(r) => {
                    let code = r.status();
                    // The sender is still uploading. The relay ends this when nothing arrives any more.
                    if code == StatusCode::SERVICE_UNAVAILABLE && r.text().await.is_ok_and(|t| t == "not here yet") {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        continue;
                    }
                    anyhow::anyhow!("the relay answered {code}")
                }
                Err(e) => e.without_url().into(),
            };
            attempt += 1;
            if attempt >= self.tries {
                return Err(error);
            }
            tokio::time::sleep(Duration::from_millis((500 << attempt).min(15_000))).await;
        }
    }

    /// Calls `early` if the recipients can already begin to fetch the file.
    pub async fn upload(&self, path: &Path, id: &str, key: &Key32, to: &[String], size: u64,
        early: impl FnOnce(), progress: impl Fn(u64)) -> Result<()> {
        let announce = serde_json::json!({ "to": to, "size": size });
        let said = self.call(Method::POST, id, announce.to_string().into_bytes()).await?;
        if said == b"early" && chunks(size) > PARALLEL as u64 {
            early();
        }
        let r = match self.upload_chunks(path, id, key, size, progress).await {
            Err(e) if e.is::<Taken>() => Ok(()),
            r => r,
        };
        if r.is_err() {
            let _ = tokio::time::timeout(Duration::from_secs(5),
                self.call(Method::DELETE, id, vec![])).await;
        }
        r
    }

    async fn upload_chunks(&self, path: &Path, id: &str, key: &Key32, size: u64,
        progress: impl Fn(u64)) -> Result<()> {
        let mut done = 0;
        self.in_order(chunks(size), |n| async move {
            let mut data = Vec::new();
            let mut f = File::open(path)?;
            f.seek(SeekFrom::Start(n * CHUNK))?;
            f.take(CHUNK).read_to_end(&mut data)?;
            let len = data.len() as u64;
            if len != (size - n * CHUNK).min(CHUNK) {
                bail!("the file changed while it was being sent");
            }
            let sealed = crypto::seal_bytes(key, &aad(id, n), &data);
            self.call(Method::PUT, &format!("{id}/{n}"), sealed).await?;
            Ok(len)
        }, |len| {
            done += len;
            progress(done);
            Ok(())
        }).await
    }

    /// Runs a few jobs at once, and more of them while they are quick. Uses their results in order.
    async fn in_order<T, F: Future<Output = Result<T>>>(&self, count: u64, job: impl Fn(u64) -> F,
        mut result: impl FnMut(T) -> Result<()>) -> Result<()> {
        let most = if matches!(self.auth, Auth::Relay(_)) { PARALLEL_RELAY } else { PARALLEL };
        let (mut running, mut next, mut limit) = (FuturesOrdered::new(), 0, PARALLEL);
        loop {
            while next < count && running.len() < limit {
                let job = job(next);
                running.push_back(async move {
                    let start = std::time::Instant::now();
                    (job.await, start.elapsed())
                });
                next += 1;
            }
            let Some((r, took)) = running.next().await else { return Ok(()) };
            result(r?)?;
            limit = next_limit(limit, most, took);
        }
    }

    /// Tells the relay that a file is not needed any more.
    pub async fn drop_file(&self, id: &str) {
        if let Err(e) = self.call(Method::DELETE, id, vec![]).await {
            eprintln!("cannot confirm a file: {e:#}");
        }
    }

    /// Returns where the file was saved.
    pub async fn download(&self, dir: &Path, name: &str, id: &str, key: &Key32, size: u64,
        progress: impl Fn(u64)) -> Result<PathBuf> {
        if size > MAX_FILE && matches!(self.auth, Auth::Relay(_)) {
            bail!("the file is too large");
        }
        fs::create_dir_all(dir).with_context(|| format!("cannot use {}", dir.display()))?;
        let part = dir.join(format!(".{id}.titip"));
        let r = self.download_to(&part, id, key, size, progress).await
            .and_then(|()| place(&part, dir, &safe_name(name)));
        if r.is_err() {
            let _ = fs::remove_file(&part);
        } else {
            self.drop_file(id).await;
        }
        r
    }

    pub async fn download_to(&self, part: &Path, id: &str, key: &Key32, size: u64,
        progress: impl Fn(u64)) -> Result<()> {
        let mut out = File::create(part)?;
        let mut done = 0;
        self.in_order(chunks(size), |n| async move {
            let sealed = self.call(Method::GET, &format!("{id}/{n}"), vec![]).await?;
            crypto::open_bytes(key, &aad(id, n), &sealed)
        }, |data| {
            out.write_all(&data)?;
            done += data.len() as u64;
            progress(done);
            Ok(())
        }).await?;
        if done != size {
            bail!("the file is incomplete");
        }
        out.sync_all()?;
        Ok(())
    }
}

/// The last part of the name, without anything that could leave the folder or hide the file.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last.chars()
        .map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim().trim_start_matches('.').trim_end_matches('.');
    // Most file systems allow 255 bytes; keep the extension and some room for " (2)".
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 16 => (s, format!(".{e}")),
        _ => (clean, String::new()),
    };
    let mut end = stem.len().min(200);
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    if end == 0 { format!("file{ext}") } else { format!("{}{ext}", &stem[..end]) }
}

/// Moves a finished file to a free name in the folder. Never replaces an existing file.
pub fn place(part: &Path, dir: &Path, name: &str) -> Result<PathBuf> {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    for i in 1..1000 {
        let to = dir.join(if i == 1 { name.to_owned() } else { format!("{stem} ({i}){ext}") });
        // Reserving the name first makes this safe when two files arrive together.
        match File::options().write(true).create_new(true).open(&to) {
            Ok(_) => {
                fs::rename(part, &to)?;
                return Ok(to);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("cannot save {}", to.display())),
        }
    }
    bail!("too many files are called {name}")
}

/// What the sender needs to know about a local file.
pub struct Outgoing {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub id: String,
    pub key: Key32,
    /// A temporary file with parts of others.
    pub bundle: bool,
    /// It goes to the clipboard, not to a folder.
    pub image: Option<Picture>,
}

pub struct Picture {
    pub ts: u64,
    pub format: String,
    pub to: Vec<String>,
    /// Sent to one device by hand.
    pub one: bool,
}

impl Outgoing {
    /// Too large for the relay.
    pub fn is_large(&self) -> bool {
        self.size > MAX_FILE
    }

    pub fn new(path: PathBuf) -> Result<Self> {
        let name = path.file_name().context("not a file")?.to_string_lossy().into_owned();
        let meta = fs::metadata(&path).with_context(|| format!("cannot read {name}"))?;
        if !meta.is_file() {
            bail!("{name} is a folder; compress it first");
        }
        Ok(Outgoing { path, name, size: meta.len(), id: random_hex::<16>(), key: Key32::random(), bundle: false, image: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_inside_the_folder() {
        for (given, want) in [("a.txt", "a.txt"), ("../../etc/passwd", "passwd"), ("C:\\x\\y.pdf", "y.pdf"),
            (".bashrc", "bashrc"), ("..", "file"), ("", "file"), ("a\nb?.txt", "a_b_.txt"), ("x/", "file")] {
            assert_eq!(safe_name(given), want, "{given:?}");
        }
        let long = safe_name(&format!("{}.jpeg", "é".repeat(300)));
        assert!(long.len() < 220 && long.ends_with(".jpeg"));
    }

    #[test]
    fn more_at_once_only_on_a_fast_line() {
        let after = |now, ms| next_limit(now, PARALLEL_RELAY, Duration::from_millis(ms));
        assert_eq!([after(3, 400), after(8, 400), after(5, 2000), after(8, 7000)], [4, 8, 5, 3]);
        assert_eq!(next_limit(3, PARALLEL, Duration::ZERO), 3);
    }

    #[test]
    fn existing_files_are_kept() {
        let dir = std::env::temp_dir().join(format!("titip-{}", random_hex::<8>()));
        fs::create_dir(&dir).unwrap();
        for want in ["a.txt", "a (2).txt", "a (3).txt"] {
            fs::write(dir.join("part"), want).unwrap();
            assert_eq!(place(&dir.join("part"), &dir, "a.txt").unwrap(), dir.join(want));
        }
        assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "a.txt");
        fs::remove_dir_all(dir).unwrap();
    }
}
