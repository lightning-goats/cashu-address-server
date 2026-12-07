//! Signed delivery to vetted HTTPS destinations under a dedicated worker role.

use std::{collections::HashSet, net::SocketAddr, time::Duration};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use url::{Host, Url};
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub enum WebhookError {
    Configuration,
    Storage,
}

pub struct DestinationPolicy {
    allowed: HashSet<String>,
}

impl DestinationPolicy {
    pub fn new(hosts: &str) -> Result<Self, WebhookError> {
        let allowed: HashSet<String> = hosts.split_whitespace().map(str::to_owned).collect();
        if allowed.is_empty()
            || allowed.len() > 64
            || allowed.iter().any(|host| {
                !host.contains('.')
                    || host.ends_with('.')
                    || Url::parse(&format!("https://{host}/"))
                        .ok()
                        .is_none_or(|url| {
                            !matches!(url.host(), Some(Host::Domain(domain)) if domain == host)
                                || url.as_str() != format!("https://{host}/")
                        })
            })
        {
            return Err(WebhookError::Configuration);
        }
        Ok(Self { allowed })
    }

    pub fn parse(&self, input: &str) -> Option<Url> {
        if input.len() > 1024 {
            return None;
        }
        let url = Url::parse(input).ok()?;
        let host = url.domain()?;
        (self.allowed.contains(host)
            && url.scheme() == "https"
            && url.port_or_known_default() == Some(443)
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.as_str().len() <= 1024)
            .then_some(url)
    }
}

pub struct SigningKey(Ed25519KeyPair);

#[derive(Serialize)]
pub struct PublicKeyInfo {
    key_id: String,
    ed25519: String,
}

impl SigningKey {
    pub fn load_der(der: &[u8]) -> Result<Self, WebhookError> {
        Ed25519KeyPair::from_pkcs8_maybe_unchecked(der)
            .map(Self)
            .map_err(|_| WebhookError::Configuration)
    }

    pub fn public_key(&self) -> PublicKeyInfo {
        let public = self.0.public_key().as_ref();
        PublicKeyInfo {
            key_id: hex::encode(Sha256::digest(public)),
            ed25519: URL_SAFE_NO_PAD.encode(public),
        }
    }

    fn sign(&self, event_id: &str, sent_unix: u64, body: &str) -> String {
        let input = format!("CAS-Webhook-V1\n{event_id}\n{sent_unix}\n{body}");
        URL_SAFE_NO_PAD.encode(self.0.sign(input.as_bytes()).as_ref())
    }
}

pub struct WebhookRequest {
    pub destination: Url,
    pub event_id: String,
    pub sent_unix: u64,
    pub key_id: String,
    pub signature: String,
    pub body: String,
}

pub trait WebhookTransport: Send + Sync {
    fn post(&self, request: WebhookRequest) -> impl Future<Output = bool> + Send;
}

pub struct PublicHttps;

impl WebhookTransport for PublicHttps {
    async fn post(&self, request: WebhookRequest) -> bool {
        let Some(host) = request.destination.domain() else {
            return false;
        };
        let addresses: Vec<_> = match tokio::time::timeout(
            Duration::from_secs(3),
            tokio::net::lookup_host((host, 443)),
        )
        .await
        {
            Ok(Ok(addresses)) => addresses.take(17).collect(),
            _ => return false,
        };
        if !public_answers(&addresses) {
            return false;
        }
        post_vetted(request, &addresses, reqwest::Client::builder()).await
    }
}

async fn post_vetted(
    request: WebhookRequest,
    addresses: &[SocketAddr],
    client: reqwest::ClientBuilder,
) -> bool {
    let Some(host) = request.destination.domain() else {
        return false;
    };
    // The validated addresses are pinned for this attempt. The URL keeps
    // the DNS hostname for SNI and TLS certificate verification.
    let client = client
        .resolve_to_addrs(host, addresses)
        .https_only(true)
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(8))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build();
    let Ok(client) = client else { return false };
    client
        .post(request.destination)
        .header("Content-Type", "application/json")
        .header("Idempotency-Key", request.event_id)
        .header("X-CAS-Webhook-Key", request.key_id)
        .header("X-CAS-Webhook-Timestamp", request.sent_unix.to_string())
        .header("X-CAS-Webhook-Signature", request.signature)
        .body(request.body)
        .send()
        .await
        .is_ok_and(|response| response.status().is_success())
}

fn public_answers(addresses: &[SocketAddr]) -> bool {
    (1..=16).contains(&addresses.len())
        && addresses
            .iter()
            .all(|address| crate::relay::public_ip(address.ip()))
}

pub struct Sender<T> {
    db: PgPool,
    policy: DestinationPolicy,
    key: SigningKey,
    transport: T,
}

#[derive(sqlx::FromRow)]
struct Pending {
    event_id: String,
    body: String,
    subscription: Uuid,
    attempts: i32,
}

impl<T: WebhookTransport> Sender<T> {
    pub fn new(db: PgPool, policy: DestinationPolicy, key: SigningKey, transport: T) -> Self {
        Self {
            db,
            policy,
            key,
            transport,
        }
    }

