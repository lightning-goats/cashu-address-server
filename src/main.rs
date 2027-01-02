#![forbid(unsafe_code)]

use std::{env, fs, os::unix::fs::PermissionsExt, path::PathBuf, process::ExitCode, sync::Arc};

use cashu_address_server::{
    enrollment::Enrollment,
    inbox, lnurl, membership, operations, organization,
    payment::{MintInvoicePolicy, PaymentStore, PollQueue},
    profile::{self, LegacyDirectory},
    profile_relay,
    proof_state::PublicMintStatus,
    provider::PrivateHttp,
    publication::{PublicationKey, PublicationKind, Publisher},
    quote::{QuoteService, recover_record},
    recovery,
    relay::DirectRelay,
    site,
    wallet_browser::WalletBrowser,
    web, webhook,
};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tokio::net::UnixListener;
use url::Url;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!();

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("Cashu Address Server: {reason}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), &'static str> {
    match env::args().nth(1).as_deref() {
        Some("version") => {
            println!(
                "cashu-address-server {} {}",
                env!("CARGO_PKG_VERSION"),
                option_env!("CAS_SOURCE_REVISION").unwrap_or("development")
            );
            Ok(())
        }
        Some("migrate") => MIGRATOR
            .run(&database().await?)
            .await
            .map_err(|_| "database migration failed"),
        Some("serve") => serve().await,
        Some("profile-relay") => {
            let publish_enabled = match env::var("CAS_PROFILE_PUBLISH_ENABLED").as_deref() {
                Ok("yes") => true,
                Ok("no") | Err(env::VarError::NotPresent) => false,
                _ => return Err("CAS_PROFILE_PUBLISH_ENABLED must be yes or no"),
            };
            let routes =
                profile_relay::router(relay_policy("CAS_PROFILE_RELAYS")?, publish_enabled)?;
            axum::serve(bind("CAS_PROFILE_RELAY_ENDPOINT")?, routes)
                .await
                .map_err(|_| "profile relay socket failed")
        }
        Some("claimant") => claimant().await,
        Some("journal") => journal().await,
        Some("inbox") => inbox_service().await,
        Some("deliver") => publish(PublicationKind::Delivery, "delivery").await,
        Some("sign-receipts") => publish(PublicationKind::Receipt, "receipt").await,
        Some("receipt-key-status") => receipt_key_status().await,
        Some("report") => operator_report().await,
        Some("prune-expired-challenges") => prune_expired_challenges().await,
        Some("recover-record") => recovery_import().await,
        Some("membership") => membership_service().await,
        Some("organization") => organization_service().await,
        Some("organization-automation") => organization_automation_service().await,
        Some("organization-manifest") => {
            let service = organization_control().await?;
            let rows = service
                .manifest()
                .await
                .map_err(|_| "organization manifest unavailable")?;
            println!(
                "{}",
                serde_json::to_string(&rows).map_err(|_| "invalid organization manifest")?
            );
            Ok(())
        }
        Some("webhook") => webhook_sender().await,
        Some("webhook-public-key") => {
            let info = serde_json::to_string(&webhook_key()?.public_key())
                .map_err(|_| "webhook public key unavailable")?;
            println!("{info}");
            Ok(())
        }
        _ => Err(
            "use the version, serve, profile-relay, claimant, journal, inbox, deliver, sign-receipts, receipt-key-status, migrate, report, prune-expired-challenges, recover-record, membership, organization, organization-automation, organization-manifest, webhook or webhook-public-key command",
        ),
    }
}

const DB_CONNECTION_LIMIT: u32 = 8;

fn database_connection_limit() -> Result<u32, &'static str> {
    match env::var("CAS_DB_MAX_CONNECTIONS") {
        Ok(value) => value
            .parse::<u32>()
            .ok()
            .filter(|value| (1..=DB_CONNECTION_LIMIT).contains(value))
            .ok_or("CAS_DB_MAX_CONNECTIONS must be an integer from 1 to 8"),
        Err(env::VarError::NotPresent) => Ok(DB_CONNECTION_LIMIT),
        Err(env::VarError::NotUnicode(_)) => {
            Err("CAS_DB_MAX_CONNECTIONS must be an integer from 1 to 8")
        }
    }
}

async fn database() -> Result<PgPool, &'static str> {
    let max_connections = database_connection_limit()?;
    let path = env::var_os("CAS_DB_SOCKET").ok_or("CAS_DB_SOCKET is required")?;
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err("CAS_DB_SOCKET must be an absolute directory");
    }
    let user = env::var("CAS_DB_USER").map_err(|_| "CAS_DB_USER is required")?;
    let name = env::var("CAS_DB_NAME").map_err(|_| "CAS_DB_NAME is required")?;
    PgPoolOptions::new()
        .max_connections(max_connections)
        .connect_with(
            PgConnectOptions::new()
                .socket(path)
                .username(&user)
                .database(&name),
        )
        .await
        .map_err(|_| "PostgreSQL unavailable")
}

