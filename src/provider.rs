//! Bounded, mutually authenticated HTTP for the private CAS mint and journal.

use std::{collections::BTreeMap, time::Duration};

use reqwest::{Certificate, Client, Identity, Method, Response, redirect::Policy};
use secp256k1::PublicKey;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use url::Url;
use uuid::Uuid;

use crate::{
    issuance::{BlindSignature, BlindedOutput, Keyset},
    payment::JournalRecord,
    quote::{Mint, ProviderError, RecoveryJournal},
};

const MAX_RESPONSE: usize = 128 * 1024;

#[derive(Clone)]
pub struct PrivateHttp {
    client: Client,
    origin: Url,
    authorization: reqwest::header::HeaderValue,
}

impl PrivateHttp {
    pub async fn journal_directory_available(&self) -> bool {
        self.get::<JournalReadiness>("/private/cas/v1/recovery/ready")
            .await
            .is_ok_and(|result| result.directory_ready)
    }

    pub fn new(
        origin: Url,
        trust_anchor_pem: &[u8],
        identity_pem: &[u8],
        bearer: &str,
    ) -> Result<Self, ProviderError> {
        if origin.scheme() != "https"
            || origin.host().is_none()
            || origin.path() != "/"
            || origin.username() != ""
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
            || bearer.len() < 32
            || bearer.len() > 2048
            || !bearer.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(ProviderError::Configuration);
        }

