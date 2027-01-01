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
        Self::build(
            origin,
            crate::http_client::builder().dns_resolver(Arc::new(PublicDns)),
        )
    }

    /// Use the configured mint's HTTPS identity over an operator-owned local
    /// socket. Only the inbox can select this transport. Never fall back to
    /// DNS on an error or forward credentials to the public NUT-07 endpoint.
    pub fn local_tls(
        origin: Url,
        socket: std::path::PathBuf,
        certificate: &[u8],
    ) -> Result<Self, ObservingError> {
        Self::check_socket(&socket)?;
        let [root]: [_; 1] = reqwest::Certificate::from_pem_bundle(certificate)
            .map_err(|_| ObservingError)?
            .try_into()
            .map_err(|_| ObservingError)?;
        Self::build(
            origin,
            crate::http_client::private_builder(root).unix_socket(socket),
        )
    }

    fn check_socket(socket: &std::path::Path) -> Result<(), ObservingError> {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        let metadata = socket.symlink_metadata().map_err(|_| ObservingError)?;
        let parent = socket.parent().ok_or(ObservingError)?;
        if !socket.is_absolute()
            || !metadata.file_type().is_socket()
            || metadata.permissions().mode() & 0o007 != 0
            || parent
                .metadata()
                .map_err(|_| ObservingError)?
                .permissions()
                .mode()
                & 0o027
                != 0
            || socket.canonicalize().map_err(|_| ObservingError)? != socket
        {
            return Err(ObservingError);
        }
        Ok(())
    }

    fn build(origin: Url, builder: reqwest::ClientBuilder) -> Result<Self, ObservingError> {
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
        let client = builder
            .https_only(true)
            .no_proxy()
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixListener,
    };

    #[test]
    fn status_requires_a_fixed_https_mint() {
        for url in [
            "http://mint.example.com",
            "https://127.0.0.1",
            "https://mint.example.com:8443/",
            "https://mint.example.com/quote?other",
            "https://mint.example.com/#other",
            "https://user@mint.example.com/",
        ] {
            assert!(PublicMintStatus::new(Url::parse(url).unwrap()).is_err());
        }
    }

    #[test]
    fn local_status_requires_a_restricted_socket_and_pinned_certificate() {
        let dir = std::env::temp_dir().join(format!("cas-status-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let mode = |path: &std::path::Path, bits| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).unwrap();
        };
        mode(&dir, 0o700);
        let origin = Url::parse("https://mint.example.com/").unwrap();
        let socket = dir.join("status.sock");
        let _listener = UnixListener::bind(&socket).unwrap();
        let link = dir.join("link.sock");
        symlink(&socket, &link).unwrap();
        assert!(PublicMintStatus::check_socket(&link).is_err());
        mode(&socket, 0o666);
        assert!(PublicMintStatus::check_socket(&socket).is_err());
        mode(&socket, 0o600);
        mode(&dir, 0o755);
        assert!(PublicMintStatus::check_socket(&socket).is_err());
        mode(&dir, 0o700);
        assert!(PublicMintStatus::check_socket(&socket).is_ok());
        assert!(PublicMintStatus::local_tls(origin, socket, b"invalid").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
