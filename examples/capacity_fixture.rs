//! Disposable capacity workload. All payment and relay backends are simulated.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use bitcoin::{
    hashes::{Hash, sha256},
    secp256k1 as bitcoin_secp,
};
use cashu_address_server::{
    enrollment::Enrollment,
    issuance::{BlindDleq, BlindSignature, BlindedOutput, Keyset},
    lnurl::{self, PayPolicy, PayRoutes},
    payment::{JournalRecord, PaymentStore},
    provider::{ClaimReply, ClaimRequest, QuoteReply, QuoteRequest, StatusReply},
    publication::{PublicationKey, PublicationKind, Publisher},
    quote::{Mint, ProviderError, QuoteService, RecoveryJournal, quote_commitment},
    recovery::{self, RecoveryReceiver},
    relay::RelaySink,
};
use futures_util::stream::{self, StreamExt};
use lightning_invoice::{Currency, InvoiceBuilder, PaymentSecret};
use nostr::JsonUtil;
use secp256k1::{Keypair, PublicKey, SECP256K1, Scalar, SecretKey};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use url::Url;
use uuid::Uuid;

const LOCKED: &str = include_str!("../tests/fixtures/android-locked.txt");
const ORIGIN: &str = "https://capacity.example.com/";
const MINT: &str = "https://mint.example.com/";
const RELAY: &str = "wss://relay.example.com";

struct FixtureMint {
    invoices: Mutex<HashMap<Uuid, String>>,
    lightning_key: bitcoin_secp::SecretKey,
    ecash_key: SecretKey,
}

impl FixtureMint {
    fn new() -> Self {
        Self {
            invoices: Mutex::new(HashMap::new()),
            lightning_key: bitcoin_secp::SecretKey::from_slice(&[33; 32]).unwrap(),
            ecash_key: SecretKey::from_byte_array([44; 32]).unwrap(),
        }
    }

    fn lightning_public_key(&self) -> PublicKey {
        let bytes = self
            .lightning_key
            .public_key(&bitcoin_secp::Secp256k1::new())
            .serialize();
        PublicKey::from_slice(&bytes).unwrap()
    }
}

impl Mint for FixtureMint {
    async fn keyset(&self, _: Option<&str>) -> Result<Keyset, ProviderError> {
        let key = self.ecash_key.public_key(SECP256K1);
        Ok(Keyset {
            id: "009aa77b12345678".to_owned(),
            input_fee_ppk: 100,
            denominations: BTreeMap::from([(1, key), (2, key), (4, key), (8, key)]),
        })
    }

    async fn create(&self, input: &QuoteRequest) -> Result<QuoteReply, ProviderError> {
        tokio::time::sleep(Duration::from_millis(2)).await;
        let hash = sha256::Hash::hash(input.operation.as_bytes());
        let context = bitcoin_secp::Secp256k1::new();
        let invoice = InvoiceBuilder::new(Currency::Bitcoin)
            .description_hash(input.description_hash.parse().unwrap())
            .payment_hash(hash)
            .payment_secret(PaymentSecret(
                Sha256::digest(input.operation.as_bytes()).into(),
            ))
            .duration_since_epoch(Duration::from_secs(clock()))
            .expiry_time(Duration::from_secs(600))
            .min_final_cltv_expiry_delta(18)
            .amount_milli_satoshis(input.amount_sat * 1000)
            .build_signed(|msg| context.sign_ecdsa_recoverable(msg, &self.lightning_key))
            .unwrap()
            .to_string();
        let invoice = self
            .invoices
            .lock()
            .unwrap()
            .entry(input.operation)
            .or_insert(invoice)
            .clone();
        Ok(QuoteReply {
            operation: input.operation,
            quote: format!("cas-{}", input.operation),
            request: invoice,
            payment_hash: hash.to_string(),
            claim_pubkey: input.claim_pubkey.clone(),
            commitment: quote_commitment(input)?,
        })
    }

    async fn status(&self, operation: Uuid) -> Result<StatusReply, ProviderError> {
        tokio::time::sleep(Duration::from_millis(2)).await;
        let settled = self.invoices.lock().unwrap().contains_key(&operation);
        Ok(StatusReply {
            operation,
            quote: format!("cas-{operation}"),
            payment_hash: sha256::Hash::hash(operation.as_bytes()).to_string(),
            settled,
            settled_at: settled.then(clock),
        })
    }

