//! Opt-in public payment directories and validation of imported Nostr metadata.

use std::{collections::BTreeMap, sync::Arc};

use axum::{
    Json, Router,
    extract::{Path, RawQuery, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Transaction};
use url::Url;

use crate::{lnurl::valid_name, nostr::Event};

#[derive(Debug)]
pub struct ProfileError;

#[derive(Default, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    pub visible: bool,
    pub publish_nip05: bool,
    pub display_name: String,
    pub about: String,
    pub website: String,
}

impl Preferences {
    pub(crate) fn validate(&mut self) -> Result<(), ProfileError> {
        self.display_name = text(&self.display_name, 120, false).ok_or(ProfileError)?;
        self.about = text(&self.about, 1000, true).ok_or(ProfileError)?;
        self.website = if self.website.trim().is_empty() {
            String::new()
        } else {
            https_url(&self.website, 512).ok_or(ProfileError)?
        };
        Ok(())
    }

    pub(crate) async fn save(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        domain: &str,
        owner: &[u8; 32],
    ) -> Result<(), ProfileError> {
        sqlx::query(
            "INSERT INTO public_profile (owner,domain,visible,publish_nip05,display_name,about,website)
             VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT (owner,domain) DO UPDATE SET visible = excluded.visible,
                publish_nip05 = excluded.publish_nip05, display_name = excluded.display_name,
                about = excluded.about, website = excluded.website",
        ).bind(owner.as_slice()).bind(domain).bind(self.visible).bind(self.publish_nip05)
          .bind(&self.display_name).bind(&self.about).bind(&self.website)
          .execute(&mut **tx).await.map_err(|_| ProfileError)?;
        Ok(())
    }

    pub(crate) async fn load(
        db: &PgPool,
        domain: &str,
        owner: &[u8; 32],
    ) -> Result<Self, ProfileError> {
        sqlx::query_as::<_, Self>(
            "SELECT visible, publish_nip05, display_name, about, website FROM public_profile WHERE owner = $1 AND domain = $2",
        ).bind(owner.as_slice()).bind(domain).fetch_optional(db).await
          .map(|result| result.unwrap_or_default()).map_err(|_| ProfileError)
    }
}

fn text(value: &str, maximum: usize, multiline: bool) -> Option<String> {
    let value = value.trim();
    (value.len() <= maximum
        && !value
            .chars()
            .any(|ch| ch.is_control() && !(multiline && ch == '\n')))
    .then(|| value.to_owned())
}

fn https_url(value: &str, maximum: usize) -> Option<String> {
    let url = Url::parse(value.trim()).ok()?;
    let encoded = url.as_str();
    (url.scheme() == "https"
        && url.domain().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && encoded.len() <= maximum)
        .then(|| encoded.to_owned())
}

#[derive(Serialize)]
pub struct SuggestedProfile {
    pub public_key: String,
    pub name: Option<String>,
    pub display_name: Option<String>,
    pub about: Option<String>,
    pub website: Option<String>,
    pub picture: Option<String>,
    pub lud16: Option<String>,
    pub nip05: Option<String>,
}

#[derive(Deserialize)]
struct Metadata {
    name: Option<String>,
    display_name: Option<String>,
    about: Option<String>,
    website: Option<String>,
    picture: Option<String>,
    lud16: Option<String>,
    nip05: Option<String>,
}

pub fn suggest(raw: &[u8]) -> Result<SuggestedProfile, ProfileError> {
    let (event, public_key) = Event::verify(raw).ok_or(ProfileError)?;
    if event.kind != 0 {
        return Err(ProfileError);
    }
    let values: Metadata = serde_json::from_str(&event.content).map_err(|_| ProfileError)?;
    Ok(SuggestedProfile {
        public_key: public_key.to_string(),
        name: values.name.and_then(|value| text(&value, 120, false)),
        display_name: values
            .display_name
            .and_then(|value| text(&value, 120, false)),
        about: values.about.and_then(|value| text(&value, 1000, true)),
        website: values.website.and_then(|value| https_url(&value, 512)),
        picture: values.picture.and_then(|value| https_url(&value, 512)),
        lud16: values.lud16.and_then(|value| text(&value, 253, false)),
        nip05: values.nip05.and_then(|value| text(&value, 253, false)),
    })
}

#[derive(Serialize)]
pub(crate) struct ProfileProposal {
    pub author: String,
    pub kind: u16,
    pub created_at: u64,
    pub tags: Vec<Vec<String>>,
    pub content: String,
    pub previous_address: Option<String>,
}

