//! Private, redacted claimant health. Polling the socket never calls a provider.

use std::{future::Future, time::Duration};

use axum::{
    Json, Router,
    extract::State,
    http::{StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use serde::Serialize;
use tokio::{
    net::UnixListener,
    sync::watch,
    time::{Instant, MissedTickBehavior},
};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(30);
const MAX_SAMPLE_AGE: Duration = Duration::from_secs(75);

#[derive(Clone, Copy, Serialize)]
pub struct Checks {
    pub database: bool,
    pub mint_keyset: bool,
    pub journal_directory: bool,
    pub admissions_paused: bool,
    pub invoice_admission_blocked: bool,
    pub invoice_callbacks: InvoiceCallbacks,
}

#[derive(Clone, Copy, Serialize)]
pub struct InvoiceCallbacks {
    pub returned_invoice: u64,
    pub unavailable: u64,
    pub rejected: u64,
}

#[derive(Clone, Copy)]
struct Sample {
    checks: Checks,
    observed_at: Instant,
}

pub async fn serve<F, R>(listener: UnixListener, mut probe: F) -> std::io::Result<()>
where
    F: FnMut() -> R,
    R: Future<Output = Checks>,
{
    let (tx, rx) = watch::channel(None);
    let router = routes(rx);
    let sampling = async move {
        let mut interval = tokio::time::interval(SAMPLE_INTERVAL);
        interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let observed_at = Instant::now();
            if let Ok(checks) = tokio::time::timeout(Duration::from_secs(10), probe()).await {
                tx.send_replace(Some(Sample {
                    checks,
                    observed_at,
                }));
            }
        }
    };
    tokio::select! {
        result = axum::serve(listener, router) => result,
        _ = sampling => Err(std::io::Error::other("claimant health sampler stopped")),
    }
}

fn routes(rx: watch::Receiver<Option<Sample>>) -> Router {
    Router::new()
        .route("/live", get(|| async { StatusCode::NO_CONTENT }))
        .route("/ready", get(ready))
        .with_state(rx)
}

async fn ready(State(samples): State<watch::Receiver<Option<Sample>>>) -> impl IntoResponse {
    let sample = *samples.borrow();
    let current = sample.filter(|sample| sample.observed_at.elapsed() <= MAX_SAMPLE_AGE);
    let ready = current.is_some_and(|sample| {
        sample.checks.database
            && sample.checks.mint_keyset
            && sample.checks.journal_directory
            && !sample.checks.admissions_paused
            && !sample.checks.invoice_admission_blocked
    });
    let status = if ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "ready":ready, "checks":current.map(|sample| sample.checks),
            "sample_age_seconds":sample.map(|sample| sample.observed_at.elapsed().as_secs()),
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn ready_distinguishes_pause_dependency_failure_and_stale_samples() {
        let (tx, rx) = watch::channel(None);
        let router = routes(rx);
        let send = |path: &str| {
            router
                .clone()
                .oneshot(Request::get(path).body(Body::empty()).unwrap())
        };
        assert_eq!(
            send("/live").await.unwrap().status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            send("/ready").await.unwrap().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let checks = Checks {
            database: true,
            mint_keyset: true,
            journal_directory: true,
            admissions_paused: false,
            invoice_admission_blocked: false,
            invoice_callbacks: InvoiceCallbacks {
                returned_invoice: 2,
                unavailable: 1,
                rejected: 3,
            },
        };
        for (checks, age, expected) in [
            (checks, 0, StatusCode::OK),
            (
                Checks {
                    admissions_paused: true,
                    ..checks
                },
                0,
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                Checks {
                    mint_keyset: false,
                    ..checks
                },
                0,
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                Checks {
                    invoice_admission_blocked: true,
                    ..checks
                },
                0,
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                Checks {
                    journal_directory: false,
                    ..checks
                },
                0,
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (checks, 76, StatusCode::SERVICE_UNAVAILABLE),
        ] {
            tx.send_replace(Some(Sample {
                checks,
                observed_at: Instant::now() - Duration::from_secs(age),
            }));
            let result = send("/ready").await.unwrap();
            assert_eq!(result.status(), expected);
            let value: serde_json::Value =
                serde_json::from_slice(&to_bytes(result.into_body(), 1024).await.unwrap()).unwrap();
            if age == 0 {
                assert_eq!(
                    value["checks"]["admissions_paused"],
                    checks.admissions_paused
                );
                assert_eq!(value["checks"]["invoice_callbacks"]["unavailable"], 1);
            } else {
                assert!(value["checks"].is_null());
                assert!(value["sample_age_seconds"].as_u64().unwrap() >= 76);
            }
            assert_eq!(
                send("/live").await.unwrap().status(),
                StatusCode::NO_CONTENT
            );
        }
        assert_eq!(
            send("/lnurlp/fixture/callback").await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
    }
}
