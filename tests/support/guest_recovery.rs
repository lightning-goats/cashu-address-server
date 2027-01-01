//! Native admission and recovery. All credentials, wallets and funds are temporary.
use super::*;
use cashu_address_server::guest::Guest;
use reqwest::StatusCode;
use std::sync::atomic::{AtomicU8, Ordering};

const DOMAIN: &str = "addresses.example.com";
const FIRST: &str = "fixture-one";
const SECOND: &str = "fixture-two";

fn owner_key(owner: &Keys) -> XOnlyPublicKey {
    owner.public_key().to_hex().parse().unwrap()
}

fn relays() -> Vec<Url> {
    vec![RELAY.parse().unwrap(), REPLACEMENT_RELAY.parse().unwrap()]
}

fn delivery() -> PublicationKey {
    PublicationKey::new(PublicationKind::Delivery, &[40; 32]).unwrap()
}

fn receipt() -> PublicationKey {
    PublicationKey::new(PublicationKind::Receipt, &[41; 32]).unwrap()
}

struct Fixture<'a> {
    root: &'a Path,
    first: Keys,
    second: Keys,
    signer: Keys,
    since: i64,
    consent: Guest,
    edge: String,
    mint: PrivateHttp,
    journal: PrivateHttp,
    lookup: PrivateHttp,
    invoice_key: secp256k1::PublicKey,
    fault: Arc<AtomicU8>,
}

// Query real NUT-07 states, with explicit error, incomplete, pending and split controls.
struct States(FixtureProofStatus, Arc<AtomicU8>);
impl ProofStatus for States {
    async fn states(
        &self,
        mint: &Url,
        ids: &[String],
    ) -> Result<BTreeMap<String, SpendState>, ObservingError> {
        let mut states = self.0.states(mint, ids).await?;
        match self.1.load(Ordering::Relaxed) {
            1 => return Err(ObservingError),
            2 => {
                states.pop_first();
            }
            3 => *states.values_mut().next().unwrap() = SpendState::Pending,
            4 => *states.values_mut().next().unwrap() = SpendState::Spent,
            _ => {}
        }
        Ok(states)
    }
}

