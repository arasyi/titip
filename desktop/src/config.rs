use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::PathBuf};
use url::Url;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub relay: String,
    pub key: String,
    pub secret: String,
    pub device: String,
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

impl Config {
    pub fn new(relay: &str, key: &str) -> Result<Self> {
        let mut s = [0u8; 32];
        getrandom::fill(&mut s).expect("system random generator");
        Self::build(relay, key, &URL_SAFE_NO_PAD.encode(s))
    }

    fn build(relay: &str, key: &str, secret: &str) -> Result<Self> {
        let u = Url::parse(relay).context("bad relay URL")?;
        let local = matches!(u.host_str(), Some("127.0.0.1" | "localhost"));
        if u.scheme() != "https" && !(u.scheme() == "http" && local) {
            bail!("the relay URL must start with https://");
        }
        if key.is_empty() {
            bail!("the relay key is empty");
        }
        let c = Config {
            relay: relay.trim_end_matches('/').into(),
            key: key.into(),
            secret: secret.into(),
            device: random_hex::<8>(),
        };
        c.secret_bytes()?;
        Ok(c)
    }

    pub fn from_pairing(uri: &str) -> Result<Self> {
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
        Self::build(&get("relay")?, &get("key")?, &get("secret")?)
    }

    pub fn pairing(&self) -> String {
        let mut u = Url::parse("titip://pair").unwrap();
        u.query_pairs_mut()
            .append_pair("relay", &self.relay)
            .append_pair("key", &self.key)
            .append_pair("secret", &self.secret);
        u.into()
    }

    pub fn secret_bytes(&self) -> Result<[u8; 32]> {
        let v = URL_SAFE_NO_PAD.decode(&self.secret).context("bad group secret")?;
        v.try_into().ok().context("the group secret must be 32 bytes")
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
        let a = Config::new("https://x.example/", "k+/= &").unwrap();
        let b = Config::from_pairing(&a.pairing()).unwrap();
        assert_eq!((&a.relay, &a.key, &a.secret), (&b.relay, &b.key, &b.secret));
        assert_ne!(a.device, b.device);
    }

    #[test]
    fn rejects_plain_http_and_short_secrets() {
        assert!(Config::new("http://x.example", "k").is_err());
        assert!(Config::from_pairing("titip://pair?relay=https://x&key=k&secret=YWJj").is_err());
    }
}
