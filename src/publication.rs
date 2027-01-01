//! Durable, role-separated publication of private ecash and paid zap receipts.

use std::collections::BTreeSet;

use bitcoin::{hashes::Hash, secp256k1::XOnlyPublicKey};
use lightning_invoice::{Bolt11Invoice, Bolt11InvoiceDescriptionRef};
use nostr::prelude::{
    Event, EventBuilder, FinalizeEvent, Keys, Kind, PrivateDirectMessageBuilder, PublicKey, Tag,
    Timestamp,
};
use ring::aead::{self, Aad, LessSafeKey, Nonce};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use url::Url;
use uuid::Uuid;

use crate::{
    issuance::Proof,
    proof_state::{ProofStatus, SpendState, checked_proofs},
    relay::{RelaySink, valid_relay},
    request::LockedRequest,
};

#[derive(Debug, PartialEq, Eq)]
pub enum PublicationError {
    Configuration,
    Invalid,
    Storage,
    Stale,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PublicationKind {
    Delivery,
    Receipt,
}

pub(crate) const RECOVERY_TARGET_AAD: &[u8] = b"cas-recovery-transport-v1";
pub(crate) const PUBLICATION_INPUT_AAD: &[u8] = b"cas-publication-input-v1";

impl PublicationKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Delivery => "private_delivery",
            Self::Receipt => "zap_receipt",
        }
    }
}

pub struct PublicationKey {
    kind: PublicationKind,
    key: LessSafeKey,
}