async fn operator_report() -> Result<(), &'static str> {
    let pool = database().await?;
    let mut transaction = pool.begin().await.map_err(|_| "report unavailable")?;
    sqlx::query("SET TRANSACTION READ ONLY")
        .execute(&mut *transaction)
        .await
        .map_err(|_| "report unavailable")?;
    sqlx::query("SET LOCAL statement_timeout = '3s'")
        .execute(&mut *transaction)
        .await
        .map_err(|_| "report unavailable")?;
    let report: String = sqlx::query_scalar(
        "SELECT (summary || jsonb_build_object(
            'schema_version', 4,
            'invoice_poll_oldest_due_seconds', (SELECT oldest_due_seconds FROM public.cas_invoice_poll_lag),
            'paid_zaps_missing_handoff', (SELECT paid_zaps_missing_handoff FROM public.cas_receipt_handoff_health),
            'pending_issuance_by_keyset', (
                SELECT coalesce(jsonb_object_agg(k.keyset_id, to_jsonb(k) - 'keyset_id'), '{}'::jsonb)
                FROM public.cas_keyset_issuance_backlog k
            )
         ))::text FROM public.cas_operator_summary",
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(|_| "report unavailable")?;
    transaction
        .commit()
        .await
        .map_err(|_| "report unavailable")?;
    println!("{report}");
    Ok(())
}

async fn receipt_key_status() -> Result<(), &'static str> {
    let key = env::args()
        .nth(2)
        .and_then(|arg| arg.parse().ok())
        .ok_or("receipt-key-status requires the former signer's public hex key")?;
    let handoff = publication_key(PublicationKind::Receipt, "receipt-handoff-key")?;
    let store = payment_store(database().await?, Some((handoff, key)))?;
    let status = store
        .receipt_key_status(key)
        .await
        .map_err(|_| "zap receipt key status unavailable")?;
    let json = serde_json::to_string(&status).map_err(|_| "invalid zap receipt key status")?;
    println!("{json}");
    Ok(())
}

async fn prune_expired_challenges() -> Result<(), &'static str> {
    const FAILURE: &str = "expired challenge cleanup unavailable";
    let pool = database().await?;
    let mut tx = pool.begin().await.map_err(|_| FAILURE)?;
    sqlx::query("SET LOCAL statement_timeout = '3s'")
        .execute(&mut *tx)
        .await
        .map_err(|_| FAILURE)?;
    let (signing_challenges, domain_claims): (i64, i64) = sqlx::query_as(
        "SELECT signing_challenges, domain_claims FROM public.cas_prune_expired_challenges()",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| FAILURE)?;
    tx.commit().await.map_err(|_| FAILURE)?;
    println!(
        "Removed {signing_challenges} expired signing challenges and {domain_claims} expired domain claims."
    );
    Ok(())
}

async fn serve() -> Result<(), &'static str> {
    let enrollment_enabled = match env::var("CAS_ENROLLMENT_ENABLED").as_deref() {
        Ok("yes") => true,
        Ok("no") | Err(env::VarError::NotPresent) => false,
        _ => return Err("CAS_ENROLLMENT_ENABLED must be yes or no"),
    };
    let public_pages = matches!(env::var("CAS_PUBLIC_PAGES_ENABLED").as_deref(), Ok("yes"));
    let direct_cashu = match env::var("CAS_DIRECT_CASHU_ENABLED").as_deref() {
        Ok("yes") => true,
        Ok("no") | Err(env::VarError::NotPresent) => false,
        _ => return Err("CAS_DIRECT_CASHU_ENABLED must be yes or no"),
    };
    let database = if enrollment_enabled || public_pages || direct_cashu || organization_origin() {
        let pool = database().await?;
        check_organization_origin(&pool).await?;
        Some(pool)
    } else {
        None
    };
    let enrollment = database
        .as_ref()
        .filter(|_| enrollment_enabled)
        .map(|pool| web_enrollment(pool.clone()).map(Arc::new))
        .transpose()?;
    let wallet_browser = match env::var("CAS_WALLET_API_ORIGIN") {
        Ok(origin) => Some(WalletBrowser::new(&origin)?),
        Err(env::VarError::NotPresent) => None,
        Err(env::VarError::NotUnicode(_)) => return Err("invalid CAS_WALLET_API_ORIGIN"),
    };
    let mut router = web::router_with_wallet(enrollment.clone(), wallet_browser.as_ref());
    if direct_cashu {
        let pool = database
            .as_ref()
            .ok_or("direct Cashu requires a database")?;
        let configured = match &enrollment {
            Some(service) => service.clone(),
            None => Arc::new(web_enrollment(pool.clone())?),
        };
        router = router.merge(web::direct_cashu_router(configured)?);
    }
    router = router.merge(site::appearance_router(
        env::var("CAS_SITE_BRAND").ok().as_deref(),
        env::var("CAS_BROWSER_WALLET_ORIGIN").ok().as_deref(),
        env::var("CAS_BROWSER_LANDING_ORIGIN").ok().as_deref(),
        env::var("CAS_ORIGIN").ok().as_deref(),
    )?);
    if let Some(path) = env::var_os("CAS_PROFILE_RELAY_UPSTREAM") {
        router = router.merge(profile_relay::edge_router(
            std::path::Path::new(&path),
            enrollment,
        )?);
    }
    if let Some(path) = env::var_os("CAS_CLAIMANT_UPSTREAM") {
        let routes =
            lnurl::edge_router_with_wallet(std::path::Path::new(&path), wallet_browser.as_ref())
                .map_err(|_| "invalid claimant upstream")?;
        router = router.merge(routes);
    }
    let automatic_inbox = automatic_inbox_enabled()?;
    if let Some(path) = env::var_os("CAS_INBOX_UPSTREAM") {
        router = router.merge(inbox::edge_router_with_automatic(
            std::path::Path::new(&path),
            wallet_browser.as_ref(),
            automatic_inbox,
        )?);
    } else if automatic_inbox {
        return Err("CAS_INBOX_UPSTREAM is required for automatic inbox");
    }
    if let Some(path) = env::var_os("CAS_MEMBERSHIP_UPSTREAM") {
        router = router.merge(membership::http::edge_router(std::path::Path::new(&path))?);
    }
    if let Some(path) = env::var_os("CAS_ORGANIZATION_UPSTREAM") {
        router = router.merge(organization::http::edge_router(std::path::Path::new(
            &path,
        ))?);
    }
    if let Some(path) = env::var_os("CAS_ORGANIZATION_AUTOMATION_UPSTREAM") {
        router = router.merge(organization::automation::edge_router(
            std::path::Path::new(&path),
        )?);
    }
    if let Some(pool) = database.filter(|_| public_pages) {
        let registry = match env::var_os("CAS_LEGACY_NIP05_FILE") {
            Some(path) => {
                let path = PathBuf::from(path);
                if fs::metadata(&path)
                    .map_err(|_| "legacy NIP-05 registry unavailable")?
                    .len()
                    > 65_536
                {
                    return Err("legacy NIP-05 registry too large");
                }
                let bytes = fs::read(path).map_err(|_| "legacy NIP-05 registry unavailable")?;
                serde_json::from_slice::<LegacyDirectory>(&bytes)
                    .map_err(|_| "invalid legacy NIP-05 registry")?
            }
            None => LegacyDirectory::default(),
        };
        router = router.merge(
            profile::router(pool, url("CAS_ORIGIN")?, registry)
                .map_err(|_| "invalid public profile configuration")?,
        );
    }
    match env::var("CAS_BROWSER_PRIVATE_PILOT").as_deref() {
        Ok("yes") => router = router.layer(axum::Extension(site::PrivatePilotUi)),
        Ok("no") | Err(env::VarError::NotPresent) => {}
        _ => return Err("CAS_BROWSER_PRIVATE_PILOT must be yes or no"),
    }
    axum::serve(bind("CAS_EDGE_ENDPOINT")?, router)
        .await
        .map_err(|_| "edge HTTP listener failed")
}

