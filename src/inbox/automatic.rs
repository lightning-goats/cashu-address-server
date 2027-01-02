//! Short-lived browser access to new ordinary payments for one signed owner.

mod guest;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, OriginalUri, Query, State},
    http::{HeaderMap, header},
    response::Response,
    routing::post,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use secp256k1::XOnlyPublicKey;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{Action, Challenge, ExportInput, Inbox, InboxError, Page, respond};
use crate::proof_state::ProofStatus;

const CHALLENGE: &str = "/api/v1/inbox/automatic/challenge";
pub(super) const SESSION: &str = "/api/v1/inbox/automatic/session";
const POLL: &str = "/api/v1/inbox/automatic/poll";
const EXPORT: &str = "/api/v1/inbox/automatic/export";
pub(super) const PATHS: [&str; 4] = [CHALLENGE, SESSION, POLL, EXPORT];

const SESSION_IDLE_LIMIT: Duration = Duration::from_secs(600);
const SESSION_ABSOLUTE_LIMIT: Duration = Duration::from_secs(8 * 60 * 60);
const MAX_SESSIONS: usize = 32;
const MAX_GUEST_SESSIONS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Principal {
    Incumbent,
    Guest,
}

pub struct AutomaticInbox {
    pub(super) alias: String,
    since: i64,
}

struct Automatic<S> {
    inbox: Arc<Inbox<S>>,
    owner: [u8; 32],
    scope: AutomaticInbox,
    sessions: Sessions,
}

#[derive(Default)]
struct Sessions(Mutex<HashMap<[u8; 32], Deadlines>>);

struct Deadlines {
    principal: Principal,
    idle: Instant,
    absolute: Instant,
}

impl Sessions {
    fn issue(&self, now: Instant, principal: Principal) -> Result<String, InboxError> {
        let mut sessions = self.0.lock().map_err(|_| InboxError::Unavailable)?;
        sessions.retain(|_, deadline| deadline.idle > now);
        let secret: [u8; 32] = rand::random();
        let digest = Sha256::digest(secret).into();
        if sessions.len() >= MAX_SESSIONS
            || sessions.contains_key(&digest)
            || (principal == Principal::Guest
                && sessions
                    .values()
                    .filter(|s| s.principal == principal)
                    .count()
                    >= MAX_GUEST_SESSIONS)
        {
            return Err(InboxError::Unavailable);
        }
        sessions.insert(
            digest,
            Deadlines {
                principal,
                idle: now + SESSION_IDLE_LIMIT,
                absolute: now + SESSION_ABSOLUTE_LIMIT,
            },
        );
        Ok(URL_SAFE_NO_PAD.encode(secret))
    }

    fn check(
        &self,
        headers: &HeaderMap,
        now: Instant,
    ) -> Result<([u8; 32], Principal), InboxError> {
        let mut headers = headers.get_all(header::AUTHORIZATION).iter();
        let token = headers
            .next()
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .filter(|token| token.len() == 43 && headers.next().is_none())
            .ok_or(InboxError::SessionAuth)?;
        let mut secret = [0; 32];
        if URL_SAFE_NO_PAD.decode_slice(token, &mut secret).ok() != Some(secret.len()) {
            return Err(InboxError::SessionAuth);
        }
        let digest: [u8; 32] = Sha256::digest(secret).into();
        let mut sessions = self.0.lock().map_err(|_| InboxError::Unavailable)?;
        sessions.retain(|_, deadline| deadline.idle > now);
        sessions
            .get(&digest)
            .map(|s| (digest, s.principal))
            .ok_or(InboxError::SessionAuth)
    }

    fn refresh(&self, digest: [u8; 32], now: Instant) -> Result<u64, InboxError> {
        let mut sessions = self.0.lock().map_err(|_| InboxError::Unavailable)?;
        let deadline = sessions
            .get_mut(&digest)
            .filter(|deadline| deadline.idle > now)
            .ok_or(InboxError::SessionAuth)?;
        deadline.idle = deadline
            .idle
            .max((now + SESSION_IDLE_LIMIT).min(deadline.absolute));
        Ok(deadline
            .idle
            .duration_since(now)
            .min(SESSION_IDLE_LIMIT)
            .as_secs())
    }
}

impl AutomaticInbox {
    pub fn new(alias: String, since: i64) -> Result<Self, &'static str> {
        if !crate::lnurl::valid_name(&alias) || !(1..=253_402_300_799).contains(&since) {
            return Err("invalid automatic inbox alias or cutoff");
        }
        Ok(Self { alias, since })
    }

    pub(super) fn router<S: ProofStatus + Send + Sync + 'static>(
        self,
        inbox: Arc<Inbox<S>>,
        owner: XOnlyPublicKey,
    ) -> Router {
        Router::new()
            .route(CHALLENGE, post(challenge::<S>))
            .route(SESSION, post(session::<S>))
            .route(POLL, post(poll::<S>))
            .route(EXPORT, post(export::<S>))
            .layer(DefaultBodyLimit::max(2048))
            .with_state(Arc::new(Automatic {
                inbox,
                owner: owner.to_byte_array(),
                scope: self,
                sessions: Sessions::default(),
            }))
    }
}

