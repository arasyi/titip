//! Connects to other computers on the same network. `lan` is the server at the other end.
use crate::{
    config::{self, Config, Key32, random_hex},
    crypto::pair_key,
    files::Http,
    lan,
};
use std::{
    collections::{BTreeMap, HashMap},
    net::SocketAddrV4,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// How long a way counts as open after it was last seen to work.
const FRESH: Duration = Duration::from_secs(30);
/// Within this time, it is not even tried again before it is used.
const JUST_NOW: Duration = Duration::from_secs(3);

struct Known {
    urls: Vec<String>,
    ways: Vec<Http>,
    /// The way that worked last, and when.
    open: Option<(usize, Instant)>,
}

/// Where the other computers are.
#[derive(Clone, Default)]
pub struct Near(Arc<Mutex<HashMap<String, Known>>>);

/// `http://<address>:<port>`, and only in networks that belong to somebody.
fn is_valid(url: &str) -> bool {
    url.strip_prefix("http://").and_then(|a| a.parse::<SocketAddrV4>().ok())
        .is_some_and(|a| lan::is_near((*a.ip()).into()) && !a.ip().is_loopback())
}

impl Near {
    /// With the addresses from last time, which are needed when there is no internet.
    pub fn load(cfg: &Config) -> Self {
        let near = Near::default();
        let read = || serde_json::from_slice::<BTreeMap<String, Vec<String>>>(&std::fs::read(config::dir().ok()?.join("near.json")).ok()?).ok();
        for (device, urls) in read().unwrap_or_default() {
            near.put(cfg, &device, &urls);
        }
        near
    }

    fn save(&self) {
        let all: BTreeMap<_, Vec<_>> = self.0.lock().unwrap().iter().map(|(d, k)| (d.clone(), k.urls.clone())).collect();
        if let Err(e) = config::write_private("near.json", &serde_json::to_vec(&all).unwrap()) {
            eprintln!("cannot remember where the other devices are: {e:#}");
        }
    }

    /// Where a device says it can be reached.
    pub fn set(&self, cfg: &Config, device: &str, urls: &[String]) {
        self.put(cfg, device, urls);
        self.save();
    }

    fn put(&self, cfg: &Config, device: &str, urls: &[String]) {
        let Some(d) = cfg.peers().find(|d| d.id == device) else { return };
        // Lets the end-to-end check see what happens when only the other direction is open.
        let urls = if cfg!(debug_assertions) && std::env::var_os("TITIP_NO_WAY_OUT").is_some() { &[] } else { urls };
        let key: Key32 = pair_key(&cfg.private, &d.public);
        let urls: Vec<_> = urls.iter().filter(|u| is_valid(u)).take(4).cloned().collect();
        let ways = urls.iter().filter_map(|u| Http::at(cfg, u, key).ok()).collect();
        self.0.lock().unwrap().insert(device.into(), Known { urls, ways, open: None });
    }

    /// Forgets devices that are no longer in the group.
    pub fn keep(&self, cfg: &Config) {
        self.0.lock().unwrap().retain(|id, _| cfg.peers().any(|d| d.id == *id));
    }

    /// Whether it is worth looking for this device.
    pub fn knows(&self, device: &str) -> bool {
        self.0.lock().unwrap().get(device).is_some_and(|k| !k.ways.is_empty())
    }

    fn open(&self, device: &str, age: Duration) -> Option<Http> {
        let all = self.0.lock().unwrap();
        let k = all.get(device)?;
        k.open.filter(|o| o.1.elapsed() < age).map(|o| k.ways[o.0].clone())
    }

    /// The way to a device, if it worked a short time ago.
    pub fn now(&self, device: &str) -> Option<Http> {
        self.open(device, FRESH)
    }

    /// The way to a device, if there is one. Takes up to two seconds.
    pub async fn find(&self, device: &str) -> Option<Http> {
        if let Some(h) = self.open(device, JUST_NOW) {
            return Some(h);
        }
        let ways = self.0.lock().unwrap().get(device)?.ways.clone();
        let tries = ways.iter().map(|h| h.is_there(random_hex::<16>()));
        let at = futures_util::future::join_all(tries).await.iter().position(|&ok| ok);
        let mut all = self.0.lock().unwrap();
        let k = all.get_mut(device)?;
        // The addresses can have changed in the meantime.
        k.open = at.filter(|&i| k.ways.get(i).is_some_and(|w| w.same(&ways[i]))).map(|i| (i, Instant::now()));
        at.map(|i| ways[i].clone())
    }

    /// Something went over this way.
    pub fn worked(&self, device: &str) {
        if let Some(o) = self.0.lock().unwrap().get_mut(device).and_then(|k| k.open.as_mut()) {
            o.1 = Instant::now();
        }
    }

    pub fn failed(&self, device: &str) {
        if let Some(k) = self.0.lock().unwrap().get_mut(device) {
            k.open = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_private_addresses_are_used() {
        for (url, want) in [("http://192.168.1.4:5000", true), ("http://100.70.1.2:80", true), ("http://10.0.0.1:1", true),
            ("http://127.0.0.1:80", false), ("http://8.8.8.8:80", false), ("https://10.0.0.1:1", false),
            ("http://10.0.0.1:1/x", false), ("http://10.0.0.1", false), ("http://a@10.0.0.1:1", false)] {
            assert_eq!(is_valid(url), want, "{url}");
        }
    }
}