    pub async fn run_one(&self, sent_unix: u64) -> Result<bool, WebhookError> {
        sqlx::query(
            "WITH stale AS (
                SELECT event_id FROM creator_webhook_delivery
                WHERE outcome IS NULL AND attempts = 8 AND lease_until <= statement_timestamp()
                ORDER BY lease_until LIMIT 25 FOR UPDATE SKIP LOCKED
             )
             UPDATE creator_webhook_delivery d
             SET outcome = 'exhausted', finished_at = statement_timestamp(), lease_token = NULL, lease_until = NULL
             FROM stale WHERE d.event_id = stale.event_id",
        ).execute(&self.db).await.map_err(|_| WebhookError::Storage)?;
        let token = Uuid::new_v4();
        let pending = sqlx::query_as::<_, Pending>(
            "WITH next AS (
                SELECT d.event_id FROM creator_webhook_delivery d JOIN creator_webhook_worker_targets s
                    ON d.subscription = s.id
                WHERE d.outcome IS NULL AND d.attempts < 8 AND d.next_attempt_at <= statement_timestamp()
                    AND (d.lease_until IS NULL OR d.lease_until <= statement_timestamp())
                ORDER BY d.next_attempt_at, d.event_id LIMIT 1 FOR UPDATE OF d SKIP LOCKED
             )
             UPDATE creator_webhook_delivery d SET attempts = d.attempts + 1, lease_token = $1,
                lease_until = statement_timestamp() + interval '45 seconds'
             FROM next WHERE d.event_id = next.event_id
             RETURNING d.event_id, d.body, d.subscription, d.attempts",
        ).bind(token).fetch_optional(&self.db).await.map_err(|_| WebhookError::Storage)?;
        let Some(pending) = pending else {
            return Ok(false);
        };
        let destination: Option<String> = sqlx::query_scalar(
            "SELECT s.destination FROM creator_webhook_worker_targets s JOIN creator_webhook_delivery d
             ON s.id = d.subscription
             WHERE s.id = $1 AND d.event_id = $2 AND d.lease_token = $3 AND d.outcome IS NULL",
        ).bind(pending.subscription).bind(&pending.event_id).bind(token).fetch_optional(&self.db)
         .await.map_err(|_| WebhookError::Storage)?;
        let accepted = match destination.and_then(|value| self.policy.parse(&value)) {
            Some(destination) => {
                self.transport
                    .post(WebhookRequest {
                        destination,
                        signature: self.key.sign(&pending.event_id, sent_unix, &pending.body),
                        key_id: self.key.public_key().key_id,
                        sent_unix,
                        event_id: pending.event_id.clone(),
                        body: pending.body,
                    })
                    .await
            }
            None => false,
        };
        let outcome = if accepted {
            Some("delivered")
        } else if pending.attempts == 8 {
            Some("exhausted")
        } else {
            None
        };
        let delay = (5 * 2_i32.pow(pending.attempts.saturating_sub(1) as u32)).min(300)
            + i32::from(rand::random::<u8>() % 8);
        sqlx::query(
            "UPDATE creator_webhook_delivery SET outcome = $3,
               finished_at = CASE WHEN $3::text IS NOT NULL THEN statement_timestamp() END,
               next_attempt_at = statement_timestamp() + make_interval(secs => $4::integer),
               lease_token = NULL, lease_until = NULL
             WHERE event_id = $1 AND lease_token = $2 AND lease_until > statement_timestamp() AND outcome IS NULL",
        ).bind(&pending.event_id).bind(token).bind(outcome).bind(delay)
         .execute(&self.db).await.map_err(|_| WebhookError::Storage)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destinations_and_dns_answers_are_public_and_bounded() {
        let policy = DestinationPolicy::new("events.example.com partner.example.com").unwrap();
        assert!(
            policy
                .parse("https://events.example.com/v1/events")
                .is_some()
        );
        for rejected in [
            "http://events.example.com/v1",
            "https://public.example.com/",
            "https://events.example.com:8443/",
            "https://events.example.com/?token=secretsample",
            "https://events.example.com/#token",
            "https://events.example.com@partner.example.com/",
            "https://127.0.0.1/",
            "https://[::ffff:127.0.0.1]/",
        ] {
            assert!(policy.parse(rejected).is_none(), "{rejected}");
        }
        let public = "8.8.8.8:443".parse().unwrap();
        let ipv6 = "[2606:4700:4700::1111]:443".parse().unwrap();
        assert!(public_answers(&[public, ipv6]));
        for forbidden in [
            "127.0.0.1:443",
            "169.254.169.254:443",
            "100.64.0.1:443",
            "[::ffff:127.0.0.1]:443",
            "[::1]:443",
            "[fd00::1]:443",
            "[fe80::1]:443",
        ] {
            assert!(!public_answers(&[public, forbidden.parse().unwrap()]));
        }
        assert!(!public_answers(&[public; 17]));
        assert!(!public_answers(&[]));
    }

    #[tokio::test]
    #[ignore = "requires tools/webhook-tls/test.sh"]
    async fn posts_only_to_the_pinned_https_host_and_does_not_redirect() {
        let port: u16 = std::env::var("CAS_WEBHOOK_TLS_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let ca = std::fs::read(std::env::var_os("CAS_WEBHOOK_TLS_CA").unwrap()).unwrap();
        let destination = |host: &str, path: &str| WebhookRequest {
            destination: format!("https://{host}:{port}/{path}").parse().unwrap(),
            event_id: "first-event".into(),
            sent_unix: 1_800_000_000,
            key_id: "fixture-key".into(),
            signature: "fixture-signature".into(),
            body: "{\"version\":1}".into(),
        };
        let client = || {
            reqwest::Client::builder()
                .tls_built_in_root_certs(false)
                .add_root_certificate(reqwest::Certificate::from_pem(&ca).unwrap())
        };
        let address = [SocketAddr::from(([127, 0, 0, 1], port))];
        assert!(!public_answers(&address));
        assert!(
            post_vetted(
                destination("events.example.test", "events"),
                &address,
                client()
            )
            .await
        );
        assert!(
            !post_vetted(
                destination("events.example.test", "redirect"),
                &address,
                client()
            )
            .await
        );
        assert!(
            !post_vetted(
                destination("wrong.example.test", "events"),
                &address,
                client()
            )
            .await
        );
    }
}
