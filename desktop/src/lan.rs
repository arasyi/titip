//! Moves files directly between devices on the same network. This is a small server with the same
//! file requests as the relay; `near` connects to the one of another computer. What goes through it is encrypted in the same way.
use crate::{
    config::{self, Config, Key32},
    crypto::{kdf, pair_key, seal_bytes},
    files::{CHUNK, MAX_FILE, Outgoing, aad, chunks},
    net::Cmd,
};
use anyhow::{Context, Result};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Method, Request, Response, StatusCode, body::{Bytes, Incoming}, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    net::{IpAddr, Ipv4Addr},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tokio::{sync::{Semaphore, mpsc::WeakUnboundedSender}, task::JoinHandle};

const KEEP: Duration = Duration::from_secs(24 * 3600);
const MAX_WAITING: usize = 64;
const MAX_CONNECTIONS: usize = 64;
const MAX_MESSAGE: usize = 1_000_000;
/// After this, an answer goes through the relay.
const ANSWER: Duration = Duration::from_secs(20);

/// Proves that a request comes from a device in the group, without showing the key.
pub fn token(pair: &Key32, method: &str, path: &str) -> String {
    hex::encode(kdf(pair, &format!("titip/v2/lan|{method}|{path}")).0)
}

/// How far another device is with a file that was offered to it.
#[derive(Clone, Default)]
pub struct Taken {
    pub bytes: u64,
    pub last: Option<Instant>,
    pub result: Option<bool>,
}

struct Offered {
    file: Arc<Outgoing>,
    to: HashMap<String, Taken>,
}

#[derive(Default)]
struct State {
    room: String,
    me: String,
    keys: HashMap<String, Key32>,
    incoming: HashMap<String, (String, u64, Instant)>, // sender, size, and when it began
    offered: HashMap<String, Offered>,
    dir: PathBuf,
    news: Option<WeakUnboundedSender<Cmd>>,
}

pub struct Lan {
    pub port: u16,
    pub own: Key32,
    state: Arc<Mutex<State>>,
    server: JoinHandle<()>,
}

impl Drop for Lan {
    fn drop(&mut self) {
        self.server.abort();
        self.state.lock().unwrap().keys.clear(); // also refuses devices that are still connected
    }
}

/// Addresses that other devices nearby, or in the same private network, can use.
pub fn addresses() -> Vec<Ipv4Addr> {
    let mut all: Vec<_> = if_addrs::get_if_addrs().unwrap_or_default().into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(a) if is_near(a.into()) && !a.is_loopback() => Some(a),
            _ => None,
        }).collect();
    all.sort_by_key(|a| (!a.is_private(), *a)); // home networks before VPNs
    all.dedup();
    all.truncate(4);
    all
}

pub fn is_near(a: IpAddr) -> bool {
    match a {
        IpAddr::V4(a) => a.is_loopback() || a.is_private() || (a.octets()[0] == 100 && a.octets()[1] & 0xc0 == 64),
        IpAddr::V6(_) => false,
    }
}

impl Lan {
    /// Call from inside the runtime.
    pub fn start(cfg: &Config, news: Option<WeakUnboundedSender<Cmd>>) -> Result<Self> {
        let dir = config::dir()?.join("incoming");
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let time = e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            if time.elapsed().unwrap_or_default() > KEEP {
                let _ = fs::remove_dir_all(e.path());
            }
        }
        let listener = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let own = Key32::random();
        let state = Arc::new(Mutex::new(State { dir, news, ..Default::default() }));
        let shared = state.clone();
        let server = tokio::spawn(async move {
            let limit = Arc::new(Semaphore::new(MAX_CONNECTIONS));
            loop {
                let Ok((stream, from)) = listener.accept().await else {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                };
                let Ok(permit) = limit.clone().try_acquire_owned() else { continue };
                if !is_near(from.ip()) {
                    continue;
                }
                let state = shared.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let handle = service_fn(move |r| {
                        let state = state.clone();
                        async move { Ok::<_, std::convert::Infallible>(answer(&state, r).await) }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(60))
                        .max_buf_size(16 * 1024)
                        .serve_connection(TokioIo::new(stream), handle).await;
                });
            }
        });
        let lan = Lan { port, own, state, server };
        lan.set_group(cfg);
        Ok(lan)
    }

    /// Only the current members may use the server, and this device itself.
    pub fn set_group(&self, cfg: &Config) {
        let mut s = self.state.lock().unwrap();
        s.room = cfg.room.clone();
        s.me = cfg.device.clone();
        s.keys = cfg.peers().filter(|d| { let p = cfg.perm(&d.id); !p.guest || p.files || p.browse || p.clipboard }).map(|d| (d.id.clone(), pair_key(&cfg.private, &d.public))).collect();
        s.keys.insert(cfg.device.clone(), self.own);
    }

    pub fn offer(&self, file: Arc<Outgoing>, to: &[String]) -> Offer {
        let to = to.iter().map(|d| (d.clone(), Taken::default())).collect();
        let id = file.id.clone();
        self.state.lock().unwrap().offered.insert(id.clone(), Offered { file, to });
        Offer { id, state: self.state.clone() }
    }

    pub fn answered(&self, file: &str, by: &str, ok: bool) {
        let mut s = self.state.lock().unwrap();
        if let Some(t) = s.offered.get_mut(file).and_then(|o| o.to.get_mut(by)) {
            t.result = Some(ok);
        }
    }
}

