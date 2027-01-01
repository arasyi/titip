//! Message sealing. PROTOCOL.md describes the format.
use crate::notes::Note;
use crate::{
    config::{Config, Device, Key32},
    folder::Wanted,
};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
use std::collections::BTreeMap;
use x25519_dalek::{PublicKey, StaticSecret};

/// What a device tells the others of the same person about itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// How full its battery is, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery: Option<u8>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plugged: bool,
    /// It can ring, so that somebody finds it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ring: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ringing: bool,
    /// A phone: it shows its notifications on the device that asks. A computer: it can show them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notes: bool,
    /// Changes whenever a phone was away, so that its notifications are asked for again.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub since: u64,
    /// Which address of the relay it uses, as `config::address_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

fn is_zero(n: &u64) -> bool { *n == 0 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Plain {
    Clip {
        ts: u64,
        text: String,
        /// Sent to this device alone, by hand. It need not be part of the shared clipboard.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        one: bool,
        /// Marked as private where it was copied, such as a password. Not to be kept.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        secret: bool,
    },
    /// A picture for the clipboard. It travels like a file.
    Image {
        ts: u64,
        file: String,
        size: u64,
        key: Key32,
        /// "image/png" or "image/jpeg"
        format: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        one: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        lan: bool,
        /// It can be fetched from the sender's server now, as with `Offer`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        offer: bool,
    },
    File {
        file: String,
        name: String,
        size: u64,
        key: Key32,
        /// The folder of the receiver to save it in, instead of the usual one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
        /// Parts of files that were asked for together.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        bundle: bool,
        /// It is on the receiver's own file server, not on the relay.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        lan: bool,
    },
    /// Where the sender's file server can be reached on the local network.
    Lan { urls: Vec<String> },
    /// The relay has another address now.
    Relay { url: String },
    /// A file that can be fetched from the sender's server now.
    Offer {
        file: String,
        name: String,
        size: u64,
        key: Key32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        bundle: bool,
    },
    /// Whether the file was fetched. If not, the sender uses the relay.
    Offered { file: String, ok: bool },
    /// A question about the files of a device. `browse` knows what is in it.
    Ask { req: String, ts: u64, ask: Value },
    /// Without `done`, the device is still working on it.
    Answer { req: String, done: bool, #[serde(default)] answer: Value },
    /// Asks for a file, to be sent under this file id.
    /// With `items`, for a bundle of parts of files in the folder `path`.
    Fetch {
        file: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        items: Option<Wanted>,
    },
    /// How much of the files that were asked for has been uploaded.
    /// `lan` says for some of the files whether they travel over the local network.
    Progress {
        files: BTreeMap<String, u64>,
        #[serde(default)]
        lan: BTreeMap<String, bool>,
    },
    /// Asks whether the receiver is there and how it reaches the sender; answered with `Route`.
    Check {},
    Route {
        lan: bool,
        /// It can be browsed, if it allows that. Only old versions cannot.
        #[serde(default)]
        phone: bool,
        /// It has keys that others can press, if it allows that.
        #[serde(default)]
        control: bool,
        #[serde(flatten)]
        state: State,
    },
    Refused { file: String, error: String },
    /// A notification of a phone, for the computers that the user has chosen there.
    Note(Note),
    Roster {
        v: u64,
        devices: Vec<Device>,
        /// Missing in rosters from before they were merged.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        removed: Option<Vec<String>>,
    },
    Join {
        name: String,
        #[serde(rename = "pub")]
        public: Key32,
    },
}

pub fn kdf(secret: &Key32, info: &str) -> Key32 {
    let mut out = [0; 32];
    Hkdf::<Sha256>::new(None, &secret.0).expand(info.as_bytes(), &mut out).unwrap();
    Key32(out)
}

pub fn pair_key(private: &Key32, public: &Key32) -> Key32 {
    let dh = StaticSecret::from(private.0).diffie_hellman(&PublicKey::from(public.0));
    kdf(&Key32(dh.to_bytes()), "titip/v2/pair")
}

fn seal_with(nonce: [u8; 12], key: &Key32, aad: &str, msg: &[u8]) -> Vec<u8> {
    let ct = Aes256Gcm::new_from_slice(&key.0)
        .unwrap()
        .encrypt(&Nonce::from(nonce), Payload { msg, aad: aad.as_bytes() })
        .expect("encryption cannot fail for short messages");
    [&nonce[..], &ct].concat()
}

pub fn seal_bytes(key: &Key32, aad: &str, msg: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).expect("system random generator");
    seal_with(nonce, key, aad, msg)
}

pub fn open_bytes(key: &Key32, aad: &str, raw: &[u8]) -> Result<Vec<u8>> {
    if raw.len() < 28 {
        bail!("message too short");
    }
    let nonce: [u8; 12] = raw[..12].try_into()?;
    Aes256Gcm::new_from_slice(&key.0)
        .unwrap()
        .decrypt(&Nonce::from(nonce), Payload { msg: &raw[12..], aad: aad.as_bytes() })
        .map_err(|_| anyhow!("message does not decrypt"))
}

pub fn seal(key: &Key32, aad: &str, msg: &[u8]) -> String {
    STANDARD.encode(seal_bytes(key, aad, msg))
}

pub fn open(key: &Key32, aad: &str, sealed: &str) -> Result<Vec<u8>> {
    open_bytes(key, aad, &STANDARD.decode(sealed)?)
}

/// Returns the body and one wrapped key for each other member, or only for those in `to`.
pub fn seal_message(cfg: &Config, id: &str, p: &Plain, to: Option<&[String]>)
    -> (String, BTreeMap<String, String>) {
    let me = &cfg.device;
    let content = Key32::random();
    let body = seal(&content, &format!("v2|{id}|{me}"), &serde_json::to_vec(p).unwrap());
    let wrap = |d: &Device| {
        let key = pair_key(&cfg.private, &d.public);
        seal(&key, &format!("v2|{id}|{me}|{}", d.id), &content.0)
    };
    (body, cfg.peers().filter(|d| to.is_none_or(|t| t.contains(&d.id)))
        .map(|d| (d.id.clone(), wrap(d))).collect())
}

pub fn open_message(cfg: &Config, id: &str, from: &str, body: &str, key: &str) -> Result<Plain> {
    let sender = cfg.peers().find(|d| d.id == from).context("the sender is not in this group")?;
    let pair = pair_key(&cfg.private, &sender.public);
    let content = open(&pair, &format!("v2|{id}|{from}|{}", cfg.device), key)?;
    let content = Key32(content.try_into().ok().context("bad content key")?);
    Ok(serde_json::from_slice(&open(&content, &format!("v2|{id}|{from}"), body)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_members_can_read_and_write() {
        let mut a = Config::new("https://x", "k", "A").unwrap();
        let mut b = Config::from_pairing(&a.pairing(&Key32::random()), "B").unwrap();
        a.devices.push(b.devices[0].clone());
        let p = Plain::Clip { ts: 5, text: "héllo 👋".into(), one: false, secret: false };
        let (body, keys) = seal_message(&a, "id", &p, None);
        assert_eq!(keys.len(), 1);
        let k = &keys[&b.device];
        assert_eq!(open_message(&b, "id", &a.device, &body, k).unwrap(), p);
        assert!(open_message(&b, "other", &a.device, &body, k).is_err());
        // After B drops A from its roster, A's messages are refused.
        b.devices.retain(|d| d.id != a.device);
        assert!(open_message(&b, "id", &a.device, &body, k).is_err());
    }

    /// The Android app checks the same file, so both sides must agree.
    #[test]
    fn shared_vectors() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../../test-vectors.json")).unwrap();
        let s = |k: &str| v[k].as_str().unwrap().to_owned();
        let k = |n: &str| Key32::parse(&s(n)).unwrap();
        assert_eq!(k("private_a").public(), k("public_a"));
        assert_eq!(pair_key(&k("private_a"), &k("public_b")), k("pair_key"));
        assert_eq!(pair_key(&k("private_b"), &k("public_a")), k("pair_key"));
        assert_eq!(hex::encode(kdf(&k("invite"), "titip/v2/invite-token").0), s("invite_token"));
        assert_eq!(kdf(&k("invite"), "titip/v2/invite-key"), k("invite_key"));
        let nonce: [u8; 12] = hex::decode(s("nonce")).unwrap().try_into().unwrap();
        let plain = s("plain");
        assert_eq!(STANDARD.encode(seal_with(nonce, &k("pair_key"), &s("aad"), plain.as_bytes())), s("sealed"));
        assert_eq!(open(&k("pair_key"), &s("aad"), &s("sealed")).unwrap(), plain.as_bytes());
    }
}
