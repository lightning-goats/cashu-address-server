//! Same-origin enrollment endpoints for an HTTP service behind a trusted edge.

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, OriginalUri, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use crate::{
    enrollment::{DIRECT_CASHU_CONSENT_PATH, Enrollment, EnrollmentError, RegisteredAddress},
    wallet_browser::WalletBrowser,
};

pub fn router(enrollment: Option<Arc<Enrollment>>) -> Router {
    router_with_wallet(enrollment, None)
}

pub fn router_with_wallet(
    enrollment: Option<Arc<Enrollment>>,
    wallet: Option<&WalletBrowser>,
) -> Router {
    let root = crate::site::router().route("/healthz", get(|| async { StatusCode::NO_CONTENT }));
    if let Some(enrollment) = enrollment {
        let wallet_routes = Router::new()
            .route("/api/v1/account/challenge", post(start))
            .route("/api/v1/account/route", post(apply))
            .route("/api/v1/account/preview", post(preview))
            .route(
                "/api/v1/account/settings/challenge",
                post(settings_challenge),
            )
            .route(crate::enrollment::SETTINGS_PATH, post(settings))
            .with_state(enrollment.clone());
        let wallet_routes = match wallet {
            Some(wallet) => wallet.allow(wallet_routes),
            None => wallet_routes,
        };
        let other_routes = Router::new()
            .route("/api/v1/account/profile-suggestion", post(suggest))
            .route("/api/v1/account/profile-proposal", post(profile_proposal))
            .route(crate::nutzap::CHALLENGE, post(nutzap_challenge))
            .route(crate::nutzap::PATH, post(nutzap))
            .with_state(enrollment);
        let routes = wallet_routes
            .merge(other_routes)
            .layer(DefaultBodyLimit::max(16_384))
            .layer(middleware::map_response(private));
        root.merge(routes)
    } else {
        root
    }
}

/// A distinct opt-in surface for the configured fixed Free address.
pub fn direct_cashu_router(enrollment: Arc<Enrollment>) -> Result<Router, &'static str> {
    if !enrollment.direct_cashu_configured() {
        return Err("direct Cashu requires the canonical apex and a fixed Free address");
    }
    let wallet = WalletBrowser::new("https://wallet.lightning-goats.com")?;
    let resolver = Router::new()
        .route("/api/v1/direct-cashu/{alias}", get(resolve_direct_cashu))
        .with_state(enrollment.clone());
    let consent = Router::new()
        .route(
            "/api/v1/account/direct-cashu/challenge",
            post(direct_cashu_challenge),
        )
        .route(DIRECT_CASHU_CONSENT_PATH, post(direct_cashu_consent))
        .with_state(enrollment)
        .layer(DefaultBodyLimit::max(1024));
    Ok(wallet
        .allow_lnurl(resolver)
        .merge(wallet.allow(consent))
        .layer(middleware::map_response(private)))
}

