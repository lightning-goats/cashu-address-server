use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use base64::{Engine, engine::general_purpose::STANDARD};
use cashu_address_server::{
    inbox::{self, AutomaticInbox, Inbox},
    proof_state::{ObservingError, ProofStatus, SpendState},
    publication::{PublicationKey, PublicationKind},
    wallet_browser::WalletBrowser,
};
use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Tag};
use reqwest::{Client, StatusCode, header};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::net::UnixListener;
use url::Url;
use uuid::Uuid;

#[path = "support/roles.rs"]
mod roles;

const ORIGIN: &str = "https://addresses.example.com";
const WALLET: &str = "https://wallet.example.com";
const MINT: &str = "https://mint.example.com/";
const CHALLENGE: &str = "/api/v1/inbox/automatic/challenge";
const SESSION: &str = "/api/v1/inbox/automatic/session";
const POLL: &str = "/api/v1/inbox/automatic/poll";
const EXPORT: &str = "/api/v1/inbox/automatic/export";
const HANDOFF_KEY: [u8; 32] = [42; 32];
const CUTOFF: i64 = 1_800_000_000;

struct Status(Arc<AtomicBool>);

impl ProofStatus for Status {
    async fn states(
        &self,
        mint: &Url,
        ids: &[String],
    ) -> Result<BTreeMap<String, SpendState>, ObservingError> {
        assert_eq!(mint.as_str(), MINT);
        assert_eq!(ids.len(), 2);
        let spent = self.0.load(Ordering::Relaxed);
        Ok(BTreeMap::from([
            (
                ids[0].clone(),
                if spent {
                    SpendState::Spent
                } else {
                    SpendState::Unspent
                },
            ),
            (ids[1].clone(), SpendState::Pending),
        ]))
    }
}

async fn seed(pool: &PgPool, owner: &[u8], other: &[u8]) -> Vec<Uuid> {
    sqlx::query("INSERT INTO account (pubkey) VALUES ($1), ($2)")
        .bind(owner)
        .bind(other)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO address (domain, name, owner, kind) VALUES
           ('addresses.example.com', 'sat', $1, 'free'),
           ('addresses.example.com', 'another', $1, 'alias'),
           ('different.example.com', 'sat', $1, 'free'),
           ('addresses.example.com', 'different', $2, 'free')",
    )
    .bind(owner)
    .bind(other)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO wallet_route (owner, domain, version, key_id, nonce, encrypted_request)
         SELECT DISTINCT owner, domain, 1, 'fixture', decode(repeat('00', 12), 'hex'), decode(repeat('00', 17), 'hex')
         FROM address",
    ).execute(pool).await.unwrap();

    let eligible: Vec<_> = (1..=52).map(Uuid::from_u128).collect();
    for number in 1..=60 {
        let operation = Uuid::from_u128(number);
        let (domain, name, key) = match number {
            56 => ("addresses.example.com", "another", owner),
            57 => ("different.example.com", "sat", owner),
            58 => ("addresses.example.com", "different", other),
            _ => ("addresses.example.com", "sat", owner),
        };
        let admitted = match number {
            53 => None, // Historical and reconstructed rows have no stamp.
            54 => Some(CUTOFF - 1),
            _ => Some(CUTOFF),
        };
        sqlx::query(
            "INSERT INTO personal_payment (operation, domain, name, owner, route_version, mint,
                 amount_msat, keyset_id, redemption_fee, description_hash, zap_event, journal_key_id,
                 journal_nonce, encrypted_capsule, journal_digest, journal_confirmed_at, quote_id,
                 invoice, payment_hash, invoice_expires_at, paid_at, created_at, delivery_admitted_at)
             VALUES ($1, $2, $3, $4, 1, $5, 3000, '0000000000000000', 1,
                 decode(repeat('00', 32), 'hex'), $6, 'fixture', decode(repeat('00', 12), 'hex'),
                 decode(repeat('00', 17), 'hex'), decode(repeat('00', 32), 'hex'), clock_timestamp(),
                 $7, 'fixture-invoice', $8, 1800000010, CASE WHEN $9 THEN clock_timestamp() END,
                 to_timestamp($10::bigint), to_timestamp($11::bigint))",
        ).bind(operation).bind(domain).bind(name).bind(key).bind(MINT)
            .bind((number == 55).then_some([6_u8; 32]))
            .bind(number.to_string()).bind([number as u8; 32]).bind(number != 59)
            .bind(if number <= 52 { CUTOFF } else { CUTOFF + 1 }).bind(admitted)
            .execute(pool).await.unwrap();
        if number != 60 {
            sqlx::query(
                "INSERT INTO personal_issuance (operation, key_id, nonce, encrypted_proofs)
                 VALUES ($1,'fixture',decode(repeat('00',12),'hex'),decode(repeat('00',17),'hex'))",
            )
            .bind(operation)
            .execute(pool)
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO personal_payment_job (operation, kind) VALUES ($1, 'private_delivery')",
        )
        .bind(operation)
        .execute(pool)
        .await
        .unwrap();
        let proof = |amount, secret| {
            json!({
                "amount": amount, "id": "0000000000000000", "secret": secret, "C": "fixture",
                "dleq": {"e":"fixture","s":"fixture","r":"fixture"}
            })
        };
        let mut ciphertext = serde_json::to_vec(&json!({"Delivery":{
            "request":"fixture", "mint": MINT, "proofs": [proof(2, "first"), proof(1, "second")]
        }}))
        .unwrap();
        let nonce: [u8; 12] = rand::random();
        let mut aad = b"cas-publication-input-v1".to_vec();
        aad.extend(operation.as_bytes());
        aad.extend(b"private_delivery");
        LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &HANDOFF_KEY).unwrap())
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut ciphertext,
            )
            .unwrap();
        sqlx::query(
            "INSERT INTO personal_publication_input (operation, kind, nonce, ciphertext)
             VALUES ($1, 'private_delivery', $2, $3)",
        )
        .bind(operation)
        .bind(nonce)
        .bind(ciphertext)
        .execute(pool)
        .await
        .unwrap();
    }
    eligible
}

