//! One-use NIP-98 authorization and immutable wallet bindings.

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};
use bech32::{Bech32, Hrp};
use ring::aead::{self, Aad, LessSafeKey, Nonce};
use secp256k1::XOnlyPublicKey;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use url::{Host, Url};

use crate::{nostr::Event, profile::Preferences, request::LockedRequest};

const ROUTE_PATH: &str = "/api/v1/account/route";
pub(crate) const SETTINGS_PATH: &str = "/api/v1/account/settings";
pub(crate) const DIRECT_CASHU_CONSENT_PATH: &str = "/api/v1/account/direct-cashu";
const MAX_BODY: usize = 10_240;
const MAX_EVENT_AGE_SECONDS: u64 = 120;
const CLOCK_SKEW_SECONDS: u64 = 15;

#[derive(Debug)]
pub enum EnrollmentError {
    Configuration,
    Authorization,
    Request,
    StaleVersion,
    AddressUnavailable,
    Suspended,
    Storage,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteForm {
    wallet_request: String,
    expected_version: i64,
    expected_address: Option<String>,
    disclose_direct_request: bool,
    profile: Option<Preferences>,
}

pub struct Enrollment {
    db: PgPool,
    origin: Url,
    mint: Url,
    relays: Vec<Url>,
    route_key_id: String,
    route_key: LessSafeKey,
    organization_only: bool,
    fixed_free: Option<(XOnlyPublicKey, String)>,
    pub(crate) guest: Option<crate::guest::Guest>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct RegisteredAddress {
    pub domain: String,
    pub name: String,
    pub route_version: i64,
}

#[derive(serde::Serialize)]
pub struct CurrentSettings {
    pub address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposed_address: Option<String>,
    pub route_version: i64,
    pub profile: Preferences,
    pub disclose_direct_request: bool,
}

impl Enrollment {
    pub fn new(
        db: PgPool,
        origin: Url,
        mint: Url,
        relays: Vec<Url>,
        route_key_id: String,
        route_key: &[u8; 32],
    ) -> Result<Self, EnrollmentError> {
        if !matches!(origin.host(), Some(Host::Domain(_)))
            || origin.path() != "/"
            || !configured_https(&origin)
            || !configured_https(&mint)
            || route_key_id.is_empty()
            || route_key_id.len() > 64
        {
            return Err(EnrollmentError::Configuration);
        }
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, route_key)
            .map_err(|_| EnrollmentError::Configuration)?;
        Ok(Self {
            db,
            origin,
            mint,
            relays,
            route_key_id,
            route_key: LessSafeKey::new(key),
            organization_only: false,
            fixed_free: None,
            guest: None,
        })
    }

    pub fn for_organization(mut self) -> Self {
        self.organization_only = true;
        self
    }

    /// Restrict this web enrollment instance to one owner and Free address.
    pub fn with_fixed_free(mut self, owner: &str, name: String) -> Result<Self, EnrollmentError> {
        if self.organization_only || self.guest.is_some() || !crate::lnurl::valid_name(&name) {
            return Err(EnrollmentError::Configuration);
        }
        let owner = owner.parse().map_err(|_| EnrollmentError::Configuration)?;
        self.fixed_free = Some((owner, name));
        Ok(self)
    }

    pub fn with_guest(mut self, guest: crate::guest::Guest) -> Result<Self, EnrollmentError> {
        if self.organization_only
            || self.fixed_free.as_ref().is_none_or(|(owner, name)| {
                *owner != guest.incumbent || name != &guest.incumbent_alias
            })
        {
            return Err(EnrollmentError::Configuration);
        }
        self.guest = Some(guest);
        Ok(self)
    }

    fn fixed_name(&self, signer: XOnlyPublicKey) -> Option<&String> {
        if let Some(guest) = self.guest.as_ref().filter(|g| g.owner == signer) {
            return Some(&guest.alias);
        }
        self.fixed_free
            .as_ref()
            .filter(|(owner, _)| *owner == signer)
            .map(|(_, name)| name)
    }

