//! This device's keys and the roster of its group. PROTOCOL.md describes both.
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::Write, path::PathBuf};
use url::Url;
use x25519_dalek::{PublicKey, StaticSecret};

/// 32 bytes, written as base64url.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Key32(pub [u8; 32]);

impl Key32 {
    pub fn random() -> Self {
        let mut b = [0; 32];
        getrandom::fill(&mut b).expect("system random generator");
        Key32(b)
    }
    pub fn text(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0)
    }
    pub fn parse(s: &str) -> Result<Self> {
        let v = URL_SAFE_NO_PAD.decode(s).context("bad key")?;
        Ok(Key32(v.try_into().ok().context("a key must have 32 bytes")?))
    }
    pub fn public(&self) -> Key32 {
        Key32(PublicKey::from(&StaticSecret::from(self.0)).to_bytes())
    }
}
impl std::fmt::Debug for Key32 {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Key32")
    }
}
impl Serialize for Key32 {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.text())
    }
}
impl<'de> Deserialize<'de> for Key32 {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Key32::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    #[serde(rename = "pub")]
    pub public: Key32,
    /// It belongs to somebody else, so it gets less by default and cannot change the group.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guest: bool,
    /// Whether it takes part in the shared clipboard, if that differs from the default.
    /// This is in the roster, so that no other device goes on sharing with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<bool>,
    /// Counts the changes of this entry, so that changes made at the same time can be merged.
    #[serde(default)]
    pub rev: u64,
}

impl Device {
    /// The highest one wins. For the same number of changes, the one that shares less.
    fn order(&self) -> (u64, bool, bool, &str) {
        (self.rev, self.guest, !self.clip(), &self.name)
    }

    pub fn clip(&self) -> bool {
        self.clip.unwrap_or(!self.guest)
    }
}

/// What this device does with another one. Every device decides this for itself.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Perm {
    /// The choice was made for a guest. It ends when that changes.
    pub guest: bool,
    pub clipboard: bool,
    pub files: bool,
    /// It may see the folders that this computer shares.
    #[serde(default)]
    pub browse: bool,
    /// But not change anything in them.
    #[serde(default = "yes")]
    pub readonly: bool,
    /// It may change slides, and control music and volume.
    #[serde(default)]
    pub control: bool,
    /// It may use the mouse and the keyboard, which means everything.
    #[serde(default)]
    pub pointer: bool,
    /// Its notifications are shown here, if it sends any.
    #[serde(default = "yes")]
    pub notes: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub relay: String,
    /// The relay had another address before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
    pub room: String,
    pub device: String,
    pub token: String,
    pub private: Key32,
    /// Relay key, kept only until the room has been created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create: Option<String>,
    /// Invite, kept only until the inviting device has sent a roster.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<Key32>,
    /// The folders that others can browse, if they may.
    #[serde(default)]
    pub shares: Vec<PathBuf>,
    /// Devices that may see only some of them. A folder that is shared later is not in here, so they do not see it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub only: BTreeMap<String, Vec<PathBuf>>,
    pub version: u64,
    /// All members, including this device.
    pub devices: Vec<Device>,
    /// Former members, so that merging does not bring them back.
    #[serde(default)]
    pub removed: Vec<String>,
    /// The roster that the relay has taken from here, or that everybody else already knows.
    #[serde(default)]
    pub told: String,
    /// Devices whose change the relay has not confirmed yet.
    #[serde(default)]
    pub untold: Vec<String>,
    /// Only what differs from the defaults.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub perms: BTreeMap<String, Perm>,
}

pub fn random_hex<const N: usize>() -> String {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("system random generator");
    hex::encode(b)
}

/// TITIP_HOME overrides the location, which keeps tests away from the real config.
pub fn dir() -> Result<PathBuf> {
    match std::env::var_os("TITIP_HOME") {
        Some(d) => Ok(d.into()),
        None => Ok(dirs::config_dir().context("no config directory")?.join("Titip")),
    }
}