impl Fixture<'_> {
    fn enrollment(&self, db: PgPool, key: u8) -> Arc<Enrollment> {
        Arc::new(
            Enrollment::new(
                db,
                ORIGIN.parse().unwrap(),
                MINT.parse().unwrap(),
                relays(),
                "fixture".into(),
                &[key; 32],
            )
            .unwrap()
            .with_fixed_free(&self.first.public_key().to_hex(), FIRST.into())
            .unwrap()
            .with_guest(self.consent.clone())
            .unwrap(),
        )
    }

    async fn store(&self, pool: &PgPool, key: u8) -> PaymentStore {
        let db = role_pool(pool, "cas_claimant").await;
        PaymentStore::new(
            db.clone(),
            self.enrollment(db, key),
            "fixture".into(),
            &[23; 32],
        )
        .unwrap()
        .with_publication(delivery(), Some((receipt(), owner_key(&self.signer))))
        .unwrap()
    }

    fn claimant(&self, store: PaymentStore) -> QuoteService<PrivateHttp, PrivateHttp> {
        QuoteService::new(
            store,
            self.mint.clone(),
            self.journal.clone(),
            Currency::Bitcoin,
            self.invoice_key,
            1000,
        )
    }

    fn policy(&self) -> MintInvoicePolicy {
        MintInvoicePolicy {
            signer: self.invoice_key,
            currency: Currency::Bitcoin,
            now: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs(),
            max_lifetime: 1000,
        }
    }

    fn client(&self, last: u8) -> reqwest::Client {
        reqwest::Client::builder()
            .tls_backend_rustls()
            .no_proxy()
            .local_address(std::net::IpAddr::from([127, 0, 0, last]))
            .timeout(Duration::from_secs(8))
            .resolve(DOMAIN, "127.0.0.1:0".parse().unwrap())
            .tls_certs_only([reqwest::Certificate::from_pem(
                &fs::read(self.root.join("ca.crt")).unwrap(),
            )
            .unwrap()])
            .https_only(true)
            .build()
            .unwrap()
    }

    async fn start_inbox(&self, pool: &PgPool) -> tokio::task::JoinHandle<()> {
        let path = self.root.join("inbox.sock");
        if path.exists() {
            fs::remove_file(&path).unwrap();
        }
        let status = FixtureProofStatus(
            cashu_address_server::http_client::builder()
                .no_proxy()
                .unix_socket(self.root.join("mint.sock"))
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap(),
        );
        let db = role_pool(pool, "cas_inbox").await;
        assert_denied(&db, "SELECT invoice FROM personal_payment").await;
        assert_denied(&db, "SELECT encrypted_proofs FROM personal_issuance").await;
        assert_denied(&db, "UPDATE personal_payment SET guest_admitted_us=0").await;
        let router = Inbox::router_for_pilot(
            db,
            ORIGIN.parse().unwrap(),
            delivery(),
            States(status, self.fault.clone()),
            relays(),
            Some(owner_key(&self.first)),
            None,
            Some(self.consent.clone()),
        )
        .unwrap();
        serve(&path, router)
    }

    async fn bind(
        &self,
        owner: &Keys,
        alias: &str,
        spending: &SecretKey,
        previous: i64,
        ip: u8,
    ) -> StatusCode {
        let client = self.client(ip);
        let response = signed_post_response(
            &client,
            &self.edge,
            owner,
            client.post(format!("{}/api/v1/account/challenge", self.edge)),
            json!({"wallet_request":wallet_request(&Keys::generate(),spending,"guest-fixture"),
                   "expected_version":previous, "expected_address":format!("{alias}@{DOMAIN}"),
                   "disclose_direct_request":false})
            .to_string(),
            None,
        )
        .await;
        let code = response.status();
        if code.is_success() {
            let data: Value = response.json().await.unwrap();
            assert_eq!(data["address"], format!("{alias}@{DOMAIN}"));
            assert_eq!(data["route_version"], previous + 1);
        }
        code
    }

    fn record(&self, op: uuid::Uuid) -> JournalRecord {
        recovery::read_exported_record(&self.root.join("journal").join(format!("{op}.json")))
            .unwrap()
    }

    async fn restore(&self, store: &PaymentStore, record: JournalRecord) -> Result<(), QuoteError> {
        recover_record(store, &self.lookup, record, self.policy()).await
    }

    async fn read(&self, ip: u8, owner: &Keys, op: uuid::Uuid, status: StatusCode) -> Vec<Value> {
        let r = export_payment(&self.client(ip), &self.edge, owner, &json!(op)).await;
        assert_eq!(r.status(), status);
        assert_eq!(r.headers()["cache-control"], "no-store");
        let payload: Value = r.json().await.unwrap();
        if status == StatusCode::OK {
            return exported_proofs(&payload, 15);
        }
        assert!(payload.get("token").is_none());
        vec![]
    }

    async fn reject_bad_evidence(&self, pool: &PgPool, op: uuid::Uuid) {
        let wrong_key = self.store(pool, 43).await;
        assert!(self.restore(&wrong_key, self.record(op)).await.is_err());
        let store = self.store(pool, 42).await;
        let mut damaged = self.record(op);
        damaged.ciphertext[0] ^= 1;
        assert!(self.restore(&store, damaged).await.is_err());
        for case in 0..7 {
            // Even an otherwise authentic but unsupported history may not be reinterpreted.
            let mut record = self.record(op);
            let mut aad = b"cas-personal-payment-capsule-v1".to_vec();
            aad.extend(op.as_bytes());
            aad.extend(record.key_id.as_bytes());
            (record.nonce, record.ciphertext) =
                revise_fixture_capsule(23, &aad, &record.nonce, &record.ciphertext, |value| {
                    match case {
                        0 => {
                            value.as_object_mut().unwrap().remove("guest");
                        }
                        1 => value["guest"]["since"] = json!(self.since + 1),
                        2 => value["guest"]["admitted_us"] = json!(self.since * 1_000_000 - 1),
                        3 => value["guest"]["version"] = json!(2),
                        4 => value["name"] = json!(FIRST),
                        5 => value["owner"] = json!(self.first.public_key().to_bytes()),
                        _ => value["route_version"] = json!(2),
                    }
                });
            assert!(
                self.restore(&store, record).await.is_err(),
                "accepted altered case {case}"
            );
        }
        assert_eq!(
            count(pool, "SELECT count(*) FROM personal_payment").await,
            0
        );
    }

    async fn replay(&self, pool: &PgPool, ops: &[(uuid::Uuid, i64)], attempt_missing: bool) {
        let store = self.store(pool, 42).await;
        for (op, _) in ops {
            for _ in 0..2 {
                self.restore(&store, self.record(*op)).await.unwrap();
            }
        }
        let worker = self.claimant(store);
        if attempt_missing {
            fs::write(self.root.join("restore-missing"), "").unwrap();
            assert_eq!(
                worker.issue_one().await,
                Err(QuoteError::Payment(PaymentError::Durability))
            );
            assert_eq!(
                count(pool, "SELECT count(*) FROM personal_issuance").await,
                0
            );
            fs::remove_file(self.root.join("restore-missing")).unwrap();
            sqlx::query("UPDATE personal_payment_job SET next_attempt_at=clock_timestamp() WHERE kind='issue'")
                .execute(pool).await.unwrap();
        }
        for _ in ops {
            assert!(worker.issue_one().await.unwrap());
        }
        assert!(!worker.issue_one().await.unwrap());
        drop(worker);
        let reopened = self.store(pool, 42).await;
        for (op, _) in ops {
            self.restore(&reopened, self.record(*op)).await.unwrap();
        }
        assert!(!self.claimant(reopened).issue_one().await.unwrap());
        let recovered:Vec<(uuid::Uuid,i64)> = sqlx::query_as(
            "SELECT operation, guest_admitted_us FROM personal_payment
             WHERE restore_only AND route_version=1 AND delivery_admitted_at IS NULL AND paid_at IS NOT NULL
             ORDER BY operation").fetch_all(pool).await.unwrap();
        assert!(ops == recovered.as_slice());
        assert_eq!(
            count(pool, "SELECT count(*) FROM personal_issuance").await,
            2
        );
        assert_eq!(
            count(
                pool,
                "SELECT count(*) FROM owner_payment_inbox WHERE automatic_admitted_at IS NOT NULL"
            )
            .await,
            0
        );
        assert_eq!(count(pool,"SELECT count(*) FROM personal_payment_job WHERE kind IN ('private_delivery','zap_receipt')
                             AND next_attempt_at='infinity'").await,3);
        assert_eq!(
            count(
                pool,
                "SELECT count(*) FROM personal_delivery_observation
                             WHERE next_observation_at='infinity' AND refresh_after='infinity'"
            )
            .await,
            2
        );
        let events = FixtureRelay::default();
        let publisher = Publisher::new(
            role_pool(pool, "cas_delivery").await,
            DOMAIN.into(),
            delivery(),
            Keys::generate(),
            relays(),
            events.clone(),
        )
        .unwrap();
        assert!(!publisher.run_one().await.unwrap());
        let signer = Publisher::new(
            role_pool(pool, "cas_signer").await,
            DOMAIN.into(),
            receipt(),
            self.signer.clone(),
            relays(),
            events.clone(),
        )
        .unwrap();
        assert!(!signer.run_one().await.unwrap());
        assert!(events.received.lock().unwrap().is_empty());
    }
}

fn serve(path: &Path, router: axum::Router) -> tokio::task::JoinHandle<()> {
    let listener = UnixListener::bind(path).unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() })
}