async fn claimant() -> Result<(), &'static str> {
    let pool = database().await?;
    check_organization_origin(&pool).await?;
    let (receipt, zap_policy) = receipt_configuration()?;
    let store = payment_store(pool, receipt)?;
    let mint = private_client(
        "CAS_MINT_PRIVATE_ORIGIN",
        "mint-ca",
        "mint-client",
        "mint-token",
    )?;
    let policy = mint_invoice_policy()?;
    let journal = private_client(
        "CAS_JOURNAL_ORIGIN",
        "journal-ca",
        "journal-client",
        "journal-token",
    )?;
    let lnurl_policy = lnurl::PayPolicy::new(
        url("CAS_ORIGIN")?,
        integer("CAS_MIN_MSAT")?,
        integer("CAS_MAX_MSAT")?,
        zap_policy,
    )
    .map_err(|_| "invalid LNURL policy")?;
    let mut routes = lnurl::PayRoutes::new(
        lnurl_policy,
        QuoteService::new(
            store,
            mint,
            journal.clone(),
            policy.currency,
            policy.signer,
            policy.max_lifetime,
        ),
    );
    if let Some(path) = env::var_os("CAS_ADMISSION_PAUSE_FILE") {
        routes = routes
            .with_admission_pause_file(PathBuf::from(path))
            .map_err(|_| "invalid admission pause path")?;
    }
    let routes = Arc::new(routes);
    let listener = bind("CAS_CLAIMANT_ENDPOINT")?;
    let ops_listener = env::var_os("CAS_CLAIMANT_OPS_ENDPOINT")
        .map(|_| bind("CAS_CLAIMANT_OPS_ENDPOINT"))
        .transpose()?;
    let polling = [PollQueue::Current, PollQueue::Expired].map(|queue| {
        let reconciliation = routes.clone();
        tokio::spawn(async move {
            loop {
                match reconciliation.claimant.poll_queue(queue, 4).await {
                    Ok((_, failed)) if failed > 0 => {
                        eprintln!(
                            "Cashu Address Server: {queue:?} invoice poll failures: {failed}"
                        );
                    }
                    Err(_) => eprintln!("Cashu Address Server: {queue:?} invoice poll unavailable"),
                    _ => {}
                }
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
        })
    });
    let issuance = routes.clone();
    let issuing = tokio::spawn(async move {
        loop {
            if !matches!(issuance.claimant.issue_one().await, Ok(true)) {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        }
    });
    let reconciliation = routes.clone();
    let receipts = tokio::spawn(async move {
        loop {
            match reconciliation.claimant.reconcile_receipt().await {
                Ok(Some(false)) => {
                    eprintln!("Cashu Address Server: zap receipt handoff needs reconciliation")
                }
                Err(_) => eprintln!("Cashu Address Server: zap receipt reconciliation unavailable"),
                _ => {}
            }
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
    });
    let app = axum::serve(listener, lnurl::router(routes.clone()));
    let result = if let Some(ops_listener) = ops_listener {
        let health = operations::serve(ops_listener, || {
            let routes = routes.clone();
            let journal = journal.clone();
            async move {
                let (database, mint_keyset, journal_directory) = tokio::join!(
                    tokio::time::timeout(
                        std::time::Duration::from_secs(2),
                        routes.claimant.database_available()
                    ),
                    routes.claimant.mint_keyset_available(),
                    journal.journal_directory_available(),
                );
                operations::Checks {
                    database: database.unwrap_or(false),
                    mint_keyset,
                    journal_directory,
                    admissions_paused: routes.admission_paused(),
                    invoice_admission_blocked: routes.invoice_admission_blocked(),
                    invoice_callbacks: routes.invoice_callbacks(),
                }
            }
        });
        tokio::select! {
            result = app => result.map_err(|_| "claimant HTTP listener failed"),
            result = health => result.map_err(|_| "claimant operations listener failed"),
        }
    } else {
        app.await.map_err(|_| "claimant HTTP listener failed")
    };
    for task in polling {
        task.abort();
    }
    issuing.abort();
    receipts.abort();
    result
}

fn payment_store(
    database: PgPool,
    receipt: Option<(PublicationKey, secp256k1::XOnlyPublicKey)>,
) -> Result<PaymentStore, &'static str> {
    let enrollment = Arc::new(if guest_configuration()?.is_some() {
        web_enrollment(database.clone())?
    } else {
        enrollment(database.clone())?
    });
    let key: [u8; 32] = credential("payment-key")?
        .try_into()
        .map_err(|_| "payment-key must contain 32 bytes")?;
    let key_id = env::var("CAS_PAYMENT_KEY_ID").map_err(|_| "CAS_PAYMENT_KEY_ID is required")?;
    let delivery = publication_key(PublicationKind::Delivery, "delivery-handoff-key")?;
    let legacy_receipt_signer = match env::var("CAS_LEGACY_RECEIPT_PUBLIC_KEY") {
        Ok(raw) => Some(
            raw.parse()
                .map_err(|_| "invalid CAS_LEGACY_RECEIPT_PUBLIC_KEY")?,
        ),
        Err(env::VarError::NotPresent) => None,
        Err(_) => return Err("invalid CAS_LEGACY_RECEIPT_PUBLIC_KEY"),
    };
    PaymentStore::new(database, enrollment, key_id, &key)
        .and_then(|store| store.with_publication(delivery, receipt))
        .map(|store| store.with_legacy_receipt_signer(legacy_receipt_signer))
        .map_err(|_| "invalid payment store or handoff key configuration")
}

fn mint_invoice_policy() -> Result<MintInvoicePolicy, &'static str> {
    let signer = env::var("CAS_INVOICE_KEY")
        .ok()
        .and_then(|key| key.parse().ok())
        .ok_or("CAS_INVOICE_KEY must contain a mint invoice public key")?;
    let currency = currency()?;
    let max_lifetime = integer("CAS_INVOICE_MAX_AGE_SECS")?;
    if !(60..=86_400).contains(&max_lifetime) {
        return Err("CAS_INVOICE_MAX_AGE_SECS is outside the supported range");
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "invalid system time")?
        .as_secs();
    Ok(MintInvoicePolicy {
        signer,
        currency,
        now,
        max_lifetime,
    })
}

