//! Bounded, isolated Nostr profile relay access.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path as RoutePath, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::{SinkExt, StreamExt, future::join_all};
use secp256k1::XOnlyPublicKey;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::Semaphore,
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use url::Url;

use crate::{
    enrollment::{Enrollment, EnrollmentError},
    nostr::Event,
    relay::{connect_public, publish_on_socket, valid_relay},
};

const LOOKUP: &str = "/api/v1/profile-relay/{author}";
const PUBLISH: &str = "/api/v1/profile-relay/publish";
const MAX_PUBLICATION_BODY: usize = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProfilePublication {
    pub previous: String,
    pub address: String,
    pub signed: String,
}

impl ProfilePublication {
    pub(crate) fn verify(&self, now: u64) -> Option<Event> {
        let (event, _) = Event::verify(self.signed.as_bytes())?;
        if event.kind != 0
            || event.created_at > now.saturating_add(15)
            || event.created_at.saturating_add(300) < now
        {
            return None;
        }
        let proposal =
            crate::profile::propose(&self.previous, &self.address, true, event.created_at).ok()?;
        (event.pubkey == proposal.author
            && event.tags == proposal.tags
            && event.content == proposal.content)
            .then_some(event)
    }
}

#[derive(Default)]
struct Candidates {
    profile: Option<(Event, Value)>,
    relays: Option<(Event, Value)>,
}

impl Candidates {
    fn insert(&mut self, event: Event, raw: Value) {
        let target = if event.kind == 0 {
            &mut self.profile
        } else {
            &mut self.relays
        };
        if target
            .as_ref()
            .is_none_or(|(old, _)| newer_than(&event, old))
        {
            *target = Some((event, raw));
        }
    }
}

fn newer_than(event: &Event, old: &Event) -> bool {
    event.created_at > old.created_at || (event.created_at == old.created_at && event.id < old.id)
}

struct Lookup {
    approved: Vec<Url>,
    slots: Semaphore,
    publication: Semaphore,
}

pub fn router(mut approved: Vec<Url>, publish_enabled: bool) -> Result<Router, &'static str> {
    approved.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
    approved.dedup();
    if approved.is_empty() || approved.len() > 4 || approved.iter().any(|relay| !valid_relay(relay))
    {
        return Err("configure one to four public WSS profile relays");
    }
    let mut router = Router::new().route(LOOKUP, get(lookup));
    if publish_enabled {
        router = router
            .route(PUBLISH, post(publish))
            .layer(DefaultBodyLimit::max(MAX_PUBLICATION_BODY));
    }
    Ok(router.with_state(Arc::new(Lookup {
        approved,
        slots: Semaphore::new(4),
        publication: Semaphore::new(1),
    })))
}

pub fn edge_router(
    socket: &Path,
    enrollment: Option<Arc<Enrollment>>,
) -> Result<Router, &'static str> {
    let client = crate::membership::http::unix_client(socket)?;
    let mut router = Router::new()
        .route(LOOKUP, get(forward))
        .with_state(client.clone());
    if let Some(enrollment) = enrollment {
        router = router.merge(
            Router::new()
                .route(PUBLISH, post(forward_publication))
                .layer(DefaultBodyLimit::max(MAX_PUBLICATION_BODY))
                .with_state((client, enrollment)),
        );
    }
    Ok(router)
}

fn author_key(value: &str) -> Option<XOnlyPublicKey> {
    let key = value.parse::<XOnlyPublicKey>().ok()?;
    (value == key.to_string()).then_some(key)
}

async fn forward(
    State(client): State<reqwest::Client>,
    RoutePath(author): RoutePath<String>,
) -> Response {
    if author_key(&author).is_none() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Ok(result) = client
        .get(format!("http://localhost/api/v1/profile-relay/{author}"))
        .send()
        .await
    else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let status = result.status();
    if !status.is_success() {
        return status.into_response();
    }
    let Ok(value) = result.json::<Value>().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

fn publication_error(status: StatusCode, message: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"error":message})),
    )
        .into_response()
}