async fn count(pool: &PgPool, statement: &'static str) -> i64 {
    sqlx::query_scalar(statement).fetch_one(pool).await.unwrap()
}

fn history(action: &str) {
    assert!(
        Command::new(std::env::var_os("CAS_TEST_PYTHON").unwrap())
            .args([
                "-IB",
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tools/protocol-harness/guest_fixture.py"
                ),
                action
            ])
            .status()
            .unwrap()
            .success()
    );
}

pub(super) async fn run(
    root: &Path,
    database: &str,
    pool: &PgPool,
    mint: PrivateHttp,
    lookup: PrivateHttp,
    journal: PrivateHttp,
    invoice_key: secp256k1::PublicKey,
) {
    let first = Keys::generate();
    let second = Keys::generate();
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        - 1;
    let f = Fixture {
        root,
        consent: Guest::new(
            owner_key(&first),
            FIRST.into(),
            owner_key(&second),
            SECOND.into(),
            since,
        )
        .unwrap(),
        first,
        second,
        since,
        signer: Keys::generate(),
        mint,
        lookup,
        journal,
        invoice_key,
        edge: std::env::var("CAS_TEST_NATIVE_EDGE")
            .unwrap()
            .replace("127.0.0.1", DOMAIN),
        fault: Arc::new(AtomicU8::new(0)),
    };
    let key = |n| SecretKey::from_secret_bytes([n; 32]).unwrap();
    let pause = root.join("admission-hold");
    let policy = PayPolicy::new(
        ORIGIN.parse().unwrap(),
        MIN_MSAT,
        MAX_MSAT,
        Some(ZapPolicy {
            receipt_key: owner_key(&f.signer),
            receipt_relays: relays(),
        }),
    )
    .unwrap();
    let routes = Arc::new(
        PayRoutes::new(policy, f.claimant(f.store(pool, 42).await))
            .with_admission_pause_file(pause.clone())
            .unwrap(),
    );
    let claimant = root.join("claimant.sock");
    let service = serve(&claimant, lnurl::router(routes.clone()));
    let inbox_task = f.start_inbox(pool).await;
    let web_db = role_pool(pool, "cas_web").await;
    let edge = serve(
        &root.join("edge.sock"),
        web::router(Some(f.enrollment(web_db.clone(), 42)))
            .merge(lnurl::edge_router(&claimant).unwrap())
            .merge(inbox::edge_router(&root.join("inbox.sock")).unwrap()),
    );
    assert!(f.bind(&f.first, FIRST, &key(30), 0, 1).await.is_success());
    let before = restore_enrollment_snapshot(root, database, pool).await;
    assert!(apply_role_grants(&before));
    assert_eq!(
        f.bind(&Keys::generate(), SECOND, &key(31), 0, 2).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        f.bind(&f.second, FIRST, &key(31), 0, 2).await,
        StatusCode::UNAUTHORIZED
    );
    assert!(f.bind(&f.second, SECOND, &key(31), 0, 2).await.is_success());
    let bound = enrollment_checkpoint(root, database, pool, "bound").await;
    assert!(apply_role_grants(&bound));
    let client = f.client(3);
    let url = |name: &str| format!("{}/lnurlp/{name}/callback", f.edge);
    fs::write(&pause, "").unwrap();
    assert_eq!(
        json_response(client.get(url(SECOND)).query(&[("amount", "15000")])).await["status"],
        "ERROR"
    );
    assert_eq!(
        count(pool, "SELECT count(*) FROM personal_payment").await,
        0
    );
    fs::remove_file(&pause).unwrap();
    let zap = serde_json::to_string(&event(
        &Keys::generate(),
        Kind::ZapRequest,
        &[
            &["p", &f.second.public_key().to_hex()],
            &["P", &f.signer.public_key().to_hex()],
            &["amount", "15000"],
            &["relays", RELAY],
        ],
    ))
    .unwrap();
    let mut hashes = vec![];
    for (name, request) in [(FIRST, None), (SECOND, None), (SECOND, Some(zap.as_str()))] {
        let info = json_response(client.get(format!("{}/.well-known/lnurlp/{name}", f.edge))).await;
        assert_eq!(info["tag"], "payRequest");
        hashes.push(
            payment_invoice(client.get(url(name)), ZAP_MSAT, request)
                .await
                .1,
        );
    }
    fs::write(&pause, "").unwrap();
    assert!(f.bind(&f.second, SECOND, &key(32), 1, 4).await.is_success());
    history("capture");
    fs::write(root.join("settlement"), hashes.join("\n")).unwrap();
    assert_eq!(routes.claimant.poll(8).await.unwrap(), (3, 0));
    for _ in 0..3 {
        assert!(routes.claimant.issue_one().await.unwrap());
    }
    assert!(!routes.claimant.issue_one().await.unwrap());
    assert_eq!(
        count(
            pool,
            "SELECT count(*) FROM owner_payment_inbox WHERE automatic_admitted_at IS NOT NULL"
        )
        .await,
        1
    );
    let ops: Vec<(uuid::Uuid, i64)> = sqlx::query_as(
        "SELECT operation,guest_admitted_us FROM personal_payment WHERE guest_since IS NOT NULL
         AND delivery_admitted_at IS NULL AND route_version=1 ORDER BY operation",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(ops.len(), 2);
    let incumbent: uuid::Uuid =
        sqlx::query_scalar("SELECT operation FROM personal_payment WHERE guest_since IS NULL")
            .fetch_one(pool)
            .await
            .unwrap();
    let list = list_payments(&f.client(5), &f.edge, &f.second).await;
    assert_eq!(list["payments"].as_array().unwrap().len(), 2);
    assert_eq!(list["retarget_enabled"], false);
    assert_eq!(
        list_payments(&f.client(5), &f.edge, &f.first).await["payments"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    f.read(5, &f.second, incumbent, StatusCode::NOT_FOUND).await;
    let mut original = vec![];
    for (op, _) in &ops {
        f.read(6, &f.first, *op, StatusCode::NOT_FOUND).await;
        original.push(f.read(7, &f.second, *op, StatusCode::OK).await);
    }
    // Preserve the earlier state and terminate the original handlers before replay.
    for task in [inbox_task, edge, service] {
        task.abort();
        let _ = task.await;
    }
    drop(routes);
    web_db.close().await;
    let old = f.store(&before, 42).await;
    assert!(f.restore(&old, f.record(ops[0].0)).await.is_err());
    assert_eq!(
        count(&before, "SELECT count(*) FROM personal_payment").await,
        0
    );
    history("restore");
    assert_eq!(count(&before, "SELECT count(*) FROM wallet_route").await, 3);
    assert_eq!(
        count(&before, "SELECT count(*) FROM address WHERE active").await,
        1
    );
    assert_eq!(
        count(&before, "SELECT count(*) FROM direct_cashu_consent").await,
        0
    );
    assert!(
        sqlx::query(
            "UPDATE address SET owner=(SELECT owner FROM address WHERE guest_since IS NULL)
        WHERE guest_since IS NOT NULL"
        )
        .execute(&before)
        .await
        .is_err()
    );
    assert!(
        sqlx::query("UPDATE address SET guest_since=NULL WHERE guest_since IS NOT NULL")
            .execute(&before)
            .await
            .is_err()
    );
    f.reject_bad_evidence(&before, ops[0].0).await;
    f.replay(&bound, &ops, false).await;
    f.replay(&before, &ops, true).await;
    let path = root.join("edge.sock");
    fs::remove_file(&path).unwrap();
    let _recovery_edge = serve(&path, inbox::edge_router(&root.join("inbox.sock")).unwrap());
    let task = f.start_inbox(&bound).await;
    for (i, (op, _)) in ops.iter().enumerate() {
        assert!(f.read(8, &f.second, *op, StatusCode::OK).await == original[i]);
    }
    task.abort();
    let _ = task.await;
    let _task = f.start_inbox(&before).await;
    // A conflicting projection cannot redirect a valid encrypted handoff,
    // even to another legitimate route of the very same guest.
    sqlx::query("UPDATE personal_payment SET route_version=2 WHERE operation=$1")
        .bind(ops[0].0)
        .execute(&before)
        .await
        .unwrap();
    f.read(21, &f.second, ops[0].0, StatusCode::SERVICE_UNAVAILABLE)
        .await;
    assert!(f.restore(&old, f.record(ops[0].0)).await.is_err());
    sqlx::query("UPDATE personal_payment SET route_version=1 WHERE operation=$1")
        .bind(ops[0].0)
        .execute(&before)
        .await
        .unwrap();
    // Simulate upgrading an old database containing an unwitnessed delivery.
    // Only the fixture database owner can bypass the admission trigger.
    let mut legacy = before.begin().await.unwrap();
    sqlx::query("ALTER TABLE personal_payment DISABLE TRIGGER consistent_guest_admission")
        .execute(&mut *legacy)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE personal_payment SET guest_since=NULL,guest_admitted_us=NULL WHERE operation=$1",
    )
    .bind(ops[0].0)
    .execute(&mut *legacy)
    .await
    .unwrap();
    sqlx::query("ALTER TABLE personal_payment ENABLE TRIGGER consistent_guest_admission")
        .execute(&mut *legacy)
        .await
        .unwrap();
    legacy.commit().await.unwrap();
    f.read(21, &f.second, ops[0].0, StatusCode::NOT_FOUND).await;
    assert!(f.restore(&old, f.record(ops[0].0)).await.is_err());
    assert_eq!(
        list_payments(&f.client(21), &f.edge, &f.second).await["payments"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let mut original_record = before.begin().await.unwrap();
    sqlx::query("ALTER TABLE personal_payment DISABLE TRIGGER consistent_guest_admission")
        .execute(&mut *original_record)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE personal_payment SET guest_since=$1,guest_admitted_us=$2 WHERE operation=$3",
    )
    .bind(since)
    .bind(ops[0].1)
    .bind(ops[0].0)
    .execute(&mut *original_record)
    .await
    .unwrap();
    sqlx::query("ALTER TABLE personal_payment ENABLE TRIGGER consistent_guest_admission")
        .execute(&mut *original_record)
        .await
        .unwrap();
    original_record.commit().await.unwrap();
    let list = list_payments(&f.client(9), &f.edge, &f.second).await;
    assert_eq!(list["payments"].as_array().unwrap().len(), 2);
    let outsider = Keys::generate();
    f.read(9, &outsider, ops[0].0, StatusCode::UNAUTHORIZED)
        .await;
    f.read(9, &f.first, ops[0].0, StatusCode::NOT_FOUND).await;
    for fault in 1..=4 {
        f.fault.store(fault, Ordering::Relaxed);
        f.read(
            10 + fault,
            &f.second,
            ops[0].0,
            if fault <= 2 {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::CONFLICT
            },
        )
        .await;
    }
    f.fault.store(0, Ordering::Relaxed);
    let user = f.client(15);
    let retry = signed_post_response(
        &user,
        &f.edge,
        &f.second,
        user.post(format!("{}/api/v1/inbox/challenge", f.edge))
            .json(&json!({"action":"retry"})),
        json!({"operation":ops[0].0}).to_string(),
        None,
    )
    .await;
    assert_eq!(retry.status(), StatusCode::UNAUTHORIZED);
    for (i, (op, _)) in ops.into_iter().enumerate() {
        let ip = 16 + i as u8;
        // Lost HTTP reply and a new signed request must return the identical unspent proofs.
        for _ in 0..2 {
            assert!(f.read(ip, &f.second, op, StatusCode::OK).await == original[i]);
        }
        redeem_export(root, &original[i], &key(31), &key(32), 14);
        f.read(ip, &f.second, op, StatusCode::CONFLICT).await;
    }
    println!(
        "PASS HTTPS before binding + before admission, signed history, rotated guest ordinary + zap, unchanged incumbent, no automatic replay"
    );
    println!(
        "PASS original proofs twice exported, once spent each (15 -> 14 at positive rate), wrong key, pending, split, unavailable and replay refused"
    );
}
