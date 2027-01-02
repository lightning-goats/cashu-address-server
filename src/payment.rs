//! Durable personal payment admission. The mint and journal adapters own remote
//! authentication and are required before any public invoice can be exposed.

use std::sync::Arc;

use futures_util::TryStreamExt;
use lightning_invoice::Currency;
use ring::aead::{self, Aad, LessSafeKey, Nonce};
use secp256k1::PublicKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    enrollment::{Enrollment, EnrollmentError},
    invoice::{InvoiceTerms, VerifiedInvoice, verify_invoice, verify_recovery_invoice},
    issuance::{BlindSignature, ClaimPlan, Keyset},
    provider::RecoveryQuoteReply,
    publication::{PUBLICATION_INPUT_AAD, PublicationInput, PublicationKey, PublicationKind},
};

#[derive(Debug, PartialEq, Eq)]
pub enum PaymentError {
    Terms,
    Unavailable,
    Conflict,
    Durability,
    Storage,
}

pub struct PaymentStore {
    db: PgPool,
    enrollment: Arc<Enrollment>,
    key_id: String,
    key: LessSafeKey,
    delivery: Option<PublicationKey>,
    receipt: Option<(PublicationKey, secp256k1::XOnlyPublicKey)>,
    legacy_receipt_signer: Option<secp256k1::XOnlyPublicKey>,
}

impl PaymentStore {
    pub(crate) async fn database_available(&self) -> bool {
        sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(&self.db)
            .await
            .is_ok_and(|value| value == 1)
    }
}

pub struct PaymentIntent<'a> {
    pub operation: Uuid,
    pub name: &'a str,
    pub amount_msat: u64,
    pub exact_description: &'a str,
    /// Only use an event ID returned by authenticated NIP-57 validation.
    pub verified_zap: Option<[u8; 32]>,
}

#[derive(sqlx::FromRow)]
struct PaymentRow {
    operation: Uuid,
    name: String,
    amount_msat: i64,
    description_hash: Vec<u8>,
    zap_event: Option<Vec<u8>>,
    journal_key_id: String,
    journal_nonce: Vec<u8>,
    encrypted_capsule: Vec<u8>,
    journal_digest: Vec<u8>,
    journaled: bool,
    restore_only: bool,
}

// Stored under the existing authenticated journal envelope alongside the
// operation, owner, address, immutable request and exact blinded outputs.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GuestAdmission {
    version: u8,
    admitted_us: i64,
    since: i64,
}

#[derive(Serialize, Deserialize)]
struct JournalCapsule {
    operation: Uuid,
    domain: String,
    name: String,
    owner: [u8; 32],
    route_version: i64,
    request: String,
    mint: String,
    amount_msat: u64,
    exact_description: String,
    zap_event: Option<[u8; 32]>,
    #[serde(default)]
    receipt_signer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    guest: Option<GuestAdmission>,
    plan: ClaimPlan,
}

#[derive(Default, Serialize)]
pub struct ReceiptKeyStatus {
    pub pending_quotes: u64,
    pub unpaid_current: u64,
    pub unpaid_expired: u64,
    pub paid_unfinished: u64,
    pub unknown_signer: u64,
    pub conflicting_handoff: u64,
    pub unreadable_handoff: u64,
    pub safe_to_retire: bool,
}

pub struct MintInvoicePolicy {
    pub signer: PublicKey,
    pub currency: Currency,
    pub now: u64,
    pub max_lifetime: u64,
}

pub struct PreparedPayment {
    capsule: JournalCapsule,
    record: JournalRecord,
    journaled: bool,
    restore_only: bool,
}

/// Store the complete record, including key ID and nonce, at the recovery site.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JournalRecord {
    pub operation: Uuid,
    pub key_id: String,
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}

impl JournalRecord {
    pub fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"cas-personal-payment-record-v1");
        hash.update(self.operation.as_bytes());
        hash.update((self.key_id.len() as u32).to_be_bytes());
        hash.update(self.key_id.as_bytes());
        hash.update(self.nonce);
        hash.update(&self.ciphertext);
        hash.finalize().into()
    }
}

impl PreparedPayment {
    pub fn operation(&self) -> Uuid {
        self.capsule.operation
    }
    pub fn journal_record(&self) -> &JournalRecord {
        &self.record
    }

    pub fn claim_plan(&self) -> Result<&ClaimPlan, PaymentError> {
        if !self.journaled {
            return Err(PaymentError::Durability);
        }
        Ok(&self.capsule.plan)
    }
}