fn currency() -> Result<lightning_invoice::Currency, &'static str> {
    match env::var("CAS_NETWORK").as_deref() {
        Ok("bitcoin") => Ok(lightning_invoice::Currency::Bitcoin),
        Ok("regtest") => Ok(lightning_invoice::Currency::Regtest),
        _ => Err("CAS_NETWORK must select bitcoin or regtest"),
    }
}

async fn membership_service() -> Result<(), &'static str> {
    if !matches!(env::var("CAS_MEMBERSHIP_ENABLED").as_deref(), Ok("yes")) {
        return Err("membership service disabled");
    }
    let merchant = private_client(
        "CAS_MERCHANT_PRIVATE_ORIGIN",
        "merchant-ca",
        "merchant-client",
        "merchant-token",
    )?;
    let invoice_key = env::var("CAS_MEMBER_INVOICE_KEY")
        .ok()
        .and_then(|value| value.parse().ok())
        .ok_or("invalid Member invoice public key")?;
    let service = membership::MemberService::new(
        database().await?,
        url("CAS_ORIGIN")?,
        merchant,
        membership_catalog(membership::Plan::Member)?,
        url("CAS_MERCHANT_CHECKOUT_ORIGIN")?,
        invoice_key,
        currency()?,
    )
    .map_err(|_| "invalid membership configuration")?;
    let service = if matches!(env::var("CAS_CREATOR_ENABLED").as_deref(), Ok("yes")) {
        service
            .with_creator(membership_catalog(membership::Plan::Creator)?)
            .map_err(|_| "invalid Creator configuration")?
    } else {
        service
    };
    let service = if matches!(
        env::var("CAS_ORGANIZATION_BILLING_ENABLED").as_deref(),
        Ok("yes")
    ) {
        service
            .with_organization(membership_catalog(membership::Plan::Organization)?)
            .map_err(|_| "invalid Organization catalog")?
    } else {
        service
    };
    let service = if matches!(env::var("CAS_WEBHOOKS_ENABLED").as_deref(), Ok("yes")) {
        service.with_webhooks(webhook_policy()?)
    } else {
        service
    };
    let service = Arc::new(service);
    let listener = bind("CAS_MEMBERSHIP_ENDPOINT")?;
    let worker = service.clone();
    let polling = tokio::spawn(async move {
        loop {
            for _ in 0..4 {
                let Ok(now) = membership::unix_now() else {
                    break;
                };
                if !matches!(worker.poll_one(now).await, Ok(true)) {
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
    });
    let result = axum::serve(listener, membership::http::router(service))
        .await
        .map_err(|_| "membership HTTP listener failed");
    polling.abort();
    result
}

fn webhook_policy() -> Result<webhook::DestinationPolicy, &'static str> {
    let hosts = env::var("CAS_WEBHOOK_ALLOWED_HOSTS")
        .map_err(|_| "CAS_WEBHOOK_ALLOWED_HOSTS is required")?;
    webhook::DestinationPolicy::new(&hosts).map_err(|_| "invalid webhook destination policy")
}

fn organization_origin() -> bool {
    matches!(env::var("CAS_ORGANIZATION_ORIGIN").as_deref(), Ok("yes"))
}

async fn check_organization_origin(pool: &PgPool) -> Result<(), &'static str> {
    if !organization_origin() {
        return Ok(());
    }
    let origin = url("CAS_ORIGIN")?;
    let domain = origin.domain().ok_or("invalid organization origin")?;
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM organization_routing_domain WHERE domain=$1)",
    )
    .bind(domain)
    .fetch_one(pool)
    .await
    .map_err(|_| "organization origin unavailable")?;
    if !known {
        return Err("organization origin has no registration");
    }
    Ok(())
}

