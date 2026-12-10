//! LNURL-pay discovery, callbacks and exact NIP-57 request commitments.

use std::{
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{Path, RawQuery, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use bech32::{Bech32, primitives::decode::CheckedHrpstring};
use secp256k1::XOnlyPublicKey;
use serde::Serialize;
use url::Url;
use uuid::Uuid;

use crate::{
    nostr::Event,
    payment::{PaymentError, PaymentIntent},
    quote::{Mint, QuoteError, QuoteService, RecoveryJournal},
};

mod admission;
use admission::InvoiceBreaker;

#[derive(Debug, PartialEq, Eq)]
pub enum LnurlError {
    Terms,
    Zap,
    Address,
    Unavailable,
    Conflict,
}

pub struct PayPolicy {
    origin: Url,
    min_msat: u64,
    max_msat: u64,
    zap: Option<ZapPolicy>,
}

pub struct ZapPolicy {
    pub receipt_key: XOnlyPublicKey,
    pub receipt_relays: Vec<Url>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    tag: &'static str,
    callback: String,
    min_sendable: u64,
    max_sendable: u64,
    metadata: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    allows_nostr: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nostr_pubkey: Option<String>,
}

#[derive(Serialize)]
pub struct Invoice {
    pub pr: String,
    routes: [(); 0],
}

impl PayPolicy {
    pub fn new(
        origin: Url,
        min_msat: u64,
        max_msat: u64,
        zap: Option<ZapPolicy>,
    ) -> Result<Self, LnurlError> {
        if origin.scheme() != "https"
            || origin.domain().is_none()
            || origin.path() != "/"
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
            || min_msat < 1_000
            || max_msat < min_msat
            || max_msat > 1_000_000_000
            || !min_msat.is_multiple_of(1000)
            || !max_msat.is_multiple_of(1000)
        {
            return Err(LnurlError::Terms);
        }
        Ok(Self {
            origin,
            min_msat,
            max_msat,
            zap,
        })
    }

    fn discovery(&self, name: &str) -> Result<Discovery, LnurlError> {
        let callback = self
            .origin
            .join(&format!("lnurlp/{name}/callback"))
            .map_err(|_| LnurlError::Terms)?;
        let address = format!("{name}@{}", self.origin.domain().ok_or(LnurlError::Terms)?);
        let metadata = serde_json::to_string(&[
            ["text/plain", &format!("Payment to {address}")],
            ["text/identifier", &address],
        ])
        .map_err(|_| LnurlError::Terms)?;
        Ok(Discovery {
            tag: "payRequest",
            callback: callback.to_string(),
            min_sendable: self.min_msat,
            max_sendable: self.max_msat,
            metadata,
            allows_nostr: self.zap.as_ref().map(|_| true),
            nostr_pubkey: self.zap.as_ref().map(|zap| zap.receipt_key.to_string()),
        })
    }

    fn terms(
        &self,
        name: &str,
        raw_query: &str,
        owner: XOnlyPublicKey,
        now: u64,
    ) -> Result<(u64, String, Option<[u8; 32]>), LnurlError> {
        if raw_query.len() > 24_576 {
            return Err(LnurlError::Terms);
        }
        // form_urlencoded uses replacement characters for invalid UTF-8. Reject
        // invalid escapes or UTF-8 before deriving the invoice description.
        let mut query = CallbackQuery::default();
        for pair in raw_query.split('&') {
            let (key, value) = pair.split_once('=').ok_or(LnurlError::Terms)?;
            let value = decode_component(value)?;
            let field = match key {
                "amount" => &mut query.amount,
                "nostr" => &mut query.nostr,
                "lnurl" => &mut query.lnurl,
                _ => return Err(LnurlError::Terms),
            };
            if field.replace(value).is_some() {
                return Err(LnurlError::Terms);
            }
        }
        let amount = query.amount.ok_or(LnurlError::Terms)?;
        let parsed: u64 = amount.parse().map_err(|_| LnurlError::Terms)?;
        if parsed.to_string() != amount
            || !(self.min_msat..=self.max_msat).contains(&parsed)
            || !parsed.is_multiple_of(1000)
        {
            return Err(LnurlError::Terms);
        }
        let endpoint = self
            .origin
            .join(&format!(".well-known/lnurlp/{name}"))
            .map_err(|_| LnurlError::Terms)?;
        if let Some(lnurl) = query.lnurl {
            bind_lnurl(&lnurl, &endpoint)?;
        }
        let Some(raw) = query.nostr else {
            return Ok((parsed, self.discovery(name)?.metadata, None));
        };
        let zap = self.zap.as_ref().ok_or(LnurlError::Zap)?;
        let event = validate_zap(&raw, owner, parsed, &endpoint, zap, now)?;
        Ok((parsed, raw, Some(event)))
    }
}

#[derive(Default)]
struct CallbackQuery {
    amount: Option<String>,
    nostr: Option<String>,
    lnurl: Option<String>,
}

fn decode_component(raw: &str) -> Result<String, LnurlError> {
    let mut bytes = raw.as_bytes().iter().copied();
    let mut result = Vec::with_capacity(raw.len());
    while let Some(byte) = bytes.next() {
        result.push(match byte {
            b'+' => b' ',
            b'%' => {
                let nibble = |value: Option<u8>| {
                    value
                        .and_then(|ch| char::from(ch).to_digit(16))
                        .map(|value| value as u8)
                        .ok_or(LnurlError::Terms)
                };
                nibble(bytes.next())? * 16 + nibble(bytes.next())?
            }
            value => value,
        });
    }
    String::from_utf8(result).map_err(|_| LnurlError::Terms)
}

fn bind_lnurl(encoded: &str, endpoint: &Url) -> Result<(), LnurlError> {
    let payload = CheckedHrpstring::new::<Bech32>(encoded).map_err(|_| LnurlError::Zap)?;
    if !payload.hrp().as_str().eq_ignore_ascii_case("lnurl") {
        return Err(LnurlError::Zap);
    }
    payload
        .validate_segwit_padding()
        .map_err(|_| LnurlError::Zap)?;
    let supplied: Vec<_> = payload.byte_iter().collect();
    if supplied != endpoint.as_str().as_bytes() {
        return Err(LnurlError::Zap);
    }
    Ok(())
}

fn tag<'a>(event: &'a Event, name: &str) -> Result<Option<&'a str>, LnurlError> {
    let mut matching = event.tags.iter().filter(|tag| tag[0] == name);
    let Some(first) = matching.next() else {
        return Ok(None);
    };
    let value = first
        .get(1)
        .filter(|item| !item.is_empty())
        .ok_or(LnurlError::Zap)?;
    if matching.next().is_some() {
        return Err(LnurlError::Zap);
    }
    Ok(Some(value))
}

