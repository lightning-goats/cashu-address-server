//! Prepaid Member entitlements and merchant reconciliation.

use std::time::{SystemTime, UNIX_EPOCH};

use lightning_invoice::Currency;
use secp256k1::PublicKey;
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Transaction};
use url::Url;
use uuid::Uuid;

use crate::{
    invoice::{InvoiceTerms, verify_invoice},
    lnurl::valid_name,
    provider::PrivateHttp,
    quote::ProviderError,
};

pub mod creator;
pub mod http;
pub mod webhooks;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum Rail {
    Lightning,
    Cashu,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum Plan {
    #[default]
    Member,
    Creator,
    Organization,
}

impl Plan {
    fn is_member(&self) -> bool {
        *self == Self::Member
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum MemberError {
    Configuration,
    Authorization,
    Request,
    Conflict,
    Missing,
    Merchant,
    Storage,
}

impl From<sqlx::Error> for MemberError {
    fn from(error: sqlx::Error) -> Self {
        if error
            .as_database_error()
            .is_some_and(|inner| inner.is_unique_violation())
        {
            Self::Conflict
        } else {
            Self::Storage
        }
    }
}

pub struct Catalog {
    pub admission_enabled: bool,
    pub amount_sat: i64,
    pub term_seconds: i32,
    pub grace_seconds: i32,
    pub alias_limit: i32,
    pub checkout_seconds: u64,
}

impl Catalog {
    fn valid(&self) -> bool {
        (1..=1_000_000).contains(&self.amount_sat)
            && (86_400..=31_622_400).contains(&self.term_seconds)
            && (0..=2_592_000).contains(&self.grace_seconds)
            && (1..=10).contains(&self.alias_limit)
            && (60..=3600).contains(&self.checkout_seconds)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartOrder {
    pub operation: Uuid,
    pub rail: Rail,
    #[serde(default)]
    pub plan: Plan,
    pub alias: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Order {
    operation: Uuid,
    owner: Vec<u8>,
    rail: Rail,
    plan: Plan,
    amount_sat: i64,
    term_seconds: i32,
    grace_seconds: i32,
    alias_limit: i32,
    requested_alias: Option<String>,
    created_unix: i64,
    expires_unix: i64,
    checkout_ref: Option<String>,
    settlement_ref: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct OrderStatus {
    operation: Uuid,
    rail: Rail,
    plan: Plan,
    amount_sat: i64,
    term_seconds: i32,
    grace_seconds: i32,
    alias: Option<String>,
    alias_activated: bool,
    expires_unix: i64,
    checkout: Option<String>,
    settled_unix: Option<i64>,
    granted_until_unix: Option<i64>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Entitlement {
    active_until_unix: i64,
    grace_until_unix: i64,
    alias_limit: i32,
    state: String,
}

#[derive(Serialize)]
pub struct MerchantTerms {
    pub operation: Uuid,
    pub rail: Rail,
    #[serde(skip_serializing_if = "Plan::is_member")]
    pub plan: Plan,
    pub amount_sat: i64,
    pub expires_unix: i64,
}

impl MerchantTerms {
    pub fn invoice_description(&self) -> String {
        match self.plan {
            Plan::Member => format!("Cashu Address membership {}", self.operation),
            Plan::Creator => format!("Cashu Address Creator {}", self.operation),
            Plan::Organization => format!("Cashu Address Organization {}", self.operation),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MerchantCheckout {
    pub operation: Uuid,
    pub rail: Rail,
    pub amount_sat: i64,
    pub checkout_ref: String,
    pub payload: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MerchantStatus {
    pub operation: Uuid,
    pub rail: Rail,
    pub amount_sat: i64,
    pub checkout_ref: String,
    pub final_payment: Option<FinalPayment>,
}

/// The provider returns Cashu evidence only after its merchant wallet has
/// redeemed the original single-use payment at the configured mint.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FinalPayment {
    LightningSettled {
        payment_hash: String,
        paid_unix: i64,
    },
    CashuRedeemed {
        redemption_id: String,
        paid_unix: i64,
    },
}

pub trait Merchant: Send + Sync {
    fn checkout(
        &self,
        terms: &MerchantTerms,
    ) -> impl Future<Output = Result<MerchantCheckout, ProviderError>> + Send;
    fn status(
        &self,
        operation: Uuid,
    ) -> impl Future<Output = Result<MerchantStatus, ProviderError>> + Send;
}

impl Merchant for PrivateHttp {
    async fn checkout(&self, terms: &MerchantTerms) -> Result<MerchantCheckout, ProviderError> {
        self.send(
            reqwest::Method::PUT,
            &format!("/private/cas-merchant/v1/orders/{}", terms.operation),
            Some(terms),
        )
        .await
    }

    async fn status(&self, operation: Uuid) -> Result<MerchantStatus, ProviderError> {
        self.get(&format!("/private/cas-merchant/v1/orders/{operation}"))
            .await
    }
}

pub struct MemberService<M> {
    db: PgPool,
    origin: Url,
    domain: String,
    merchant: M,
    catalog: Catalog,
    creator: Option<Catalog>,
    organization: Option<Catalog>,
    webhook_policy: Option<crate::webhook::DestinationPolicy>,
    checkout_origin: Url,
    invoice_key: PublicKey,
    currency: Currency,
}

impl<M: Merchant> MemberService<M> {
    pub fn new(
        db: PgPool,
        origin: Url,
        merchant: M,
        catalog: Catalog,
        checkout_origin: Url,
        invoice_key: PublicKey,
        currency: Currency,
    ) -> Result<Self, MemberError> {
        if !valid_origin(&origin) || !valid_origin(&checkout_origin) || !catalog.valid() {
            return Err(MemberError::Configuration);
        }
        let domain = origin.domain().ok_or(MemberError::Configuration)?.into();
        Ok(Self {
            db,
            origin,
            domain,
            merchant,
            catalog,
            creator: None,
            organization: None,
            webhook_policy: None,
            checkout_origin,
            invoice_key,
            currency,
        })
    }

    pub fn with_creator(mut self, catalog: Catalog) -> Result<Self, MemberError> {
        if !catalog.valid() {
            return Err(MemberError::Configuration);
        }
        self.creator = Some(catalog);
        Ok(self)
    }

    pub fn with_webhooks(mut self, policy: crate::webhook::DestinationPolicy) -> Self {
        self.webhook_policy = Some(policy);
        self
    }

    pub fn with_organization(mut self, catalog: Catalog) -> Result<Self, MemberError> {
        if !catalog.valid() {
            return Err(MemberError::Configuration);
        }
        self.organization = Some(catalog);
        Ok(self)
    }

    fn catalog_for(&self, plan: Plan) -> Option<&Catalog> {
        match plan {
            Plan::Member => Some(&self.catalog),
            Plan::Creator => self.creator.as_ref(),
            Plan::Organization => self.organization.as_ref(),
        }
    }

    pub async fn start(
        &self,
        owner: [u8; 32],
        request: StartOrder,
        now: u64,
    ) -> Result<OrderStatus, MemberError> {
        if request.operation.is_nil()
            || (request.plan != Plan::Member && request.alias.is_some())
            || request
                .alias
                .as_deref()
                .is_some_and(|name| !valid_alias(name))
        {
            return Err(MemberError::Request);
        }
        let order = self.reserve(&owner, request, now).await?;
        if self
            .catalog_for(order.plan)
            .is_some_and(|catalog| catalog.admission_enabled)
            && order.checkout_ref.is_none()
            && u64::try_from(order.expires_unix).unwrap_or_default() > now
        {
            let checkout = self.prepare_checkout(&order, now).await?;
            let written = sqlx::query(
                "UPDATE membership_order SET checkout_ref = $3, checkout_payload = $4
                 WHERE operation = $1 AND domain = $2 AND (checkout_ref IS NULL OR
                    (checkout_ref, checkout_payload) = ($3, $4))",
            )
            .bind(order.operation)
            .bind(&self.domain)
            .bind(checkout.checkout_ref)
            .bind(checkout.payload)
            .execute(&self.db)
            .await?;
            if written.rows_affected() != 1 {
                return Err(MemberError::Conflict);
            }
        }
        self.status(&owner, order.operation).await
    }

    async fn reserve(
        &self,
        owner: &[u8; 32],
        request: StartOrder,
        now: u64,
    ) -> Result<Order, MemberError> {
        let mut tx = self.db.begin().await?;
        self.lock_account(&mut tx, owner, true).await?;
        if let Some(existing) = self.find_order(&mut tx, request.operation).await? {
            if existing.owner != owner
                || existing.rail != request.rail
                || existing.plan != request.plan
                || existing.requested_alias != request.alias
            {
                return Err(MemberError::Conflict);
            }
            return Ok(existing);
        }
        let catalog = self
            .catalog_for(request.plan)
            .filter(|catalog| catalog.admission_enabled)
            .ok_or(MemberError::Merchant)?;
        let expires = now
            .checked_add(catalog.checkout_seconds)
            .and_then(|unix| i64::try_from(unix).ok())
            .ok_or(MemberError::Request)?;
        let open: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM membership_order WHERE owner = $1 AND domain = $2
             AND settlement_ref IS NULL AND expires_unix > extract(epoch FROM statement_timestamp())",
        ).bind(owner.as_slice()).bind(&self.domain).fetch_one(&mut *tx).await?;
        if open >= 4 {
            return Err(MemberError::Conflict);
        }
        let order = sqlx::query_as::<_, Order>(
            "INSERT INTO membership_order
             (operation, owner, domain, rail, amount_sat, term_seconds, grace_seconds, alias_limit, requested_alias, expires_unix, plan)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) RETURNING
             operation, owner, rail, plan, amount_sat, term_seconds, grace_seconds, alias_limit,
             requested_alias, floor(extract(epoch FROM created_at))::bigint AS created_unix,
             expires_unix, checkout_ref, settlement_ref",
        ).bind(request.operation).bind(owner.as_slice()).bind(&self.domain).bind(request.rail)
          .bind(catalog.amount_sat).bind(catalog.term_seconds).bind(catalog.grace_seconds)
          .bind(catalog.alias_limit).bind(request.alias).bind(expires).bind(request.plan).fetch_one(&mut *tx).await?;
        if let Some(alias) = &order.requested_alias {
            self.reserve_name(&mut tx, owner, alias, order.operation, order.expires_unix)
                .await?;
        }
        tx.commit().await?;
        Ok(order)
    }

    async fn prepare_checkout(
        &self,
        order: &Order,
        now: u64,
    ) -> Result<MerchantCheckout, MemberError> {
        let terms = MerchantTerms {
            operation: order.operation,
            rail: order.rail,
            plan: order.plan,
            amount_sat: order.amount_sat,
            expires_unix: order.expires_unix,
        };
        let reply = self
            .merchant
            .checkout(&terms)
            .await
            .map_err(|_| MemberError::Merchant)?;
        if reply.operation != order.operation
            || reply.rail != order.rail
            || reply.amount_sat != order.amount_sat
            || !valid_reference(&reply.checkout_ref)
        {
            return Err(MemberError::Merchant);
        }
        match order.rail {
            Rail::Lightning => {
                let verified = verify_invoice(
                    &reply.payload,
                    InvoiceTerms {
                        amount_msat: terms.amount_sat as u64 * 1000,
                        description: terms.invoice_description().as_bytes(),
                        currency: self.currency.clone(),
                        mint_invoice_key: self.invoice_key,
                        current_time: now,
                        maximum_lifetime: 3600,
                    },
                )
                .map_err(|_| MemberError::Merchant)?;
                if hex::encode(verified.payment_hash) != reply.checkout_ref
                    || verified.expires_at != terms.expires_unix as u64
                {
                    return Err(MemberError::Merchant);
                }
            }
            Rail::Cashu => {
                let expected = self
                    .checkout_origin
                    .join(&format!("checkout/{}", order.operation))
                    .map_err(|_| MemberError::Configuration)?;
                if expected.as_str() != reply.payload {
                    return Err(MemberError::Merchant);
                }
            }
        }
        Ok(reply)
    }

    pub async fn status(
        &self,
        owner: &[u8; 32],
        operation: Uuid,
    ) -> Result<OrderStatus, MemberError> {
        sqlx::query_as::<_, OrderStatus>(
            "SELECT operation, rail, plan, amount_sat, term_seconds, grace_seconds, requested_alias AS alias,
                    alias_activated, expires_unix,
                    CASE WHEN settlement_ref IS NULL AND expires_unix > extract(epoch FROM statement_timestamp())
                         THEN checkout_payload END AS checkout,
                    floor(extract(epoch FROM settled_at))::bigint AS settled_unix,
                    floor(extract(epoch FROM granted_until))::bigint AS granted_until_unix
             FROM membership_order WHERE operation = $1 AND domain = $2 AND owner = $3",
        ).bind(operation).bind(&self.domain).bind(owner.as_slice()).fetch_optional(&self.db).await?
         .ok_or(MemberError::Missing)
    }

    pub async fn entitlement(&self, owner: &[u8; 32]) -> Result<serde_json::Value, MemberError> {
        let term = sqlx::query_as::<_, Entitlement>(
            "SELECT floor(extract(epoch FROM active_until))::bigint AS active_until_unix,
               floor(extract(epoch FROM grace_until))::bigint AS grace_until_unix, alias_limit,
               CASE WHEN active_until > statement_timestamp() THEN 'active'
                    WHEN grace_until > statement_timestamp() THEN 'grace'
                    ELSE 'expired' END AS state
             FROM membership_term WHERE owner = $1 AND domain = $2 AND plan = 'member'",
        )
        .bind(owner.as_slice())
        .bind(&self.domain)
        .fetch_optional(&self.db)
        .await?;
        let aliases = sqlx::query_scalar::<_, String>(
            "SELECT a.name FROM address a LEFT JOIN creator_campaign c USING (domain,name)
             WHERE a.kind = 'alias' AND a.owner = $1 AND a.domain = $2 AND c.name IS NULL ORDER BY a.name",
        ).bind(owner.as_slice()).bind(&self.domain).fetch_all(&self.db).await?;
        let orders = sqlx::query_scalar::<_, Uuid>(
            "SELECT operation FROM membership_order WHERE owner = $1 AND domain = $2
             ORDER BY created_at DESC, operation DESC LIMIT 20",
        )
        .bind(owner.as_slice())
        .bind(&self.domain)
        .fetch_all(&self.db)
        .await?;
        let creator = self.creator_entitlement(owner).await?;
        Ok(serde_json::json!({
            "member": term, "aliases": aliases, "recent_orders": orders, "creator": creator,
        }))
    }

    pub async fn poll_one(&self, now: u64) -> Result<bool, MemberError> {
        let order = sqlx::query_as::<_, Order>(
            "WITH due AS (
                SELECT operation FROM membership_order WHERE domain = $1 AND checkout_ref IS NOT NULL
                    AND settlement_ref IS NULL AND next_check_at <= statement_timestamp()
                ORDER BY next_check_at, operation LIMIT 1 FOR UPDATE SKIP LOCKED
             )
             UPDATE membership_order m SET next_check_at = statement_timestamp() +
                CASE WHEN expires_unix < extract(epoch FROM statement_timestamp()) THEN interval '1 hour'
                     ELSE interval '30 seconds' END
             FROM due WHERE m.operation = due.operation
             RETURNING m.operation, owner, rail, plan, amount_sat, term_seconds, grace_seconds, alias_limit,
                 requested_alias, floor(extract(epoch FROM created_at))::bigint AS created_unix,
                 expires_unix, checkout_ref, settlement_ref",
        ).bind(&self.domain).fetch_optional(&self.db).await?;
        let Some(order) = order else { return Ok(false) };
        let reply = self
            .merchant
            .status(order.operation)
            .await
            .map_err(|_| MemberError::Merchant)?;
        if reply.operation != order.operation
            || reply.rail != order.rail
            || reply.amount_sat != order.amount_sat
            || Some(reply.checkout_ref.as_str()) != order.checkout_ref.as_deref()
        {
            return Err(MemberError::Merchant);
        }
        if let Some(payment) = reply.final_payment {
            let (reference, paid_unix) = match (order.rail, payment) {
                (
                    Rail::Lightning,
                    FinalPayment::LightningSettled {
                        payment_hash,
                        paid_unix,
                    },
                ) if Some(payment_hash.as_str()) == order.checkout_ref.as_deref() => {
                    (payment_hash, paid_unix)
                }
                (
                    Rail::Cashu,
                    FinalPayment::CashuRedeemed {
                        redemption_id,
                        paid_unix,
                    },
                ) => (redemption_id, paid_unix),
                _ => return Err(MemberError::Merchant),
            };
            if !valid_reference(&reference)
                || paid_unix < order.created_unix.saturating_sub(15)
                || paid_unix < 1
                || paid_unix as u64 > now.saturating_add(15)
            {
                return Err(MemberError::Merchant);
            }
            self.credit(order, reference, paid_unix).await?;
        }
        Ok(true)
    }

    async fn credit(
        &self,
        order: Order,
        reference: String,
        paid_unix: i64,
    ) -> Result<(), MemberError> {
        let mut tx = self.db.begin().await?;
        let owner: [u8; 32] = order
            .owner
            .as_slice()
            .try_into()
            .map_err(|_| MemberError::Storage)?;
        self.lock_account(&mut tx, &owner, false).await?;
        let current = self
            .find_order(&mut tx, order.operation)
            .await?
            .ok_or(MemberError::Missing)?;
        if let Some(settlement) = current.settlement_ref {
            return if settlement == reference {
                Ok(())
            } else {
                Err(MemberError::Conflict)
            };
        }
        let granted: i64 = sqlx::query_scalar(
            "INSERT INTO membership_term (owner, domain, active_until, grace_until, alias_limit, plan)
             VALUES ($1,$2,greatest(statement_timestamp(), to_timestamp($3::bigint::double precision)) + make_interval(secs => $4::integer),
                    greatest(statement_timestamp(), to_timestamp($3::bigint::double precision)) + make_interval(secs => $4::integer + $5::integer),$6,$7)
             ON CONFLICT (owner, domain, plan) DO UPDATE SET
                active_until = greatest(membership_term.active_until, statement_timestamp(), to_timestamp($3::bigint::double precision)) + make_interval(secs => $4::integer),
                grace_until = greatest(membership_term.active_until, statement_timestamp(), to_timestamp($3::bigint::double precision)) + make_interval(secs => $4::integer + $5::integer),
                alias_limit = $6
             RETURNING floor(extract(epoch FROM active_until))::bigint",
        ).bind(owner.as_slice()).bind(&self.domain).bind(paid_unix).bind(order.term_seconds)
          .bind(order.grace_seconds).bind(order.alias_limit).bind(order.plan).fetch_one(&mut *tx).await?;
        let alias = if let Some(name) = order.requested_alias.as_deref() {
            self.lock_name(&mut tx, name).await?;
            let held: Option<Uuid> = sqlx::query_scalar(
                "SELECT operation FROM membership_name_hold WHERE domain = $1 AND name = $2",
            )
            .bind(&self.domain)
            .bind(name)
            .fetch_optional(&mut *tx)
            .await?;
            match self.address_owner(&mut tx, name).await? {
                Some((Some(prior), kind)) => prior == owner && kind == "alias",
                None if held == Some(order.operation) => {
                    self.insert_alias(&mut tx, &owner, name, order.alias_limit)
                        .await?
                }
                _ => false,
            }
        } else {
            false
        };
        sqlx::query("DELETE FROM membership_name_hold WHERE operation = $1")
            .bind(order.operation)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE membership_order SET settlement_ref = $2, settled_at = to_timestamp($3::bigint::double precision),
                 granted_until = to_timestamp($4::bigint::double precision), alias_activated = $5
             WHERE operation = $1",
        ).bind(order.operation).bind(reference).bind(paid_unix).bind(granted)
          .bind(alias).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn claim_alias(&self, owner: &[u8; 32], name: &str) -> Result<(), MemberError> {
        if !valid_alias(name) {
            return Err(MemberError::Request);
        }
        let mut tx = self.db.begin().await?;
        self.lock_account(&mut tx, owner, true).await?;
        let limit: i32 = sqlx::query_scalar(
            "SELECT CASE WHEN plan = 'member' THEN alias_limit ELSE $3 END
             FROM membership_term WHERE owner = $1 AND domain = $2 AND active_until > statement_timestamp()
             ORDER BY (plan = 'member') DESC LIMIT 1",
        )
        .bind(owner.as_slice())
        .bind(&self.domain)
        .bind(self.catalog.alias_limit)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(MemberError::Missing)?;
        self.lock_name(&mut tx, name).await?;
        if let Some((prior, kind)) = self.address_owner(&mut tx, name).await? {
            return if prior.as_deref() == Some(owner.as_slice()) && kind == "alias" {
                Ok(())
            } else {
                Err(MemberError::Conflict)
            };
        }
        let held: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM membership_name_hold WHERE domain = $1 AND name = $2
             AND expires_at > statement_timestamp())",
        )
        .bind(&self.domain)
        .bind(name)
        .fetch_one(&mut *tx)
        .await?;
        if held || !self.insert_alias(&mut tx, owner, name, limit).await? {
            return Err(MemberError::Conflict);
        }
        tx.commit().await?;
        Ok(())
    }

    async fn reserve_name(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &[u8; 32],
        name: &str,
        operation: Uuid,
        expires: i64,
    ) -> Result<(), MemberError> {
        self.lock_name(tx, name).await?;
        if let Some((prior, kind)) = self.address_owner(tx, name).await? {
            return if prior.as_deref() == Some(owner.as_slice()) && kind == "alias" {
                Ok(())
            } else {
                Err(MemberError::Conflict)
            };
        }
        let inserted = sqlx::query(
            "INSERT INTO membership_name_hold (domain, name, operation, expires_at)
             VALUES ($1,$2,$3,to_timestamp($4::bigint::double precision))
             ON CONFLICT (domain, name) DO UPDATE SET operation = EXCLUDED.operation, expires_at = EXCLUDED.expires_at
             WHERE membership_name_hold.expires_at <= statement_timestamp()",
        ).bind(&self.domain).bind(name).bind(operation).bind(expires).execute(&mut **tx).await?;
        if inserted.rows_affected() != 1 {
            return Err(MemberError::Conflict);
        }
        Ok(())
    }

    async fn insert_alias(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &[u8; 32],
        name: &str,
        limit: i32,
    ) -> Result<bool, MemberError> {
        let result = sqlx::query(
            "INSERT INTO membership_alias (domain, name, owner, kind)
             SELECT $1, $2, $3, 'alias' WHERE (SELECT count(*) FROM address a
                 LEFT JOIN creator_campaign c USING (domain,name)
                 WHERE a.domain = $1 AND a.owner = $3 AND a.kind = 'alias' AND c.name IS NULL) < $4
             ON CONFLICT DO NOTHING",
        )
        .bind(&self.domain)
        .bind(name)
        .bind(owner.as_slice())
        .bind(limit)
        .execute(&mut **tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn address_owner(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        name: &str,
    ) -> Result<Option<(Option<Vec<u8>>, String)>, MemberError> {
        Ok(sqlx::query_as(
            "SELECT a.owner, CASE WHEN c.name IS NULL THEN a.kind ELSE 'campaign' END
                 FROM address a LEFT JOIN creator_campaign c USING (domain,name)
                 WHERE a.domain = $1 AND a.name = $2",
        )
        .bind(&self.domain)
        .bind(name)
        .fetch_optional(&mut **tx)
        .await?)
    }

    async fn find_order(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        operation: Uuid,
    ) -> Result<Option<Order>, MemberError> {
        Ok(sqlx::query_as(
            "SELECT operation, owner, rail, plan, amount_sat, term_seconds, grace_seconds, alias_limit,
                requested_alias, floor(extract(epoch FROM created_at))::bigint AS created_unix,
                expires_unix, checkout_ref, settlement_ref
             FROM membership_order WHERE operation = $1 AND domain = $2",
        )
        .bind(operation)
        .bind(&self.domain)
        .fetch_optional(&mut **tx)
        .await?)
    }

    async fn lock_account(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &[u8; 32],
        require_active: bool,
    ) -> Result<(), MemberError> {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('cas-member-owner:' || $1, 0))")
            .bind(hex::encode(owner))
            .execute(&mut **tx)
            .await?;
        let row: Option<bool> =
            sqlx::query_scalar("SELECT suspended_at IS NULL FROM account WHERE pubkey = $1")
                .bind(owner.as_slice())
                .fetch_optional(&mut **tx)
                .await?;
        if row.is_none() || (require_active && row == Some(false)) {
            return Err(MemberError::Missing);
        }
        if require_active {
            let enrolled: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM address WHERE owner = $1 AND domain = $2 AND kind = 'free')",
            ).bind(owner.as_slice()).bind(&self.domain).fetch_one(&mut **tx).await?;
            if !enrolled {
                return Err(MemberError::Missing);
            }
        }
        Ok(())
    }

    async fn lock_name(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        name: &str,
    ) -> Result<(), MemberError> {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1 || ':' || $2, 0))")
            .bind(&self.domain)
            .bind(name)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }
}

fn valid_origin(url: &Url) -> bool {
    url.scheme() == "https"
        && url.domain().is_some()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

fn valid_reference(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_alias(name: &str) -> bool {
    valid_name(name) && !name.starts_with("npub1")
}

pub fn unix_now() -> Result<u64, MemberError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_secs())
        .map_err(|_| MemberError::Storage)
}