pub(crate) fn propose(
    raw: &str,
    address: &str,
    replace: bool,
    now: u64,
) -> Result<ProfileProposal, ProfileError> {
    use serde_json::value::RawValue;

    let (event, owner) = Event::verify(raw.as_bytes()).ok_or(ProfileError)?;
    if event.kind != 0 || event.created_at >= now {
        return Err(ProfileError);
    }
    struct UniqueFields;
    impl<'de> serde::de::Visitor<'de> for UniqueFields {
        type Value = BTreeMap<String, Box<RawValue>>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a profile object with unique field names")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut input: A,
        ) -> Result<Self::Value, A::Error> {
            let mut fields = BTreeMap::new();
            while let Some((name, value)) = input.next_entry()? {
                if fields.insert(name, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate profile field"));
                }
            }
            Ok(fields)
        }
    }

    let mut reader = serde_json::Deserializer::from_str(&event.content);
    let mut fields = serde::de::Deserializer::deserialize_map(&mut reader, UniqueFields)
        .map_err(|_| ProfileError)?;
    reader.end().map_err(|_| ProfileError)?;
    let previous = fields
        .get("lud16")
        .filter(|value| value.get() != "null")
        .map(|value| serde_json::from_str::<String>(value.get()))
        .transpose()
        .map_err(|_| ProfileError)?;
    if previous.as_deref() == Some(address)
        || (previous
            .as_ref()
            .is_some_and(|value| !value.trim().is_empty())
            && !replace)
    {
        return Err(ProfileError);
    }
    let value = serde_json::value::to_raw_value(address).map_err(|_| ProfileError)?;
    fields.insert("lud16".to_owned(), value);
    Ok(ProfileProposal {
        author: owner.to_string(),
        kind: 0,
        created_at: now,
        tags: event.tags,
        content: serde_json::to_string(&fields).map_err(|_| ProfileError)?,
        previous_address: previous,
    })
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct LegacyDirectory {
    names: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    relays: BTreeMap<String, Vec<String>>,
}

struct PublicProfiles {
    db: PgPool,
    origin: Url,
    domain: String,
    legacy: LegacyDirectory,
}

#[derive(sqlx::FromRow)]
struct PublicPayment {
    display_name: String,
    about: String,
    website: String,
    direct_request: Option<String>,
    nutzap: Option<sqlx::types::Json<serde_json::Value>>,
}

pub fn router(db: PgPool, origin: Url, legacy: LegacyDirectory) -> Result<Router, ProfileError> {
    let domain = origin.domain().ok_or(ProfileError)?.to_owned();
    if https_url(origin.as_str(), 512).is_none()
        || origin.path() != "/"
        || origin.query().is_some()
        || origin.fragment().is_some()
        || legacy.names.values().any(|value| {
            value
                .parse::<secp256k1::XOnlyPublicKey>()
                .map_or(true, |key| key.to_string() != *value)
        })
    {
        return Err(ProfileError);
    }
    let state = Arc::new(PublicProfiles {
        db,
        origin,
        domain,
        legacy,
    });
    Ok(Router::new()
        .route("/.well-known/nostr.json", get(lookup))
        .route("/api/v1/address/{name}", get(payment_page))
        .route("/{*page}", get(page_route))
        .with_state(state))
}

async fn page_route(
    State(state): State<Arc<PublicProfiles>>,
    Path(page): Path<String>,
) -> Response {
    let Some(name) = page.strip_prefix('@') else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match load_payment(&state, name).await {
        Ok(Some(_)) => crate::site::payment_document().await,
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn lookup(State(state): State<Arc<PublicProfiles>>, RawQuery(query): RawQuery) -> Response {
    let mut directory = state.legacy.clone();
    let query = query.filter(|query| query.len() < 4096).unwrap_or_default();
    let mut names = url::form_urlencoded::parse(query.as_bytes()).filter(|(key, _)| key == "name");
    if let Some((_, name)) = names.next().filter(|_| names.next().is_none())
        && valid_name(&name)
        && !directory.names.contains_key(name.as_ref())
    {
        let name = name.into_owned();
        let result = sqlx::query_scalar::<_, Vec<u8>>(
            "SELECT a.owner FROM payable_address a JOIN public_profile p USING (owner, domain)
             JOIN account u ON a.owner = u.pubkey WHERE a.name = $1 AND a.domain = $2
                 AND p.publish_nip05 AND u.suspended_at IS NULL",
        )
        .bind(&name)
        .bind(&state.domain)
        .fetch_optional(&state.db)
        .await;
        if let Ok(Some(key)) = result {
            directory.names.insert(name, hex::encode(key));
        }
    }
    (
        [
            (
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        Json(directory),
    )
        .into_response()
}

async fn load_payment(
    state: &PublicProfiles,
    name: &str,
) -> Result<Option<PublicPayment>, sqlx::Error> {
    if !valid_name(name) || state.legacy.names.contains_key(name) {
        return Ok(None);
    }
    sqlx::query_as::<_, PublicPayment>(
        "SELECT p.display_name, p.about, p.website, r.public_request AS direct_request, n.capability AS nutzap
         FROM payable_address a JOIN public_profile p USING (owner, domain)
         JOIN account u ON a.owner = u.pubkey
         LEFT JOIN nutzap_preference n ON n.owner = a.owner AND n.domain = a.domain
         JOIN LATERAL (SELECT public_request FROM wallet_route WHERE owner = a.owner AND domain = a.domain
                       ORDER BY version DESC LIMIT 1) r ON true
         WHERE a.name = $1 AND a.domain = $2 AND p.visible AND u.suspended_at IS NULL",
    ).bind(name).bind(&state.domain).fetch_optional(&state.db).await
}

async fn payment_page(
    State(state): State<Arc<PublicProfiles>>,
    Path(name): Path<String>,
) -> Response {
    let payment = match load_payment(&state, &name).await {
        Ok(Some(payment)) => payment,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let Ok(discovery) = state.origin.join(&format!(".well-known/lnurlp/{name}")) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(encoded) = bech32::encode_upper::<bech32::Bech32>(
        bech32::Hrp::parse_unchecked("lnurl"),
        discovery.as_str().as_bytes(),
    ) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "address": format!("{name}@{}", state.domain),
            "display_name": payment.display_name,
            "about": payment.about,
            "website": payment.website,
            "lnurl": encoded,
            "direct_request": payment.direct_request,
            "nutzap": payment.nutzap,
        })),
    )
        .into_response()
}
