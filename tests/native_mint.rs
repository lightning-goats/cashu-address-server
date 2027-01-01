use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD},
};
use cashu_address_server::{
    enrollment::Enrollment,
    inbox::{self, Inbox},
    lnurl::{self, PayPolicy, PayRoutes, ZapPolicy},
    payment::{
        JournalRecord, MintInvoicePolicy, PaymentError, PaymentJobKind, PaymentStore, PollQueue,
    },
    profile::{self, LegacyDirectory},
    proof_state::{ObservingError, ProofStatus, SpendState},
    provider::PrivateHttp,
    publication::{PublicationKey, PublicationKind, Publisher},
    quote::{ProviderError, QuoteError, QuoteService, recover_record},
    recovery::{self, RecoveryReceiver},
    relay::RelaySink,
    request::LockedRequest,
    web,
};
use lightning_invoice::{Bolt11Invoice, Currency};
use nostr::prelude::{Event, EventBuilder, FinalizeEvent, Keys, Kind, Tag, nip59};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use secp256k1::{SecretKey, XOnlyPublicKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::net::UnixListener;
use url::Url;

#[path = "support/guest_recovery.rs"]
mod guest_recovery;
#[path = "support/roles.rs"]
mod roles;

use roles::{apply_role_grants, assert_denied, role_pool};

const ORIGIN: &str = "https://addresses.example.com/";
const MINT: &str = "https://mint.example.com/";
const RELAY: &str = "wss://relay.example.com";
const REPLACEMENT_RELAY: &str = "wss://replacement.example.com";
const PAID_ALIAS: &str = "fixture-member";
const MIN_MSAT: u64 = 2_000;
const MAX_MSAT: u64 = 50_000;
const ZAP_MSAT: u64 = 15_000;

fn revise_fixture_capsule(
    key: u8,
    aad: &[u8],
    nonce: &[u8],
    ciphertext: &[u8],
    edit: impl FnOnce(&mut Value),
) -> ([u8; 12], Vec<u8>) {
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &[key; 32]).unwrap());
    let mut input = ciphertext.to_vec();
    let mut value: Value = serde_json::from_slice(
        key.open_in_place(
            Nonce::assume_unique_for_key(nonce.try_into().unwrap()),
            Aad::from(aad),
            &mut input,
        )
        .unwrap(),
    )
    .unwrap();
    edit(&mut value);
    let mut updated = serde_json::to_vec(&value).unwrap();
    let nonce = rand::random();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(aad),
        &mut updated,
    )
    .unwrap();
    (nonce, updated)
}

async fn check_legacy_retirement(
    pool: &PgPool,
    audit: &PaymentStore,
    payment_hash: &str,
    rotated_key: XOnlyPublicKey,
) {
    #[derive(sqlx::FromRow)]
    struct LegacyRow {
        operation: uuid::Uuid,
        journal_key_id: String,
        journal_nonce: Vec<u8>,
        encrypted_capsule: Vec<u8>,
        handoff_nonce: Vec<u8>,
        handoff_ciphertext: Vec<u8>,
        settled_at: i64,
    }
    let row: LegacyRow = sqlx::query_as(
        "SELECT p.operation, p.journal_key_id, p.journal_nonce, p.encrypted_capsule,
                i.nonce AS handoff_nonce, i.ciphertext AS handoff_ciphertext,
                floor(extract(epoch FROM p.paid_at))::bigint AS settled_at
         FROM personal_payment p JOIN personal_publication_input i USING (operation)
         WHERE i.kind = 'zap_receipt' AND p.payment_hash = $1",
    )
    .bind(hex::decode(payment_hash).unwrap())
    .fetch_one(pool)
    .await
    .unwrap();
    let journal_aad = [
        b"cas-personal-payment-capsule-v1".as_slice(),
        row.operation.as_bytes(),
        row.journal_key_id.as_bytes(),
    ]
    .concat();
    let (nonce, ciphertext) = revise_fixture_capsule(
        23,
        &journal_aad,
        &row.journal_nonce,
        &row.encrypted_capsule,
        |capsule| {
            assert!(
                capsule
                    .as_object_mut()
                    .unwrap()
                    .remove("receipt_signer")
                    .is_some()
            );
        },
    );
    let record = JournalRecord {
        operation: row.operation,
        key_id: row.journal_key_id,
        nonce,
        ciphertext,
    };
    sqlx::query("UPDATE personal_payment SET journal_nonce=$2, encrypted_capsule=$3, journal_digest=$4 WHERE operation=$1")
        .bind(record.operation).bind(record.nonce.as_slice()).bind(&record.ciphertext)
        .bind(record.digest().as_slice()).execute(pool).await.unwrap();

    let handoff_aad = [
        b"cas-publication-input-v1".as_slice(),
        row.operation.as_bytes(),
        b"zap_receipt",
    ]
    .concat();
    let (wrong_nonce, mut wrong_ciphertext) = revise_fixture_capsule(
        41,
        &handoff_aad,
        &row.handoff_nonce,
        &row.handoff_ciphertext,
        |handoff| {
            handoff["Receipt"]["receipt_key"] = json!(rotated_key.to_string());
            handoff["Receipt"]["ts"] = json!(row.settled_at);
        },
    );
    let replace = |nonce: Vec<u8>, ciphertext: Vec<u8>| async move {
        sqlx::query(
            "UPDATE personal_publication_input SET nonce=$2, ciphertext=$3
                     WHERE operation=$1 AND kind='zap_receipt'",
        )
        .bind(row.operation)
        .bind(nonce)
        .bind(ciphertext)
        .execute(pool)
        .await
        .unwrap();
    };
    replace(wrong_nonce.to_vec(), wrong_ciphertext.clone()).await;
    let conflicting = audit.receipt_key_status(rotated_key).await.unwrap();
    assert_eq!(conflicting.conflicting_handoff, 1);
    assert!(!conflicting.safe_to_retire);

    wrong_ciphertext[0] ^= 1;
    replace(wrong_nonce.to_vec(), wrong_ciphertext).await;
    let unreadable = audit.receipt_key_status(rotated_key).await.unwrap();
    assert_eq!(unreadable.unreadable_handoff, 1);
    assert!(!unreadable.safe_to_retire);
    replace(row.handoff_nonce, row.handoff_ciphertext).await;
}

async fn restore_enrollment_snapshot(root: &Path, database: &str, pool: &PgPool) -> PgPool {
    enrollment_checkpoint(root, database, pool, "restored").await
}

async fn enrollment_checkpoint(root: &Path, database: &str, pool: &PgPool, name: &str) -> PgPool {
    assert!(matches!(name, "restored" | "bound"));
    let binaries = PathBuf::from(std::env::var_os("CAS_TEST_PG_BIN").unwrap());
    let snapshot = root.join(format!("before-payments-{name}.dump"));
    assert!(
        Command::new(binaries.join("pg_dump"))
            .args([
                "--format=custom",
                "--data-only",
                "--strict-names",
                "--dbname",
                database
            ])
            .args([
                "--table=public.account",
                "--table=public.address",
                "--table=public.wallet_route"
            ])
            .arg("--file")
            .arg(&snapshot)
            .status()
            .unwrap()
            .success()
    );
    sqlx::query(match name {
        "restored" => "CREATE DATABASE restored",
        "bound" => "CREATE DATABASE bound",
        _ => unreachable!(),
    })
    .execute(pool)
    .await
    .unwrap();
    let mut restored_url: Url = database.parse().unwrap();
    restored_url.set_path(&format!("/{name}"));
    let restored = PgPool::connect(restored_url.as_str()).await.unwrap();
    sqlx::migrate!().run(&restored).await.unwrap();
    assert!(
        Command::new(binaries.join("pg_restore"))
            .args(["--exit-on-error", "--dbname", restored_url.as_str()])
            .arg(snapshot)
            .status()
            .unwrap()
            .success()
    );
    restored
}

#[derive(Clone)]
struct FixtureProofStatus(reqwest::Client);

impl ProofStatus for FixtureProofStatus {
    async fn states(
        &self,
        mint: &Url,
        ids: &[String],
    ) -> Result<BTreeMap<String, SpendState>, ObservingError> {
        assert_eq!(mint.as_str(), MINT);
        let result = json_response(
            self.0
                .post("http://mint/v1/checkstate")
                .json(&json!({"Ys": ids})),
        )
        .await;
        Ok(result["states"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                let id = entry["Y"].as_str().unwrap().to_owned();
                let state = serde_json::from_value(entry["state"].clone()).unwrap();
                (id, state)
            })
            .collect())
    }
}

#[derive(Default, Clone)]
struct FixtureRelay {
    received: Arc<Mutex<Vec<Event>>>,
    drop_first_ack: bool,
}

impl RelaySink for FixtureRelay {
    async fn publish(&self, _relay: &Url, event: &Event) -> bool {
        event.verify().unwrap();
        let mut received = self.received.lock().unwrap();
        let acknowledge = !self.drop_first_ack || !received.is_empty();
        received.push(event.clone());
        acknowledge
    }
}