    /// Issue a URL to sign as the NIP-98 `u` tag. The caller must apply HTTP
    /// admission limits before minting challenges.
    pub async fn start_challenge(&self) -> Result<Url, EnrollmentError> {
        self.challenge_at(ROUTE_PATH).await
    }

    pub async fn settings_challenge(&self) -> Result<Url, EnrollmentError> {
        self.challenge_at(SETTINGS_PATH).await
    }

    pub(crate) async fn nutzap_challenge(&self) -> Result<Url, EnrollmentError> {
        self.challenge_at(crate::nutzap::PATH).await
    }

    async fn challenge_at(&self, path: &str) -> Result<Url, EnrollmentError> {
        let raw: [u8; 32] = rand::random();
        let mut url = self
            .origin
            .join(path)
            .map_err(|_| EnrollmentError::Configuration)?;
        url.query_pairs_mut()
            .append_pair("challenge", &URL_SAFE_NO_PAD.encode(raw));
        sqlx::query(
            "INSERT INTO enrollment_challenge (digest, domain, expires_at) \
                     VALUES ($1, $2, clock_timestamp() + interval '2 minutes')",
        )
        .bind(Sha256::digest(raw).as_slice())
        .bind(self.domain())
        .execute(&self.db)
        .await
        .map_err(|_| EnrollmentError::Storage)?;
        Ok(url)
    }

    pub fn preview_wallet(&self, encoded: &str) -> Result<String, EnrollmentError> {
        let route = LockedRequest::parse(encoded, &self.mint, &self.relays)
            .map_err(|_| EnrollmentError::Request)?;
        let digest = Sha256::digest(route.spending_key().serialize());
        Ok(hex::encode(&digest[..8]))
    }