async fn forward_publication(
    State((client, enrollment)): State<(reqwest::Client, Arc<Enrollment>)>,
    Json(request): Json<ProfilePublication>,
) -> Response {
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return publication_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Profile publication is temporarily unavailable.",
        );
    };
    if let Err(error) = enrollment
        .verify_profile_publication(&request, now.as_secs())
        .await
    {
        return match error {
            EnrollmentError::AddressUnavailable => publication_error(
                StatusCode::CONFLICT,
                "The profile signer does not own that active CAS address.",
            ),
            EnrollmentError::Storage => publication_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Profile publication is temporarily unavailable.",
            ),
            _ => publication_error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Review and sign the current profile update again.",
            ),
        };
    }
    let Ok(result) = client
        .post(format!("http://localhost{PUBLISH}"))
        .json(&request)
        .send()
        .await
    else {
        return publication_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Profile publication is temporarily unavailable.",
        );
    };
    let status = result.status();
    if status == StatusCode::NOT_FOUND {
        return publication_error(
            status,
            "Profile publication is disabled on this deployment.",
        );
    }
    let Ok(value) = result.json::<Value>().await else {
        return publication_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Profile publication result unavailable. Check your current profile before retrying.",
        );
    };
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

fn write_hints(event: &Event) -> impl Iterator<Item = &str> {
    event.tags.iter().filter_map(|tag| match tag.as_slice() {
        [kind, value] if kind == "r" => Some(value.as_str()),
        [kind, value, mode] if kind == "r" && mode == "write" => Some(value.as_str()),
        _ => None,
    })
}

fn publication_targets<'a>(
    approved: &'a [Url],
    latest: &Candidates,
    previous: &str,
    signed: &str,
) -> Result<Vec<&'a Url>, StatusCode> {
    if latest
        .profile
        .as_ref()
        .is_none_or(|(event, _)| event.id != previous && event.id != signed)
    {
        return Err(StatusCode::CONFLICT);
    }
    let targets: Vec<_> = approved
        .iter()
        .filter(|relay| {
            latest.relays.as_ref().is_none_or(|(list, _)| {
                write_hints(list).any(|hint| Url::parse(hint).is_ok_and(|url| url == **relay))
            })
        })
        .collect();
    if targets.is_empty() {
        return Err(StatusCode::PRECONDITION_FAILED);
    }
    Ok(targets)
}

async fn publish(
    State(service): State<Arc<Lookup>>,
    Json(request): Json<ProfilePublication>,
) -> Response {
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return publication_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Profile publication is temporarily unavailable.",
        );
    };
    let Some(candidate) = request.verify(now.as_secs()) else {
        return publication_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Review and sign the current profile update again.",
        );
    };
    let Some((previous, author)) = Event::verify(request.previous.as_bytes()) else {
        return publication_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "The source profile signature is invalid.",
        );
    };
    let Ok(_slot) = service.slots.try_acquire() else {
        return publication_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Profile relays are busy. Retry in a moment.",
        );
    };
    let Ok(_publication) = service.publication.try_acquire() else {
        return publication_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Another profile update is being checked. Retry in a moment.",
        );
    };
    let reads = join_all(service.approved.iter().map(|relay| async move {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut socket = connect_public(relay).await?;
            let candidates = read(&mut socket, author, now.as_secs()).await?;
            Some((relay, socket, candidates))
        })
        .await
        .ok()
        .flatten()
    }))
    .await;
    let Some(reads) = reads.into_iter().collect::<Option<Vec<_>>>() else {
        return publication_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "The configured relays could not all confirm the current profile. Retry before publishing.",
        );
    };
    publish_checked(
        reads,
        &service.approved,
        &previous,
        &candidate.id,
        &request.signed,
    )
    .await
}

async fn publish_checked<S: AsyncRead + AsyncWrite + Unpin>(
    reads: Vec<(&Url, WebSocketStream<S>, Candidates)>,
    approved: &[Url],
    previous: &Event,
    event: &str,
    raw: &str,
) -> Response {
    let mut latest = Candidates::default();
    let mut sockets = Vec::new();
    for (relay, socket, candidates) in reads {
        if candidates
            .profile
            .as_ref()
            .is_some_and(|(profile, _)| profile.id != event && newer_than(profile, previous))
        {
            return publication_error(
                StatusCode::CONFLICT,
                "Your current Nostr profile changed. Load it, review the address, and sign again.",
            );
        }
        let already_current = candidates
            .profile
            .as_ref()
            .is_some_and(|(profile, _)| profile.id == event);
        for (event, raw) in candidates.profile.into_iter().chain(candidates.relays) {
            latest.insert(event, raw);
        }
        sockets.push((relay, socket, already_current));
    }
    let targets = match publication_targets(approved, &latest, &previous.id, event) {
        Ok(targets) => targets,
        Err(StatusCode::CONFLICT) => {
            return publication_error(
                StatusCode::CONFLICT,
                "Your current Nostr profile changed. Load it, review the address, and sign again.",
            );
        }
        Err(status) => {
            return publication_error(
                status,
                "None of your advertised write relays are configured for publication.",
            );
        }
    };
    let responses = join_all(
        sockets
            .into_iter()
            .filter(|(relay, _, _)| targets.contains(relay))
            .map(|(_, mut socket, already_current)| async move {
                already_current
                    || tokio::time::timeout(
                        Duration::from_secs(5),
                        publish_on_socket(&mut socket, raw, event),
                    )
                    .await
                    .unwrap_or(false)
            }),
    )
    .await;
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({
        "accepted":responses.iter().filter(|accepted| **accepted).count(), "attempted":responses.len(), "event_id":event,
    }))).into_response()
}

