use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::STANDARD};
use cashu_address_server::enrollment::{Enrollment, EnrollmentError};
use secp256k1::{Keypair, SecretKey};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use url::Url;

#[path = "support/roles.rs"]
mod roles;

const LOCKED: &str = include_str!("fixtures/android-locked.txt");

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn signer(seed: u8) -> Keypair {
    let secret = SecretKey::from_secret_bytes([seed; 32]).unwrap();
    Keypair::from_secret_key(&secret)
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
    let signature = secp256k1::schnorr::sign_no_aux_rand(&digest, key);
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

#[tokio::test]
#[ignore = "run tools/ingress/test-systemd-runtime.sh on the disposable systemd runner"]
async fn native_membership_checkout() {
    use std::{fs, path::PathBuf, time::Duration};

    let socket = PathBuf::from(std::env::var_os("CAS_TEST_SYSTEMD_EDGE").unwrap());
    let fixture = PathBuf::from(std::env::var_os("CAS_TEST_SYSTEMD_MERCHANT").unwrap());
    let client = cashu_address_server::http_client::builder()
        .unix_socket(socket)
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let sign = signer(33);
    let signed_post = |mut url: Url, bytes: Vec<u8>| {
        assert_eq!(
            url.origin().ascii_serialization(),
            "https://addresses.example.com"
        );
        let auth = authorization(&sign, &url, "POST", &bytes, now(), false);
        url.set_scheme("http").unwrap();
        url.set_host(Some("localhost")).unwrap();
        client
            .post(url)
            .header("Authorization", auth)
            .header("Content-Type", "application/json")
            .body(bytes)
            .send()
    };
    let enrollment: serde_json::Value = client
        .post("http://localhost/api/v1/account/challenge")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    signed_post(
        enrollment["sign_url"].as_str().unwrap().parse().unwrap(),
        form(0, false),
    )
    .await
    .unwrap()
    .error_for_status()
    .unwrap();
    let membership = |action: &'static str, body: serde_json::Value| {
        let client = &client;
        async move {
            let reply: serde_json::Value = client
                .post("http://localhost/api/v1/membership/challenge")
                .json(&json!({"action": action}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            signed_post(
                reply["sign_url"].as_str().unwrap().parse().unwrap(),
                serde_json::to_vec(&body).unwrap(),
            )
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap()
        }
    };

    let operation = uuid::Uuid::new_v4();
    let terms = json!({"operation":operation,"rail":"cashu","alias":"native-member"});
    let order = membership("open", terms.clone()).await;
    assert_eq!(
        order["checkout"],
        format!("https://checkout.example.com/checkout/{operation}")
    );
    assert_eq!(order["amount_sat"], 1000);
    assert!(order["settled_unix"].is_null());
    assert_eq!(membership("open", terms).await, order);
    let status = || membership("status", json!({"operation":operation}));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !fixture.join("merchant-polled").is_file() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    assert!(status().await["settled_unix"].is_null());
    assert!(membership("entitlement", json!({})).await["member"].is_null());

    let paid_unix = now();
    let pending = fixture.join("merchant-settled.tmp");
    fs::write(&pending, paid_unix.to_string()).unwrap();
    fs::rename(pending, fixture.join("merchant-settled-unix")).unwrap();
    let credited = tokio::time::timeout(Duration::from_secs(45), async {
        loop {
            let order = status().await;
            if !order["settled_unix"].is_null() {
                break order;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    })
    .await
    .expect("membership worker should credit the synthetic redemption");
    assert_eq!(credited["settled_unix"], paid_unix);
    assert_eq!(credited["alias_activated"], true);
    let entitlement = membership("entitlement", json!({})).await;
    assert_eq!(entitlement["member"]["state"], "active");
    assert_eq!(
        entitlement["member"]["active_until_unix"],
        credited["granted_until_unix"]
    );
    assert_eq!(entitlement["aliases"], json!(["native-member"]));
    let address: serde_json::Value = client
        .get("http://localhost/.well-known/lnurlp/native-member")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(address["tag"], "payRequest");
    assert_eq!(status().await, credited);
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
async fn fixed_free_enrollment_requires_configured_signer_and_allocates_once(pool: PgPool) {
    roles::apply_role_grants(&pool);
    let web = roles::role_pool(&pool, "cas_web").await;
    let key = signer(27);
    let owner = key.x_only_public_key().0.to_string();
    let stale_configuration = service(web.clone())
        .with_fixed_free(&owner, "missing".into())
        .unwrap();
    let service = service(web).with_fixed_free(&owner, "sat".into()).unwrap();
    for (account, expected) in [
        (&key, Some("sat@addresses.example.com")),
        (&signer(28), None),
    ] {
        let settings = service.settings_challenge().await.unwrap();
        let time = now();
        let auth = authorization(account, &settings, "POST", b"{}", time, false);
        let settings = service
            .current_settings(&challenge(&settings), &auth, b"{}", time)
            .await
            .unwrap();
        assert!(settings.address.is_none());
        assert_eq!(settings.proposed_address.as_deref(), expected);
    }
    let denied = service.start_challenge().await.unwrap();
    let wrong = serde_json::to_vec(&json!({
        "wallet_request": LOCKED,
        "expected_version": 0,
        "expected_address": "different@addresses.example.com",
        "disclose_direct_request": false,
    }))
    .unwrap();
    let time = now();
    let auth = authorization(&key, &denied, "POST", &wrong, time, false);
    assert!(matches!(
        service
            .apply_route(&challenge(&denied), &auth, &wrong, time)
            .await,
        Err(EnrollmentError::StaleVersion)
    ));

    let left = service.start_challenge().await.unwrap();
    let right = service.start_challenge().await.unwrap();
    let left_token = challenge(&left);
    let right_token = challenge(&right);
    let body = serde_json::to_vec(&json!({
        "wallet_request": LOCKED,
        "expected_version": 0,
        "expected_address": "sat@addresses.example.com",
        "disclose_direct_request": false,
    }))
    .unwrap();
    let time = now();
    let auth = authorization(&key, &left, "POST", &body, time, false);
    let other = authorization(&signer(28), &left, "POST", &body, time, false);
    assert!(matches!(
        service.apply_route(&left_token, &other, &body, time).await,
        Err(EnrollmentError::Authorization)
    ));
    assert!(matches!(
        service
            .apply_route(&left_token, &auth, &form(0, true), time)
            .await,
        Err(EnrollmentError::Authorization)
    ));
    let right_auth = authorization(&key, &right, "POST", &body, time, false);
    let (one, two) = tokio::join!(
        service.apply_route(&left_token, &auth, &body, time),
        service.apply_route(&right_token, &right_auth, &body, time)
    );
    let (success, failure) = if one.is_ok() { (one, two) } else { (two, one) };
    let registered = success.unwrap();
    assert_eq!(registered.name, "sat");
    assert_eq!(registered.domain, "addresses.example.com");
    assert_eq!(registered.route_version, 1);
    assert!(matches!(failure, Err(EnrollmentError::StaleVersion)));

    let settings = service.settings_challenge().await.unwrap();
    let auth = authorization(&key, &settings, "POST", b"{}", time, false);
    let current = service
        .current_settings(&challenge(&settings), &auth, b"{}", time)
        .await
        .unwrap();
    assert_eq!(
        current.address.as_deref(),
        Some("sat@addresses.example.com")
    );
    assert!(current.proposed_address.is_none());
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT a.name, a.kind, encode(p.owner, 'hex') FROM address a
         JOIN payable_address p USING (domain, name)",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows, vec![("sat".into(), "free".into(), owner)]);
    for (table, sql) in [
        ("account", "SELECT count(*) FROM account"),
        ("address", "SELECT count(*) FROM address"),
        ("wallet_route", "SELECT count(*) FROM wallet_route"),
    ] {
        let count: i64 = sqlx::query_scalar(sql).fetch_one(&pool).await.unwrap();
        assert_eq!(count, 1, "{table}");
    }

    let update = service.start_challenge().await.unwrap();
    let update_body = form(1, false);
    let other = authorization(&signer(28), &update, "POST", &update_body, time, false);
    assert!(matches!(
        service
            .apply_route(&challenge(&update), &other, &update_body, time)
            .await,
        Err(EnrollmentError::Authorization)
    ));
    let approved = authorization(&key, &update, "POST", &update_body, time, false);
    let updated = service
        .apply_route(&challenge(&update), &approved, &update_body, time)
        .await
        .unwrap();
    assert_eq!(updated.name, "sat");
    assert_eq!(updated.route_version, 2);
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM wallet_route ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(versions, [1, 2]);

    let update = stale_configuration.start_challenge().await.unwrap();
    let update_body = form(2, false);
    let approved = authorization(&key, &update, "POST", &update_body, time, false);
    assert!(matches!(
        stale_configuration
            .apply_route(&challenge(&update), &approved, &update_body, time)
            .await,
        Err(EnrollmentError::AddressUnavailable)
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn fixed_free_enrollment_rolls_back_on_reserved_or_occupied_name(pool: PgPool) {
    roles::apply_role_grants(&pool);
    let web = roles::role_pool(&pool, "cas_web").await;
    let key = signer(27);
    let owner = key.x_only_public_key().0.to_string();
    sqlx::raw_sql(
        "INSERT INTO address (domain, name, kind)
             VALUES ('addresses.example.com', 'sat', 'reserved');
         INSERT INTO account (pubkey) VALUES (decode(repeat('01', 32), 'hex'));
         INSERT INTO address (domain, name, owner, kind)
             VALUES ('addresses.example.com', 'occupied', decode(repeat('01', 32), 'hex'), 'free');",
    )
    .execute(&pool)
    .await
    .unwrap();
    for name in ["sat", "occupied"] {
        let service = service(web.clone())
            .with_fixed_free(&owner, name.into())
            .unwrap();
        let url = service.start_challenge().await.unwrap();
        let body = form(0, false);
        let time = now();
        let auth = authorization(&key, &url, "POST", &body, time, false);
        assert!(matches!(
            service
                .apply_route(&challenge(&url), &auth, &body, time)
                .await,
            Err(EnrollmentError::AddressUnavailable)
        ));
    }
    let counts: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM account), (SELECT count(*) FROM address),
                (SELECT count(*) FROM wallet_route),
                (SELECT count(*) FROM enrollment_challenge WHERE consumed_at IS NOT NULL)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 2, 0, 0));
}

#[sqlx::test(migrations = "./migrations")]
async fn fixed_inbox_rejects_other_signers_before_consuming_challenge(pool: PgPool) {
    use axum::{
        Router,
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use cashu_address_server::{
        inbox::Inbox,
        proof_state::PublicMintStatus,
        publication::{PublicationKey, PublicationKind},
    };
    use tower::ServiceExt;

    async fn issue(router: &Router, action: &str) -> Url {
        let response = router
            .clone()
            .oneshot(
                Request::post("/api/v1/inbox/challenge")
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"action": action}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let data: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        data["sign_url"].as_str().unwrap().parse().unwrap()
    }

    async fn call(router: &Router, url: &Url, auth: &str, body: &str) -> StatusCode {
        let target = format!("{}?{}", url.path(), url.query().unwrap());
        router
            .clone()
            .oneshot(
                Request::post(target)
                    .header("authorization", auth)
                    .body(Body::from(body.to_owned()))
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    }

    roles::apply_role_grants(&pool);
    let inbox = roles::role_pool(&pool, "cas_inbox").await;
    let owner = signer(29);
    let other = signer(30);
    let router = |fixed_owner| {
        Inbox::router_with_owner(
            inbox.clone(),
            "https://addresses.example.com".parse().unwrap(),
            PublicationKey::new(PublicationKind::Delivery, &[42; 32]).unwrap(),
            PublicMintStatus::new("https://mint.example.com".parse().unwrap()).unwrap(),
            Vec::new(),
            fixed_owner,
        )
        .unwrap()
    };
    let restricted = router(Some(owner.x_only_public_key().0));
    for (action, body, expected) in [
        ("list", "{}", StatusCode::OK),
        (
            "export",
            r#"{"operation":"00000000-0000-0000-0000-000000000001"}"#,
            StatusCode::NOT_FOUND,
        ),
    ] {
        let url = issue(&restricted, action).await;
        let time = now();
        let wrong = authorization(&other, &url, "POST", body.as_bytes(), time, false);
        let correct = authorization(&owner, &url, "POST", body.as_bytes(), time, false);
        assert_eq!(
            call(&restricted, &url, &wrong, body).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            call(&restricted, &url, &correct, &format!("{body} ")).await,
            StatusCode::UNAUTHORIZED
        );
        // The same challenge still works for the allowed signer and exact body.
        assert_eq!(call(&restricted, &url, &correct, body).await, expected);
        assert_eq!(
            call(&restricted, &url, &correct, body).await,
            StatusCode::UNAUTHORIZED
        );
    }

    let default = router(None);
    let url = issue(&default, "list").await;
    let signed = authorization(&other, &url, "POST", b"{}", now(), false);
    assert_eq!(call(&default, &url, &signed, "{}").await, StatusCode::OK);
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
        &key.x_only_public_key().0.to_byte_array(),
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
    use cashu_address_server::{request::LockedRequest, web::router};
    use std::sync::Arc;
    use tower::ServiceExt;

    let stock_request = std::env::var_os("CAS_TEST_STOCK_WALLET_REQUEST_FILE");
    let mut relays = vec!["wss://relay.example.com".parse().unwrap()];
    let encoded_request = match &stock_request {
        Some(path) => {
            relays.extend(
                [
                    "wss://relay.damus.io",
                    "wss://nos.lol",
                    "wss://relay.primal.net",
                ]
                .map(|relay| relay.parse::<Url>().unwrap()),
            );
            std::fs::read_to_string(path).expect("stock wallet request file")
        }
        None => LOCKED.to_owned(),
    };
    let mint = "https://mint.example.com".parse().unwrap();
    let locked = LockedRequest::parse(encoded_request.trim(), &mint, &relays).unwrap();
    let service = Enrollment::new(
        pool.clone(),
        "https://addresses.example.com".parse().unwrap(),
        mint,
        relays,
        "fixture-key".into(),
        &[42; 32],
    )
    .unwrap();
    let app = router(Some(Arc::new(service)));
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
    let preview = |request: &str| {
        Request::post("/api/v1/account/preview")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"wallet_request": request.trim()}).to_string(),
            ))
            .unwrap()
    };
    let unlocked = app
        .clone()
        .oneshot(preview(include_str!("fixtures/android-unlocked.txt")))
        .await
        .unwrap();
    assert_eq!(unlocked.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let previewed = app
        .clone()
        .oneshot(preview(&encoded_request))
        .await
        .unwrap();
    assert_eq!(previewed.status(), StatusCode::OK);
    let preview_body: serde_json::Value =
        serde_json::from_slice(&to_bytes(previewed.into_body(), 1024).await.unwrap()).unwrap();
    let fingerprint = Sha256::digest(locked.spending_key().serialize());
    assert_eq!(preview_body["fingerprint"], hex::encode(&fingerprint[..8]));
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

    let content = serde_json::to_vec(&json!({
        "wallet_request": encoded_request.trim(),
        "expected_version": 0,
        "disclose_direct_request": true,
    }))
    .unwrap();
    let owner = signer(23);
    let authorization = authorization(&owner, &target, "POST", &content, now(), false);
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
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
    assert_eq!(body["route_version"], 1);
    let address = body["address"].as_str().unwrap();
    let (version, public_request, ciphertext): (i64, String, Vec<u8>) = sqlx::query_as(
        "SELECT r.version, r.public_request, r.encrypted_request
         FROM payable_address a JOIN wallet_route r USING (owner, domain)
         WHERE a.name || '@' || a.domain = $1 AND a.owner = $2",
    )
    .bind(address)
    .bind(owner.x_only_public_key().0.to_byte_array().as_slice())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(version, 1);
    assert!(public_request == locked.direct_request(), "route changed");
    assert!(ciphertext.as_slice() != public_request.as_bytes());
    assert_eq!(ciphertext.len(), public_request.len() + 16);
    let response = app.oneshot(request(&uri)).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    if stock_request.is_some() {
        println!(
            "CAS previewed and enrolled the released APK's exact locked request through a signed HTTP action and PostgreSQL."
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn profile_publication_edge_forwards_only_an_owned_signed_update(pool: PgPool) {
    use axum::{
        Json, Router,
        body::{Body, to_bytes},
        http::{Request, StatusCode},
        routing::post,
    };
    use cashu_address_server::profile_relay;
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tower::ServiceExt;

    let app = Arc::new(service(pool));
    let owner = signer(55);
    let outsider = signer(56);
    let time = now();
    let url = app.start_challenge().await.unwrap();
    let route = form(0, false);
    let enrolled = app
        .apply_route(
            &challenge(&url),
            &authorization(&owner, &url, "POST", &route, time, false),
            &route,
            time,
        )
        .await
        .unwrap();
    let address = format!("{}@{}", enrolled.name, enrolled.domain);
    let socket = std::env::temp_dir().join(format!("cas-profile-{}.sock", uuid::Uuid::new_v4()));
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observer = calls.clone();
    let fake = Router::new().route(
        "/api/v1/profile-relay/publish",
        post(move |Json(body): Json<serde_json::Value>| {
            let observer = observer.clone();
            async move {
                observer.fetch_add(1, Ordering::SeqCst);
                let event: serde_json::Value =
                    serde_json::from_str(body["signed"].as_str().unwrap()).unwrap();
                Json(json!({"accepted":1,"attempted":1,"event_id":event["id"]}))
            }
        }),
    );
    let worker = tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
    let edge = profile_relay::edge_router(&socket, Some(app)).unwrap();
    let signed = |signer: &Keypair, timestamp, content: &str| {
        let author = signer.x_only_public_key().0.to_string();
        let tags: Vec<Vec<String>> = Vec::new();
        let digest: [u8; 32] = Sha256::digest(
            serde_json::to_vec(&(0, &author, timestamp, 0, &tags, content)).unwrap(),
        )
        .into();
        json!({"kind":0,"pubkey":author,"id":hex::encode(digest),"created_at":timestamp,"tags":tags,"content":content,
            "sig":secp256k1::schnorr::sign_no_aux_rand(&digest, signer).to_string()}).to_string()
    };
    let update = |signer: &Keypair, name: &str| {
        let content = json!({"lud16":address,"name":name}).to_string();
        let payload = json!({"previous":signed(signer,time-2,r#"{"name":"keep"}"#),"address":address,"signed":signed(signer,time,&content)});
        Request::post("/api/v1/profile-relay/publish")
            .header("content-type", "application/json")
            .body(Body::from(payload.to_string()))
            .unwrap()
    };
    for (request, expected) in [
        (update(&owner, "changed"), StatusCode::UNPROCESSABLE_ENTITY),
        (update(&outsider, "keep"), StatusCode::CONFLICT),
    ] {
        assert_eq!(
            edge.clone().oneshot(request).await.unwrap().status(),
            expected
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let result = tokio::time::timeout(Duration::from_secs(3), edge.oneshot(update(&owner, "keep")))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(result.into_body(), 2048).await.unwrap()).unwrap();
    assert_eq!(body["accepted"], 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    worker.abort();
    let _ = worker.await;
    std::fs::remove_file(socket).unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn nutzap_disclosure_requires_the_enrolled_author_and_fresh_consent(pool: PgPool) {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode, header},
    };
    use std::sync::Arc;
    use tower::ServiceExt;

    let enrollment = Arc::new(service(pool.clone()));
    let app = cashu_address_server::web::router(Some(enrollment.clone())).merge(
        cashu_address_server::profile::router(
            pool,
            "https://addresses.example.com".parse().unwrap(),
            Default::default(),
        )
        .unwrap(),
    );
    let owner = signer(86);
    let other = signer(87);
    let receiving_key = signer(88).x_only_public_key().0.to_string();
    let time = now();
    let make_event = |signer: &Keypair, timestamp: u64, key: &str, relay: &str| {
        let author = signer.x_only_public_key().0.to_string();
        let tags = json!([
            ["pubkey", key],
            ["relay", relay],
            ["mint", "https://mint.example.com", "sat", "usd"],
            ["mint", "https://other.example.com", "usd"],
            ["extra", "preserve in source"]
        ]);
        let digest: [u8; 32] =
            Sha256::digest(serde_json::to_vec(&(0, &author, timestamp, 10019, &tags, "")).unwrap())
                .into();
        json!({"kind": 10019, "pubkey": author, "created_at": timestamp, "tags": tags,
               "content": "", "id": hex::encode(digest), "sig": secp256k1::schnorr::sign_no_aux_rand(&digest, signer).to_string()}).to_string()
    };
    let json_body = |response: axum::response::Response| async move {
        serde_json::from_slice::<serde_json::Value>(
            &to_bytes(response.into_body(), 16_384).await.unwrap(),
        )
        .unwrap()
    };
    let action = |payload: serde_json::Value| {
        let app = app.clone();
        async move {
            let challenge = app
                .clone()
                .oneshot(
                    Request::post("/api/v1/account/nutzap/challenge")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let target: Url = json_body(challenge).await["sign_url"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();
            let body = serde_json::to_vec(&payload).unwrap();
            let uri = format!("{}?{}", target.path(), target.query().unwrap());
            let request = Request::post(uri)
                .header(
                    header::AUTHORIZATION,
                    authorization(&owner, &target, "POST", &body, now(), false),
                )
                .body(Body::from(body))
                .unwrap();
            app.oneshot(request).await.unwrap()
        }
    };
    assert_eq!(
        action(json!({"action":"read"})).await.status(),
        StatusCode::CONFLICT
    );
    let url = enrollment.start_challenge().await.unwrap();
    let body = serde_json::to_vec(&json!({"wallet_request": LOCKED, "expected_version": 0,
        "disclose_direct_request": false, "profile": {"visible":true,"publish_nip05":false,"display_name":"","about":"","website":""}})).unwrap();
    let registered = enrollment
        .apply_route(
            &challenge(&url),
            &authorization(&owner, &url, "POST", &body, time, false),
            &body,
            time,
        )
        .await
        .unwrap();
    let get_public = || {
        let path = format!("/api/v1/address/{}", registered.name);
        let app = app.clone();
        async move {
            json_body(
                app.oneshot(Request::get(path).body(Body::empty()).unwrap())
                    .await
                    .unwrap(),
            )
            .await
        }
    };
    assert!(get_public().await["nutzap"].is_null());
    let publish =
        |revision, event| action(json!({"action":"publish", "revision":revision, "event":event}));
    let valid = make_event(&owner, time, &receiving_key, "wss://relay.example.com");
    assert_eq!(
        publish(
            0,
            make_event(&other, time, &receiving_key, "wss://relay.example.com")
        )
        .await
        .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        publish(
            0,
            make_event(
                &owner,
                time,
                &owner.x_only_public_key().0.to_string(),
                "wss://relay.example.com"
            )
        )
        .await
        .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        publish(
            0,
            make_event(&owner, time, &receiving_key, "wss://127.0.0.1")
        )
        .await
        .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let response = publish(0, valid.clone()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let capability = get_public().await["nutzap"].clone();
    assert_eq!(capability["receiving_key"], receiving_key);
    assert_eq!(capability["sat_mints"], json!(["https://mint.example.com"]));
    assert_eq!(capability["relays"], json!(["wss://relay.example.com"]));
    assert!(capability.get("tags").is_none());
    assert_eq!(
        publish(
            1,
            make_event(&owner, time - 1, &receiving_key, "wss://relay.example.com")
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        action(json!({"action":"hide","revision":1})).await.status(),
        StatusCode::OK
    );
    assert!(get_public().await["nutzap"].is_null());
    assert_eq!(
        publish(1, valid.clone()).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(publish(2, valid).await.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn payment_journal_freezes_route_and_enqueues_paid_jobs_once(pool: PgPool) {
    use std::{collections::BTreeMap, sync::Arc, time::Duration};

    use bitcoin::{
        hashes::{Hash, sha256},
        secp256k1 as bitcoin_secp,
    };
    use cashu_address_server::{
        issuance::Keyset,
        payment::{MintInvoicePolicy, PaymentError, PaymentIntent, PaymentJobKind, PaymentStore},
        publication::{PublicationKey, PublicationKind},
    };
    use lightning_invoice::{Currency, InvoiceBuilder, PaymentSecret};
    use uuid::Uuid;

    let enrollment = Arc::new(service(pool.clone()));
    let owner = signer(24);
    let enroll = |version: i64| {
        let enrollment = enrollment.clone();
        async move {
            let url = enrollment.start_challenge().await.unwrap();
            let body = form(version, false);
            let time = now();
            let auth = authorization(&owner, &url, "POST", &body, time, false);
            enrollment
                .apply_route(&challenge(&url), &auth, &body, time)
                .await
                .unwrap()
        }
    };
    let first = enroll(0).await;
    let former_signer = signer(26).x_only_public_key().0;
    let store = PaymentStore::new(
        pool.clone(),
        enrollment.clone(),
        "fixture-journal".into(),
        &[17; 32],
    )
    .unwrap()
    .with_publication(
        PublicationKey::new(PublicationKind::Delivery, &[18; 32]).unwrap(),
        Some((
            PublicationKey::new(PublicationKind::Receipt, &[19; 32]).unwrap(),
            former_signer,
        )),
    )
    .unwrap();
    let mint_key = signer(25).public_key();
    let keyset = Keyset {
        id: "009aa77b12345678".into(),
        input_fee_ppk: 100,
        denominations: BTreeMap::from([(1, mint_key), (2, mint_key), (4, mint_key), (8, mint_key)]),
    };
    let metadata = "[[\"text/plain\",\"CAS fixture\"]]";
    let event = [33; 32];
    let terms = |operation, amount_msat, zap| PaymentIntent {
        operation,
        name: &first.name,
        amount_msat,
        exact_description: metadata,
        verified_zap: zap,
    };
    let one = Uuid::new_v4();
    let two = Uuid::new_v4();
    let (left, right) = tokio::join!(
        store.prepare(terms(one, 15_000, Some(event)), &keyset),
        store.prepare(terms(two, 15_000, Some(event)), &keyset),
    );
    let mut left = left.unwrap();
    let right = right.unwrap();
    let pending = store.receipt_key_status(former_signer).await.unwrap();
    assert_eq!(pending.pending_quotes, 1);
    assert!(!pending.safe_to_retire);
    assert_eq!(left.operation(), right.operation());
    assert_eq!(
        left.journal_record().digest(),
        right.journal_record().digest()
    );
    assert!(matches!(
        store
            .prepare(terms(one, 14_000, Some(event)), &keyset)
            .await,
        Err(PaymentError::Conflict)
    ));
    let updated = enroll(1).await;
    assert_eq!(updated.route_version, 2);
    let retry = store
        .prepare(terms(Uuid::new_v4(), 15_000, Some(event)), &keyset)
        .await
        .unwrap();
    assert_eq!(
        left.journal_record().digest(),
        retry.journal_record().digest()
    );
    let anonymous = store
        .prepare(terms(Uuid::new_v4(), 15_000, None), &keyset)
        .await
        .unwrap();
    assert_ne!(left.operation(), anonymous.operation());
    let old_version: i64 =
        sqlx::query_scalar("SELECT route_version FROM personal_payment WHERE operation = $1")
            .bind(left.operation())
            .fetch_one(&pool)
            .await
            .unwrap();
    let new_version: i64 =
        sqlx::query_scalar("SELECT route_version FROM personal_payment WHERE operation = $1")
            .bind(anonymous.operation())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((old_version, new_version), (1, 2));

    // The payer obtained a short invoice earlier and the authenticated settlement arrived late.
    let time = now() - 10;
    let invoice_context = bitcoin_secp::Secp256k1::new();
    let invoice_key = bitcoin_secp::SecretKey::from_slice(&[42; 32]).unwrap();
    let invoice_pub = invoice_key.public_key(&invoice_context).serialize();
    let hash = sha256::Hash::hash(b"test-preimage");
    let invoice = InvoiceBuilder::new(Currency::Bitcoin)
        .description_hash(sha256::Hash::hash(metadata.as_bytes()))
        .payment_hash(hash)
        .payment_secret(PaymentSecret([5; 32]))
        .duration_since_epoch(Duration::from_secs(time))
        .expiry_time(Duration::from_secs(2))
        .min_final_cltv_expiry_delta(18)
        .amount_milli_satoshis(15_000)
        .build_signed(|message| invoice_context.sign_ecdsa_recoverable(message, &invoice_key))
        .unwrap()
        .to_string();
    let policy = || MintInvoicePolicy {
        signer: secp256k1::PublicKey::from_slice(&invoice_pub).unwrap(),
        currency: Currency::Bitcoin,
        now: time,
        max_lifetime: 20,
    };
    let quote = format!("cas-{}", left.operation());

    assert!(matches!(left.claim_plan(), Err(PaymentError::Durability)));
    assert_eq!(
        store
            .record_invoice(&left, &quote, &invoice, policy())
            .await,
        Err(PaymentError::Durability)
    );
    assert_eq!(
        store.confirm_journal(&mut left, [0; 32]).await,
        Err(PaymentError::Durability)
    );
    let digest = left.journal_record().digest();
    store.confirm_journal(&mut left, digest).await.unwrap();
    assert_eq!(left.claim_plan().unwrap().face_value(), 15);
    assert_eq!(
        store
            .record_paid(left.operation(), &quote, hash.to_byte_array())
            .await,
        Err(PaymentError::Conflict)
    );
    let accepted = store
        .record_invoice(&left, &quote, &invoice, policy())
        .await
        .unwrap();
    assert_eq!(accepted.payment_hash, hash.to_byte_array());
    let expired = store.receipt_key_status(former_signer).await.unwrap();
    assert_eq!(expired.unpaid_expired, 1);
    assert_eq!(expired.paid_unfinished, 0);
    assert!(!expired.safe_to_retire);

    let operation = left.operation();
    let (first_result, second_result) = tokio::join!(
        store.record_paid(operation, &quote, hash.to_byte_array()),
        store.record_paid(operation, &quote, hash.to_byte_array()),
    );
    first_result.unwrap();
    second_result.unwrap();
    let settled = store.receipt_key_status(former_signer).await.unwrap();
    assert_eq!(settled.unpaid_expired, 0);
    assert_eq!(settled.paid_unfinished, 1);
    assert!(!settled.safe_to_retire);
    let unreadable = PaymentStore::new(pool.clone(), enrollment, "other-journal".into(), &[17; 32])
        .unwrap()
        .with_publication(
            PublicationKey::new(PublicationKind::Delivery, &[18; 32]).unwrap(),
            Some((
                PublicationKey::new(PublicationKind::Receipt, &[19; 32]).unwrap(),
                former_signer,
            )),
        )
        .unwrap()
        .receipt_key_status(former_signer)
        .await
        .unwrap();
    assert_eq!(unreadable.unknown_signer, 1);
    assert!(!unreadable.safe_to_retire);
    let jobs: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM personal_payment_job WHERE operation = $1 ORDER BY kind",
    )
    .bind(operation)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(jobs, vec!["issue", "zap_receipt"]);
    let (first_worker, second_worker) = tokio::join!(
        store.lease(PaymentJobKind::Issue),
        store.lease(PaymentJobKind::Issue),
    );
    let first_worker = first_worker.unwrap();
    let second_worker = second_worker.unwrap();
    assert_ne!(first_worker.is_some(), second_worker.is_some());
    let lease = first_worker.or(second_worker).unwrap();
    assert_eq!(lease.operation(), operation);
    assert_eq!(lease.attempts(), 1);
    store.defer(&lease, 0).await.unwrap();
    let next = store.lease(PaymentJobKind::Issue).await.unwrap().unwrap();
    assert_eq!(next.operation(), operation);
    assert_eq!(next.attempts(), 2);
    assert_eq!(store.defer(&lease, 0).await, Err(PaymentError::Conflict));
    assert!(
        store
            .lease(PaymentJobKind::ZapReceipt)
            .await
            .unwrap()
            .is_some()
    );
    let recovered = store.load_leased_payment(&next).await.unwrap();
    let promises = fixture_promises(
        recovered.claim_plan().unwrap(),
        SecretKey::from_secret_bytes([25; 32]).unwrap(),
    );
    assert_eq!(
        store.complete_issuance(&lease, &keyset, &promises).await,
        Err(PaymentError::Conflict)
    );
    assert_eq!(
        store
            .complete_issuance(&next, &keyset, &promises[..1])
            .await,
        Err(PaymentError::Terms)
    );
    assert!(
        store
            .lease(PaymentJobKind::PrivateDelivery)
            .await
            .unwrap()
            .is_none()
    );
    let mut substituted = Keyset {
        id: keyset.id.clone(),
        denominations: keyset.denominations.clone(),
        input_fee_ppk: keyset.input_fee_ppk,
    };
    substituted.denominations.insert(1, signer(26).public_key());
    assert_eq!(
        store
            .complete_issuance(&next, &substituted, &promises)
            .await,
        Err(PaymentError::Terms)
    );
    store
        .complete_issuance(&next, &keyset, &promises)
        .await
        .unwrap();
    assert_eq!(
        store.complete_issuance(&next, &keyset, &promises).await,
        Err(PaymentError::Conflict)
    );
    assert!(store.lease(PaymentJobKind::Issue).await.unwrap().is_none());
    assert!(
        store
            .lease(PaymentJobKind::PrivateDelivery)
            .await
            .unwrap()
            .is_some()
    );
    let protected: Vec<u8> =
        sqlx::query_scalar("SELECT encrypted_proofs FROM personal_issuance WHERE operation = $1")
            .bind(operation)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!protected.windows(4).any(|word| word == b"P2PK"));
}

fn fixture_promises(
    plan: &cashu_address_server::issuance::ClaimPlan,
    mint: SecretKey,
) -> Vec<cashu_address_server::issuance::BlindSignature> {
    fixture_sign_blinds(plan.outputs(), mint)
}

fn fixture_sign_blinds<'a>(
    outputs: impl IntoIterator<Item = &'a cashu_address_server::issuance::BlindedOutput>,
    mint: SecretKey,
) -> Vec<cashu_address_server::issuance::BlindSignature> {
    use cashu_address_server::issuance::{BlindDleq, BlindSignature};
    use secp256k1::{PublicKey, Scalar};

    let mint_pub = mint.public_key();
    outputs
        .into_iter()
        .map(|output| {
            let blinded: PublicKey = output.blinded.parse().unwrap();
            let signed = blinded.mul_tweak(&Scalar::from(mint)).unwrap();
            let nonce = loop {
                if let Ok(nonce) = SecretKey::from_secret_bytes(rand::random()) {
                    break nonce;
                }
            };
            let r1 = nonce.public_key();
            let r2 = blinded.mul_tweak(&Scalar::from(nonce)).unwrap();
            let mut challenge = Sha256::new();
            for point in [r1, r2, mint_pub, signed] {
                challenge.update(hex::encode(point.serialize_uncompressed()).as_bytes());
            }
            let e = SecretKey::from_secret_bytes(challenge.finalize().into()).unwrap();
            let mint_times_e = mint.mul_tweak(&Scalar::from(e)).unwrap();
            let s = nonce.add_tweak(&Scalar::from(mint_times_e)).unwrap();
            BlindSignature {
                id: output.id.clone(),
                amount: output.amount,
                signed: signed.to_string(),
                dleq: BlindDleq {
                    e: e.display_secret().to_string(),
                    s: s.display_secret().to_string(),
                },
            }
        })
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn claimant_recovers_lost_acceptance_before_reissuing(pool: PgPool) {
    recovery_scenario(pool, None).await;
}

struct PhysicalRecovery {
    root: std::path::PathBuf,
    pg_bin: std::path::PathBuf,
    user: String,
}

impl PhysicalRecovery {
    async fn step(&self, action: &str) {
        let mut command = std::process::Command::new("bash");
        command
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tools/postgres/journal-pitr-step.sh"
            ))
            .args([action, &self.user])
            .arg(&self.root)
            .arg(&self.pg_bin);
        let status = tokio::task::spawn_blocking(move || command.status())
            .await
            .unwrap()
            .expect("start the disposable PITR fixture step");
        assert!(status.success(), "disposable PITR step failed: {action}");
    }

    async fn connect(&self, socket: &str, port: u16) -> PgPool {
        PgPool::connect_with(
            sqlx::postgres::PgConnectOptions::new()
                .socket(self.root.join(socket))
                .port(port)
                .username(&self.user)
                .database("postgres"),
        )
        .await
        .unwrap()
    }
}

#[tokio::test]
#[ignore = "run tools/postgres/pitr-test.sh /path/to/pg/bin --journal"]
async fn claimant_reconciles_physical_restore() {
    let fixture = PhysicalRecovery {
        root: std::env::var_os("CAS_TEST_PITR_ROOT").unwrap().into(),
        pg_bin: std::env::var_os("CAS_TEST_PITR_PG_BIN").unwrap().into(),
        user: std::env::var("CAS_TEST_PITR_USER").unwrap(),
    };
    assert!(fixture.root.join(".cas-pitr-fixture").is_file());
    let pool = fixture.connect("primary-sock", 5432).await;
    sqlx::migrate!().run(&pool).await.unwrap();
    recovery_scenario(pool, Some(fixture)).await;
}

async fn recovery_scenario(pool: PgPool, physical: Option<PhysicalRecovery>) {
    use std::{
        collections::BTreeMap,
        os::unix::fs::DirBuilderExt,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use bitcoin::{
        hashes::{Hash, sha256},
        secp256k1 as bitcoin_secp,
    };
    use cashu_address_server::{
        inbox::{self, Inbox},
        issuance::{BlindSignature, BlindedOutput, Keyset},
        lnurl::{self, PayPolicy, PayRoutes, ZapPolicy},
        payment::{JournalRecord, MintInvoicePolicy, PaymentError, PaymentStore},
        proof_state::{ObservingError, ProofStatus, SpendState},
        provider::{
            ClaimReply, ClaimRequest, QuoteReply, QuoteRequest, RecoveryQuoteReply, StatusReply,
        },
        publication::{PublicationKey, PublicationKind, Publisher},
        quote::{
            Mint, ProviderError, QuoteError, QuoteService, RecoveryJournal, quote_commitment,
            recover_record,
        },
        recovery::{self, RecoveryReceiver},
        relay::RelaySink,
    };
    use lightning_invoice::{Currency, InvoiceBuilder, PaymentSecret};
    use tower::ServiceExt;
    use uuid::Uuid;

    struct Journal {
        permit: Arc<AtomicBool>,
        endpoint: axum::Router,
        token: String,
    }

    impl RecoveryJournal for Journal {
        async fn persist(&self, record: &JournalRecord) -> Result<[u8; 32], ProviderError> {
            if !self.permit.load(Ordering::SeqCst) {
                return Err(ProviderError::Unavailable);
            }
            let response = self
                .endpoint
                .clone()
                .oneshot(
                    Request::put(format!("/private/cas/v1/recovery/{}", record.operation))
                        .header("authorization", format!("Bearer {}", self.token))
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(record).unwrap()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let ack: serde_json::Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap())
                    .unwrap();
            let mut digest = [0; 32];
            hex::decode_to_slice(ack["digest"].as_str().unwrap(), &mut digest).unwrap();
            Ok(digest)
        }
    }

    #[derive(Clone, Default)]
    struct Relay(Arc<Mutex<RelayState>>);

    #[derive(Default)]
    struct RelayState {
        attempts: Vec<nostr::prelude::Event>,
        retained: BTreeMap<nostr::prelude::EventId, nostr::prelude::Event>,
    }

    impl Relay {
        fn attempts(&self) -> Vec<nostr::prelude::Event> {
            self.0.lock().unwrap().attempts.clone()
        }

        fn evict(&self, id: nostr::prelude::EventId) {
            assert!(self.0.lock().unwrap().retained.remove(&id).is_some());
        }

        fn inbox(&self, receiver: nostr::prelude::PublicKey) -> Vec<nostr::prelude::Event> {
            self.0
                .lock()
                .unwrap()
                .retained
                .values()
                .filter(|event| {
                    event.kind == nostr::prelude::Kind::GiftWrap
                        && event.tags.public_keys().any(|key| key == receiver)
                })
                .cloned()
                .collect()
        }
    }

    impl RelaySink for Relay {
        async fn publish(&self, _relay: &Url, event: &nostr::prelude::Event) -> bool {
            let mut seen = self.0.lock().unwrap();
            seen.attempts.push(event.clone());
            if seen.attempts.len() == 1 {
                return false;
            }
            seen.retained.insert(event.id, event.clone());
            true
        }
    }

    struct StatusFixture {
        result: Option<Vec<SpendState>>,
    }

    impl ProofStatus for StatusFixture {
        async fn states(
            &self,
            mint: &Url,
            ids: &[String],
        ) -> Result<BTreeMap<String, SpendState>, ObservingError> {
            assert_eq!(mint.as_str(), "https://mint.example.com/");
            let result = self.result.as_ref().ok_or(ObservingError)?;
            assert_eq!(ids.len(), result.len());
            Ok(ids.iter().cloned().zip(result.iter().copied()).collect())
        }
    }

    #[derive(Default)]
    struct Observations {
        commitment: Option<String>,
        quote_attempts: usize,
        original_quote: Option<QuoteReply>,
        lookup_attempts: usize,
        accepted: Vec<BlindSignature>,
        issuance_attempts: usize,
        withhold_promises: bool,
    }

    #[derive(Clone)]
    struct MintFixture {
        seen: Arc<Mutex<Observations>>,
        signer: bitcoin_secp::SecretKey,
        mint: SecretKey,
        time: u64,
        hash: sha256::Hash,
    }

    impl Mint for MintFixture {
        async fn keyset(&self, _id: Option<&str>) -> Result<Keyset, ProviderError> {
            Ok(Keyset {
                id: "009aa77b12345678".into(),
                denominations: BTreeMap::from_iter(
                    [1, 2, 4, 8].map(|n| (n, self.mint.public_key())),
                ),
                input_fee_ppk: 100,
            })
        }

        async fn create(&self, input: &QuoteRequest) -> Result<QuoteReply, ProviderError> {
            let commitment = quote_commitment(input)?;
            let mut seen = self.seen.lock().unwrap();
            seen.quote_attempts += 1;
            if let Some(original) = &seen.commitment {
                assert_eq!(original, &commitment);
            } else {
                seen.commitment = Some(commitment);
                return Err(ProviderError::Unavailable);
            }
            let context = bitcoin_secp::Secp256k1::new();
            let invoice = InvoiceBuilder::new(Currency::Bitcoin)
                .description_hash(input.description_hash.parse().unwrap())
                .payment_hash(self.hash)
                .payment_secret(PaymentSecret([5; 32]))
                .duration_since_epoch(Duration::from_secs(self.time))
                .expiry_time(Duration::from_secs(60))
                .min_final_cltv_expiry_delta(18)
                .amount_milli_satoshis(input.amount_sat * 1000)
                .build_signed(|msg| context.sign_ecdsa_recoverable(msg, &self.signer))
                .unwrap()
                .to_string();
            let reply = QuoteReply {
                operation: input.operation,
                quote: format!("cas-{}", input.operation),
                request: invoice,
                payment_hash: self.hash.to_string(),
                claim_pubkey: input.claim_pubkey.clone(),
                commitment: quote_commitment(input)?,
            };
            seen.original_quote = Some(reply.clone());
            Ok(reply)
        }

        async fn status(&self, operation: Uuid) -> Result<StatusReply, ProviderError> {
            Ok(StatusReply {
                operation,
                quote: format!("cas-{operation}"),
                payment_hash: self.hash.to_string(),
                settled: true,
                settled_at: Some(self.time),
            })
        }

        async fn lookup_recovery(
            &self,
            operation: Uuid,
        ) -> Result<RecoveryQuoteReply, ProviderError> {
            let mut seen = self.seen.lock().unwrap();
            seen.lookup_attempts += 1;
            let quote = seen
                .original_quote
                .clone()
                .filter(|reply| reply.operation == operation)
                .ok_or(ProviderError::Unavailable)?;
            Ok(RecoveryQuoteReply {
                quote,
                settled_at: Some(self.time),
                issued: !seen.accepted.is_empty(),
            })
        }

        async fn restore(
            &self,
            _operation: Uuid,
            outputs: &[BlindedOutput],
        ) -> Result<ClaimReply, ProviderError> {
            let seen = self.seen.lock().unwrap();
            if seen.withhold_promises {
                return Ok(ClaimReply {
                    outputs: Vec::new(),
                    signatures: Vec::new(),
                });
            }
            Ok(ClaimReply {
                outputs: if seen.accepted.is_empty() {
                    Vec::new()
                } else {
                    outputs.to_vec()
                },
                signatures: seen.accepted.clone(),
            })
        }

        async fn issue(
            &self,
            _operation: Uuid,
            input: &ClaimRequest<'_>,
        ) -> Result<ClaimReply, ProviderError> {
            let mut seen = self.seen.lock().unwrap();
            seen.issuance_attempts += 1;
            assert!(seen.accepted.is_empty());
            seen.accepted = fixture_sign_blinds(input.outputs, self.mint);
            Err(ProviderError::Unavailable)
        }
    }

    let enrollment = Arc::new(service(pool.clone()));
    let time = now();
    let url = enrollment.start_challenge().await.unwrap();
    let body = form(0, false);
    let auth = authorization(&signer(27), &url, "POST", &body, time, false);
    let address = enrollment
        .apply_route(&challenge(&url), &auth, &body, time)
        .await
        .unwrap();
    if let Some(fixture) = &physical {
        fixture.step("checkpoint").await;
    }
    let time = now();
    let delivery_signer = nostr::prelude::Keys::generate();
    let receipt_signer = nostr::prelude::Keys::generate();
    let receipt_key = receipt_signer.public_key().to_hex().parse().unwrap();
    let delivery_handoff = [40; 32];
    let receipt_handoff = [41; 32];
    let store = PaymentStore::new(
        pool.clone(),
        enrollment,
        "claimant-journal".into(),
        &[23; 32],
    )
    .unwrap()
    .with_publication(
        PublicationKey::new(PublicationKind::Delivery, &delivery_handoff).unwrap(),
        Some((
            PublicationKey::new(PublicationKind::Receipt, &receipt_handoff).unwrap(),
            receipt_key,
        )),
    )
    .unwrap();
    let seen = Arc::new(Mutex::new(Observations::default()));
    let mint = MintFixture {
        seen: seen.clone(),
        signer: bitcoin_secp::SecretKey::from_slice(&[3; 32]).unwrap(),
        mint: SecretKey::from_secret_bytes([24; 32]).unwrap(),
        time,
        hash: sha256::Hash::hash(b"synthetic claimant"),
    };
    let invoice_key = secp256k1::PublicKey::from_slice(
        &mint
            .signer
            .public_key(&bitcoin_secp::Secp256k1::new())
            .serialize(),
    )
    .unwrap();
    struct RemoveDirectory(std::path::PathBuf);
    impl Drop for RemoveDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let directory =
        RemoveDirectory(std::env::temp_dir().join(format!("cas-journal-{}", Uuid::new_v4())));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory.0)
        .unwrap();
    let token = hex::encode(rand::random::<[u8; 32]>());
    let receiver = Arc::new(RecoveryReceiver::new(directory.0.clone(), &token).unwrap());
    let permit = Arc::new(AtomicBool::new(false));
    let claimant = QuoteService::new(
        store,
        mint.clone(),
        Journal {
            permit: permit.clone(),
            token,
            endpoint: recovery::router(receiver),
        },
        Currency::Bitcoin,
        invoice_key,
        90,
    );
    let payee = signer(27).x_only_public_key().0;
    let payer = signer(28);
    let payer_key = payer.x_only_public_key().0.to_string();
    let tags = vec![
        vec!["p".to_owned(), payee.to_string()],
        vec!["amount".to_owned(), "15000".into()],
        vec!["relays".to_owned(), "wss://relay.example.com".into()],
    ];
    let zap_id: [u8; 32] = Sha256::digest(
        serde_json::to_vec(&(0, &payer_key, time, 9734, &tags, "test + zap")).unwrap(),
    )
    .into();
    let signature = secp256k1::schnorr::sign_no_aux_rand(&zap_id, &payer);
    let exact = serde_json::to_string_pretty(&json!({
        "pubkey": payer_key, "kind": 9734, "created_at": time, "tags": tags,
        "content": "test + zap", "sig": signature.to_string(), "id": hex::encode(zap_id),
    }))
    .unwrap();
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("amount", "15000")
        .append_pair("nostr", &exact)
        .finish();
    let endpoint = format!("/lnurlp/{}/callback?{query}", address.name);
    let policy = PayPolicy::new(
        "https://addresses.example.com/".parse().unwrap(),
        2_000,
        50_000,
        Some(ZapPolicy {
            receipt_key,
            receipt_relays: vec!["wss://relay.example.com".parse().unwrap()],
        }),
    )
    .unwrap();
    let sender_allowlist = vec!["wss://relay.example.com".parse().unwrap()];
    let delivered = Relay::default();
    let receipted = Relay::default();
    let delivery = Publisher::new(
        pool.clone(),
        "addresses.example.com".to_owned(),
        PublicationKey::new(PublicationKind::Delivery, &delivery_handoff).unwrap(),
        delivery_signer.clone(),
        sender_allowlist.clone(),
        delivered.clone(),
    )
    .unwrap();
    let receipts = Publisher::new(
        pool.clone(),
        "addresses.example.com".to_owned(),
        PublicationKey::new(PublicationKind::Receipt, &receipt_handoff).unwrap(),
        receipt_signer.clone(),
        sender_allowlist,
        receipted.clone(),
    )
    .unwrap();
    let pause = directory.0.join("pause-admission");
    let routes = Arc::new(
        PayRoutes::new(policy, claimant)
            .with_admission_pause_file(pause.clone())
            .unwrap(),
    );
    let socket = std::env::temp_dir().join(format!("cas-lnurl-{}.sock", Uuid::new_v4()));
    struct RemoveSocket(std::path::PathBuf);
    impl Drop for RemoveSocket {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _cleanup = RemoveSocket(socket.clone());
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let upstream = lnurl::router(routes.clone());
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let edge = lnurl::edge_router(&socket).unwrap();
    let head = edge
        .clone()
        .oneshot(Request::head(&endpoint).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(head.status(), StatusCode::METHOD_NOT_ALLOWED);
    let request = |path: String| {
        let edge = edge.clone();
        async move {
            let response = edge
                .oneshot(Request::get(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.headers()["cache-control"], "no-store");
            serde_json::from_slice::<serde_json::Value>(
                &to_bytes(response.into_body(), 32_768).await.unwrap(),
            )
            .unwrap()
        }
    };
    assert_eq!(
        request("/.well-known/lnurlp/unknown".into()).await["status"],
        "ERROR"
    );
    let registered = request(format!("/.well-known/lnurlp/{}", address.name)).await;
    assert_eq!(registered["tag"], "payRequest");
    assert_eq!(registered["allowsNostr"], true);
    assert_eq!(request(endpoint.clone()).await["status"], "ERROR");
    assert_eq!(seen.lock().unwrap().quote_attempts, 0);
    assert_eq!(std::fs::read_dir(&directory.0).unwrap().count(), 0);
    permit.store(true, Ordering::SeqCst);
    assert_eq!(request(endpoint.clone()).await["status"], "ERROR");
    let paid = request(endpoint.clone()).await;
    let invoice: lightning_invoice::Bolt11Invoice = paid["pr"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        invoice.description().to_string(),
        hex::encode(Sha256::digest(exact.as_bytes()))
    );
    assert_eq!(seen.lock().unwrap().quote_attempts, 2);
    assert_eq!(std::fs::read_dir(&directory.0).unwrap().count(), 1);
    std::fs::write(&pause, "").unwrap();
    assert_eq!(request(endpoint).await["pr"], paid["pr"]);
    let anonymous = request(format!("/lnurlp/{}/callback?amount=15000", address.name)).await;
    assert_eq!(anonymous["status"], "ERROR");
    assert_eq!(seen.lock().unwrap().quote_attempts, 2);
    assert!(!receipts.run_one().await.unwrap());
    assert!(!delivery.run_one().await.unwrap());
    assert_eq!(routes.claimant.poll(4).await.unwrap(), (1, 0));
    assert_eq!(routes.claimant.poll(4).await.unwrap(), (0, 0));
    let operation: Uuid =
        sqlx::query_scalar("SELECT operation FROM personal_payment WHERE zap_event = $1")
            .bind(zap_id.as_slice())
            .fetch_one(&pool)
            .await
            .unwrap();

    assert_eq!(
        routes.claimant.issue_one().await,
        Err(QuoteError::Provider(ProviderError::Unavailable))
    );
    sqlx::query(
        "UPDATE personal_payment_job SET next_attempt_at = clock_timestamp() WHERE operation = $1",
    )
    .bind(operation)
    .execute(&pool)
    .await
    .unwrap();
    assert!(routes.claimant.issue_one().await.unwrap());
    assert!(!routes.claimant.issue_one().await.unwrap());
    assert_eq!(seen.lock().unwrap().issuance_attempts, 1);
    let jobs: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM personal_payment_job WHERE operation = $1 ORDER BY kind",
    )
    .bind(operation)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(jobs, vec!["issue", "private_delivery", "zap_receipt"]);
    let proofs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM personal_issuance WHERE operation = $1")
            .bind(operation)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(proofs, 1);
    for publisher in [&delivery, &receipts] {
        assert!(publisher.run_one().await.unwrap());
        assert!(!publisher.run_one().await.unwrap());
    }
    sqlx::query(
        "UPDATE personal_payment_job SET next_attempt_at = clock_timestamp() WHERE operation = $1",
    )
    .bind(operation)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE personal_publication_relay SET next_attempt_at = clock_timestamp() WHERE operation = $1")
        .bind(operation).execute(&pool).await.unwrap();
    for publisher in [&delivery, &receipts] {
        assert!(publisher.run_one().await.unwrap());
        assert!(!publisher.run_one().await.unwrap());
    }

    let private_events = delivered.attempts();
    let receipt_events = receipted.attempts();
    assert_eq!(private_events.len(), 2);
    assert_eq!(receipt_events.len(), 2);
    assert_eq!(private_events[0], private_events[1]);
    assert_eq!(receipt_events[0], receipt_events[1]);
    let wrap = &private_events[0];
    assert_eq!(wrap.kind, nostr::prelude::Kind::GiftWrap);
    wrap.verify().unwrap();
    let wallet_transport = nostr::prelude::Keys::parse(&format!("{:064x}", 2)).unwrap();
    assert!(nostr::nips::nip59::extract_rumor(&receipt_signer, wrap).is_err());
    let opened = nostr::nips::nip59::extract_rumor(&wallet_transport, wrap).unwrap();
    assert_eq!(opened.sender, delivery_signer.public_key());
    assert_eq!(
        opened.rumor.kind,
        nostr::prelude::Kind::PrivateDirectMessage
    );
    let decoded: serde_json::Value = serde_json::from_str(&opened.rumor.content).unwrap();
    assert_eq!(decoded["id"], "synthetic-wallet");
    assert_eq!(decoded["unit"], "sat");
    assert_eq!(decoded["mint"], "https://mint.example.com/");
    let proof_amount: u64 = decoded["proofs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["amount"].as_u64().unwrap())
        .sum();
    assert_eq!(proof_amount, 15);

    let receipt = &receipt_events[0];
    receipt.verify().unwrap();
    assert_eq!(receipt.kind, nostr::prelude::Kind::ZapReceipt);
    assert_eq!(receipt.pubkey, receipt_signer.public_key());
    let details = serde_json::to_value(receipt).unwrap();
    for (name, expected) in [
        ("description", exact.as_str()),
        ("bolt11", paid["pr"].as_str().unwrap()),
        ("P", payer_key.as_str()),
    ] {
        assert!(
            details["tags"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tag| tag[0] == name && tag[1] == expected)
        );
    }
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM personal_publication_relay WHERE operation = $1 AND attempts = 2 AND acknowledged_at IS NOT NULL"
    ).bind(operation).fetch_one(&pool).await.unwrap();
    assert_eq!(total, 2);
    assert_eq!(
        delivered.inbox(wallet_transport.public_key()),
        vec![wrap.clone()]
    );
    delivered.evict(wrap.id);
    assert!(delivered.inbox(wallet_transport.public_key()).is_empty());
    assert!(!delivery.run_one().await.unwrap());
    sqlx::query(
        "UPDATE personal_delivery_observation SET refresh_after = clock_timestamp() - interval '8 days',
           next_observation_at = clock_timestamp() WHERE operation = $1",
    ).bind(operation).execute(&pool).await.unwrap();
    assert!(
        delivery
            .observe_one(&StatusFixture { result: None })
            .await
            .is_err()
    );
    assert!(!delivery.run_one().await.unwrap());
    assert!(delivered.inbox(wallet_transport.public_key()).is_empty());

    let snapshot = StatusFixture {
        result: Some(vec![
            SpendState::Spent,
            SpendState::Pending,
            SpendState::Unspent,
            SpendState::Unspent,
        ]),
    };
    sqlx::query(
        "UPDATE personal_delivery_observation SET next_observation_at = clock_timestamp() WHERE operation = $1",
    ).bind(operation).execute(&pool).await.unwrap();
    assert!(delivery.observe_one(&snapshot).await.unwrap());
    assert!(delivery.run_one().await.unwrap());
    let recovered_inbox = delivered.inbox(wallet_transport.public_key());
    assert_eq!(recovered_inbox.len(), 1);
    let refreshed = recovered_inbox.into_iter().next().unwrap();
    assert_ne!(refreshed.id, wrap.id);
    let rumor = nostr::nips::nip59::extract_rumor(&wallet_transport, &refreshed)
        .unwrap()
        .rumor;
    let refreshed: serde_json::Value = serde_json::from_str(&rumor.content).unwrap();
    assert_eq!(refreshed["id"], decoded["id"]);
    assert_eq!(
        refreshed["proofs"].as_array().unwrap(),
        &decoded["proofs"].as_array().unwrap()[2..]
    );
    let observed: (String, i32, i32, i32) = sqlx::query_as(
        "SELECT state, spent_count, pending_count, unspent_count FROM personal_delivery_observation WHERE operation = $1",
    ).bind(operation).fetch_one(&pool).await.unwrap();
    assert_eq!(observed, ("partially_spent".into(), 1, 1, 2));
    let archived: i64 =
        sqlx::query_scalar("SELECT count(*) FROM personal_delivery_history WHERE operation = $1")
            .bind(operation)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(archived, 1);

    sqlx::query(
        "UPDATE personal_delivery_observation SET next_observation_at = clock_timestamp() WHERE operation = $1",
    ).bind(operation).execute(&pool).await.unwrap();
    let inbox_socket = socket.with_extension("inbox.sock");
    let _inbox_cleanup = RemoveSocket(inbox_socket.clone());
    let listener = tokio::net::UnixListener::bind(&inbox_socket).unwrap();
    let inbox = Inbox::router_with_retarget(
        pool.clone(),
        "https://addresses.example.com/".parse().unwrap(),
        PublicationKey::new(PublicationKind::Delivery, &delivery_handoff).unwrap(),
        StatusFixture {
            result: snapshot.result.clone(),
        },
        vec!["wss://relay.example.com".parse().unwrap()],
    )
    .unwrap();
    let inbox_server = tokio::spawn(async move { axum::serve(listener, inbox).await.unwrap() });
    let inbox_edge = inbox::edge_router(&inbox_socket).unwrap();
    let signed_call = |user: Keypair,
                       action: &'static str,
                       body: serde_json::Value,
                       receiver: Option<Keypair>| {
        let edge = inbox_edge.clone();
        async move {
            let challenge = edge
                .clone()
                .oneshot(
                    Request::post("/api/v1/inbox/challenge")
                        .header("content-type", "application/json")
                        .body(Body::from(json!({"action": action}).to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let challenge: serde_json::Value =
                serde_json::from_slice(&to_bytes(challenge.into_body(), 4096).await.unwrap())
                    .unwrap();
            let url: Url = challenge["sign_url"].as_str().unwrap().parse().unwrap();
            let target = format!("{}?{}", url.path(), url.query().unwrap());
            let body = serde_json::to_vec(&body).unwrap();
            let signed = authorization(&user, &url, "POST", &body, now(), false);
            let request = || {
                let mut request = Request::post(&target)
                    .header("authorization", &signed)
                    .header("content-type", "application/json");
                if let Some(receiver) = receiver {
                    request = request.header(
                        "x-cas-transport-authorization",
                        authorization(&receiver, &url, "POST", &body, now(), false),
                    );
                }
                request.body(Body::from(body.clone())).unwrap()
            };
            let result = edge.clone().oneshot(request()).await.unwrap();
            assert_eq!(result.headers()["cache-control"], "no-store");
            assert_eq!(result.headers()["referrer-policy"], "no-referrer");
            let status = result.status();
            let result: serde_json::Value =
                serde_json::from_slice(&to_bytes(result.into_body(), 32_768).await.unwrap())
                    .unwrap();
            assert_eq!(
                edge.oneshot(request()).await.unwrap().status(),
                StatusCode::UNAUTHORIZED
            );
            (status, result)
        }
    };
    let (status, foreign) =
        signed_call(signer(30), "export", json!({"operation": operation}), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(foreign.get("token").is_none());

    sqlx::query("UPDATE account SET suspended_at = clock_timestamp() WHERE pubkey = $1")
        .bind(payee.to_byte_array().as_slice())
        .execute(&pool)
        .await
        .unwrap();
    let (status, list) = signed_call(signer(27), "list", json!({}), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["payments"].as_array().unwrap().len(), 1);
    assert_eq!(list["payments"][0]["proof_state"], "partially_spent");
    assert!(list["payments"][0].get("token").is_none());
    let (status, own) =
        signed_call(signer(27), "export", json!({"operation": operation}), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(own["sats"], 12);
    let token = own["token"]
        .as_str()
        .unwrap()
        .strip_prefix("cashuA")
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE
            .decode(token)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(json["token"][0]["proofs"], refreshed["proofs"]);
    let (status, retry) =
        signed_call(signer(27), "retry", json!({"operation": operation}), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(retry["refresh_scheduled"], true);
    let (_, limited) =
        signed_call(signer(27), "retry", json!({"operation": operation}), None).await;
    assert_eq!(limited["refresh_scheduled"], false);

    let receiver = signer(31);
    let receiving_wallet =
        nostr::prelude::Keys::parse(&hex::encode(receiver.to_secret_bytes())).unwrap();
    let replacement_request = |spending_key: &str| {
        use nostr::nips::nip19::{Nip19Profile, ToBech32};
        let profile = Nip19Profile::new(
            receiving_wallet.public_key(),
            ["wss://relay.example.com".parse().unwrap()],
        )
        .to_bech32()
        .unwrap();
        let request = json!({"i":"new-request-id", "u":"sat", "m":["https://mint.example.com/"],
            "t":[{"t":"nostr","a":profile,"g":[["n","17"]]}],"nut10":{"k":"P2PK","d":spending_key}});
        let mut encoded = Vec::new();
        ciborium::ser::into_writer(&request, &mut encoded).unwrap();
        format!(
            "creqA{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(encoded)
        )
    };
    let original_lock: serde_json::Value =
        serde_json::from_str(decoded["proofs"][0]["secret"].as_str().unwrap()).unwrap();
    let spending_key = original_lock[1]["data"].as_str().unwrap();
    let new_target =
        json!({"operation":operation,"wallet_request":replacement_request(spending_key)});
    for (owner, transport, body, expected) in [
        (
            signer(27),
            None,
            new_target.clone(),
            StatusCode::UNAUTHORIZED,
        ),
        (
            signer(27),
            Some(signer(30)),
            new_target.clone(),
            StatusCode::UNAUTHORIZED,
        ),
        (
            signer(30),
            Some(receiver),
            new_target.clone(),
            StatusCode::NOT_FOUND,
        ),
        (
            signer(27),
            Some(receiver),
            json!({"operation":operation,"wallet_request":replacement_request(&signer(32).public_key().to_string())}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        assert_eq!(
            signed_call(owner, "retarget", body, transport).await.0,
            expected
        );
    }
    assert_eq!(
        signed_call(signer(27), "retarget", new_target.clone(), Some(receiver))
            .await
            .1["refresh_scheduled"],
        false
    );
    sqlx::query("UPDATE personal_delivery_observation SET last_user_refresh_at=clock_timestamp()-interval '11 minutes',
        check_token=$2, check_until=clock_timestamp()+interval '45 seconds' WHERE operation=$1")
        .bind(operation).bind(Uuid::new_v4()).execute(&pool).await.unwrap();
    sqlx::query("UPDATE personal_payment_job SET finished_at=NULL, lease_token=$2, lease_until=clock_timestamp()+interval '45 seconds'
        WHERE operation=$1 AND kind='private_delivery'")
        .bind(operation).bind(Uuid::new_v4()).execute(&pool).await.unwrap();
    assert_eq!(
        signed_call(signer(27), "retarget", new_target.clone(), Some(receiver))
            .await
            .1["refresh_scheduled"],
        false
    );
    sqlx::query("UPDATE personal_payment_job SET finished_at=clock_timestamp(), lease_token=NULL, lease_until=NULL
        WHERE operation=$1 AND kind='private_delivery'")
        .bind(operation).execute(&pool).await.unwrap();
    assert_eq!(
        signed_call(signer(27), "retarget", new_target, Some(receiver))
            .await
            .1["refresh_scheduled"],
        true
    );
    assert!(!delivery.run_one().await.unwrap());
    assert!(delivery.observe_one(&snapshot).await.unwrap());
    assert!(delivery.run_one().await.unwrap());
    let retargeted = delivered.inbox(receiving_wallet.public_key());
    assert_eq!(retargeted.len(), 1);
    assert!(nostr::nips::nip59::extract_rumor(&wallet_transport, &retargeted[0]).is_err());
    let updated = nostr::nips::nip59::extract_rumor(&receiving_wallet, &retargeted[0]).unwrap();
    let updated: serde_json::Value = serde_json::from_str(&updated.rumor.content).unwrap();
    assert_eq!(updated, refreshed);
    inbox_server.abort();

    let spent = StatusFixture {
        result: Some(vec![SpendState::Spent; 4]),
    };
    sqlx::query("UPDATE personal_delivery_observation SET next_observation_at=clock_timestamp() WHERE operation=$1")
        .bind(operation).execute(&pool).await.unwrap();
    assert!(delivery.observe_one(&spent).await.unwrap());
    assert!(!delivery.observe_one(&spent).await.unwrap());
    assert!(!delivery.run_one().await.unwrap());
    server.abort();

    let restore_db =
        if let Some(fixture) = &physical {
            pool.close().await;
            fixture.step("restore").await;
            let restored = fixture.connect("isolated/sock", 55432).await;
            let enrollment: (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM wallet_route), (SELECT count(*) FROM personal_payment)",
        ).fetch_one(&restored).await.unwrap();
            assert_eq!(enrollment, (1, 0));
            restored
        } else {
            // Keep the usual integration suite independent of native replication utilities.
            restore_enrollment_fixture(&pool).await
        };
    let restored_store = || {
        PaymentStore::new(
            restore_db.clone(),
            Arc::new(service(restore_db.clone())),
            "claimant-journal".into(),
            &[23; 32],
        )
        .unwrap()
        .with_publication(
            PublicationKey::new(PublicationKind::Delivery, &delivery_handoff).unwrap(),
            Some((
                PublicationKey::new(PublicationKind::Receipt, &receipt_handoff).unwrap(),
                receipt_key,
            )),
        )
        .unwrap()
    };
    let path = directory.0.join(format!("{operation}.json"));
    let read_record = || recovery::read_exported_record(&path).unwrap();
    let policy = || MintInvoicePolicy {
        signer: invoice_key,
        currency: Currency::Bitcoin,
        now: time + 3_600,
        max_lifetime: 90,
    };
    let mut tampered = read_record();
    tampered.ciphertext[0] ^= 1;
    assert_eq!(
        recover_record(&restored_store(), &mint, tampered, policy()).await,
        Err(QuoteError::Payment(PaymentError::Durability))
    );
    assert_eq!(seen.lock().unwrap().lookup_attempts, 0);
    let original = seen.lock().unwrap().original_quote.clone().unwrap();
    seen.lock()
        .unwrap()
        .original_quote
        .as_mut()
        .unwrap()
        .commitment = "different".into();
    assert_eq!(
        recover_record(&restored_store(), &mint, read_record(), policy()).await,
        Err(QuoteError::Provider(ProviderError::Malformed))
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM personal_payment")
            .fetch_one(&restore_db)
            .await
            .unwrap(),
        0
    );
    seen.lock().unwrap().original_quote = Some(original);
    recover_record(&restored_store(), &mint, read_record(), policy())
        .await
        .unwrap();
    recover_record(&restored_store(), &mint, read_record(), policy())
        .await
        .unwrap();
    assert_eq!(seen.lock().unwrap().lookup_attempts, 3);
    let restored_claimant = QuoteService::new(
        restored_store(),
        mint,
        Journal {
            permit: Arc::new(AtomicBool::new(false)),
            endpoint: axum::Router::new(),
            token: String::new(),
        },
        Currency::Bitcoin,
        invoice_key,
        90,
    );
    seen.lock().unwrap().withhold_promises = true;
    assert_eq!(
        restored_claimant.issue_one().await,
        Err(QuoteError::Payment(PaymentError::Durability))
    );
    assert_eq!(seen.lock().unwrap().issuance_attempts, 1);
    seen.lock().unwrap().withhold_promises = false;
    sqlx::query(
        "UPDATE personal_payment_job SET next_attempt_at = clock_timestamp() WHERE kind = 'issue'",
    )
    .execute(&restore_db)
    .await
    .unwrap();
    assert!(restored_claimant.issue_one().await.unwrap());
    assert!(!restored_claimant.issue_one().await.unwrap());
    assert_eq!(seen.lock().unwrap().issuance_attempts, 1);
    assert_eq!(seen.lock().unwrap().quote_attempts, 2);
    let restored_relay = Relay::default();
    let restored_delivery = Publisher::new(
        restore_db.clone(),
        "addresses.example.com".into(),
        PublicationKey::new(PublicationKind::Delivery, &delivery_handoff).unwrap(),
        delivery_signer,
        vec!["wss://relay.example.com".parse().unwrap()],
        restored_relay.clone(),
    )
    .unwrap();
    assert!(!restored_delivery.run_one().await.unwrap());
    assert!(
        restored_delivery
            .observe_one(&StatusFixture { result: None })
            .await
            .is_err()
    );
    assert!(!restored_delivery.run_one().await.unwrap());
    sqlx::query("UPDATE personal_delivery_observation SET next_observation_at = clock_timestamp()")
        .execute(&restore_db)
        .await
        .unwrap();
    assert!(restored_delivery.observe_one(&snapshot).await.unwrap());
    assert!(restored_delivery.run_one().await.unwrap());
    let recovered_event = restored_relay.attempts()[0].clone();
    let recovered_message =
        nostr::nips::nip59::extract_rumor(&wallet_transport, &recovered_event).unwrap();
    let recovered_payload: serde_json::Value =
        serde_json::from_str(&recovered_message.rumor.content).unwrap();
    assert_eq!(recovered_payload["id"], decoded["id"]);
    assert_eq!(recovered_payload["proofs"], refreshed["proofs"]);
    let restored_receipt_relay = Relay::default();
    let restored_receipts = Publisher::new(
        restore_db.clone(),
        "addresses.example.com".into(),
        PublicationKey::new(PublicationKind::Receipt, &receipt_handoff).unwrap(),
        receipt_signer,
        vec!["wss://relay.example.com".parse().unwrap()],
        restored_receipt_relay.clone(),
    )
    .unwrap();
    assert!(restored_receipts.run_one().await.unwrap());
    assert_eq!(restored_receipt_relay.attempts()[0].id, receipt.id);
    let totals: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM personal_payment WHERE paid_at IS NOT NULL),
                (SELECT count(*) FROM personal_issuance),
                (SELECT count(*) FROM personal_payment_job WHERE kind='issue' AND finished_at IS NULL)",
    ).fetch_one(&restore_db).await.unwrap();
    assert_eq!(totals, (1, 1, 0));
    restore_db.close().await;
    if physical.is_some() {
        println!(
            "Physical recovery reconciled one paid operation, reproduced its original proofs and zap receipt, and made no replacement issuance."
        );
    }
}

async fn restore_enrollment_fixture(pool: &PgPool) -> PgPool {
    const SCHEMA: &str = "stale_cas_backup";
    sqlx::query("CREATE SCHEMA stale_cas_backup")
        .execute(pool)
        .await
        .unwrap();
    let restored = PgPool::connect_with(
        pool.connect_options()
            .as_ref()
            .clone()
            .options([("search_path", SCHEMA)]),
    )
    .await
    .unwrap();
    sqlx::migrate!().run(&restored).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO account SELECT * FROM public.account;
         INSERT INTO address SELECT * FROM public.address;
         INSERT INTO wallet_route SELECT * FROM public.wallet_route",
    )
    .execute(&restored)
    .await
    .unwrap();
    restored
}

#[sqlx::test]
async fn merchant_checkout_keeps_extended_terms_and_names_separate(pool: PgPool) {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use bitcoin::{
        hashes::{Hash, sha256},
        secp256k1 as btc_secp,
    };
    use cashu_address_server::{
        membership::{
            self, Catalog, FinalPayment, MemberError, MemberService, Merchant, MerchantCheckout,
            MerchantStatus, MerchantTerms, Rail, StartOrder,
        },
        quote::ProviderError,
    };
    use lightning_invoice::{Currency, InvoiceBuilder, PaymentSecret};
    use secp256k1::PublicKey;
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tower::ServiceExt;
    use uuid::Uuid;

    #[derive(Clone)]
    struct Provider {
        key: btc_secp::SecretKey,
        status: Arc<Mutex<HashMap<Uuid, MerchantStatus>>>,
    }

    impl Merchant for Provider {
        async fn checkout(&self, input: &MerchantTerms) -> Result<MerchantCheckout, ProviderError> {
            let reference = sha256::Hash::hash(input.operation.as_bytes());
            let created = now();
            let pay = match input.rail {
                Rail::Lightning => InvoiceBuilder::new(Currency::Bitcoin)
                    .description_hash(sha256::Hash::hash(input.invoice_description().as_bytes()))
                    .payment_hash(reference)
                    .payment_secret(PaymentSecret([2; 32]))
                    .duration_since_epoch(Duration::from_secs(created))
                    .expiry_time(Duration::from_secs(input.expires_unix as u64 - created))
                    .min_final_cltv_expiry_delta(18)
                    .amount_milli_satoshis(input.amount_sat as u64 * 1000)
                    .build_signed(|message| {
                        btc_secp::Secp256k1::new().sign_ecdsa_recoverable(message, &self.key)
                    })
                    .unwrap()
                    .to_string(),
                Rail::Cashu => format!("https://checkout.example.com/checkout/{}", input.operation),
            };
            let mut status = self.status.lock().unwrap();
            assert!(!status.contains_key(&input.operation));
            status.insert(
                input.operation,
                MerchantStatus {
                    operation: input.operation,
                    rail: input.rail,
                    amount_sat: input.amount_sat,
                    checkout_ref: reference.to_string(),
                    final_payment: None,
                },
            );
            Ok(MerchantCheckout {
                operation: input.operation,
                rail: input.rail,
                amount_sat: input.amount_sat,
                checkout_ref: reference.to_string(),
                payload: pay,
            })
        }

        async fn status(&self, operation: Uuid) -> Result<MerchantStatus, ProviderError> {
            let status = self.status.lock().unwrap();
            let row = status.get(&operation).unwrap();
            let evidence = match &row.final_payment {
                Some(FinalPayment::LightningSettled {
                    payment_hash,
                    paid_unix,
                }) => Some(FinalPayment::LightningSettled {
                    payment_hash: payment_hash.clone(),
                    paid_unix: *paid_unix,
                }),
                Some(FinalPayment::CashuRedeemed {
                    redemption_id,
                    paid_unix,
                }) => Some(FinalPayment::CashuRedeemed {
                    redemption_id: redemption_id.clone(),
                    paid_unix: *paid_unix,
                }),
                None => None,
            };
            Ok(MerchantStatus {
                operation,
                rail: row.rail,
                amount_sat: row.amount_sat,
                checkout_ref: row.checkout_ref.clone(),
                final_payment: evidence,
            })
        }
    }

    let packaged_roles = roles::apply_role_grants(&pool);
    let merchant_db = roles::role_pool(&pool, "cas_member").await;
    let web_db = roles::role_pool(&pool, "cas_web").await;
    if packaged_roles {
        roles::assert_denied(&merchant_db, "SELECT invoice FROM personal_payment").await;
        roles::assert_denied(
            &merchant_db,
            "SELECT encrypted_proofs FROM personal_issuance",
        )
        .await;
    }
    let account = signer(31);
    let other = signer(32);
    let mut free = String::new();
    for user in [account, other] {
        let enrollment = service(web_db.clone());
        let sign_url = enrollment.start_challenge().await.unwrap();
        let body = form(0, true);
        let auth = authorization(&user, &sign_url, "POST", &body, now(), false);
        let addr = enrollment
            .apply_route(&challenge(&sign_url), &auth, &body, now())
            .await
            .unwrap();
        if user == account {
            free = addr.name;
        }
    }

    let provider = Provider {
        key: btc_secp::SecretKey::from_slice(&[34; 32]).unwrap(),
        status: Arc::new(Mutex::new(HashMap::new())),
    };
    let owner = account.x_only_public_key().0.to_byte_array();
    let invoice_key = PublicKey::from_slice(
        &provider
            .key
            .public_key(&btc_secp::Secp256k1::new())
            .serialize(),
    )
    .unwrap();
    let build = |admission_enabled| {
        Arc::new(
            MemberService::new(
                merchant_db.clone(),
                "https://addresses.example.com/".parse().unwrap(),
                provider.clone(),
                Catalog {
                    admission_enabled,
                    amount_sat: 1_000,
                    term_seconds: 86_400,
                    grace_seconds: 3600,
                    alias_limit: 2,
                    checkout_seconds: 900,
                },
                "https://checkout.example.com/".parse().unwrap(),
                invoice_key,
                Currency::Bitcoin,
            )
            .unwrap()
            .with_creator(Catalog {
                admission_enabled,
                amount_sat: 5_000,
                term_seconds: 86_400,
                grace_seconds: 3_600,
                alias_limit: 1,
                checkout_seconds: 900,
            })
            .unwrap()
            .with_organization(Catalog {
                admission_enabled,
                amount_sat: 15_000,
                term_seconds: 86_400,
                grace_seconds: 3_600,
                alias_limit: 3,
                checkout_seconds: 900,
            })
            .unwrap(),
        )
    };
    let app = build(true);
    sqlx::query(
        "INSERT INTO public_profile (owner, domain, visible, publish_nip05, display_name, about, website)
         VALUES ($1,'addresses.example.com',false,true,'','','')",
    ).bind(owner.as_slice()).execute(&pool).await.unwrap();
    let profiles = cashu_address_server::profile::router(
        web_db,
        "https://addresses.example.com/".parse().unwrap(),
        Default::default(),
    )
    .unwrap();
    let alias_lookup = || {
        let profiles = profiles.clone();
        async move {
            let response = profiles
                .oneshot(
                    Request::get("/.well-known/nostr.json?name=member-name")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let data: serde_json::Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap())
                    .unwrap();
            data["names"]["member-name"].clone()
        }
    };
    assert!(matches!(
        build(false)
            .start(
                owner,
                StartOrder {
                    operation: Uuid::new_v4(),
                    rail: Rail::Lightning,
                    plan: Default::default(),
                    alias: None,
                },
                now()
            )
            .await,
        Err(MemberError::Merchant)
    ));
    let router = membership::http::router(app.clone());
    let signed_call = |user: Keypair, action: &'static str, value: serde_json::Value| {
        let router = router.clone();
        async move {
            let request = Request::post("/api/v1/membership/challenge")
                .header("content-type", "application/json")
                .body(Body::from(json!({"action": action}).to_string()))
                .unwrap();
            let reply = router.clone().oneshot(request).await.unwrap();
            assert_eq!(reply.status(), StatusCode::OK);
            let reply: serde_json::Value =
                serde_json::from_slice(&to_bytes(reply.into_body(), 2048).await.unwrap()).unwrap();
            let url: Url = reply["sign_url"].as_str().unwrap().parse().unwrap();
            let target = format!("{}?{}", url.path(), url.query().unwrap());
            let bytes = value.to_string();
            let auth = authorization(&user, &url, "POST", bytes.as_bytes(), now(), false);
            let request = || {
                Request::post(&target)
                    .header("authorization", &auth)
                    .body(Body::from(bytes.clone()))
                    .unwrap()
            };
            let response = router.clone().oneshot(request()).await.unwrap();
            assert_eq!(response.headers()["cache-control"], "no-store");
            assert_eq!(
                router.oneshot(request()).await.unwrap().status(),
                StatusCode::UNAUTHORIZED
            );
            let status = response.status();
            let body = serde_json::from_slice::<serde_json::Value>(
                &to_bytes(response.into_body(), 16384).await.unwrap(),
            )
            .unwrap();
            (status, body)
        }
    };

    let order = Uuid::new_v4();
    let request = json!({"operation":order,"rail":"lightning","alias":"member-name"});
    let (status, lightning) = signed_call(account, "open", request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{lightning}");
    assert_eq!(lightning["amount_sat"], 1000);
    assert!(lightning["checkout"].as_str().unwrap().starts_with("lnbc"));
    let (_, same) = signed_call(account, "open", request).await;
    assert_eq!(same, lightning);
    let (status, _) = signed_call(
        other,
        "open",
        json!({
            "operation":Uuid::new_v4(),"rail":"cashu","alias":"member-name"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = signed_call(other, "status", json!({"operation":order})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let payable = |name: &'static str| {
        let db = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM payable_address WHERE name=$1)",
            )
            .bind(name)
            .fetch_one(&db)
            .await
            .unwrap()
        }
    };
    assert!(!payable("member-name").await);
    assert!(alias_lookup().await.is_null());
    assert!(app.poll_one(now()).await.unwrap());
    let (_, before) = signed_call(account, "entitlement", json!({})).await;
    assert!(before["member"].is_null());
    let due = |id| {
        let db = pool.clone();
        async move {
            sqlx::query("UPDATE membership_order SET next_check_at=statement_timestamp() WHERE operation=$1")
            .bind(id).execute(&db).await.unwrap();
        }
    };
    let set_payment = |id, evidence| {
        provider
            .status
            .lock()
            .unwrap()
            .get_mut(&id)
            .unwrap()
            .final_payment = Some(evidence);
    };
    set_payment(
        order,
        FinalPayment::LightningSettled {
            payment_hash: sha256::Hash::hash(order.as_bytes()).to_string(),
            paid_unix: now() as i64,
        },
    );
    due(order).await;
    assert!(build(false).poll_one(now()).await.unwrap());
    assert!(payable("member-name").await);
    assert_eq!(alias_lookup().await, hex::encode(owner));
    let (_, active) = signed_call(account, "entitlement", json!({})).await;
    assert_eq!(active["member"]["state"], "active");
    assert_eq!(active["aliases"], json!(["member-name"]));
    let credited = active["member"]["active_until_unix"].as_i64().unwrap();
    due(order).await;
    assert!(!app.poll_one(now()).await.unwrap());

    let renewal = Uuid::new_v4();
    let (status, cashu) = signed_call(
        account,
        "open",
        json!({
            "operation":renewal,"rail":"cashu","alias":null
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cashu}");
    assert_eq!(
        cashu["checkout"],
        format!("https://checkout.example.com/checkout/{renewal}")
    );
    set_payment(
        renewal,
        FinalPayment::LightningSettled {
            payment_hash: sha256::Hash::hash(renewal.as_bytes()).to_string(),
            paid_unix: now() as i64,
        },
    );
    assert_eq!(app.poll_one(now()).await, Err(MemberError::Merchant));
    assert!(
        serde_json::to_value(app.status(&owner, renewal).await.unwrap()).unwrap()["settled_unix"]
            .is_null()
    );
    sqlx::query("UPDATE membership_order SET expires_unix = extract(epoch FROM clock_timestamp()-interval '1 minute')::bigint WHERE operation=$1")
        .bind(renewal).execute(&pool).await.unwrap();
    set_payment(
        renewal,
        FinalPayment::CashuRedeemed {
            redemption_id: "d6".repeat(32),
            paid_unix: now() as i64,
        },
    );
    due(renewal).await;
    assert!(app.poll_one(now()).await.unwrap());
    let (_, extended) = signed_call(account, "entitlement", json!({})).await;
    assert_eq!(extended["member"]["active_until_unix"], credited + 86_400);
    let duplicate = Uuid::new_v4();
    assert_eq!(
        signed_call(
            account,
            "open",
            json!({
                "operation":duplicate,"rail":"cashu","alias":null
            })
        )
        .await
        .0,
        StatusCode::OK
    );
    set_payment(
        duplicate,
        FinalPayment::CashuRedeemed {
            redemption_id: "d6".repeat(32),
            paid_unix: now() as i64,
        },
    );
    assert_eq!(app.poll_one(now()).await, Err(MemberError::Conflict));
    let (_, same) = signed_call(account, "entitlement", json!({})).await;
    assert_eq!(same["member"], extended["member"]);

    assert_eq!(
        signed_call(account, "alias", json!({"alias":"member-second"}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        signed_call(account, "alias", json!({"alias":"member-third"}))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        signed_call(account, "alias", json!({"alias":"npub1reserved"}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    sqlx::query("UPDATE membership_term SET active_until = clock_timestamp()-interval '2 hours'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(payable("member-name").await);
    sqlx::query("UPDATE membership_term SET grace_until = clock_timestamp()-interval '1 hour'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(!payable("member-name").await);
    assert!(alias_lookup().await.is_null());
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM payable_address WHERE name=$1)")
            .bind(free)
            .fetch_one(&pool)
            .await
            .unwrap()
    );
    assert_eq!(
        signed_call(
            other,
            "open",
            json!({
                "operation":Uuid::new_v4(),"rail":"cashu","alias":"member-name"
            })
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM personal_payment")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    let reinstatement = Uuid::new_v4();
    assert_eq!(
        signed_call(
            account,
            "open",
            json!({
                "operation":reinstatement,"rail":"lightning","alias":"member-name"
            })
        )
        .await
        .0,
        StatusCode::OK
    );
    set_payment(
        reinstatement,
        FinalPayment::LightningSettled {
            payment_hash: sha256::Hash::hash(reinstatement.as_bytes()).to_string(),
            paid_unix: now() as i64,
        },
    );
    assert!(app.poll_one(now()).await.unwrap());
    assert!(payable("member-name").await);

    let (_, member_before) = signed_call(account, "entitlement", json!({})).await;
    assert_eq!(member_before["creator"]["notices"], json!([]));
    let upgrade = Uuid::new_v4();
    let (state, creator) = signed_call(
        account,
        "open",
        json!({
            "operation":upgrade, "plan":"creator", "rail":"lightning"
        }),
    )
    .await;
    assert_eq!(state, StatusCode::OK, "{creator}");
    assert_eq!(creator["amount_sat"], 5_000);
    assert_eq!(creator["plan"], "creator");
    set_payment(
        upgrade,
        FinalPayment::LightningSettled {
            payment_hash: sha256::Hash::hash(upgrade.as_bytes()).to_string(),
            paid_unix: now() as i64,
        },
    );
    assert!(app.poll_one(now()).await.unwrap());
    let (_, upgraded) = signed_call(account, "entitlement", json!({})).await;
    assert_eq!(upgraded["member"], member_before["member"]);
    assert_eq!(upgraded["creator"]["creator_alias_limit"], 1);
    assert_eq!(
        signed_call(account, "campaign", json!({"alias":"creator-drive"}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        signed_call(account, "campaign", json!({"alias":"creator-second"}))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        signed_call(other, "campaign", json!({"alias":"creator-other"}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        signed_call(account, "report", json!({"days":7})).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        signed_call(
            account,
            "preferences",
            json!({
                "creator_reports":true, "renewal_reminders":true
            })
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, opted_in) = signed_call(account, "entitlement", json!({})).await;
    assert_eq!(opted_in["creator"]["notices"].as_array().unwrap().len(), 2);
    assert_eq!(opted_in["creator"]["campaigns"], json!(["creator-drive"]));
    assert!(payable("creator-drive").await);

    let campaign_payment = Uuid::new_v4();
    let entries = [
        (campaign_payment, "creator-drive", 45_000, true),
        (Uuid::new_v4(), "creator-drive", 100_000, false),
        (Uuid::new_v4(), "member-name", 900_000, true),
    ];
    for (operation, alias, msat, paid) in entries {
        sqlx::query(
            "INSERT INTO personal_payment (operation,domain,name,owner,route_version,mint,amount_msat,keyset_id,redemption_fee,
                 description_hash,journal_key_id,journal_nonce,encrypted_capsule,journal_digest,
                 journal_confirmed_at,quote_id,invoice,payment_hash,invoice_expires_at,paid_at)
             VALUES ($1,'addresses.example.com',$2,$3,1,'https://mint.example.com', $4,'0011223344556677',1,
                 decode(repeat('ff',32),'hex'),'fixture',decode(repeat('ee',12),'hex'),
                 decode(repeat('00',32),'hex'),decode(repeat('11',32),'hex'),
                 statement_timestamp(),$1::uuid::text,'fixture-invoice',$5,9999999999,
                 CASE WHEN $6 THEN statement_timestamp() END)",
        ).bind(operation).bind(alias).bind(owner.as_slice()).bind(msat as i64)
          .bind(sha256::Hash::hash(operation.as_bytes()).to_byte_array().as_slice()).bind(paid)
          .execute(&pool).await.unwrap();
    }
    sqlx::query(
        "INSERT INTO personal_issuance (operation,key_id,nonce,encrypted_proofs)
         VALUES ($1,'fixture',decode(repeat('ee',12),'hex'),decode(repeat('ff',32),'hex'))",
    )
    .bind(campaign_payment)
    .execute(&pool)
    .await
    .unwrap();

    let (code, report) = signed_call(account, "report", json!({"days":7})).await;
    assert_eq!(code, StatusCode::OK, "{report}");
    let rows = report["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["campaign"], "creator-drive");
    assert_eq!(rows[0]["paid_count"], 1);
    assert_eq!(rows[0]["received_sats"], 45);
    assert_eq!(rows[0]["issued_sats"], 44);
    assert_eq!(
        signed_call(other, "report", json!({"days":7})).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        signed_call(account, "report", json!({"days":32})).await.0,
        StatusCode::BAD_REQUEST
    );
    let (_, export) = signed_call(account, "report_csv", json!({"days":7})).await;
    assert!(export["csv"].as_str().unwrap().ends_with(",1,45,1,44\r\n"));

    let (code, overlay) = signed_call(
        account,
        "overlay_create",
        json!({
            "campaign":"creator-drive", "goal_sats":200, "hours":24
        }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{overlay}");
    let bearer = format!("Bearer {}", overlay["token"].as_str().unwrap());
    let read_overlay = |path: &'static str| {
        let router = router.clone();
        let bearer = bearer.clone();
        async move {
            router
                .oneshot(
                    Request::get(path)
                        .header("authorization", bearer)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
        }
    };
    let response = read_overlay("/api/v1/membership/overlay").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let view: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
    assert_eq!(view, json!({"goal_sats":200,"received_sats":45}));
    assert_eq!(
        read_overlay("/api/v1/membership/overlay?token=invalid")
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        signed_call(other, "overlay_revoke", json!({"id":overlay["id"]}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        signed_call(account, "overlay_revoke", json!({"id":overlay["id"]}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        read_overlay("/api/v1/membership/overlay").await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        signed_call(
            account,
            "preferences",
            json!({
                "creator_reports":false, "renewal_reminders":false
            })
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, after_optout) = signed_call(account, "entitlement", json!({})).await;
    assert_eq!(after_optout["creator"]["notices"], json!([]));
    assert_eq!(
        signed_call(account, "report", json!({"days":7})).await.0,
        StatusCode::NOT_FOUND
    );
    sqlx::query(
        "UPDATE membership_term SET active_until = now()-interval '2 hours',
        grace_until = now()-interval '1 hour' WHERE plan='creator'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(!payable("creator-drive").await);
    assert!(payable("member-name").await);

    let enterprise = Uuid::new_v4();
    let (code, order) = signed_call(
        account,
        "open",
        json!({
            "operation": enterprise, "plan": "organization", "rail": "cashu"
        }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{order}");
    assert_eq!(order["plan"], "organization");
    assert_eq!(order["amount_sat"], 15_000);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM organization_subscription")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    set_payment(
        enterprise,
        FinalPayment::CashuRedeemed {
            redemption_id: "cc".repeat(32),
            paid_unix: now() as i64,
        },
    );
    assert!(app.poll_one(now()).await.unwrap());
    assert!(!app.poll_one(now()).await.unwrap());
    let limit: i32 =
        sqlx::query_scalar("SELECT domain_limit FROM organization_subscription WHERE owner=$1")
            .bind(owner.as_slice())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(limit, 3);
}

#[sqlx::test]
async fn organization_dns_and_recipients_bound_custom_domain_payments(pool: PgPool) {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use cashu_address_server::{
        issuance::Keyset,
        organization::{self, DomainDns, Organization, OrganizationError, automation::Automation},
        payment::{PaymentError, PaymentIntent, PaymentStore},
    };
    use std::{
        collections::{BTreeMap, HashMap},
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
    };
    use tower::ServiceExt;
    use uuid::Uuid;

    #[derive(Clone, Default)]
    struct Dns {
        records: Arc<Mutex<HashMap<String, Vec<Vec<u8>>>>>,
        outage: Arc<AtomicBool>,
    }

    impl DomainDns for Dns {
        async fn txt(&self, name: &str) -> Result<Vec<Vec<u8>>, OrganizationError> {
            if self.outage.load(Ordering::SeqCst) {
                return Err(OrganizationError::Resolver);
            }
            Ok(self
                .records
                .lock()
                .unwrap()
                .get(name)
                .cloned()
                .unwrap_or_default())
        }
    }

    const DOMAIN: &str = "campaign.example.net";
    let packaged_roles = roles::apply_role_grants(&pool);
    let web_db = roles::role_pool(&pool, "cas_web").await;
    let organization_db = roles::role_pool(&pool, "cas_organization").await;
    let automation_db = roles::role_pool(&pool, "cas_organization_automation").await;
    let claimant_db = roles::role_pool(&pool, "cas_claimant").await;
    if packaged_roles {
        roles::assert_denied(
            &organization_db,
            "SELECT encrypted_request FROM wallet_route",
        )
        .await;
        roles::assert_denied(&automation_db, "SELECT invoice FROM personal_payment").await;
        roles::assert_denied(
            &automation_db,
            "UPDATE organization_settlement_event SET amount_sat = 0",
        )
        .await;
    }
    let owner = signer(41);
    let admin = signer(42);
    let recipient = signer(43);
    let second = signer(44);
    let hostname = |key: Keypair| key.x_only_public_key().0.to_string();
    for account in [owner, admin, recipient, second] {
        let e = service(web_db.clone());
        let url = e.start_challenge().await.unwrap();
        let body = form(0, false);
        let signed = authorization(&account, &url, "POST", &body, now(), false);
        e.apply_route(&challenge(&url), &signed, &body, now())
            .await
            .unwrap();
    }
    let dns = Dns::default();
    let org = Arc::new(
        Organization::new(
            organization_db,
            "https://addresses.example.com/".parse().unwrap(),
            dns.clone(),
        )
        .unwrap(),
    );
    let router = organization::http::router(org.clone());
    let call = |key: Keypair, action: &'static str, value: serde_json::Value| {
        let router = router.clone();
        async move {
            let challenge = Request::post("/api/v1/organization/challenge")
                .header("content-type", "application/json")
                .body(Body::from(json!({"action": action}).to_string()))
                .unwrap();
            let response = router.clone().oneshot(challenge).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let response: serde_json::Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 2048).await.unwrap())
                    .unwrap();
            let target: Url = response["sign_url"].as_str().unwrap().parse().unwrap();
            let path = format!("{}?{}", target.path(), target.query().unwrap());
            let raw = value.to_string();
            let auth = authorization(&key, &target, "POST", raw.as_bytes(), now(), false);
            let make = || {
                Request::post(&path)
                    .header("authorization", &auth)
                    .body(Body::from(raw.clone()))
                    .unwrap()
            };
            let response = router.clone().oneshot(make()).await.unwrap();
            assert_eq!(response.headers()["cache-control"], "no-store");
            assert_eq!(
                router.oneshot(make()).await.unwrap().status(),
                StatusCode::UNAUTHORIZED
            );
            let status = response.status();
            let body = serde_json::from_slice::<serde_json::Value>(
                &to_bytes(response.into_body(), 4096).await.unwrap(),
            )
            .unwrap();
            (status, body)
        }
    };

    assert_eq!(
        call(owner, "begin", json!({"domain": DOMAIN})).await.0,
        StatusCode::FORBIDDEN
    );
    sqlx::query(
        "INSERT INTO membership_term (owner,domain,plan,active_until,grace_until,alias_limit)
         VALUES ($1,'addresses.example.com','organization',now()+interval '1 day',now()+interval '2 days',1)",
    ).bind(owner.x_only_public_key().0.to_byte_array().as_slice()).execute(&pool).await.unwrap();
    let (code, dns_proof) = call(owner, "begin", json!({"domain": DOMAIN})).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(dns_proof["name"], "_cas.campaign.example.net.");
    let (code, _) = call(owner, "verify", json!({"domain": DOMAIN})).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert!(org.manifest().await.unwrap().is_empty());
    let (code, _) = call(owner, "begin", json!({"domain": "127.0.0.1"})).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    dns.records.lock().unwrap().insert(
        dns_proof["name"].as_str().unwrap().into(),
        vec![dns_proof["value"].as_str().unwrap().as_bytes().to_vec()],
    );
    assert_eq!(
        call(owner, "verify", json!({"domain": DOMAIN})).await.0,
        StatusCode::OK
    );
    assert_eq!(org.manifest().await.unwrap().len(), 1);
    const SECOND_DOMAIN: &str = "second.example.net";
    let (code, extra_proof) = call(owner, "begin", json!({"domain":SECOND_DOMAIN})).await;
    assert_eq!(code, StatusCode::OK);
    dns.records.lock().unwrap().insert(
        extra_proof["name"].as_str().unwrap().into(),
        vec![extra_proof["value"].as_str().unwrap().as_bytes().to_vec()],
    );
    assert_eq!(
        call(owner, "verify", json!({"domain":SECOND_DOMAIN}))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(second, "begin", json!({"domain": DOMAIN})).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            admin,
            "invite",
            json!({
                "domain":DOMAIN, "name":"alice", "recipient":hostname(recipient)
            })
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            owner,
            "admin",
            json!({
                "domain":DOMAIN, "identity":hostname(admin), "enabled":true
            })
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            admin,
            "admin",
            json!({
                "domain":DOMAIN, "identity":hostname(second), "enabled":true
            })
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(admin, "begin", json!({"domain":DOMAIN})).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            admin,
            "invite",
            json!({
                "domain":DOMAIN, "name":"alice", "recipient":hostname(recipient)
            })
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            admin,
            "invite",
            json!({
                "domain":DOMAIN, "name":"bob", "recipient":hostname(second)
            })
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(admin, "accept", json!({"domain":DOMAIN,"name":"alice"}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (_, invites) = call(recipient, "invitations", json!({})).await;
    assert_eq!(invites["invitations"][0]["name"], "alice");
    assert_eq!(
        call(recipient, "accept", json!({"domain":DOMAIN,"name":"alice"}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        call(second, "accept", json!({"domain":DOMAIN,"name":"bob"}))
            .await
            .0,
        StatusCode::OK
    );

    let custom = |db| {
        Arc::new(
            Enrollment::new(
                db,
                format!("https://{DOMAIN}/").parse().unwrap(),
                "https://mint.example.com/".parse().unwrap(),
                vec!["wss://relay.example.com".parse().unwrap()],
                "fixture-organization".into(),
                &[17; 32],
            )
            .unwrap()
            .for_organization(),
        )
    };
    let custom_web = custom(web_db);
    for (actor, expected) in [
        (admin, None),
        (recipient, Some("alice")),
        (second, Some("bob")),
    ] {
        let target = custom_web.start_challenge().await.unwrap();
        let body = form(0, false);
        let signed = authorization(&actor, &target, "POST", &body, now(), false);
        let result = custom_web
            .apply_route(&challenge(&target), &signed, &body, now())
            .await;
        match expected {
            Some(name) => {
                let result = result.unwrap();
                assert_eq!(result.name, name);
                assert_eq!(result.domain, DOMAIN);
            }
            None => assert!(matches!(result, Err(EnrollmentError::AddressUnavailable))),
        }
    }

    let store = PaymentStore::new(
        claimant_db.clone(),
        custom(claimant_db),
        "organization-fixture".into(),
        &[19; 32],
    )
    .unwrap();
    assert_eq!(
        store.recipient("alice").await.unwrap(),
        recipient.x_only_public_key().0
    );
    assert_eq!(
        store.recipient("bob").await.unwrap(),
        second.x_only_public_key().0
    );
    let denomination = SecretKey::from_secret_bytes([20; 32]).unwrap().public_key();
    let keys = Keyset {
        id: "009aa77b12345678".into(),
        denominations: BTreeMap::from([(1, denomination)]),
        input_fee_ppk: 0,
    };
    let operation = Uuid::new_v4();
    store
        .prepare(
            PaymentIntent {
                operation,
                name: "alice",
                amount_msat: 1000,
                exact_description: "organization fixture",
                verified_zap: None,
            },
            &keys,
        )
        .await
        .unwrap();
    let late = Uuid::new_v4();
    let other_operation = Uuid::new_v4();
    for (op, name) in [(late, "alice"), (other_operation, "bob")] {
        store
            .prepare(
                PaymentIntent {
                    operation: op,
                    name,
                    amount_msat: 1000,
                    exact_description: "organization fixture",
                    verified_zap: None,
                },
                &keys,
            )
            .await
            .unwrap();
    }
    for op in [operation, late, other_operation] {
        sqlx::query(
            "UPDATE personal_payment SET journal_confirmed_at=statement_timestamp(),
                quote_id='cas-' || operation::text,invoice='synthetic',payment_hash=sha256(uuid_send(operation)),
                invoice_expires_at=9999999999 WHERE operation=$1",
        ).bind(op).execute(&pool).await.unwrap();
    }

    let domain_scope = json!({"domain":DOMAIN,"scope":"domain_status","hours":24});
    let alice_scope = json!({"domain":DOMAIN,"scope":"settlements","alias":"alice","hours":24});
    assert_eq!(
        call(admin, "token_create", domain_scope.clone()).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(owner, "token_create", alice_scope.clone()).await.0,
        StatusCode::NOT_FOUND
    );
    let (status, domain_key) = call(owner, "token_create", domain_scope.clone()).await;
    assert_eq!(status, StatusCode::OK, "{domain_key}");
    let (status, alice_key) = call(recipient, "token_create", alice_scope.clone()).await;
    assert_eq!(status, StatusCode::OK, "{alice_key}");
    let (status, amount_key) = call(
        recipient,
        "token_create",
        json!({
            "domain":DOMAIN,"scope":"settlements","alias":"alice","hours":24,"share_amount":true,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{amount_key}");
    let (status, listed) = call(recipient, "tokens", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed["tokens"].as_array().unwrap().len(), 2);
    assert!(listed["tokens"][0].get("token").is_none());
    let automation = organization::automation::router(Arc::new(
        Automation::new(
            automation_db,
            &"https://addresses.example.com/".parse().unwrap(),
        )
        .unwrap(),
    ));
    let read = |key: serde_json::Value, path: &'static str| {
        let automation = automation.clone();
        async move {
            let request = Request::get(path)
                .header(
                    "authorization",
                    format!("Bearer {}", key["token"].as_str().unwrap()),
                )
                .body(Body::empty())
                .unwrap();
            let response = automation.oneshot(request).await.unwrap();
            assert_eq!(response.headers()["cache-control"], "no-store");
            let status = response.status();
            let body = serde_json::from_slice::<serde_json::Value>(
                &to_bytes(response.into_body(), 8192).await.unwrap(),
            )
            .unwrap();
            (status, body)
        }
    };
    const FEED: &str = "/api/v1/organization/automation/settlements";
    const HEALTH: &str = "/api/v1/organization/automation/domain";
    assert_eq!(
        read(domain_key.clone(), FEED).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        read(alice_key.clone(), HEALTH).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        read(
            alice_key.clone(),
            "/api/v1/organization/automation/settlements?token=bad"
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    for op in [operation, other_operation] {
        let hash: Vec<u8> =
            sqlx::query_scalar("SELECT payment_hash FROM personal_payment WHERE operation=$1")
                .bind(op)
                .fetch_one(&pool)
                .await
                .unwrap();
        for _ in 0..2 {
            store
                .record_paid(
                    op,
                    &format!("cas-{op}"),
                    hash.as_slice().try_into().unwrap(),
                )
                .await
                .unwrap();
        }
    }
    let (status, first) = read(alice_key.clone(), FEED).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["next_after"], 1);
    assert_eq!(first["events"].as_array().unwrap().len(), 1);
    assert!(first["events"][0].get("amount_sat").is_none());
    assert!(
        first["events"][0]["id"]
            .as_str()
            .is_some_and(|value| value.len() == 64)
    );
    assert!(!first.to_string().contains(&operation.to_string()));
    let (_, detailed) = read(amount_key.clone(), FEED).await;
    assert_eq!(detailed["events"][0]["amount_sat"], 1);
    assert_eq!(detailed["events"][0]["id"], first["events"][0]["id"]);
    let due = || async {
        sqlx::query("UPDATE organization_domain SET next_check_at=clock_timestamp()")
            .execute(&pool)
            .await
            .unwrap();
    };
    let verified_until = || async {
        sqlx::query_scalar::<_, i64>("SELECT floor(extract(epoch FROM verified_until))::bigint FROM organization_domain WHERE domain=$1")
            .bind(DOMAIN).fetch_one(&pool).await.unwrap()
    };
    let lease = verified_until().await;
    dns.outage.store(true, Ordering::SeqCst);
    due().await;
    assert!(org.recheck_one().await.unwrap());
    assert_eq!(verified_until().await, lease);
    dns.outage.store(false, Ordering::SeqCst);
    dns.records.lock().unwrap().clear();
    due().await;
    assert!(org.recheck_one().await.unwrap());
    assert!(org.manifest().await.unwrap().is_empty());
    assert_eq!(
        store.recipient("alice").await,
        Err(PaymentError::Unavailable)
    );
    assert_eq!(store.recipient("bob").await, Err(PaymentError::Unavailable));
    let (_, health) = read(domain_key.clone(), HEALTH).await;
    assert_eq!(health["routable"], false);
    sqlx::query("UPDATE personal_payment SET paid_at=clock_timestamp()-interval '1 hour' WHERE operation=$1")
        .bind(late).execute(&pool).await.unwrap();
    let (status, page) = read(
        alice_key.clone(),
        "/api/v1/organization/automation/settlements?after=1",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["next_after"], 2);
    assert_eq!(page["events"].as_array().unwrap().len(), 1);
    assert!(
        page["events"][0]["settled_unix"].as_i64().unwrap()
            < first["events"][0]["settled_unix"].as_i64().unwrap()
    );
    assert_eq!(
        call(admin, "token_revoke", json!({"id": amount_key["id"]}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(recipient, "token_revoke", json!({"id": amount_key["id"]}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        read(amount_key.clone(), FEED).await.0,
        StatusCode::NOT_FOUND
    );

    let (_, replacement) = call(owner, "begin", json!({"domain": DOMAIN})).await;
    assert_ne!(replacement["value"], dns_proof["value"]);
    dns.records.lock().unwrap().insert(
        replacement["name"].as_str().unwrap().into(),
        vec![replacement["value"].as_str().unwrap().as_bytes().to_vec()],
    );
    assert_eq!(
        call(owner, "verify", json!({"domain":DOMAIN})).await.0,
        StatusCode::OK
    );
    assert_eq!(
        store.recipient("bob").await.unwrap(),
        second.x_only_public_key().0
    );
    sqlx::query(
        "UPDATE membership_term SET active_until=now()-interval '1 hour' WHERE plan='organization'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        read(domain_key.clone(), HEALTH).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        store.recipient("bob").await.unwrap(),
        second.x_only_public_key().0
    );
    assert_eq!(
        call(
            admin,
            "invite",
            json!({
                "domain":DOMAIN, "name":"new", "recipient":hostname(second)
            })
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE membership_term SET grace_until=now()-interval '30 minutes' WHERE plan='organization'")
        .execute(&pool).await.unwrap();
    assert!(org.manifest().await.unwrap().is_empty());
    assert_eq!(store.recipient("bob").await, Err(PaymentError::Unavailable));
    assert_eq!(
        call(admin, "revoke", json!({"domain":DOMAIN,"name":"alice"}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        store.recipient("alice").await,
        Err(PaymentError::Unavailable)
    );
    sqlx::query(
        "UPDATE membership_term SET active_until=now()+interval '1 day',
            grace_until=now()+interval '2 days' WHERE plan='organization'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        store.recipient("bob").await.unwrap(),
        second.x_only_public_key().0
    );
    assert_eq!(
        store.recipient("alice").await,
        Err(PaymentError::Unavailable)
    );
    assert_eq!(
        call(
            admin,
            "invite",
            json!({
                "domain":DOMAIN, "name":"alice", "recipient":hostname(second)
            })
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let retained: (Vec<u8>, i64) =
        sqlx::query_as("SELECT owner,route_version FROM personal_payment WHERE operation=$1")
            .bind(operation)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        retained,
        (recipient.x_only_public_key().0.to_byte_array().to_vec(), 1)
    );
    let audit: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM organization_audit WHERE domain=$1 ORDER BY recorded_at",
    )
    .bind(DOMAIN)
    .fetch_all(&pool)
    .await
    .unwrap();
    for action in [
        "proof_verified",
        "admin_granted",
        "recipient_accepted",
        "proof_lost",
        "recipient_revoked",
    ] {
        assert!(audit.iter().any(|entry| entry == action));
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn direct_cashu_signed_consent_is_scoped_revocable_and_versioned(pool: PgPool) {
    use roles::{apply_role_grants, assert_denied, role_pool};
    use std::sync::Arc;

    use axum::{
        Router,
        body::{Body, to_bytes},
        http::{Request, StatusCode, header},
        response::Response,
    };
    use tower::ServiceExt;

    const WALLET: &str = "https://wallet.lightning-goats.com";
    const RESOLVE: &str = "/api/v1/direct-cashu/fixture-free";
    const CHALLENGE: &str = "/api/v1/account/direct-cashu/challenge";

    async fn signed(
        router: &Router,
        key: &Keypair,
        alias: &str,
        version: i64,
        enabled: bool,
    ) -> (String, String, Vec<u8>) {
        let response = router
            .clone()
            .oneshot(Request::post(CHALLENGE).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let reply: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
        let url: Url = reply["sign_url"].as_str().unwrap().parse().unwrap();
        assert_eq!(
            url.origin().ascii_serialization(),
            "https://lightning-goats.com"
        );
        assert_eq!(url.path(), "/api/v1/account/direct-cashu");
        let body = serde_json::to_vec(
            &json!({"alias": alias, "route_version": version, "enabled": enabled}),
        )
        .unwrap();
        let auth = authorization(key, &url, "POST", &body, now(), false);
        (
            format!("{}?{}", url.path(), url.query().unwrap()),
            auth,
            body,
        )
    }

    async fn submit(router: &Router, signed: &(String, String, Vec<u8>)) -> StatusCode {
        router
            .clone()
            .oneshot(
                Request::post(signed.0.as_str())
                    .header(header::ORIGIN, WALLET)
                    .header(header::AUTHORIZATION, signed.1.as_str())
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(signed.2.clone()))
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    }

    async fn lookup(router: &Router, path: &str, origin: &str) -> Response {
        router
            .clone()
            .oneshot(
                Request::get(path)
                    .header(header::ORIGIN, origin)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    let scoped_roles = apply_role_grants(&pool);
    let owner = signer(31);
    let other = signer(32);
    let owner_hex = owner.x_only_public_key().0.to_string();
    let web = role_pool(&pool, "cas_web").await;
    if scoped_roles {
        assert_denied(&web, "SELECT encrypted_request FROM wallet_route").await;
        assert_denied(
            &role_pool(&pool, "cas_inbox").await,
            "SELECT encrypted_request FROM direct_cashu_route",
        )
        .await;
    }
    let enrollment = Arc::new(
        Enrollment::new(
            web,
            "https://lightning-goats.com".parse().unwrap(),
            "https://mint.example.com".parse().unwrap(),
            vec!["wss://relay.example.com".parse().unwrap()],
            "fixture-key".into(),
            &[42; 32],
        )
        .unwrap()
        .with_fixed_free(&owner_hex, "fixture-free".into())
        .unwrap(),
    );
    // A legacy publication flag cannot grant direct-Cashu resolver consent.
    let write_route = |version| {
        let enrollment = enrollment.clone();
        let owner = &owner;
        async move {
            let target = enrollment.start_challenge().await.unwrap();
            let body = form(version, true);
            let time = now();
            enrollment
                .apply_route(
                    &challenge(&target),
                    &authorization(owner, &target, "POST", &body, time, false),
                    &body,
                    time,
                )
                .await
                .unwrap();
        }
    };
    write_route(0).await;
    let router = cashu_address_server::web::direct_cashu_router(enrollment.clone()).unwrap();
    let disabled = cashu_address_server::web::router(None);
    assert_eq!(
        lookup(&disabled, RESOLVE, WALLET).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        lookup(&router, RESOLVE, WALLET).await.status(),
        StatusCode::NOT_FOUND
    );

    let wrong_owner = signed(&router, &other, "fixture-free", 1, true).await;
    assert_eq!(
        submit(&router, &wrong_owner).await,
        StatusCode::UNAUTHORIZED
    );
    let wrong_alias = signed(&router, &owner, "other-free", 1, true).await;
    assert_eq!(submit(&router, &wrong_alias).await, StatusCode::CONFLICT);
    let opted_in = signed(&router, &owner, "fixture-free", 1, true).await;
    let mut tampered = opted_in.clone();
    tampered.2.push(b' ');
    assert_eq!(submit(&router, &tampered).await, StatusCode::UNAUTHORIZED);
    assert_eq!(submit(&router, &opted_in).await, StatusCode::NO_CONTENT);
    assert_eq!(submit(&router, &opted_in).await, StatusCode::UNAUTHORIZED);

    let response = lookup(&router, RESOLVE, WALLET).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        WALLET
    );
    assert!(
        !response
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
    );
    let reply: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 10_240).await.unwrap()).unwrap();
    let locked = cashu_address_server::request::LockedRequest::parse(
        LOCKED,
        &"https://mint.example.com".parse().unwrap(),
        &["wss://relay.example.com".parse().unwrap()],
    )
    .unwrap();
    assert_eq!(
        reply,
        json!({
            "address": "fixture-free@lightning-goats.com",
            "direct_request": locked.direct_request(),
        })
    );
    let foreign = lookup(&router, RESOLVE, "https://cashu.lightning-goats.com").await;
    assert_ne!(
        foreign.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN),
        Some(&header::HeaderValue::from_static(
            "https://cashu.lightning-goats.com"
        )),
    );
    for path in [
        "/api/v1/direct-cashu/other-free",
        "/api/v1/direct-cashu/%66ixture-free",
        "/api/v1/direct-cashu/fixture-free?x=1",
        "/api/v1/address/fixture-free",
        "/@fixture-free",
        "/.well-known/nostr.json",
    ] {
        assert_eq!(
            lookup(&router, path, WALLET).await.status(),
            StatusCode::NOT_FOUND
        );
    }

    let revoked = signed(&router, &owner, "fixture-free", 1, false).await;
    assert_eq!(submit(&router, &revoked).await, StatusCode::NO_CONTENT);
    assert_eq!(
        lookup(&router, RESOLVE, WALLET).await.status(),
        StatusCode::NOT_FOUND
    );
    let opted_in = signed(&router, &owner, "fixture-free", 1, true).await;
    assert_eq!(submit(&router, &opted_in).await, StatusCode::NO_CONTENT);

    let stale = signed(&router, &owner, "fixture-free", 1, true).await;
    write_route(1).await;
    assert_eq!(
        lookup(&router, RESOLVE, WALLET).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(submit(&router, &stale).await, StatusCode::CONFLICT);
    let renewed = signed(&router, &owner, "fixture-free", 2, true).await;
    assert_eq!(submit(&router, &renewed).await, StatusCode::NO_CONTENT);
    assert_eq!(
        lookup(&router, RESOLVE, WALLET).await.status(),
        StatusCode::OK
    );

    sqlx::query("UPDATE address SET active = false WHERE name = 'fixture-free'")
        .execute(&pool)
        .await
        .unwrap();
    let inactive = lookup(&router, RESOLVE, WALLET).await;
    assert_eq!(inactive.status(), StatusCode::NOT_FOUND);
    assert_eq!(inactive.headers()[header::CACHE_CONTROL], "no-store");
    assert!(
        to_bytes(inactive.into_body(), 1024)
            .await
            .unwrap()
            .is_empty()
    );
    // Opt-in is per owner and per route. The original single-owner
    // process cannot serve the new alias, even after guest enrollment.
    use cashu_address_server::guest::Guest;
    const SECOND: &str = "/api/v1/direct-cashu/second";
    let since = now() as i64 - 1;
    let guest = Guest::new(
        owner.x_only_public_key().0,
        "fixture-free".into(),
        other.x_only_public_key().0,
        "second".into(),
        since,
    )
    .unwrap();
    let pair = Arc::new(
        Enrollment::new(
            role_pool(&pool, "cas_web").await,
            "https://lightning-goats.com".parse().unwrap(),
            "https://mint.example.com".parse().unwrap(),
            vec!["wss://relay.example.com".parse().unwrap()],
            "fixture-key".into(),
            &[42; 32],
        )
        .unwrap()
        .with_fixed_free(&owner_hex, "fixture-free".into())
        .unwrap()
        .with_guest(guest)
        .unwrap(),
    );
    let both = cashu_address_server::web::direct_cashu_router(pair.clone()).unwrap();
    let bind_guest = |version, request: String| {
        let pair = pair.clone();
        let key = &other;
        async move {
            let target = pair.start_challenge().await.unwrap();
            let body = serde_json::to_vec(&json!({
                "wallet_request":request, "expected_version":version,
                "expected_address":"second@lightning-goats.com", "disclose_direct_request":false,
            }))
            .unwrap();
            let time = now();
            pair.apply_route(
                &challenge(&target),
                &authorization(key, &target, "POST", &body, time, false),
                &body,
                time,
            )
            .await
            .unwrap();
        }
    };
    bind_guest(0, LOCKED.into()).await;
    let wrong = signed(&both, &owner, "second", 1, true).await;
    assert_eq!(submit(&both, &wrong).await, StatusCode::CONFLICT);
    let duplicate = signed(&both, &other, "second", 1, true).await;
    assert_eq!(submit(&both, &duplicate).await, StatusCode::NO_CONTENT);
    assert_eq!(
        lookup(&both, SECOND, WALLET).await.status(),
        StatusCode::NOT_FOUND
    );
    sqlx::query("UPDATE address SET active=true WHERE name='fixture-free'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        lookup(&both, SECOND, WALLET).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        lookup(&both, RESOLVE, WALLET).await.status(),
        StatusCode::OK
    );
    let relay = b"wss://relay.example.com";
    let mut profile = vec![0, 32];
    profile.extend(signer(33).x_only_public_key().0.to_byte_array());
    profile.extend([1, relay.len() as u8]);
    profile.extend(relay);
    let nprofile =
        bech32::encode::<bech32::Bech32>(bech32::Hrp::parse("nprofile").unwrap(), &profile)
            .unwrap();
    let mut bytes = Vec::new();
    ciborium::into_writer(
        &json!({"i":"second-fixture","u":"sat",
        "nut10":{"k":"P2PK","d":signer(34).public_key().to_string()},
        "t":[{"t":"nostr","a":nprofile,"g":[["n","17"]]}]}),
        &mut bytes,
    )
    .unwrap();
    let request = format!(
        "creqA{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    );
    bind_guest(1, request).await;
    assert_eq!(
        lookup(&both, SECOND, WALLET).await.status(),
        StatusCode::NOT_FOUND
    );
    let fresh = signed(&both, &other, "second", 2, true).await;
    assert_eq!(submit(&both, &fresh).await, StatusCode::NO_CONTENT);
    assert_eq!(lookup(&both, SECOND, WALLET).await.status(), StatusCode::OK);
    assert_eq!(
        lookup(&router, SECOND, WALLET).await.status(),
        StatusCode::NOT_FOUND
    );
    let revoke = signed(&both, &other, "second", 2, false).await;
    assert_eq!(submit(&both, &revoke).await, StatusCode::NO_CONTENT);
    assert_eq!(
        lookup(&both, SECOND, WALLET).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        lookup(&both, RESOLVE, WALLET).await.status(),
        StatusCode::OK
    );
}
