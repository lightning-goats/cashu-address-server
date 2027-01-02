//! Owner-authenticated payment status, refresh and original proof export.

mod automatic;
pub use automatic::AutomaticInbox;

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, OriginalUri, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use secp256k1::XOnlyPublicKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use url::Url;
use uuid::Uuid;

use crate::{
    enrollment::authorize,
    proof_state::{ProofStatus, SpendState, checked_proofs},
    publication::{PublicationInput, PublicationKey, PublicationKind, RECOVERY_TARGET_AAD},
    request::LockedRequest,
    wallet_browser::WalletBrowser,
};

const LIST: &str = "/api/v1/inbox";
const EXPORT: &str = "/api/v1/inbox/export";
const RETRY: &str = "/api/v1/inbox/retry";
const CHALLENGE: &str = "/api/v1/inbox/challenge";
const RETARGET: &str = "/api/v1/inbox/retarget";
const TRANSPORT_AUTHORIZATION: &str = "x-cas-transport-authorization";

pub struct Inbox<S> {
    db: PgPool,
    origin: Url,
    domain: String,
    key: PublicationKey,
    proof_status: S,
    export_slots: tokio::sync::Semaphore,
    retry_enabled: bool,
    recovery_relays: Vec<Url>,
    fixed_owner: Option<XOnlyPublicKey>,
    guest: Option<crate::guest::Guest>,
}

#[derive(Debug, PartialEq, Eq)]
enum InboxError {
    Configuration,
    Auth,
    SessionAuth,
    Upgrade,
    Request,
    Missing,
    Unavailable,
    NoProofs,
    InvalidTransport,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    List,
    Export,
    Retry,
    Retarget,
    #[serde(skip)]
    AutomaticSession,
}

