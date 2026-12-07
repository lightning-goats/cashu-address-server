//! Creator-owned webhook configuration and aggregate delivery status.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{MemberError, MemberService, Merchant, valid_alias};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subscribe {
    pub campaign: String,
    pub destination: String,
    #[serde(default)]
    pub share_amount: bool,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct WebhookStatus {
    id: Uuid,
    campaign: String,
    destination: String,
    share_amount: bool,
    pending: i64,
    delivered: i64,
    exhausted: i64,
    overflow_count: i64,
}

impl<M: Merchant> MemberService<M> {
    pub async fn subscribe_webhook(
        &self,
        owner: &[u8; 32],
        form: Subscribe,
    ) -> Result<Uuid, MemberError> {
        if !valid_alias(&form.campaign) {
            return Err(MemberError::Request);
        }
        let destination = self
            .webhook_policy
            .as_ref()
            .ok_or(MemberError::Missing)?
            .parse(&form.destination)
            .ok_or(MemberError::Request)?;
        let mut tx = self.db.begin().await?;
        self.lock_account(&mut tx, owner, true).await?;
        self.creator_limit(&mut tx, owner).await?;
        let id: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM creator_webhook_subscription
             WHERE domain = $1 AND campaign = $2 AND owner = $3 AND revoked_at IS NULL
               AND destination = $4 AND share_amount = $5",
        )
        .bind(&self.domain)
        .bind(&form.campaign)
        .bind(owner.as_slice())
        .bind(destination.as_str())
        .bind(form.share_amount)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = id {
            return Ok(id);
        }
        sqlx::query(
            "UPDATE creator_webhook_subscription SET revoked_at = statement_timestamp()
             WHERE domain = $1 AND campaign = $2 AND owner = $3 AND revoked_at IS NULL",
        )
        .bind(&self.domain)
        .bind(&form.campaign)
        .bind(owner.as_slice())
        .execute(&mut *tx)
        .await?;
        let id = Uuid::new_v4();
        let subscribed = sqlx::query(
            "INSERT INTO creator_webhook_subscription (id, domain, campaign, owner, destination, share_amount)
             SELECT $1,$2,$3,$4,$5,$6 WHERE EXISTS (
                SELECT 1 FROM creator_campaign WHERE domain = $2 AND name = $3 AND owner = $4)",
        ).bind(id).bind(&self.domain).bind(form.campaign).bind(owner.as_slice())
         .bind(destination.as_str()).bind(form.share_amount).execute(&mut *tx).await?;
        if subscribed.rows_affected() != 1 {
            return Err(MemberError::Missing);
        }
        tx.commit().await?;
        Ok(id)
    }

    pub async fn revoke_webhook(&self, owner: &[u8; 32], id: Uuid) -> Result<(), MemberError> {
        let mut tx = self.db.begin().await?;
        self.lock_account(&mut tx, owner, false).await?;
        let retired = sqlx::query(
            "UPDATE creator_webhook_subscription SET revoked_at = coalesce(revoked_at, statement_timestamp())
             WHERE id = $1 AND domain = $2 AND owner = $3",
        ).bind(id).bind(&self.domain).bind(owner.as_slice()).execute(&mut *tx).await?;
        if retired.rows_affected() != 1 {
            return Err(MemberError::Missing);
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn webhook_status(
        &self,
        owner: &[u8; 32],
    ) -> Result<Vec<WebhookStatus>, MemberError> {
        let mut tx = self.db.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '3s'")
            .execute(&mut *tx)
            .await?;
        let rows = sqlx::query_as::<_, WebhookStatus>(
            "SELECT s.id, s.campaign, s.destination, s.share_amount, s.overflow_count,
                coalesce(q.pending,0) AS pending, coalesce(q.delivered,0) AS delivered, coalesce(q.exhausted,0) AS exhausted
             FROM creator_webhook_subscription s
             LEFT JOIN creator_webhook_queue_summary q ON s.id = q.subscription
             WHERE s.domain = $1 AND s.owner = $2 AND s.revoked_at IS NULL ORDER BY s.campaign",
        ).bind(&self.domain).bind(owner.as_slice()).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        Ok(rows)
    }
}
