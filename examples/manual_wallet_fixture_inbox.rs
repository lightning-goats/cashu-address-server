use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    path::PathBuf,
    time::Duration,
};

use cashu_address_server::{
    inbox::Inbox,
    proof_state::{ObservingError, ProofStatus, SpendState},
    publication::{PublicationKey, PublicationKind},
};
use serde::Deserialize;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::net::UnixListener;
use url::Url;

// Transport adapter for the fixture's loopback mint only. The release's inbox
// routing, NIP-98 authorization, database role and token export remain intact.
struct FixtureStatus {
    endpoint: Url,
    client: reqwest::Client,
}

#[derive(Deserialize)]
struct StateReply {
    states: Vec<StateEntry>,
}

#[derive(Deserialize)]
struct StateEntry {
    #[serde(rename = "Y")]
    id: String,
    state: SpendState,
}

impl ProofStatus for FixtureStatus {
    async fn states(
        &self,
        mint: &Url,
        ids: &[String],
    ) -> Result<BTreeMap<String, SpendState>, ObservingError> {
        let expected: BTreeSet<_> = ids.iter().cloned().collect();
        if mint.as_str() != "https://mint.example.com/"
            || ids.is_empty()
            || ids.len() > 64
            || expected.len() != ids.len()
        {
            return Err(ObservingError);
        }
        let reply = self
            .client
            .post(self.endpoint.clone())
            .json(&serde_json::json!({"Ys": ids}))
            .send()
            .await
            .map_err(|_| ObservingError)?
            .error_for_status()
            .map_err(|_| ObservingError)?;
        let body = reply.bytes().await.map_err(|_| ObservingError)?;
        if body.len() > 65536 {
            return Err(ObservingError);
        }
        let reply: StateReply = serde_json::from_slice(&body).map_err(|_| ObservingError)?;
        let mut states = BTreeMap::new();
        for entry in reply.states {
            if !expected.contains(&entry.id) || states.insert(entry.id, entry.state).is_some() {
                return Err(ObservingError);
            }
        }
        if states.len() != expected.len() {
            return Err(ObservingError);
        }
        Ok(states)
    }
}

#[tokio::main]
async fn main() {
    assert_eq!(env::var("CAS_DB_USER").unwrap(), "cas_inbox");
    let credential = PathBuf::from(env::var_os("CREDENTIALS_DIRECTORY").unwrap());
    let raw: [u8; 32] = std::fs::read(credential.join("delivery-handoff-key"))
        .unwrap()
        .try_into()
        .unwrap();
    let db_socket = PathBuf::from(env::var_os("CAS_DB_SOCKET").unwrap());
    let pg = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(
            PgConnectOptions::new()
                .socket(db_socket)
                .username("cas_inbox")
                .database("cashu_address"),
        )
        .await
        .unwrap();
    let mut mint = Url::parse(&env::var("CAS_FIXTURE_MINT_HTTP").unwrap()).unwrap();
    assert_eq!(mint.scheme(), "http");
    assert_eq!(mint.host_str(), Some("127.0.0.1"));
    assert!(
        mint.port().is_some()
            && mint.username().is_empty()
            && mint.password().is_none()
            && mint.path() == "/"
            && mint.query().is_none()
            && mint.fragment().is_none()
    );
    mint.set_path("/v1/checkstate");
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let origin = Url::parse(&env::var("CAS_ORIGIN").unwrap()).unwrap();
    assert!(matches!(
        origin.as_str(),
        "https://addresses.example.com/" | "https://lightning-goats.com/"
    ));
    let inbox = Inbox::router(
        pg,
        origin,
        PublicationKey::new(PublicationKind::Delivery, &raw).unwrap(),
        FixtureStatus {
            endpoint: mint,
            client,
        },
    )
    .unwrap();
    let socket = UnixListener::bind(env::var("CAS_INBOX_ENDPOINT").unwrap()).unwrap();
    axum::serve(socket, inbox).await.unwrap();
}
