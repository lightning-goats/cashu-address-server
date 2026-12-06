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
    let store = PaymentStore::new(
        pool.clone(),
        enrollment.clone(),
        "fixture-journal".into(),
        &[17; 32],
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

    let operation = left.operation();
    let (first_result, second_result) = tokio::join!(
        store.record_paid(operation, &quote, hash.to_byte_array()),
        store.record_paid(operation, &quote, hash.to_byte_array()),
    );
    first_result.unwrap();
    second_result.unwrap();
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
        SecretKey::from_byte_array([25; 32]).unwrap(),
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
    use cashu_address_server::issuance::{BlindDleq, BlindSignature};
    use secp256k1::{PublicKey, Scalar};

    let mint_pub = mint.public_key(SECP256K1);
    plan.outputs()
        .map(|output| {
            let blinded: PublicKey = output.blinded.parse().unwrap();
            let signed = blinded.mul_tweak(SECP256K1, &Scalar::from(mint)).unwrap();
            let nonce = loop {
                if let Ok(nonce) = SecretKey::from_byte_array(rand::random()) {
                    break nonce;
                }
            };
            let r1 = nonce.public_key(SECP256K1);
            let r2 = blinded.mul_tweak(SECP256K1, &Scalar::from(nonce)).unwrap();
            let mut challenge = Sha256::new();
            for point in [r1, r2, mint_pub, signed] {
                challenge.update(hex::encode(point.serialize_uncompressed()).as_bytes());
            }
            let e = SecretKey::from_byte_array(challenge.finalize().into()).unwrap();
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
