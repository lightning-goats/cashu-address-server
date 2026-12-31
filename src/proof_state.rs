//! NUT-07 observations from the fixed public mint, without claim privileges.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::Arc,
    time::Duration,
};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use serde::Deserialize;
use url::Url;

use crate::{provider::read_response, relay::public_ip};

#[derive(Deserialize, Debug, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "UPPERCASE")]
pub enum SpendState {
    Unspent,
    Pending,
    Spent,
}

pub trait ProofStatus {
    fn states(
        &self,
        mint: &Url,
        ids: &[String],
    ) -> impl Future<Output = Result<BTreeMap<String, SpendState>, ObservingError>> + Send;
}

#[derive(Debug, PartialEq, Eq)]
pub struct ObservingError;

pub struct PublicMintStatus {
    origin: Url,
    client: reqwest::Client,
}

impl PublicMintStatus {
    pub fn new(origin: Url) -> Result<Self, ObservingError> {
        if origin.scheme() != "https"
            || origin.domain().is_none()
            || origin.port_or_known_default() != Some(443)
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
        {
            return Err(ObservingError);
        }
        let client = crate::http_client::builder()
            .https_only(true)
            .no_proxy()
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(PublicDns))
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| ObservingError)?;
        Ok(Self { origin, client })
    }
}

struct PublicDns;

impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let result: Vec<_> = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|address| public_ip(address.ip()))
                .take(8)
                .collect();
            if result.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrNotAvailable,
                    "no permitted DNS address",
                )
                .into());
            }
            Ok(Box::new(result.into_iter()) as Addrs)
        })
    }
}

impl ProofStatus for PublicMintStatus {
    async fn states(
        &self,
        mint: &Url,
        ids: &[String],
    ) -> Result<BTreeMap<String, SpendState>, ObservingError> {
        if mint != &self.origin || ids.is_empty() || ids.len() > 64 {
            return Err(ObservingError);
        }
        let expected: BTreeSet<_> = ids.iter().cloned().collect();
        if expected.len() != ids.len() {
            return Err(ObservingError);
        }
        let mut endpoint = mint.clone();
        endpoint.set_path(&format!(
            "{}/v1/checkstate",
            mint.path().trim_end_matches('/')
        ));
        let response = self
            .client
            .post(endpoint)
            .json(&serde_json::json!({"Ys": ids}))
            .send()
            .await
            .map_err(|_| ObservingError)?;
        let response: CheckState = read_response(response).await.map_err(|_| ObservingError)?;
        let mut states = BTreeMap::new();
        for entry in response.states {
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

#[derive(Deserialize)]
struct CheckState {
    states: Vec<StateEntry>,
}

#[derive(Deserialize)]
struct StateEntry {
    #[serde(rename = "Y")]
    id: String,
    state: SpendState,
}

pub(crate) async fn checked_proofs(
    status: &impl ProofStatus,
    mint: &Url,
    proofs: &[crate::issuance::Proof],
) -> Result<Vec<SpendState>, ObservingError> {
    let ids: Vec<_> = proofs
        .iter()
        .map(|proof| proof.state_id().map_err(|_| ObservingError))
        .collect::<Result<_, _>>()?;
    if ids.is_empty() || ids.len() > 64 || ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
        return Err(ObservingError);
    }
    let states = status.states(mint, &ids).await?;
    if states.len() != ids.len() {
        return Err(ObservingError);
    }
    ids.iter()
        .map(|id| states.get(id).copied().ok_or(ObservingError))
        .collect()
}