impl PaymentStore {
    pub fn new(
        db: PgPool,
        enrollment: Arc<Enrollment>,
        key_id: String,
        key: &[u8; 32],
    ) -> Result<Self, PaymentError> {
        if !crate::recovery::valid_journal_key_id(&key_id) {
            return Err(PaymentError::Terms);
        }
        let key =
            aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| PaymentError::Terms)?;
        Ok(Self {
            db,
            enrollment,
            key_id,
            key: LessSafeKey::new(key),
            delivery: None,
            receipt: None,
            legacy_receipt_signer: None,
        })
    }

    pub fn with_publication(
        mut self,
        delivery: PublicationKey,
        receipt: Option<(PublicationKey, secp256k1::XOnlyPublicKey)>,
    ) -> Result<Self, PaymentError> {
        if delivery.kind() != PublicationKind::Delivery
            || receipt
                .as_ref()
                .is_some_and(|(key, _)| key.kind() != PublicationKind::Receipt)
        {
            return Err(PaymentError::Terms);
        }
        self.delivery = Some(delivery);
        self.receipt = receipt;
        Ok(self)
    }

    pub fn with_legacy_receipt_signer(mut self, signer: Option<secp256k1::XOnlyPublicKey>) -> Self {
        self.legacy_receipt_signer = signer;
        self
    }

    /// During an admission pause, return only a previously recorded invoice
    /// for identical committed terms. No provider call is necessary.
    pub async fn prior_invoice(
        &self,
        intent: &PaymentIntent<'_>,
        now: u64,
    ) -> Result<Option<String>, PaymentError> {
        let Some(row) = self.find_existing(intent).await? else {
            return Ok(None);
        };
        let stored = self.reopen(row, intent)?;
        sqlx::query_scalar(
            "SELECT invoice FROM personal_payment WHERE operation = $1 AND domain = $2
              AND invoice_expires_at > $3 AND invoice IS NOT NULL",
        )
        .bind(stored.operation())
        .bind(self.enrollment.domain())
        .bind(i64::try_from(now).map_err(|_| PaymentError::Terms)?)
        .fetch_optional(&self.db)
        .await
        .map_err(|_| PaymentError::Storage)
    }

    pub async fn recipient(&self, name: &str) -> Result<secp256k1::XOnlyPublicKey, PaymentError> {
        let route = self
            .enrollment
            .payment_route(name)
            .await
            .map_err(|error| match error {
                EnrollmentError::AddressUnavailable => PaymentError::Unavailable,
                _ => PaymentError::Storage,
            })?;
        secp256k1::XOnlyPublicKey::from_byte_array(route.owner).map_err(|_| PaymentError::Storage)
    }

    pub async fn prepare(
        &self,
        intent: PaymentIntent<'_>,
        keyset: &Keyset,
    ) -> Result<PreparedPayment, PaymentError> {
        if intent.operation.is_nil()
            || intent.amount_msat > 1_000_000_000
            || intent.amount_msat < 1000
            || !intent.amount_msat.is_multiple_of(1000)
            || intent.exact_description.is_empty()
            || intent.exact_description.len() > 8192
        {
            return Err(PaymentError::Terms);
        }
        if let Some(row) = self.find_existing(&intent).await? {
            return self.reopen(row, &intent);
        }
        let receipt_signer = if intent.verified_zap.is_some() {
            Some(
                self.receipt
                    .as_ref()
                    .ok_or(PaymentError::Unavailable)?
                    .1
                    .to_string(),
            )
        } else {
            None
        };
        let route =
            self.enrollment
                .payment_route(intent.name)
                .await
                .map_err(|error| match error {
                    EnrollmentError::AddressUnavailable => PaymentError::Unavailable,
                    _ => PaymentError::Storage,
                })?;
        let plan = ClaimPlan::prepare(
            intent.amount_msat / 1000,
            route.request.spending_key(),
            keyset,
        )
        .map_err(|_| PaymentError::Terms)?;
        let fee = plan.redemption_fee();
        let mut capsule = JournalCapsule {
            operation: intent.operation,
            domain: route.domain,
            name: intent.name.into(),
            owner: route.owner,
            route_version: route.version,
            request: route.request.direct_request().into(),
            mint: route.mint.into(),
            amount_msat: intent.amount_msat,
            exact_description: intent.exact_description.into(),
            zap_event: intent.verified_zap,
            receipt_signer,
            guest: None,
            plan,
        };
        let terms_hash = Sha256::digest(intent.exact_description.as_bytes());
        let mut tx = self.db.begin().await.map_err(|_| PaymentError::Storage)?;
        // Serialize with wallet rotation, suspension, and address activation changes.
        let active: Option<bool> = sqlx::query_scalar(
            "SELECT u.suspended_at IS NULL AND EXISTS (
                SELECT 1 FROM payable_address p WHERE p.domain = a.domain AND p.name = a.name
             ) FROM address a
             JOIN account u ON u.pubkey = a.owner WHERE a.domain = $1 AND a.name = $2
             AND a.owner = $3 FOR SHARE OF a, u",
        )
        .bind(&capsule.domain)
        .bind(&capsule.name)
        .bind(capsule.owner.as_slice())
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| PaymentError::Storage)?;
        let latest: Option<i64> = sqlx::query_scalar(
            "SELECT max(version) FROM wallet_route WHERE owner = $1 AND domain = $2",
        )
        .bind(capsule.owner.as_slice())
        .bind(&capsule.domain)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| PaymentError::Storage)?;
        if active != Some(true) || latest != Some(capsule.route_version) {
            return Err(PaymentError::Unavailable);
        }

        // Take the admission instant only after rotation and suspension are serialized.
        let mut automatic = None;
        if let Some(guest) = self.enrollment.guest.as_ref()
            && (guest.owns(&capsule.owner) || guest.alias == capsule.name)
        {
            if !guest.matches(&capsule.owner, &capsule.name) {
                return Err(PaymentError::Conflict);
            }
            let primary: i64 = sqlx::query_scalar(
                "SELECT r.version FROM wallet_route r JOIN address a USING (domain,owner)
                 WHERE a.domain=$1 AND a.name=$2 AND a.owner=$3
                 ORDER BY r.version DESC LIMIT 1",
            )
            .bind(&capsule.domain)
            .bind(&guest.incumbent_alias)
            .bind(guest.incumbent.to_byte_array().as_slice())
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| PaymentError::Storage)?
            .ok_or(PaymentError::Unavailable)?;
            let original = self
                .enrollment
                .original_route(&mut tx, &guest.incumbent.to_byte_array(), primary)
                .await
                .map_err(|_| PaymentError::Unavailable)?;
            if !guest.independent(&route.request, &original) {
                return Err(PaymentError::Conflict);
            }
            let admitted_us: i64 = sqlx::query_scalar(
                "SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint",
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| PaymentError::Storage)?;
            if admitted_us < guest.since * 1_000_000 {
                return Err(PaymentError::Unavailable);
            }
            capsule.guest = Some(GuestAdmission {
                version: 1,
                admitted_us,
                since: guest.since,
            });
            // Only this original, serialized admission may authorize browser
            // collection. Recovery retains the manual envelope independently.
            if capsule.zap_event.is_none()
                && let Some(aad) = guest.automatic_aad(
                    &capsule.domain,
                    admitted_us,
                    capsule.route_version,
                    capsule.amount_msat as i64,
                )
            {
                let delivery = self.delivery.as_ref().ok_or(PaymentError::Unavailable)?;
                let (nonce, seal) = delivery
                    .seal(&aad, capsule.operation, &())
                    .map_err(|_| PaymentError::Storage)?;
                automatic = Some((guest.automatic_since, nonce, seal));
            }
        }
        let record = self.seal(&capsule)?;
        let digest = record.digest();
        let inserted = sqlx::query(
            "INSERT INTO personal_payment
             (operation, domain, name, owner, route_version, mint, amount_msat, keyset_id, redemption_fee,
              description_hash, zap_event, journal_key_id, journal_nonce, encrypted_capsule, journal_digest,
              delivery_admitted_at, guest_admitted_us, guest_since, guest_auto_since)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,
                     CASE WHEN $16::bigint IS NULL THEN clock_timestamp() END, $16, $17, $18)
             ON CONFLICT DO NOTHING",
        ).bind(intent.operation).bind(&capsule.domain).bind(&capsule.name).bind(capsule.owner.as_slice())
          .bind(capsule.route_version).bind(&capsule.mint).bind(intent.amount_msat as i64)
          .bind(&keyset.id).bind(fee as i64).bind(terms_hash.as_slice())
          .bind(intent.verified_zap.as_ref().map(<[u8; 32]>::as_slice))
          .bind(&record.key_id).bind(record.nonce.as_slice()).bind(&record.ciphertext).bind(digest.as_slice())
          .bind(capsule.guest.as_ref().map(|a| a.admitted_us)).bind(capsule.guest.as_ref().map(|a| a.since))
          .bind(automatic.as_ref().and_then(|a| a.0))
          .execute(&mut *tx).await.map_err(|_| PaymentError::Storage)?;
        // Never recreate a lost permission on a retry, conflict or restore.
        if inserted.rows_affected() == 1
            && let Some((_, nonce, seal)) = automatic
        {
            sqlx::query("INSERT INTO guest_automatic_permission (operation,guest_auto_nonce,guest_auto_seal)
                         VALUES ($1,$2,$3)")
                .bind(capsule.operation)
                .bind(nonce.as_slice())
                .bind(seal)
                .execute(&mut *tx)
                .await
                .map_err(|_| PaymentError::Storage)?;
        }
        tx.commit().await.map_err(|_| PaymentError::Storage)?;
        if inserted.rows_affected() != 1 {
            let row = self
                .find_existing(&intent)
                .await?
                .ok_or(PaymentError::Conflict)?;
            return self.reopen(row, &intent);
        }
        Ok(PreparedPayment {
            capsule,
            record,
            journaled: false,
            restore_only: false,
        })
    }

    async fn find_existing(
        &self,
        intent: &PaymentIntent<'_>,
    ) -> Result<Option<PaymentRow>, PaymentError> {
        let mut rows = sqlx::query_as::<_, PaymentRow>(
            "SELECT operation, name, amount_msat, description_hash, zap_event, journal_key_id, journal_nonce,
                    encrypted_capsule, journal_digest, journal_confirmed_at IS NOT NULL AS journaled, restore_only
             FROM personal_payment WHERE domain = $1 AND (operation = $2 OR zap_event = $3)",
        ).bind(self.enrollment.domain()).bind(intent.operation)
          .bind(intent.verified_zap.as_ref().map(<[u8; 32]>::as_slice))
          .fetch_all(&self.db).await.map_err(|_| PaymentError::Storage)?;
        if rows.len() > 1 {
            return Err(PaymentError::Conflict);
        }
        Ok(rows.pop())
    }

    fn reopen(
        &self,
        row: PaymentRow,
        intent: &PaymentIntent<'_>,
    ) -> Result<PreparedPayment, PaymentError> {
        let expected = Sha256::digest(intent.exact_description.as_bytes());
        if row.name != intent.name
            || row.amount_msat != intent.amount_msat as i64
            || row.description_hash != expected.as_slice()
            || row.zap_event.as_deref() != intent.verified_zap.as_ref().map(<[u8; 32]>::as_slice)
        {
            return Err(PaymentError::Conflict);
        }
        let payment = self.open(row)?;
        let capsule = &payment.capsule;
        if capsule.name != intent.name
            || capsule.amount_msat != intent.amount_msat
            || capsule.exact_description != intent.exact_description
            || capsule.zap_event != intent.verified_zap
        {
            return Err(PaymentError::Durability);
        }
        Ok(payment)
    }

    fn open(&self, row: PaymentRow) -> Result<PreparedPayment, PaymentError> {
        let record = JournalRecord {
            operation: row.operation,
            key_id: row.journal_key_id,
            nonce: row
                .journal_nonce
                .try_into()
                .map_err(|_| PaymentError::Storage)?,
            ciphertext: row.encrypted_capsule,
        };
        if row.journal_digest != record.digest() {
            return Err(PaymentError::Durability);
        }
        self.decrypt_record(record, row.journaled, row.restore_only)
    }

    pub(crate) fn open_recovery_record(
        &self,
        record: JournalRecord,
    ) -> Result<PreparedPayment, PaymentError> {
        self.decrypt_record(record, true, false)
    }

    fn decrypt_record(
        &self,
        record: JournalRecord,
        journaled: bool,
        restore_only: bool,
    ) -> Result<PreparedPayment, PaymentError> {
        if record.operation.is_nil()
            || record.key_id != self.key_id
            || !(17..=65_536).contains(&record.ciphertext.len())
        {
            return Err(PaymentError::Durability);
        }
        let mut ciphertext = record.ciphertext.clone();
        let aad = journal_aad(record.operation, &record.key_id);
        let clear = self
            .key
            .open_in_place(
                Nonce::assume_unique_for_key(record.nonce),
                Aad::from(&aad),
                &mut ciphertext,
            )
            .map_err(|_| PaymentError::Durability)?;
        let capsule: JournalCapsule =
            serde_json::from_slice(clear).map_err(|_| PaymentError::Durability)?;
        if capsule.operation != record.operation
            || capsule.domain != self.enrollment.domain()
            || capsule.mint != self.enrollment.mint_origin().as_str()
        {
            return Err(PaymentError::Durability);
        }
        match (&capsule.guest, &self.enrollment.guest) {
            (Some(a), Some(g))
                if g.matches(&capsule.owner, &capsule.name)
                    && a.version == 1
                    && a.since == g.since
                    && a.admitted_us >= a.since * 1_000_000
                    && a.admitted_us <= 253_402_300_799_999_999 => {}
            (Some(_), _) => return Err(PaymentError::Conflict),
            (None, Some(g)) if g.owns(&capsule.owner) || capsule.name == g.alias => {
                return Err(PaymentError::Conflict);
            }
            (None, _) => {}
        }
        Ok(PreparedPayment {
            capsule,
            record,
            journaled,
            restore_only,
        })
    }

    fn seal(&self, capsule: &JournalCapsule) -> Result<JournalRecord, PaymentError> {
        let nonce = rand::random();
        let aad = journal_aad(capsule.operation, &self.key_id);
        let mut ciphertext = serde_json::to_vec(capsule).map_err(|_| PaymentError::Storage)?;
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(&aad),
                &mut ciphertext,
            )
            .map_err(|_| PaymentError::Storage)?;
        Ok(JournalRecord {
            operation: capsule.operation,
            key_id: self.key_id.clone(),
            nonce,
            ciphertext,
        })
    }

    /// Accept only an authenticated recovery-site acknowledgment after its durable write.
    /// This method is for the private journal worker, with no public HTTP route.
    pub async fn confirm_journal(
        &self,
        payment: &mut PreparedPayment,
        ack: [u8; 32],
    ) -> Result<(), PaymentError> {
        if ack != payment.record.digest() {
            return Err(PaymentError::Durability);
        }
        let changed = sqlx::query(
            "UPDATE personal_payment SET journal_confirmed_at = COALESCE(journal_confirmed_at, clock_timestamp())
             WHERE operation = $1 AND journal_digest = $2",
        ).bind(payment.operation()).bind(ack.as_slice()).execute(&self.db).await.map_err(|_| PaymentError::Storage)?;
        if changed.rows_affected() != 1 {
            return Err(PaymentError::Durability);
        }
        payment.journaled = true;
        Ok(())
    }

    pub async fn record_invoice(
        &self,
        payment: &PreparedPayment,
        quote: &str,
        encoded: &str,
        policy: MintInvoicePolicy,
    ) -> Result<VerifiedInvoice, PaymentError> {
        payment.claim_plan()?;
        if quote != format!("cas-{}", payment.operation()) {
            return Err(PaymentError::Terms);
        }
        let verified = verify_invoice(
            encoded,
            InvoiceTerms {
                amount_msat: payment.capsule.amount_msat,
                description: payment.capsule.exact_description.as_bytes(),
                currency: policy.currency,
                mint_invoice_key: policy.signer,
                current_time: policy.now,
                maximum_lifetime: policy.max_lifetime,
            },
        )
        .map_err(|_| PaymentError::Terms)?;
        let expires = i64::try_from(verified.expires_at).map_err(|_| PaymentError::Terms)?;
        let mut tx = self.db.begin().await.map_err(|_| PaymentError::Storage)?;
        let changed = sqlx::query(
            "UPDATE personal_payment SET quote_id = $2, invoice = $3, payment_hash = $4, invoice_expires_at = $5
             WHERE operation = $1 AND domain = $6 AND journal_digest = $7 AND journal_confirmed_at IS NOT NULL AND (invoice IS NULL OR
                (quote_id = $2 AND invoice = $3 AND payment_hash = $4 AND invoice_expires_at = $5))",
        )
        .bind(payment.operation())
        .bind(quote)
        .bind(encoded)
        .bind(verified.payment_hash.as_slice())
        .bind(expires)
        .bind(self.enrollment.domain())
        .bind(payment.record.digest().as_slice())
          .execute(&mut *tx).await.map_err(|_| PaymentError::Storage)?;
        if changed.rows_affected() != 1 {
            return Err(PaymentError::Conflict);
        }
        if payment.capsule.zap_event.is_some()
            && !self.enqueue_receipt(&mut tx, payment, encoded).await?
        {
            return Err(PaymentError::Durability);
        }
        tx.commit().await.map_err(|_| PaymentError::Storage)?;
        Ok(verified)
    }

    pub(crate) async fn import_recovery_invoice(
        &self,
        payment: &PreparedPayment,
        recovered: &RecoveryQuoteReply,
        policy: MintInvoicePolicy,
    ) -> Result<(), PaymentError> {
        let capsule = &payment.capsule;
        let reply = &recovered.quote;
        let plan = payment.claim_plan()?;
        let keyset = &plan.outputs().next().ok_or(PaymentError::Durability)?.id;
        let verified = verify_recovery_invoice(
            &reply.request,
            InvoiceTerms {
                amount_msat: capsule.amount_msat,
                description: capsule.exact_description.as_bytes(),
                currency: policy.currency,
                mint_invoice_key: policy.signer,
                current_time: policy.now,
                maximum_lifetime: policy.max_lifetime,
            },
            recovered.settled_at,
        )
        .map_err(|_| PaymentError::Terms)?;
        if reply.payment_hash != hex::encode(verified.payment_hash) {
            return Err(PaymentError::Conflict);
        }
        let expires = i64::try_from(verified.expires_at).map_err(|_| PaymentError::Terms)?;
        let settled_at = recovered
            .settled_at
            .map(i64::try_from)
            .transpose()
            .map_err(|_| PaymentError::Terms)?;
        let record = payment.journal_record();
        let mut tx = self.db.begin().await.map_err(|_| PaymentError::Storage)?;
        if capsule.guest.is_some() {
            let original = self
                .enrollment
                .original_route(&mut tx, &capsule.owner, capsule.route_version)
                .await
                .map_err(|_| PaymentError::Conflict)?;
            if original.direct_request() != capsule.request
                || !plan.locked_to(original.spending_key())
                || plan.face_value().checked_mul(1000) != Some(capsule.amount_msat)
            {
                return Err(PaymentError::Conflict);
            }
        }
        let already_restore_only: Option<bool> = sqlx::query_scalar(
            "SELECT restore_only FROM personal_payment WHERE operation = $1 FOR UPDATE",
        )
        .bind(capsule.operation)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| PaymentError::Storage)?;
        let inserted = sqlx::query(
            "INSERT INTO personal_payment
                (operation, domain, name, owner, route_version, mint, amount_msat, keyset_id,
                 redemption_fee, description_hash, zap_event, journal_key_id, journal_nonce,
                 encrypted_capsule, journal_digest, journal_confirmed_at,
                 quote_id, invoice, payment_hash, invoice_expires_at, restore_only, guest_admitted_us, guest_since)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,clock_timestamp(),
                     $16,$17,$18,$19,$20,$22,$23)
             ON CONFLICT (operation) DO UPDATE SET
                journal_confirmed_at = COALESCE(personal_payment.journal_confirmed_at, EXCLUDED.journal_confirmed_at),
                quote_id = EXCLUDED.quote_id, invoice = EXCLUDED.invoice,
                payment_hash = EXCLUDED.payment_hash, invoice_expires_at = EXCLUDED.invoice_expires_at,
                restore_only = personal_payment.restore_only OR EXCLUDED.restore_only
             WHERE personal_payment.domain = EXCLUDED.domain
               AND personal_payment.journal_digest = EXCLUDED.journal_digest
               AND (personal_payment.owner, personal_payment.name, personal_payment.route_version,
                    personal_payment.mint, personal_payment.amount_msat, personal_payment.keyset_id,
                    personal_payment.redemption_fee,personal_payment.description_hash,
                    personal_payment.journal_key_id, personal_payment.journal_nonce,personal_payment.encrypted_capsule)
                 = (EXCLUDED.owner, EXCLUDED.name, EXCLUDED.route_version, EXCLUDED.mint,
                    EXCLUDED.amount_msat, EXCLUDED.keyset_id, EXCLUDED.redemption_fee,
                    EXCLUDED.description_hash, EXCLUDED.journal_key_id, EXCLUDED.journal_nonce,
                    EXCLUDED.encrypted_capsule)
               AND personal_payment.zap_event IS NOT DISTINCT FROM EXCLUDED.zap_event
               AND personal_payment.guest_since IS NOT DISTINCT FROM EXCLUDED.guest_since
               AND personal_payment.guest_admitted_us IS NOT DISTINCT FROM EXCLUDED.guest_admitted_us
               AND (personal_payment.invoice IS NULL OR
                   (personal_payment.quote_id, personal_payment.invoice,
                    personal_payment.payment_hash, personal_payment.invoice_expires_at) =
                   (EXCLUDED.quote_id, EXCLUDED.invoice, EXCLUDED.payment_hash, EXCLUDED.invoice_expires_at))
               AND (personal_payment.paid_at IS NULL OR ($21::bigint IS NOT NULL AND
                     (EXCLUDED.guest_since IS NULL OR personal_payment.paid_at = to_timestamp($21::double precision))))",
        )
        .bind(capsule.operation)
        .bind(&capsule.domain)
        .bind(&capsule.name)
        .bind(capsule.owner.as_slice())
        .bind(capsule.route_version)
        .bind(&capsule.mint)
        .bind(capsule.amount_msat as i64)
        .bind(keyset)
        .bind(plan.redemption_fee() as i64)
        .bind(payment.description_hash().as_slice())
        .bind(capsule.zap_event.as_ref().map(<[u8; 32]>::as_slice))
        .bind(&record.key_id)
        .bind(record.nonce.as_slice())
        .bind(&record.ciphertext)
        .bind(record.digest().as_slice())
        .bind(&reply.quote)
        .bind(&reply.request)
        .bind(verified.payment_hash.as_slice())
        .bind(expires)
        // A recovered guest row never authorizes an issuance PUT. An
        // unissued obligation remains on hold for operator reconciliation.
        .bind(recovered.issued || capsule.guest.is_some())
        .bind(settled_at)
        .bind(capsule.guest.as_ref().map(|a| a.admitted_us))
        .bind(capsule.guest.as_ref().map(|a| a.since))
        .execute(&mut *tx)
        .await
        .map_err(|error| match error.as_database_error() {
            Some(db) if db.is_foreign_key_violation() || db.is_unique_violation() => {
                PaymentError::Conflict
            }
            _ => PaymentError::Storage,
        })?;
        if inserted.rows_affected() != 1 {
            return Err(PaymentError::Conflict);
        }
        if capsule.guest.is_some() {
            let busy: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM personal_payment_job
                 WHERE operation=$1 AND lease_token IS NOT NULL AND finished_at IS NULL)",
            )
            .bind(capsule.operation)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| PaymentError::Storage)?;
            if busy {
                return Err(PaymentError::Conflict);
            }
            sqlx::query(
                "UPDATE personal_payment_job SET next_attempt_at='infinity'
                 WHERE operation=$1 AND kind IN ('private_delivery','zap_receipt') AND finished_at IS NULL"
            ).bind(capsule.operation).execute(&mut *tx).await.map_err(|_|PaymentError::Storage)?;
        }
        self.enqueue_receipt(&mut tx, payment, &reply.request)
            .await?;
        if capsule.guest.is_none()
            && recovered.issued
            && self.delivery.is_some()
            && already_restore_only != Some(true)
        {
            sqlx::query(
                "INSERT INTO personal_delivery_observation (operation, refresh_after)
                 SELECT operation, clock_timestamp() FROM personal_issuance WHERE operation = $1
                 ON CONFLICT (operation) DO UPDATE SET refresh_after = EXCLUDED.refresh_after,
                    next_observation_at = EXCLUDED.next_observation_at
                 WHERE personal_delivery_observation.state <> 'spent'",
            )
            .bind(capsule.operation)
            .execute(&mut *tx)
            .await
            .map_err(|_| PaymentError::Storage)?;
        }
        tx.commit().await.map_err(|_| PaymentError::Storage)?;
        if settled_at.is_some() {
            self.record_paid_at(
                capsule.operation,
                &reply.quote,
                verified.payment_hash,
                settled_at,
            )
            .await?;
        }
        Ok(())
    }

    /// Call after authenticated mint confirmation. Preserve late settlement and
    /// enqueue each logical job in the same database transaction.
    pub async fn record_paid(
        &self,
        operation: Uuid,
        quote: &str,
        hash: [u8; 32],
    ) -> Result<(), PaymentError> {
        self.record_paid_at(operation, quote, hash, None).await
    }

    pub(crate) async fn record_paid_at(
        &self,
        operation: Uuid,
        quote: &str,
        hash: [u8; 32],
        settled_at: Option<i64>,
    ) -> Result<(), PaymentError> {
        let mut tx = self.db.begin().await.map_err(|_| PaymentError::Storage)?;
        let job_flags: Option<(bool, bool)> = sqlx::query_as(
            "UPDATE personal_payment SET paid_at = COALESCE(paid_at, to_timestamp($5::bigint::double precision), clock_timestamp())
             WHERE operation = $1 AND quote_id = $2 AND payment_hash = $3 AND domain = $4
             RETURNING zap_event IS NOT NULL, guest_since IS NOT NULL AND restore_only",
        ).bind(operation).bind(quote).bind(hash.as_slice()).bind(self.enrollment.domain())
          .bind(settled_at).fetch_optional(&mut *tx)
          .await.map_err(|_| PaymentError::Storage)?;
        let (zap, hold) = job_flags.ok_or(PaymentError::Conflict)?;
        sqlx::query(
            "INSERT INTO personal_payment_job (operation, kind, next_attempt_at)
             SELECT $1, kind, CASE WHEN $3 AND kind='zap_receipt' THEN 'infinity'::timestamptz ELSE clock_timestamp() END
             FROM (VALUES ('issue', true), ('zap_receipt', $2)) AS jobs(kind, enabled)
             WHERE enabled ON CONFLICT DO NOTHING",
        ).bind(operation).bind(zap).bind(hold).execute(&mut *tx).await.map_err(|_| PaymentError::Storage)?;
        tx.commit().await.map_err(|_| PaymentError::Storage)
    }

    async fn enqueue_receipt(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        payment: &PreparedPayment,
        invoice: &str,
    ) -> Result<bool, PaymentError> {
        let capsule = &payment.capsule;
        let (Some(zap_id), Some((key, _))) = (capsule.zap_event, self.receipt.as_ref()) else {
            return Ok(false);
        };
        let Some(receipt_key) = self.frozen_receipt_signer(capsule) else {
            return Ok(false);
        };
        key.enqueue(
            tx,
            capsule.operation,
            &PublicationInput::Receipt {
                raw: capsule.exact_description.clone(),
                invoice: invoice.to_owned(),
                ts: None,
                zap_id,
                receipt_key: receipt_key.to_string(),
            },
        )
        .await
        .map_err(|_| PaymentError::Storage)?;
        Ok(true)
    }

    fn frozen_receipt_signer(&self, capsule: &JournalCapsule) -> Option<secp256k1::XOnlyPublicKey> {
        if let Some(key) = &capsule.receipt_signer {
            return key.parse().ok();
        }
        let (event, _) = crate::nostr::Event::verify(capsule.exact_description.as_bytes())?;
        let legacy_tag = event
            .tags
            .iter()
            .find(|tag| tag.first().is_some_and(|name| name == "P"));
        match legacy_tag {
            Some(tag) => tag.get(1)?.parse().ok(),
            None => self.legacy_receipt_signer,
        }
    }

    pub async fn receipt_key_status(
        &self,
        signer: secp256k1::XOnlyPublicKey,
    ) -> Result<ReceiptKeyStatus, PaymentError> {
        #[derive(sqlx::FromRow)]
        struct Obligation {
            #[sqlx(flatten)]
            payment: PaymentRow,
            invoice: Option<String>,
            expired: bool,
            paid: bool,
            handoff_nonce: Option<Vec<u8>>,
            handoff_ciphertext: Option<Vec<u8>>,
        }
        let mut obligations = sqlx::query_as::<_, Obligation>(
            "SELECT p.operation, p.name, p.amount_msat, p.description_hash, p.zap_event, p.journal_key_id,
                    p.journal_nonce, p.encrypted_capsule, p.journal_digest,
                    p.journal_confirmed_at IS NOT NULL AS journaled, p.restore_only,
                    p.invoice, p.paid_at IS NOT NULL AS paid,
                    coalesce(p.invoice_expires_at <= extract(epoch FROM statement_timestamp()), false) AS expired,
                    h.nonce AS handoff_nonce, h.ciphertext AS handoff_ciphertext
             FROM personal_payment p
             LEFT JOIN personal_payment_job j ON j.operation = p.operation AND j.kind = 'zap_receipt'
             LEFT JOIN cas_open_receipt_handoffs h ON h.operation = p.operation
             WHERE p.domain = $1 AND p.zap_event IS NOT NULL
               AND (p.paid_at IS NULL OR j.finished_at IS NULL)",
        ).bind(self.enrollment.domain()).fetch(&self.db);
        let mut status = ReceiptKeyStatus {
            safe_to_retire: true,
            ..ReceiptKeyStatus::default()
        };
        while let Some(row) = obligations
            .try_next()
            .await
            .map_err(|_| PaymentError::Storage)?
        {
            let operation = row.payment.operation;
            let payment = self.open(row.payment).ok();
            let expected = payment
                .as_ref()
                .and_then(|payment| self.frozen_receipt_signer(&payment.capsule));
            if row.handoff_ciphertext.is_some() || row.handoff_nonce.is_some() {
                let handoff = self
                    .receipt
                    .as_ref()
                    .zip(row.handoff_ciphertext.zip(row.handoff_nonce))
                    .and_then(|((key, _), (ciphertext, nonce))| {
                        key.open::<PublicationInput>(
                            PUBLICATION_INPUT_AAD,
                            operation,
                            ciphertext,
                            nonce,
                        )
                        .ok()
                    });
                let Some(PublicationInput::Receipt {
                    raw,
                    invoice,
                    zap_id,
                    receipt_key,
                    ..
                }) = handoff
                else {
                    status.unreadable_handoff += 1;
                    status.safe_to_retire = false;
                    continue;
                };
                if payment.as_ref().is_some_and(|payment| {
                    payment.capsule.exact_description != raw
                        || payment.capsule.zap_event != Some(zap_id)
                }) || row.invoice.as_ref() != Some(&invoice)
                    || expected.is_some_and(|key| key.to_string() != receipt_key)
                {
                    status.conflicting_handoff += 1;
                    status.safe_to_retire = false;
                    continue;
                }
            }
            match expected {
                None => status.unknown_signer += 1,
                Some(key) if key != signer => continue,
                Some(_) if row.paid => status.paid_unfinished += 1,
                Some(_) if row.invoice.is_none() => status.pending_quotes += 1,
                Some(_) if row.expired => status.unpaid_expired += 1,
                Some(_) => status.unpaid_current += 1,
            }
            status.safe_to_retire = false;
        }
        Ok(status)
    }

    pub async fn reconcile_receipt(&self) -> Result<Option<bool>, PaymentError> {
        if self.receipt.is_none() {
            return Ok(None);
        }
        #[derive(sqlx::FromRow)]
        struct ReceiptRow {
            #[sqlx(flatten)]
            payment: PaymentRow,
            invoice: String,
        }
        let mut tx = self.db.begin().await.map_err(|_| PaymentError::Storage)?;
        let row: Option<ReceiptRow> = sqlx::query_as(
            "SELECT p.operation, p.name, p.amount_msat, p.description_hash, p.zap_event, p.journal_key_id,
                    p.journal_nonce, p.encrypted_capsule, p.journal_digest,
                    p.journal_confirmed_at IS NOT NULL AS journaled, p.restore_only, p.invoice
             FROM personal_payment_job j JOIN personal_payment p ON p.operation = j.operation
             WHERE p.domain = $1 AND p.invoice IS NOT NULL AND p.paid_at IS NOT NULL
               AND j.kind = 'zap_receipt' AND j.finished_at IS NULL AND j.next_attempt_at <= statement_timestamp()
               AND (j.lease_until IS NULL OR j.lease_until <= statement_timestamp())
               AND NOT EXISTS (SELECT 1 FROM personal_publication_input i
                   WHERE i.operation = j.operation AND i.kind = j.kind)
             ORDER BY j.next_attempt_at, j.operation LIMIT 1 FOR UPDATE OF j SKIP LOCKED",
        ).bind(self.enrollment.domain()).fetch_optional(&mut *tx).await.map_err(|_| PaymentError::Storage)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let operation = row.payment.operation;
        let reconciled = match self.open(row.payment) {
            Ok(payment) => {
                self.enqueue_receipt(&mut tx, &payment, &row.invoice)
                    .await?
            }
            Err(_) => false,
        };
        if !reconciled {
            sqlx::query(
                "UPDATE personal_payment_job SET next_attempt_at = statement_timestamp() + interval '5 minutes'
                 WHERE operation = $1 AND kind = 'zap_receipt'",
            ).bind(operation).execute(&mut *tx).await.map_err(|_| PaymentError::Storage)?;
        }
        tx.commit().await.map_err(|_| PaymentError::Storage)?;
        Ok(Some(reconciled))
    }
}

