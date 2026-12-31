//! Signed same-origin membership API and Unix-socket edge forwarding.

use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, OriginalUri, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{MemberError, MemberService, Merchant, unix_now};

const CATALOG: &str = "/api/v1/membership/catalog";
const CHALLENGE: &str = "/api/v1/membership/challenge";
const OPEN: &str = "/api/v1/membership/orders";
const STATUS: &str = "/api/v1/membership/order-status";
const ENTITLEMENT: &str = "/api/v1/membership/entitlement";
const ALIAS: &str = "/api/v1/membership/alias";
const PREFERENCES: &str = "/api/v1/membership/preferences";
const CAMPAIGN: &str = "/api/v1/membership/campaign";
const REPORT: &str = "/api/v1/membership/report";
const REPORT_CSV: &str = "/api/v1/membership/report-csv";
const OVERLAY_CREATE: &str = "/api/v1/membership/overlay-create";
const OVERLAY_REVOKE: &str = "/api/v1/membership/overlay-revoke";
const OVERLAY: &str = "/api/v1/membership/overlay";
const WEBHOOK_LIST: &str = "/api/v1/membership/webhooks";
const WEBHOOK_SET: &str = "/api/v1/membership/webhook";
const WEBHOOK_REVOKE: &str = "/api/v1/membership/webhook-revoke";

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Open,
    Status,
    Entitlement,
    Alias,
    Preferences,
    Campaign,
    Report,
    ReportCsv,
    OverlayCreate,
    OverlayRevoke,
    Webhooks,
    Webhook,
    WebhookRevoke,
}