async fn challenge(client: &Client, path: &str, body: Value) -> Url {
    let response = client
        .post(format!("http://edge{path}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let url: Url = response.json::<Value>().await.unwrap()["sign_url"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(url.origin().ascii_serialization(), ORIGIN);
    url
}

fn authorized(client: &Client, owner: &Keys, url: &Url, body: &str) -> reqwest::RequestBuilder {
    let payload = hex::encode(Sha256::digest(body));
    let event = EventBuilder::new(Kind::HttpAuth, "")
        .tags([
            Tag::parse(["u", url.as_str()]).unwrap(),
            Tag::parse(["method", "POST"]).unwrap(),
            Tag::parse(["payload", &payload]).unwrap(),
        ])
        .finalize(owner)
        .unwrap();
    let mut request = url.clone();
    request.set_scheme("http").unwrap();
    request.set_host(Some("edge")).unwrap();
    client
        .post(request)
        .header(
            header::AUTHORIZATION,
            format!(
                "Nostr {}",
                STANDARD.encode(serde_json::to_vec(&event).unwrap())
            ),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.to_owned())
}

#[sqlx::test(migrations = "./migrations")]
async fn automatic_inbox_uses_fixed_scope_over_unix_sockets(pool: PgPool) {
    let grants_applied = roles::apply_role_grants(&pool);
    let inbox_db = roles::role_pool(&pool, "cas_inbox").await;
    if grants_applied {
        roles::assert_denied(
            &inbox_db,
            "SELECT zap_event, delivery_admitted_at FROM personal_payment",
        )
        .await;
        roles::assert_denied(
            &inbox_db,
            "UPDATE personal_payment SET delivery_admitted_at = NULL",
        )
        .await;
    }

    let owner = Keys::generate();
    let other = Keys::generate();
    let owner_key = owner.public_key().to_hex().parse().unwrap();
    let eligible = seed(
        &pool,
        &owner.public_key().to_bytes(),
        &other.public_key().to_bytes(),
    )
    .await;
    let spent = Arc::new(AtomicBool::new(false));
    let inbox = Inbox::router_with_automatic(
        inbox_db,
        ORIGIN.parse().unwrap(),
        PublicationKey::new(PublicationKind::Delivery, &HANDOFF_KEY).unwrap(),
        Status(spent.clone()),
        Vec::new(),
        Some(owner_key),
        Some(AutomaticInbox::new("sat".into(), CUTOFF).unwrap()),
    )
    .unwrap();
    // Keep paths short enough for AF_UNIX even when CARGO_TARGET_DIR is long.
    let dir = std::env::temp_dir().join(format!("cas-inbox-{}", Uuid::new_v4().simple()));
    std::fs::create_dir(&dir).unwrap();
    let dir = RemoveDir(dir);
    let inbox_sock = dir.0.join("inbox.sock");
    let edge_sock = dir.0.join("edge.sock");
    let listener = UnixListener::bind(&inbox_sock).unwrap();
    let inbox_task = tokio::spawn(async move { axum::serve(listener, inbox).await.unwrap() });
    let listener = UnixListener::bind(&edge_sock).unwrap();
    let browser = WalletBrowser::new(WALLET).unwrap();
    let edge = inbox::edge_router_with_automatic(&inbox_sock, Some(&browser), true).unwrap();
    let edge_task = tokio::spawn(async move { axum::serve(listener, edge).await.unwrap() });

    let off_sock = dir.0.join("off.sock");
    let listener = UnixListener::bind(&off_sock).unwrap();
    let off = inbox::edge_router_with_wallet(&inbox_sock, Some(&browser)).unwrap();
    let off_task = tokio::spawn(async move { axum::serve(listener, off).await.unwrap() });
    let off_client = cashu_address_server::http_client::builder()
        .unix_socket(off_sock)
        .build()
        .unwrap();
    assert_eq!(
        off_client
            .post(format!("http://edge{CHALLENGE}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    let client = cashu_address_server::http_client::builder()
        .no_proxy()
        .unix_socket(edge_sock)
        .build()
        .unwrap();
    let post = |path| client.post(format!("http://edge{path}"));

    let preflight = |origin| {
        client
            .request(reqwest::Method::OPTIONS, format!("http://edge{POLL}"))
            .header(header::ORIGIN, origin)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(
                header::ACCESS_CONTROL_REQUEST_HEADERS,
                "authorization,content-type",
            )
    };
    let response = preflight(WALLET).send().await.unwrap();
    assert_eq!(
        response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        WALLET
    );
    let response = preflight("https://wrong.example.com").send().await.unwrap();
    assert_ne!(
        response.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN),
        Some(&header::HeaderValue::from_static(
            "https://wrong.example.com"
        ))
    );

    let expired = challenge(&client, CHALLENGE, json!({})).await;
    sqlx::query(
        "UPDATE enrollment_challenge SET expires_at = clock_timestamp() - interval '1 second'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        authorized(&client, &owner, &expired, "{}")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let mut manual = challenge(&client, "/api/v1/inbox/challenge", json!({"action":"list"})).await;
    manual.set_path(SESSION);
    assert_eq!(
        authorized(&client, &owner, &manual, "{}")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let session = challenge(&client, CHALLENGE, json!({})).await;
    assert_eq!(session.path(), SESSION);
    assert_eq!(
        authorized(&client, &other, &session, "{}")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        authorized(&client, &owner, &session, "[]")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let response = authorized(&client, &owner, &session, "{}")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let grant: Value = response.json().await.unwrap();
    let token = grant["token"].as_str().unwrap();
    assert_eq!(token.len(), 43);
    assert_eq!(grant["expires_in"], 600);
    assert_eq!(
        authorized(&client, &owner, &session, "{}")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let request = |path| post(path).bearer_auth(token);
    assert_eq!(
        post(POLL).json(&json!({})).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post(POLL)
            .bearer_auth("a".repeat(43))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        request(POLL)
            .header(header::AUTHORIZATION, "Bearer duplicate")
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    for malformed in [
        "[]",
        "{",
        r#"{"before": "not-a-uuid"}"#,
        r#"{"owner": "other"}"#,
    ] {
        assert_eq!(
            request(POLL).body(malformed).send().await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        request(EXPORT)
            .json(&json!({"operation": "bad"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(EXPORT).body("{}").send().await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    let response = request(POLL).json(&json!({})).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let first: Value = response.json().await.unwrap();
    let expected: Vec<_> = eligible.iter().rev().copied().collect();
    assert_eq!(
        first,
        json!({"operations": expected[..50], "next_before":expected[49], "expires_in":600})
    );
    let next: Value = request(POLL)
        .json(&json!({"before": first["next_before"]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        next,
        json!({"operations": expected[50..], "next_before": null, "expires_in":600})
    );
    for number in 53..=61 {
        let operation = Uuid::from_u128(number);
        let denied = request(EXPORT)
            .json(&json!({"operation":operation}))
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status(), StatusCode::NOT_FOUND);
        assert!(denied.json::<Value>().await.unwrap().get("token").is_none());
        let denied = request(POLL)
            .json(&json!({"before":operation}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(
            denied,
            json!({"operations":[], "next_before":null, "expires_in":600})
        );
    }

    let operation = eligible[0];
    let exported = request(EXPORT)
        .json(&json!({"operation":operation}))
        .send()
        .await
        .unwrap();
    assert_eq!(exported.status(), StatusCode::OK);
    assert_eq!(exported.headers()[header::CACHE_CONTROL], "no-store");
    let exported: Value = exported.json().await.unwrap();
    assert_eq!(exported["sats"], 2);
    assert!(exported["token"].as_str().unwrap().starts_with("cashuA"));

    let manual = challenge(
        &client,
        "/api/v1/inbox/challenge",
        json!({"action":"export"}),
    )
    .await;
    let historic = json!({"operation":Uuid::from_u128(53)}).to_string();
    assert_eq!(
        authorized(&client, &owner, &manual, &historic)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    spent.store(true, Ordering::Relaxed);
    let denied = request(EXPORT)
        .json(&json!({"operation":operation}))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::CONFLICT);
    assert!(denied.json::<Value>().await.unwrap().get("token").is_none());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM personal_delivery_observation")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );

    off_task.abort();
    edge_task.abort();
    inbox_task.abort();
}

struct RemoveDir(std::path::PathBuf);

impl Drop for RemoveDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