fn validate_zap(
    raw: &str,
    owner: XOnlyPublicKey,
    amount: u64,
    endpoint: &Url,
    policy: &ZapPolicy,
    now: u64,
) -> Result<[u8; 32], LnurlError> {
    if raw.len() > 8192 {
        return Err(LnurlError::Zap);
    }
    let (event, _) = Event::verify(raw.as_bytes()).ok_or(LnurlError::Zap)?;
    if event.kind != 9734
        || event.created_at > now.saturating_add(60)
        || event.created_at.saturating_add(86_400) < now
        || tag(&event, "p")? != Some(owner.to_string().as_str())
        || tag(&event, "amount")?.is_some_and(|value| value != amount.to_string())
        || tag(&event, "P")?.is_some_and(|value| value != policy.receipt_key.to_string())
        || tag(&event, "e")?.is_some_and(|value| !hex32(value))
        || tag(&event, "a")?.is_some_and(|value| !event_coordinate(value))
        || tag(&event, "k")?
            .is_some_and(|value| !value.parse::<u16>().is_ok_and(|n| n.to_string() == value))
    {
        return Err(LnurlError::Zap);
    }
    if let Some(lnurl) = tag(&event, "lnurl")? {
        bind_lnurl(lnurl, endpoint)?;
    }
    let mut relays = event.tags.iter().filter(|tag| tag[0] == "relays");
    let selected = relays.next().ok_or(LnurlError::Zap)?;
    if relays.next().is_some()
        || !(2..=9).contains(&selected.len())
        || !selected[1..].iter().all(|value| {
            Url::parse(value)
                .is_ok_and(|url| url.scheme() == "wss" && policy.receipt_relays.contains(&url))
        })
    {
        return Err(LnurlError::Zap);
    }
    let mut id = [0; 32];
    hex::decode_to_slice(event.id, &mut id).map_err(|_| LnurlError::Zap)?;
    Ok(id)
}

