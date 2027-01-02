//! One explicit Free invitation. Manual recovery is independent of any
//! opt-in to automatic collection of newly admitted ordinary receipts.

use secp256k1::XOnlyPublicKey;

#[derive(Clone)]
pub struct Guest {
    pub(crate) incumbent: XOnlyPublicKey,
    pub(crate) incumbent_alias: String,
    pub(crate) owner: XOnlyPublicKey,
    pub(crate) alias: String,
    pub(crate) since: i64,
    pub(crate) automatic_since: Option<i64>,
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
            automatic_since: None,
        })
    }

    pub fn with_automatic_since(mut self, since: i64) -> Result<Self, &'static str> {
        if !(self.since..=253_402_300_799).contains(&since) {
            return Err("invalid guest automatic inbox cutoff");
        }
        self.automatic_since = Some(since);
        Ok(self)
    }

    // Independent authorization for automatic collection. Setting a cutoff
    // later cannot create a seal for a manual receipt. Never call on replay.
    pub(crate) fn automatic_aad(
        &self,
        domain: &str,
        admitted_us: i64,
        route: i64,
        msat: i64,
    ) -> Option<Vec<u8>> {
        let since = self.automatic_since?;
        if admitted_us < since * 1_000_000 || route <= 0 {
            return None;
        }
        let mut bytes = b"cas-automatic-guest-v1\0".to_vec();
        bytes.extend(self.incumbent.to_byte_array());
        bytes.extend(self.incumbent_alias.as_bytes());
        bytes.push(0);
        bytes.extend(since.to_be_bytes());
        bytes.extend(self.manual_aad(domain, admitted_us, route, msat));
        Some(bytes)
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
    fn create(other: u8, alias: &str, cutoff: i64) -> Result<Guest, &'static str> {
        let key = |n| {
            secp256k1::SecretKey::from_secret_bytes([n; 32])
                .unwrap()
                .public_key()
                .x_only_public_key()
                .0
        };
        Guest::new(key(1), "first".into(), key(other), alias.into(), cutoff)
    }

    #[test]
    fn reject_overlapping_or_open_ended_bindings() {
        assert!(create(2, "second", 1).is_ok());
        assert!(create(1, "second", 1).is_err());
        assert!(create(2, "first", 1).is_err());
        assert!(create(2, "invalid/alias", 1).is_err());
        assert!(create(2, "second", 0).is_err());
        assert!(create(2, "second", i64::MAX).is_err());
    }

    #[test]
    fn automatic_cutoff_is_inclusive_and_independent_of_manual_recovery() {
        let manual = create(2, "second", 20).unwrap();
        assert_eq!(
            manual.automatic_aad("example.com", 30_000_000, 1, 1000),
            None
        );
        assert!(manual.clone().with_automatic_since(19).is_err());
        assert!(manual.clone().with_automatic_since(i64::MAX).is_err());
        let automatic = manual.clone().with_automatic_since(30).unwrap();
        let binding = |g: &Guest, at, route| g.automatic_aad("example.com", at, route, 1000);
        assert_eq!(binding(&automatic, 29_999_999, 1), None);
        assert_eq!(binding(&automatic, 30_000_000, 0), None);
        let admitted = binding(&automatic, 30_000_000, 1).unwrap();
        assert_ne!(admitted, binding(&automatic, 30_000_000, 2).unwrap());
        assert_ne!(admitted, binding(&automatic, 30_000_001, 1).unwrap());
        let earlier = manual.clone().with_automatic_since(29).unwrap();
        assert_ne!(admitted, binding(&earlier, 30_000_000, 1).unwrap());
        assert_eq!(
            manual.manual_aad("example.com", 30_000_000, 1, 1000),
            automatic.manual_aad("example.com", 30_000_000, 1, 1000)
        );
        assert_ne!(
            admitted,
            manual.manual_aad("example.com", 30_000_000, 1, 1000)
        );
    }

    #[test]
    fn guest_authorization_is_bound_to_the_admission_and_operation() {
        use crate::publication::{PublicationKey, PublicationKind};
        let delivery = PublicationKey::new(PublicationKind::Delivery, &[2; 32]).unwrap();
        let scope = |owner, alias| {
            create(owner, alias, 19)
                .unwrap()
                .with_automatic_since(20)
                .unwrap()
        };
        let guest = scope(2, "second");
        let operation = uuid::Uuid::new_v4();
        let aad = |g: &Guest, domain: &str, amount| {
            g.automatic_aad(domain, 21_000_000, 1, amount).unwrap()
        };
        let original = aad(&guest, "example.com", 1000);
        let (nonce, data) = delivery.seal(&original, operation, &()).unwrap();
        assert_eq!(data.len(), 20);
        let valid = |binding: &[u8], op| {
            delivery
                .open::<()>(binding, op, data.clone(), nonce.to_vec())
                .is_ok()
        };
        assert!(valid(&original, operation));
        assert!(!valid(&original, uuid::Uuid::new_v4()));
        for changed in [
            aad(&scope(3, "second"), "example.com", 1000),
            aad(&scope(2, "third"), "example.com", 1000),
            aad(&guest, "other.example.com", 1000),
            aad(&guest, "example.com", 2000),
            guest.manual_aad("example.com", 21_000_000, 1, 1000),
        ] {
            assert!(!valid(&changed, operation));
        }
    }
}