impl Action {
    fn path(&self) -> &'static str {
        match self {
            Self::List => LIST,
            Self::Export => EXPORT,
            Self::Retry => RETRY,
            Self::Retarget => RETARGET,
            Self::AutomaticSession => automatic::SESSION,
        }
    }

    fn digest(&self, nonce: &[u8; 32]) -> [u8; 32] {
        let mut digest = Sha256::new();
        if matches!(self, Self::AutomaticSession) {
            digest.update(b"cas-automatic-inbox-challenge-v1\0");
        }
        digest.update(nonce);
        digest.finalize().into()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChallengeRequest {
    action: Action,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Challenge {
    challenge: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    custody: Option<String>,
    before: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    operation: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportInput {
    operation: Uuid,
    custody: Option<String>,
}

impl ExportInput {
    fn retained(&self) -> Result<bool, InboxError> {
        custody_mode(self.custody.as_deref())
    }
}

// Check every page and known operation, including sessions opened before
// upgrade. Legacy sync treats 403 as terminal, unlike 404/409 deferrals.
fn custody_mode(request: Option<&str>) -> Result<bool, InboxError> {
    negotiate(
        std::env::var_os("CAS_INBOX_RETAINED_V1").as_deref(),
        request,
    )
}

fn negotiate(mode: Option<&std::ffi::OsStr>, request: Option<&str>) -> Result<bool, InboxError> {
    match (mode, request) {
        (None, None) => Ok(false),
        (Some(v), Some("p2pk-v1")) if v == "yes" => Ok(true),
        (Some(v), None) if v == "yes" => Err(InboxError::Upgrade),
        _ => Err(InboxError::Request),
    }
}

fn retained_terms(
    gross_msat: i64,
    amounts: &[u64],
    states: &[SpendState],
) -> Result<u64, InboxError> {
    if gross_msat <= 0
        || gross_msat % 1000 != 0
        || amounts.len() != states.len()
        || amounts.iter().any(|n| !n.is_power_of_two())
        || amounts.iter().try_fold(0u64, |a, n| a.checked_add(*n))
            != Some((gross_msat / 1000) as u64)
    {
        return Err(InboxError::Unavailable);
    }
    // A pending input may return. No export or durable marker until resolved.
    if states.contains(&SpendState::Pending) {
        return Err(InboxError::NoProofs);
    }
    Ok((gross_msat / 1000) as u64)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    operation: Uuid,
    wallet_request: String,
}

#[derive(Serialize, sqlx::FromRow)]
struct Item {
    operation: Uuid,
    amount_msat: i64,
    created_unix: i64,
    paid: bool,
    issued: bool,
    proof_state: Option<String>,
    last_checked_unix: Option<i64>,
    last_sent_unix: Option<i64>,
    relay_acknowledgments: i64,
}

impl<S: ProofStatus + Send + Sync + 'static> Inbox<S> {
    pub fn router(
        db: PgPool,
        origin: Url,
        key: PublicationKey,
        proof_status: S,
    ) -> Result<Router, &'static str> {
        Self::router_with_retarget(db, origin, key, proof_status, Vec::new())
    }

    pub fn router_with_retarget(
        db: PgPool,
        origin: Url,
        key: PublicationKey,
        proof_status: S,
        recovery_relays: Vec<Url>,
    ) -> Result<Router, &'static str> {
        Self::router_with_owner(db, origin, key, proof_status, recovery_relays, None)
    }

    /// Optionally restrict signed inbox operations to one enrolled owner.
    pub fn router_with_owner(
        db: PgPool,
        origin: Url,
        key: PublicationKey,
        proof_status: S,
        recovery_relays: Vec<Url>,
        fixed_owner: Option<XOnlyPublicKey>,
    ) -> Result<Router, &'static str> {
        Self::router_with_automatic(
            db,
            origin,
            key,
            proof_status,
            recovery_relays,
            fixed_owner,
            None,
        )
    }

    pub fn router_with_automatic(
        db: PgPool,
        origin: Url,
        key: PublicationKey,
        proof_status: S,
        recovery_relays: Vec<Url>,
        fixed_owner: Option<XOnlyPublicKey>,
        automatic: Option<AutomaticInbox>,
    ) -> Result<Router, &'static str> {
        Self::router_for_pilot(
            db,
            origin,
            key,
            proof_status,
            recovery_relays,
            fixed_owner,
            automatic,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn router_for_pilot(
        db: PgPool,
        origin: Url,
        key: PublicationKey,
        proof_status: S,
        recovery_relays: Vec<Url>,
        fixed_owner: Option<XOnlyPublicKey>,
        automatic: Option<AutomaticInbox>,
        guest: Option<crate::guest::Guest>,
    ) -> Result<Router, &'static str> {
        if let Some(g) = &guest
            && (Some(g.incumbent) != fixed_owner
                || (g.automatic_since.is_some() && automatic.is_none())
                || automatic
                    .as_ref()
                    .is_some_and(|a| a.alias != g.incumbent_alias))
        {
            return Err("guest requires matching incumbent inbox");
        }
        let domain = origin.domain().ok_or("invalid inbox origin")?.to_owned();
        if origin.scheme() != "https"
            || origin.path() != "/"
            || origin.query().is_some()
            || origin.fragment().is_some()
            || origin.password().is_some()
            || !origin.username().is_empty()
            || key.kind() != PublicationKind::Delivery
        {
            return Err("invalid inbox configuration");
        }
        if recovery_relays
            .iter()
            .any(|url| !crate::relay::valid_relay(url))
        {
            return Err("invalid inbox recovery relay policy");
        }
        let retry_enabled = std::env::var_os("CAS_INBOX_RETAINED_V1").is_none();
        let recovery_relays = if retry_enabled {
            recovery_relays
        } else {
            Vec::new()
        };
        let mut router = Router::new()
            .route(CHALLENGE, post(challenge::<S>))
            .route(LIST, post(list::<S>))
            .route(EXPORT, post(export::<S>));
        if retry_enabled {
            router = router.route(RETRY, post(retry::<S>));
        }
        let mut router = router.layer(DefaultBodyLimit::max(2048));
        if !recovery_relays.is_empty() {
            router = router.route(
                RETARGET,
                post(retarget::<S>).layer(DefaultBodyLimit::max(12_288)),
            );
        }
        let inbox = Arc::new(Self {
            db,
            origin,
            domain,
            key,
            proof_status,
            export_slots: tokio::sync::Semaphore::new(8),
            retry_enabled,
            recovery_relays,
            fixed_owner,
            guest,
        });
        let mut router = router.with_state(inbox.clone());
        if let Some(automatic) = automatic {
            let owner = fixed_owner.ok_or("automatic inbox requires a fixed owner")?;
            router = router.merge(automatic.router(inbox, owner));
        }
        Ok(router.layer(middleware::map_response(private)))
    }

    async fn new_challenge(&self, action: Action) -> Result<String, InboxError> {
        if (matches!(action, Action::Retarget) && self.recovery_relays.is_empty())
            || (matches!(action, Action::Retry) && !self.retry_enabled)
        {
            return Err(InboxError::Missing);
        }
        let bytes: [u8; 32] = rand::random();
        let mut url = self
            .origin
            .join(action.path())
            .map_err(|_| InboxError::Configuration)?;
        url.query_pairs_mut()
            .append_pair("challenge", &URL_SAFE_NO_PAD.encode(bytes));
        sqlx::query(
            "INSERT INTO enrollment_challenge (digest, domain, expires_at)
             VALUES ($1, $2, clock_timestamp() + interval '2 minutes')",
        )
        .bind(action.digest(&bytes).as_slice())
        .bind(&self.domain)
        .execute(&self.db)
        .await
        .map_err(|_| InboxError::Unavailable)?;
        Ok(url.to_string())
    }

    async fn authorize(
        &self,
        action: Action,
        uri: &axum::http::Uri,
        nonce: &str,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<[u8; 32], InboxError> {
        if nonce.len() != 43
            || uri.path() != action.path()
            || uri.query() != Some(format!("challenge={nonce}").as_str())
        {
            return Err(InboxError::Auth);
        }
        let secret: [u8; 32] = URL_SAFE_NO_PAD
            .decode(nonce)
            .ok()
            .and_then(|value| value.try_into().ok())
            .ok_or(InboxError::Auth)?;
        if URL_SAFE_NO_PAD.encode(secret) != nonce {
            return Err(InboxError::Auth);
        }
        let mut authorization = headers.get_all(header::AUTHORIZATION).iter();
        let header = authorization
            .next()
            .and_then(|value| value.to_str().ok())
            .ok_or(InboxError::Auth)?;
        if authorization.next().is_some() {
            return Err(InboxError::Auth);
        }
        let mut url = self
            .origin
            .join(action.path())
            .map_err(|_| InboxError::Configuration)?;
        url.query_pairs_mut().append_pair("challenge", nonce);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| InboxError::Unavailable)?
            .as_secs();
        let key = authorize(header, url.as_str(), body, now).ok_or(InboxError::Auth)?;
        // A guest can never mint an incumbent session or trigger relay delivery.
        if self.fixed_owner.is_some_and(|owner| owner != key)
            && !self.guest.as_ref().is_some_and(|g| {
                g.owner == key
                    && (matches!(action, Action::List | Action::Export)
                        || (matches!(action, Action::AutomaticSession)
                            && g.automatic_since.is_some()))
            })
        {
            return Err(InboxError::Auth);
        }
        let updated = sqlx::query(
            "UPDATE enrollment_challenge SET consumed_at = clock_timestamp()
             WHERE digest = $1 AND domain = $2 AND consumed_at IS NULL AND expires_at > clock_timestamp()"
        ).bind(action.digest(&secret).as_slice()).bind(&self.domain).execute(&self.db)
          .await.map_err(|_| InboxError::Unavailable)?;
        if updated.rows_affected() != 1 {
            return Err(InboxError::Auth);
        }
        Ok(key.to_byte_array())
    }

    async fn list(&self, owner: [u8; 32], page: Page) -> Result<serde_json::Value, InboxError> {
        let guest = self.guest.as_ref().filter(|g| g.owns(&owner));
        let mut items = sqlx::query_as::<_, Item>(
            "SELECT p.operation, p.amount_msat, floor(extract(epoch FROM p.created_at))::bigint AS created_unix,
               p.paid,
               EXISTS (SELECT 1 FROM personal_issuance i WHERE i.operation = p.operation) AS issued,
               s.state AS proof_state, floor(extract(epoch FROM s.observed_at))::bigint AS last_checked_unix,
               (SELECT floor(extract(epoch FROM max(last_attempt_at)))::bigint FROM personal_publication_relay
                WHERE operation = p.operation AND kind = 'private_delivery') AS last_sent_unix,
               (SELECT count(*) FROM personal_publication_relay WHERE operation = p.operation
                  AND kind = 'private_delivery' AND acknowledged_at IS NOT NULL) AS relay_acknowledgments
             FROM owner_payment_inbox p LEFT JOIN personal_delivery_observation s USING (operation)
             WHERE p.domain = $1 AND p.owner = $2 AND p.invoice_recorded
               AND p.guest_since IS NOT DISTINCT FROM $4::bigint
               AND ($4 IS NULL OR p.name = $5) AND (
                $3::uuid IS NULL OR (p.created_at, p.operation) < (
                    SELECT c.created_at, c.operation FROM owner_payment_inbox c
                    WHERE c.operation = $3 AND c.domain = $1 AND c.owner = $2 AND c.invoice_recorded
                      AND c.guest_since IS NOT DISTINCT FROM $4 AND ($4 IS NULL OR c.name = $5)
                )
             ) ORDER BY p.created_at DESC, p.operation DESC LIMIT 51",
        ).bind(&self.domain).bind(owner.as_slice()).bind(page.before)
          .bind(guest.map(|g| g.since)).bind(guest.map(|g| g.alias.as_str()))
          .fetch_all(&self.db).await.map_err(|_| InboxError::Unavailable)?;
        let next = if items.len() > 50 {
            items.truncate(50);
            items.last().map(|item| item.operation)
        } else {
            None
        };
        Ok(
            serde_json::json!({"payments": items, "next_before": next, "retarget_enabled": guest.is_none() && !self.recovery_relays.is_empty()}),
        )
    }

    async fn export(
        &self,
        owner: [u8; 32],
        operation: Uuid,
        retained: bool,
    ) -> Result<serde_json::Value, InboxError> {
        let guest = self.guest.as_ref().filter(|g| g.owns(&owner));
        let (nonce, ciphertext, gross_msat, admitted, route) = sqlx::query_as::<_,(Vec<u8>,Vec<u8>,i64,Option<i64>,Option<i64>)>(
            "SELECT i.nonce, i.ciphertext, p.amount_msat, p.guest_admitted_us, p.guest_route_version FROM personal_publication_input i
             JOIN owner_payment_inbox p ON p.operation = i.operation
             WHERE p.operation = $1 AND p.domain = $2 AND p.owner = $3
               AND p.guest_since IS NOT DISTINCT FROM $4::bigint
               AND ($4 IS NULL OR p.name = $5)
               AND p.paid AND i.kind = 'private_delivery'",
        )
        .bind(operation)
        .bind(&self.domain)
        .bind(owner.as_slice())
        .bind(guest.map(|g| g.since))
        .bind(guest.map(|g| g.alias.as_str()))
        .fetch_optional(&self.db)
        .await
        .map_err(|_| InboxError::Unavailable)?
        .ok_or(InboxError::Missing)?;
        let manual = match (guest, admitted, route) {
            (Some(g), Some(us), Some(version)) if us >= g.since * 1_000_000 && version > 0 => {
                Some((
                    gross_msat,
                    g.manual_aad(&self.domain, us, version, gross_msat),
                ))
            }
            (None, None, None) => None,
            _ => return Err(InboxError::Missing),
        };
        self.export_proofs(
            operation,
            nonce,
            ciphertext,
            retained.then_some(gross_msat),
            manual,
        )
        .await
    }

    async fn export_proofs(
        &self,
        operation: Uuid,
        nonce: Vec<u8>,
        ciphertext: Vec<u8>,
        gross_msat: Option<i64>,
        manual_guest: Option<(i64, Vec<u8>)>,
    ) -> Result<serde_json::Value, InboxError> {
        let input: PublicationInput = self
            .key
            .open(
                manual_guest
                    .as_ref()
                    .map_or(crate::publication::PUBLICATION_INPUT_AAD, |(_, aad)| {
                        aad.as_slice()
                    }),
                operation,
                ciphertext,
                nonce,
            )
            .map_err(|_| InboxError::Unavailable)?;
        let PublicationInput::Delivery { mint, proofs, .. } = input else {
            return Err(InboxError::Unavailable);
        };
        let _slot = self
            .export_slots
            .try_acquire()
            .map_err(|_| InboxError::Unavailable)?;
        let origin: Url = mint.parse().map_err(|_| InboxError::Unavailable)?;
        let states = checked_proofs(&self.proof_status, &origin, &proofs)
            .await
            .map_err(|_| InboxError::Unavailable)?;
        if let Some((msat, _)) = manual_guest {
            if states.iter().any(|s| *s != SpendState::Unspent) {
                return Err(InboxError::NoProofs);
            }
            retained_terms(
                msat,
                &proofs.iter().map(|p| p.amount).collect::<Vec<_>>(),
                &states,
            )?;
        }
        let gross = gross_msat
            .map(|msat| {
                retained_terms(
                    msat,
                    &proofs.iter().map(|p| p.amount).collect::<Vec<_>>(),
                    &states,
                )
            })
            .transpose()?;
        let remaining: Vec<_> = states
            .into_iter()
            .zip(proofs)
            .filter_map(|(state, proof)| (state == SpendState::Unspent).then_some(proof))
            .collect();
        if remaining.is_empty() {
            return Err(InboxError::NoProofs);
        }
        let sats = remaining.iter().map(|proof| proof.amount).sum::<u64>();
        let encoded = serde_json::to_vec(
            &serde_json::json!({ "token": [{"mint": mint, "proofs": remaining}], "unit": "sat" }),
        )
        .map_err(|_| InboxError::Unavailable)?;
        let mut reply = serde_json::json!({ "token": format!("cashuA{}", URL_SAFE.encode(encoded)), "sats": sats });
        if let Some(gross) = gross {
            reply["receipt"] = serde_json::json!({"operation":operation,"custody":"p2pk-v1","gross_sats":gross,"spent_sats":gross-sats});
        }
        Ok(reply)
    }

    async fn retry(
        &self,
        owner: [u8; 32],
        operation: Uuid,
    ) -> Result<serde_json::Value, InboxError> {
        let allowed: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM personal_publication_input i JOIN owner_payment_inbox p ON p.operation = i.operation
             WHERE p.operation = $1 AND p.domain = $2 AND p.owner = $3 AND p.guest_since IS NULL AND p.paid AND i.kind = 'private_delivery')",
        ).bind(operation).bind(&self.domain).bind(owner.as_slice())
          .fetch_one(&self.db).await.map_err(|_| InboxError::Unavailable)?;
        if !allowed {
            return Err(InboxError::Missing);
        }
        let updated = sqlx::query(
            "UPDATE personal_delivery_observation SET refresh_after = clock_timestamp(),
               next_observation_at = clock_timestamp(), last_user_refresh_at = clock_timestamp()
             WHERE operation = $1 AND state <> 'spent' AND (last_user_refresh_at IS NULL
                OR last_user_refresh_at <= clock_timestamp() - interval '10 minutes')",
        )
        .bind(operation)
        .execute(&self.db)
        .await
        .map_err(|_| InboxError::Unavailable)?;
        Ok(serde_json::json!({ "refresh_scheduled": updated.rows_affected() == 1 }))
    }

    async fn retarget(
        &self,
        owner: [u8; 32],
        transport: secp256k1::XOnlyPublicKey,
        target: Target,
    ) -> Result<serde_json::Value, InboxError> {
        let (nonce, ciphertext): (Vec<u8>, Vec<u8>) = sqlx::query_as(
            "SELECT i.nonce, i.ciphertext FROM personal_publication_input i
             JOIN owner_payment_inbox p ON p.operation = i.operation WHERE p.operation=$1
             AND p.domain=$2 AND p.owner=$3 AND p.guest_since IS NULL AND p.paid AND i.kind='private_delivery'",
        )
        .bind(target.operation)
        .bind(&self.domain)
        .bind(owner.as_slice())
        .fetch_optional(&self.db)
        .await
        .map_err(|_| InboxError::Unavailable)?
        .ok_or(InboxError::Missing)?;
        let input: PublicationInput = self
            .key
            .open(
                b"cas-publication-input-v1",
                target.operation,
                ciphertext,
                nonce,
            )
            .map_err(|_| InboxError::Unavailable)?;
        let PublicationInput::Delivery { request, mint, .. } = input else {
            return Err(InboxError::Unavailable);
        };
        let mint = mint.parse().map_err(|_| InboxError::Unavailable)?;
        let replacement = LockedRequest::retarget(
            &request,
            &target.wallet_request,
            &mint,
            &self.recovery_relays,
        )
        .map_err(|_| InboxError::InvalidTransport)?;
        if replacement.transport_key() != transport {
            return Err(InboxError::Auth);
        }
        let (nonce, ciphertext) = self
            .key
            .seal(
                RECOVERY_TARGET_AAD,
                target.operation,
                replacement.direct_request(),
            )
            .map_err(|_| InboxError::Unavailable)?;
        let scheduled: bool =
            sqlx::query_scalar("SELECT queue_verified_recovery_transport($1,$2,$3,$4,$5)")
                .bind(target.operation)
                .bind(&self.domain)
                .bind(owner.as_slice())
                .bind(nonce.as_slice())
                .bind(ciphertext)
                .fetch_one(&self.db)
                .await
                .map_err(|_| InboxError::Unavailable)?;
        Ok(serde_json::json!({"refresh_scheduled":scheduled}))
    }
}