        let mut authorization = reqwest::header::HeaderValue::from_str(&format!("Bearer {bearer}"))
            .map_err(|_| ProviderError::Configuration)?;
        authorization.set_sensitive(true);
        let root =
            Certificate::from_pem(trust_anchor_pem).map_err(|_| ProviderError::Configuration)?;
        let identity =
            Identity::from_pem(identity_pem).map_err(|_| ProviderError::Configuration)?;
        let client = Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .tls_built_in_root_certs(false)
            .add_root_certificate(root)
            .identity(identity)
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(8))
            .pool_max_idle_per_host(4)
            .build()
            .map_err(|_| ProviderError::Configuration)?;
        Ok(Self {
            client,
            origin,
            authorization,
        })
    }

    pub(crate) async fn get<R: DeserializeOwned>(&self, path: &str) -> Result<R, ProviderError> {
        self.send::<(), R>(Method::GET, path, None).await
    }

    pub(crate) async fn send<T: Serialize + ?Sized, R: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&T>,
    ) -> Result<R, ProviderError> {
        let url = self
            .origin
            .join(path)
            .map_err(|_| ProviderError::Configuration)?;
        let mut request = self
            .client
            .request(method, url)
            .header(reqwest::header::AUTHORIZATION, self.authorization.clone())
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(body) = body {
            request = request.json(body);
        }
        read_response(
            request
                .send()
                .await
                .map_err(|_| ProviderError::Unavailable)?,
        )
        .await
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalReadiness {
    directory_ready: bool,
}

pub(crate) async fn read_response<R: DeserializeOwned>(
    response: Response,
) -> Result<R, ProviderError> {
    if !response.status().is_success() {
        return Err(if response.status() == reqwest::StatusCode::CONFLICT {
            ProviderError::Conflict
        } else {
            ProviderError::Unavailable
        });
    }
    serde_json::from_slice(&read_bounded(response).await?).map_err(|_| ProviderError::Malformed)
}

pub(crate) async fn read_bounded(mut response: Response) -> Result<Vec<u8>, ProviderError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE as u64)
    {
        return Err(ProviderError::Malformed);
    }
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| ProviderError::Unavailable)?
    {
        if data.len() + chunk.len() > MAX_RESPONSE {
            return Err(ProviderError::Malformed);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeysetReply {
    id: String,
    unit: String,
    input_fee_ppk: u64,
    keys: BTreeMap<u64, String>,
}

#[derive(Serialize)]
pub struct QuoteRequest {
    pub operation: Uuid,
    pub amount_sat: u64,
    pub unit: &'static str,
    pub description_hash: String,
    pub claim_pubkey: String,
    pub keyset_id: String,
    pub outputs: Vec<BlindedOutput>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuoteReply {
    pub operation: Uuid,
    pub quote: String,
    pub request: String,
    pub payment_hash: String,
    pub claim_pubkey: String,
    pub commitment: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusReply {
    pub operation: Uuid,
    pub quote: String,
    pub payment_hash: String,
    pub settled: bool,
    pub settled_at: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryQuoteReply {
    pub quote: QuoteReply,
    pub settled_at: Option<u64>,
    pub issued: bool,
}

#[derive(Serialize)]
pub struct ClaimRequest<'a> {
    pub outputs: &'a [BlindedOutput],
    pub signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimReply {
    pub outputs: Vec<BlindedOutput>,
    pub signatures: Vec<BlindSignature>,
}

impl Mint for PrivateHttp {
    async fn keyset(&self, id: Option<&str>) -> Result<Keyset, ProviderError> {
        let path = if let Some(id) = id {
            if !matches!(id.len(), 16 | 66) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(ProviderError::Malformed);
            }
            format!("/private/cas/v1/keysets/{id}")
        } else {
            "/private/cas/v1/keysets/active".to_owned()
        };
        let reply: KeysetReply = self.get(&path).await?;
        if reply.unit != "sat"
            || id.is_some_and(|expected| expected != reply.id)
            || reply.keys.is_empty()
            || reply.keys.len() > 64
        {
            return Err(ProviderError::Malformed);
        }
        let denominations = reply
            .keys
            .into_iter()
            .map(|(amount, encoded)| {
                let key: PublicKey = encoded.parse().map_err(|_| ProviderError::Malformed)?;
                if key.to_string() != encoded || !amount.is_power_of_two() {
                    return Err(ProviderError::Malformed);
                }
                Ok((amount, key))
            })
            .collect::<Result<_, _>>()?;
        Ok(Keyset {
            id: reply.id,
            input_fee_ppk: reply.input_fee_ppk,
            denominations,
        })
    }

    async fn create(&self, input: &QuoteRequest) -> Result<QuoteReply, ProviderError> {
        let path = format!("/private/cas/v1/quotes/{}", input.operation);
        self.send(Method::PUT, &path, Some(input)).await
    }

    async fn status(&self, operation: Uuid) -> Result<StatusReply, ProviderError> {
        self.get(&format!("/private/cas/v1/quotes/{operation}"))
            .await
    }

    async fn lookup_recovery(&self, operation: Uuid) -> Result<RecoveryQuoteReply, ProviderError> {
        self.get(&format!("/private/cas/v1/quotes/{operation}/recovery"))
            .await
    }

    async fn restore(
        &self,
        operation: Uuid,
        outputs: &[BlindedOutput],
    ) -> Result<ClaimReply, ProviderError> {
        self.send(
            Method::POST,
            &format!("/private/cas/v1/quotes/{operation}/restore"),
            Some(outputs),
        )
        .await
    }

    async fn issue(
        &self,
        operation: Uuid,
        input: &ClaimRequest<'_>,
    ) -> Result<ClaimReply, ProviderError> {
        self.send(
            Method::PUT,
            &format!("/private/cas/v1/quotes/{operation}/issuance"),
            Some(input),
        )
        .await
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalReply {
    operation: Uuid,
    digest: String,
}

impl RecoveryJournal for PrivateHttp {
    async fn persist(&self, input: &JournalRecord) -> Result<[u8; 32], ProviderError> {
        let reply: JournalReply = self
            .send(
                Method::PUT,
                &format!("/private/cas/v1/recovery/{}", input.operation),
                Some(input),
            )
            .await?;
        if reply.operation != input.operation {
            return Err(ProviderError::Malformed);
        }
        let mut digest = [0; 32];
        hex::decode_to_slice(reply.digest, &mut digest).map_err(|_| ProviderError::Malformed)?;
        Ok(digest)
    }
}
