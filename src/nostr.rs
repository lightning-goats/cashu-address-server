//! Verify bounded NIP-01 events before inspecting application tags.

use secp256k1::{XOnlyPublicKey, schnorr::Signature};
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Event {
    pub id: String,
    pub pubkey: String,
    pub created_at: u64,
    pub kind: u16,
    pub tags: Vec<Vec<String>>,
    pub content: String,
    sig: String,
}

impl Event {
    pub fn verify(raw: &[u8]) -> Option<(Self, XOnlyPublicKey)> {
        if raw.len() > 16_384 {
            return None;
        }
        let event: Self = serde_json::from_slice(raw).ok()?;
        if event.tags.len() > 32
            || event
                .tags
                .iter()
                .any(|tag| tag.is_empty() || tag.len() > 10)
        {
            return None;
        }
        let canonical = serde_json::to_vec(&(
            0,
            &event.pubkey,
            event.created_at,
            event.kind,
            &event.tags,
            &event.content,
        ))
        .ok()?;
        let digest: [u8; 32] = Sha256::digest(canonical).into();
        if event.id != hex::encode(digest) {
            return None;
        }
        let key = event.pubkey.parse::<XOnlyPublicKey>().ok()?;
        let signature = event.sig.parse::<Signature>().ok()?;
        if key.to_string() != event.pubkey || signature.to_string() != event.sig {
            return None;
        }
        signature.verify(&digest, &key).ok()?;
        Some((event, key))
    }

    pub fn exactly_one_value(&self, name: &str) -> Option<&str> {
        let mut matches = self.tags.iter().filter(|tag| tag[0] == name);
        let [_, value] = matches.next()?.as_slice() else {
            return None;
        };
        matches.next().is_none().then_some(value)
    }
}
