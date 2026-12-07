use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use cashu_address_server::{
    membership::{
        Catalog, MemberError, MemberService, Merchant, MerchantCheckout, MerchantStatus,
        MerchantTerms, webhooks::Subscribe,
    },
    quote::ProviderError,
    webhook::{DestinationPolicy, Sender, SigningKey, WebhookRequest, WebhookTransport},
};
use lightning_invoice::Currency;
use ring::{
    rand::SystemRandom,
    signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

#[path = "support/roles.rs"]
mod roles;

struct NoMerchant;

impl Merchant for NoMerchant {
    async fn checkout(&self, _terms: &MerchantTerms) -> Result<MerchantCheckout, ProviderError> {
        Err(ProviderError::Unavailable)
    }

    async fn status(&self, _operation: Uuid) -> Result<MerchantStatus, ProviderError> {
        Err(ProviderError::Unavailable)
    }
}

#[derive(Clone, Default)]
struct Receiver {
    requests: Arc<Mutex<Vec<WebhookRequest>>>,
    accept: Arc<AtomicBool>,
}

impl WebhookTransport for Receiver {
    async fn post(&self, request: WebhookRequest) -> bool {
        self.requests.lock().unwrap().push(request);
        self.accept.load(Ordering::SeqCst)
    }
}

fn key() -> SigningKey {
    let der = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    SigningKey::load_der(der.as_ref()).unwrap()
}

fn verify(request: &WebhookRequest, key: &Value) {
    assert_eq!(request.key_id, key["key_id"].as_str().unwrap());
    let public = URL_SAFE_NO_PAD
        .decode(key["ed25519"].as_str().unwrap())
        .unwrap();
    let signature = URL_SAFE_NO_PAD.decode(&request.signature).unwrap();
    let signed = format!(
        "CAS-Webhook-V1\n{}\n{}\n{}",
        request.event_id, request.sent_unix, request.body
    );
    let verifier = UnparsedPublicKey::new(&ED25519, public);
    verifier.verify(signed.as_bytes(), &signature).unwrap();
    assert!(
        verifier
            .verify(format!("{signed} ").as_bytes(), &signature)
            .is_err()
    );
}

async fn settle(pool: &PgPool, owner: &[u8; 32], name: &str, amount_msat: i64) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO personal_payment
           (operation, domain, name, owner, route_version, mint, amount_msat, keyset_id, redemption_fee,
            description_hash, journal_key_id, journal_nonce, encrypted_capsule, journal_digest,
            journal_confirmed_at, quote_id, invoice, payment_hash, invoice_expires_at)
         VALUES ($1,'addresses.example.com',$2,$3,1,'https://mint.example.com',$4,'0011223344556677',0,
            decode(repeat('ff',32),'hex'),'fixture',decode(repeat('ee',12),'hex'),
            decode(repeat('00',32),'hex'),decode(repeat('11',32),'hex'),
            now(),$1::uuid::text,'fixture-invoice',sha256(uuid_send($1)),9999999999)",
    ).bind(id).bind(name).bind(owner.as_slice()).bind(amount_msat).execute(pool).await.unwrap();
    for _ in 0..2 {
        sqlx::query(
            "UPDATE personal_payment SET paid_at = coalesce(paid_at, now()) WHERE operation = $1",
        )
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    }
    id
}