    async fn restore(&self, _: Uuid, _: &[BlindedOutput]) -> Result<ClaimReply, ProviderError> {
        Ok(ClaimReply {
            outputs: Vec::new(),
            signatures: Vec::new(),
        })
    }

    async fn issue(
        &self,
        _: Uuid,
        request: &ClaimRequest<'_>,
    ) -> Result<ClaimReply, ProviderError> {
        tokio::time::sleep(Duration::from_millis(2)).await;
        let signatures = request
            .outputs
            .iter()
            .map(|out| synthetic_promise(out, self.ecash_key))
            .collect();
        Ok(ClaimReply {
            outputs: request.outputs.to_vec(),
            signatures,
        })
    }
}

fn synthetic_promise(out: &BlindedOutput, key: SecretKey) -> BlindSignature {
    let blinded: PublicKey = out.blinded.parse().unwrap();
    let signed = blinded.mul_tweak(SECP256K1, &Scalar::from(key)).unwrap();
    let nonce = loop {
        if let Ok(key) = SecretKey::from_byte_array(rand::random()) {
            break key;
        }
    };
    let r1 = nonce.public_key(SECP256K1);
    let r2 = blinded.mul_tweak(SECP256K1, &Scalar::from(nonce)).unwrap();
    let mut hash = Sha256::new();
    for point in [r1, r2, key.public_key(SECP256K1), signed] {
        hash.update(hex::encode(point.serialize_uncompressed()).as_bytes());
    }
    let e = SecretKey::from_byte_array(hash.finalize().into()).unwrap();
    let s = nonce
        .add_tweak(&Scalar::from(key.mul_tweak(&Scalar::from(e)).unwrap()))
        .unwrap();
    BlindSignature {
        amount: out.amount,
        id: out.id.clone(),
        signed: signed.to_string(),
        dleq: BlindDleq {
            e: e.display_secret().to_string(),
            s: s.display_secret().to_string(),
        },
    }
}

struct DiskJournal {
    router: axum::Router,
    token: String,
}

impl RecoveryJournal for DiskJournal {
    async fn persist(&self, record: &JournalRecord) -> Result<[u8; 32], ProviderError> {
        let response = self
            .router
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
        if !response.status().is_success() {
            return Err(ProviderError::Unavailable);
        }
        let bytes = to_bytes(response.into_body(), 4096)
            .await
            .map_err(|_| ProviderError::Malformed)?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| ProviderError::Malformed)?;
        let mut digest = [0; 32];
        hex::decode_to_slice(
            value["digest"].as_str().ok_or(ProviderError::Malformed)?,
            &mut digest,
        )
        .map_err(|_| ProviderError::Malformed)?;
        Ok(digest)
    }
}

#[derive(Clone, Default)]
struct FixtureRelay {
    accepts: Arc<AtomicBool>,
    frames: Arc<AtomicU64>,
    bytes: Arc<AtomicU64>,
}

impl RelaySink for FixtureRelay {
    async fn publish(&self, _: &Url, event: &nostr::Event) -> bool {
        self.frames.fetch_add(1, Ordering::Relaxed);
        self.bytes
            .fetch_add(event.as_json().len() as u64, Ordering::Relaxed);
        self.accepts.load(Ordering::Relaxed)
    }
}

#[derive(Serialize)]
struct Phase {
    workload: &'static str,
    concurrency: usize,
    count: usize,
    succeeded: usize,
    errors: usize,
    samples_ms: Vec<f64>,
    elapsed_seconds: f64,
}

fn clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn mark(phase: &str) {
    use std::io::Write;
    let path =
        std::env::var_os("CAS_CAPACITY_PHASE").expect("phase file is supplied by isolated runner");
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .unwrap();
    writeln!(
        file,
        "{} {}",
        phase,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis()
    )
    .unwrap();
}