async fn organization_control()
-> Result<organization::Organization<organization::dns::Doh>, &'static str> {
    if !matches!(
        env::var("CAS_ORGANIZATION_CONTROL_ENABLED").as_deref(),
        Ok("yes")
    ) {
        return Err("organization control disabled");
    }
    let dns = organization::dns::Doh::new(url("CAS_ORGANIZATION_DOH_URL")?)
        .map_err(|_| "invalid organization DNS resolver")?;
    organization::Organization::new(database().await?, url("CAS_ORIGIN")?, dns)
        .map_err(|_| "invalid organization control configuration")
}

async fn organization_service() -> Result<(), &'static str> {
    let service = Arc::new(organization_control().await?);
    let listener = bind("CAS_ORGANIZATION_ENDPOINT")?;
    let worker = service.clone();
    let recheck = tokio::spawn(async move {
        loop {
            for _ in 0..4 {
                if !matches!(worker.recheck_one().await, Ok(true)) {
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    });
    let result = axum::serve(listener, organization::http::router(service))
        .await
        .map_err(|_| "organization HTTP listener failed");
    recheck.abort();
    result
}

async fn organization_automation_service() -> Result<(), &'static str> {
    if !matches!(
        env::var("CAS_ORGANIZATION_AUTOMATION_ENABLED").as_deref(),
        Ok("yes")
    ) {
        return Err("organization automation disabled");
    }
    let service = organization::automation::Automation::new(database().await?, &url("CAS_ORIGIN")?)
        .map_err(|_| "invalid organization automation configuration")?;
    axum::serve(
        bind("CAS_ORGANIZATION_AUTOMATION_ENDPOINT")?,
        organization::automation::router(Arc::new(service)),
    )
    .await
    .map_err(|_| "organization automation HTTP listener failed")
}

fn webhook_key() -> Result<webhook::SigningKey, &'static str> {
    webhook::SigningKey::load_der(&credential("webhook-signing-key")?)
        .map_err(|_| "invalid webhook signing credential")
}

