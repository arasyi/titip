//! This device's keys and the roster of its group. PROTOCOL.md describes both.
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::PathBuf};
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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub relay: String,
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
    pub version: u64,
    /// All members, including this device.
    pub devices: Vec<Device>,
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

fn check_relay(relay: &str) -> Result<String> {
    let u = Url::parse(relay).context("bad relay URL")?;
    let local = matches!(u.host_str(), Some("127.0.0.1" | "localhost"));
    if u.scheme() != "https" && !(u.scheme() == "http" && local) {
        bail!("the relay URL must start with https://");
    }
    Ok(relay.trim_end_matches('/').into())
}

impl Config {
    fn build(relay: &str, room: String, name: &str) -> Result<Self> {
        let (device, private) = (random_hex::<8>(), Key32::random());
        Ok(Config {
            relay: check_relay(relay)?,
            room,
            token: random_hex::<32>(),
            create: None,
            invite: None,
            version: 0,
            devices: vec![Device { id: device.clone(), name: name.into(), public: private.public() }],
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
    fn rejects_plain_http_and_short_keys() {
        assert!(Config::new("http://x.example", "k", "A").is_err());
        let ok = format!("titip://pair?relay=https://x&room=r&device=d&pub={0}&invite={0}", "A".repeat(43));
        assert!(Config::from_pairing(&ok, "B").is_ok());
        assert!(Config::from_pairing(&ok.replace("invite=AAA", "invite="), "B").is_err());
    }
}