#[sqlx::test]
async fn webhook_retries_keep_original_events_and_revocation_cancels_them(pool: PgPool) {
    const OWNER: [u8; 32] = [1; 32];
    const OTHER: [u8; 32] = [2; 32];
    sqlx::raw_sql(
        "INSERT INTO account (pubkey) VALUES (decode(repeat('01',32),'hex')), (decode(repeat('02',32),'hex'));
         INSERT INTO address (domain, name, owner, kind)
            VALUES ('addresses.example.com','free-name',decode(repeat('01',32),'hex'),'free'),
                   ('addresses.example.com','other-free',decode(repeat('02',32),'hex'),'free'),
                   ('addresses.example.com','campaign-drive',decode(repeat('01',32),'hex'),'alias');
         INSERT INTO wallet_route (owner,domain,version,key_id,nonce,encrypted_request)
            VALUES (decode(repeat('01',32),'hex'),'addresses.example.com',1,'fixture',
                    decode(repeat('22',12),'hex'),decode(repeat('11',32),'hex'));
         INSERT INTO creator_campaign (domain,name,owner)
            VALUES ('addresses.example.com','campaign-drive',decode(repeat('01',32),'hex'));
         INSERT INTO membership_term (owner,domain,plan,active_until,grace_until,alias_limit)
            SELECT pubkey,'addresses.example.com','creator',now()+interval '1 day',now()+interval '2 days',2 FROM account;",
    ).execute(&pool).await.unwrap();
    let packaged_roles = roles::apply_role_grants(&pool);
    let member_db = roles::role_pool(&pool, "cas_member").await;
    let webhook_db = roles::role_pool(&pool, "cas_webhook").await;
    let claimant_db = roles::role_pool(&pool, "cas_claimant").await;
    if packaged_roles {
        roles::assert_denied(&member_db, "SELECT body FROM creator_webhook_delivery").await;
        roles::assert_denied(&webhook_db, "SELECT invoice FROM personal_payment").await;
    }
    let catalog = |amount_sat| Catalog {
        admission_enabled: false,
        amount_sat,
        term_seconds: 86400,
        grace_seconds: 3600,
        alias_limit: 2,
        checkout_seconds: 900,
    };
    let policy = || DestinationPolicy::new("events.example.com").unwrap();
    let service = MemberService::new(
        member_db,
        "https://addresses.example.com/".parse().unwrap(),
        NoMerchant,
        catalog(1_000),
        "https://checkout.example.com/".parse().unwrap(),
        "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"
            .parse()
            .unwrap(),
        Currency::Bitcoin,
    )
    .unwrap()
    .with_creator(catalog(5_000))
    .unwrap()
    .with_webhooks(policy());

    let form = |share_amount| Subscribe {
        campaign: "campaign-drive".into(),
        destination: "https://events.example.com/settlements".into(),
        share_amount,
    };
    assert_eq!(
        service.subscribe_webhook(&OTHER, form(false)).await,
        Err(MemberError::Missing)
    );
    let first = service
        .subscribe_webhook(&OWNER, form(false))
        .await
        .unwrap();
    assert_eq!(
        service
            .subscribe_webhook(&OWNER, form(false))
            .await
            .unwrap(),
        first
    );
    let op = settle(&claimant_db, &OWNER, "campaign-drive", 50_000).await;
    settle(&claimant_db, &OWNER, "free-name", 60_000).await;
    let receiver = Receiver::default();
    let first_key = key();
    let first_public = serde_json::to_value(first_key.public_key()).unwrap();
    let sender = Sender::new(webhook_db.clone(), policy(), first_key, receiver.clone());
    let (one, two) = tokio::join!(sender.run_one(1_800_000_000), sender.run_one(1_800_000_000));
    assert_ne!(one.unwrap(), two.unwrap());
    {
        let requests = receiver.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        verify(&requests[0], &first_public);
        let body: Value = serde_json::from_str(&requests[0].body).unwrap();
        assert_eq!(body["type"], "payment.settled");
        assert_eq!(body.as_object().unwrap().len(), 4);
        assert!(!requests[0].body.contains(&op.to_string()));
    }
    let due = || async {
        sqlx::query(
            "UPDATE creator_webhook_delivery SET next_attempt_at = now() WHERE outcome IS NULL",
        )
        .execute(&pool)
        .await
        .unwrap()
    };
    due().await;
    receiver.accept.store(true, Ordering::SeqCst);
    let rotated_key = key();
    let rotated_public = serde_json::to_value(rotated_key.public_key()).unwrap();
    let rotated = Sender::new(webhook_db, policy(), rotated_key, receiver.clone());
    assert!(rotated.run_one(1_800_000_001).await.unwrap());
    {
        let requests = receiver.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].event_id, requests[1].event_id);
        assert_eq!(requests[0].body, requests[1].body);
        assert_ne!(requests[0].key_id, requests[1].key_id);
        verify(&requests[1], &rotated_public);
    }
    assert!(!rotated.run_one(1_800_000_002).await.unwrap());
    let status = serde_json::to_value(service.webhook_status(&OWNER).await.unwrap()).unwrap();
    assert_eq!(status[0]["delivered"], 1);
    assert!(service.webhook_status(&OTHER).await.unwrap().is_empty());

    let replacement = service.subscribe_webhook(&OWNER, form(true)).await.unwrap();
    assert_ne!(replacement, first);
    settle(&claimant_db, &OWNER, "campaign-drive", 75_000).await;
    receiver.accept.store(false, Ordering::SeqCst);
    for n in 0..8 {
        due().await;
        assert!(rotated.run_one(1_800_000_005 + n).await.unwrap());
    }
    assert!(!rotated.run_one(1_800_000_014).await.unwrap());
    let body: Value =
        serde_json::from_str(&receiver.requests.lock().unwrap().last().unwrap().body).unwrap();
    assert_eq!(body["amount_sat"], 75);
    let status = serde_json::to_value(service.webhook_status(&OWNER).await.unwrap()).unwrap();
    assert_eq!(status[0]["exhausted"], 1);

    sqlx::query(
        "INSERT INTO creator_webhook_delivery (event_id, subscription, body)
         SELECT lpad(to_hex(n),64,'0'),$1,'{}' FROM generate_series(1,1000) AS f(n)",
    )
    .bind(replacement)
    .execute(&pool)
    .await
    .unwrap();
    let overflow_payment = settle(&claimant_db, &OWNER, "campaign-drive", 125_000).await;
    let paid: bool =
        sqlx::query_scalar("SELECT paid_at IS NOT NULL FROM personal_payment WHERE operation=$1")
            .bind(overflow_payment)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(paid);
    let status = serde_json::to_value(service.webhook_status(&OWNER).await.unwrap()).unwrap();
    assert_eq!(status[0]["pending"], 1000);
    assert_eq!(status[0]["overflow_count"], 1);
    assert_eq!(
        service.revoke_webhook(&OTHER, replacement).await,
        Err(MemberError::Missing)
    );
    service.revoke_webhook(&OWNER, replacement).await.unwrap();
    assert!(!rotated.run_one(1_800_000_020).await.unwrap());
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM creator_webhook_delivery WHERE outcome='revoked'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 1000);
    assert_eq!(
        json!(service.webhook_status(&OWNER).await.unwrap()),
        json!([])
    );
}
