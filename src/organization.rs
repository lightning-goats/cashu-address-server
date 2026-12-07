//! Verified custom origins and separately controlled recipient bindings.

use std::net::IpAddr;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use url::Url;
use uuid::Uuid;

pub mod automation;
pub mod dns;
pub mod http;

#[derive(Debug, PartialEq, Eq)]
pub enum OrganizationError {
    Configuration,
    Authorization,
    Request,
    Missing,
    Conflict,
    Unverified,
    Entitlement,
    Resolver,
    Storage,
}

impl From<sqlx::Error> for OrganizationError {
    fn from(error: sqlx::Error) -> Self {
        if error
            .as_database_error()
            .is_some_and(|db| db.is_unique_violation())
        {
            Self::Conflict
        } else {
            Self::Storage
        }
    }
}

pub trait DomainDns: Send + Sync {
    fn txt(
        &self,
        name: &str,
    ) -> impl Future<Output = Result<Vec<Vec<u8>>, OrganizationError>> + Send;
}

#[derive(Serialize)]
pub struct DomainChallenge {
    pub name: String,
    pub record_type: &'static str,
    pub value: String,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct DomainView {
    domain: String,
    verified_until_unix: i64,
    routable: bool,
    can_administer: bool,
    can_delegate: bool,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct RecipientView {
    name: String,
    recipient: String,
    accepted: bool,
    revoked: bool,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct OriginManifest {
    domain: String,
    verified_until_unix: i64,
}

pub struct Organization<D> {
    db: PgPool,
    origin: Url,
    control_domain: String,
    dns: D,
}

impl<D: DomainDns> Organization<D> {
    pub fn new(db: PgPool, origin: Url, dns: D) -> Result<Self, OrganizationError> {
        if origin.scheme() != "https"
            || origin.path() != "/"
            || origin.query().is_some()
            || origin.fragment().is_some()
            || !origin.username().is_empty()
            || origin.password().is_some()
        {
            return Err(OrganizationError::Configuration);
        }
        let control_domain = origin
            .domain()
            .ok_or(OrganizationError::Configuration)?
            .to_owned();
        Ok(Self {
            db,
            origin,
            control_domain,
            dns,
        })
    }

    fn domain_allowed(&self, domain: &str) -> Result<(), OrganizationError> {
        if !valid_domain(domain) || domain == self.control_domain {
            return Err(OrganizationError::Request);
        }
        Ok(())
    }

    pub async fn begin_domain(
        &self,
        actor: &[u8; 32],
        domain: &str,
    ) -> Result<DomainChallenge, OrganizationError> {
        self.domain_allowed(domain)?;
        let mut tx = self.db.begin().await?;
        self.lock_actor(&mut tx, actor).await?;
        self.active_domain_limit(&mut tx, actor).await?;
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM organization_domain_claim
             WHERE owner=$1 AND domain <> $2 AND billing_domain=$3 AND expires_at > statement_timestamp()",
        )
        .bind(actor.as_slice())
        .bind(domain)
        .bind(&self.control_domain)
        .fetch_one(&mut *tx)
        .await?;
        if pending >= 5 {
            return Err(OrganizationError::Conflict);
        }
        let owned_elsewhere: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM organization_domain WHERE domain=$1
               AND (owner <> $2 OR (billing_domain IS NOT NULL AND billing_domain <> $3)))",
        )
        .bind(domain)
        .bind(actor.as_slice())
        .bind(&self.control_domain)
        .fetch_one(&mut *tx)
        .await?;
        if owned_elsewhere {
            return Err(OrganizationError::Conflict);
        }
        let value = format!(
            "cas-domain-v1={}",
            URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
        );
        sqlx::query(
            "INSERT INTO organization_domain_claim (domain,owner,digest,expires_at,billing_domain)
             VALUES ($1,$2,$3,statement_timestamp() + interval '24 hours',$4) ON CONFLICT(domain,owner)
             DO UPDATE SET digest=EXCLUDED.digest, expires_at=EXCLUDED.expires_at,billing_domain=EXCLUDED.billing_domain",
        )
        .bind(domain)
        .bind(actor.as_slice())
        .bind(Sha256::digest(value.as_bytes()).as_slice())
        .bind(&self.control_domain)
        .execute(&mut *tx)
        .await?;
        self.audit(&mut tx, domain, actor, "proof_created", None, None)
            .await?;
        tx.commit().await?;
        Ok(DomainChallenge {
            name: proof_name(domain),
            record_type: "TXT",
            value,
        })
    }