async fn lookup(
    State(service): State<Arc<Lookup>>,
    RoutePath(author): RoutePath<String>,
) -> Response {
    let Some(author) = author_key(&author) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(_slot) = service.slots.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let responses = join_all(service.approved.iter().map(|relay| async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut ws = connect_public(relay).await?;
            read(&mut ws, author, now.as_secs()).await
        })
        .await
        .ok()
        .flatten()
    }))
    .await;
    let completed = responses.iter().flatten().count();
    if completed == 0 {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let mut selected = Candidates::default();
    for candidates in responses.into_iter().flatten() {
        for (event, raw) in candidates.profile.into_iter().chain(candidates.relays) {
            selected.insert(event, raw);
        }
    }
    let hints: Vec<&str> = selected
        .relays
        .as_ref()
        .into_iter()
        .flat_map(|(event, _)| write_hints(event))
        .filter(|hint| Url::parse(hint).is_ok_and(|url| service.approved.contains(&url)))
        .collect();
    let Some((_, raw)) = selected.profile else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(suggestion) = crate::profile::suggest(raw.to_string().as_bytes()) else {
        return StatusCode::UNPROCESSABLE_ENTITY.into_response();
    };
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({
        "event":raw, "suggestion":suggestion, "write_relays":hints, "responding_relays":completed,
    }))).into_response()
}

