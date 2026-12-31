use std::{path::PathBuf, process::Command};

use sqlx::PgPool;

pub fn apply_role_grants(admin: &PgPool) -> bool {
    let Some(pg_bin) = std::env::var_os("CAS_TEST_PG_BIN") else {
        return false;
    };
    let options = admin.connect_options();
    let psql = PathBuf::from(pg_bin).join("psql");
    assert!(
        Command::new(psql)
            .arg("-h")
            .arg(options.get_socket().expect("disposable PostgreSQL socket"))
            .args([
                "-X",
                "-q",
                "-U",
                options.get_username(),
                "-d",
                options.get_database().unwrap(),
                "-f",
                concat!(env!("CARGO_MANIFEST_DIR"), "/deploy/native/roles.sql"),
            ])
            .env("PGOPTIONS", "-c client_min_messages=warning")
            .status()
            .unwrap()
            .success()
    );
    true
}

pub async fn role_pool(admin: &PgPool, role: &str) -> PgPool {
    // The disposable runners provision the login roles. Direct SQLx
    // integration runs can still use a database without those cluster roles.
    if std::env::var_os("CAS_TEST_PG_BIN").is_none() {
        return admin.clone();
    }
    PgPool::connect_with(admin.connect_options().as_ref().clone().username(role))
        .await
        .unwrap()
}

pub async fn assert_denied(pool: &PgPool, query: &'static str) {
    let blocked = sqlx::query(query).fetch_optional(pool).await.unwrap_err();
    assert_eq!(
        blocked.as_database_error().unwrap().code().as_deref(),
        Some("42501")
    );
}