async fn challenge<S: ProofStatus + Send + Sync + 'static>(
    State(inbox): State<Arc<Inbox<S>>>,
    Json(input): Json<ChallengeRequest>,
) -> Response {
    respond(
        inbox
            .new_challenge(input.action)
            .await
            .map(|url| serde_json::json!({ "sign_url": url })),
    )
}

async fn list<S: ProofStatus + Send + Sync + 'static>(
    State(inbox): State<Arc<Inbox<S>>>,
    OriginalUri(uri): OriginalUri,
    Query(challenge): Query<Challenge>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    respond(
        async {
            let owner = inbox
                .authorize(Action::List, &uri, &challenge.challenge, &headers, &body)
                .await?;
            let input: Page = serde_json::from_slice(&body).map_err(|_| InboxError::Request)?;
            custody_mode(input.custody.as_deref())?;
            inbox.list(owner, input).await
        }
        .await,
    )
}

async fn export<S: ProofStatus + Send + Sync + 'static>(
    State(inbox): State<Arc<Inbox<S>>>,
    OriginalUri(uri): OriginalUri,
    Query(challenge): Query<Challenge>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    respond(
        async {
            let owner = inbox
                .authorize(Action::Export, &uri, &challenge.challenge, &headers, &body)
                .await?;
            let input: ExportInput =
                serde_json::from_slice(&body).map_err(|_| InboxError::Request)?;
            inbox
                .export(owner, input.operation, input.retained()?)
                .await
        }
        .await,
    )
}