async fn webhook_sender() -> Result<(), &'static str> {
    if !matches!(env::var("CAS_WEBHOOKS_ENABLED").as_deref(), Ok("yes")) {
        return Err("webhook sender disabled");
    }
    let sender = webhook::Sender::new(
        database().await?,
        webhook_policy()?,
        webhook_key()?,
        webhook::PublicHttps,
    );
    loop {
        for _ in 0..4 {
            let now = membership::unix_now().map_err(|_| "invalid webhook clock")?;
            match sender.run_one(now).await {
                Ok(true) => {}
                Ok(false) => break,
                Err(_) => {
                    eprintln!("Webhook queue unavailable.");
                    break;
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
}

fn membership_catalog(plan: membership::Plan) -> Result<membership::Catalog, &'static str> {
    let (admission, price, term, grace, limit, timeout) = match plan {
        membership::Plan::Member => (
            "CAS_MEMBER_ADMISSION_ENABLED",
            "CAS_MEMBER_PRICE_SAT",
            "CAS_MEMBER_TERM_SECONDS",
            "CAS_MEMBER_GRACE_SECONDS",
            "CAS_MEMBER_ALIAS_LIMIT",
            "CAS_MEMBER_CHECKOUT_SECONDS",
        ),
        membership::Plan::Creator => (
            "CAS_CREATOR_ADMISSION_ENABLED",
            "CAS_CREATOR_PRICE_SAT",
            "CAS_CREATOR_TERM_SECONDS",
            "CAS_CREATOR_GRACE_SECONDS",
            "CAS_CREATOR_CAMPAIGN_LIMIT",
            "CAS_CREATOR_CHECKOUT_SECONDS",
        ),
        membership::Plan::Organization => (
            "CAS_ORGANIZATION_ADMISSION_ENABLED",
            "CAS_ORGANIZATION_PRICE_SAT",
            "CAS_ORGANIZATION_TERM_SECONDS",
            "CAS_ORGANIZATION_GRACE_SECONDS",
            "CAS_ORGANIZATION_DOMAIN_LIMIT",
            "CAS_ORGANIZATION_CHECKOUT_SECONDS",
        ),
    };
    let admission_enabled = match env::var(admission).as_deref() {
        Ok("yes") => true,
        Ok("no") | Err(env::VarError::NotPresent) => false,
        _ => return Err(admission),
    };
    Ok(membership::Catalog {
        admission_enabled,
        amount_sat: i64::try_from(integer(price)?).map_err(|_| price)?,
        term_seconds: i32::try_from(integer(term)?).map_err(|_| term)?,
        grace_seconds: i32::try_from(integer(grace)?).map_err(|_| grace)?,
        alias_limit: i32::try_from(integer(limit)?).map_err(|_| limit)?,
        checkout_seconds: integer(timeout)?,
    })
}

async fn recovery_import() -> Result<(), &'static str> {
    let path =
        env::var_os("CAS_RECOVERY_IMPORT_FILE").ok_or("CAS_RECOVERY_IMPORT_FILE is required")?;
    let record = recovery::read_exported_record(&PathBuf::from(path))
        .map_err(|_| "recovery record unavailable or invalid")?;
    let (receipt, _) = receipt_configuration()?;
    let store = payment_store(database().await?, receipt)?;
    let mint = private_client(
        "CAS_MINT_PRIVATE_ORIGIN",
        "mint-ca",
        "recovery-mint-client",
        "recovery-mint-token",
    )?;
    let policy = mint_invoice_policy()?;
    recover_record(&store, &mint, record, policy)
        .await
        .map_err(|error| match error {
            cashu_address_server::quote::QuoteError::Provider(_) => "recovery held by mint lookup",
            cashu_address_server::quote::QuoteError::Payment(_) => {
                "recovery held by local validation or storage"
            }
        })?;
    println!("Recovery record reconciled.");
    Ok(())
}

type ReceiptConfiguration = (
    Option<(PublicationKey, secp256k1::XOnlyPublicKey)>,
    Option<lnurl::ZapPolicy>,
);

fn receipt_configuration() -> Result<ReceiptConfiguration, &'static str> {
    let raw = match env::var("CAS_RECEIPT_PUBLIC_KEY") {
        Ok(raw) => raw,
        Err(env::VarError::NotPresent) => return Ok((None, None)),
        Err(_) => return Err("invalid CAS_RECEIPT_PUBLIC_KEY"),
    };
    let key = raw
        .parse::<secp256k1::XOnlyPublicKey>()
        .map_err(|_| "invalid CAS_RECEIPT_PUBLIC_KEY")?;
    let handoff = publication_key(PublicationKind::Receipt, "receipt-handoff-key")?;
    let zap_policy = match env::var("CAS_ZAP_ADMISSION_ENABLED").as_deref() {
        Ok("yes") | Err(env::VarError::NotPresent) => Some(lnurl::ZapPolicy {
            receipt_key: key,
            receipt_relays: relay_policy("CAS_RECEIPT_RELAYS")?,
        }),
        Ok("no") => None,
        _ => return Err("CAS_ZAP_ADMISSION_ENABLED must be yes or no"),
    };
    Ok((Some((handoff, key)), zap_policy))
}

fn publication_key(
    kind: PublicationKind,
    name: &'static str,
) -> Result<PublicationKey, &'static str> {
    let key: [u8; 32] = credential(name)?
        .try_into()
        .map_err(|_| "invalid publication handoff key length")?;
    PublicationKey::new(kind, &key).map_err(|_| "invalid publication handoff key")
}

fn relay_policy(name: &'static str) -> Result<Vec<Url>, &'static str> {
    let configured = env::var(name).map_err(|_| name)?;
    let relays = configured
        .split_whitespace()
        .map(Url::parse)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "invalid relay policy")?;
    if relays.is_empty()
        || relays
            .iter()
            .any(|url| !cashu_address_server::relay::valid_relay(url))
    {
        return Err("invalid secure relay policy");
    }
    Ok(relays)
}