    pub async fn verify_domain(
        &self,
        actor: &[u8; 32],
        domain: &str,
    ) -> Result<(), OrganizationError> {
        self.domain_allowed(domain)?;
        let digest: Vec<u8> = sqlx::query_scalar(
            "SELECT digest FROM organization_domain_claim
             WHERE domain=$1 AND owner=$2 AND billing_domain=$3 AND expires_at > statement_timestamp()",
        )
        .bind(domain)
        .bind(actor.as_slice())
        .bind(&self.control_domain)
        .fetch_optional(&self.db)
        .await?
        .ok_or(OrganizationError::Missing)?;
        if !self.proof_matches(domain, &digest).await? {
            return Err(OrganizationError::Unverified);
        }
        let mut tx = self.db.begin().await?;
        self.lock_actor(&mut tx, actor).await?;
        let limit = self.active_domain_limit(&mut tx, actor).await?;
        let authorized = sqlx::query(
            "DELETE FROM organization_domain_claim WHERE domain=$1 AND owner=$2 AND digest=$3
             AND billing_domain=$4 AND expires_at > statement_timestamp()",
        )
        .bind(domain)
        .bind(actor.as_slice())
        .bind(&digest)
        .bind(&self.control_domain)
        .execute(&mut *tx)
        .await?;
        if authorized.rows_affected() != 1 {
            return Err(OrganizationError::Unverified);
        }
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM organization_domain WHERE owner=$1 AND domain <> $2 AND billing_domain=$3",
        )
        .bind(actor.as_slice())
        .bind(domain)
        .bind(&self.control_domain)
        .fetch_one(&mut *tx)
        .await?;
        if count >= i64::from(limit) {
            return Err(OrganizationError::Conflict);
        }
        let written = sqlx::query(
            "INSERT INTO organization_domain (domain,owner,digest,verified_until,next_check_at,billing_domain)
             VALUES ($1,$2,$3,statement_timestamp()+interval '6 minutes',statement_timestamp()+interval '1 minute',$4)
             ON CONFLICT (domain) DO UPDATE SET digest=EXCLUDED.digest, verified_until=EXCLUDED.verified_until,
                next_check_at=EXCLUDED.next_check_at, check_token=NULL,billing_domain=EXCLUDED.billing_domain
             WHERE organization_domain.owner = EXCLUDED.owner
               AND (organization_domain.billing_domain IS NULL OR organization_domain.billing_domain=EXCLUDED.billing_domain)",
        ).bind(domain).bind(actor.as_slice()).bind(digest).bind(&self.control_domain).execute(&mut *tx).await?;
        if written.rows_affected() != 1 {
            return Err(OrganizationError::Conflict);
        }
        self.audit(&mut tx, domain, actor, "proof_verified", None, None)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn proof_matches(
        &self,
        domain: &str,
        expected: &[u8],
    ) -> Result<bool, OrganizationError> {
        let records = self.dns.txt(&proof_name(domain)).await?;
        Ok(records
            .iter()
            .any(|txt| Sha256::digest(txt).as_slice() == expected))
    }

