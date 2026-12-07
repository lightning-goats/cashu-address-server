//! Read-only, origin-scoped Organization automation.

use std::{path::Path, sync::Arc};

use axum::{
    Json, Router,
    extract::{OriginalUri, State},
    http::{HeaderMap, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use url::Url;
use uuid::Uuid;

use super::{DomainDns, Organization, OrganizationError};
use crate::membership::http::{forward, private, unix_client};

const STATUS: &str = "/api/v1/organization/automation/domain";
const SETTLEMENTS: &str = "/api/v1/organization/automation/settlements";

#[derive(Debug, Copy, Clone, PartialEq, Eq, Deserialize, Serialize, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    DomainStatus,
    Settlements,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewToken {
    pub domain: String,
    pub scope: Scope,
    pub alias: Option<String>,
    #[serde(default)]
    pub share_amount: bool,
    pub hours: i32,
}

#[derive(Serialize)]
pub struct IssuedToken {
    pub id: Uuid,
    pub token: String,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct TokenRecord {
    id: Uuid,
    domain: String,
    scope: Scope,
    alias: Option<String>,
    share_amount: bool,
    expires_unix: i64,
}

impl<D: DomainDns> Organization<D> {
    pub async fn create_token(
        &self,
        actor: &[u8; 32],
        request: NewToken,
    ) -> Result<IssuedToken, OrganizationError> {
        self.domain_allowed(&request.domain)?;
        if !(1..=168).contains(&request.hours)
            || (request.scope == Scope::Settlements) != request.alias.is_some()
            || (request.scope == Scope::DomainStatus && request.share_amount)
            || request
                .alias
                .as_deref()
                .is_some_and(|name| !super::valid_recipient_name(name))
        {
            return Err(OrganizationError::Request);
        }
        let mut tx = self.db.begin().await?;
        self.lock_actor(&mut tx, actor).await?;
        let owner = self.lock_domain(&mut tx, &request.domain).await?;
        let allowed = match request.scope {
            Scope::DomainStatus => &owner == actor,
            Scope::Settlements => sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM organization_recipient
                 WHERE domain=$1 AND name=$2 AND recipient=$3 AND accepted_at IS NOT NULL AND revoked_at IS NULL)",
            ).bind(&request.domain).bind(&request.alias).bind(actor.as_slice())
             .fetch_one(&mut *tx).await?,
        };
        if !allowed {
            return Err(OrganizationError::Missing);
        }
        self.active_domain_limit(&mut tx, &owner).await?;
        let id = Uuid::new_v4();
        let token = hex::encode(rand::random::<[u8; 32]>());
        let inserted = sqlx::query(
            "INSERT INTO organization_automation_token
                (id,token_digest,issuer,domain,scope,alias,share_amount,expires_at)
             SELECT $1,$2,$3,$4,$5,$6,$7,
                least(statement_timestamp()+make_interval(hours=>$8),t.active_until)
             FROM organization_domain d JOIN organization_subscription t
                ON (t.owner,t.billing_domain)=(d.owner,d.billing_domain)
             WHERE d.domain=$4 AND t.active_until > statement_timestamp()
              AND (SELECT count(*) FROM organization_automation_token WHERE issuer=$3
                AND revoked_at IS NULL AND expires_at > statement_timestamp()) < 10",
        )
        .bind(id)
        .bind(Sha256::digest(token.as_bytes()).as_slice())
        .bind(actor.as_slice())
        .bind(&request.domain)
        .bind(request.scope)
        .bind(&request.alias)
        .bind(request.share_amount)
        .bind(request.hours)
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() != 1 {
            return Err(OrganizationError::Conflict);
        }
        self.audit(
            &mut tx,
            &request.domain,
            actor,
            "token_created",
            request.alias.as_deref(),
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(IssuedToken { id, token })
    }

    pub async fn tokens(&self, actor: &[u8; 32]) -> Result<Vec<TokenRecord>, OrganizationError> {
        Ok(sqlx::query_as::<_, TokenRecord>(
            "SELECT k.id,k.domain,k.scope,k.alias,k.share_amount,
               floor(extract(epoch FROM k.expires_at))::bigint AS expires_unix
             FROM organization_automation_token k JOIN organization_domain d USING (domain)
             WHERE k.issuer=$1 AND d.billing_domain=$2 AND k.revoked_at IS NULL
                AND k.expires_at > statement_timestamp() ORDER BY k.expires_at",
        )
        .bind(actor.as_slice())
        .bind(&self.control_domain)
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn revoke_token(&self, actor: &[u8; 32], id: Uuid) -> Result<(), OrganizationError> {
        let mut tx = self.db.begin().await?;
        self.lock_actor(&mut tx, actor).await?;
        let changed: Option<(String, Option<String>)> = sqlx::query_as(
            "UPDATE organization_automation_token k SET revoked_at=coalesce(k.revoked_at,statement_timestamp())
             FROM organization_domain d
             WHERE d.domain=k.domain AND d.billing_domain=$3 AND k.id=$1 AND k.issuer=$2
             RETURNING k.domain,k.alias",
        ).bind(id).bind(actor.as_slice()).bind(&self.control_domain).fetch_optional(&mut *tx).await?;
        let (domain, alias) = changed.ok_or(OrganizationError::Missing)?;
        self.audit(
            &mut tx,
            &domain,
            actor,
            "token_revoked",
            alias.as_deref(),
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

pub struct Automation {
    db: PgPool,
    billing_domain: String,
}

impl Automation {
    pub fn new(db: PgPool, origin: &Url) -> Result<Self, OrganizationError> {
        if origin.scheme() != "https"
            || origin.path() != "/"
            || origin.query().is_some()
            || origin.fragment().is_some()
            || !origin.username().is_empty()
            || origin.password().is_some()
        {
            return Err(OrganizationError::Configuration);
        }
        let billing_domain = origin
            .domain()
            .ok_or(OrganizationError::Configuration)?
            .to_owned();
        Ok(Self { db, billing_domain })
    }

    pub async fn domain_status(&self, token: &str) -> Result<Value, OrganizationError> {
        let digest = token_digest(token)?;
        let (domain, routable): (String, bool) = sqlx::query_as(
            "SELECT domain,routable FROM organization_automation_authorization
             WHERE token_digest=$1 AND billing_domain=$2 AND scope='domain_status'",
        )
        .bind(digest.as_slice())
        .bind(&self.billing_domain)
        .fetch_optional(&self.db)
        .await?
        .ok_or(OrganizationError::Missing)?;
        Ok(json!({"version":1,"domain":domain,"routable":routable}))
    }

    pub async fn settlements(&self, token: &str, after: i64) -> Result<Value, OrganizationError> {
        if after < 0 {
            return Err(OrganizationError::Request);
        }
        let digest = token_digest(token)?;
        let mut tx = self.db.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '3s'")
            .execute(&mut *tx)
            .await?;
        let raw: String = sqlx::query_scalar(
            "SELECT coalesce((SELECT jsonb_agg(e.body ORDER BY e.position) FROM (
                SELECT p.position, jsonb_strip_nulls(jsonb_build_object(
                   'cursor',p.position,'id',p.event_id,'type','payment.settled','settled_unix',p.settled_unix,
                   'amount_sat',CASE WHEN a.share_amount THEN p.amount_sat END
                )) AS body
                FROM organization_settlement_event p
                WHERE p.domain=a.domain AND p.alias=a.alias AND p.position > $3
                ORDER BY p.position LIMIT 51
             ) e), '[]'::jsonb)::text
             FROM organization_automation_authorization a
             WHERE token_digest=$1 AND billing_domain=$2 AND scope='settlements'",
        ).bind(digest.as_slice()).bind(&self.billing_domain).bind(after).fetch_optional(&mut *tx).await?
         .ok_or(OrganizationError::Missing)?;
        tx.commit().await?;
        let mut events: Vec<Value> =
            serde_json::from_str(&raw).map_err(|_| OrganizationError::Storage)?;
        let more = events.len() > 50;
        events.truncate(50);
        let next = events
            .last()
            .and_then(|row| row["cursor"].as_i64())
            .unwrap_or(after);
        Ok(json!({"version":1,"events":events,"next_after":next,"more":more}))
    }
}

fn token_digest(token: &str) -> Result<[u8; 32], OrganizationError> {
    if token.len() != 64
        || !token
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(OrganizationError::Missing);
    }
    Ok(Sha256::digest(token.as_bytes()).into())
}

pub fn router(service: Arc<Automation>) -> Router {
    Router::new()
        .route(STATUS, get(read))
        .route(SETTLEMENTS, get(read))
        .layer(middleware::map_response(private))
        .with_state(service)
}

pub fn edge_router(socket: &Path) -> Result<Router, &'static str> {
    Ok(Router::new()
        .route(STATUS, get(forward))
        .route(SETTLEMENTS, get(forward))
        .layer(middleware::map_response(private))
        .with_state(unix_client(socket)?))
}

async fn read(
    State(service): State<Arc<Automation>>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let mut values = headers.get_all(header::AUTHORIZATION).iter();
        let token = values
            .next()
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .ok_or(OrganizationError::Missing)?;
        if values.next().is_some() {
            return Err(OrganizationError::Missing);
        }
        match uri.path() {
            STATUS if uri.query().is_none() => service.domain_status(token).await,
            SETTLEMENTS => {
                let after = match uri.query() {
                    None => 0,
                    Some(raw) => raw
                        .strip_prefix("after=")
                        .filter(|text| {
                            !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
                        })
                        .and_then(|text| text.parse::<i64>().ok())
                        .ok_or(OrganizationError::Request)?,
                };
                service.settlements(token, after).await
            }
            _ => Err(OrganizationError::Request),
        }
    }
    .await;
    match result {
        Ok(value) => Json(value).into_response(),
        Err(OrganizationError::Request) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Invalid automation request."})),
        )
            .into_response(),
        Err(OrganizationError::Missing) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"Automation scope unavailable."})),
        )
            .into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"Automation data unavailable."})),
        )
            .into_response(),
    }
}