fn journal_aad(operation: Uuid, key_id: &str) -> Vec<u8> {
    let mut aad = b"cas-personal-payment-capsule-v1".to_vec();
    aad.extend(operation.as_bytes());
    aad.extend(key_id.as_bytes());
    aad
}

#[derive(Clone, Copy)]
pub enum PaymentJobKind {
    Issue,
    ZapReceipt,
    PrivateDelivery,
}

impl PaymentJobKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Issue => "issue",
            Self::ZapReceipt => "zap_receipt",
            Self::PrivateDelivery => "private_delivery",
        }
    }
}

pub struct PaymentLease {
    operation: Uuid,
    kind: PaymentJobKind,
    token: Uuid,
    attempts: u64,
}

impl PaymentLease {
    pub fn operation(&self) -> Uuid {
        self.operation
    }
    pub fn attempts(&self) -> u64 {
        self.attempts
    }
}

impl PaymentStore {
    /// Atomically lease one due job. Workers may share a queue across processes.
    pub async fn lease(&self, kind: PaymentJobKind) -> Result<Option<PaymentLease>, PaymentError> {
        let token = Uuid::new_v4();
        let row: Option<(Uuid, i64)> = sqlx::query_as(
            "WITH due AS (
                SELECT j.operation, j.kind FROM personal_payment_job j JOIN personal_payment p
                    ON p.operation = j.operation AND p.domain = $3
                WHERE kind = $1 AND next_attempt_at <= clock_timestamp() AND finished_at IS NULL
                    AND (lease_until IS NULL OR lease_until <= clock_timestamp())
                ORDER BY next_attempt_at, j.operation LIMIT 1 FOR UPDATE OF j SKIP LOCKED
             )
             UPDATE personal_payment_job j SET lease_token = $2,
                 lease_until = clock_timestamp() + interval '60 seconds', attempts = j.attempts + 1
             FROM due WHERE j.operation = due.operation AND j.kind = due.kind
             RETURNING j.operation, j.attempts",
        )
        .bind(kind.as_str())
        .bind(token)
        .bind(self.enrollment.domain())
        .fetch_optional(&self.db)
        .await
        .map_err(|_| PaymentError::Storage)?;
        row.map(|(operation, attempts)| {
            Ok(PaymentLease {
                operation,
                kind,
                token,
                attempts: u64::try_from(attempts).map_err(|_| PaymentError::Storage)?,
            })
        })
        .transpose()
    }

    /// Reschedule an ambiguous operation without discarding its frozen input.
    pub async fn defer(
        &self,
        lease: &PaymentLease,
        delay_seconds: i32,
    ) -> Result<(), PaymentError> {
        if !(0..=3600).contains(&delay_seconds) {
            return Err(PaymentError::Terms);
        }
        let changed = sqlx::query(
            "UPDATE personal_payment_job SET lease_token = NULL, lease_until = NULL,
               next_attempt_at = clock_timestamp() + make_interval(secs => $4::integer)
             WHERE operation = $1 AND kind = $2 AND lease_token = $3
               AND lease_until > clock_timestamp() AND finished_at IS NULL",
        )
        .bind(lease.operation)
        .bind(lease.kind.as_str())
        .bind(lease.token)
        .bind(delay_seconds)
        .execute(&self.db)
        .await
        .map_err(|_| PaymentError::Storage)?;
        if changed.rows_affected() != 1 {
            return Err(PaymentError::Conflict);
        }
        Ok(())
    }
}