async fn publish(role: PublicationKind, name: &str) -> Result<(), &'static str> {
    let origin = url("CAS_ORIGIN")?;
    let domain = origin.domain().ok_or("CAS_ORIGIN must have a domain")?;
    let delivery_fence = if role == PublicationKind::Delivery {
        match env::var("CAS_DELIVERY_NEW_SINCE_UNIX") {
            Ok(since) => Some((
                env::var("CAS_FIXED_FREE_OWNER")
                    .map_err(|_| "CAS_FIXED_FREE_OWNER is required for fenced delivery")?
                    .parse()
                    .map_err(|_| "invalid CAS_FIXED_FREE_OWNER for fenced delivery")?,
                env::var("CAS_FIXED_FREE_ALIAS")
                    .map_err(|_| "CAS_FIXED_FREE_ALIAS is required for fenced delivery")?,
                since
                    .parse()
                    .map_err(|_| "invalid CAS_DELIVERY_NEW_SINCE_UNIX")?,
            )),
            Err(env::VarError::NotPresent) => None,
            Err(env::VarError::NotUnicode(_)) => return Err("invalid CAS_DELIVERY_NEW_SINCE_UNIX"),
        }
    } else {
        None
    };
    let (signing_name, handoff_name, relay_name) = match role {
        PublicationKind::Delivery => (
            "delivery-signing-key",
            "delivery-handoff-key",
            "CAS_APPROVED_RELAYS",
        ),
        PublicationKind::Receipt => (
            "receipt-signing-key",
            "receipt-handoff-key",
            "CAS_RECEIPT_RELAYS",
        ),
    };
    let raw =
        String::from_utf8(credential(signing_name)?).map_err(|_| "invalid signing credential")?;
    let signing =
        nostr::prelude::Keys::parse(raw.trim()).map_err(|_| "invalid signing credential")?;
    let mut publisher = Publisher::new(
        database().await?,
        domain.into(),
        publication_key(role, handoff_name)?,
        signing,
        relay_policy(relay_name)?,
        DirectRelay,
    )
    .map_err(|_| "invalid publisher configuration")?;
    if let Some((owner, alias, since)) = delivery_fence {
        publisher = publisher
            .with_delivery_fence(owner, alias, since)
            .map_err(|_| "invalid fixed pilot delivery fence")?;
    }
    if role == PublicationKind::Receipt
        && matches!(
            env::var("CAS_RECEIPT_PREVIOUS_SIGNER_ENABLED").as_deref(),
            Ok("yes")
        )
    {
        let raw = String::from_utf8(credential("receipt-previous-signing-key")?)
            .map_err(|_| "invalid previous receipt signing credential")?;
        let signing = nostr::prelude::Keys::parse(raw.trim())
            .map_err(|_| "invalid previous receipt signing credential")?;
        publisher = publisher
            .with_previous_receipt_signer(signing)
            .map_err(|_| "invalid previous receipt signer configuration")?;
    }
    let proof_status = if role == PublicationKind::Delivery {
        Some(
            PublicMintStatus::new(url("CAS_MINT_URL")?)
                .map_err(|_| "invalid proof-status mint origin")?,
        )
    } else {
        None
    };
    loop {
        if let Some(status) = &proof_status
            && publisher.observe_one(status).await.is_err()
        {
            eprintln!("Cashu Address Server: proof state temporarily unavailable");
        }
        match publisher.run_one().await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(_) => eprintln!("Cashu Address Server: {name} publication delayed"),
        }
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
}

fn automatic_inbox_enabled() -> Result<bool, &'static str> {
    match env::var("CAS_INBOX_AUTOMATIC_ENABLED").as_deref() {
        Ok("yes") => Ok(true),
        Ok("no") | Err(env::VarError::NotPresent) => Ok(false),
        _ => Err("CAS_INBOX_AUTOMATIC_ENABLED must be yes or no"),
    }
}

async fn inbox_service() -> Result<(), &'static str> {
    let fixed_owner = match env::var("CAS_FIXED_FREE_OWNER") {
        Ok(owner) => Some(
            owner
                .parse()
                .map_err(|_| "invalid CAS_FIXED_FREE_OWNER for inbox")?,
        ),
        Err(env::VarError::NotPresent) => None,
        Err(env::VarError::NotUnicode(_)) => return Err("invalid CAS_FIXED_FREE_OWNER for inbox"),
    };
    let mint = url("CAS_MINT_URL")?;
    let status = match env::var_os("CAS_INBOX_STATUS_SOCKET") {
        Some(path) => {
            PublicMintStatus::local_tls(mint, PathBuf::from(path), &credential("inbox-status-ca")?)
        }
        None => PublicMintStatus::new(mint),
    }
    .map_err(|_| "invalid proof-status mint origin or local TLS transport")?;
    let recovery_relays = match env::var("CAS_INBOX_RETARGET_ENABLED").as_deref() {
        Ok("yes") => relay_policy("CAS_APPROVED_RELAYS")?,
        Ok("no") | Err(env::VarError::NotPresent) => Vec::new(),
        _ => return Err("CAS_INBOX_RETARGET_ENABLED must be yes or no"),
    };
    let automatic = if automatic_inbox_enabled()? {
        Some(inbox::AutomaticInbox::new(
            env::var("CAS_FIXED_FREE_ALIAS")
                .map_err(|_| "CAS_FIXED_FREE_ALIAS is required for automatic inbox")?,
            env::var("CAS_DELIVERY_NEW_SINCE_UNIX")
                .ok()
                .and_then(|value| value.parse().ok())
                .ok_or("invalid or missing CAS_DELIVERY_NEW_SINCE_UNIX for automatic inbox")?,
        )?)
    } else {
        None
    };
    let router = inbox::Inbox::router_for_pilot(
        database().await?,
        url("CAS_ORIGIN")?,
        publication_key(PublicationKind::Delivery, "delivery-handoff-key")?,
        status,
        recovery_relays,
        fixed_owner,
        automatic,
        guest_configuration()?,
    )?;
    axum::serve(bind("CAS_INBOX_ENDPOINT")?, router)
        .await
        .map_err(|_| "inbox listener failed")
}