async fn json_response(request: reqwest::RequestBuilder) -> Value {
    let response = request.send().await.unwrap();
    let code = response.status();
    let path = response.url().path().to_owned();
    assert!(code.is_success(), "{code} from {path}");
    response
        .json::<Value>()
        .await
        .unwrap_or_else(|error| panic!("Expected JSON from {path}: {error}"))
}

async fn payment_invoice(
    mut request: reqwest::RequestBuilder,
    amount_msat: u64,
    zap: Option<&str>,
) -> (String, String) {
    request = request.query(&[("amount", amount_msat)]);
    if let Some(raw) = zap {
        request = request
            .query(&[("nostr", raw)])
            .header("Origin", "https://wallet.example.net");
    }
    let response = request.send().await.unwrap();
    assert!(response.status().is_success());
    if zap.is_some() {
        assert_eq!(
            response
                .headers()
                .get("access-control-allow-origin")
                .unwrap(),
            "*"
        );
        assert!(
            !response
                .headers()
                .contains_key("access-control-allow-credentials")
        );
    }
    let response: Value = response.json().await.unwrap();
    let invoice = response["pr"]
        .as_str()
        .unwrap_or_else(|| panic!("expected invoice for fixture recipient: {response}"))
        .to_owned();
    let parsed: Bolt11Invoice = invoice.parse().unwrap();
    assert_eq!(parsed.amount_milli_satoshis(), Some(amount_msat));
    if let Some(raw) = zap {
        assert_eq!(
            parsed.description().to_string(),
            hex::encode(Sha256::digest(raw.as_bytes()))
        );
    }
    (invoice, parsed.payment_hash().to_string())
}

fn event(keys: &Keys, kind: Kind, tags: &[&[&str]]) -> Event {
    EventBuilder::new(kind, "")
        .tags(
            tags.iter()
                .map(|tag| Tag::parse(tag.iter().copied()).unwrap()),
        )
        .finalize(keys)
        .unwrap()
}

