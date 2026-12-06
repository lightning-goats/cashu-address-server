//! Same-origin enrollment endpoints for an HTTP service behind a trusted edge.

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, OriginalUri, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use crate::enrollment::{Enrollment, EnrollmentError, RegisteredAddress};

pub fn router(enrollment: Option<Arc<Enrollment>>) -> Router {
    let root = Router::new().route("/healthz", get(|| async { StatusCode::NO_CONTENT }));
    if let Some(enrollment) = enrollment {
        let routes = Router::new()
            .route("/api/v1/account/challenge", post(start))
            .route("/api/v1/account/route", post(apply))
            .layer(DefaultBodyLimit::max(10_240))
            .layer(middleware::map_response(private))
            .with_state(enrollment);
        root.merge(routes)
    } else {
        root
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

async fn apply(
    State(enrollment): State<Arc<Enrollment>>,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<ChallengeQuery>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    if uri.query() != Some(format!("challenge={}", query.challenge).as_str()) {
        return error(EnrollmentError::Authorization);
    }
    let mut credentials = headers.get_all(header::AUTHORIZATION).iter();
    let Some(authorization) = credentials.next().and_then(|value| value.to_str().ok()) else {
        return error(EnrollmentError::Authorization);
    };
    if credentials.next().is_some() {
        return error(EnrollmentError::Authorization);
    }
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return error(EnrollmentError::Storage);
    };
    let result = enrollment
        .apply_route(&query.challenge, authorization, &bytes, now.as_secs())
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