/// Lets the end-to-end checks take the internet away, without touching the network of this computer.
pub fn is_cut_off() -> bool {
    cfg!(debug_assertions) && std::env::var_os("TITIP_CUT_OFF").is_some_and(|f| PathBuf::from(f).exists())
}

/// Asks the copy that is running for something: "open" or "quit".
#[cfg(not(target_os = "macos"))]
pub fn signal(what: &str) {
    if let Err(e) = write_private("signal", what.as_bytes()) { eprintln!("cannot reach the other copy: {e:#}") }
}

#[cfg(not(target_os = "macos"))]
pub fn signalled() -> Option<String> {
    let f = dir().ok()?.join("signal");
    let what = fs::read_to_string(&f).ok()?;
    let _ = fs::remove_file(f);
    Some(what)
}

/// Two copies with one device id would keep disconnecting each other.
/// The lock lasts as long as the returned file.
pub fn lock() -> Result<fs::File> {
    fs::create_dir_all(dir()?)?;
    let f = fs::File::create(dir()?.join("lock"))?;
    if f.try_lock().is_err() {
        bail!("Titip is already running; use its menu, or quit it first");
    }
    Ok(f)
}

/// Write a file that only this user can read, replacing any old one in a single step.
pub fn write_private(name: &str, data: &[u8]) -> Result<()> {
    let dir = dir()?;
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("{name}.tmp"));
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(tmp, dir.join(name))?;
    Ok(())
}

/// Says which address a device uses, without the address.
pub fn address_id(relay: &str) -> String {
    hex::encode(&<sha2::Sha256 as sha2::Digest>::digest(relay.as_bytes())[..4])
}

pub fn check_relay(relay: &str) -> Result<String> {
    let u = Url::parse(relay).context("bad relay URL")?;
    let local = matches!(u.host_str(), Some("127.0.0.1" | "localhost"));
    if u.scheme() != "https" && !(u.scheme() == "http" && local) {
        bail!("the relay URL must start with https://");
    }
    Ok(relay.trim().trim_end_matches('/').into())
}

impl Config {
    fn build(relay: &str, room: String, name: &str) -> Result<Self> {
        let (device, private) = (random_hex::<8>(), Key32::random());
        Ok(Config {
            relay: check_relay(relay)?,
            moved: false,
            room,
            token: random_hex::<32>(),
            create: None,
            invite: None,
            version: 0,
            devices: vec![Device { id: device.clone(), name: name.into(), public: private.public(), guest: false, clip: None, rev: 0 }],
            removed: vec![],
            told: String::new(),
            untold: vec![],
            shares: vec![],
            only: BTreeMap::new(),
            perms: BTreeMap::new(),
            device,
            private,
        })
    }

    /// Start a new group.
    pub fn new(relay: &str, relay_key: &str, name: &str) -> Result<Self> {
        if relay_key.is_empty() {
            bail!("the relay key is empty");
        }
        let mut c = Self::build(relay, random_hex::<16>(), name)?;
        c.create = Some(relay_key.into());
        Ok(c)
    }

    /// Prepare to join the group of the device that shows this code.
    pub fn from_pairing(uri: &str, name: &str) -> Result<Self> {
        let u = Url::parse(uri.trim()).context("bad pairing code")?;
        if u.scheme() != "titip" {
            bail!("not a Titip pairing code");
        }
        let get = |k: &str| {
            u.query_pairs()
                .find(|(q, _)| q == k)
                .map(|(_, v)| v.into_owned())
                .with_context(|| format!("pairing code has no {k}"))
        };
        let mut c = Self::build(&get("relay")?, get("room")?, name)?;
        c.invite = Some(Key32::parse(&get("invite")?)?);
        c.devices.push(Device {
            id: get("device")?,
            name: "Inviting device".into(),
            public: Key32::parse(&get("pub")?)?,
            guest: false,
            clip: None,
            rev: 0,
        });
        Ok(c)
    }