impl PaymentStore {
    pub async fn load_leased_payment(
        &self,
        lease: &PaymentLease,
    ) -> Result<PreparedPayment, PaymentError> {
        let row = sqlx::query_as::<_, PaymentRow>(
            "SELECT p.operation, p.name, amount_msat, description_hash, zap_event, journal_key_id,
                    journal_nonce, encrypted_capsule, journal_digest, journal_confirmed_at IS NOT NULL AS journaled, restore_only
             FROM personal_payment p JOIN personal_payment_job j ON p.operation = j.operation
             WHERE p.operation = $1 AND p.domain = $2 AND p.paid_at IS NOT NULL AND j.kind = $3
               AND j.lease_token = $4 AND j.lease_until > clock_timestamp() AND j.finished_at IS NULL",
        ).bind(lease.operation).bind(self.enrollment.domain()).bind(lease.kind.as_str()).bind(lease.token)
          .fetch_optional(&self.db).await.map_err(|_| PaymentError::Storage)?
          .ok_or(PaymentError::Conflict)?;
        self.open(row)
    }

    /// Verify recovered promises and persist the unique issuance and delivery
    /// job atomically. Expired or replaced leases cannot publish their result.
    pub async fn complete_issuance(
        &self,
        lease: &PaymentLease,
        keys: &Keyset,
        signatures: &[BlindSignature],
    ) -> Result<(), PaymentError> {
        if !matches!(lease.kind, PaymentJobKind::Issue) {
            return Err(PaymentError::Conflict);
        }
        let payment = self.load_leased_payment(lease).await?;
        let proofs = payment
            .claim_plan()?
            .verify_issuance(keys, signatures)
            .map_err(|_| PaymentError::Terms)?;
        let nonce = rand::random::<[u8; 12]>();
        let mut aad = b"cas-personal-issued-proofs-v1".to_vec();
        aad.extend(lease.operation.as_bytes());
        aad.extend(self.key_id.as_bytes());
        let mut ciphertext = serde_json::to_vec(&proofs).map_err(|_| PaymentError::Storage)?;
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(&aad),
                &mut ciphertext,
            )
            .map_err(|_| PaymentError::Storage)?;