fn hex32(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn event_coordinate(value: &str) -> bool {
    let mut fields = value.splitn(3, ':');
    let (Some(kind), Some(author), Some(identifier)) =
        (fields.next(), fields.next(), fields.next())
    else {
        return false;
    };
    kind.parse::<u16>()
        .is_ok_and(|n| (30_000..40_000).contains(&n) && n.to_string() == kind)
        && hex32(author)
        && author.parse::<XOnlyPublicKey>().is_ok()
        && identifier.len() <= 256
}

pub struct PayRoutes<M, J> {
    pub policy: PayPolicy,
    pub claimant: QuoteService<M, J>,
    admission: tokio::sync::Semaphore,
    invoice_breaker: InvoiceBreaker,
    pause: Option<std::path::PathBuf>,
    returned_invoice: std::sync::atomic::AtomicU64,
    unavailable_invoice: std::sync::atomic::AtomicU64,
    rejected_invoice: std::sync::atomic::AtomicU64,
}

impl<M, J> PayRoutes<M, J> {
    pub fn new(policy: PayPolicy, claimant: QuoteService<M, J>) -> Self {
        Self {
            policy,
            claimant,
            admission: tokio::sync::Semaphore::new(8),
            invoice_breaker: InvoiceBreaker::default(),
            pause: None,
            returned_invoice: 0.into(),
            unavailable_invoice: 0.into(),
            rejected_invoice: 0.into(),
        }
    }

    pub fn invoice_callbacks(&self) -> crate::operations::InvoiceCallbacks {
        use std::sync::atomic::Ordering::Relaxed;
        crate::operations::InvoiceCallbacks {
            returned_invoice: self.returned_invoice.load(Relaxed),
            unavailable: self.unavailable_invoice.load(Relaxed),
            rejected: self.rejected_invoice.load(Relaxed),
        }
    }

    pub fn with_admission_pause_file(
        mut self,
        path: std::path::PathBuf,
    ) -> Result<Self, LnurlError> {
        if !path.is_absolute() {
            return Err(LnurlError::Terms);
        }
        self.pause = Some(path);
        Ok(self)
    }

    pub fn admission_paused(&self) -> bool {
        self.pause.as_ref().is_some_and(|path| {
            !matches!(
                std::fs::symlink_metadata(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            )
        })
    }

    pub fn invoice_admission_blocked(&self) -> bool {
        self.invoice_breaker.blocks_admission(Instant::now())
    }
}

pub fn router<M, J>(state: Arc<PayRoutes<M, J>>) -> Router
where
    M: Mint + Send + Sync + 'static,
    J: RecoveryJournal + Send + Sync + 'static,
{
    Router::new()
        .route("/.well-known/lnurlp/{name}", get(discovery::<M, J>))
        .route(
            "/lnurlp/{name}/callback",
            get(callback::<M, J>).head(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        )
        .with_state(state)
}

async fn discovery<M: Mint, J: RecoveryJournal>(
    State(routes): State<Arc<PayRoutes<M, J>>>,
    Path(name): Path<String>,
) -> Response {
    response(discover_inner(&routes, &name).await)
}

async fn discover_inner<M: Mint, J: RecoveryJournal>(
    routes: &PayRoutes<M, J>,
    name: &str,
) -> Result<Discovery, LnurlError> {
    if !valid_name(name) {
        return Err(LnurlError::Address);
    }
    routes.claimant.recipient(name).await.map_err(map_error)?;
    routes.policy.discovery(name)
}

async fn callback<M: Mint, J: RecoveryJournal>(
    State(routes): State<Arc<PayRoutes<M, J>>>,
    Path(name): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let result = callback_inner(&routes, &name, query.as_deref().unwrap_or_default()).await;
    let counter = match &result {
        Ok(_) => &routes.returned_invoice,
        Err(LnurlError::Unavailable) => &routes.unavailable_invoice,
        Err(_) => &routes.rejected_invoice,
    };
    counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    response(result)
}

async fn callback_inner<M: Mint, J: RecoveryJournal>(
    routes: &PayRoutes<M, J>,
    name: &str,
    query: &str,
) -> Result<Invoice, LnurlError> {
    if !valid_name(name) {
        return Err(LnurlError::Address);
    }
    let _permit = routes
        .admission
        .try_acquire()
        .map_err(|_| LnurlError::Unavailable)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| LnurlError::Unavailable)?
        .as_secs();
    let recipient = routes.claimant.recipient(name).await.map_err(map_error)?;
    let (amount_msat, exact_description, verified_zap) =
        routes.policy.terms(name, query, recipient, now)?;
    let intent = PaymentIntent {
        operation: Uuid::new_v4(),
        name,
        amount_msat,
        exact_description: &exact_description,
        verified_zap,
    };
    if intent.verified_zap.is_some()
        && let Some(pr) = routes
            .claimant
            .existing_invoice(&intent, now)
            .await
            .map_err(map_error)?
    {
        return Ok(Invoice { pr, routes: [] });
    }
    if routes.admission_paused() {
        return Err(LnurlError::Unavailable);
    }
    let attempt = routes
        .invoice_breaker
        .begin(Instant::now())
        .ok_or(LnurlError::Unavailable)?;
    let result = routes.claimant.invoice(intent, now).await;
    attempt.complete(&result, Instant::now());
    let pr = result.map_err(map_error)?;
    Ok(Invoice { pr, routes: [] })
}

pub(crate) fn valid_name(name: &str) -> bool {
    let alnum = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let name = name.as_bytes();
    !name.is_empty()
        && name.len() <= 63
        && name.first().is_some_and(alnum)
        && name.last().is_some_and(alnum)
        && name
            .iter()
            .all(|byte| alnum(byte) || *byte == b'-' || *byte == b'_')
}

fn map_error(error: QuoteError) -> LnurlError {
    match error {
        QuoteError::Payment(PaymentError::Terms) => LnurlError::Terms,
        QuoteError::Payment(PaymentError::Conflict) => LnurlError::Conflict,
        QuoteError::Payment(PaymentError::Unavailable) => LnurlError::Address,
        _ => LnurlError::Unavailable,
    }
}

fn response<T: Serialize>(value: Result<T, LnurlError>) -> Response {
    let json = match value {
        Ok(value) => Json(value).into_response(),
        Err(error) => {
            let reason = match error {
                LnurlError::Terms => "Unsupported payment terms",
                LnurlError::Zap => "Invalid or unsupported zap request",
                LnurlError::Address => "Unknown payment address",
                LnurlError::Unavailable => "Invoice service temporarily unavailable",
                LnurlError::Conflict => "Payment request conflicts with an earlier operation",
            };
            Json(serde_json::json!({ "status": "ERROR", "reason": reason })).into_response()
        }
    };
    ([(header::CACHE_CONTROL, "no-store")], json).into_response()
}

/// Edge-side forwarding over one operator-selected Unix socket. Only the two
/// LNURL paths are exposed, and the request target's query remains encoded.
pub fn edge_router(socket: &std::path::Path) -> Result<Router, LnurlError> {
    edge_router_with_wallet(socket, None)
}

pub fn edge_router_with_wallet(
    socket: &std::path::Path,
    wallet: Option<&crate::wallet_browser::WalletBrowser>,
) -> Result<Router, LnurlError> {
    if !socket.is_absolute() {
        return Err(LnurlError::Terms);
    }
    let client = reqwest::Client::builder()
        .unix_socket(socket)
        .no_proxy()
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(2))
        .timeout(std::time::Duration::from_secs(26))
        .build()
        .map_err(|_| LnurlError::Unavailable)?;
    let routes = Router::new()
        .route("/.well-known/lnurlp/{name}", get(edge_discovery))
        .route(
            "/lnurlp/{name}/callback",
            get(edge_callback).head(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        )
        .with_state(client);
    Ok(match wallet {
        Some(wallet) => wallet.allow_lnurl(routes),
        None => routes,
    })
}

async fn edge_discovery(
    State(client): State<reqwest::Client>,
    Path(name): Path<String>,
) -> Response {
    forward(client, name, None).await
}

async fn edge_callback(
    State(client): State<reqwest::Client>,
    Path(name): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    forward(client, name, Some(query.unwrap_or_default())).await
}

async fn forward(client: reqwest::Client, name: String, query: Option<String>) -> Response {
    if !valid_name(&name) {
        return response::<()>(Err(LnurlError::Address));
    }
    let url = match query {
        Some(query) if query.len() <= 24_576 => {
            format!("http://claimant/lnurlp/{name}/callback?{query}")
        }
        Some(_) => return response::<()>(Err(LnurlError::Terms)),
        None => format!("http://claimant/.well-known/lnurlp/{name}"),
    };
    let result = match client.get(url).send().await {
        Ok(reply) => crate::provider::read_response::<serde_json::Value>(reply).await,
        Err(_) => Err(crate::quote::ProviderError::Unavailable),
    };
    response(result.map_err(|_| LnurlError::Unavailable))
}

#[cfg(test)]
mod tests {
    use super::*;
    use secp256k1::{Keypair, SECP256K1, SecretKey};
    use serde_json::json;
    use sha2::Digest;

    #[test]
    fn zap_invoice_commits_original_bytes_and_rejects_ambiguous_amounts() {
        let key =
            Keypair::from_secret_key(SECP256K1, &SecretKey::from_byte_array([8; 32]).unwrap());
        let owner = key.x_only_public_key().0;
        let receipt_key = SecretKey::from_byte_array([9; 32])
            .unwrap()
            .public_key(SECP256K1)
            .x_only_public_key()
            .0;
        let policy = PayPolicy::new(
            "https://addresses.example.com/".parse().unwrap(),
            2_000,
            50_000,
            Some(ZapPolicy {
                receipt_key,
                receipt_relays: vec!["wss://relay.example.com/".parse().unwrap()],
            }),
        )
        .unwrap();
        let endpoint = "https://addresses.example.com/.well-known/lnurlp/alice";
        let lnurl =
            bech32::encode::<Bech32>(bech32::Hrp::parse("lnurl").unwrap(), endpoint.as_bytes())
                .unwrap();
        let tags = vec![
            vec!["p".to_string(), owner.to_string()],
            vec!["relays".to_string(), "wss://relay.example.com".into()],
            vec!["amount".to_string(), "3000".into()],
            vec!["lnurl".to_string(), lnurl],
        ];
        let time = 1_800_000_000;
        let unsigned =
            serde_json::to_vec(&(0, owner.to_string(), time, 9734, &tags, "a + & b")).unwrap();
        let digest: [u8; 32] = sha2::Sha256::digest(unsigned).into();
        let signature = SECP256K1.sign_schnorr_no_aux_rand(&digest, &key);
        let exact = serde_json::to_string_pretty(&json!({
            "pubkey": owner.to_string(), "kind": 9734, "created_at": time, "tags": tags,
            "content": "a + & b", "sig": signature.to_string(), "id": hex::encode(digest),
        }))
        .unwrap();
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("amount", "3000")
            .append_pair("nostr", &exact)
            .finish();
        assert_eq!(
            policy.terms("alice", &query, owner, time).unwrap(),
            (3000, exact, Some(digest))
        );
        assert_eq!(
            policy.terms("other", &query, owner, time),
            Err(LnurlError::Zap)
        );
        assert_eq!(
            policy.terms("alice", &format!("{query}&amount=3000"), owner, time),
            Err(LnurlError::Terms)
        );
        assert_eq!(
            policy.terms("alice", "amount=3001", owner, time),
            Err(LnurlError::Terms)
        );
        assert_eq!(
            policy.terms("alice", "amount=%FF", owner, time),
            Err(LnurlError::Terms)
        );
        let discovery = policy.discovery("alice").unwrap();
        assert_eq!(
            discovery.metadata,
            policy.terms("alice", "amount=3000", owner, time).unwrap().1
        );
    }
}