async fn retry<S: ProofStatus + Send + Sync + 'static>(
    State(inbox): State<Arc<Inbox<S>>>,
    OriginalUri(uri): OriginalUri,
    Query(challenge): Query<Challenge>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    respond(
        async {
            let owner = inbox
                .authorize(Action::Retry, &uri, &challenge.challenge, &headers, &body)
                .await?;
            let input: Operation =
                serde_json::from_slice(&body).map_err(|_| InboxError::Request)?;
            inbox.retry(owner, input.operation).await
        }
        .await,
    )
}

async fn retarget<S: ProofStatus + Send + Sync + 'static>(
    State(inbox): State<Arc<Inbox<S>>>,
    OriginalUri(uri): OriginalUri,
    Query(challenge): Query<Challenge>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    respond(
        async {
            let owner = inbox
                .authorize(
                    Action::Retarget,
                    &uri,
                    &challenge.challenge,
                    &headers,
                    &body,
                )
                .await?;
            let input: Target = serde_json::from_slice(&body).map_err(|_| InboxError::Request)?;
            let mut supplied = headers.get_all(TRANSPORT_AUTHORIZATION).iter();
            let signature = supplied
                .next()
                .and_then(|value| value.to_str().ok())
                .ok_or(InboxError::Auth)?;
            if supplied.next().is_some() {
                return Err(InboxError::Auth);
            }
            let mut url = inbox
                .origin
                .join(RETARGET)
                .map_err(|_| InboxError::Configuration)?;
            url.set_query(uri.query());
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| InboxError::Unavailable)?
                .as_secs();
            let transport =
                authorize(signature, url.as_str(), &body, now).ok_or(InboxError::Auth)?;
            inbox.retarget(owner, transport, input).await
        }
        .await,
    )
}