        let mut tx = self.db.begin().await.map_err(|_| PaymentError::Storage)?;
        let changed = sqlx::query(
            "UPDATE personal_payment_job SET lease_token = NULL, lease_until = NULL, finished_at = clock_timestamp()
             WHERE operation = $1 AND kind = 'issue' AND lease_token = $2
               AND lease_until > clock_timestamp() AND finished_at IS NULL",
        ).bind(lease.operation).bind(lease.token).execute(&mut *tx).await.map_err(|_| PaymentError::Storage)?;
        if changed.rows_affected() != 1 {
            return Err(PaymentError::Conflict);
        }
        sqlx::query(
            "INSERT INTO personal_issuance (operation, key_id, nonce, encrypted_proofs) VALUES ($1, $2, $3, $4)",
        ).bind(lease.operation).bind(&self.key_id).bind(nonce.as_slice()).bind(ciphertext)
          .execute(&mut *tx).await.map_err(|_| PaymentError::Storage)?;
        sqlx::query(
            "INSERT INTO personal_payment_job (operation, kind, next_attempt_at)
             VALUES ($1, 'private_delivery', CASE WHEN $2 THEN 'infinity'::timestamptz ELSE clock_timestamp() END)",
        )
        .bind(lease.operation)
        .bind(payment.capsule.guest.is_some())
        .execute(&mut *tx)
        .await
        .map_err(|_| PaymentError::Storage)?;
        if let Some(key) = &self.delivery {
            let manual = if let Some(a) = &payment.capsule.guest {
                let g = self
                    .enrollment
                    .guest
                    .as_ref()
                    .ok_or(PaymentError::Conflict)?;
                Some(g.manual_aad(
                    &payment.capsule.domain,
                    a.admitted_us,
                    payment.capsule.route_version,
                    payment.capsule.amount_msat as i64,
                ))
            } else {
                None
            };
            key.enqueue_bound(
                &mut tx,
                lease.operation,
                &PublicationInput::Delivery {
                    request: payment.capsule.request,
                    mint: payment.capsule.mint,
                    proofs,
                },
                manual.as_deref(),
            )
            .await
            .map_err(|_| PaymentError::Storage)?;
            sqlx::query(
                "INSERT INTO personal_delivery_observation (operation, next_observation_at, refresh_after)
                 VALUES ($1,
                   CASE WHEN $3 THEN 'infinity'::timestamptz ELSE
                     clock_timestamp() + CASE WHEN $2 THEN interval '0 seconds' ELSE interval '5 minutes' END END,
                   CASE WHEN $3 THEN 'infinity'::timestamptz ELSE
                     clock_timestamp() + CASE WHEN $2 THEN interval '0 seconds' ELSE interval '4 days' END END)",
            )
            .bind(lease.operation)
            .bind(payment.restore_only)
            .bind(payment.capsule.guest.is_some())
            .execute(&mut *tx)
            .await
            .map_err(|_| PaymentError::Storage)?;
        }
        tx.commit().await.map_err(|_| PaymentError::Storage)
    }
}

