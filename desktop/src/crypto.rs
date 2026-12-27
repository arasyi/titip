//! Key derivation and message sealing. PROTOCOL.md describes the format.
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use anyhow::{Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Plain {
    Clip { ts: u64, text: String },
}

pub struct Keys {
    pub room: String,
    pub token: String,
    enc: Aes256Gcm,
}

impl Keys {
    pub fn derive(secret: &[u8; 32]) -> Self {
        let hk = Hkdf::<Sha256>::new(None, secret);
        let (mut room, mut auth, mut enc) = ([0u8; 16], [0u8; 32], [0u8; 32]);
        hk.expand(b"titip/v1/room", &mut room).unwrap();
        hk.expand(b"titip/v1/auth", &mut auth).unwrap();
        hk.expand(b"titip/v1/enc", &mut enc).unwrap();
        Keys {
            room: hex::encode(room),
            token: hex::encode(auth),
            enc: Aes256Gcm::new_from_slice(&enc).unwrap(),
        }
    }

    pub fn seal(&self, id: &str, from: &str, p: &Plain) -> String {
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).expect("system random generator");
        self.seal_with(nonce, id, from, &serde_json::to_vec(p).unwrap())
    }

    fn seal_with(&self, nonce: [u8; 12], id: &str, from: &str, msg: &[u8]) -> String {
        let aad = format!("v1|{id}|{from}");
        let ct = self
            .enc
            .encrypt(&Nonce::from(nonce), Payload { msg, aad: aad.as_bytes() })
            .expect("encryption cannot fail for short messages");
        STANDARD.encode([&nonce[..], &ct].concat())
    }

    pub fn open(&self, id: &str, from: &str, body: &str) -> Result<Plain> {
        let raw = STANDARD.decode(body)?;
        if raw.len() < 28 {
            bail!("message too short");
        }
        let nonce: [u8; 12] = raw[..12].try_into()?;
        let aad = format!("v1|{id}|{from}");
        let pt = self
            .enc
            .decrypt(&Nonce::from(nonce), Payload { msg: &raw[12..], aad: aad.as_bytes() })
            .map_err(|_| anyhow!("message does not decrypt with this group's key"))?;
        Ok(serde_json::from_slice(&pt)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_tamper() {
        let k = Keys::derive(&[7; 32]);
        let p = Plain::Clip { ts: 5, text: "héllo 👋".into() };
        let b = k.seal("id", "dev", &p);
        assert_eq!(k.open("id", "dev", &b).unwrap(), p);
        assert!(k.open("other", "dev", &b).is_err());
        assert!(k.open("id", "other", &b).is_err());
        assert!(Keys::derive(&[8; 32]).open("id", "dev", &b).is_err());
    }

    /// The Android app checks the same file, so both sides must agree.
    #[test]
    fn shared_vectors() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../../test-vectors.json")).unwrap();
        let s = |k: &str| v[k].as_str().unwrap().to_owned();
        let secret: [u8; 32] = hex::decode(s("secret")).unwrap().try_into().unwrap();
        let k = Keys::derive(&secret);
        assert_eq!(k.room, s("room"));
        assert_eq!(k.token, s("token"));
        let nonce: [u8; 12] = hex::decode(s("nonce")).unwrap().try_into().unwrap();
        assert_eq!(k.seal_with(nonce, &s("id"), &s("from"), s("plain").as_bytes()), s("body"));
        assert!(k.open(&s("id"), &s("from"), &s("body")).is_ok());
    }
}