fn respond(result: Result<serde_json::Value, InboxError>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => {
            let (status, reason) = match error {
                InboxError::Configuration | InboxError::Unavailable => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Recovery temporarily unavailable",
                ),
                InboxError::Auth => (StatusCode::UNAUTHORIZED, "Use a fresh signed challenge"),
                InboxError::SessionAuth => (
                    StatusCode::UNAUTHORIZED,
                    "Use a fresh automatic inbox session",
                ),
                InboxError::Upgrade => (
                    StatusCode::FORBIDDEN,
                    "Keep your encrypted backup and code. Close older tabs on all devices. Reopen the updated wallet on one device and choose Settings, then Find issued receipts.",
                ),
                InboxError::Request => (StatusCode::BAD_REQUEST, "Invalid recovery request"),
                InboxError::InvalidTransport => (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "Use a locked wallet request with the original spending key and approved relays",
                ),
                InboxError::Missing => (StatusCode::NOT_FOUND, "Payment unavailable"),
                InboxError::NoProofs => (
                    StatusCode::CONFLICT,
                    "No proofs currently confirmed unspent",
                ),
            };
            (status, Json(serde_json::json!({ "error": reason }))).into_response()
        }
    }
}

async fn private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response.headers_mut().insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
    response
}

/// The public edge does not hold the inbox decryption key.
pub fn edge_router(socket: &std::path::Path) -> Result<Router, &'static str> {
    edge_router_with_wallet(socket, None)
}

