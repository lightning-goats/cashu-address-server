#![forbid(unsafe_code)]

use std::{env, fs, os::unix::fs::PermissionsExt, path::PathBuf, process::ExitCode, sync::Arc};

use cashu_address_server::{
    enrollment::Enrollment, lnurl, payment::PaymentStore, provider::PrivateHttp,
    quote::QuoteService, recovery, web,
};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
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
        Some("migrate") => MIGRATOR
            .run(&database().await?)
            .await
            .map_err(|_| "database migration failed"),
        Some("serve") => serve().await,
        Some("claimant") => claimant().await,
        Some("journal") => journal().await,
        _ => Err("use the serve, claimant, journal or migrate command"),
    }
}

async fn database() -> Result<sqlx::PgPool, &'static str> {
    let path = env::var_os("CAS_DB_SOCKET").ok_or("CAS_DB_SOCKET is required")?;
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err("CAS_DB_SOCKET must be an absolute directory");
    }
    let user = env::var("CAS_DB_USER").map_err(|_| "CAS_DB_USER is required")?;
    let name = env::var("CAS_DB_NAME").map_err(|_| "CAS_DB_NAME is required")?;
    PgPoolOptions::new()
        .max_connections(8)
        .connect_with(
            PgConnectOptions::new()
                .socket(path)
                .username(&user)
                .database(&name),
        )
        .await
        .map_err(|_| "PostgreSQL unavailable")
}

async fn serve() -> Result<(), &'static str> {
    let enrollment = match env::var("CAS_ENROLLMENT_ENABLED").as_deref() {
        Ok("yes") => Some(Arc::new(enrollment(database().await?)?)),
        Ok("no") | Err(env::VarError::NotPresent) => None,
        _ => return Err("CAS_ENROLLMENT_ENABLED must be yes or no"),
    };
    let mut router = web::router(enrollment);
    if let Some(path) = env::var_os("CAS_CLAIMANT_UPSTREAM") {
        let routes = lnurl::edge_router(std::path::Path::new(&path))
            .map_err(|_| "invalid claimant upstream")?;
        router = router.merge(routes);
    }
    axum::serve(bind("CAS_EDGE_ENDPOINT")?, router)
        .await
        .map_err(|_| "edge HTTP listener failed")
}

async fn claimant() -> Result<(), &'static str> {
    let database = database().await?;
    let enrollment = Arc::new(enrollment(database.clone())?);
    let raw_key = credential("payment-key")?;
    let key: [u8; 32] = raw_key
        .try_into()
        .map_err(|_| "payment-key must contain 32 bytes")?;
    let key_id = env::var("CAS_PAYMENT_KEY_ID").map_err(|_| "CAS_PAYMENT_KEY_ID is required")?;
    let store = PaymentStore::new(database, enrollment, key_id, &key)
        .map_err(|_| "invalid payment store configuration")?;
    let mint = private_client(
        "CAS_MINT_PRIVATE_ORIGIN",
        "mint-ca",
        "mint-client",
        "mint-token",
    )?;
    let journal = private_client(
        "CAS_JOURNAL_ORIGIN",
        "journal-ca",
        "journal-client",
        "journal-token",
    )?;
    let signer = env::var("CAS_INVOICE_KEY")
        .ok()
        .and_then(|key| key.parse().ok())
        .ok_or("CAS_INVOICE_KEY must contain a mint invoice public key")?;
    let currency = match env::var("CAS_NETWORK").as_deref() {
        Ok("bitcoin") => lightning_invoice::Currency::Bitcoin,
        Ok("regtest") => lightning_invoice::Currency::Regtest,
        _ => return Err("CAS_NETWORK must select bitcoin or regtest"),
    };
    let max_lifetime = integer("CAS_INVOICE_MAX_AGE_SECS")?;
    if !(60..=86_400).contains(&max_lifetime) {
        return Err("CAS_INVOICE_MAX_AGE_SECS is outside the supported range");
    }
    let policy = lnurl::PayPolicy::new(
        url("CAS_ORIGIN")?,
        integer("CAS_MIN_MSAT")?,
        integer("CAS_MAX_MSAT")?,
        None,
    )
    .map_err(|_| "invalid LNURL policy")?;
    let routes = Arc::new(lnurl::PayRoutes::new(
        policy,
        QuoteService::new(store, mint, journal, currency, signer, max_lifetime),
    ));
    let listener = bind("CAS_CLAIMANT_ENDPOINT")?;
    let reconciliation = routes.clone();
    let polling = tokio::spawn(async move {
        loop {
            let _ = reconciliation.claimant.poll(4).await;
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
    });
    let issuance = routes.clone();
    let issuing = tokio::spawn(async move {
        loop {
            if !matches!(issuance.claimant.issue_one().await, Ok(true)) {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        }
    });
    let result = axum::serve(listener, lnurl::router(routes))
        .await
        .map_err(|_| "claimant HTTP listener failed");
    polling.abort();
    issuing.abort();
    result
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
    Enrollment::new(db, origin, mint, relays, key_id, &key)
        .map_err(|_| "invalid enrollment configuration")
}

fn url(name: &'static str) -> Result<Url, &'static str> {
    env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .ok_or(name)
}