/// A file that can be fetched from here until this is dropped.
pub struct Offer {
    id: String,
    state: Arc<Mutex<State>>,
}

impl Offer {
    pub fn taken(&self) -> HashMap<String, Taken> {
        self.state.lock().unwrap().offered.get(&self.id).map(|o| o.to.clone()).unwrap_or_default()
    }
}

impl Drop for Offer {
    fn drop(&mut self) {
        self.state.lock().unwrap().offered.remove(&self.id);
    }
}

async fn answer(state: &Mutex<State>, r: Request<Incoming>) -> Response<Full<Bytes>> {
    let (code, body) = match handle(state, r).await {
        Ok(x) => x,
        Err(e) => {
            eprintln!("local network: {e:#}");
            (StatusCode::INTERNAL_SERVER_ERROR, vec![])
        }
    };
    let mut r = Response::new(Full::new(Bytes::from(body)));
    *r.status_mut() = code;
    r
}

async fn handle(state: &Mutex<State>, r: Request<Incoming>) -> Result<(StatusCode, Vec<u8>)> {
    let no = |code| Ok((code, vec![]));
    let device = r.uri().query().and_then(|q| q.strip_prefix("device=")).unwrap_or_default().to_owned();
    let (method, whole) = (r.method().clone(), r.uri().path().to_owned());
    let (path, key, dir, own) = {
        let s = state.lock().unwrap();
        let Some(path) = whole.strip_prefix(&format!("/v1/rooms/{}/files/", s.room)) else {
            return no(StatusCode::UNAUTHORIZED);
        };
        let Some(key) = s.keys.get(&device) else { return no(StatusCode::UNAUTHORIZED) };
        (path.to_owned(), *key, s.dir.clone(), device == s.me)
    };
    let given = r.headers().get("authorization").and_then(|h| h.to_str().ok()).unwrap_or_default();
    // Comparing hashes of both takes the same time for every wrong guess.
    let same = |a: &str| kdf(&key, a);
    if same(given) != same(&format!("Bearer {}", token(&key, method.as_str(), &path))) {
        return no(StatusCode::UNAUTHORIZED);
    }
    let (id, rest) = path.split_once('/').unwrap_or((&path, ""));
    if id == "ping" {
        // Shows the other device that this is really the one it knows.
        return Ok((StatusCode::OK, token(&key, "PONG", rest).into_bytes()));
    }
    if (id == "message" || id == "ask") && method == Method::POST {
        let text = Limited::new(r.into_body(), MAX_MESSAGE).collect().await
            .map_err(|e| anyhow::anyhow!("{e}"))?.to_bytes();
        let news = state.lock().unwrap().news.as_ref().and_then(|n| n.upgrade());
        let Some(news) = news else { return no(StatusCode::NOT_FOUND) };
        let text = String::from_utf8(text.to_vec())?;
        if id == "message" {
            let _ = news.send(Cmd::Message { from: device, id: rest.to_owned(), text });
            return no(StatusCode::OK);
        }
        // Answers a question at once, instead of through the relay.
        let (reply, answer) = tokio::sync::oneshot::channel();
        let _ = news.send(Cmd::Question { from: device, id: rest.to_owned(), text, reply });
        return match tokio::time::timeout(ANSWER, answer).await {
            Ok(Ok(a)) => Ok((StatusCode::OK, a.into_bytes())),
            _ => no(StatusCode::NOT_FOUND),
        };
    }
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return no(StatusCode::BAD_REQUEST);
    }
    let n = rest.parse::<u64>().ok().filter(|n| n.to_string() == rest);
    match (method, n) {
        (Method::POST, None) if rest.is_empty() => {
            let body = Limited::new(r.into_body(), 4096).collect().await
                .map_err(|e| anyhow::anyhow!("{e}"))?.to_bytes();
            let size = serde_json::from_slice::<serde_json::Value>(&body)?["size"].as_u64().context("no size")?;
            if size > MAX_FILE {
                return no(StatusCode::PAYLOAD_TOO_LARGE);
            }
            let mut s = state.lock().unwrap();
            s.incoming.retain(|_, i| i.2.elapsed() < KEEP);
            if s.incoming.len() >= MAX_WAITING || dir.join(id).exists() {
                return no(StatusCode::CONFLICT);
            }
            fs::create_dir_all(dir.join(id))?;
            s.incoming.insert(id.to_owned(), (device, size, Instant::now()));
            no(StatusCode::CREATED)
        }
        (Method::PUT, Some(n)) => {
            let size = match state.lock().unwrap().incoming.get(id) {
                Some((from, size, _)) if *from == device && n < chunks(*size) => *size,
                _ => return no(StatusCode::NOT_FOUND),
            };
            let len = (size - n * CHUNK).min(CHUNK) + 28;
            let body = Limited::new(r.into_body(), len as usize).collect().await
                .map_err(|e| anyhow::anyhow!("{e}"))?.to_bytes();
            if body.len() as u64 != len {
                return no(StatusCode::BAD_REQUEST);
            }
            let to = dir.join(id).join(n.to_string());
            // Somebody who overheard a request could repeat it, so the first one counts.
            if !to.exists() {
                let part = dir.join(id).join(format!("{n}-{}", config::random_hex::<4>()));
                fs::write(&part, body)?;
                fs::rename(part, to)?;
            }
            no(StatusCode::OK)
        }
        (Method::GET, Some(n)) => {
            let offered = {
                let s = state.lock().unwrap();
                s.offered.get(id).filter(|o| o.to.contains_key(&device)).map(|o| o.file.clone())
            };
            if let Some(f) = offered {
                if n >= chunks(f.size) {
                    return no(StatusCode::NOT_FOUND);
                }
                let mut data = vec![];
                let mut file = File::open(&f.path)?;
                file.seek(SeekFrom::Start(n * CHUNK))?;
                file.take(CHUNK).read_to_end(&mut data)?;
                let mut s = state.lock().unwrap();
                if let Some(t) = s.offered.get_mut(id).and_then(|o| o.to.get_mut(&device)) {
                    t.bytes = (t.bytes + data.len() as u64).min(f.size);
                    t.last = Some(Instant::now());
                }
                return Ok((StatusCode::OK, seal_bytes(&f.key, &aad(id, n), &data)));
            }
            match fs::read(dir.join(id).join(n.to_string())) {
                Ok(data) if own => Ok((StatusCode::OK, data)),
                _ => no(StatusCode::NOT_FOUND),
            }
        }
        (Method::DELETE, None) if rest.is_empty() => {
            let mut s = state.lock().unwrap();
            if own || s.incoming.get(id).is_some_and(|i| i.0 == device) {
                s.incoming.remove(id);
                let _ = fs::remove_dir_all(dir.join(id));
            }
            no(StatusCode::OK)
        }
        _ => no(StatusCode::NOT_FOUND),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::random_hex, files::Http};

    #[tokio::test]
    async fn only_members_can_use_it() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let mut mac = Config::new("https://x", "k", "Mac").unwrap();
        let phone = Config::from_pairing(&mac.pairing(&Key32::random()), "Phone").unwrap();
        let stranger = Config::from_pairing(&mac.pairing(&Key32::random()), "Other").unwrap();
        mac.devices.push(phone.devices[0].clone());
        let dir = std::env::temp_dir().join(format!("titip-{}", random_hex::<8>()));
        fs::create_dir_all(&dir).unwrap();
        let lan = Lan::start(&mac, None).unwrap();
        lan.state.lock().unwrap().dir = dir.join("incoming");
        let pair = |c: &Config| pair_key(&c.private, &mac.devices[0].public);
        let as_phone = Http::lan(&phone, lan.port, pair(&phone)).unwrap();
        let as_stranger = Http::lan(&stranger, lan.port, pair(&stranger)).unwrap();
        let as_mac = Http::lan(&mac, lan.port, lan.own).unwrap();

        // From the phone to this computer
        let data: Vec<u8> = (0..2_500_000u32).map(|i| (i * 7) as u8).collect();
        fs::write(dir.join("a.bin"), &data).unwrap();
        let f = Outgoing::new(dir.join("a.bin")).unwrap();
        let to = [mac.device.clone()];
        assert!(as_stranger.upload(&f.path, &f.id, &f.key, &to, f.size, |_| {}).await.is_err());
        as_phone.upload(&f.path, &f.id, &f.key, &to, f.size, |_| {}).await.unwrap();
        for (http, want) in [(&as_stranger, false), (&as_phone, false), (&as_mac, true)] {
            let r = http.download(&dir, "b.bin", &f.id, &f.key, f.size, |_| {}).await;
            assert_eq!(r.is_ok_and(|p| fs::read(p).unwrap() == data), want);
        }
        assert!(!dir.join("incoming").join(&f.id).exists());

        // And back
        let f = Arc::new(Outgoing::new(dir.join("a.bin")).unwrap());
        let offer = lan.offer(f.clone(), &[phone.device.clone()]);
        assert!(as_stranger.download(&dir, "c.bin", &f.id, &f.key, f.size, |_| {}).await.is_err());
        let got = as_phone.download(&dir, "c.bin", &f.id, &f.key, f.size, |_| {}).await.unwrap();
        assert_eq!(fs::read(got).unwrap(), data);
        assert_eq!(offer.taken()[&phone.device].bytes, f.size);
        drop(offer);
        assert!(as_phone.download(&dir, "d.bin", &f.id, &f.key, f.size, |_| {}).await.is_err());

        // A device that was removed
        mac.devices.pop();
        lan.set_group(&mac);
        assert!(as_phone.upload(&f.path, &f.id, &f.key, &to, f.size, |_| {}).await.is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