impl PublicationKey {
    pub fn new(kind: PublicationKind, raw: &[u8; 32]) -> Result<Self, PublicationError> {
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, raw)
            .map_err(|_| PublicationError::Configuration)?;
        Ok(Self {
            kind,
            key: LessSafeKey::new(key),
        })
    }

    pub fn kind(&self) -> PublicationKind {
        self.kind
    }

    fn aad(&self, purpose: &[u8], operation: Uuid) -> Vec<u8> {
        let mut aad = purpose.to_vec();
        aad.extend(operation.as_bytes());
        aad.extend(self.kind.as_str().as_bytes());
        aad
    }

    pub(crate) fn seal<T: Serialize + ?Sized>(
        &self,
        purpose: &[u8],
        operation: Uuid,
        input: &T,
    ) -> Result<([u8; 12], Vec<u8>), PublicationError> {
        let nonce = rand::random();
        let mut bytes = serde_json::to_vec(input).map_err(|_| PublicationError::Invalid)?;
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(self.aad(purpose, operation)),
                &mut bytes,
            )
            .map_err(|_| PublicationError::Storage)?;
        Ok((nonce, bytes))
    }

    pub(crate) fn open<T: DeserializeOwned>(
        &self,
        purpose: &[u8],
        operation: Uuid,
        mut bytes: Vec<u8>,
        nonce: Vec<u8>,
    ) -> Result<T, PublicationError> {
        let nonce = nonce.try_into().map_err(|_| PublicationError::Storage)?;
        let plain = self
            .key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(self.aad(purpose, operation)),
                &mut bytes,
            )
            .map_err(|_| PublicationError::Storage)?;
        serde_json::from_slice(plain).map_err(|_| PublicationError::Invalid)
    }

    pub(crate) async fn enqueue(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        operation: Uuid,
        input: &PublicationInput,
    ) -> Result<(), PublicationError> {
        self.enqueue_bound(tx, operation, input, None).await
    }

    pub(crate) async fn enqueue_bound(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        operation: Uuid,
        input: &PublicationInput,
        manual: Option<&[u8]>,
    ) -> Result<(), PublicationError> {
        if self.kind != input.kind() || (manual.is_some() && self.kind != PublicationKind::Delivery)
        {
            return Err(PublicationError::Configuration);
        }
        let (nonce, bytes) =
            self.seal(manual.unwrap_or(PUBLICATION_INPUT_AAD), operation, input)?;
        // The primary key is the only unique constraint. Targetless DO NOTHING
        // lets the claimant retry without SELECT on the publication inputs.
        let inserted = sqlx::query(
            "INSERT INTO personal_publication_input (operation, kind, nonce, ciphertext)
             VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
        )
        .bind(operation)
        .bind(self.kind.as_str())
        .bind(nonce.as_slice())
        .bind(bytes)
        .execute(&mut **tx)
        .await
        .map_err(|_| PublicationError::Storage)?;
        if manual.is_some() && inserted.rows_affected() != 1 {
            return Err(PublicationError::Invalid);
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) enum PublicationInput {
    Delivery {
        request: String,
        mint: String,
        proofs: Vec<Proof>,
    },
    Receipt {
        raw: String,
        invoice: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ts: Option<u64>,
        zap_id: [u8; 32],
        receipt_key: String,
    },
}

impl PublicationInput {
    fn kind(&self) -> PublicationKind {
        match self {
            Self::Delivery { .. } => PublicationKind::Delivery,
            Self::Receipt { .. } => PublicationKind::Receipt,
        }
    }

    async fn event(
        self,
        keys: &Keys,
        allowlist: &[Url],
        settled_at: Option<u64>,
    ) -> Result<(Event, Vec<Url>), PublicationError> {
        match self {
            Self::Delivery {
                request,
                mint,
                proofs,
            } => {
                let mint_url = Url::parse(&mint).map_err(|_| PublicationError::Invalid)?;
                let route = LockedRequest::parse(&request, &mint_url, allowlist)
                    .map_err(|_| PublicationError::Invalid)?;
                let receiver = PublicKey::parse(&route.transport_key().to_string())
                    .map_err(|_| PublicationError::Invalid)?;
                #[derive(Serialize)]
                struct DeliveryPayload<'a> {
                    #[serde(skip_serializing_if = "Option::is_none")]
                    id: Option<&'a str>,
                    mint: &'a str,
                    unit: &'static str,
                    proofs: Vec<Proof>,
                }
                let payload = serde_json::to_string(&DeliveryPayload {
                    id: route.id(),
                    mint: &mint,
                    unit: "sat",
                    proofs,
                })
                .map_err(|_| PublicationError::Invalid)?;
                let envelope = PrivateDirectMessageBuilder::new(receiver, payload)
                    .finalize(keys)
                    .map_err(|_| PublicationError::Invalid)?;
                Ok((envelope, route.relays().to_vec()))
            }
            Self::Receipt {
                raw,
                invoice,
                ts,
                zap_id,
                receipt_key,
            } => {
                if keys.public_key().to_hex() != receipt_key {
                    return Err(PublicationError::Configuration);
                }
                let ts = ts.or(settled_at).ok_or(PublicationError::Invalid)?;
                paid_receipt(raw, invoice, ts, zap_id, keys, allowlist)
            }
        }
    }
}

fn paid_receipt(
    raw: String,
    invoice: String,
    ts: u64,
    zap_id: [u8; 32],
    keys: &Keys,
    allowlist: &[Url],
) -> Result<(Event, Vec<Url>), PublicationError> {
    let (request, _) =
        crate::nostr::Event::verify(raw.as_bytes()).ok_or(PublicationError::Invalid)?;
    let bolt11: Bolt11Invoice = invoice.parse().map_err(|_| PublicationError::Invalid)?;
    let commitment: [u8; 32] = Sha256::digest(raw.as_bytes()).into();
    if request.kind != 9734
        || request.id != hex::encode(zap_id)
        || !matches!(bolt11.description(), Bolt11InvoiceDescriptionRef::Hash(hash) if hash.0.to_byte_array() == commitment)
    {
        return Err(PublicationError::Invalid);
    }

    let mut tags = Vec::new();
    let mut relays = None;
    for tag in request.tags {
        match tag[0].as_str() {
            "e" | "p" | "a" | "k" => {
                tags.push(Tag::parse(tag).map_err(|_| PublicationError::Invalid)?)
            }
            "relays" if relays.is_none() && (2..=9).contains(&tag.len()) => {
                let parsed: BTreeSet<_> = tag[1..]
                    .iter()
                    .filter_map(|value| Url::parse(value).ok())
                    .filter(|url| allowlist.contains(url) && valid_relay(url))
                    .collect();
                if parsed.is_empty() {
                    return Err(PublicationError::Invalid);
                }
                relays = Some(parsed.into_iter().collect());
            }
            "relays" => return Err(PublicationError::Invalid),
            _ => {}
        }
    }
    for tag in [
        ["bolt11".to_owned(), invoice],
        ["description".to_owned(), raw],
        ["P".to_owned(), request.pubkey],
    ] {
        tags.push(Tag::parse(tag).map_err(|_| PublicationError::Invalid)?);
    }
    let receipt = EventBuilder::new(Kind::ZapReceipt, "")
        .tags(tags)
        .custom_created_at(Timestamp::from_secs(ts))
        .finalize(keys)
        .map_err(|_| PublicationError::Invalid)?;
    Ok((receipt, relays.ok_or(PublicationError::Invalid)?))
}

