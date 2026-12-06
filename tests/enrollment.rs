use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::STANDARD};
use cashu_address_server::enrollment::{Enrollment, EnrollmentError};
use secp256k1::{Keypair, SECP256K1, SecretKey};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use url::Url;

const LOCKED: &str = include_str!("fixtures/android-locked.txt");

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn signer(seed: u8) -> Keypair {
    let secret = SecretKey::from_byte_array([seed; 32]).unwrap();
    Keypair::from_secret_key(SECP256K1, &secret)
}

fn authorization(
    key: &Keypair,
    target: &Url,
    method: &str,
    body: &[u8],
    time: u64,
    duplicate_url: bool,
) -> String {
    let owner = key.x_only_public_key().0.to_string();
    let mut tags = vec![
        vec!["u".to_owned(), target.to_string()],
        vec!["method".to_owned(), method.to_owned()],
        vec!["payload".to_owned(), hex::encode(Sha256::digest(body))],
    ];
    if duplicate_url {
        tags.push(tags[0].clone());
    }
    let digest: [u8; 32] =
        Sha256::digest(serde_json::to_vec(&(0, &owner, time, 27235, &tags, "")).unwrap()).into();
    let signature = SECP256K1.sign_schnorr_no_aux_rand(&digest, key);
    let event = json!({
        "id": hex::encode(digest), "pubkey": owner, "created_at": time,
        "kind": 27235, "tags": tags, "content": "", "sig": signature.to_string(),
    });
    format!(
        "Nostr {}",
        STANDARD.encode(serde_json::to_vec(&event).unwrap())
    )
}

fn challenge(url: &Url) -> String {
    url.query_pairs()
        .find(|(key, _)| key == "challenge")
        .unwrap()
        .1
        .into_owned()
}

fn form(version: i64, consent: bool) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "wallet_request": LOCKED,
        "expected_version": version,
        "disclose_direct_request": consent,
    }))
    .unwrap()
}