impl Action {
    fn verify_path(path: &str) -> Option<Self> {
        match path {
            OPEN => Some(Self::Open),
            STATUS => Some(Self::Status),
            ENTITLEMENT => Some(Self::Entitlement),
            ALIAS => Some(Self::Alias),
            PREFERENCES => Some(Self::Preferences),
            CAMPAIGN => Some(Self::Campaign),
            REPORT => Some(Self::Report),
            REPORT_CSV => Some(Self::ReportCsv),
            OVERLAY_CREATE => Some(Self::OverlayCreate),
            OVERLAY_REVOKE => Some(Self::OverlayRevoke),
            WEBHOOK_LIST => Some(Self::Webhooks),
            WEBHOOK_SET => Some(Self::Webhook),
            WEBHOOK_REVOKE => Some(Self::WebhookRevoke),
            _ => None,
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Open => OPEN,
            Self::Status => STATUS,
            Self::Entitlement => ENTITLEMENT,
            Self::Alias => ALIAS,
            Self::Preferences => PREFERENCES,
            Self::Campaign => CAMPAIGN,
            Self::Report => REPORT,
            Self::ReportCsv => REPORT_CSV,
            Self::OverlayCreate => OVERLAY_CREATE,
            Self::OverlayRevoke => OVERLAY_REVOKE,
            Self::Webhooks => WEBHOOK_LIST,
            Self::Webhook => WEBHOOK_SET,
            Self::WebhookRevoke => WEBHOOK_REVOKE,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChallengeForm {
    action: Action,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrderForm {
    operation: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AliasForm {
    alias: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Period {
    days: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OverlayForm {
    campaign: String,
    goal_sats: i64,
    hours: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeForm {
    id: Uuid,
}

pub fn router<M: Merchant + 'static>(service: Arc<MemberService<M>>) -> Router {
    Router::new()
        .route(CATALOG, get(catalog::<M>))
        .route(CHALLENGE, post(challenge::<M>))
        .route(OPEN, post(signed::<M>))
        .route(STATUS, post(signed::<M>))
        .route(ENTITLEMENT, post(signed::<M>))
        .route(ALIAS, post(signed::<M>))
        .route(PREFERENCES, post(signed::<M>))
        .route(CAMPAIGN, post(signed::<M>))
        .route(REPORT, post(signed::<M>))
        .route(REPORT_CSV, post(signed::<M>))
        .route(OVERLAY_CREATE, post(signed::<M>))
        .route(OVERLAY_REVOKE, post(signed::<M>))
        .route(OVERLAY, get(overlay::<M>))
        .route(WEBHOOK_LIST, post(signed::<M>))
        .route(WEBHOOK_SET, post(signed::<M>))
        .route(WEBHOOK_REVOKE, post(signed::<M>))
        .layer(DefaultBodyLimit::max(2048))
        .layer(middleware::map_response(private))
        .with_state(service)
}

async fn catalog<M: Merchant>(State(service): State<Arc<MemberService<M>>>) -> Response {
    let catalog = &service.catalog;
    let creator = service
        .creator
        .as_ref()
        .filter(|plan| plan.admission_enabled)
        .map(|plan| {
            json!({
                "amount_sat": plan.amount_sat, "term_seconds": plan.term_seconds,
                "grace_seconds": plan.grace_seconds, "campaign_limit": plan.alias_limit,
            })
        });
    let organization = service
        .organization
        .as_ref()
        .filter(|plan| plan.admission_enabled)
        .map(|plan| {
            json!({
                "amount_sat": plan.amount_sat, "term_seconds": plan.term_seconds,
                "grace_seconds": plan.grace_seconds, "domain_limit": plan.alias_limit,
            })
        });
    if !catalog.admission_enabled {
        return respond(Ok(
            json!({"plan": "member", "accepting_orders": false, "creator_offer": creator, "organization_offer": organization}),
        ));
    }
    respond(Ok(json!({
        "plan": "member", "accepting_orders": true, "unit": "sat", "amount_sat": catalog.amount_sat,
        "term_seconds": catalog.term_seconds, "grace_seconds": catalog.grace_seconds,
        "alias_limit": catalog.alias_limit, "rails": ["lightning", "cashu"],
        "creator_offer": creator, "organization_offer": organization,
    })))
}

async fn challenge<M: Merchant>(
    State(service): State<Arc<MemberService<M>>>,
    Json(form): Json<ChallengeForm>,
) -> Response {
    let challenge: [u8; 32] = rand::random();
    let url = signed_target(&service, form.action, &URL_SAFE_NO_PAD.encode(challenge));
    let save = sqlx::query(
        "INSERT INTO enrollment_challenge (digest, domain, expires_at)
         VALUES ($1, $2, clock_timestamp() + interval '2 minutes')",
    )
    .bind(Sha256::digest(challenge).as_slice())
    .bind(&service.domain)
    .execute(&service.db)
    .await;
    if save.is_err() {
        return respond(Err(MemberError::Storage));
    }
    respond(url.map(|target| json!({"sign_url": target.as_str()})))
}

fn signed_target<M: Merchant>(
    service: &MemberService<M>,
    action: Action,
    challenge: &str,
) -> Result<url::Url, MemberError> {
    let mut url = service
        .origin
        .join(action.path())
        .map_err(|_| MemberError::Configuration)?;
    url.query_pairs_mut().append_pair("challenge", challenge);
    Ok(url)
}

async fn authenticate<M: Merchant>(
    service: &MemberService<M>,
    action: Action,
    uri: &Uri,
    headers: &HeaderMap,
    body: &[u8],
    now: u64,
) -> Result<[u8; 32], MemberError> {
    let encoded = uri
        .query()
        .and_then(|query| query.strip_prefix("challenge="))
        .filter(|challenge| challenge.len() == 43)
        .ok_or(MemberError::Authorization)?;
    let challenge: [u8; 32] = URL_SAFE_NO_PAD
        .decode(encoded)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .filter(|bytes| URL_SAFE_NO_PAD.encode(bytes) == encoded)
        .ok_or(MemberError::Authorization)?;
    let mut credentials = headers.get_all(header::AUTHORIZATION).iter();
    let credential = credentials
        .next()
        .and_then(|raw| raw.to_str().ok())
        .ok_or(MemberError::Authorization)?;
    if credentials.next().is_some() {
        return Err(MemberError::Authorization);
    }
    let target = signed_target(service, action, encoded)?;
    let owner = crate::enrollment::authorize(credential, target.as_str(), body, now)
        .ok_or(MemberError::Authorization)?
        .to_byte_array();
    let updated = sqlx::query(
        "UPDATE enrollment_challenge SET consumed_at = clock_timestamp()
         WHERE digest = $1 AND domain = $2 AND consumed_at IS NULL AND expires_at > clock_timestamp()",
    ).bind(Sha256::digest(challenge).as_slice()).bind(&service.domain).execute(&service.db).await?;
    if updated.rows_affected() != 1 {
        return Err(MemberError::Authorization);
    }
    Ok(owner)
}

async fn signed<M: Merchant>(
    State(service): State<Arc<MemberService<M>>>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    async fn perform<M: Merchant>(
        service: &MemberService<M>,
        uri: &Uri,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<Value, MemberError> {
        let action = Action::verify_path(uri.path()).ok_or(MemberError::Request)?;
        let now = unix_now()?;
        let owner = authenticate(service, action, uri, headers, body, now).await?;
        match action {
            Action::Open => Ok(json!(service.start(owner, parse(body)?, now).await?)),
            Action::Status => {
                let form: OrderForm = parse(body)?;
                Ok(json!(service.status(&owner, form.operation).await?))
            }
            Action::Entitlement if body == b"{}" => service.entitlement(&owner).await,
            Action::Entitlement => Err(MemberError::Request),
            Action::Alias => {
                let form: AliasForm = parse(body)?;
                service.claim_alias(&owner, &form.alias).await?;
                Ok(json!({"alias": form.alias}))
            }
            Action::Preferences => Ok(json!(service.save_preferences(&owner, parse(body)?).await?)),
            Action::Campaign => {
                let form: AliasForm = parse(body)?;
                service.claim_campaign(&owner, &form.alias).await?;
                Ok(json!({"campaign":form.alias}))
            }
            Action::Report | Action::ReportCsv => {
                let form: Period = parse(body)?;
                let rows = service.campaign_report(&owner, form.days).await?;
                if matches!(action, Action::ReportCsv) {
                    Ok(json!({"csv":super::creator::csv(&rows)}))
                } else {
                    Ok(json!({"utc_days":form.days, "rows":rows}))
                }
            }
            Action::OverlayCreate => {
                let form: OverlayForm = parse(body)?;
                let (id, token) = service
                    .create_overlay(&owner, &form.campaign, form.goal_sats, form.hours)
                    .await?;
                Ok(json!({"id":id, "token":token}))
            }
            Action::OverlayRevoke => {
                let form: RevokeForm = parse(body)?;
                service.revoke_overlay(&owner, form.id).await?;
                Ok(json!({"revoked":true}))
            }
            Action::Webhooks if body == b"{}" => Ok(json!({
                "enabled": service.webhook_policy.is_some(),
                "subscriptions": service.webhook_status(&owner).await?,
            })),
            Action::Webhooks => Err(MemberError::Request),
            Action::Webhook => {
                Ok(json!({"id": service.subscribe_webhook(&owner, parse(body)?).await?}))
            }
            Action::WebhookRevoke => {
                let form: RevokeForm = parse(body)?;
                service.revoke_webhook(&owner, form.id).await?;
                Ok(json!({"revoked":true}))
            }
        }
    }
    respond(perform(&service, &uri, &headers, &body).await)
}

async fn overlay<M: Merchant>(
    State(service): State<Arc<MemberService<M>>>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> Response {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let token = values
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    match token {
        Some(token) if uri.query().is_none() && values.next().is_none() => respond(
            service
                .overlay_totals(token)
                .await
                .map(|totals| json!(totals)),
        ),
        _ => respond(Err(MemberError::Missing)),
    }
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, MemberError> {
    serde_json::from_slice(body).map_err(|_| MemberError::Request)
}

fn respond(result: Result<Value, MemberError>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => {
            let (status, message) = match error {
                MemberError::Authorization => (
                    StatusCode::UNAUTHORIZED,
                    "A fresh signed authorization is required.",
                ),
                MemberError::Request => (StatusCode::BAD_REQUEST, "Invalid membership request."),
                MemberError::Missing => (StatusCode::NOT_FOUND, "Membership or order unavailable."),
                MemberError::Conflict => (StatusCode::CONFLICT, "Alias or order unavailable."),
                _ => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Membership service unavailable.",
                ),
            };
            (status, Json(json!({"error": message}))).into_response()
        }
    }
}

pub(crate) async fn private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

pub(crate) fn unix_client(socket: &Path) -> Result<reqwest::Client, &'static str> {
    if !socket.is_absolute() {
        return Err("invalid account socket path");
    }
    crate::http_client::builder()
        .unix_socket(socket)
        .no_proxy()
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| "invalid account socket client")
}

pub fn edge_router(socket: &Path) -> Result<Router, &'static str> {
    let client = unix_client(socket)?;
    Ok(Router::new()
        .route("/cas/member", get(crate::site::member_document))
        .route("/cas/overlay", get(crate::site::overlay_document))
        .route(CATALOG, get(forward))
        .route(CHALLENGE, post(forward))
        .route(OPEN, post(forward))
        .route(STATUS, post(forward))
        .route(ENTITLEMENT, post(forward))
        .route(ALIAS, post(forward))
        .route(PREFERENCES, post(forward))
        .route(CAMPAIGN, post(forward))
        .route(REPORT, post(forward))
        .route(REPORT_CSV, post(forward))
        .route(OVERLAY_CREATE, post(forward))
        .route(OVERLAY_REVOKE, post(forward))
        .route(OVERLAY, get(forward))
        .route(WEBHOOK_LIST, post(forward))
        .route(WEBHOOK_SET, post(forward))
        .route(WEBHOOK_REVOKE, post(forward))
        .layer(DefaultBodyLimit::max(2048))
        .layer(middleware::map_response(private))
        .with_state(client))
}

pub(crate) async fn forward(
    State(client): State<reqwest::Client>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(target) = uri
        .path_and_query()
        .filter(|target| target.as_str().len() <= 512)
    else {
        return respond(Err(MemberError::Request));
    };
    let mut request = client
        .request(method, format!("http://membership{target}"))
        .body(body);
    for name in [header::CONTENT_TYPE, header::AUTHORIZATION] {
        let mut values = headers.get_all(&name).iter();
        if let Some(value) = values.next() {
            if values.next().is_some() || value.as_bytes().len() > 22_000 {
                return respond(Err(MemberError::Request));
            }
            request = request.header(name, value.clone());
        }
    }
    let Ok(reply) = request.send().await else {
        return respond(Err(MemberError::Merchant));
    };
    let status = reply.status();
    let Ok(bytes) = crate::provider::read_bounded(reply).await else {
        return respond(Err(MemberError::Merchant));
    };
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) => (status, Json(value)).into_response(),
        Err(_) => respond(Err(MemberError::Merchant)),
    }
}