impl<S: ProofStatus + Send + Sync + 'static> Automatic<S> {
    async fn poll(&self, page: Page) -> Result<(Vec<Uuid>, Option<Uuid>), InboxError> {
        let mut operations: Vec<Uuid> = sqlx::query_scalar(
            "SELECT p.operation FROM owner_payment_inbox p
             JOIN personal_publication_input i ON i.operation = p.operation AND i.kind = 'private_delivery'
             LEFT JOIN personal_delivery_observation s ON s.operation = p.operation
             WHERE p.domain = $1 AND p.owner = $2 AND p.name = $3
               AND p.automatic_admitted_at >= to_timestamp($4::bigint)
               AND s.state IS DISTINCT FROM 'spent'
               AND ($5::uuid IS NULL OR (p.created_at, p.operation) < (
                 SELECT c.created_at, c.operation FROM owner_payment_inbox c
                 WHERE c.operation = $5 AND c.domain = $1 AND c.owner = $2 AND c.name = $3
                   AND c.automatic_admitted_at >= to_timestamp($4::bigint)
               ))
             ORDER BY p.created_at DESC, p.operation DESC LIMIT 51",
        )
        .bind(&self.inbox.domain)
        .bind(self.owner.as_slice())
        .bind(&self.scope.alias)
        .bind(self.scope.since)
        .bind(page.before)
        .fetch_all(&self.inbox.db)
        .await
        .map_err(|_| InboxError::Unavailable)?;
        let next = if operations.len() > 50 {
            operations.truncate(50);
            operations.last().copied()
        } else {
            None
        };
        Ok((operations, next))
    }

    async fn export(&self, operation: Uuid, retained: bool) -> Result<Value, InboxError> {
        let (nonce, ciphertext, gross_msat) = sqlx::query_as(
            "SELECT i.nonce, i.ciphertext, p.amount_msat FROM personal_publication_input i
             JOIN owner_payment_inbox p ON p.operation = i.operation
             WHERE p.operation = $1 AND p.domain = $2 AND p.owner = $3 AND p.name = $4
               AND p.automatic_admitted_at >= to_timestamp($5::bigint) AND i.kind = 'private_delivery'",
        )
        .bind(operation)
        .bind(&self.inbox.domain)
        .bind(self.owner.as_slice())
        .bind(&self.scope.alias)
        .bind(self.scope.since)
        .fetch_optional(&self.inbox.db)
        .await
        .map_err(|_| InboxError::Unavailable)?
        .ok_or(InboxError::Missing)?;
        self.inbox
            .export_proofs(
                operation,
                nonce,
                ciphertext,
                retained.then_some(gross_msat),
                None,
            )
            .await
    }
}

fn parse_object<T: DeserializeOwned>(body: &[u8]) -> Result<T, InboxError> {
    if body
        .iter()
        .copied()
        .find(|byte| !byte.is_ascii_whitespace())
        != Some(b'{')
    {
        return Err(InboxError::Request);
    }
    serde_json::from_slice(body).map_err(|_| InboxError::Request)
}

fn empty_object(body: &[u8]) -> Result<(), InboxError> {
    if parse_object::<Value>(body)? != json!({}) {
        return Err(InboxError::Request);
    }
    Ok(())
}

async fn challenge<S: ProofStatus + Send + Sync + 'static>(
    State(automatic): State<Arc<Automatic<S>>>,
    OriginalUri(uri): OriginalUri,
    body: Bytes,
) -> Response {
    respond(
        async {
            if uri.query().is_some() {
                return Err(InboxError::Request);
            }
            if !body.is_empty() {
                empty_object(&body)?;
            }
            let sign_url = automatic
                .inbox
                .new_challenge(Action::AutomaticSession)
                .await?;
            Ok(json!({"sign_url": sign_url}))
        }
        .await,
    )
}

async fn session<S: ProofStatus + Send + Sync + 'static>(
    State(automatic): State<Arc<Automatic<S>>>,
    OriginalUri(uri): OriginalUri,
    Query(challenge): Query<Challenge>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    respond(
        async {
            empty_object(&body)?;
            let owner = automatic
                .inbox
                .authorize(
                    Action::AutomaticSession,
                    &uri,
                    &challenge.challenge,
                    &headers,
                    &body,
                )
                .await?;
            let principal = if owner == automatic.owner {
                Principal::Incumbent
            } else if automatic
                .inbox
                .guest
                .as_ref()
                .is_some_and(|g| g.owns(&owner) && g.automatic_since.is_some())
            {
                Principal::Guest
            } else {
                return Err(InboxError::Auth);
            };
            let token = automatic.sessions.issue(Instant::now(), principal)?;
            Ok(json!({"token": token, "expires_in": SESSION_IDLE_LIMIT.as_secs()}))
        }
        .await,
    )
}