    pub fn pairing(&self, invite: &Key32) -> String {
        let mut u = Url::parse("titip://pair").unwrap();
        u.query_pairs_mut()
            .append_pair("relay", &self.relay)
            .append_pair("room", &self.room)
            .append_pair("device", &self.device)
            .append_pair("pub", &self.private.public().text())
            .append_pair("invite", &invite.text());
        u.into()
    }

    pub fn peers(&self) -> impl Iterator<Item = &Device> {
        self.devices.iter().filter(|d| d.id != self.device)
    }

    pub fn is_guest(&self) -> bool {
        self.devices.iter().any(|d| d.id == self.device && d.guest)
    }

    pub fn perm(&self, id: &str) -> Perm {
        // Unknown devices get nothing.
        let Some(d) = self.peers().find(|d| d.id == id) else {
            return Perm { guest: true, clipboard: false, files: false, browse: false, readonly: true, control: false, pointer: false, notes: false };
        };
        let mut p = self.choice(d);
        p.clipboard &= d.clip() && self.shares_clipboard();
        p
    }

    /// Whether this device takes part in the shared clipboard at all.
    pub fn shares_clipboard(&self) -> bool {
        self.devices.iter().any(|d| d.id == self.device && d.clip())
    }

    /// What was chosen here, apart from what the whole group knows.
    fn choice(&self, d: &Device) -> Perm {
        self.perms.get(&d.id).copied().filter(|p| p.guest == d.guest)
            .unwrap_or(Perm { guest: d.guest, clipboard: !(d.guest && self.is_guest()), files: true,
                browse: false, readonly: d.guest, control: false, pointer: false, notes: true })
    }

    /// Turns the clipboard of a device on or off for the whole group.
    fn share_clipboard(&mut self, id: &str, on: bool) {
        self.edit(id, |d| d.clip = Some(on).filter(|&on| on == d.guest));
    }