async fn verify_browser_zap(root: &Path, callback: &str, request: &str, invoice: &str) {
    use axum::{
        Router,
        response::Html,
        routing::{get, post},
    };
    use tokio::sync::oneshot;

    let Some(chromium) = std::env::var_os("CAS_CHROMIUM").filter(|path| !path.is_empty()) else {
        return;
    };
    let mut callback: Url = callback.parse().unwrap();
    callback
        .query_pairs_mut()
        .append_pair("amount", "15000")
        .append_pair("nostr", request);
    let page = format!(
        r#"<!doctype html><body>
<script>
(async () => {{
    const endpoint = {};
    const expected = {};
    let result = "zap-fetch";
    try {{
        const reply = await fetch(endpoint, {{credentials: "omit"}});
        result = "zap-http-" + reply.status;
        if (reply.ok && (await reply.json()).pr === expected) {{
            const invalid = new URL(endpoint);
            invalid.searchParams.set("amount", "1");
            result = "rejection-fetch";
            const denied = await fetch(invalid, {{credentials: "omit"}});
            result = "rejection-http-" + denied.status;
            if (denied.status === 429 || (await denied.json()).status === "ERROR") {{
                result = "passed";
            }}
        }}
    }} finally {{
        await fetch("/result", {{method: "POST", body: result}});
    }}
}})();
</script>"#,
        json!(callback.as_str()),
        json!(invoice)
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (send, receive) = oneshot::channel();
    let results = Arc::new(Mutex::new(Some(send)));
    let site = Router::new()
        .route("/", get(move || async move { Html(page) }))
        .route(
            "/result",
            post(move |body: String| async move {
                if let Some(channel) = results.lock().unwrap().take() {
                    let _ = channel.send(body);
                }
            }),
        );
    let site = tokio::spawn(async move { axum::serve(listener, site).await.unwrap() });
    let mut browser = Command::new(chromium)
        .args([
            "--headless",
            "--no-sandbox",
            "--disable-gpu",
            "--no-proxy-server",
            "--host-resolver-rules=MAP addresses.example.com 127.0.0.1",
        ])
        .arg(format!(
            "--user-data-dir={}",
            root.join("chromium").display()
        ))
        .arg(format!("http://{address}/"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(12), receive).await;
    let _ = browser.kill();
    browser.wait().unwrap();
    site.abort();
    assert_eq!(
        result.unwrap().unwrap(),
        "passed",
        "cross-origin signed zap"
    );
    println!(
        "Chromium on a second origin read the exact signed-zap invoice and the public rejection through staged Nginx."
    );
}

async fn signed_post(
    client: &reqwest::Client,
    edge: &str,
    owner: &Keys,
    challenge: reqwest::RequestBuilder,
    body: String,
) -> Value {
    let response = signed_post_response(client, edge, owner, challenge, body, None).await;
    let status = response.status();
    let body = response.json::<Value>().await.unwrap();
    assert!(status.is_success(), "{status}: {body}");
    body
}

async fn signed_post_response(
    client: &reqwest::Client,
    edge: &str,
    owner: &Keys,
    challenge: reqwest::RequestBuilder,
    body: String,
    transport: Option<&Keys>,
) -> reqwest::Response {
    let challenge = json_response(challenge).await;
    let signed_url: Url = challenge["sign_url"].as_str().unwrap().parse().unwrap();
    assert_eq!(signed_url.host_str(), Some("addresses.example.com"));
    let digest = hex::encode(Sha256::digest(body.as_bytes()));
    let authorization = |keys| {
        let auth = event(
            keys,
            Kind::HttpAuth,
            &[
                &["u", signed_url.as_str()],
                &["method", "POST"],
                &["payload", &digest],
            ],
        );
        format!(
            "Nostr {}",
            STANDARD.encode(serde_json::to_vec(&auth).unwrap())
        )
    };
    let endpoint = format!(
        "{edge}{}?{}",
        signed_url.path(),
        signed_url.query().unwrap()
    );
    let mut request = client
        .post(endpoint)
        .header("Authorization", authorization(owner));
    if let Some(transport) = transport {
        request = request.header("x-cas-transport-authorization", authorization(transport));
    }
    request
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap()
}

fn wallet_request(transport: &Keys, spending: &SecretKey, request_id: &str) -> String {
    wallet_request_at(transport, spending, request_id, RELAY)
}

fn wallet_request_at(
    transport: &Keys,
    spending: &SecretKey,
    request_id: &str,
    relay: &str,
) -> String {
    let mut profile = vec![0, 32];
    profile.extend(hex::decode(transport.public_key().to_hex()).unwrap());
    profile.extend([1, u8::try_from(relay.len()).unwrap()]);
    profile.extend(relay.as_bytes());
    let profile =
        bech32::encode::<bech32::Bech32>(bech32::Hrp::parse("nprofile").unwrap(), &profile)
            .unwrap();
    let mut request = Vec::new();
    ciborium::into_writer(
        &json!({
            "i": request_id, "u": "sat",
            "nut10": {"k":"P2PK", "d":spending.public_key().to_string()},
            "t": [{"t":"nostr", "a":profile, "g":[["n","17"]]}],
        }),
        &mut request,
    )
    .unwrap();
    format!("creqA{}", URL_SAFE_NO_PAD.encode(request))
}

async fn set_wallet_route(
    client: &reqwest::Client,
    edge: &str,
    owner: &Keys,
    transport: &Keys,
    spending: &SecretKey,
    request_id: &str,
    expected_version: i64,
) -> String {
    let body = json!({
        "wallet_request":wallet_request(transport, spending, request_id),
        "expected_version":expected_version, "disclose_direct_request":false,
        "profile":{"visible":true,"publish_nip05":false,"display_name":"Fixture recipient","about":"","website":""},
    })
    .to_string();
    let response = signed_post(
        client,
        edge,
        owner,
        client.post(format!("{edge}/api/v1/account/challenge")),
        body,
    )
    .await;
    assert_eq!(response["route_version"], expected_version + 1);
    response["address"]
        .as_str()
        .and_then(|value| value.strip_suffix("@addresses.example.com"))
        .expect("signed enrollment returned a canonical address")
        .to_owned()
}

async fn list_payments(client: &reqwest::Client, edge: &str, owner: &Keys) -> Value {
    signed_post(
        client,
        edge,
        owner,
        client
            .post(format!("{edge}/api/v1/inbox/challenge"))
            .json(&json!({"action":"list"})),
        "{}".to_owned(),
    )
    .await
}

async fn export_payment(
    client: &reqwest::Client,
    edge: &str,
    owner: &Keys,
    operation: &Value,
) -> reqwest::Response {
    signed_post_response(
        client,
        edge,
        owner,
        client
            .post(format!("{edge}/api/v1/inbox/challenge"))
            .json(&json!({"action":"export"})),
        json!({"operation":operation}).to_string(),
        None,
    )
    .await
}

fn exported_proofs(response: &Value, expected_amount: u64) -> Vec<Value> {
    assert_eq!(response["sats"], expected_amount);
    let encoded = response["token"]
        .as_str()
        .unwrap()
        .strip_prefix("cashuA")
        .unwrap();
    let token: Value = serde_json::from_slice(&URL_SAFE.decode(encoded).unwrap()).unwrap();
    assert_eq!(token["unit"], "sat");
    let entries = token["token"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["mint"], MINT);
    entries[0]["proofs"].as_array().unwrap().clone()
}

fn redeem_export(
    root: &Path,
    proofs: &[Value],
    recipient: &SecretKey,
    wrong: &SecretKey,
    net: u64,
) {
    let request = json!({
        "proofs": proofs, "recipient":hex::encode(recipient.to_secret_bytes()),
        "wrong":hex::encode(wrong.to_secret_bytes()), "net":net,
    });
    let mut child = Command::new(std::env::var_os("CAS_TEST_PYTHON").unwrap())
        .args([
            "-B",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tools/protocol-harness/application_mint.py"
            ),
            "--redeem",
        ])
        .arg(root.join("mint.sock"))
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(child.stdin.take().unwrap(), &request).unwrap();
    assert!(child.wait().unwrap().success());
}

#[tokio::test]
#[ignore = "run tools/protocol-harness/run.sh with pinned checkouts and a PostgreSQL bin directory"]
async fn native_application_against_disposable_mint() {
    let root_buf = std::env::var_os("CAS_TEST_MINT_ROOT").unwrap();
    let root = Path::new(&root_buf);
    let database = std::env::var("CAS_TEST_NATIVE_DATABASE").unwrap();
    let pool = PgPool::connect(&database).await.unwrap();
    sqlx::migrate!().run(&pool).await.unwrap();
    assert!(apply_role_grants(&pool));
    let web_db = role_pool(&pool, "cas_web").await;
    let claimant_db = role_pool(&pool, "cas_claimant").await;
    let worker_pool = role_pool(&pool, "cas_claimant").await;
    let inbox_db = role_pool(&pool, "cas_inbox").await;
    let delivery_db = role_pool(&pool, "cas_delivery").await;
    let signer_db = role_pool(&pool, "cas_signer").await;
    assert_denied(&web_db, "SELECT encrypted_request FROM wallet_route").await;
    assert_denied(
        &claimant_db,
        "SELECT ciphertext FROM personal_publication_input",
    )
    .await;
    assert_denied(&web_db, "SELECT ciphertext FROM cas_open_receipt_handoffs").await;
    assert_denied(&inbox_db, "SELECT invoice FROM personal_payment").await;
    assert_denied(
        &delivery_db,
        "SELECT encrypted_capsule FROM personal_payment",
    )
    .await;
    assert_denied(
        &signer_db,
        "SELECT operation FROM personal_delivery_observation",
    )
    .await;
    let stock_request = std::env::var_os("CAS_TEST_STOCK_WALLET_REQUEST_FILE")
        .filter(|path| !path.is_empty())
        .map(|path| fs::read_to_string(path).expect("stock wallet request file"));
    let mut configured_relays = vec![RELAY.parse().unwrap(), REPLACEMENT_RELAY.parse().unwrap()];
    if stock_request.is_some() {
        configured_relays.extend(
            [
                "wss://relay.damus.io",
                "wss://nos.lol",
                "wss://relay.primal.net",
            ]
            .map(|relay| relay.parse::<Url>().unwrap()),
        );
    }
    let enrollment = |db| {
        Arc::new(
            Enrollment::new(
                db,
                ORIGIN.parse().unwrap(),
                MINT.parse().unwrap(),
                configured_relays.clone(),
                "fixture".into(),
                &[42; 32],
            )
            .unwrap(),
        )
    };
    let mint_origin: Url = std::env::var("CAS_TEST_MINT_ORIGIN")
        .unwrap()
        .parse()
        .unwrap();
    let ca = fs::read(root.join("ca.crt")).unwrap();
    let identity = fs::read(root.join("claimant.pem")).unwrap();
    let mint_token = fs::read_to_string(root.join("token")).unwrap();
    let journal_token = fs::read_to_string(root.join("journal-token")).unwrap();
    let mint = PrivateHttp::new(mint_origin.clone(), &ca, &identity, mint_token.trim()).unwrap();
    let mint_lookup = PrivateHttp::new(
        mint_origin.clone(),
        &ca,
        &fs::read(root.join("recovery.pem")).unwrap(),
        fs::read_to_string(root.join("mint-lookup-token"))
            .unwrap()
            .trim(),
    )
    .unwrap();
    let journal_client = PrivateHttp::new(
        mint_origin,
        &ca,
        &fs::read(root.join("journal.pem")).unwrap(),
        journal_token.trim(),
    )
    .unwrap();
    let delivery_signer = Keys::generate();
    let receipt_signer = Keys::generate();
    let replacement_receipt_signer = Keys::generate();
    let receipt_key = receipt_signer.public_key().to_hex().parse().unwrap();
    let delivery_key = PublicationKey::new(PublicationKind::Delivery, &[40; 32]).unwrap();
    let receipt_key_material = PublicationKey::new(PublicationKind::Receipt, &[41; 32]).unwrap();
    let payment_store = |pool: PgPool| {
        PaymentStore::new(pool.clone(), enrollment(pool), "fixture".into(), &[23; 32])
            .unwrap()
            .with_publication(
                PublicationKey::new(PublicationKind::Delivery, &[40; 32]).unwrap(),
                Some((
                    PublicationKey::new(PublicationKind::Receipt, &[41; 32]).unwrap(),
                    receipt_key,
                )),
            )
            .unwrap()
    };
    let store_without_receipts = |pool: PgPool| {
        PaymentStore::new(pool.clone(), enrollment(pool), "fixture".into(), &[23; 32])
            .unwrap()
            .with_publication(
                PublicationKey::new(PublicationKind::Delivery, &[40; 32]).unwrap(),
                None,
            )
            .unwrap()
    };
    let store = payment_store(claimant_db);
    let interrupted_worker = payment_store(worker_pool.clone());
    let retry_store = payment_store(worker_pool);
    let journal_listener = UnixListener::bind(root.join("journal.sock")).unwrap();
    let journal = recovery::router(Arc::new(
        RecoveryReceiver::new(root.join("journal"), journal_token.trim()).unwrap(),
    ));
    let journal_task =
        tokio::spawn(async move { axum::serve(journal_listener, journal).await.unwrap() });
    let invoice_key = std::env::var("CAS_TEST_INVOICE_KEY")
        .unwrap()
        .parse()
        .unwrap();
    if std::env::var("CAS_TEST_GUEST_RECOVERY").as_deref() == Ok("1") {
        return guest_recovery::run(
            root,
            &database,
            &pool,
            mint,
            mint_lookup,
            journal_client,
            invoice_key,
        )
        .await;
    }
    let claimant = QuoteService::new(
        store,
        mint.clone(),
        journal_client.clone(),
        Currency::Bitcoin,
        invoice_key,
        1000,
    );
    let retry_worker = QuoteService::new(
        retry_store,
        mint.clone(),
        journal_client.clone(),
        Currency::Bitcoin,
        invoice_key,
        1000,
    );
    let policy = PayPolicy::new(
        ORIGIN.parse().unwrap(),
        MIN_MSAT,
        MAX_MSAT,
        Some(ZapPolicy {
            receipt_key,
            receipt_relays: vec![RELAY.parse().unwrap()],
        }),
    )
    .unwrap();
    let pause = root.join("pause-admission");
    let routes = Arc::new(
        PayRoutes::new(policy, claimant)
            .with_admission_pause_file(pause.clone())
            .unwrap(),
    );
    let claimant_path = root.join("claimant.sock");
    let claimant_listener = UnixListener::bind(&claimant_path).unwrap();
    let claimant_router = lnurl::router(routes.clone());
    let claimant_task = tokio::spawn(async move {
        axum::serve(claimant_listener, claimant_router)
            .await
            .unwrap()
    });
    let edge_listener = UnixListener::bind(root.join("edge.sock")).unwrap();
    let inbox_path = root.join("inbox.sock");
    let inbox_listener = UnixListener::bind(&inbox_path).unwrap();
    let proof_status = FixtureProofStatus(
        cashu_address_server::http_client::builder()
            .no_proxy()
            .unix_socket(root.join("mint.sock"))
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap(),
    );
    let inbox = Inbox::router_with_retarget(
        inbox_db,
        ORIGIN.parse().unwrap(),
        PublicationKey::new(PublicationKind::Delivery, &[40; 32]).unwrap(),
        proof_status.clone(),
        configured_relays.clone(),
    )
    .unwrap();
    let inbox_task = tokio::spawn(async move { axum::serve(inbox_listener, inbox).await.unwrap() });
    let edge_router = web::router(Some(enrollment(web_db.clone())))
        .merge(lnurl::edge_router(&claimant_path).unwrap())
        .merge(inbox::edge_router(&inbox_path).unwrap())
        .merge(
            profile::router(web_db, ORIGIN.parse().unwrap(), LegacyDirectory::default()).unwrap(),
        );
    let edge_task =
        tokio::spawn(async move { axum::serve(edge_listener, edge_router).await.unwrap() });

    let fixture_client = |address: &str| {
        cashu_address_server::http_client::builder()
            .no_proxy()
            .local_address(address.parse::<std::net::IpAddr>().unwrap())
            .timeout(Duration::from_secs(10))
            .resolve("addresses.example.com", "127.0.0.1:0".parse().unwrap())
            .build()
            .unwrap()
    };
    let client = fixture_client("127.0.0.1");
    let edge = std::env::var("CAS_TEST_NATIVE_EDGE")
        .unwrap()
        .replace("127.0.0.1", "addresses.example.com");
    let owners = [Keys::generate(), Keys::generate()];
    let transports = [Keys::generate(), Keys::generate()];
    let spending = [
        SecretKey::from_secret_bytes([31; 32]).unwrap(),
        SecretKey::from_secret_bytes([32; 32]).unwrap(),
    ];
    let ids = ["reusable-a", "reusable-b"];
    let mut names = Vec::new();
    for i in 0..2 {
        names.push(
            set_wallet_route(
                &client,
                &edge,
                &owners[i],
                &transports[i],
                &spending[i],
                ids[i],
                0,
            )
            .await,
        );
        let discovery =
            json_response(client.get(format!("{edge}/.well-known/lnurlp/{}", names[i]))).await;
        assert_eq!(discovery["tag"], "payRequest");
        assert_eq!(discovery["minSendable"], MIN_MSAT);
        assert_eq!(discovery["maxSendable"], MAX_MSAT);
        assert_eq!(
            discovery["callback"],
            format!("{ORIGIN}lnurlp/{}/callback", names[i])
        );
    }
    assert_ne!(names[0], names[1]);
    let restored_db = restore_enrollment_snapshot(root, &database, &pool).await;
    let member = owners[0].public_key().to_bytes();
    sqlx::query(
        "INSERT INTO membership_term (owner, domain, plan, active_until, grace_until, alias_limit)
         VALUES ($1, 'addresses.example.com', 'member', clock_timestamp() - interval '1 hour',
                 clock_timestamp() + interval '1 hour', 1)",
    )
    .bind(member.as_slice())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO membership_alias (domain, name, owner, kind)
         VALUES ('addresses.example.com', $1, $2, 'alias')",
    )
    .bind(PAID_ALIAS)
    .bind(member.as_slice())
    .execute(&pool)
    .await
    .unwrap();

    let payee = owners[0].public_key().to_hex();
    let advertised = receipt_signer.public_key().to_hex();
    let zaps = [Keys::generate(), Keys::generate()].map(|payer| {
        serde_json::to_string_pretty(&event(
            &payer,
            Kind::ZapRequest,
            &[
                &["p", &payee],
                &["P", &advertised],
                &["amount", "15000"],
                &["relays", RELAY],
            ],
        ))
        .unwrap()
    });
    let limits_client = fixture_client("127.0.0.6");
    let limits_callback = format!("{edge}/lnurlp/{}/callback", names[1]);
    for invalid in ["1000", "2500", "51000", "18446744073709551616"] {
        let response = json_response(
            limits_client
                .get(&limits_callback)
                .query(&[("amount", invalid)]),
        )
        .await;
        assert_eq!(
            response,
            json!({"status":"ERROR","reason":"Unsupported payment terms"})
        );
    }
    let mut invoices = Vec::new();
    for (name, amount) in [(PAID_ALIAS, MIN_MSAT), (&names[1], MAX_MSAT)] {
        invoices.push(
            payment_invoice(
                client.get(format!("{edge}/lnurlp/{name}/callback")),
                amount,
                None,
            )
            .await,
        );
    }
    let callback = format!("{edge}/lnurlp/{}/callback", names[0]);
    let replay_client = fixture_client("127.0.0.4");
    let refused = json!({"status":"ERROR","reason":"Invoice service temporarily unavailable"});
    fs::write(root.join("drop-journal-ack"), "").unwrap();
    assert_eq!(
        json_response(
            replay_client
                .get(&callback)
                .query(&[("amount", "15000"), ("nostr", zaps[0].as_str())])
        )
        .await,
        refused
    );
    assert!(root.join("journal-ack-dropped").is_file());
    assert_eq!(fs::read_dir(root.join("journal")).unwrap().count(), 3);
    let waiting: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM personal_payment WHERE zap_event IS NOT NULL
         AND journal_confirmed_at IS NULL AND invoice IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(waiting, 1);
    let digest = Sha256::digest(zaps[1].as_bytes());
    fs::write(root.join("drop-mint-quote"), hex::encode(digest)).unwrap();
    assert_eq!(
        json_response(
            replay_client
                .get(&callback)
                .query(&[("amount", "15000"), ("nostr", zaps[1].as_str())])
        )
        .await,
        refused
    );
    assert!(root.join("mint-quote-reply-dropped").is_file());
    let waiting: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM personal_payment WHERE description_hash = $1
         AND journal_confirmed_at IS NOT NULL AND invoice IS NULL",
    )
    .bind(digest.as_slice())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(waiting, 1);
    let (first_zap, replayed_zap, second_zap) = tokio::join!(
        payment_invoice(client.get(&callback), ZAP_MSAT, Some(&zaps[0])),
        payment_invoice(replay_client.get(&callback), ZAP_MSAT, Some(&zaps[0])),
        payment_invoice(client.get(&callback), ZAP_MSAT, Some(&zaps[1])),
    );
    assert_eq!(first_zap, replayed_zap);
    assert!(root.join("journal-ack-restored").is_file());
    assert!(root.join("mint-quote-restored").is_file());
    invoices.extend([first_zap, second_zap]);
    let payment_count = invoices.len();
    let recorded: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT amount_msat, redemption_fee FROM personal_payment ORDER BY amount_msat",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        recorded,
        [(2_000, 1), (15_000, 1), (15_000, 1), (50_000, 1)]
    );
    assert!(!routes.claimant.issue_one().await.unwrap());
    let hashes = invoices
        .iter()
        .map(|(_, hash)| hash.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        hashes
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        payment_count
    );

    let rollback_client = fixture_client("127.0.0.5");
    fs::write(&pause, "").unwrap();
    assert!(routes.admission_paused());
    assert!(!routes.invoice_admission_blocked());
    assert!(routes.claimant.mint_keyset_available().await);
    assert_eq!(
        json_response(rollback_client.get(&callback).query(&[("amount", "15000")])).await,
        refused
    );
    let prior = payment_invoice(rollback_client.get(&callback), ZAP_MSAT, Some(&zaps[0])).await;
    assert_eq!(prior, invoices[2]);
    fs::remove_file(&pause).unwrap();
    assert!(!routes.admission_paused());

    let disconnect = root.join("mint-disconnected");
    fs::write(&disconnect, "").unwrap();
    let replacement_transport = Keys::generate();
    let replacement_spending = SecretKey::from_secret_bytes([33; 32]).unwrap();
    let rotated_name = set_wallet_route(
        &client,
        &edge,
        &owners[0],
        &replacement_transport,
        &replacement_spending,
        "rotated-wallet",
        1,
    )
    .await;
    assert_eq!(rotated_name, names[0]);

    let expired = sqlx::query(
        "UPDATE membership_term SET grace_until = clock_timestamp() - interval '30 minutes'
         WHERE owner = $1 AND domain = 'addresses.example.com'",
    )
    .bind(member.as_slice())
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(expired.rows_affected(), 1);

    let suspended =
        sqlx::query("UPDATE account SET suspended_at = clock_timestamp() WHERE pubkey = $1")
            .bind(owners[1].public_key().to_bytes().as_slice())
            .execute(&pool)
            .await
            .unwrap();
    assert_eq!(suspended.rows_affected(), 1);

    let first_invoice: Bolt11Invoice = invoices[0].0.parse().unwrap();
    assert_eq!(first_invoice.expiry_time(), Duration::from_secs(10));
    let pending_keysets = || async {
        sqlx::query_as::<_, (i64, i64, i64)>(
            "SELECT quotes_without_invoice, unpaid_invoices, paid_unissued
              FROM cas_keyset_issuance_backlog",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let first_expiry = first_invoice.expires_at().unwrap().as_secs();
    let key_audit = payment_store(role_pool(&pool, "cas_claimant").await);
    let open_zaps = key_audit.receipt_key_status(receipt_key).await.unwrap();
    assert_eq!(open_zaps.unpaid_current, 2);
    assert!(!open_zaps.safe_to_retire);
    let unpaid_zap_jobs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM personal_payment_job WHERE kind = 'zap_receipt'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(unpaid_zap_jobs, 0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let wait = Duration::from_secs(first_expiry + 1).saturating_sub(now);
    assert!(wait <= Duration::from_secs(11));
    tokio::time::sleep(wait).await;
    assert_eq!(pending_keysets().await, [(0, 4, 0)]);
    fs::write(root.join("settlement"), hashes.join("\n")).unwrap();

    let outage_client = fixture_client("127.0.0.2");
    for _ in 0..3 {
        assert_eq!(
            json_response(outage_client.get(&callback).query(&[("amount", "15000")])).await,
            refused
        );
    }
    assert!(routes.invoice_admission_blocked());
    let count = root.join("mint-disconnected-count");
    assert_eq!(fs::read_to_string(&count).unwrap(), "3");
    assert_eq!(
        json_response(outage_client.get(&callback).query(&[("amount", "15000")])).await,
        refused
    );
    let existing = json_response(
        outage_client
            .get(&callback)
            .query(&[("amount", "15000"), ("nostr", zaps[0].as_str())]),
    )
    .await;
    assert_eq!(existing["pr"], invoices[2].0);
    assert_eq!(fs::read_to_string(&count).unwrap(), "3");
    assert!(root.join("settlement-recorded").is_file());
    assert_eq!(routes.claimant.poll(8).await.unwrap(), (0, payment_count));
    assert!(!routes.claimant.issue_one().await.unwrap());

    let page = client
        .get(format!("{edge}/@{}", names[0]))
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), reqwest::StatusCode::OK);
    let payment_page =
        json_response(client.get(format!("{edge}/api/v1/address/{}", names[0]))).await;
    assert_eq!(payment_page["display_name"], "Fixture recipient");
    let listed = list_payments(&client, &edge, &owners[0]).await;
    let payments = listed["payments"].as_array().unwrap();
    assert_eq!(payments.len(), 3);
    assert!(
        payments
            .iter()
            .all(|payment| payment["paid"] == false && payment["issued"] == false)
    );

    fs::write(&pause, "").unwrap();
    fs::remove_file(disconnect).unwrap();
    let settlement_worker = QuoteService::new(
        store_without_receipts(role_pool(&pool, "cas_claimant").await),
        mint.clone(),
        journal_client.clone(),
        Currency::Bitcoin,
        invoice_key,
        1000,
    );
    let expired = sqlx::query(
        "INSERT INTO personal_payment (
           operation, domain, name, owner, route_version, mint, amount_msat, keyset_id, redemption_fee,
           description_hash, journal_key_id, journal_nonce, encrypted_capsule, journal_digest,
           journal_confirmed_at, quote_id, invoice, payment_hash, invoice_expires_at, next_poll_at)
         SELECT gen_random_uuid(), p.domain, p.name, p.owner, p.route_version, p.mint, p.amount_msat,
           p.keyset_id, p.redemption_fee, p.description_hash, p.journal_key_id, p.journal_nonce,
           p.encrypted_capsule, p.journal_digest, p.journal_confirmed_at, 'fixture-overdue-' || n,
           'fixture expired only', sha256(convert_to('fixture-overdue-' || n, 'UTF8')), 1,
           statement_timestamp() - interval '1 hour'
         FROM personal_payment p CROSS JOIN generate_series(1,10000) n WHERE p.payment_hash = $1",
    ).bind(hex::decode(&invoices[0].1).unwrap()).execute(&pool).await.unwrap();
    assert_eq!(expired.rows_affected(), 10_000);
    sqlx::query(
        "UPDATE personal_payment SET next_poll_at = statement_timestamp() -
                    CASE WHEN payment_hash = $1 THEN interval '2 hours' ELSE interval '1 second' END
                 WHERE invoice IS NOT NULL AND quote_id NOT LIKE 'fixture-overdue-%'",
    )
    .bind(hex::decode(&invoices[0].1).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let fresh = tokio::time::timeout(
        Duration::from_secs(5),
        settlement_worker.poll_queue(PollQueue::Current, 4),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(fresh, (payment_count - 1, 0));
    assert_eq!(
        settlement_worker
            .poll_queue(PollQueue::Expired, 1)
            .await
            .unwrap(),
        (1, 0)
    );
    assert_eq!(
        sqlx::query("DELETE FROM personal_payment WHERE quote_id LIKE 'fixture-overdue-%' AND paid_at IS NULL")
            .execute(&pool).await.unwrap().rows_affected(), 10_000,
    );
    println!(
        "Three current payments settled with 10,000 expired invoices queued, and the expired queue reconciled a late payment. Settlement ran with receipt configuration disabled."
    );
    assert!(routes.admission_paused());
    assert!(routes.claimant.mint_keyset_available().await);
    let prior = payment_invoice(rollback_client.get(&callback), ZAP_MSAT, Some(&zaps[0])).await;
    assert_eq!(prior, invoices[2]);
    for name in [PAID_ALIAS, &names[1]] {
        assert_eq!(
            json_response(
                client
                    .get(format!("{edge}/lnurlp/{name}/callback"))
                    .query(&[("amount", "15000")])
            )
            .await,
            json!({"status":"ERROR","reason":"Unknown payment address"})
        );
    }
    let free_discovery =
        json_response(client.get(format!("{edge}/.well-known/lnurlp/{}", names[0]))).await;
    assert_eq!(free_discovery["tag"], "payRequest");
    let (name, owner, route, expiry, settlement): (String, Vec<u8>, i64, i64, i64) = sqlx::query_as(
        "SELECT name, owner, route_version, invoice_expires_at, floor(extract(epoch FROM paid_at))::bigint
         FROM personal_payment WHERE payment_hash = $1",
    )
    .bind(hex::decode(&invoices[0].1).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(name, PAID_ALIAS);
    assert_eq!(owner, member);
    assert_eq!(route, 1);
    assert_eq!(expiry, i64::try_from(first_expiry).unwrap());
    let reserve_settlement = fs::read_to_string(root.join("settlement-recorded")).unwrap();
    assert_eq!(settlement, reserve_settlement.parse::<i64>().unwrap());
    assert!(settlement > expiry);
    assert_eq!(pending_keysets().await, [(0, 0, 4)]);
    fs::write(root.join("rotate-keyset"), "").unwrap();
    assert!(routes.claimant.mint_keyset_available().await);
    assert!(root.join("rotated-keyset").is_file());
    assert!(routes.claimant.issue_one().await.is_err());
    assert!(root.join("inactive-keyset-rejected").is_file());
    assert_eq!(pending_keysets().await, [(0, 0, 4)]);
    fs::write(root.join("restore-keyset"), "").unwrap();
    assert!(routes.claimant.mint_keyset_available().await);
    assert!(root.join("restored-keyset").is_file());
    fs::write(root.join("drop-issuance-reply"), "").unwrap();
    let mut issued = 0;
    for _ in 0..payment_count {
        match routes.claimant.issue_one().await {
            Ok(true) => issued += 1,
            Err(QuoteError::Provider(ProviderError::Unavailable)) => break,
            result => panic!("Unexpected issuance result before the dropped reply: {result:?}"),
        }
    }
    assert!(root.join("issuance-reply-dropped").is_file());
    assert_eq!(
        pending_keysets().await,
        [(0, 0, i64::try_from(payment_count - issued).unwrap())]
    );
    let stale_lease = interrupted_worker
        .lease(PaymentJobKind::Issue)
        .await
        .unwrap()
        .unwrap();
    let expired = sqlx::query(
        "UPDATE personal_payment_job SET lease_until = clock_timestamp() - interval '1 second'
         WHERE operation = $1 AND kind = 'issue'",
    )
    .bind(stale_lease.operation())
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(expired.rows_affected(), 1);
    let mut ready = 0;
    for _ in 0..12 {
        ready = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM personal_payment_job
             WHERE kind = 'issue' AND finished_at IS NULL AND next_attempt_at <= clock_timestamp()
             AND (lease_until IS NULL OR lease_until <= clock_timestamp())",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        if ready >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert!(ready >= 2);

    let mut partial_held = false;
    let mut shared_batch = false;
    for _ in 0..30 {
        let (first, second) = tokio::join!(routes.claimant.issue_one(), retry_worker.issue_one());
        if matches!(first, Ok(false)) && matches!(second, Ok(false)) {
            tokio::time::sleep(Duration::from_secs(1)).await;
        } else if !matches!(first, Ok(false)) && !matches!(second, Ok(false)) {
            shared_batch = true;
        }
        for result in [first, second] {
            match result {
                Ok(true) => issued += 1,
                Ok(false) => {}
                Err(QuoteError::Provider(ProviderError::Malformed)) if !partial_held => {
                    let operation: uuid::Uuid =
                        fs::read_to_string(root.join("partial-restore-sent"))
                            .unwrap()
                            .parse()
                            .unwrap();
                    let held: bool = sqlx::query_scalar(
                        "SELECT NOT EXISTS (SELECT 1 FROM personal_issuance WHERE operation = $1)
                         AND NOT EXISTS (SELECT 1 FROM personal_payment_job
                                         WHERE operation = $1 AND kind = 'private_delivery')",
                    )
                    .bind(operation)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
                    assert!(held);
                    partial_held = true;
                }
                Err(error) => panic!("Unexpected issuance retry error: {error:?}"),
            }
        }
        if issued == payment_count {
            break;
        }
    }
    assert!(shared_batch);
    assert!(partial_held);
    assert_eq!(issued, payment_count);
    assert!(!routes.claimant.issue_one().await.unwrap());
    assert!(pending_keysets().await.is_empty());
    assert!(root.join("lost-issuance-restored").is_file());
    assert_eq!(
        interrupted_worker.defer(&stale_lease, 0).await,
        Err(PaymentError::Conflict)
    );
    println!(
        "Two claimants sharing PostgreSQL completed the queue. The old worker's expired lease could not reschedule reclaimed work."
    );
    println!(
        "The claimant rejected a partial NUT-09 response before saving proofs or queueing delivery, then accepted the complete original response."
    );
    println!(
        "Nutshell accepted an issuance before the bridge dropped its reply. The claimant recovered the same promises through NUT-09 without a second issuance request."
    );
    println!(
        "After disposable Nutshell rotated its keyset, it rejected issuance under the inactive original keyset. CAS kept the payment on hold and issued the original locked outputs after the fixture reactivated the keyset."
    );

    let suspended_inbox = list_payments(&client, &edge, &owners[1]).await;
    let suspended_payments = suspended_inbox["payments"].as_array().unwrap();
    assert_eq!(suspended_payments.len(), 1);
    assert_eq!(suspended_payments[0]["paid"], true);
    assert_eq!(suspended_payments[0]["issued"], true);
    let operation = &suspended_payments[0]["operation"];
    // Give the recovery wallet a separate client under the normal edge rate limit.
    let recovery_client = fixture_client("127.0.0.3");
    let foreign = export_payment(&fixture_client("127.0.0.8"), &edge, &owners[0], operation).await;
    assert_eq!(foreign.status(), reqwest::StatusCode::NOT_FOUND);
    assert!(
        foreign
            .json::<Value>()
            .await
            .unwrap()
            .get("token")
            .is_none()
    );
    let full_export = export_payment(&recovery_client, &edge, &owners[1], operation).await;
    assert_eq!(full_export.status(), reqwest::StatusCode::OK);
    assert_eq!(full_export.headers()["cache-control"], "no-store");
    let full_proofs = exported_proofs(&full_export.json().await.unwrap(), 50);
    let recovered_first = FixtureRelay::default();
    let new_relay = Publisher::new(
        delivery_db.clone(),
        "addresses.example.com".into(),
        PublicationKey::new(PublicationKind::Delivery, &[40; 32]).unwrap(),
        delivery_signer.clone(),
        vec![REPLACEMENT_RELAY.parse().unwrap()],
        recovered_first.clone(),
    )
    .unwrap();
    let b_operation: uuid::Uuid = operation.as_str().unwrap().parse().unwrap();
    sqlx::query("UPDATE personal_payment_job SET next_attempt_at = statement_timestamp() + interval '1 hour'
                 WHERE kind = 'private_delivery' AND operation <> $1")
        .bind(b_operation).execute(&pool).await.unwrap();
    assert!(new_relay.run_one().await.is_err());
    assert!(recovered_first.received.lock().unwrap().is_empty());
    let first_retarget_client = fixture_client("127.0.0.9");
    let first_retarget = signed_post_response(
        &first_retarget_client,
        &edge,
        &owners[1],
        first_retarget_client
            .post(format!("{edge}/api/v1/inbox/challenge"))
            .json(&json!({"action":"retarget"})),
        json!({"operation":operation, "wallet_request":wallet_request_at(
            &transports[1], &spending[1], ids[1], REPLACEMENT_RELAY
        )})
        .to_string(),
        Some(&transports[1]),
    )
    .await;
    assert_eq!(first_retarget.status(), reqwest::StatusCode::OK);
    assert!(new_relay.observe_one(&proof_status).await.unwrap());
    assert!(new_relay.run_one().await.unwrap());
    let first_b_gift = recovered_first.received.lock().unwrap()[0].clone();
    let first_b_proof = nip59::extract_rumor(&transports[1], &first_b_gift).unwrap();
    let first_b_payload: Value = serde_json::from_str(&first_b_proof.rumor.content).unwrap();
    assert_eq!(first_b_payload["proofs"], json!(full_proofs));
    assert!(!routes.claimant.issue_one().await.unwrap());
    sqlx::query(
        "UPDATE personal_payment_job SET next_attempt_at = statement_timestamp()
                 WHERE kind = 'private_delivery' AND operation <> $1",
    )
    .bind(b_operation)
    .execute(&pool)
    .await
    .unwrap();
    println!(
        "Removing the relay before first publication held the envelope. A signed retarget sent the original proofs to the replacement relay without reissuance."
    );

    let delivered = FixtureRelay {
        drop_first_ack: true,
        ..FixtureRelay::default()
    };
    let receipts = FixtureRelay::default();
    let rotated_key: XOnlyPublicKey = replacement_receipt_signer
        .public_key()
        .to_hex()
        .parse()
        .unwrap();
    check_legacy_retirement(&pool, &key_audit, &invoices[2].1, rotated_key).await;
    let corrected = key_audit.receipt_key_status(receipt_key).await.unwrap();
    assert_eq!(corrected.paid_unfinished, 2);
    assert!(!corrected.safe_to_retire);
    let delivery = Publisher::new(
        delivery_db,
        "addresses.example.com".into(),
        delivery_key,
        delivery_signer.clone(),
        configured_relays.clone(),
        delivered.clone(),
    )
    .unwrap();
    let signer = Publisher::new(
        signer_db.clone(),
        "addresses.example.com".into(),
        receipt_key_material,
        replacement_receipt_signer.clone(),
        configured_relays.clone(),
        receipts.clone(),
    )
    .unwrap()
    .with_previous_receipt_signer(receipt_signer.clone())
    .unwrap();
    assert!(delivery.run_one().await.unwrap());
    let dropped = delivered.received.lock().unwrap()[0].clone();
    let relay_status = || async {
        sqlx::query_as::<_, (i64, bool)>(
            "SELECT r.attempts, r.acknowledged_at IS NOT NULL
             FROM personal_publication_relay r
             JOIN personal_publication p USING (operation, kind)
             WHERE p.event_id = $1",
        )
        .bind(dropped.id.as_bytes().as_slice())
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    assert_eq!(relay_status().await, (1, false));
    let mut attempts = 2;
    for _ in 0..16 {
        if delivery.run_one().await.unwrap() {
            attempts += 1;
            if attempts == payment_count + 1 {
                break;
            }
        } else {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    assert_eq!(attempts, payment_count + 1);
    assert_eq!(relay_status().await, (2, true));
    assert!(!delivery.run_one().await.unwrap());
    for _ in &zaps {
        assert!(signer.run_one().await.unwrap());
    }
    assert!(!signer.run_one().await.unwrap());
    assert!(
        key_audit
            .receipt_key_status(receipt_key)
            .await
            .unwrap()
            .safe_to_retire
    );
    let acknowledged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM personal_publication_relay r
         JOIN personal_payment_job j USING (operation, kind)
         WHERE r.kind = 'zap_receipt' AND r.acknowledged_at IS NOT NULL AND j.finished_at IS NOT NULL",
    )
    .fetch_one(&signer_db)
    .await
    .unwrap();
    assert_eq!(acknowledged, i64::try_from(zaps.len()).unwrap());
    assert!(
        key_audit
            .receipt_key_status(rotated_key)
            .await
            .unwrap()
            .safe_to_retire
    );
    println!("The restricted receipt signer persisted and acknowledged both settled zap receipts.");
    let receipts = receipts.received.lock().unwrap().clone();
    assert_eq!(receipts.len(), zaps.len());
    assert!(receipts.iter().all(|receipt| {
        receipt.kind == Kind::ZapReceipt && receipt.pubkey == receipt_signer.public_key()
    }));
    let receipts = serde_json::to_value(receipts).unwrap();
    fs::write(
        root.join("receipts.json"),
        serde_json::to_vec(&receipts).unwrap(),
    )
    .unwrap();
    for (zap, (invoice, _)) in zaps.iter().zip(&invoices[2..]) {
        let matching = receipts
            .as_array()
            .unwrap()
            .iter()
            .find(|receipt| {
                let tags = receipt["tags"].as_array().unwrap();
                tags.contains(&json!(["description", zap]))
                    && tags.contains(&json!(["bolt11", invoice]))
            })
            .expect("matching zap receipt");
        if let Some(observer) = std::env::var_os("CAS_TEST_ZAP_OBSERVER") {
            let mut child = Command::new(observer)
                .arg("verify")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            serde_json::to_writer(
                child.stdin.take().unwrap(),
                &json!({
                    "expected": {
                        "recipient": payee, "signer": receipt_signer.public_key(),
                        "amount_msat": ZAP_MSAT, "invoice": invoice, "request": zap
                    },
                    "receipt": matching
                }),
            )
            .unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "independent staging zap verification failed"
            );
            assert_eq!(
                serde_json::from_slice::<Value>(&output.stdout).unwrap(),
                json!({"zap_receipt":"verified","amount_msat":ZAP_MSAT,"preimage_verified":false})
            );
        }
    }
    let mut gifts = delivered.received.lock().unwrap().clone();
    gifts.push(first_b_gift);
    let repeated: Vec<_> = gifts
        .iter()
        .filter(|event| event.id == dropped.id)
        .collect();
    assert_eq!(repeated.len(), 2);
    assert_eq!(
        serde_json::to_vec(repeated[0]).unwrap(),
        serde_json::to_vec(repeated[1]).unwrap()
    );
    let mut received_ids = BTreeSet::new();
    gifts.retain(|gift| received_ids.insert(gift.id));
    assert_eq!(gifts.len(), payment_count);
    let (restored_operation, original_settlement): (uuid::Uuid, i64) = sqlx::query_as(
        "SELECT operation, floor(extract(epoch FROM paid_at))::bigint
         FROM personal_payment WHERE payment_hash = $1",
    )
    .bind(hex::decode(&invoices[2].1).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    let original_gift_id: Vec<u8> = sqlx::query_scalar(
        "SELECT event_id FROM personal_publication WHERE operation = $1 AND kind = 'private_delivery'",
    )
    .bind(restored_operation)
    .fetch_one(&pool)
    .await
    .unwrap();
    let original_gift = gifts
        .iter()
        .find(|gift| gift.id.as_bytes().as_slice() == original_gift_id)
        .unwrap();
    let original_wallet_payload = nip59::extract_rumor(&transports[0], original_gift)
        .unwrap()
        .rumor
        .content;
    let original_receipt_id: Vec<u8> = sqlx::query_scalar(
        "SELECT event_id FROM personal_publication WHERE operation = $1 AND kind = 'zap_receipt'",
    )
    .bind(restored_operation)
    .fetch_one(&pool)
    .await
    .unwrap();

    assert!(apply_role_grants(&restored_db));
    let restored_store = store_without_receipts(role_pool(&restored_db, "cas_claimant").await);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM personal_payment")
            .fetch_one(&restored_db)
            .await
            .unwrap(),
        0
    );
    let record = root
        .join("journal")
        .join(format!("{restored_operation}.json"));
    for _ in 0..2 {
        recover_record(
            &restored_store,
            &mint_lookup,
            recovery::read_exported_record(&record).unwrap(),
            MintInvoicePolicy {
                signer: invoice_key,
                currency: Currency::Bitcoin,
                now: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_secs(),
                max_lifetime: 1000,
            },
        )
        .await
        .unwrap();
    }
    let restored_payment: (String, i64, bool) = sqlx::query_as(
        "SELECT invoice, floor(extract(epoch FROM paid_at))::bigint, restore_only FROM personal_payment",
    )
    .fetch_one(&restored_db).await.unwrap();
    assert_eq!(
        restored_payment,
        (invoices[2].0.clone(), original_settlement, true)
    );
    let restored_store = PaymentStore::new(
        role_pool(&restored_db, "cas_claimant").await,
        enrollment(role_pool(&restored_db, "cas_claimant").await),
        "fixture".into(),
        &[23; 32],
    )
    .unwrap()
    .with_publication(
        PublicationKey::new(PublicationKind::Delivery, &[40; 32]).unwrap(),
        Some((
            PublicationKey::new(PublicationKind::Receipt, &[41; 32]).unwrap(),
            replacement_receipt_signer
                .public_key()
                .to_hex()
                .parse()
                .unwrap(),
        )),
    )
    .unwrap();
    assert_eq!(
        restored_store.reconcile_receipt().await.unwrap(),
        Some(true)
    );
    assert_eq!(restored_store.reconcile_receipt().await.unwrap(), None);
    let restored_claimant = QuoteService::new(
        restored_store,
        mint,
        journal_client,
        Currency::Bitcoin,
        invoice_key,
        1000,
    );
    assert!(restored_claimant.issue_one().await.unwrap());
    assert!(!restored_claimant.issue_one().await.unwrap());
    let restored_events = FixtureRelay::default();
    let restored_delivery = Publisher::new(
        role_pool(&restored_db, "cas_delivery").await,
        "addresses.example.com".into(),
        PublicationKey::new(PublicationKind::Delivery, &[40; 32]).unwrap(),
        delivery_signer.clone(),
        configured_relays.clone(),
        restored_events.clone(),
    )
    .unwrap();
    let restored_receipts = Publisher::new(
        role_pool(&restored_db, "cas_signer").await,
        "addresses.example.com".into(),
        PublicationKey::new(PublicationKind::Receipt, &[41; 32]).unwrap(),
        replacement_receipt_signer,
        configured_relays.clone(),
        restored_events.clone(),
    )
    .unwrap()
    .with_previous_receipt_signer(receipt_signer.clone())
    .unwrap();
    assert!(!restored_delivery.run_one().await.unwrap());
    assert!(restored_delivery.observe_one(&proof_status).await.unwrap());
    assert!(restored_delivery.run_one().await.unwrap());
    assert!(restored_receipts.run_one().await.unwrap());
    assert!(!restored_delivery.run_one().await.unwrap());
    assert!(!restored_receipts.run_one().await.unwrap());
    let fresh_events = restored_events.received.lock().unwrap().clone();
    assert_eq!(fresh_events.len(), 2);
    assert_ne!(fresh_events[0].id, original_gift.id);
    let recovered_payload = nip59::extract_rumor(&transports[0], &fresh_events[0])
        .unwrap()
        .rumor
        .content;
    assert_eq!(
        serde_json::from_str::<Value>(&recovered_payload).unwrap(),
        serde_json::from_str::<Value>(&original_wallet_payload).unwrap()
    );
    assert_eq!(
        fresh_events[1].id.as_bytes().as_slice(),
        original_receipt_id
    );
    println!(
        "A separate database restored from before payment admission recovered the exact invoice, settlement, locked proofs, and zap receipt ID from the encrypted journal and disposable Nutshell."
    );

    println!(
        "After the relay stored the gift and lost its acknowledgment, CAS resent the same signed gift and persisted the second acknowledgment."
    );
    let evicted_id = original_gift.id;
    let acknowledged: bool = sqlx::query_scalar(
        "SELECT acknowledged_at IS NOT NULL FROM personal_publication_relay
         WHERE operation = $1 AND kind = 'private_delivery'",
    )
    .bind(restored_operation)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(acknowledged);
    delivered
        .received
        .lock()
        .unwrap()
        .retain(|gift| gift.id != evicted_id);
    assert!(!delivery.run_one().await.unwrap());
    // Advance the persisted schedule by eight days without changing signed events.
    let advanced = sqlx::query(
        "UPDATE personal_delivery_observation
         SET next_observation_at = next_observation_at - interval '8 days',
             refresh_after = refresh_after - interval '8 days'
         WHERE operation = $1",
    )
    .bind(restored_operation)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(advanced.rows_affected(), 1);
    assert!(delivery.observe_one(&proof_status).await.unwrap());
    assert!(delivery.run_one().await.unwrap());
    assert!(!delivery.run_one().await.unwrap());
    let refreshed = delivered.received.lock().unwrap().last().unwrap().clone();
    assert!(received_ids.insert(refreshed.id));
    let refreshed_payload = nip59::extract_rumor(&transports[0], &refreshed)
        .unwrap()
        .rumor
        .content;
    let evicted_payload: Value = serde_json::from_str(&original_wallet_payload).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&refreshed_payload).unwrap(),
        evicted_payload
    );
    let original_position = gifts.iter().position(|gift| gift.id == evicted_id).unwrap();
    let refreshed_id = refreshed.id;
    gifts[original_position] = refreshed;
    println!(
        "After the fixture relay evicted an acknowledged gift and the persisted refresh schedule advanced eight days, CAS queried Nutshell and published a fresh gift carrying the same locked proofs."
    );
    let mut counts = [0, 0];
    let mut proofs_for_redemption = Vec::new();
    for gift in gifts {
        assert!(nip59::extract_rumor(&replacement_transport, &gift).is_err());
        let a = nip59::extract_rumor(&transports[0], &gift);
        let b = nip59::extract_rumor(&transports[1], &gift);
        let (recipient, opened) = match (a, b) {
            (Ok(rumor), Err(_)) => (0, rumor),
            (Err(_), Ok(rumor)) => (1, rumor),
            _ => panic!("Gift must open only for its intended transport"),
        };
        assert_eq!(opened.sender, delivery_signer.public_key());
        let payload: Value = serde_json::from_str(&opened.rumor.content).unwrap();
        assert_eq!(payload["id"], ids[recipient]);
        assert_eq!(payload["mint"], MINT);
        counts[recipient] += 1;
        if recipient == 1 {
            assert_eq!(payload["proofs"], json!(full_proofs));
            continue;
        }
        let wrong = [
            hex::encode(spending[1].to_secret_bytes()),
            hex::encode(replacement_spending.to_secret_bytes()),
        ];
        let mut payment = json!({"payload":opened.rumor.content,
            "recipient":hex::encode(spending[recipient].to_secret_bytes()),
            "wrong":wrong});
        if gift.id == refreshed_id {
            payment["replayed_payload"] = json!(original_wallet_payload);
        }
        proofs_for_redemption.push(payment);
    }
    assert_eq!(counts, [3, 1]);
    let (spent, remaining): (Vec<_>, Vec<_>) = full_proofs
        .into_iter()
        .partition(|proof| proof["amount"] == 32);
    assert_eq!(spent.len(), 1);
    redeem_export(root, &spent, &spending[1], &spending[0], 31);
    let partial_export = export_payment(&recovery_client, &edge, &owners[1], operation).await;
    assert_eq!(partial_export.status(), reqwest::StatusCode::OK);
    let remaining_export = exported_proofs(&partial_export.json().await.unwrap(), 18);
    assert_eq!(remaining_export, remaining);
    let recovered_transport = Keys::generate();
    let existing_gifts = delivered.received.lock().unwrap().clone();
    for gift in existing_gifts {
        assert!(nip59::extract_rumor(&recovered_transport, &gift).is_err());
    }
    let retarget_client = fixture_client("127.0.0.7");
    sqlx::query(
        "UPDATE personal_delivery_observation SET last_user_refresh_at =
                 statement_timestamp() - interval '11 minutes' WHERE operation = $1",
    )
    .bind(b_operation)
    .execute(&pool)
    .await
    .unwrap();
    let retarget = signed_post_response(
        &retarget_client,
        &edge,
        &owners[1],
        retarget_client
            .post(format!("{edge}/api/v1/inbox/challenge"))
            .json(&json!({"action":"retarget"})),
        json!({"operation":operation,
            "wallet_request":wallet_request(&recovered_transport, &spending[1], "new-device")})
        .to_string(),
        Some(&recovered_transport),
    )
    .await;
    assert_eq!(retarget.status(), reqwest::StatusCode::OK);
    assert_eq!(
        retarget.json::<Value>().await.unwrap()["refresh_scheduled"],
        true
    );
    assert!(!delivery.run_one().await.unwrap());
    for _ in &invoices {
        if !delivery.observe_one(&proof_status).await.unwrap() {
            break;
        }
    }
    assert!(delivery.run_one().await.unwrap());
    assert!(!delivery.run_one().await.unwrap());
    let recovered = delivered.received.lock().unwrap().last().unwrap().clone();
    assert!(received_ids.insert(recovered.id));
    assert!(nip59::extract_rumor(&transports[1], &recovered).is_err());
    let gift = nip59::extract_rumor(&recovered_transport, &recovered).unwrap();
    assert_eq!(gift.sender, delivery_signer.public_key());
    let payload: Value = serde_json::from_str(&gift.rumor.content).unwrap();
    assert_eq!(payload["id"], ids[1]);
    assert_eq!(payload["mint"], MINT);
    let retargeted = payload["proofs"].as_array().unwrap();
    assert_eq!(*retargeted, remaining_export);
    redeem_export(root, retargeted, &spending[1], &spending[0], 17);
    println!(
        "The owner and replacement transport signed a recovery request. The new inbox received only the mint-confirmed unspent proofs with their original spending lock and request ID."
    );
    assert_eq!(
        export_payment(&recovery_client, &edge, &owners[1], operation)
            .await
            .status(),
        reqwest::StatusCode::CONFLICT
    );
    assert!(routes.admission_paused());
    println!(
        "The manual admission pause refused new invoices with a healthy mint. While paused, the original callback, settlement, issuance, delivery, and signed recovery all continued."
    );
    println!(
        "The owner recovered the original proofs from the 50-sat invoice, redeemed 31 and 17 sats after two swap fees, and received no proofs after both spends."
    );
    if let Some(encoded) = stock_request {
        let stock_client = fixture_client("127.0.0.6");
        fs::remove_file(&pause).unwrap();
        let request =
            LockedRequest::parse(encoded.trim(), &MINT.parse().unwrap(), &configured_relays)
                .unwrap();
        let owner = Keys::generate();
        let enrollment = signed_post(
            &stock_client,
            &edge,
            &owner,
            stock_client.post(format!("{edge}/api/v1/account/challenge")),
            json!({"wallet_request": encoded.trim(), "expected_version": 0,
                   "disclose_direct_request": false})
            .to_string(),
        )
        .await;
        let (name, _) = enrollment["address"]
            .as_str()
            .unwrap()
            .split_once('@')
            .unwrap();
        let callback = format!("{edge}/lnurlp/{name}/callback");
        let first = payment_invoice(stock_client.get(&callback), ZAP_MSAT, None).await;
        let second = payment_invoice(stock_client.get(&callback), ZAP_MSAT, None).await;
        assert_ne!(first.1, second.1);
        assert!(!routes.claimant.issue_one().await.unwrap());
        fs::write(
            root.join("stock-settlement"),
            format!("{}\n{}\n", first.1, second.1),
        )
        .unwrap();
        let mut settled = 0;
        for _ in 0..10 {
            settled += routes.claimant.poll(8).await.unwrap().0;
            if settled == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert_eq!(settled, 2);
        for _ in 0..2 {
            assert!(routes.claimant.issue_one().await.unwrap());
        }
        assert!(!routes.claimant.issue_one().await.unwrap());
        let previously_delivered = delivered.received.lock().unwrap().len();
        for _ in 0..2 {
            assert!(delivery.run_one().await.unwrap());
        }
        assert!(!delivery.run_one().await.unwrap());
        {
            let received = delivered.received.lock().unwrap();
            let gifts = &received[previously_delivered..];
            assert_eq!(gifts.len(), request.relays().len() * 2);
            let ids: BTreeSet<_> = gifts.iter().map(|gift| gift.id).collect();
            assert_eq!(ids.len(), 2);
            let transport = request.transport_key().to_string();
            assert!(gifts.iter().all(|gift| {
                gift.kind == Kind::GiftWrap
                    && gift
                        .tags
                        .iter()
                        .any(|tag| tag.as_slice() == ["p", &transport])
            }));
        }
        let mut secrets = BTreeSet::new();
        let expected_key = request.spending_key().to_string();
        for hash in [first.1, second.1] {
            let operation: uuid::Uuid = sqlx::query_scalar(
                "SELECT p.operation FROM personal_payment p JOIN personal_issuance i USING (operation)
                 WHERE p.paid_at IS NOT NULL AND p.payment_hash = $1",
            )
            .bind(hex::decode(hash).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
            let export = export_payment(&stock_client, &edge, &owner, &json!(operation)).await;
            assert_eq!(export.status(), reqwest::StatusCode::OK);
            let proofs = exported_proofs(&export.json().await.unwrap(), ZAP_MSAT / 1000);
            for proof in proofs {
                let secret = proof["secret"].as_str().unwrap();
                assert!(secrets.insert(secret.to_owned()));
                let lock: Value = serde_json::from_str(secret).unwrap();
                assert_eq!(lock[0], "P2PK");
                assert_eq!(lock[1]["data"], expected_key);
            }
        }
        println!(
            "CAS issued two distinct 15-sat payments with the wallet request's original P2PK key and signed gifts for its original transport."
        );
    }
    fs::write(
        root.join("wallets.json"),
        serde_json::to_vec(&proofs_for_redemption).unwrap(),
    )
    .unwrap();
    verify_browser_zap(root, &callback, &zaps[0], &invoices[2].0).await;
    edge_task.abort();
    assert!(edge_task.await.unwrap_err().is_cancelled());
    let down = client
        .get(format!("{edge}/.well-known/lnurlp/{}", names[0]))
        .send()
        .await
        .unwrap();
    assert_eq!(down.status(), reqwest::StatusCode::BAD_GATEWAY);
    println!(
        "CAS kept public pages and signed inbox reads available during mint disconnection, then reconciled four settlements, including one after its signed BOLT11 expiry."
    );
    println!(
        "CAS delivered three outstanding payments to the original route after the recipient replaced their wallet."
    );
    println!(
        "CAS refused new invoices for the suspended account and still issued the previously admitted payment."
    );
    println!(
        "CAS accepted the alias invoice during membership grace. After grace expired, the invoice settled to the frozen wallet route, the alias refused new invoices, and the owner's free address remained discoverable."
    );
    println!(
        "Concurrent copies of a signed zap shared one BOLT11. The two distinct same-amount zaps each had their own payment hash and verified receipt."
    );
    println!(
        "The recovery journal persisted the original record before its acknowledgment was lost. An exact zap retry recovered that acknowledgment before requesting its first mint quote."
    );
    println!(
        "After a second zap lost its mint quote reply, the pinned mint returned the identical BOLT11 on retry without another reserve receive."
    );
    for task in [claimant_task, journal_task, inbox_task] {
        task.abort();
    }
}