    pub async fn recheck_one(&self) -> Result<bool, OrganizationError> {
        let token = Uuid::new_v4();
        let due: Option<(String, Vec<u8>)> = sqlx::query_as(
            "WITH due AS (
                SELECT domain FROM organization_domain WHERE next_check_at <= statement_timestamp() AND billing_domain=$2
                ORDER BY next_check_at, domain LIMIT 1 FOR UPDATE SKIP LOCKED
             ) UPDATE organization_domain d SET check_token=$1, next_check_at=statement_timestamp()+interval '2 minutes'
             FROM due WHERE d.domain=due.domain RETURNING d.domain, d.digest",
        ).bind(token).bind(&self.control_domain).fetch_optional(&self.db).await?;
        let Some((domain, expected)) = due else {
            return Ok(false);
        };
        let observed = self.proof_matches(&domain, &expected).await.ok();
        sqlx::query(
            "WITH target AS (
                SELECT domain, verified_until > statement_timestamp() AS was_verified
                FROM organization_domain WHERE domain=$1 AND check_token=$2 FOR UPDATE
             ), changed AS (
             UPDATE organization_domain d SET check_token=NULL,
               verified_until=CASE
                    WHEN $3 THEN statement_timestamp()+interval '6 minutes'
                    WHEN NOT $3 THEN statement_timestamp()
                    ELSE d.verified_until END,
               next_check_at=statement_timestamp()+
                    CASE WHEN $3 THEN interval '1 minute' ELSE interval '2 minutes' END
             FROM target WHERE d.domain=target.domain RETURNING d.domain,target.was_verified
             ) INSERT INTO organization_audit (id,domain,action)
               SELECT $4, domain, 'proof_lost' FROM changed WHERE was_verified AND NOT $3",
        )
        .bind(domain)
        .bind(token)
        .bind(observed)
        .bind(Uuid::new_v4())
        .execute(&self.db)
        .await?;
        Ok(true)
    }

    pub async fn domains(&self, actor: &[u8; 32]) -> Result<Vec<DomainView>, OrganizationError> {
        Ok(sqlx::query_as::<_, DomainView>(
            "SELECT d.domain, floor(extract(epoch FROM r.verified_until))::bigint AS verified_until_unix,
               r.verified_until > statement_timestamp() AS routable, true AS can_administer,
               d.owner=$1 AS can_delegate
             FROM organization_domain d JOIN organization_routing_domain r USING (domain)
             LEFT JOIN organization_admin a ON a.domain=d.domain
                AND a.identity=$1 AND a.revoked_at IS NULL
             WHERE d.billing_domain=$2 AND (d.owner=$1 OR a.identity IS NOT NULL) ORDER BY d.domain LIMIT 32",
        ).bind(actor.as_slice()).bind(&self.control_domain).fetch_all(&self.db).await?)
    }

    pub async fn manifest(&self) -> Result<Vec<OriginManifest>, OrganizationError> {
        Ok(sqlx::query_as::<_, OriginManifest>(
            "SELECT domain, floor(extract(epoch FROM verified_until))::bigint AS verified_until_unix
             FROM organization_routing_domain WHERE verified_until > statement_timestamp() AND billing_domain=$1
             ORDER BY domain",
        ).bind(&self.control_domain).fetch_all(&self.db).await?)
    }

    pub async fn set_admin(
        &self,
        actor: &[u8; 32],
        domain: &str,
        identity: &[u8; 32],
        enabled: bool,
    ) -> Result<(), OrganizationError> {
        self.domain_allowed(domain)?;
        let mut tx = self.db.begin().await?;
        self.lock_actor(&mut tx, actor).await?;
        let target = self.lock_domain(&mut tx, domain).await?;
        if &target != actor || actor == identity {
            return Err(OrganizationError::Missing);
        }
        if enabled {
            self.active_domain_limit(&mut tx, &target).await?;
            self.require_account(&mut tx, identity).await?;
            let existing: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM organization_admin WHERE domain=$1 AND revoked_at IS NULL AND identity <> $2",
            ).bind(domain).bind(identity.as_slice()).fetch_one(&mut *tx).await?;
            if existing >= 8 {
                return Err(OrganizationError::Conflict);
            }
            sqlx::query(
                "INSERT INTO organization_admin (domain,identity) VALUES ($1,$2)
                 ON CONFLICT(domain,identity) DO UPDATE SET revoked_at=NULL, granted_at=statement_timestamp()",
            ).bind(domain).bind(identity.as_slice()).execute(&mut *tx).await?;
        } else {
            sqlx::query(
                "UPDATE organization_admin SET revoked_at=coalesce(revoked_at,statement_timestamp())
                 WHERE domain=$1 AND identity=$2",
            ).bind(domain).bind(identity.as_slice()).execute(&mut *tx).await?;
        }
        self.audit(
            &mut tx,
            domain,
            actor,
            if enabled {
                "admin_granted"
            } else {
                "admin_revoked"
            },
            None,
            Some(identity),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn invite(
        &self,
        actor: &[u8; 32],
        domain: &str,
        name: &str,
        recipient: &[u8; 32],
    ) -> Result<(), OrganizationError> {
        self.domain_allowed(domain)?;
        if !valid_recipient_name(name) {
            return Err(OrganizationError::Request);
        }
        let mut tx = self.db.begin().await?;
        self.lock_actor(&mut tx, actor).await?;
        let owner = self.lock_domain(&mut tx, domain).await?;
        self.require_admin(&mut tx, actor, domain).await?;
        self.active_domain_limit(&mut tx, &owner).await?;
        self.require_verified(&mut tx, domain).await?;
        self.require_account(&mut tx, recipient).await?;
        let used: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM organization_recipient WHERE domain=$1 AND revoked_at IS NULL
             AND name <> $2 AND (accepted_at IS NOT NULL OR expires_at > statement_timestamp())",
        )
        .bind(domain)
        .bind(name)
        .fetch_one(&mut *tx)
        .await?;
        if used >= 32 {
            return Err(OrganizationError::Conflict);
        }
        let changed = sqlx::query(
            "INSERT INTO organization_recipient (domain,name,recipient,invited_by,expires_at)
             SELECT $1,$2,$3,$4,statement_timestamp()+interval '48 hours'
               WHERE NOT EXISTS (SELECT 1 FROM address WHERE domain=$1 AND name=$2)
             ON CONFLICT(domain,name) DO UPDATE SET recipient=EXCLUDED.recipient, invited_by=EXCLUDED.invited_by,
                expires_at=EXCLUDED.expires_at, revoked_at=NULL
             WHERE organization_recipient.accepted_at IS NULL AND (
                organization_recipient.revoked_at IS NOT NULL OR organization_recipient.expires_at <= statement_timestamp()
                OR organization_recipient.recipient=EXCLUDED.recipient)",
        ).bind(domain).bind(name).bind(recipient.as_slice()).bind(actor.as_slice())
         .execute(&mut *tx).await?;
        if changed.rows_affected() != 1 {
            return Err(OrganizationError::Conflict);
        }
        self.audit(
            &mut tx,
            domain,
            actor,
            "recipient_invited",
            Some(name),
            Some(recipient),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn accept(
        &self,
        actor: &[u8; 32],
        domain: &str,
        name: &str,
    ) -> Result<(), OrganizationError> {
        self.domain_allowed(domain)?;
        if !valid_recipient_name(name) {
            return Err(OrganizationError::Request);
        }
        let mut tx = self.db.begin().await?;
        self.lock_actor(&mut tx, actor).await?;
        let owner = self.lock_domain(&mut tx, domain).await?;
        self.active_domain_limit(&mut tx, &owner).await?;
        self.require_verified(&mut tx, domain).await?;
        let previous: Option<bool> = sqlx::query_scalar(
            "SELECT accepted_at IS NOT NULL FROM organization_recipient
             WHERE domain=$1 AND name=$2 AND recipient=$3 AND revoked_at IS NULL
               AND (accepted_at IS NOT NULL OR expires_at > statement_timestamp())",
        )
        .bind(domain)
        .bind(name)
        .bind(actor.as_slice())
        .fetch_optional(&mut *tx)
        .await?;
        match previous {
            Some(true) => return Ok(()),
            None => return Err(OrganizationError::Missing),
            Some(false) => {}
        }
        sqlx::query("UPDATE organization_recipient SET accepted_at=statement_timestamp() WHERE domain=$1 AND name=$2")
            .bind(domain).bind(name).execute(&mut *tx).await?;
        let inserted = sqlx::query(
            "INSERT INTO organization_address_write (domain,name,owner,kind) VALUES ($1,$2,$3,'alias') ON CONFLICT DO NOTHING",
        ).bind(domain).bind(name).bind(actor.as_slice()).execute(&mut *tx).await?;
        if inserted.rows_affected() != 1 {
            return Err(OrganizationError::Conflict);
        }
        self.audit(
            &mut tx,
            domain,
            actor,
            "recipient_accepted",
            Some(name),
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn revoke(
        &self,
        actor: &[u8; 32],
        domain: &str,
        name: &str,
    ) -> Result<(), OrganizationError> {
        self.domain_allowed(domain)?;
        if !valid_recipient_name(name) {
            return Err(OrganizationError::Request);
        }
        let mut tx = self.db.begin().await?;
        self.lock_actor(&mut tx, actor).await?;
        self.lock_domain(&mut tx, domain).await?;
        self.require_admin(&mut tx, actor, domain).await?;
        let stopped = sqlx::query(
            "UPDATE organization_recipient SET revoked_at=coalesce(revoked_at,statement_timestamp())
             WHERE domain=$1 AND name=$2",
        ).bind(domain).bind(name).execute(&mut *tx).await?;
        if stopped.rows_affected() != 1 {
            return Err(OrganizationError::Missing);
        }
        self.audit(
            &mut tx,
            domain,
            actor,
            "recipient_revoked",
            Some(name),
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn recipients(
        &self,
        actor: &[u8; 32],
        domain: &str,
    ) -> Result<Vec<RecipientView>, OrganizationError> {
        self.domain_allowed(domain)?;
        let mut tx = self.db.begin().await?;
        self.require_admin(&mut tx, actor, domain).await?;
        let results = sqlx::query_as::<_, RecipientView>(
            "SELECT name, encode(recipient,'hex') AS recipient, accepted_at IS NOT NULL AS accepted,
                   revoked_at IS NOT NULL AS revoked
             FROM organization_recipient WHERE domain=$1 ORDER BY
                 (revoked_at IS NULL AND (accepted_at IS NOT NULL OR expires_at > statement_timestamp())) DESC,
                 expires_at DESC, name LIMIT 64",
        ).bind(domain).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        Ok(results)
    }

    pub async fn invitations(
        &self,
        actor: &[u8; 32],
    ) -> Result<serde_json::Value, OrganizationError> {
        let entries: Vec<(String, String, bool)> = sqlx::query_as(
            "SELECT r.domain,name,accepted_at IS NOT NULL AS accepted
             FROM organization_recipient r JOIN organization_domain d USING (domain)
             WHERE recipient=$1 AND d.billing_domain=$2 AND revoked_at IS NULL
              AND (accepted_at IS NOT NULL OR expires_at > statement_timestamp())
             ORDER BY expires_at DESC LIMIT 64",
        )
        .bind(actor.as_slice())
        .bind(&self.control_domain)
        .fetch_all(&self.db)
        .await?;
        Ok(serde_json::json!(
            entries
                .into_iter()
                .map(|(domain, name, accepted)| {
                    serde_json::json!({"domain":domain,"name":name,"accepted":accepted})
                })
                .collect::<Vec<_>>()
        ))
    }

    async fn audit(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        domain: &str,
        actor: &[u8; 32],
        action: &str,
        name: Option<&str>,
        subject: Option<&[u8; 32]>,
    ) -> Result<(), OrganizationError> {
        sqlx::query("INSERT INTO organization_audit (id,domain,actor,action,name,subject) VALUES ($1,$2,$3,$4,$5,$6)")
            .bind(Uuid::new_v4()).bind(domain).bind(actor.as_slice()).bind(action).bind(name)
            .bind(subject.map(<[u8; 32]>::as_slice)).execute(&mut **tx).await?;
        Ok(())
    }

    async fn lock_actor(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        actor: &[u8; 32],
    ) -> Result<(), OrganizationError> {
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtextextended('cas-organization-owner:' || $1,0))",
        )
        .bind(hex::encode(actor))
        .execute(&mut **tx)
        .await?;
        self.require_account(tx, actor).await
    }

    async fn require_account(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        key: &[u8; 32],
    ) -> Result<(), OrganizationError> {
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM account a JOIN address d ON d.owner=a.pubkey
             WHERE a.pubkey=$1 AND a.suspended_at IS NULL AND d.domain=$2 AND d.kind='free')",
        )
        .bind(key.as_slice())
        .bind(&self.control_domain)
        .fetch_one(&mut **tx)
        .await?;
        if !known {
            return Err(OrganizationError::Missing);
        }
        Ok(())
    }

    async fn lock_domain(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        domain: &str,
    ) -> Result<[u8; 32], OrganizationError> {
        let owner: Vec<u8> = sqlx::query_scalar(
            "SELECT owner FROM organization_domain WHERE domain=$1 AND billing_domain=$2 FOR UPDATE",
        )
            .bind(domain)
            .bind(&self.control_domain)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(OrganizationError::Missing)?;
        owner.try_into().map_err(|_| OrganizationError::Storage)
    }

    async fn require_admin(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        actor: &[u8; 32],
        domain: &str,
    ) -> Result<(), OrganizationError> {
        let permitted: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM organization_domain d LEFT JOIN organization_admin a
                ON d.domain=a.domain AND a.identity=$2 AND a.revoked_at IS NULL
             WHERE d.domain=$1 AND d.billing_domain=$3 AND (d.owner=$2 OR a.identity IS NOT NULL))",
        )
        .bind(domain)
        .bind(actor.as_slice())
        .bind(&self.control_domain)
        .fetch_one(&mut **tx)
        .await?;
        if !permitted {
            return Err(OrganizationError::Missing);
        }
        Ok(())
    }

    async fn require_verified(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        domain: &str,
    ) -> Result<(), OrganizationError> {
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM organization_routing_domain
             WHERE domain=$1 AND verified_until > statement_timestamp())",
        )
        .bind(domain)
        .fetch_one(&mut **tx)
        .await?;
        if !active {
            return Err(OrganizationError::Unverified);
        }
        Ok(())
    }

    async fn active_domain_limit(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &[u8; 32],
    ) -> Result<i32, OrganizationError> {
        sqlx::query_scalar(
            "SELECT domain_limit FROM organization_subscription
             WHERE owner=$1 AND billing_domain=$2 AND active_until > statement_timestamp()",
        )
        .bind(owner.as_slice())
        .bind(&self.control_domain)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(OrganizationError::Entitlement)
    }
}

fn proof_name(domain: &str) -> String {
    format!("_cas.{domain}.")
}

fn valid_recipient_name(name: &str) -> bool {
    crate::lnurl::valid_name(name) && !name.starts_with("npub1")
}

pub fn valid_domain(domain: &str) -> bool {
    fn alnum(byte: &u8) -> bool {
        byte.is_ascii_lowercase() || byte.is_ascii_digit()
    }
    (4..=248).contains(&domain.len())
        && domain.parse::<IpAddr>().is_err()
        && domain.split_once('.').is_some()
        && domain
            .rsplit('.')
            .next()
            .is_some_and(|label| label.as_bytes().first().is_some_and(u8::is_ascii_lowercase))
        && domain.split('.').all(|label| {
            let bytes = label.as_bytes();
            (1..=63).contains(&bytes.len())
                && bytes.first().is_some_and(alnum)
                && bytes.last().is_some_and(alnum)
                && bytes.iter().all(|byte| alnum(byte) || *byte == b'-')
        })
}