fn service(pool: PgPool) -> Enrollment {
    Enrollment::new(
        pool,
        "https://addresses.example.com".parse().unwrap(),
        "https://mint.example.com".parse().unwrap(),
        vec!["wss://relay.example.com".parse().unwrap()],
        "fixture-key".into(),
        &[42; 32],
    )
    .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn requires_exact_signed_action_and_consumes_the_challenge(pool: PgPool) {
    let service = service(pool.clone());
    let url = service.start_challenge().await.unwrap();
    let token = challenge(&url);
    let key = signer(17);
    let time = now();
    let original = form(0, false);
    let valid = authorization(&key, &url, "POST", &original, time, false);
    for (sig, body) in [
        (
            authorization(&key, &url, "GET", &original, time, false),
            original.clone(),
        ),
        (
            authorization(&key, &url, "POST", &original, time - 121, false),
            original.clone(),
        ),
        (
            authorization(&key, &url, "POST", &original, time, true),
            original.clone(),
        ),
        (
            authorization(
                &key,
                &"https://other.example.com/api/v1/account/route"
                    .parse()
                    .unwrap(),
                "POST",
                &original,
                time,
                false,
            ),
            original.clone(),
        ),
        (valid.clone(), form(0, true)),
    ] {
        assert!(matches!(
            service.apply_route(&token, &sig, &body, time).await,
            Err(EnrollmentError::Authorization)
        ));
    }
    let result = service
        .apply_route(&token, &valid, &original, time)
        .await
        .unwrap();
    assert_eq!(result.domain, "addresses.example.com");
    assert!(result.name.starts_with("npub1"));
    assert_eq!(result.route_version, 1);
    assert!(matches!(
        service.apply_route(&token, &valid, &original, time).await,
        Err(EnrollmentError::Authorization)
    ));
    let (encrypted, public): (Vec<u8>, Option<String>) =
        sqlx::query_as("SELECT encrypted_request, public_request FROM wallet_route")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(public.is_none());
    assert!(!encrypted.windows(5).any(|bytes| bytes == b"creqA"));
}

#[sqlx::test(migrations = "./migrations")]
async fn concurrent_rotations_preserve_the_old_route_and_address_owner(pool: PgPool) {
    let service = service(pool.clone());
    let key = signer(18);
    let first = service.start_challenge().await.unwrap();
    let body = form(0, true);
    let time = now();
    let signature = authorization(&key, &first, "POST", &body, time, false);
    let first_result = service
        .apply_route(&challenge(&first), &signature, &body, time)
        .await
        .unwrap();
    let left = service.start_challenge().await.unwrap();
    let right = service.start_challenge().await.unwrap();
    let version_one = form(1, false);
    let left_sig = authorization(&key, &left, "POST", &version_one, time, false);
    let right_sig = authorization(&key, &right, "POST", &version_one, time, false);
    let left_token = challenge(&left);
    let right_token = challenge(&right);
    let (one, two) = tokio::join!(
        service.apply_route(&left_token, &left_sig, &version_one, time),
        service.apply_route(&right_token, &right_sig, &version_one, time),
    );
    let (success, failure) = if one.is_ok() { (one, two) } else { (two, one) };
    let registered = success.unwrap();
    assert_eq!(registered.name, first_result.name);
    assert_eq!(registered.route_version, 2);
    assert!(matches!(failure, Err(EnrollmentError::StaleVersion)));

    let routes: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT version, public_request IS NOT NULL FROM wallet_route ORDER BY version",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(routes, vec![(1, true), (2, false)]);
    let changed = sqlx::query("UPDATE address SET kind = 'alias'")
        .execute(&pool)
        .await;
    assert!(changed.is_err());
    let deleted = sqlx::query("DELETE FROM wallet_route WHERE version = 1")
        .execute(&pool)
        .await;
    assert!(deleted.is_err());
}

#[sqlx::test(migrations = "./migrations")]
async fn reserved_name_does_not_get_assigned(pool: PgPool) {
    let service = service(pool.clone());
    let key = signer(19);
    let generated = bech32::encode::<bech32::Bech32>(
        bech32::Hrp::parse("npub").unwrap(),
        &key.x_only_public_key().0.serialize(),
    )
    .unwrap();
    sqlx::query("INSERT INTO address (domain, name, kind) VALUES ($1, $2, 'reserved')")
        .bind("addresses.example.com")
        .bind(generated)
        .execute(&pool)
        .await
        .unwrap();
    let url = service.start_challenge().await.unwrap();
    let body = form(0, true);
    let time = now();
    let signed = authorization(&key, &url, "POST", &body, time, false);
    assert!(matches!(
        service
            .apply_route(&challenge(&url), &signed, &body, time)
            .await,
        Err(EnrollmentError::AddressUnavailable)
    ));
    let accounts: i64 = sqlx::query_scalar("SELECT count(*) FROM account")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(accounts, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn http_accepts_the_signed_body_on_the_canonical_post_url(pool: PgPool) {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode, header},
    };
    use cashu_address_server::web::router;
    use std::sync::Arc;
    use tower::ServiceExt;

    let app = router(Some(Arc::new(service(pool))));
    let challenge_endpoint = "/api/v1/account/challenge";
    let route_endpoint = "/api/v1/account/route";
    let disabled = router(None)
        .oneshot(
            Request::post(challenge_endpoint)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disabled.status(), StatusCode::NOT_FOUND);
    let response = app
        .clone()
        .oneshot(
            Request::post(challenge_endpoint)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let json: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
    let target: Url = json["sign_url"].as_str().unwrap().parse().unwrap();
    assert_eq!(target.host_str(), Some("addresses.example.com"));

    let content = form(0, false);
    let authorization = authorization(&signer(23), &target, "POST", &content, now(), false);
    let uri = format!("{route_endpoint}?{}", target.query().unwrap());
    let encoded = uri.replacen("challenge=", "%63hallenge=", 1);
    let request = |uri: &str| {
        Request::post(uri)
            .header(header::AUTHORIZATION, &authorization)
            .body(Body::from(content.clone()))
            .unwrap()
    };
    let alternate = app.clone().oneshot(request(&encoded)).await.unwrap();
    assert_eq!(alternate.status(), StatusCode::UNAUTHORIZED);
    let response = app.clone().oneshot(request(&uri)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
    let response = app.oneshot(request(&uri)).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}