async fn poll<S: ProofStatus + Send + Sync + 'static>(
    State(automatic): State<Arc<Automatic<S>>>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    respond(
        async {
            let (digest, principal) = automatic.sessions.check(&headers, Instant::now())?;
            if uri.query().is_some() {
                return Err(InboxError::Request);
            }
            let page: Page=parse_object(&body)?;
            super::custody_mode(page.custody.as_deref())?;
            let (operations, next_before) = match principal {
                Principal::Incumbent => automatic.poll(page).await?,
                Principal::Guest => automatic.guest_poll(page).await?,
            };
            let expires_in = automatic.sessions.refresh(digest, Instant::now())?;
            Ok(json!({"operations": operations, "next_before": next_before, "expires_in": expires_in}))
        }
        .await,
    )
}

async fn export<S: ProofStatus + Send + Sync + 'static>(
    State(automatic): State<Arc<Automatic<S>>>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    respond(
        async {
            let session = automatic.sessions.check(&headers, Instant::now())?;
            if uri.query().is_some() {
                return Err(InboxError::Request);
            }
            let input: ExportInput = parse_object(&body)?;
            let response = match session.1 {
                Principal::Incumbent => automatic.export(input.operation, input.retained()?).await,
                Principal::Guest => {
                    automatic
                        .guest_export(input.operation, input.retained()?)
                        .await
                }
            }?;
            // Mint status can finish after the signed session expires.
            // An export never extends either deadline.
            if automatic.sessions.check(&headers, Instant::now())? != session {
                return Err(InboxError::SessionAuth);
            }
            Ok(response)
        }
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_principals_cannot_consume_all_incumbent_sessions() {
        let sessions = Sessions::default();
        let now = Instant::now();
        let mut headers = HeaderMap::new();
        for _ in 0..MAX_GUEST_SESSIONS {
            let token = sessions.issue(now, Principal::Guest).unwrap();
            headers.insert(
                header::AUTHORIZATION,
                format!("Bearer {token}").parse().unwrap(),
            );
            let (digest, principal) = sessions.check(&headers, now).unwrap();
            assert_eq!(principal, Principal::Guest);
            assert!(sessions.refresh(digest, now).is_ok());
            assert_eq!(sessions.check(&headers, now).unwrap(), (digest, principal));
        }
        assert_eq!(
            sessions.issue(now, Principal::Guest),
            Err(InboxError::Unavailable)
        );
        let token = sessions.issue(now, Principal::Incumbent).unwrap();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        assert_eq!(
            sessions.check(&headers, now).unwrap().1,
            Principal::Incumbent
        );
        assert!(
            sessions
                .issue(now + SESSION_IDLE_LIMIT, Principal::Guest)
                .is_ok()
        );
    }

    #[test]
    fn sessions_are_bounded_and_expire_at_the_deadline() {
        let sessions = Sessions::default();
        let now = Instant::now();
        let token = sessions.issue(now, Principal::Incumbent).unwrap();
        assert_eq!(token.len(), 43);
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        let (digest, _) = sessions
            .check(&headers, now + SESSION_IDLE_LIMIT - Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            Sessions::default().check(&headers, now),
            Err(InboxError::SessionAuth)
        );
        for _ in 1..MAX_SESSIONS {
            sessions.issue(now, Principal::Incumbent).unwrap();
        }
        assert_eq!(
            sessions.issue(now, Principal::Incumbent),
            Err(InboxError::Unavailable)
        );
        let expired = now + SESSION_IDLE_LIMIT;
        assert_eq!(
            sessions.refresh(digest, expired),
            Err(InboxError::SessionAuth)
        );
        assert_eq!(
            sessions.check(&headers, expired),
            Err(InboxError::SessionAuth)
        );
        assert!(sessions.issue(expired, Principal::Incumbent).is_ok());
    }

    #[test]
    fn active_polls_extend_idle_expiry_until_the_absolute_limit() {
        let sessions = Sessions::default();
        let issued = Instant::now();
        let token = sessions.issue(issued, Principal::Guest).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        let limit = SESSION_ABSOLUTE_LIMIT.as_secs();
        let poll_interval = 5 * 60;
        for elapsed in (poll_interval..limit).step_by(poll_interval as usize) {
            let now = issued + Duration::from_secs(elapsed);
            let (digest, _) = sessions.check(&headers, now).unwrap();
            assert_eq!(
                sessions.refresh(digest, now),
                Ok((limit - elapsed).min(SESSION_IDLE_LIMIT.as_secs()))
            );
        }
        let absolute_deadline = issued + SESSION_ABSOLUTE_LIMIT;
        let last_second = absolute_deadline - Duration::from_secs(1);
        let (digest, _) = sessions.check(&headers, last_second).unwrap();
        assert_eq!(sessions.refresh(digest, last_second), Ok(1));
        assert_eq!(
            sessions.refresh(digest, absolute_deadline),
            Err(InboxError::SessionAuth)
        );
        assert_eq!(
            sessions.check(&headers, absolute_deadline),
            Err(InboxError::SessionAuth)
        );
    }
}