async fn resolve_direct_cashu(
    State(enrollment): State<Arc<Enrollment>>,
    OriginalUri(uri): OriginalUri,
    Path(alias): Path<String>,
) -> Response {
    if uri.query().is_some() || uri.path() != format!("/api/v1/direct-cashu/{alias}") {
        return StatusCode::NOT_FOUND.into_response();
    }
    match enrollment.direct_cashu_request(&alias).await {
        Ok(Some(direct_request)) => Json(serde_json::json!({
            "address": format!("{alias}@{}", enrollment.domain()),
            "direct_request": direct_request,
        }))
        .into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn direct_cashu_challenge(State(enrollment): State<Arc<Enrollment>>) -> Response {
    result_response(
        enrollment
            .direct_cashu_challenge()
            .await
            .map(|url| Challenge {
                sign_url: url.into(),
            }),
    )
}

async fn direct_cashu_consent(
    State(enrollment): State<Arc<Enrollment>>,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<ChallengeQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if uri.path() != DIRECT_CASHU_CONSENT_PATH {
        return error(EnrollmentError::Authorization);
    }
    let (authorization, now) = match signed_headers(&uri, &query, &headers) {
        Ok(auth) => auth,
        Err(reason) => return error(reason),
    };
    match enrollment
        .set_direct_cashu_consent(&query.challenge, authorization, &body, now)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(reason) => error(reason),
    }
}

#[derive(Serialize)]
struct Challenge {
    sign_url: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChallengeQuery {
    challenge: String,
}

#[derive(Serialize)]
struct Address {
    address: String,
    route_version: i64,
}

async fn start(State(enrollment): State<Arc<Enrollment>>) -> Response {
    let result = enrollment.start_challenge().await.map(|url| Challenge {
        sign_url: url.into(),
    });
    result_response(result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WalletPreview {
    wallet_request: String,
}

async fn preview(
    State(enrollment): State<Arc<Enrollment>>,
    Json(input): Json<WalletPreview>,
) -> Response {
    result_response(
        enrollment
            .preview_wallet(&input.wallet_request)
            .map(|fingerprint| serde_json::json!({"fingerprint": fingerprint})),
    )
}

async fn suggest(body: Bytes) -> Response {
    result_response(crate::profile::suggest(&body).map_err(|_| EnrollmentError::Request))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposalRequest {
    event: String,
    address: String,
    replace: bool,
}

async fn profile_proposal(
    State(enrollment): State<Arc<Enrollment>>,
    Json(request): Json<ProposalRequest>,
) -> Response {
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return error(EnrollmentError::Storage);
    };
    let proposal = enrollment
        .propose_profile(
            &request.event,
            &request.address,
            request.replace,
            now.as_secs(),
        )
        .await;
    match proposal {
        Err(EnrollmentError::Request) => (StatusCode::UNPROCESSABLE_ENTITY, Json(serde_json::json!({"error":"Use a current signed profile. To change an existing Lightning address, choose replacement before preparing the update."}))).into_response(),
        Err(EnrollmentError::AddressUnavailable) => (StatusCode::CONFLICT, Json(serde_json::json!({"error":"The profile signer does not own that active CAS address."}))).into_response(),
        result => result_response(result),
    }
}

async fn settings_challenge(State(enrollment): State<Arc<Enrollment>>) -> Response {
    result_response(enrollment.settings_challenge().await.map(|url| Challenge {
        sign_url: url.into(),
    }))
}

async fn nutzap_challenge(State(enrollment): State<Arc<Enrollment>>) -> Response {
    result_response(enrollment.nutzap_challenge().await.map(|url| Challenge {
        sign_url: url.into(),
    }))
}

async fn nutzap(
    State(enrollment): State<Arc<Enrollment>>,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<ChallengeQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (auth, now) = match signed_headers(&uri, &query, &headers) {
        Ok(value) => value,
        Err(error_reason) => return error(error_reason),
    };
    let result = enrollment
        .nutzap_preference(&query.challenge, auth, &body, now)
        .await;
    let (status, message) = match result {
        Err(EnrollmentError::Request) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "Use a signed kind 10019 from this account with a separate receiving key, a sat mint and a receiving relay.",
        ),
        Err(EnrollmentError::AddressUnavailable) => (
            StatusCode::CONFLICT,
            "Set up an address before sharing nutzap details.",
        ),
        Err(EnrollmentError::StaleVersion) => (
            StatusCode::CONFLICT,
            "Reload sharing settings and use the latest event from your wallet.",
        ),
        result => return result_response(result),
    };
    (status, Json(serde_json::json!({"error": message}))).into_response()
}

async fn settings(
    State(enrollment): State<Arc<Enrollment>>,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<ChallengeQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let auth = signed_headers(&uri, &query, &headers);
    result_response(match auth {
        Ok((header, now)) => {
            enrollment
                .current_settings(&query.challenge, header, &body, now)
                .await
        }
        Err(error) => Err(error),
    })
}

fn signed_headers<'a>(
    uri: &axum::http::Uri,
    query: &ChallengeQuery,
    headers: &'a HeaderMap,
) -> Result<(&'a str, u64), EnrollmentError> {
    if uri.query() != Some(format!("challenge={}", query.challenge).as_str()) {
        return Err(EnrollmentError::Authorization);
    }
    let mut credentials = headers.get_all(header::AUTHORIZATION).iter();
    let authorization = credentials
        .next()
        .and_then(|value| value.to_str().ok())
        .ok_or(EnrollmentError::Authorization)?;
    if credentials.next().is_some() {
        return Err(EnrollmentError::Authorization);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| EnrollmentError::Storage)?
        .as_secs();
    Ok((authorization, now))
}

async fn apply(
    State(enrollment): State<Arc<Enrollment>>,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<ChallengeQuery>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let (authorization, now) = match signed_headers(&uri, &query, &headers) {
        Ok(auth) => auth,
        Err(reason) => return error(reason),
    };
    let result = enrollment
        .apply_route(&query.challenge, authorization, &bytes, now)
        .await
        .map(
            |RegisteredAddress {
                 domain,
                 name,
                 route_version,
             }| Address {
                address: format!("{name}@{domain}"),
                route_version,
            },
        );
    result_response(result)
}

fn result_response<T: Serialize>(result: Result<T, EnrollmentError>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(reason) => error(reason),
    }
}

fn error(reason: EnrollmentError) -> Response {
    let (status, message) = match reason {
        EnrollmentError::Authorization => {
            (StatusCode::UNAUTHORIZED, "Use a fresh signed challenge.")
        }
        EnrollmentError::Request => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "Check the locked wallet request and route settings.",
        ),
        EnrollmentError::StaleVersion => (
            StatusCode::CONFLICT,
            "The route changed. Reload your current settings.",
        ),
        EnrollmentError::AddressUnavailable => {
            (StatusCode::CONFLICT, "The generated address is reserved.")
        }
        EnrollmentError::Suspended => (StatusCode::FORBIDDEN, "This account is suspended."),
        EnrollmentError::Configuration | EnrollmentError::Storage => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Enrollment is temporarily unavailable.",
        ),
    };
    (status, Json(serde_json::json!({"error": message}))).into_response()
}

async fn private(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
    response
}