    pub(crate) async fn propose_profile(
        &self,
        event: &str,
        address: &str,
        replace: bool,
        now: u64,
    ) -> Result<crate::profile::ProfileProposal, EnrollmentError> {
        let (name, domain) = address.split_once('@').ok_or(EnrollmentError::Request)?;
        if domain != self.domain() || !crate::lnurl::valid_name(name) {
            return Err(EnrollmentError::Request);
        }
        let proposal = crate::profile::propose(event, address, replace, now)
            .map_err(|_| EnrollmentError::Request)?;
        let owner = hex::decode(&proposal.author).map_err(|_| EnrollmentError::Request)?;
        if self
            .guest
            .as_ref()
            .is_some_and(|g| g.owner.to_byte_array().as_slice() == owner)
        {
            return Err(EnrollmentError::Authorization);
        }
        let owned: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM payable_address a JOIN account u ON u.pubkey = a.owner
               WHERE a.name=$1 AND a.domain=$2 AND a.owner=$3 AND u.suspended_at IS NULL
               AND EXISTS(SELECT 1 FROM wallet_route r WHERE r.domain=a.domain AND r.owner=a.owner))"
        ).bind(name).bind(domain).bind(owner).fetch_one(&self.db).await.map_err(|_| EnrollmentError::Storage)?;
        if !owned {
            return Err(EnrollmentError::AddressUnavailable);
        }
        Ok(proposal)
    }

    pub(crate) async fn verify_profile_publication(
        &self,
        request: &crate::profile_relay::ProfilePublication,
        now: u64,
    ) -> Result<(), EnrollmentError> {
        let candidate = request.verify(now).ok_or(EnrollmentError::Request)?;
        self.propose_profile(
            &request.previous,
            &request.address,
            true,
            candidate.created_at,
        )
        .await?;
        Ok(())
    }

    pub async fn current_settings(
        &self,
        challenge: &str,
        header: &str,
        body: &[u8],
        now: u64,
    ) -> Result<CurrentSettings, EnrollmentError> {
        if body != b"{}" || challenge.len() != 43 {
            return Err(EnrollmentError::Authorization);
        }
        let owner = self
            .consume_account_challenge(SETTINGS_PATH, challenge, header, body, now)
            .await?;
        let generated = generated_name(owner)?;
        let fixed = self.fixed_name(owner);
        if self.guest.is_some() && fixed.is_none() {
            return Err(EnrollmentError::Authorization);
        }
        let owner = owner.to_byte_array();
        let route: Option<(i64, bool)> = sqlx::query_as(
            "SELECT version, public_request IS NOT NULL FROM wallet_route WHERE owner = $1 AND domain = $2
             ORDER BY version DESC LIMIT 1",
        ).bind(owner.as_slice()).bind(self.domain()).fetch_optional(&self.db).await.map_err(|_| EnrollmentError::Storage)?;
        let profile = Preferences::load(&self.db, self.domain(), &owner)
            .await
            .map_err(|_| EnrollmentError::Storage)?;
        let (version, disclose) = route.unwrap_or((0, false));
        let name = if let Some(name) = fixed {
            sqlx::query_scalar(
                "SELECT name FROM address
                 WHERE domain = $1 AND owner = $2 AND name = $3 AND kind = 'free'",
            )
            .bind(self.domain())
            .bind(owner.as_slice())
            .bind(name)
            .fetch_optional(&self.db)
            .await
            .map_err(|_| EnrollmentError::Storage)?
        } else {
            self.recipient_name(&self.db, &owner, &generated).await?
        };
        let proposed_address = if version == 0 {
            match &self.fixed_free {
                Some(_) => fixed.cloned(),
                None => name.clone(),
            }
            .map(|name| format!("{name}@{}", self.domain()))
        } else {
            None
        };
        Ok(CurrentSettings {
            proposed_address,
            address: name
                .filter(|_| version > 0)
                .map(|name| format!("{name}@{}", self.domain())),
            route_version: version,
            disclose_direct_request: disclose,
            profile,
        })
    }

    async fn consume_account_challenge(
        &self,
        path: &str,
        challenge: &str,
        header: &str,
        body: &[u8],
        now: u64,
    ) -> Result<XOnlyPublicKey, EnrollmentError> {
        if challenge.len() != 43 {
            return Err(EnrollmentError::Authorization);
        }
        let nonce: [u8; 32] = URL_SAFE_NO_PAD
            .decode(challenge)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .filter(|bytes| URL_SAFE_NO_PAD.encode(bytes) == challenge)
            .ok_or(EnrollmentError::Authorization)?;
        let mut url = self
            .origin
            .join(path)
            .map_err(|_| EnrollmentError::Configuration)?;
        url.query_pairs_mut().append_pair("challenge", challenge);
        let owner =
            authorize(header, url.as_str(), body, now).ok_or(EnrollmentError::Authorization)?;
        let updated = sqlx::query(
            "UPDATE enrollment_challenge SET consumed_at = clock_timestamp()
             WHERE digest = $1 AND domain = $2 AND consumed_at IS NULL AND expires_at > clock_timestamp()",
        ).bind(Sha256::digest(nonce).as_slice()).bind(self.domain())
          .execute(&self.db).await.map_err(|_| EnrollmentError::Storage)?;
        if updated.rows_affected() != 1 {
            return Err(EnrollmentError::Authorization);
        }
        Ok(owner)
    }

    pub(crate) async fn nutzap_preference(
        &self,
        challenge: &str,
        header: &str,
        body: &[u8],
        now: u64,
    ) -> Result<crate::nutzap::Preference, EnrollmentError> {
        let owner = self
            .consume_account_challenge(crate::nutzap::PATH, challenge, header, body, now)
            .await?;
        if self.guest.as_ref().is_some_and(|g| g.owner == owner) {
            return Err(EnrollmentError::Authorization);
        }
        let action: crate::nutzap::Action =
            serde_json::from_slice(body).map_err(|_| EnrollmentError::Request)?;
        let enrolled: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM wallet_route WHERE owner=$1 AND domain=$2)",
        )
        .bind(owner.to_byte_array().as_slice())
        .bind(self.domain())
        .fetch_one(&self.db)
        .await
        .map_err(|_| EnrollmentError::Storage)?;
        if !enrolled {
            return Err(EnrollmentError::AddressUnavailable);
        }
        crate::nutzap::apply(&self.db, self.domain(), owner, action, now).await
    }

    /// Bind the operation to the configured canonical origin, HTTP method and
    /// exact body. The HTTP adapter must dispatch only the canonical route.
    pub async fn apply_route(
        &self,
        challenge: &str,
        authorization: &str,
        body: &[u8],
        current_unix_seconds: u64,
    ) -> Result<RegisteredAddress, EnrollmentError> {
        if body.len() > MAX_BODY {
            return Err(EnrollmentError::Request);
        }
        if challenge.len() != 43 {
            return Err(EnrollmentError::Authorization);
        }
        let raw_challenge: [u8; 32] = URL_SAFE_NO_PAD
            .decode(challenge)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .filter(|bytes| URL_SAFE_NO_PAD.encode(bytes) == challenge)
            .ok_or(EnrollmentError::Authorization)?;
        let mut url = self
            .origin
            .join(ROUTE_PATH)
            .map_err(|_| EnrollmentError::Configuration)?;
        url.query_pairs_mut().append_pair("challenge", challenge);
        let owner = authorize(authorization, url.as_str(), body, current_unix_seconds)
            .ok_or(EnrollmentError::Authorization)?;
        let fixed = self.fixed_name(owner);
        if self.fixed_free.is_some() && fixed.is_none() {
            return Err(EnrollmentError::Authorization);
        }
        let mut form: RouteForm =
            serde_json::from_slice(body).map_err(|_| EnrollmentError::Request)?;
        if let Some(guest) = self.guest.as_ref().filter(|g| g.owner == owner)
            && (form.expected_address.as_deref()
                != Some(format!("{}@{}", guest.alias, self.domain()).as_str())
                || form.profile.is_some()
                || form.disclose_direct_request
                || current_unix_seconds < guest.since as u64)
        {
            return Err(EnrollmentError::Authorization);
        }
        if let Some(profile) = &mut form.profile {
            profile.validate().map_err(|_| EnrollmentError::Request)?;
        }
        let version = form
            .expected_version
            .checked_add(1)
            .filter(|_| form.expected_version >= 0)
            .ok_or(EnrollmentError::Request)?;
        let request = LockedRequest::parse(&form.wallet_request, &self.mint, &self.relays)
            .map_err(|_| EnrollmentError::Request)?;
        let generated = generated_name(owner)?;
        let owner = owner.to_byte_array();
        let domain = self.domain();
        let aad = route_aad(domain, &owner, version, &self.route_key_id);
        let nonce = rand::random::<[u8; 12]>();
        let mut encrypted = request.direct_request().as_bytes().to_vec();
        if encrypted.len() > 8192 {
            return Err(EnrollmentError::Request);
        }
        self.route_key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(&aad),
                &mut encrypted,
            )
            .map_err(|_| EnrollmentError::Storage)?;

        let mut tx = self
            .db
            .begin()
            .await
            .map_err(|_| EnrollmentError::Storage)?;
        let used = sqlx::query(
            "UPDATE enrollment_challenge SET consumed_at = clock_timestamp()
             WHERE digest = $1 AND domain = $2 AND consumed_at IS NULL AND expires_at > clock_timestamp()"
        )
        .bind(Sha256::digest(raw_challenge).as_slice())
        .bind(domain)
        .execute(&mut *tx).await.map_err(|_| EnrollmentError::Storage)?;
        if used.rows_affected() != 1 {
            return Err(EnrollmentError::Authorization);
        }

        sqlx::query("INSERT INTO account (pubkey) VALUES ($1) ON CONFLICT DO NOTHING")
            .bind(owner.as_slice())
            .execute(&mut *tx)
            .await
            .map_err(|_| EnrollmentError::Storage)?;
        let suspended: bool = sqlx::query_scalar(
            "SELECT suspended_at IS NOT NULL FROM account WHERE pubkey = $1 FOR UPDATE",
        )
        .bind(owner.as_slice())
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| EnrollmentError::Storage)?;
        if suspended {
            return Err(EnrollmentError::Suspended);
        }

        let name = if let Some(name) = fixed {
            let organization_domain: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM organization_routing_domain WHERE domain = $1)",
            )
            .bind(domain)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| EnrollmentError::Storage)?;
            if organization_domain {
                return Err(EnrollmentError::Configuration);
            }
            name.clone()
        } else {
            self.recipient_name(&mut *tx, &owner, &generated)
                .await?
                .ok_or(EnrollmentError::AddressUnavailable)?
        };
        let current: i64 = sqlx::query_scalar(
            "SELECT coalesce(max(version), 0) FROM wallet_route WHERE owner = $1 AND domain = $2",
        )
        .bind(owner.as_slice())
        .bind(domain)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| EnrollmentError::Storage)?;
        if current != form.expected_version
            || form
                .expected_address
                .as_deref()
                .is_some_and(|expected| expected != format!("{name}@{domain}"))
        {
            return Err(EnrollmentError::StaleVersion);
        }
        let guest_since = self
            .guest
            .as_ref()
            .filter(|g| g.owns(&owner))
            .map(|g| g.since);
        if self.fixed_free.is_some() && version > 1 {
            let owns_fixed_address: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM address
                 WHERE domain = $1 AND name = $2 AND owner = $3 AND kind = 'free'
                   AND guest_since IS NOT DISTINCT FROM $4::bigint)",
            )
            .bind(domain)
            .bind(&name)
            .bind(owner.as_slice())
            .bind(guest_since)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| EnrollmentError::Storage)?;
            if !owns_fixed_address {
                return Err(EnrollmentError::AddressUnavailable);
            }
        }
        if version == 1 && (self.fixed_free.is_some() || name == generated) {
            let inserted = sqlx::query(
                "INSERT INTO address (domain, name, owner, kind, guest_since) VALUES ($1, $2, $3, 'free', $4)
                 ON CONFLICT DO NOTHING",
            )
            .bind(domain)
            .bind(&name)
            .bind(owner.as_slice())
            .bind(guest_since)
            .execute(&mut *tx)
            .await
            .map_err(|_| EnrollmentError::Storage)?;
            if inserted.rows_affected() != 1 {
                return Err(EnrollmentError::AddressUnavailable);
            }
        }

        sqlx::query(
            "INSERT INTO wallet_route (owner, domain, version, key_id, nonce, encrypted_request, public_request)
             VALUES ($1, $2, $3, $4, $5, $6, $7)"
        ).bind(owner.as_slice()).bind(domain).bind(version).bind(&self.route_key_id)
            .bind(nonce.as_slice()).bind(&encrypted)
            .bind(form.disclose_direct_request.then_some(request.direct_request()))
            .execute(&mut *tx).await.map_err(|_| EnrollmentError::Storage)?;
        if let Some(profile) = &form.profile {
            profile
                .save(&mut tx, domain, &owner)
                .await
                .map_err(|_| EnrollmentError::Storage)?;
        }
        tx.commit().await.map_err(|_| EnrollmentError::Storage)?;
        Ok(RegisteredAddress {
            domain: domain.to_owned(),
            name,
            route_version: version,
        })
    }

    async fn recipient_name<'a>(
        &self,
        db: impl sqlx::Executor<'a, Database = sqlx::Postgres>,
        owner: &[u8; 32],
        generated: &str,
    ) -> Result<Option<String>, EnrollmentError> {
        sqlx::query_scalar(
            "SELECT CASE WHEN $3 OR EXISTS (SELECT 1 FROM organization_routing_domain WHERE domain=$1)
                THEN (SELECT name FROM organization_recipient_binding
                      WHERE domain=$1 AND recipient=$2 ORDER BY name LIMIT 1)
                ELSE $4 END",
        ).bind(self.domain()).bind(owner.as_slice()).bind(self.organization_only).bind(generated)
         .fetch_one(db).await.map_err(|_| EnrollmentError::Storage)
    }

    pub(crate) fn direct_cashu_configured(&self) -> bool {
        self.origin.as_str() == "https://lightning-goats.com/" && self.fixed_free.is_some()
    }

    pub(crate) async fn direct_cashu_challenge(&self) -> Result<Url, EnrollmentError> {
        self.challenge_at(DIRECT_CASHU_CONSENT_PATH).await
    }

    pub(crate) async fn set_direct_cashu_consent(
        &self,
        challenge: &str,
        header: &str,
        body: &[u8],
        now: u64,
    ) -> Result<(), EnrollmentError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Consent {
            alias: String,
            route_version: i64,
            enabled: bool,
        }

        let form: Consent = serde_json::from_slice(body).map_err(|_| EnrollmentError::Request)?;
        if self.fixed_free.is_none() {
            return Err(EnrollmentError::Configuration);
        }
        let owner = self
            .consume_account_challenge(DIRECT_CASHU_CONSENT_PATH, challenge, header, body, now)
            .await?;
        let fixed_name = self
            .fixed_name(owner)
            .ok_or(EnrollmentError::Authorization)?;
        if &form.alias != fixed_name {
            return Err(EnrollmentError::AddressUnavailable);
        }
        let owner = owner.to_byte_array();
        let guest_since = self
            .guest
            .as_ref()
            .filter(|g| g.owns(&owner))
            .map(|g| g.since);
        let domain = self.domain();
        let mut tx = self
            .db
            .begin()
            .await
            .map_err(|_| EnrollmentError::Storage)?;
        // The same account lock is taken when the owner rotates the route.
        let suspended = sqlx::query_scalar::<_, bool>(
            "SELECT suspended_at IS NOT NULL FROM account WHERE pubkey = $1 FOR UPDATE",
        )
        .bind(owner.as_slice())
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| EnrollmentError::Storage)?;
        if suspended.is_none() {
            return Err(EnrollmentError::AddressUnavailable);
        }
        if form.enabled && suspended == Some(true) {
            return Err(EnrollmentError::Suspended);
        }
        let current = sqlx::query_scalar::<_, i64>(
            "SELECT r.version FROM address a
             JOIN wallet_route r USING (owner, domain)
             WHERE (a.domain, a.name, a.owner) = ($1, $2, $3) AND a.kind = 'free'
                 AND (NOT $4 OR a.guest_since IS NOT DISTINCT FROM $5::bigint)
                 AND (NOT $4 OR (a.active AND NOT EXISTS (
                     SELECT 1 FROM organization_routing_domain od WHERE od.domain = a.domain
                 )))
             ORDER BY r.version DESC LIMIT 1",
        )
        .bind(domain)
        .bind(fixed_name)
        .bind(owner.as_slice())
        .bind(form.enabled)
        .bind(guest_since)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| EnrollmentError::Storage)?
        .ok_or(EnrollmentError::AddressUnavailable)?;
        if current != form.route_version {
            return Err(EnrollmentError::StaleVersion);
        }
        if form.enabled {
            sqlx::query(
                "INSERT INTO direct_cashu_consent (domain, name, owner, route_version)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (domain, name) DO UPDATE SET route_version = EXCLUDED.route_version",
            )
            .bind(domain)
            .bind(fixed_name)
            .bind(owner.as_slice())
            .bind(current)
            .execute(&mut *tx)
            .await
            .map_err(|_| EnrollmentError::Storage)?;
        } else {
            sqlx::query(
                "DELETE FROM direct_cashu_consent WHERE (domain, name, owner) = ($1, $2, $3)",
            )
            .bind(domain)
            .bind(fixed_name)
            .bind(owner.as_slice())
            .execute(&mut *tx)
            .await
            .map_err(|_| EnrollmentError::Storage)?;
        }
        tx.commit().await.map_err(|_| EnrollmentError::Storage)
    }

    pub(crate) async fn direct_cashu_request(
        &self,
        name: &str,
    ) -> Result<Option<String>, EnrollmentError> {
        let Some((first, alias)) = &self.fixed_free else {
            return Ok(None);
        };
        let guest = self.guest.as_ref().filter(|g| g.alias == name);
        if name != alias && guest.is_none() {
            return Ok(None);
        }
        // For a guest, require both current consents in the same snapshot.
        // Revocation by the guest never changes the incumbent's route.
        let mut rows = sqlx::query_as::<_, RouteRow>(
            "SELECT r.owner, r.version, r.key_id, r.nonce, r.encrypted_request
             FROM direct_cashu_route r JOIN address a USING (domain, name, owner)
             WHERE r.domain=$1 AND (
               (r.name=$2 AND r.owner=$3 AND a.guest_since IS NULL)
               OR (r.name=$4 AND r.owner=$5 AND a.guest_since=$6))
             ORDER BY a.guest_since NULLS FIRST",
        )
        .bind(self.domain())
        .bind(alias)
        .bind(first.to_byte_array().as_slice())
        .bind(name)
        .bind(guest.map(|g| g.owner.to_byte_array().to_vec()))
        .bind(guest.map(|g| g.since))
        .fetch_all(&self.db)
        .await
        .map_err(|_| EnrollmentError::Storage)?;
        if rows.len() != 1 + usize::from(guest.is_some()) {
            return Ok(None);
        }
        let selected = self.open_route(rows.pop().ok_or(EnrollmentError::Storage)?)?;
        if let Some(g) = guest {
            let incumbent = self.open_route(rows.pop().ok_or(EnrollmentError::Storage)?)?;
            if !g.independent(&selected.request, &incumbent.request) {
                return Ok(None);
            }
        }
        Ok(Some(selected.request.direct_request().to_owned()))
    }

    /// Resolve a currently payable address into an immutable wallet snapshot.
    pub(crate) async fn payment_route(&self, name: &str) -> Result<PaymentRoute, EnrollmentError> {
        let selected = sqlx::query_as::<_, RouteRow>(
            "SELECT a.owner, r.version, r.key_id, r.nonce, r.encrypted_request
             FROM payable_address a JOIN account u ON u.pubkey = a.owner
             JOIN LATERAL (
                 SELECT version, key_id, nonce, encrypted_request FROM wallet_route
                 WHERE owner = a.owner AND domain = a.domain ORDER BY version DESC LIMIT 1
             ) r ON true
             WHERE a.domain = $1 AND a.name = $2 AND u.suspended_at IS NULL
              AND (NOT $3 OR EXISTS (SELECT 1 FROM organization_routing_domain WHERE domain=$1))",
        )
        .bind(self.domain())
        .bind(name)
        .bind(self.organization_only)
        .fetch_optional(&self.db)
        .await
        .map_err(|_| EnrollmentError::Storage)?
        .ok_or(EnrollmentError::AddressUnavailable)?;
        self.open_route(selected)
    }

    /// Read the immutable historic route using the claimant role, never the latest alias.
    pub(crate) async fn original_route(
        &self,
        tx: &mut sqlx::PgConnection,
        owner: &[u8; 32],
        version: i64,
    ) -> Result<LockedRequest, EnrollmentError> {
        let row = sqlx::query_as::<_, RouteRow>(
            "SELECT owner, version, key_id, nonce, encrypted_request FROM wallet_route
             WHERE (owner, domain, version) = ($1, $2, $3)",
        )
        .bind(owner.as_slice())
        .bind(self.domain())
        .bind(version)
        .fetch_optional(tx)
        .await
        .map_err(|_| EnrollmentError::Storage)?
        .ok_or(EnrollmentError::AddressUnavailable)?;
        Ok(self.open_route(row)?.request)
    }

    fn open_route(&self, selected: RouteRow) -> Result<PaymentRoute, EnrollmentError> {
        let key_id = selected.key_id;
        if key_id != self.route_key_id {
            return Err(EnrollmentError::Storage);
        }
        let owner = selected
            .owner
            .try_into()
            .map_err(|_| EnrollmentError::Storage)?;
        let nonce = selected
            .nonce
            .try_into()
            .map_err(|_| EnrollmentError::Storage)?;
        let aad = route_aad(self.domain(), &owner, selected.version, &key_id);
        let mut ciphertext = selected.encrypted_request;
        let decrypted = self
            .route_key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(&aad),
                &mut ciphertext,
            )
            .map_err(|_| EnrollmentError::Storage)?;
        let encoded = std::str::from_utf8(decrypted).map_err(|_| EnrollmentError::Storage)?;
        let request = LockedRequest::parse(encoded, &self.mint, &self.relays)
            .map_err(|_| EnrollmentError::Storage)?;
        Ok(PaymentRoute {
            domain: self.domain().into(),
            owner,
            version: selected.version,
            mint: self.mint.clone(),
            request,
        })
    }

    pub(crate) fn domain(&self) -> &str {
        self.origin
            .domain()
            .expect("constructor validates canonical domain")
    }

    pub(crate) fn mint_origin(&self) -> &Url {
        &self.mint
    }
}