pub fn edge_router_with_wallet(
    socket: &std::path::Path,
    wallet: Option<&WalletBrowser>,
) -> Result<Router, &'static str> {
    edge_router_with_automatic(socket, wallet, false)
}

pub fn edge_router_with_automatic(
    socket: &std::path::Path,
    wallet: Option<&WalletBrowser>,
    automatic: bool,
) -> Result<Router, &'static str> {
    if !socket.is_absolute() {
        return Err("invalid inbox socket path");
    }
    let client = crate::http_client::builder()
        .unix_socket(socket)
        .no_proxy()
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(2))
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|_| "invalid inbox socket client")?;
    let mut wallet_routes = Router::new()
        .route(CHALLENGE, post(forward))
        .route(LIST, post(forward))
        .route(EXPORT, post(forward));
    if automatic {
        for path in automatic::PATHS {
            wallet_routes = wallet_routes.route(path, post(forward));
        }
    }
    let wallet_routes = wallet_routes.with_state(client.clone());
    let wallet_routes = match wallet {
        Some(wallet) => wallet.allow(wallet_routes),
        None => wallet_routes,
    };
    let retry = Router::new()
        .route(RETRY, post(forward))
        .with_state(client.clone());
    let retarget = Router::new()
        .route(RETARGET, post(forward))
        .layer(DefaultBodyLimit::max(12_288))
        .with_state(client);
    Ok(wallet_routes
        .merge(retry)
        .layer(DefaultBodyLimit::max(2048))
        .merge(retarget)
        .layer(middleware::map_response(private)))
}