struct DeliveryFence {
    owner: [u8; 32],
    name: String,
    since: i64,
}

pub struct Publisher<R> {
    db: PgPool,
    domain: String,
    key: PublicationKey,
    signing: Keys,
    previous_receipt_signer: Option<Keys>,
    delivery_fence: Option<DeliveryFence>,
    relays: Vec<Url>,
    transport: R,
}

struct Lease {
    operation: Uuid,
    token: Uuid,
    attempts: i64,
}

impl<R: RelaySink> Publisher<R> {
    pub fn new(
        db: PgPool,
        domain: String,
        key: PublicationKey,
        signing: Keys,
        relays: Vec<Url>,
        transport: R,
    ) -> Result<Self, PublicationError> {
        if domain.is_empty() || relays.is_empty() || relays.iter().any(|url| !valid_relay(url)) {
            return Err(PublicationError::Configuration);
        }
        Ok(Self {
            db,
            domain,
            key,
            signing,
            previous_receipt_signer: None,
            delivery_fence: None,
            relays,
            transport,
        })
    }

    pub fn with_previous_receipt_signer(mut self, signing: Keys) -> Result<Self, PublicationError> {
        if self.key.kind != PublicationKind::Receipt
            || self.signing.public_key() == signing.public_key()
        {
            return Err(PublicationError::Configuration);
        }
        self.previous_receipt_signer = Some(signing);
        Ok(self)
    }

    /// Allow only original Lightning admissions for the fixed pilot from this boundary.
    pub fn with_delivery_fence(
        mut self,
        owner: XOnlyPublicKey,
        name: String,
        since: i64,
    ) -> Result<Self, PublicationError> {
        if self.key.kind != PublicationKind::Delivery
            || !crate::lnurl::valid_name(&name)
            || !(1..=253_402_300_799).contains(&since)
        {
            return Err(PublicationError::Configuration);
        }
        self.delivery_fence = Some(DeliveryFence {
            owner: owner.serialize(),
            name,
            since,
        });
        Ok(self)
    }

    pub async fn run_one(&self) -> Result<bool, PublicationError> {
        let Some(lease) = self.lease().await? else {
            return Ok(false);
        };
        if let Err(error) = self.publish(&lease).await {
            self.release(&lease, retry_delay(lease.attempts), false)
                .await?;
            return Err(error);
        }
        Ok(true)
    }

