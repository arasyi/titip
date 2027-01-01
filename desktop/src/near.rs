//! Connects to other computers on the same network. `lan` is the server at the other end.
use crate::{
    config::{self, Config, Key32, random_hex},
    crypto::pair_key,
    files::Http,
    lan,
};
use futures_util::{StreamExt, stream::FuturesUnordered};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    net::SocketAddrV4,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// How long a way counts as open after it was last seen to work.
const FRESH: Duration = Duration::from_secs(30);
/// Within this time, it is not even tried again before it is used.
const JUST_NOW: Duration = Duration::from_secs(3);
/// How long an address that answers waits for a better one, such as one at home instead of a VPN.
const BETTER: Duration = Duration::from_millis(150);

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

/// The first of these that works. One that does not answer holds up the others only for a moment.
async fn best(tries: impl Iterator<Item = impl Future<Output = bool>>) -> Option<usize> {
    let mut open: FuturesUnordered<_> = tries.enumerate().map(|(i, t)| async move { (i, t.await) }).collect();
    let mut waiting: BTreeSet<usize> = (0..open.len()).collect();
    let (mut found, mut until) = (None, None);
    loop {
        // Nothing better can come any more.
        if found.is_some_and(|f| waiting.first().is_none_or(|&w| w > f)) { return found }
        let next = match until {
            None => open.next().await,
            Some(t) => match tokio::time::timeout_at(t, open.next()).await { Ok(n) => n, Err(_) => return found },
        };
        let Some((i, ok)) = next else { return found };
        waiting.remove(&i);
        if ok && found.is_none_or(|f| i < f) {
            found = Some(i);
            until.get_or_insert_with(|| tokio::time::Instant::now() + BETTER);
        }
    }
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

    /// The addresses of a device, the one that worked last first.
    pub fn urls(&self, device: &str) -> Vec<String> {
        let all = self.0.lock().unwrap();
        let Some(k) = all.get(device) else { return vec![] };
        let mut urls = k.urls.clone();
        if let Some((i, _)) = k.open { urls[..=i].rotate_right(1) }
        urls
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
        let at = best(tries).await;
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

    #[tokio::test]
    async fn an_address_that_does_not_answer_holds_nothing_up() {
        for (tries, want, most) in [
            (vec![(10, true), (2000, false)], Some(0), 100), // the best one answers
            (vec![(2000, false), (10, true)], Some(1), 400), // only the other one
            (vec![(60, true), (10, true)], Some(0), 140), // the better one is a little slower
            (vec![(10, false), (60, true)], Some(1), 140),
            (vec![(10, false), (20, false)], None, 100),
            (vec![], None, 50),
        ] {
            let began = Instant::now();
            let got = best(tries.iter().map(|&(ms, ok)| async move { tokio::time::sleep(Duration::from_millis(ms)).await; ok })).await;
            assert_eq!(got, want, "{tries:?}");
            assert!(began.elapsed() < Duration::from_millis(most), "{tries:?} took {:?}", began.elapsed());
        }
    }

    #[test]
    fn only_private_addresses_are_used() {
        for (url, want) in [("http://192.168.1.4:5000", true), ("http://100.70.1.2:80", true), ("http://10.0.0.1:1", true),
            ("http://127.0.0.1:80", false), ("http://8.8.8.8:80", false), ("https://10.0.0.1:1", false),
            ("http://10.0.0.1:1/x", false), ("http://10.0.0.1", false), ("http://a@10.0.0.1:1", false)] {
            assert_eq!(is_valid(url), want, "{url}");
        }
    }
}
