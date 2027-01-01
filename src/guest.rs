//! One explicit Free invitation. Access to a guest receipt is always manual.
//! No public registration, profile publication or automatic inbox authority.

use secp256k1::XOnlyPublicKey;

#[derive(Clone)]
pub struct Guest {
    pub(crate) incumbent: XOnlyPublicKey,
    pub(crate) incumbent_alias: String,
    pub(crate) owner: XOnlyPublicKey,
    pub(crate) alias: String,
    pub(crate) since: i64,
}

impl Guest {
    pub fn new(
        incumbent: XOnlyPublicKey,
        incumbent_alias: String,
        owner: XOnlyPublicKey,
        alias: String,
        since: i64,
    ) -> Result<Self, &'static str> {
        if incumbent == owner
            || incumbent_alias == alias
            || !crate::lnurl::valid_name(&incumbent_alias)
            || !crate::lnurl::valid_name(&alias)
            || !(1..=253_402_300_799).contains(&since)
        {
            return Err("invalid or overlapping guest binding");
        }
        Ok(Self {
            incumbent,
            incumbent_alias,
            owner,
            alias,
            since,
        })
    }

    pub(crate) fn matches(&self, owner: &[u8; 32], name: &str) -> bool {
        self.owner.to_byte_array() == *owner && self.alias == name
    }

    pub(crate) fn owns(&self, owner: &[u8; 32]) -> bool {
        self.owner.to_byte_array() == *owner
    }

    pub(crate) fn independent(
        &self,
        guest: &crate::request::LockedRequest,
        first: &crate::request::LockedRequest,
    ) -> bool {
        let locks = [
            guest.spending_key().x_only_public_key().0,
            guest.transport_key(),
        ];
        let other = [
            first.spending_key().x_only_public_key().0,
            first.transport_key(),
            self.incumbent,
            self.owner,
        ];
        locks[0] != locks[1] && locks.into_iter().all(|key| !other.contains(&key))
    }

    // The proof envelope authenticates the projection the inbox is allowed
    // to read. Ordinary/automatic publishers use a different AAD namespace.
    pub(crate) fn manual_aad(
        &self,
        domain: &str,
        admitted_us: i64,
        route: i64,
        msat: i64,
    ) -> Vec<u8> {
        let mut bytes = b"cas-manual-guest-v1\0".to_vec();
        bytes.extend(self.owner.to_byte_array());
        bytes.extend(self.alias.as_bytes());
        bytes.push(0);
        bytes.extend(domain.as_bytes());
        bytes.push(0);
        for n in [self.since, admitted_us, route, msat] {
            bytes.extend(n.to_be_bytes());
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_overlapping_or_open_ended_bindings() {
        let key = |n| {
            secp256k1::SecretKey::from_secret_bytes([n; 32])
                .unwrap()
                .public_key()
                .x_only_public_key()
                .0
        };
        let create = |other, alias: &str, cutoff| {
            Guest::new(key(1), "first".into(), key(other), alias.into(), cutoff)
        };
        assert!(create(2, "second", 1).is_ok());
        assert!(create(1, "second", 1).is_err());
        assert!(create(2, "first", 1).is_err());
        assert!(create(2, "invalid/alias", 1).is_err());
        assert!(create(2, "second", 0).is_err());
        assert!(create(2, "second", i64::MAX).is_err());
    }
}
