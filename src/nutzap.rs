//! Consent to display a recipient's independently signed NIP-61 preferences.

use secp256k1::XOnlyPublicKey;
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, types::Json};
use url::Url;

use crate::{enrollment::EnrollmentError as Error, nostr::Event};

pub(crate) const PATH: &str = "/api/v1/account/nutzap";
pub(crate) const CHALLENGE: &str = "/api/v1/account/nutzap/challenge";

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Read,
    Publish { revision: i64, event: String },
    Hide { revision: i64 },
}

#[derive(Serialize)]
pub(crate) struct Capability {
    author: String,
    receiving_key: String,
    sat_mints: Vec<String>,
    relays: Vec<String>,
    event_id: String,
}

#[derive(Default, Serialize)]
pub(crate) struct Preference {
    revision: i64,
    capability: Option<serde_json::Value>,
}

fn public_url(value: &str, scheme: &str) -> bool {
    if value.len() > 512
        || !value.is_ascii()
        || !value
            .split_once("://")
            .is_some_and(|(prefix, rest)| prefix == scheme && !rest.starts_with('/'))
        || value.contains('\\')
        || value
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return false;
    }
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    url.scheme() == scheme
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.domain().is_some_and(|host| {
            let host = host.trim_end_matches('.');
            host.contains('.')
                && ![".localhost", ".local", ".internal", ".onion", ".arpa"]
                    .iter()
                    .any(|suffix| host.ends_with(suffix))
        })
}

fn parse(raw: &str, owner: XOnlyPublicKey, now: u64) -> Result<(i64, Vec<u8>, Capability), Error> {
    let (event, author) = Event::verify(raw.as_bytes()).ok_or(Error::Request)?;
    if event.kind != 10019
        || author != owner
        || event.created_at == 0
        || event.created_at > now.saturating_add(15)
    {
        return Err(Error::Request);
    }
    let key = event
        .exactly_one_value("pubkey")
        .ok_or(Error::Request)?
        .parse::<XOnlyPublicKey>()
        .map_err(|_| Error::Request)?;
    if key == author {
        return Err(Error::Request);
    }
    let mut sat_mints = Vec::new();
    let mut relays = Vec::new();
    for tag in &event.tags {
        match tag.as_slice() {
            [kind, value, units @ ..] if kind == "mint" => {
                if !public_url(value, "https") {
                    return Err(Error::Request);
                }
                if (units.is_empty() || units.iter().any(|unit| unit == "sat"))
                    && !sat_mints.contains(value)
                {
                    sat_mints.push(value.clone());
                }
            }
            [kind, value] if kind == "relay" => {
                if !public_url(value, "wss") {
                    return Err(Error::Request);
                }
                if !relays.contains(value) {
                    relays.push(value.clone());
                }
            }
            [kind, ..] if kind == "mint" || kind == "relay" => return Err(Error::Request),
            _ => (),
        }
    }
    if sat_mints.is_empty() || relays.is_empty() {
        return Err(Error::Request);
    }
    let time = i64::try_from(event.created_at).map_err(|_| Error::Request)?;
    let id = hex::decode(&event.id).map_err(|_| Error::Request)?;
    Ok((
        time,
        id,
        Capability {
            author: event.pubkey,
            receiving_key: key.to_string(),
            sat_mints,
            relays,
            event_id: event.id,
        },
    ))
}

pub(crate) async fn apply(
    db: &PgPool,
    domain: &str,
    owner: XOnlyPublicKey,
    action: Action,
    now: u64,
) -> Result<Preference, Error> {
    let owner_bytes = owner.to_byte_array();
    match action {
        Action::Read => {
            let row = sqlx::query_as::<_, (i64, Option<Json<serde_json::Value>>)>(
                "SELECT revision, capability FROM nutzap_preference WHERE owner=$1 AND domain=$2",
            )
            .bind(owner_bytes.as_slice())
            .bind(domain)
            .fetch_optional(db)
            .await
            .map_err(|_| Error::Storage)?;
            Ok(
                row.map_or_else(Preference::default, |(revision, capability)| Preference {
                    revision,
                    capability: capability.map(|value| value.0),
                }),
            )
        }
        Action::Publish { revision, event } => {
            let (time, id, capability) = parse(&event, owner, now)?;
            let next = revision
                .checked_add(1)
                .filter(|_| revision >= 0)
                .ok_or(Error::Request)?;
            let capability = serde_json::to_value(capability).map_err(|_| Error::Storage)?;
            let write = sqlx::query(
                "INSERT INTO nutzap_preference (owner, domain, revision, event_time, event_id, capability)
                 SELECT $1,$2,$4,$5,$6,$7 WHERE $3=0 OR EXISTS (
                    SELECT 1 FROM nutzap_preference WHERE owner=$1 AND domain=$2 AND revision=$3
                 ) ON CONFLICT (owner,domain) DO UPDATE SET revision=$4, event_time=$5, event_id=$6, capability=$7
                 WHERE nutzap_preference.revision=$3 AND (
                    nutzap_preference.event_time<$5 OR
                    (nutzap_preference.event_time=$5 AND nutzap_preference.event_id >= $6)
                 )"
            ).bind(owner_bytes.as_slice()).bind(domain).bind(revision).bind(next).bind(time).bind(id)
             .bind(Json(&capability)).execute(db).await.map_err(|_| Error::Storage)?;
            if write.rows_affected() != 1 {
                return Err(Error::StaleVersion);
            }
            Ok(Preference {
                revision: next,
                capability: Some(capability),
            })
        }
        Action::Hide { revision } => {
            let next = revision
                .checked_add(1)
                .filter(|_| revision > 0)
                .ok_or(Error::Request)?;
            let write = sqlx::query(
                "UPDATE nutzap_preference SET revision=$4, capability=NULL
                WHERE owner=$1 AND domain=$2 AND revision=$3",
            )
            .bind(owner_bytes.as_slice())
            .bind(domain)
            .bind(revision)
            .bind(next)
            .execute(db)
            .await
            .map_err(|_| Error::Storage)?;
            if write.rows_affected() != 1 {
                return Err(Error::StaleVersion);
            }
            Ok(Preference {
                revision: next,
                capability: None,
            })
        }
    }
}
