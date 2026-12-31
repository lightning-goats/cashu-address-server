//! Canonical-origin NIP-98 control routes for Organization.

use std::{path::Path, sync::Arc};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, OriginalUri, State},
    http::{HeaderMap, StatusCode, Uri, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use secp256k1::XOnlyPublicKey;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{DomainDns, Organization, OrganizationError};
use crate::membership::http::{forward, private, unix_client};

const AVAILABLE: &str = "/api/v1/organization/available";
const CHALLENGE: &str = "/api/v1/organization/challenge";
const ACTIONS: [Action; 12] = [
    Action::Begin,
    Action::Verify,
    Action::Domains,
    Action::Admin,
    Action::Invite,
    Action::Accept,
    Action::Revoke,
    Action::Recipients,
    Action::Invitations,
    Action::TokenCreate,
    Action::Tokens,
    Action::TokenRevoke,
];

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Begin,
    Verify,
    Domains,
    Admin,
    Invite,
    Accept,
    Revoke,
    Recipients,
    Invitations,
    TokenCreate,
    Tokens,
    TokenRevoke,
}

impl Action {
    fn path(self) -> &'static str {
        match self {
            Self::Begin => "/api/v1/organization/begin",
            Self::Verify => "/api/v1/organization/verify",
            Self::Domains => "/api/v1/organization/domains",
            Self::Admin => "/api/v1/organization/admin",
            Self::Invite => "/api/v1/organization/invite",
            Self::Accept => "/api/v1/organization/accept",
            Self::Revoke => "/api/v1/organization/revoke",
            Self::Recipients => "/api/v1/organization/recipients",
            Self::Invitations => "/api/v1/organization/invitations",
            Self::TokenCreate => "/api/v1/organization/token-create",
            Self::Tokens => "/api/v1/organization/tokens",
            Self::TokenRevoke => "/api/v1/organization/token-revoke",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Challenge {
    action: Action,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Domain {
    domain: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Admin {
    domain: String,
    identity: String,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invite {
    domain: String,
    name: String,
    recipient: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    domain: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenId {
    id: uuid::Uuid,
}

pub fn router<D: DomainDns + 'static>(service: Arc<Organization<D>>) -> Router {
    let mut router = Router::new()
        .route(
            AVAILABLE,
            get(|| async { Json(json!({"available": true})) }),
        )
        .route(CHALLENGE, post(challenge::<D>));
    for action in ACTIONS {
        router = router.route(action.path(), post(signed::<D>));
    }
    router
        .layer(DefaultBodyLimit::max(2048))
        .layer(middleware::map_response(private))
        .with_state(service)
}

pub fn edge_router(socket: &Path) -> Result<Router, &'static str> {
    let client = unix_client(socket)?;
    let mut router = Router::new()
        .route("/cas/organization", get(crate::site::organization_document))
        .route(AVAILABLE, get(forward))
        .route(CHALLENGE, post(forward));
    for action in ACTIONS {
        router = router.route(action.path(), post(forward));
    }
    Ok(router
        .layer(DefaultBodyLimit::max(2048))
        .layer(middleware::map_response(private))
        .with_state(client))
}

fn signed_url<D: DomainDns>(
    service: &Organization<D>,
    action: Action,
    challenge: &str,
) -> Result<url::Url, OrganizationError> {
    let mut url = service
        .origin
        .join(action.path())
        .map_err(|_| OrganizationError::Configuration)?;
    url.query_pairs_mut().append_pair("challenge", challenge);
    Ok(url)
}

async fn challenge<D: DomainDns>(
    State(service): State<Arc<Organization<D>>>,
    Json(form): Json<Challenge>,
) -> Response {
    let nonce: [u8; 32] = rand::random();
    let result = async {
        let target = signed_url(&service, form.action, &URL_SAFE_NO_PAD.encode(nonce))?;
        sqlx::query(
            "INSERT INTO enrollment_challenge(digest,domain,expires_at)
             VALUES ($1,$2,statement_timestamp()+interval '2 minutes')",
        )
        .bind(Sha256::digest(nonce).as_slice())
        .bind(&service.control_domain)
        .execute(&service.db)
        .await?;
        Ok(json!({"sign_url":target.as_str()}))
    }
    .await;
    respond(result)
}

async fn authenticate<D: DomainDns>(
    service: &Organization<D>,
    action: Action,
    uri: &Uri,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<[u8; 32], OrganizationError> {
    let encoded = uri
        .query()
        .and_then(|raw| raw.strip_prefix("challenge="))
        .filter(|encoded| encoded.len() == 43)
        .ok_or(OrganizationError::Authorization)?;
    let nonce: [u8; 32] = URL_SAFE_NO_PAD
        .decode(encoded)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .filter(|nonce| URL_SAFE_NO_PAD.encode(nonce) == encoded)
        .ok_or(OrganizationError::Authorization)?;
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let signature = values
        .next()
        .and_then(|value| value.to_str().ok())
        .ok_or(OrganizationError::Authorization)?;
    if values.next().is_some() {
        return Err(OrganizationError::Authorization);
    }
    let target = signed_url(service, action, encoded)?;
    let now = crate::membership::unix_now().map_err(|_| OrganizationError::Storage)?;
    let actor = crate::enrollment::authorize(signature, target.as_str(), body, now)
        .ok_or(OrganizationError::Authorization)?
        .to_byte_array();
    let consumed = sqlx::query(
        "UPDATE enrollment_challenge SET consumed_at=statement_timestamp()
         WHERE digest=$1 AND domain=$2 AND consumed_at IS NULL AND expires_at > statement_timestamp()",
    ).bind(Sha256::digest(nonce).as_slice()).bind(&service.control_domain)
     .execute(&service.db).await?;
    if consumed.rows_affected() != 1 {
        return Err(OrganizationError::Authorization);
    }
    Ok(actor)
}

async fn signed<D: DomainDns>(
    State(service): State<Arc<Organization<D>>>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let result = async {
        let action = ACTIONS
            .into_iter()
            .find(|action| action.path() == uri.path())
            .ok_or(OrganizationError::Request)?;
        let actor = authenticate(&service, action, &uri, &headers, &body).await?;
        match action {
            Action::Begin => {
                let form: Domain = parse(&body)?;
                Ok(json!(service.begin_domain(&actor, &form.domain).await?))
            }
            Action::Verify => {
                let form: Domain = parse(&body)?;
                service.verify_domain(&actor, &form.domain).await?;
                Ok(json!({"verified":true}))
            }
            Action::Domains if body == b"{}"[..] => {
                Ok(json!({"domains":service.domains(&actor).await?}))
            }
            Action::Invitations if body == b"{}"[..] => {
                Ok(json!({"invitations":service.invitations(&actor).await?}))
            }
            Action::Tokens if body == b"{}"[..] => {
                Ok(json!({"tokens":service.tokens(&actor).await?}))
            }
            Action::Domains | Action::Invitations | Action::Tokens => {
                Err(OrganizationError::Request)
            }
            Action::Admin => {
                let form: Admin = parse(&body)?;
                service
                    .set_admin(&actor, &form.domain, &key(&form.identity)?, form.enabled)
                    .await?;
                Ok(json!({"enabled":form.enabled}))
            }
            Action::Invite => {
                let form: Invite = parse(&body)?;
                service
                    .invite(&actor, &form.domain, &form.name, &key(&form.recipient)?)
                    .await?;
                Ok(json!({"invited":true}))
            }
            Action::Accept => {
                let form: Binding = parse(&body)?;
                service.accept(&actor, &form.domain, &form.name).await?;
                Ok(json!({"accepted":true}))
            }
            Action::Revoke => {
                let form: Binding = parse(&body)?;
                service.revoke(&actor, &form.domain, &form.name).await?;
                Ok(json!({"revoked":true}))
            }
            Action::Recipients => {
                let form: Domain = parse(&body)?;
                Ok(json!({"recipients":service.recipients(&actor, &form.domain).await?}))
            }
            Action::TokenCreate => Ok(json!(service.create_token(&actor, parse(&body)?).await?)),
            Action::TokenRevoke => {
                let form: TokenId = parse(&body)?;
                service.revoke_token(&actor, form.id).await?;
                Ok(json!({"revoked":true}))
            }
        }
    }
    .await;
    respond(result)
}

fn key(raw: &str) -> Result<[u8; 32], OrganizationError> {
    let key: XOnlyPublicKey = raw.parse().map_err(|_| OrganizationError::Request)?;
    if key.to_string() != raw {
        return Err(OrganizationError::Request);
    }
    Ok(key.to_byte_array())
}

fn parse<T: DeserializeOwned>(raw: &[u8]) -> Result<T, OrganizationError> {
    serde_json::from_slice(raw).map_err(|_| OrganizationError::Request)
}

fn respond(result: Result<Value, OrganizationError>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => {
            let (status, message) = match error {
                OrganizationError::Authorization => (
                    StatusCode::UNAUTHORIZED,
                    "A fresh signed authorization is required.",
                ),
                OrganizationError::Request => {
                    (StatusCode::BAD_REQUEST, "Invalid organization request.")
                }
                OrganizationError::Missing => {
                    (StatusCode::NOT_FOUND, "Organization record unavailable.")
                }
                OrganizationError::Conflict => (
                    StatusCode::CONFLICT,
                    "The domain, name or limit prevents this request.",
                ),
                OrganizationError::Unverified => {
                    (StatusCode::CONFLICT, "The domain proof needs verification.")
                }
                OrganizationError::Entitlement => (
                    StatusCode::FORBIDDEN,
                    "An active Organization term is required.",
                ),
                _ => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Organization service unavailable.",
                ),
            };
            (status, Json(json!({"error":message}))).into_response()
        }
    }
}