pub struct PendingQuote {
    pub operation: Uuid,
    pub quote: String,
    pub payment_hash: [u8; 32],
}

#[derive(Clone, Copy, Debug)]
pub enum PollQueue {
    Current,
    Expired,
}

impl PreparedPayment {
    pub(crate) fn restore_only(&self) -> bool {
        self.restore_only
    }

    pub fn amount_msat(&self) -> u64 {
        self.capsule.amount_msat
    }

    pub fn description_hash(&self) -> [u8; 32] {
        Sha256::digest(self.capsule.exact_description.as_bytes()).into()
    }
}

impl PaymentStore {
    /// Rotate unconfirmed invoices through a bounded polling queue. Keep
    /// polling after expiry so late payments reach the same operation.
    pub async fn due_quotes(
        &self,
        queue: PollQueue,
        limit: i64,
    ) -> Result<Vec<PendingQuote>, PaymentError> {
        if !(1..=32).contains(&limit) {
            return Err(PaymentError::Terms);
        }
        let expiry = match queue {
            PollQueue::Current => {
                "invoice_expires_at > floor(extract(epoch FROM statement_timestamp()))::bigint"
            }
            PollQueue::Expired => {
                "invoice_expires_at <= floor(extract(epoch FROM statement_timestamp()))::bigint"
            }
        };
        let mut query = sqlx::QueryBuilder::<sqlx::Postgres>::new(
            "WITH due AS (
                SELECT operation FROM personal_payment
                WHERE domain = $1 AND invoice IS NOT NULL AND paid_at IS NULL
                  AND next_poll_at <= statement_timestamp() AND ",
        );
        query.push(expiry).push(
            "
                ORDER BY next_poll_at, operation LIMIT $2 FOR UPDATE SKIP LOCKED
             )
             UPDATE personal_payment p SET
                next_poll_at = statement_timestamp() + make_interval(secs =>
                    CASE WHEN $3 THEN LEAST(3600, 60 * (1 << p.expired_poll_attempts)) ELSE 15 END),
                expired_poll_attempts = CASE WHEN $3 THEN LEAST(7, p.expired_poll_attempts + 1)
                                             ELSE p.expired_poll_attempts END
             FROM due WHERE p.operation = due.operation
             RETURNING p.operation, p.quote_id, p.payment_hash",
        );
        let rows = query
            .build_query_as::<(Uuid, String, Vec<u8>)>()
            .bind(self.enrollment.domain())
            .bind(limit)
            .bind(matches!(queue, PollQueue::Expired))
            .fetch_all(&self.db)
            .await
            .map_err(|_| PaymentError::Storage)?;
        rows.into_iter()
            .map(|(operation, quote, hash)| {
                Ok(PendingQuote {
                    operation,
                    quote,
                    payment_hash: hash.try_into().map_err(|_| PaymentError::Storage)?,
                })
            })
            .collect()
    }
}
