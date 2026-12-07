//! Bounded, isolated profile reads over operator-selected relays.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{Path as RoutePath, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::{SinkExt, StreamExt, future::join_all};
use secp256k1::XOnlyPublicKey;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::Semaphore,
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use url::Url;

use crate::{
    nostr::Event,
    relay::{connect_public, valid_relay},
};

const LOOKUP: &str = "/api/v1/profile-relay/{author}";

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
        if target.as_ref().is_none_or(|(old, _)| {
            event.created_at > old.created_at
                || (event.created_at == old.created_at && event.id < old.id)
        }) {
            *target = Some((event, raw));
        }
    }
}

struct Lookup {
    approved: Vec<Url>,
    slots: Semaphore,
}

pub fn router(approved: Vec<Url>) -> Result<Router, &'static str> {
    if approved.is_empty() || approved.len() > 4 || approved.iter().any(|relay| !valid_relay(relay))
    {
        return Err("configure one to four public WSS profile relays");
    }
    Ok(Router::new()
        .route(LOOKUP, get(lookup))
        .with_state(Arc::new(Lookup {
            approved,
            slots: Semaphore::new(4),
        })))
}

pub fn edge_router(socket: &Path) -> Result<Router, &'static str> {
    let client = crate::membership::http::unix_client(socket)?;
    Ok(Router::new().route(LOOKUP, get(forward)).with_state(client))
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
        .flat_map(|(event, _)| event.tags.iter())
        .filter_map(|tag| match tag.as_slice() {
            [kind, value] if kind == "r" => Some(value.as_str()),
            [kind, value, mode] if kind == "r" && mode == "write" => Some(value.as_str()),
            _ => None,
        })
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