    async fn lease(&self) -> Result<Option<Lease>, PublicationError> {
        let token = Uuid::new_v4();
        let observation_filter = if self.key.kind == PublicationKind::Delivery {
            " AND NOT EXISTS (
                SELECT 1 FROM personal_delivery_observation s WHERE s.operation = j.operation
                AND (s.refresh_after <= clock_timestamp() OR s.state = 'spent')
            )"
        } else {
            // The receipt signer does not have access to delivery observations.
            ""
        };
        let mut statement = sqlx::QueryBuilder::<sqlx::Postgres>::new(
            "WITH due AS (
                SELECT j.operation FROM personal_payment_job j
                JOIN personal_payment p ON p.operation = j.operation AND p.domain = $2
                WHERE j.kind = $1 AND p.paid_at IS NOT NULL AND j.finished_at IS NULL
                  AND j.next_attempt_at <= clock_timestamp() AND (j.lease_until IS NULL OR j.lease_until <= clock_timestamp())",
        );
        statement.push(observation_filter);
        if self.delivery_fence.is_some() {
            statement.push(
                " AND p.owner = $4 AND p.name = $5 AND p.zap_event IS NULL
                    AND p.delivery_admitted_at >= to_timestamp($6::bigint)",
            );
        }
        statement.push(
            " AND EXISTS (SELECT 1 FROM personal_publication_input i
                              WHERE i.operation = j.operation AND i.kind = j.kind)
                ORDER BY j.next_attempt_at, j.operation LIMIT 1 FOR UPDATE OF j SKIP LOCKED
             )
             UPDATE personal_payment_job j SET lease_token = $3,
               lease_until = clock_timestamp() + interval '60 seconds', attempts = j.attempts + 1
             FROM due WHERE j.operation = due.operation AND j.kind = $1
             RETURNING j.operation, j.attempts",
        );
        let mut query = statement
            .build_query_as::<(Uuid, i64)>()
            .bind(self.key.kind.as_str())
            .bind(&self.domain)
            .bind(token);
        if let Some(fence) = &self.delivery_fence {
            query = query
                .bind(fence.owner.as_slice())
                .bind(&fence.name)
                .bind(fence.since);
        }
        query
            .fetch_optional(&self.db)
            .await
            .map_err(|_| PublicationError::Storage)
            .map(|row| {
                row.map(|(operation, attempts)| Lease {
                    operation,
                    token,
                    attempts,
                })
            })
    }

    async fn publish(&self, lease: &Lease) -> Result<(), PublicationError> {
        let event = self.event(lease).await?;
        let kind = self.key.kind.as_str();
        let due: Vec<(String, i64)> = sqlx::query_as(
            "SELECT relay, attempts FROM personal_publication_relay
             WHERE operation = $1 AND kind = $2 AND acknowledged_at IS NULL AND next_attempt_at <= clock_timestamp()
             ORDER BY next_attempt_at, relay LIMIT 8",
        ).bind(lease.operation).bind(kind).fetch_all(&self.db).await.map_err(|_| PublicationError::Storage)?;
        for (relay, attempts) in due {
            let relay = Url::parse(&relay).map_err(|_| PublicationError::Invalid)?;
            let accepted =
                self.relays.contains(&relay) && self.transport.publish(&relay, &event).await;
            let count = sqlx::query(
                "UPDATE personal_publication_relay r SET attempts = r.attempts + 1,
                   last_attempt_at = clock_timestamp(),
                   next_attempt_at = clock_timestamp() + make_interval(secs => $5::integer),
                   acknowledged_at = CASE WHEN $6 THEN clock_timestamp() ELSE NULL END
                 FROM personal_payment_job j
                 WHERE r.operation = $1 AND r.kind = $2 AND r.relay = $3 AND r.acknowledged_at IS NULL
                   AND j.operation = r.operation AND j.kind = r.kind AND j.lease_token = $4
                   AND j.lease_until > clock_timestamp() AND j.finished_at IS NULL",
            ).bind(lease.operation).bind(kind).bind(relay.as_str()).bind(lease.token)
              .bind(retry_delay(attempts.saturating_add(1))).bind(accepted)
              .execute(&self.db).await.map_err(|_| PublicationError::Storage)?.rows_affected();
            if count != 1 {
                return Err(PublicationError::Stale);
            }
        }
        let finished: bool = sqlx::query_scalar(
            "SELECT NOT EXISTS (SELECT 1 FROM personal_publication_relay
             WHERE operation = $1 AND kind = $2 AND acknowledged_at IS NULL)",
        )
        .bind(lease.operation)
        .bind(kind)
        .fetch_one(&self.db)
        .await
        .map_err(|_| PublicationError::Storage)?;
        self.release(lease, 10, finished).await
    }

    async fn event(&self, lease: &Lease) -> Result<Event, PublicationError> {
        let kind = self.key.kind.as_str();
        if let Some((id, nonce, ciphertext)) = sqlx::query_as::<_, (Vec<u8>, Vec<u8>, Vec<u8>)>(
            "SELECT event_id, nonce, ciphertext FROM personal_publication WHERE operation = $1 AND kind = $2",
        ).bind(lease.operation).bind(kind).fetch_optional(&self.db).await.map_err(|_| PublicationError::Storage)?
        {
            let event: Event = self.key.open(b"cas-publication-envelope-v1", lease.operation, ciphertext, nonce)?;
            if event.id.as_bytes().as_slice() != id || event.verify().is_err() {
                return Err(PublicationError::Invalid);
            }
            return Ok(event);
        }
        let (nonce, ciphertext): (Vec<u8>, Vec<u8>) = sqlx::query_as(
            "SELECT nonce, ciphertext FROM personal_publication_input WHERE operation = $1 AND kind = $2",
        ).bind(lease.operation).bind(kind).fetch_one(&self.db).await.map_err(|_| PublicationError::Storage)?;
        let input: PublicationInput =
            self.key
                .open(PUBLICATION_INPUT_AAD, lease.operation, ciphertext, nonce)?;
        if input.kind() != self.key.kind {
            return Err(PublicationError::Invalid);
        }
        let (signing, settled_at) = match &input {
            PublicationInput::Receipt {
                ts, receipt_key, ..
            } => {
                let signing = if self.signing.public_key().to_hex() == *receipt_key {
                    &self.signing
                } else {
                    self.previous_receipt_signer
                        .as_ref()
                        .filter(|key| key.public_key().to_hex() == *receipt_key)
                        .ok_or(PublicationError::Configuration)?
                };
                let time = if ts.is_none() {
                    let paid: i64 = sqlx::query_scalar(
                        "SELECT floor(extract(epoch FROM paid_at))::bigint FROM personal_payment
                         WHERE operation = $1 AND paid_at IS NOT NULL",
                    )
                    .bind(lease.operation)
                    .fetch_one(&self.db)
                    .await
                    .map_err(|_| PublicationError::Storage)?;
                    Some(u64::try_from(paid).map_err(|_| PublicationError::Invalid)?)
                } else {
                    None
                };
                (signing, time)
            }
            PublicationInput::Delivery { .. } => (&self.signing, None),
        };
        let (event, relays) = input.event(signing, &self.relays, settled_at).await?;
        let (nonce, ciphertext) =
            self.key
                .seal(b"cas-publication-envelope-v1", lease.operation, &event)?;
        let mut tx = self
            .db
            .begin()
            .await
            .map_err(|_| PublicationError::Storage)?;
        let held: Option<bool> = sqlx::query_scalar(
            "SELECT true FROM personal_payment_job WHERE operation = $1 AND kind = $2 AND lease_token = $3
             AND lease_until > clock_timestamp() AND finished_at IS NULL FOR UPDATE",
        ).bind(lease.operation).bind(kind).bind(lease.token)
          .fetch_optional(&mut *tx).await.map_err(|_| PublicationError::Storage)?;
        if held != Some(true) {
            return Err(PublicationError::Stale);
        }
        sqlx::query("INSERT INTO personal_publication (operation, kind, event_id, nonce, ciphertext) VALUES ($1,$2,$3,$4,$5)")
            .bind(lease.operation).bind(kind).bind(event.id.as_bytes().as_slice()).bind(nonce.as_slice()).bind(ciphertext)
            .execute(&mut *tx).await.map_err(|_| PublicationError::Storage)?;
        for relay in relays {
            sqlx::query(
                "INSERT INTO personal_publication_relay (operation, kind, relay) VALUES ($1,$2,$3)",
            )
            .bind(lease.operation)
            .bind(kind)
            .bind(relay.as_str())
            .execute(&mut *tx)
            .await
            .map_err(|_| PublicationError::Storage)?;
        }
        if self.key.kind == PublicationKind::Delivery {
            // Older claimants may finish a pre-upgrade job between migration and restart.
            sqlx::query(
                "INSERT INTO personal_delivery_observation (operation)
                 SELECT $1 WHERE NOT EXISTS (
                    SELECT 1 FROM personal_delivery_observation WHERE operation = $1
                 ) ON CONFLICT DO NOTHING",
            )
            .bind(lease.operation)
            .execute(&mut *tx)
            .await
            .map_err(|_| PublicationError::Storage)?;
        }
        tx.commit().await.map_err(|_| PublicationError::Storage)?;
        Ok(event)
    }

    async fn release(
        &self,
        lease: &Lease,
        delay: i32,
        finished: bool,
    ) -> Result<(), PublicationError> {
        let changed = sqlx::query(
            "UPDATE personal_payment_job SET lease_token = NULL, lease_until = NULL,
               next_attempt_at = clock_timestamp() + make_interval(secs => $4::integer),
               finished_at = CASE WHEN $5 THEN clock_timestamp() ELSE NULL END
             WHERE operation = $1 AND kind = $2 AND lease_token = $3 AND lease_until > clock_timestamp()",
        ).bind(lease.operation).bind(self.key.kind.as_str()).bind(lease.token).bind(delay).bind(finished)
          .execute(&self.db).await.map_err(|_| PublicationError::Storage)?.rows_affected();
        if changed != 1 {
            return Err(PublicationError::Stale);
        }
        Ok(())
    }
}