async fn forward(
    State(client): State<reqwest::Client>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(target) = uri.path_and_query() else {
        return respond(Err(InboxError::Request));
    };
    if target.as_str().len() > 512
        || !([CHALLENGE, LIST, EXPORT, RETRY, RETARGET].contains(&uri.path())
            || automatic::PATHS.contains(&uri.path()))
    {
        return respond(Err(InboxError::Request));
    }
    let mut request = client.post(format!("http://inbox{target}")).body(body);
    for name in [header::CONTENT_TYPE, header::AUTHORIZATION] {
        let mut values = headers.get_all(&name).iter();
        if let Some(value) = values.next() {
            if values.next().is_some() || value.as_bytes().len() > 22_000 {
                return respond(Err(InboxError::Request));
            }
            let mut value = value.clone();
            if name == header::AUTHORIZATION {
                value.set_sensitive(true);
            }
            request = request.header(name, value);
        }
    }
    if uri.path() == RETARGET {
        let mut values = headers.get_all(TRANSPORT_AUTHORIZATION).iter();
        if let Some(value) = values.next() {
            if values.next().is_some() || value.as_bytes().len() > 22_000 {
                return respond(Err(InboxError::Request));
            }
            request = request.header(TRANSPORT_AUTHORIZATION, value.clone());
        }
    }
    let Ok(reply) = request.send().await else {
        return respond(Err(InboxError::Unavailable));
    };
    let status = reply.status();
    let Ok(body) = crate::provider::read_bounded(reply).await else {
        return respond(Err(InboxError::Unavailable));
    };
    match serde_json::from_slice::<serde_json::Value>(&body) {
        Ok(json) => (status, Json(json)).into_response(),
        Err(_) => (
            status,
            Json(serde_json::json!({"error":"Recovery request failed"})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod retained_checks {
    use super::{SpendState::*, retained_terms};
    #[test]
    fn pending_never_becomes_a_final_partial_export() {
        for states in [[Pending, Unspent], [Spent, Pending], [Pending, Pending]] {
            assert!(retained_terms(3000, &[1, 2], &states).is_err());
        }
        for states in [[Unspent, Unspent], [Spent, Unspent], [Unspent, Spent]] {
            assert_eq!(retained_terms(3000, &[1, 2], &states).ok(), Some(3));
        }
        assert!(retained_terms(2000, &[1, 2], &[Spent, Unspent]).is_err());
        assert!(retained_terms(3000, &[1, 2], &[Unspent]).is_err());
    }
}

#[test]
fn retained_modes_are_explicit() {
    let yes = Some(std::ffi::OsStr::new("yes"));
    assert_eq!(negotiate(None, None), Ok(false));
    assert_eq!(negotiate(yes, None), Err(InboxError::Upgrade));
    assert_eq!(negotiate(yes, Some("p2pk-v1")), Ok(true));
    assert!(negotiate(None, Some("p2pk-v1")).is_err());
    assert!(negotiate(yes, Some("future")).is_err());
    assert!(negotiate(Some(std::ffi::OsStr::new("")), None).is_err());
}