    /// Changes one entry of the roster. The others must be told.
    pub fn edit(&mut self, id: &str, change: impl FnOnce(&mut Device)) {
        if let Some(d) = self.devices.iter_mut().find(|d| d.id == id) {
            change(d);
            d.rev += 1;
            self.version += 1;
            self.untold.retain(|x| x != id);
            self.untold.push(id.into());
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.devices.retain(|d| d.id != id);
        self.only.remove(id);
        if !self.removed.iter().any(|x| x == id) {
            self.removed.push(id.into());
        }
        self.version += 1;
        self.untold.retain(|x| x != id);
        self.untold.push(id.into());
    }

    /// Identifies what a roster says.
    pub fn roster_id(devices: &[Device], removed: &[String]) -> String {
        let mut all: Vec<_> = devices.iter()
            .map(|d| format!("{} {} {} {} {}", d.id, d.rev, d.guest, d.clip(), d.name))
            .chain(removed.iter().map(|x| format!("{x} removed"))).collect();
        all.sort();
        hex::encode(Sha256::digest(all.join("\n")))
    }

    pub fn roster(&self) -> String {
        Self::roster_id(&self.devices, &self.removed)
    }

    /// Takes in what another member knows. The order in which rosters arrive makes no difference.
    pub fn merge(&mut self, devices: Vec<Device>, removed: Vec<String>) {
        for x in removed {
            if x != self.device && !self.removed.contains(&x) {
                self.removed.push(x);
            }
        }
        for d in devices {
            match self.devices.iter_mut().find(|m| m.id == d.id) {
                // The key of a known device never changes.
                Some(mine) if d.order() > mine.order() => *mine = Device { public: mine.public, ..d },
                Some(_) => {}
                None => self.devices.push(d),
            }
        }
        self.devices.retain(|d| !self.removed.contains(&d.id));
    }

    /// Returns whether there is such a device and permission.
    pub fn allow(&mut self, id: &str, what: &str, on: bool) -> bool {
        if id == self.device && what == "clipboard" && !self.is_guest() {
            self.share_clipboard(id, on);
            return true;
        }
        let Some(d) = self.peers().find(|d| d.id == id) else { return false };
        let mut p = self.choice(d);
        match what {
            "clipboard" if self.is_guest() => p.clipboard = on, // a guest only decides for itself
            "clipboard" => {
                p.clipboard = true;
                self.share_clipboard(id, on);
            }
            "files" => p.files = on,
            "browse" => p.browse = on,
            "readonly" => p.readonly = on,
            "control" => p.control = on,
            "pointer" => p.pointer = on,
            "notes" => p.notes = on,
            _ => return false,
        }
        self.perms.insert(id.into(), p);
        true
    }

    /// Which of the shared folders a device may see, or all.
    pub fn show_only(&mut self, id: &str, folders: Option<Vec<PathBuf>>) {
        match folders {
            Some(f) => { self.only.insert(id.into(), f.into_iter().filter(|f| self.shares.contains(f)).collect()); }
            None => { self.only.remove(id); }
        }
    }

    /// Also forgets who could see it, so that nobody gets it back by itself when it is shared again.
    pub fn unshare(&mut self, gone: impl Fn(&PathBuf) -> bool) {
        self.shares.retain(|f| !gone(f));
        self.only.values_mut().for_each(|o| o.retain(|f| !gone(f)));
    }

    pub fn load() -> Result<Self> {
        let p = dir()?.join("config.json");
        let s = fs::read(&p).context("not set up yet: run `titip init` or `titip join`")?;
        serde_json::from_slice(&s).with_context(|| format!("cannot parse {}", p.display()))
    }

    pub fn save(&self) -> Result<()> {
        write_private("config.json", &serde_json::to_vec_pretty(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_round_trip() {
        let a = Config::new("https://x.example/", "k", "A").unwrap();
        let invite = Key32::random();
        let code = a.pairing(&invite);
        assert!(!code.contains(&a.token) && !code.contains(&a.private.text()));
        let b = Config::from_pairing(&code, "B").unwrap();
        assert_eq!((&a.relay, &a.room, Some(invite)), (&b.relay, &b.room, b.invite));
        let peer = b.peers().next().unwrap();
        assert_eq!((&peer.id, peer.public), (&a.device, a.private.public()));
    }

    #[test]
    fn a_device_sees_only_what_was_chosen() {
        let mut a = Config::new("https://x.example/", "k", "A").unwrap();
        let [x, y, z] = ["/x", "/y", "/z"].map(PathBuf::from);
        a.shares = vec![x.clone(), y.clone()];
        a.show_only("b", Some(vec![x.clone(), z.clone()]));
        assert_eq!(a.only["b"], [x.clone()]); // not what is not shared
        a.shares.push(z);
        assert_eq!(a.only["b"], [x.clone()]);
        a.unshare(|f| *f == x);
        a.shares.push(x); // shared again, which is a new choice
        assert!(a.only["b"].is_empty());
        let same: Config = serde_json::from_slice(&serde_json::to_vec(&a).unwrap()).unwrap();
        assert!(same.only["b"].is_empty() && same == a); // nothing is not everything
        a.show_only("b", None);
        assert!(a.only.is_empty());
    }

    #[test]
    fn guests_get_less_by_default() {
        let mut a = Config::new("https://x.example/", "k", "A").unwrap();
        let b = Config::from_pairing(&a.pairing(&Key32::random()), "B").unwrap();
        a.devices.push(b.devices[0].clone());
        let id = b.device.clone();
        assert!(a.perm(&id).clipboard && a.perm(&id).files && !a.perm("other").files);
        a.devices[1].guest = true;
        assert!(!a.perm(&id).clipboard && a.perm(&id).files);
        assert!(a.allow(&id, "clipboard", true) && a.perm(&id).clipboard);
        a.devices[1].clip = None; // as when it changes hands
        assert!(!a.allow(&id, "other", true) && !a.allow("other", "files", true));
        // A choice for a guest does not outlive that, nor the other way around.
        a.devices[1].guest = false;
        a.allow(&id, "files", false);
        a.devices[1].guest = true;
        assert!(!a.perm(&id).clipboard && a.perm(&id).files);
        // Turned off for all: it is in the roster, and another device sees it, too.
        a.devices[1].guest = false;
        let mut c = Config::from_pairing(&a.pairing(&Key32::random()), "C").unwrap();
        a.devices.push(c.devices[0].clone());
        assert!(a.allow(&id, "clipboard", false) && !a.perm(&id).clipboard && a.perm(&c.device).clipboard);
        c.devices = a.devices.clone();
        assert!(!c.perm(&id).clipboard && c.perm(&a.device).clipboard);
        let mut b = b;
        b.devices = a.devices.clone();
        assert!(!b.perm(&a.device).clipboard && b.allow(&a.device, "files", false));
        assert!(b.allow(&a.device, "clipboard", true) && !b.perm(&a.device).clipboard); // b itself is still off
        let me = b.device.clone();
        assert!(b.allow(&me, "clipboard", true) && b.perm(&a.device).clipboard && b.perm(&c.device).clipboard);
        assert!(!b.perm(&a.device).files);
        // Files from before guests existed
        let old = r#"{"id":"1","name":"n","pub":"KEY"}"#.replace("KEY", &a.devices[0].public.text());
        assert!(!serde_json::from_str::<Device>(&old).unwrap().guest);
    }

    #[test]
    fn changes_made_at_the_same_time_are_merged() {
        let mut a = Config::new("https://x.example/", "k", "A").unwrap();
        let new = |a: &Config, n: &str| Config::from_pairing(&a.pairing(&Key32::random()), n).unwrap();
        let (mut b, c, d) = (new(&a, "B"), new(&a, "C"), new(&a, "D"));
        a.devices.extend([b.devices[0].clone(), c.devices[0].clone()]);
        b.devices = a.devices.clone();
        // One turns off the clipboard of C and renames itself, while the other adds D and makes C a guest.
        a.allow(&c.device, "clipboard", false);
        let me = a.device.clone();
        a.edit(&me, |d| d.name = "New".into());
        b.devices.push(d.devices[0].clone());
        b.edit(&c.device, |d| (d.guest, d.clip) = (true, None));
        let (from_a, from_b) = (a.clone(), b.clone());
        a.merge(from_b.devices, from_b.removed);
        b.merge(from_a.devices.clone(), from_a.removed.clone());
        assert_eq!(a.roster(), b.roster());
        assert!(b.devices.len() == 4 && !b.perm(&c.device).clipboard && b.peers().any(|d| d.name == "New"));
        // An old roster does not bring a removed device back.
        a.remove(&c.device);
        a.merge(from_a.devices.clone(), from_a.removed.clone());
        b.merge(a.devices.clone(), a.removed.clone());
        b.merge(from_a.devices, from_a.removed);
        assert!(a.roster() == b.roster() && b.devices.len() == 3);
        // The same number of changes: what shares less wins, on both sides.
        a.allow(&d.device, "clipboard", false);
        b.edit(&d.device, |d| d.name = "Z".into());
        let (x, y) = (a.clone(), b.clone());
        a.merge(y.devices, y.removed);
        b.merge(x.devices, x.removed);
        assert!(a.roster() == b.roster() && !b.perm(&d.device).clipboard);
    }

    #[test]
    fn rejects_plain_http_and_short_keys() {
        assert!(Config::new("http://x.example", "k", "A").is_err());
        assert_eq!(address_id("https://a.example"), "38612c96"); // the same as on phones
        let ok = format!("titip://pair?relay=https://x&room=r&device=d&pub={0}&invite={0}", "A".repeat(43));
        assert!(Config::from_pairing(&ok, "B").is_ok());
        assert!(Config::from_pairing(&ok.replace("invite=AAA", "invite="), "B").is_err());
    }
}