pub(crate) struct PaymentRoute {
    pub domain: String,
    pub owner: [u8; 32],
    pub version: i64,
    pub mint: Url,
    pub request: LockedRequest,
}

#[derive(sqlx::FromRow)]
struct RouteRow {
    owner: Vec<u8>,
    version: i64,
    key_id: String,
    nonce: Vec<u8>,
    encrypted_request: Vec<u8>,
}

fn configured_https(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

pub(crate) fn authorize(header: &str, url: &str, body: &[u8], now: u64) -> Option<XOnlyPublicKey> {
    if header.len() > 22_000 {
        return None;
    }
    let encoded = header.strip_prefix("Nostr ")?;
    let bytes = if encoded.ends_with('=') {
        STANDARD.decode(encoded)
    } else {
        STANDARD_NO_PAD.decode(encoded)
    }
    .ok()?;
    let (event, owner) = Event::verify(&bytes)?;
    if event.kind != 27235
        || !event.content.is_empty()
        || event.created_at.saturating_add(MAX_EVENT_AGE_SECONDS) < now
        || event.created_at > now.saturating_add(CLOCK_SKEW_SECONDS)
        || event.exactly_one_value("u") != Some(url)
        || event.exactly_one_value("method") != Some("POST")
        || event.exactly_one_value("payload") != Some(hex::encode(Sha256::digest(body)).as_str())
    {
        return None;
    }
    Some(owner)
}

fn generated_name(owner: XOnlyPublicKey) -> Result<String, EnrollmentError> {
    bech32::encode::<Bech32>(
        Hrp::parse("npub").map_err(|_| EnrollmentError::Configuration)?,
        &owner.to_byte_array(),
    )
    .map_err(|_| EnrollmentError::Configuration)
}

fn route_aad(domain: &str, owner: &[u8; 32], version: i64, key_id: &str) -> Vec<u8> {
    // Domain cannot contain the delimiter, and owner/version have fixed widths.
    let mut aad = Vec::from(b"cas-wallet-route-v1\0".as_slice());
    aad.extend_from_slice(domain.as_bytes());
    aad.push(0);
    aad.extend_from_slice(owner);
    aad.extend_from_slice(&version.to_be_bytes());
    aad.extend_from_slice(key_id.as_bytes());
    aad
}