async fn load(
    app: &axum::Router,
    names: &[String],
    scenario: &'static str,
    count: usize,
    concurrency: usize,
) -> Phase {
    mark(scenario);
    let start = Instant::now();
    let results = stream::iter((0..count).map(|index| {
        let router = app.clone();
        let path = format!(
            "/lnurlp/{}/callback?amount=15000",
            names[index % names.len()]
        );
        async move {
            let begin = Instant::now();
            let response = router
                .oneshot(Request::get(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let raw = to_bytes(response.into_body(), 16_384).await.unwrap();
            let succeeded = serde_json::from_slice::<Value>(&raw).unwrap()["pr"]
                .as_str()
                .is_some();
            (begin.elapsed().as_secs_f64() * 1000.0, succeeded)
        }
    }))
    .buffer_unordered(concurrency)
    .collect::<Vec<_>>()
    .await;
    let succeeded = results.iter().filter(|(_, ok)| *ok).count();
    Phase {
        workload: scenario,
        concurrency,
        count,
        succeeded,
        errors: count - succeeded,
        samples_ms: results.into_iter().map(|(ms, _)| ms).collect(),
        elapsed_seconds: start.elapsed().as_secs_f64(),
    }
}

async fn enroll(service: &Enrollment, count: u8) -> Vec<String> {
    let mut addresses = Vec::new();
    for index in 1..=count {
        let key = SecretKey::from_byte_array([index; 32]).unwrap();
        let signer = Keypair::from_secret_key(SECP256K1, &key);
        let owner = signer.x_only_public_key().0.to_string();
        let url = service.start_challenge().await.unwrap();
        let nonce = url
            .query_pairs()
            .find(|(param, _)| param == "challenge")
            .unwrap()
            .1;
        let body = serde_json::to_vec(&json!({"wallet_request": LOCKED.trim(),
            "expected_version": 0, "disclose_direct_request": false}))
        .unwrap();
        let tags = vec![
            vec!["u".to_owned(), url.to_string()],
            vec!["method".to_owned(), "POST".to_owned()],
            vec!["payload".to_owned(), hex::encode(Sha256::digest(&body))],
        ];
        let time = clock();
        let canonical = serde_json::to_vec(&(0, &owner, time, 27235, &tags, "")).unwrap();
        let digest: [u8; 32] = Sha256::digest(canonical).into();
        let signature = SECP256K1.sign_schnorr_no_aux_rand(&digest, &signer);
        let signed = serde_json::to_vec(&json!({
            "id": hex::encode(digest), "pubkey": owner, "created_at": time, "kind": 27235,
            "tags": tags, "content": "", "sig": signature.to_string(),
        }))
        .unwrap();
        let authorization = format!("Nostr {}", STANDARD.encode(signed));
        let entry = service
            .apply_route(&nonce, &authorization, &body, time)
            .await
            .unwrap();
        addresses.push(entry.name);
    }
    addresses
}

async fn drain(workload: &'static str, mut action: impl AsyncFnMut() -> bool) -> Phase {
    mark(workload);
    let start = Instant::now();
    let mut measurements = Vec::new();
    for _ in 0..4096 {
        let begin = Instant::now();
        if !action().await {
            return Phase {
                workload,
                concurrency: 1,
                count: measurements.len(),
                succeeded: measurements.len(),
                errors: 0,
                samples_ms: measurements,
                elapsed_seconds: start.elapsed().as_secs_f64(),
            };
        }
        measurements.push(begin.elapsed().as_secs_f64() * 1000.0);
    }
    panic!("fixture drain exceeded bounded workload");
}

#[tokio::main(worker_threads = 4)]
async fn main() {
    // The shell runner creates the socket, database, and credential-free fixture.
    let db_url =
        std::env::var("CAS_CAPACITY_DATABASE").expect("pass a disposable Unix socket database");
    assert!(db_url.starts_with("postgresql://cas_test@localhost/postgres?host=/tmp/"));
    let db = PgPoolOptions::new()
        .max_connections(8)
        .connect(&db_url)
        .await
        .unwrap();
    run(db).await;
}

async fn run(db: PgPool) {
    let handoff = [77; 32];
    let origin: Url = ORIGIN.parse().unwrap();
    let relays = vec![RELAY.parse().unwrap()];
    let enrollment = Arc::new(
        Enrollment::new(
            db.clone(),
            origin.clone(),
            MINT.parse().unwrap(),
            relays.clone(),
            "capacity-route".to_owned(),
            &[56; 32],
        )
        .unwrap(),
    );
    mark("idle");
    tokio::time::sleep(Duration::from_secs(3)).await;
    mark("enrollment");
    let before_users: i64 = sqlx::query_scalar("SELECT pg_database_size(current_database())")
        .fetch_one(&db)
        .await
        .unwrap();
    let enrollment_start = Instant::now();
    let addresses = enroll(&enrollment, 16).await;
    let after_users: i64 = sqlx::query_scalar("SELECT pg_database_size(current_database())")
        .fetch_one(&db)
        .await
        .unwrap();
    let enrollment_seconds = enrollment_start.elapsed().as_secs_f64();

    let store = PaymentStore::new(
        db.clone(),
        enrollment,
        "capacity-journal".to_owned(),
        &[61; 32],
    )
    .unwrap()
    .with_publication(
        PublicationKey::new(PublicationKind::Delivery, &handoff).unwrap(),
        None,
    )
    .unwrap();
    let token = hex::encode(rand::random::<[u8; 32]>());
    let root = std::env::var_os("CAS_CAPACITY_JOURNAL").expect("isolated recovery directory");
    let receiver = RecoveryReceiver::new(root.into(), &token).unwrap();
    let journal = DiskJournal {
        router: recovery::router(Arc::new(receiver)),
        token,
    };
    let mint = FixtureMint::new();
    let lightning_key = mint.lightning_public_key();
    let claimant = QuoteService::new(store, mint, journal, Currency::Bitcoin, lightning_key, 900);
    let policy = PayPolicy::new(origin, 2000, 50_000, None).unwrap();
    let routes = Arc::new(PayRoutes::new(policy, claimant));
    let app = lnurl::router(routes.clone());
    let steady = load(&app, &addresses, "steady_quotes", 32, 2).await;
    let burst = load(&app, &addresses, "burst_quotes", 96, 8).await;
    let overload = load(&app, &addresses, "overload_quotes", 128, 24).await;
    let paid = steady.succeeded + burst.succeeded + overload.succeeded;
    assert!(paid >= 32);

    let settling = drain("settlement_batches", async || {
        let (count, failures) = routes.claimant.poll(8).await.unwrap();
        assert_eq!(failures, 0);
        count > 0
    })
    .await;
    let issuance = drain("verified_issuance", async || {
        routes.claimant.issue_one().await.unwrap()
    })
    .await;
    assert_eq!(issuance.succeeded, paid);

    let relay = FixtureRelay::default();
    let worker = Publisher::new(
        db.clone(),
        "capacity.example.com".to_owned(),
        PublicationKey::new(PublicationKind::Delivery, &handoff).unwrap(),
        nostr::Keys::generate(),
        relays,
        relay.clone(),
    )
    .unwrap();
    let offline_frames = drain("relay_refusal", async || worker.run_one().await.unwrap()).await;
    assert_eq!(offline_frames.succeeded, paid);
    sqlx::query("UPDATE personal_payment_job SET next_attempt_at = clock_timestamp() WHERE finished_at IS NULL")
        .execute(&db).await.unwrap();
    sqlx::query("UPDATE personal_publication_relay SET next_attempt_at = clock_timestamp() WHERE acknowledged_at IS NULL")
        .execute(&db).await.unwrap();
    relay.accepts.store(true, Ordering::Relaxed);
    let catch_up = drain("delivery_catch_up", async || {
        worker.run_one().await.unwrap()
    })
    .await;
    assert_eq!(catch_up.succeeded, paid);
    mark("complete");
    println!(
        "{}",
        json!({
            "enrollment": {"count": addresses.len(), "elapsed_seconds": enrollment_seconds, "database_growth_bytes": after_users.saturating_sub(before_users)},
            "successful_payments": paid,
            "phases": [steady, burst, overload, settling, issuance, offline_frames, catch_up],
            "relay": {"frames": relay.frames.load(Ordering::Relaxed), "encoded_event_bytes": relay.bytes.load(Ordering::Relaxed)}
        })
    );
}