fn retry_delay(attempts: i64) -> i32 {
    2_i32.pow(attempts.clamp(1, 10) as u32) + (rand::random::<u8>() % 8) as i32
}

#[derive(sqlx::FromRow)]
struct ObservationLease {
    operation: Uuid,
    token: Uuid,
    refresh: bool,
    recovery_target_nonce: Option<Vec<u8>>,
    recovery_target_ciphertext: Option<Vec<u8>>,
}

struct ProofSnapshot {
    unspent: i32,
    pending: i32,
    spent: i32,
}

impl ProofSnapshot {
    fn state(&self) -> &'static str {
        if self.spent > 0 && self.unspent == 0 && self.pending == 0 {
            "spent"
        } else if self.spent > 0 {
            "partially_spent"
        } else if self.pending > 0 {
            "pending"
        } else {
            "unspent"
        }
    }
}

impl<R: RelaySink> Publisher<R> {
    /// Observe one set of original proofs and refresh a delivery that is
    /// nearing the supported wallet's lookback boundary.
    pub async fn observe_one(
        &self,
        mint_status: &impl ProofStatus,
    ) -> Result<bool, PublicationError> {
        if self.key.kind != PublicationKind::Delivery {
            return Err(PublicationError::Configuration);
        }
        let token = Uuid::new_v4();
        let mut statement = sqlx::QueryBuilder::<sqlx::Postgres>::new(
            "WITH due AS (
                SELECT s.operation FROM personal_delivery_observation s
                JOIN personal_payment p ON p.operation = s.operation AND p.domain = $2
                WHERE s.next_observation_at <= clock_timestamp() AND s.state <> 'spent'
                    AND (s.check_until IS NULL OR s.check_until <= clock_timestamp())
                    ",
        );
        if self.delivery_fence.is_some() {
            statement.push(
                " AND p.owner = $3 AND p.name = $4 AND p.zap_event IS NULL
                    AND p.delivery_admitted_at >= to_timestamp($5::bigint)",
            );
        }
        statement.push(" ORDER BY s.next_observation_at, s.operation LIMIT 1 FOR UPDATE OF s SKIP LOCKED
             )
             UPDATE personal_delivery_observation s SET check_token = $1,
                 check_until = clock_timestamp() + interval '60 seconds'
             FROM due WHERE s.operation = due.operation
             RETURNING s.operation, s.check_token AS token, s.refresh_after <= clock_timestamp() AS refresh,
                 s.recovery_target_nonce, s.recovery_target_ciphertext",
        );
        let mut query = statement
            .build_query_as::<ObservationLease>()
            .bind(token)
            .bind(&self.domain);
        if let Some(fence) = &self.delivery_fence {
            query = query
                .bind(fence.owner.as_slice())
                .bind(&fence.name)
                .bind(fence.since);
        }
        let lease = query
            .fetch_optional(&self.db)
            .await
            .map_err(|_| PublicationError::Storage)?;
        let Some(lease) = lease else {
            return Ok(false);
        };
        match self.observe(&lease, mint_status).await {
            Ok(()) => Ok(true),
            Err(error) => {
                self.finish_observation(&lease, None, None).await?;
                Err(error)
            }
        }
    }

    async fn observe(
        &self,
        lease: &ObservationLease,
        mint_status: &impl ProofStatus,
    ) -> Result<(), PublicationError> {
        let (nonce, ciphertext): (Vec<u8>, Vec<u8>) = sqlx::query_as(
            "SELECT nonce, ciphertext FROM personal_publication_input WHERE operation = $1 AND kind = 'private_delivery'",
        ).bind(lease.operation).fetch_one(&self.db).await.map_err(|_| PublicationError::Storage)?;
        let input: PublicationInput =
            self.key
                .open(PUBLICATION_INPUT_AAD, lease.operation, ciphertext, nonce)?;
        let PublicationInput::Delivery {
            request,
            mint,
            proofs,
        } = input
        else {
            return Err(PublicationError::Invalid);
        };
        let origin = Url::parse(&mint).map_err(|_| PublicationError::Invalid)?;
        let states = checked_proofs(mint_status, &origin, &proofs)
            .await
            .map_err(|_| PublicationError::Invalid)?;
        let mut snapshot = ProofSnapshot {
            unspent: 0,
            pending: 0,
            spent: 0,
        };
        let mut unspent = Vec::new();
        for (state, proof) in states.into_iter().zip(proofs) {
            match state {
                SpendState::Unspent => {
                    snapshot.unspent += 1;
                    unspent.push(proof);
                }
                SpendState::Pending => snapshot.pending += 1,
                SpendState::Spent => snapshot.spent += 1,
            }
        }
        let fresh = if lease.refresh && !unspent.is_empty() {
            let request = match (
                &lease.recovery_target_nonce,
                &lease.recovery_target_ciphertext,
            ) {
                (Some(nonce), Some(ciphertext)) => self.key.open(
                    RECOVERY_TARGET_AAD,
                    lease.operation,
                    ciphertext.clone(),
                    nonce.clone(),
                )?,
                (None, None) => request,
                _ => return Err(PublicationError::Invalid),
            };
            Some(
                PublicationInput::Delivery {
                    request,
                    mint,
                    proofs: unspent,
                }
                .event(&self.signing, &self.relays, None)
                .await?,
            )
        } else {
            None
        };
        self.finish_observation(lease, Some(snapshot), fresh).await
    }

    async fn finish_observation(
        &self,
        lease: &ObservationLease,
        snapshot: Option<ProofSnapshot>,
        fresh: Option<(Event, Vec<Url>)>,
    ) -> Result<(), PublicationError> {
        let state = snapshot.as_ref().map_or("unknown", ProofSnapshot::state);
        let mut tx = self
            .db
            .begin()
            .await
            .map_err(|_| PublicationError::Storage)?;
        let held = sqlx::query(
            "UPDATE personal_delivery_observation SET state = $3, observed_at = clock_timestamp(),
               check_token = NULL, check_until = NULL, next_observation_at =
               clock_timestamp() + CASE WHEN $3 IN ('unknown', 'pending', 'partially_spent')
                                THEN interval '1 minute' ELSE interval '5 minutes' END,
               unspent_count = $4, pending_count = $5, spent_count = $6
             WHERE operation = $1 AND check_token = $2 AND check_until > clock_timestamp()",
        )
        .bind(lease.operation)
        .bind(lease.token)
        .bind(state)
        .bind(snapshot.as_ref().map(|s| s.unspent))
        .bind(snapshot.as_ref().map(|s| s.pending))
        .bind(snapshot.as_ref().map(|s| s.spent))
        .execute(&mut *tx)
        .await
        .map_err(|_| PublicationError::Storage)?;
        if held.rows_affected() != 1 {
            return Err(PublicationError::Stale);
        }
        if state == "spent" || fresh.is_some() {
            let idle: bool = sqlx::query_scalar(
                "SELECT lease_until IS NULL OR lease_until <= clock_timestamp() FROM personal_payment_job
                 WHERE operation = $1 AND kind = 'private_delivery' FOR UPDATE",
            ).bind(lease.operation).fetch_one(&mut *tx).await.map_err(|_| PublicationError::Storage)?;
            if idle {
                if let Some((event, relays)) = fresh {
                    self.rotate(&mut tx, lease.operation, event, relays).await?;
                } else {
                    sqlx::query(
                        "UPDATE personal_payment_job SET lease_token = NULL, lease_until = NULL,
                           finished_at = COALESCE(finished_at, clock_timestamp())
                         WHERE operation = $1 AND kind = 'private_delivery'",
                    )
                    .bind(lease.operation)
                    .execute(&mut *tx)
                    .await
                    .map_err(|_| PublicationError::Storage)?;
                }
            }
        }
        tx.commit().await.map_err(|_| PublicationError::Storage)
    }

    async fn rotate(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        operation: Uuid,
        event: Event,
        relays: Vec<Url>,
    ) -> Result<(), PublicationError> {
        let (nonce, ciphertext) =
            self.key
                .seal(b"cas-publication-envelope-v1", operation, &event)?;
        sqlx::query(
            "INSERT INTO personal_delivery_history
               (operation, generation, event_id, nonce, ciphertext, created_at, relay_attempts)
             SELECT p.operation, p.generation, p.event_id, p.nonce, p.ciphertext, p.created_at,
               COALESCE((SELECT jsonb_agg(to_jsonb(r) ORDER BY r.relay) FROM personal_publication_relay r
                         WHERE r.operation = p.operation AND r.kind = p.kind), '[]'::jsonb)
             FROM personal_publication p WHERE p.operation = $1 AND p.kind = 'private_delivery'",
        ).bind(operation).execute(&mut **tx).await.map_err(|_| PublicationError::Storage)?;
        sqlx::query("DELETE FROM personal_publication_relay WHERE operation = $1 AND kind = 'private_delivery'")
            .bind(operation).execute(&mut **tx).await.map_err(|_| PublicationError::Storage)?;
        sqlx::query(
            "INSERT INTO personal_publication (operation, kind, event_id, nonce, ciphertext)
             VALUES ($1, 'private_delivery', $2, $3, $4)
             ON CONFLICT (operation, kind) DO UPDATE
             SET generation = personal_publication.generation + 1, event_id = EXCLUDED.event_id,
                nonce = EXCLUDED.nonce, ciphertext = EXCLUDED.ciphertext,
                created_at = EXCLUDED.created_at",
        )
        .bind(operation)
        .bind(event.id.as_bytes().as_slice())
        .bind(nonce.as_slice())
        .bind(ciphertext)
        .execute(&mut **tx)
        .await
        .map_err(|_| PublicationError::Storage)?;
        for relay in relays {
            sqlx::query(
                "INSERT INTO personal_publication_relay (operation, kind, relay) VALUES ($1, 'private_delivery', $2)",
            ).bind(operation).bind(relay.as_str()).execute(&mut **tx).await.map_err(|_| PublicationError::Storage)?;
        }
        sqlx::query(
            "UPDATE personal_payment_job SET lease_token = NULL, lease_until = NULL, finished_at = NULL,
              next_attempt_at = clock_timestamp() WHERE operation = $1 AND kind = 'private_delivery'",
        ).bind(operation).execute(&mut **tx).await.map_err(|_| PublicationError::Storage)?;
        sqlx::query(
            "UPDATE personal_delivery_observation SET refresh_after = clock_timestamp() + interval '4 days' WHERE operation = $1",
        ).bind(operation).execute(&mut **tx).await.map_err(|_| PublicationError::Storage)?;
        Ok(())
    }
}