async fn journal() -> Result<(), &'static str> {
    let directory = PathBuf::from(
        env::var_os("CAS_RECOVERY_DIRECTORY").ok_or("CAS_RECOVERY_DIRECTORY is required")?,
    );
    let token =
        String::from_utf8(credential("journal-token")?).map_err(|_| "invalid recovery token")?;
    let storage = recovery::RecoveryReceiver::new(directory, token.trim())
        .map_err(|_| "invalid recovery configuration")?;
    axum::serve(
        bind("CAS_JOURNAL_ENDPOINT")?,
        recovery::router(Arc::new(storage)),
    )
    .await
    .map_err(|_| "recovery listener failed")
}

fn bind(variable: &'static str) -> Result<UnixListener, &'static str> {
    let path = PathBuf::from(env::var_os(variable).ok_or(variable)?);
    let directory = path
        .parent()
        .filter(|path| path.is_absolute())
        .ok_or("socket path must be absolute")?;
    let metadata = fs::symlink_metadata(directory).map_err(|_| "socket directory unavailable")?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o027 != 0 {
        return Err("socket directory requires owner access and a restricted group");
    }
    let listener = UnixListener::bind(&path).map_err(|_| "cannot bind a new Unix socket")?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))
        .map_err(|_| "cannot set Unix socket permissions")?;
    Ok(listener)
}

fn private_client(
    origin: &'static str,
    ca: &'static str,
    identity: &'static str,
    token: &'static str,
) -> Result<PrivateHttp, &'static str> {
    let token =
        String::from_utf8(credential(token)?).map_err(|_| "invalid private bearer credential")?;
    PrivateHttp::new(
        url(origin)?,
        &credential(ca)?,
        &credential(identity)?,
        token.trim(),
    )
    .map_err(|_| "invalid private HTTP configuration")
}

fn credential(name: &'static str) -> Result<Vec<u8>, &'static str> {
    let directory =
        env::var_os("CREDENTIALS_DIRECTORY").ok_or("CREDENTIALS_DIRECTORY is required")?;
    fs::read(PathBuf::from(directory).join(name)).map_err(|_| name)
}

fn integer(name: &'static str) -> Result<u64, &'static str> {
    env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .ok_or(name)
}

fn guest_configuration() -> Result<Option<cashu_address_server::guest::Guest>, &'static str> {
    let keys = [
        "CAS_GUEST_FREE_OWNER",
        "CAS_GUEST_FREE_ALIAS",
        "CAS_GUEST_SINCE_UNIX",
    ];
    let auto = "CAS_GUEST_AUTOMATIC_SINCE_UNIX";
    if keys.iter().all(|key| env::var_os(key).is_none()) && env::var_os(auto).is_none() {
        return Ok(None);
    }
    if organization_origin() {
        return Err("guest binding requires the primary domain");
    }
    let read = |key: &'static str| env::var(key).map_err(|_| key);
    let parse = |name| read(name)?.parse().map_err(|_| name);
    let guest = cashu_address_server::guest::Guest::new(
        parse("CAS_FIXED_FREE_OWNER")?,
        read("CAS_FIXED_FREE_ALIAS")?,
        parse(keys[0])?,
        read(keys[1])?,
        read(keys[2])?.parse().map_err(|_| keys[2])?,
    )?;
    match env::var(auto) {
        Ok(value) => guest
            .with_automatic_since(value.parse().map_err(|_| auto)?)
            .map(Some),
        Err(env::VarError::NotPresent) => Ok(Some(guest)),
        Err(_) => Err(auto),
    }
}

fn web_enrollment(db: sqlx::PgPool) -> Result<Enrollment, &'static str> {
    let enrollment = enrollment(db)?;
    let guest = guest_configuration()?;
    let enrollment = match (
        env::var("CAS_FIXED_FREE_OWNER"),
        env::var("CAS_FIXED_FREE_ALIAS"),
    ) {
        (Err(env::VarError::NotPresent), Err(env::VarError::NotPresent)) => Ok(enrollment),
        (Ok(owner), Ok(name)) => enrollment
            .with_fixed_free(&owner, name)
            .map_err(|_| "invalid fixed Free enrollment configuration"),
        _ => Err("CAS_FIXED_FREE_OWNER and CAS_FIXED_FREE_ALIAS must be set together"),
    }?;
    match guest {
        Some(binding) => enrollment
            .with_guest(binding)
            .map_err(|_| "guest binding mismatch"),
        None => Ok(enrollment),
    }
}

fn enrollment(db: sqlx::PgPool) -> Result<Enrollment, &'static str> {
    let origin = url("CAS_ORIGIN")?;
    let mint = url("CAS_MINT_URL")?;
    let relays = env::var("CAS_APPROVED_RELAYS").map_err(|_| "CAS_APPROVED_RELAYS is required")?;
    let relays = relays
        .split_whitespace()
        .map(Url::parse)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "invalid relay policy")?;
    if relays.is_empty() {
        return Err("at least one approved relay is required");
    }
    let key_id = env::var("CAS_ROUTE_KEY_ID").map_err(|_| "CAS_ROUTE_KEY_ID is required")?;
    let raw = credential("route-key")?;
    let key: [u8; 32] = raw
        .try_into()
        .map_err(|_| "route-key credential must contain 32 bytes")?;
    let enrollment = Enrollment::new(db, origin, mint, relays, key_id, &key)
        .map_err(|_| "invalid enrollment configuration")?;
    Ok(if organization_origin() {
        enrollment.for_organization()
    } else {
        enrollment
    })
}

fn url(name: &'static str) -> Result<Url, &'static str> {
    env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .ok_or(name)
}
