//! Opt-in member reminders and aggregate Creator views.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{MemberError, MemberService, Merchant, valid_alias};

#[derive(Default, Deserialize, Serialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    pub renewal_reminders: bool,
    pub creator_reports: bool,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct CampaignRow {
    pub campaign: String,
    pub day: String,
    pub paid_count: i64,
    pub received_sats: i64,
    pub issued_count: i64,
    pub issued_sats: i64,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct OverlayLink {
    id: Uuid,
    campaign: String,
    expires_unix: i64,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct OverlayTotals {
    goal_sats: i64,
    received_sats: i64,
}

impl<M: Merchant> MemberService<M> {
    pub async fn save_preferences(
        &self,
        owner: &[u8; 32],
        preferences: Preferences,
    ) -> Result<Preferences, MemberError> {
        let mut tx = self.db.begin().await?;
        self.lock_account(&mut tx, owner, true).await?;
        if preferences.creator_reports {
            self.creator_limit(&mut tx, owner).await?;
        }
        sqlx::query(
            "INSERT INTO membership_preferences (owner, domain, renewal_reminders, creator_reports)
             VALUES ($1,$2,$3,$4) ON CONFLICT (owner,domain) DO UPDATE SET
                renewal_reminders = EXCLUDED.renewal_reminders, creator_reports = EXCLUDED.creator_reports",
        ).bind(owner.as_slice()).bind(&self.domain).bind(preferences.renewal_reminders)
          .bind(preferences.creator_reports).execute(&mut *tx).await?;
        // Disabling aggregate sharing also revokes any previously issued links.
        if !preferences.creator_reports {
            sqlx::query(
                "UPDATE creator_overlay SET revoked_at = statement_timestamp()
                 WHERE owner = $1 AND domain = $2 AND revoked_at IS NULL",
            )
            .bind(owner.as_slice())
            .bind(&self.domain)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(preferences)
    }

    pub(super) async fn creator_entitlement(
        &self,
        owner: &[u8; 32],
    ) -> Result<serde_json::Value, MemberError> {
        let preferences = sqlx::query_as::<_, Preferences>(
            "SELECT renewal_reminders, creator_reports FROM membership_preferences
             WHERE owner = $1 AND domain = $2",
        )
        .bind(owner.as_slice())
        .bind(&self.domain)
        .fetch_optional(&self.db)
        .await?
        .unwrap_or_default();
        let notices: Vec<(String, String, i64)> = if preferences.renewal_reminders {
            sqlx::query_as(
                "SELECT plan,
                    CASE WHEN active_until <= statement_timestamp() THEN 'grace' ELSE 'renewal' END,
                    floor(extract(epoch FROM CASE WHEN active_until <= statement_timestamp() THEN grace_until ELSE active_until END))::bigint
                 FROM membership_term WHERE owner = $1 AND domain = $2
                   AND grace_until > statement_timestamp()
                   AND active_until <= statement_timestamp() + interval '7 days'
                 ORDER BY plan",
            ).bind(owner.as_slice()).bind(&self.domain).fetch_all(&self.db).await?
        } else {
            Vec::new()
        };
        let campaigns: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM creator_campaign WHERE owner = $1 AND domain = $2 ORDER BY name",
        )
        .bind(owner.as_slice())
        .bind(&self.domain)
        .fetch_all(&self.db)
        .await?;
        let overlays = sqlx::query_as::<_, OverlayLink>(
            "SELECT id, name AS campaign, floor(extract(epoch FROM expires_at))::bigint AS expires_unix
             FROM creator_overlay WHERE owner = $1 AND domain = $2 AND revoked_at IS NULL
               AND expires_at > statement_timestamp()
             ORDER BY expires_at",
        ).bind(owner.as_slice()).bind(&self.domain).fetch_all(&self.db).await?;
        let term: Option<super::Entitlement> = if self.creator.is_some() {
            sqlx::query_as(
                "SELECT floor(extract(epoch FROM active_until))::bigint AS active_until_unix,
                        floor(extract(epoch FROM grace_until))::bigint AS grace_until_unix, alias_limit,
                        CASE WHEN active_until > statement_timestamp() THEN 'active'
                             WHEN grace_until > statement_timestamp() THEN 'grace' ELSE 'expired' END AS state
                 FROM membership_term WHERE owner=$1 AND domain=$2 AND plan='creator'",
            ).bind(owner.as_slice()).bind(&self.domain).fetch_optional(&self.db).await?
        } else {
            None
        };
        let limit = term
            .as_ref()
            .filter(|term| term.state == "active")
            .map(|term| term.alias_limit);
        let notices: Vec<_> = notices.into_iter().map(|(plan, state, expires_unix)| {
            serde_json::json!({"plan": plan, "state": state, "expires_unix": expires_unix})
        }).collect();
        Ok(serde_json::json!({
            "preferences": preferences, "notices": notices, "campaigns": campaigns,
            "creator_alias_limit": limit, "term": term, "overlays": overlays,
            "webhooks_enabled": self.webhook_policy.is_some(),
        }))
    }

    pub(super) async fn creator_limit(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &[u8; 32],
    ) -> Result<i32, MemberError> {
        if self.creator.is_none() {
            return Err(MemberError::Missing);
        }
        sqlx::query_scalar(
            "SELECT alias_limit FROM membership_term WHERE owner=$1 AND domain=$2 AND plan='creator'
              AND active_until > statement_timestamp()",
        ).bind(owner.as_slice()).bind(&self.domain).fetch_optional(&mut **tx).await?
         .ok_or(MemberError::Missing)
    }

    pub async fn claim_campaign(&self, owner: &[u8; 32], name: &str) -> Result<(), MemberError> {
        if !valid_alias(name) {
            return Err(MemberError::Request);
        }
        let mut tx = self.db.begin().await?;
        self.lock_account(&mut tx, owner, true).await?;
        let limit = self.creator_limit(&mut tx, owner).await?;
        self.lock_name(&mut tx, name).await?;
        if let Some((prior, kind)) = self.address_owner(&mut tx, name).await? {
            return if prior.as_deref() == Some(owner.as_slice()) && kind == "campaign" {
                Ok(())
            } else {
                Err(MemberError::Conflict)
            };
        }
        let inserted = sqlx::query(
            "INSERT INTO membership_alias (domain, name, owner, kind)
             SELECT $1,$2,$3,'alias' WHERE (SELECT count(*) FROM creator_campaign
                 WHERE domain=$1 AND owner=$3) < $4
               AND NOT EXISTS (SELECT 1 FROM membership_name_hold
                 WHERE domain=$1 AND name=$2 AND expires_at > statement_timestamp())
             ON CONFLICT DO NOTHING",
        )
        .bind(&self.domain)
        .bind(name)
        .bind(owner.as_slice())
        .bind(limit)
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() != 1 {
            return Err(MemberError::Conflict);
        }
        sqlx::query("INSERT INTO creator_campaign (domain,name,owner) VALUES ($1,$2,$3)")
            .bind(&self.domain)
            .bind(name)
            .bind(owner.as_slice())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn allow_reports(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &[u8; 32],
    ) -> Result<(), MemberError> {
        self.creator_limit(tx, owner).await?;
        let opted_in: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM membership_preferences
              WHERE owner=$1 AND domain=$2 AND creator_reports)",
        )
        .bind(owner.as_slice())
        .bind(&self.domain)
        .fetch_one(&mut **tx)
        .await?;
        if !opted_in {
            return Err(MemberError::Missing);
        }
        Ok(())
    }

    pub async fn campaign_report(
        &self,
        owner: &[u8; 32],
        days: i32,
    ) -> Result<Vec<CampaignRow>, MemberError> {
        if !(1..=31).contains(&days) {
            return Err(MemberError::Request);
        }
        let mut tx = self.db.begin().await?;
        self.lock_account(&mut tx, owner, true).await?;
        self.allow_reports(&mut tx, owner).await?;
        sqlx::query("SET LOCAL statement_timeout = '3s'")
            .execute(&mut *tx)
            .await?;
        let rows = sqlx::query_as::<_, CampaignRow>(
            "SELECT name AS campaign, to_char(day,'YYYY-MM-DD') AS day, paid_count,
                    received_sats, issued_count, issued_sats
             FROM creator_daily_totals WHERE owner=$1 AND domain=$2
              AND day > (statement_timestamp() AT TIME ZONE 'UTC')::date - $3
             ORDER BY day DESC, name",
        )
        .bind(owner.as_slice())
        .bind(&self.domain)
        .bind(days)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(rows)
    }

    pub async fn create_overlay(
        &self,
        owner: &[u8; 32],
        campaign: &str,
        goal_sats: i64,
        hours: i32,
    ) -> Result<(Uuid, String), MemberError> {
        if !valid_alias(campaign)
            || !(1..=2_100_000_000_000_000).contains(&goal_sats)
            || !(1..=168).contains(&hours)
        {
            return Err(MemberError::Request);
        }
        let mut tx = self.db.begin().await?;
        self.lock_account(&mut tx, owner, true).await?;
        self.allow_reports(&mut tx, owner).await?;
        let id = Uuid::new_v4();
        let token = hex::encode(rand::random::<[u8; 32]>());
        let result = sqlx::query(
            "INSERT INTO creator_overlay (id, token_digest, domain, name, owner, goal_sats, start_day, expires_at)
             SELECT $1,$2,$3,$4,$5,$6,(statement_timestamp() AT TIME ZONE 'UTC')::date,
                statement_timestamp() + make_interval(hours => $7)
             WHERE EXISTS (SELECT 1 FROM creator_campaign WHERE domain=$3 AND name=$4 AND owner=$5)
               AND (SELECT count(*) FROM creator_overlay WHERE domain=$3 AND owner=$5
                    AND revoked_at IS NULL AND expires_at > statement_timestamp()) < 10",
        ).bind(id).bind(Sha256::digest(token.as_bytes()).as_slice()).bind(&self.domain)
          .bind(campaign).bind(owner.as_slice()).bind(goal_sats).bind(hours).execute(&mut *tx).await?;
        if result.rows_affected() != 1 {
            return Err(MemberError::Missing);
        }
        tx.commit().await?;
        Ok((id, token))
    }

    pub async fn revoke_overlay(&self, owner: &[u8; 32], id: Uuid) -> Result<(), MemberError> {
        let mut tx = self.db.begin().await?;
        self.lock_account(&mut tx, owner, false).await?;
        let result = sqlx::query(
            "UPDATE creator_overlay SET revoked_at=coalesce(revoked_at,statement_timestamp())
             WHERE id=$1 AND domain=$2 AND owner=$3",
        )
        .bind(id)
        .bind(&self.domain)
        .bind(owner.as_slice())
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() != 1 {
            return Err(MemberError::Missing);
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn overlay_totals(&self, token: &str) -> Result<OverlayTotals, MemberError> {
        if self.creator.is_none() || !super::valid_reference(token) {
            return Err(MemberError::Missing);
        }
        let mut tx = self.db.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '3s'")
            .execute(&mut *tx)
            .await?;
        let totals = sqlx::query_as::<_, OverlayTotals>(
            "SELECT o.goal_sats, coalesce((SELECT sum(c.received_sats)::bigint FROM creator_daily_totals c
                    WHERE c.owner=o.owner AND c.domain=o.domain AND c.name=o.name AND c.day >= o.start_day),0) AS received_sats
             FROM creator_overlay o JOIN account a ON a.pubkey=o.owner
             JOIN membership_term m USING (owner,domain)
             JOIN membership_preferences p USING (owner,domain)
             WHERE o.token_digest=$1 AND o.domain=$2 AND o.revoked_at IS NULL AND o.expires_at > statement_timestamp()
               AND a.suspended_at IS NULL AND m.plan='creator' AND m.active_until > statement_timestamp() AND p.creator_reports",
        ).bind(Sha256::digest(token.as_bytes()).as_slice()).bind(&self.domain).fetch_optional(&mut *tx).await?
         .ok_or(MemberError::Missing)?;
        tx.commit().await?;
        Ok(totals)
    }
}

pub fn csv(rows: &[CampaignRow]) -> String {
    use std::fmt::Write;
    let mut content =
        String::from("campaign,utc_day,paid_count,received_sats,issued_count,issued_sats\r\n");
    for row in rows {
        write!(
            content,
            "{},{},{},{},{},{}\r\n",
            row.campaign,
            row.day,
            row.paid_count,
            row.received_sats,
            row.issued_count,
            row.issued_sats
        )
        .expect("writing to a String");
    }
    content
}