async fn read<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut WebSocketStream<S>,
    author: XOnlyPublicKey,
    now: u64,
) -> Option<Candidates> {
    let request =
        json!(["REQ", "profile", {"authors":[author.to_string()], "kinds":[0,10002], "limit":8}]);
    ws.send(Message::Text(request.to_string().into()))
        .await
        .ok()?;
    let mut selected = Candidates::default();
    for _ in 0..24 {
        match ws.next().await? {
            Ok(Message::Text(text)) => {
                let Ok(frame) = serde_json::from_str::<Vec<Value>>(&text) else {
                    continue;
                };
                match frame.as_slice() {
                    [kind, id] if kind == "EOSE" && id == "profile" => return Some(selected),
                    [kind, id, raw] if kind == "EVENT" && id == "profile" => {
                        if let Some((event, sender)) = Event::verify(raw.to_string().as_bytes())
                            && sender == author
                            && matches!(event.kind, 0 | 10002)
                            && event.created_at <= now.saturating_add(15)
                        {
                            selected.insert(event, raw.clone());
                        }
                    }
                    _ => (),
                }
            }
            Ok(Message::Ping(_)) => ws.flush().await.ok()?,
            Ok(Message::Pong(_)) => (),
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use secp256k1::{Keypair, SECP256K1, SecretKey};
    use sha2::{Digest, Sha256};
    use tokio_tungstenite::tungstenite::protocol::Role;

    fn event(key: Keypair, timestamp: u64, kind: u16, content: &str) -> Value {
        let author = key.x_only_public_key().0.to_string();
        let tags: Vec<Vec<String>> = Vec::new();
        let id: [u8; 32] = Sha256::digest(
            serde_json::to_vec(&(0, &author, timestamp, kind, &tags, content)).unwrap(),
        )
        .into();
        json!({"id":hex::encode(id),"pubkey":author,"created_at":timestamp,"kind":kind,"content":content,"tags":tags,
            "sig":SECP256K1.sign_schnorr_no_aux_rand(&id,&key).to_string()})
    }

    #[tokio::test]
    async fn publish_checks_for_newer_metadata_and_bound_acknowledgments() {
        use axum::body::to_bytes;

        let key =
            Keypair::from_secret_key(SECP256K1, &SecretKey::from_byte_array([3; 32]).unwrap());
        let previous = event(key, 100, 0, r#"{"name":"old","lud16":"old@example.com"}"#);
        let previous_event = Event::verify(previous.to_string().as_bytes()).unwrap().0;
        let address = "new@example.com";
        let proposal = crate::profile::propose(&previous.to_string(), address, true, 102).unwrap();
        let signed = event(key, 102, 0, &proposal.content);
        let request = ProfilePublication {
            previous: previous.to_string(),
            address: address.into(),
            signed: signed.to_string(),
        };
        let candidate = request.verify(103).unwrap();
        assert!(request.verify(999).is_none());
        let mut modified = request.signed.clone();
        modified = modified.replace("new@example.com", "elsewhere@example.com");
        let forged = ProfilePublication {
            signed: modified,
            ..request
        };
        assert!(forged.verify(103).is_none());

        let relays = [
            "wss://a.example.com".parse().unwrap(),
            "wss://b.example.com".parse().unwrap(),
        ];
        let make_candidates = |profile: Value| {
            let mut candidates = Candidates::default();
            candidates.insert(
                Event::verify(profile.to_string().as_bytes()).unwrap().0,
                profile,
            );
            candidates
        };
        // A prior publication reached one relay, but another carries an intervening profile.
        let (left, _left_peer) = tokio::io::duplex(32_768);
        let (right, _right_peer) = tokio::io::duplex(32_768);
        let sockets = vec![
            (
                &relays[0],
                WebSocketStream::from_raw_socket(left, Role::Client, None).await,
                make_candidates(signed.clone()),
            ),
            (
                &relays[1],
                WebSocketStream::from_raw_socket(right, Role::Client, None).await,
                make_candidates(event(key, 101, 0, "intervening")),
            ),
        ];
        let raw = signed.to_string();
        assert_eq!(
            publish_checked(sockets, &relays, &previous_event, &candidate.id, &raw)
                .await
                .status(),
            StatusCode::CONFLICT
        );

        let (left, already_current) = tokio::io::duplex(32_768);
        let (right, waiting) = tokio::io::duplex(32_768);
        let sockets = vec![
            (
                &relays[0],
                WebSocketStream::from_raw_socket(left, Role::Client, None).await,
                make_candidates(signed.clone()),
            ),
            (
                &relays[1],
                WebSocketStream::from_raw_socket(right, Role::Client, None).await,
                make_candidates(previous),
            ),
        ];
        let mut already_current =
            WebSocketStream::from_raw_socket(already_current, Role::Server, None).await;
        let mut waiting = WebSocketStream::from_raw_socket(waiting, Role::Server, None).await;
        let serve = async {
            let frame = waiting.next().await.unwrap().unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(frame.to_text().unwrap()).unwrap(),
                json!(["EVENT", signed])
            );
            for acknowledgment in [
                json!(["OK", "other", false, ""]),
                json!(["OK", candidate.id, true, ""]),
            ] {
                waiting
                    .send(Message::Text(acknowledgment.to_string().into()))
                    .await
                    .unwrap();
            }
        };
        let (response, _) = tokio::join!(
            publish_checked(sockets, &relays, &previous_event, &candidate.id, &raw),
            serve
        );
        let result: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 2048).await.unwrap()).unwrap();
        assert_eq!(
            result,
            json!({"accepted":2,"attempted":2,"event_id":candidate.id})
        );
        assert!(!matches!(
            already_current.next().await,
            Some(Ok(Message::Text(_)))
        ));
    }

    #[tokio::test]
    async fn read_selects_verified_same_author_events() {
        let a = Keypair::from_secret_key(SECP256K1, &SecretKey::from_byte_array([1; 32]).unwrap());
        let b = Keypair::from_secret_key(SECP256K1, &SecretKey::from_byte_array([2; 32]).unwrap());
        let author = a.x_only_public_key().0;
        let (client, server) = tokio::io::duplex(32_768);
        let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        let mut server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
        let profile = event(a, 102, 0, "newest eligible");
        let same_time = event(a, 102, 0, "other at same timestamp");
        let expected = if profile["id"].as_str() < same_time["id"].as_str() {
            &profile
        } else {
            &same_time
        };
        let mut tampered = event(a, 103, 0, "valid before modification");
        tampered["content"] = json!("changed");
        let serve = async {
            let req = server.next().await.unwrap().unwrap();
            assert!(req.to_text().unwrap().contains(&author.to_string()));
            for event in [
                event(a, 101, 0, "old"),
                event(b, 103, 0, "wrong author"),
                event(a, 200, 0, "future"),
                tampered,
                profile.clone(),
                same_time.clone(),
                event(a, 100, 10002, ""),
            ] {
                server
                    .send(Message::Text(
                        json!(["EVENT", "profile", event]).to_string().into(),
                    ))
                    .await
                    .unwrap();
            }
            server
                .send(Message::Text(r#"["EOSE","profile"]"#.into()))
                .await
                .unwrap();
        };
        let (result, _) = tokio::join!(read(&mut client, author, 103), serve);
        let result = result.unwrap();
        assert_eq!(result.profile.unwrap().1, *expected);
        assert_eq!(result.relays.unwrap().0.kind, 10002);
    }
}
