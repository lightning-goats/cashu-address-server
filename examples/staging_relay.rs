//! Disposable NIP-01 relay for observing exact gift replay at stock-wallet staging.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, BufRead, Read},
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use cashu_address_server::{relay::valid_relay, request::LockedRequest};
use futures_util::{SinkExt, StreamExt};
use nostr::prelude::{Event, Filter, Kind, PublicKey, SingleLetterTag, filter::MatchEventOptions};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpListener,
    sync::{Semaphore, broadcast, oneshot},
};
use tokio_tungstenite::{
    WebSocketStream, accept_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use url::Url;

const MAX_GIFTS: usize = 32;
const MAX_CONNECTIONS: usize = 8;
const MAX_SUBSCRIPTIONS: usize = 4;
const MAX_FILTERS: usize = 4;

#[derive(Clone)]
struct Gift {
    slot: usize,
    event: Arc<Event>,
}

#[derive(Clone)]
struct Delivery {
    gift: Gift,
    replay: bool,
}

struct Relay {
    recipients: BTreeSet<PublicKey>,
    gifts: Mutex<Vec<Gift>>,
    deliveries: broadcast::Sender<Delivery>,
}

impl Relay {
    fn new(recipients: BTreeSet<PublicKey>) -> Self {
        Self {
            recipients,
            gifts: Mutex::new(Vec::new()),
            deliveries: broadcast::channel(64).0,
        }
    }

    fn publish(&self, event: Event) -> Result<(), &'static str> {
        // NIP-44 v2 carries a version byte, nonce, padded ciphertext and MAC.
        // Framing alone cannot authenticate ciphertext. The recipient does that.
        let encrypted = STANDARD
            .decode(&event.content)
            .is_ok_and(|payload| payload.len() >= 99 && payload[0] == 2);
        if event.kind != Kind::GiftWrap || !encrypted || event.verify().is_err() {
            return Err("invalid: signed gift wrap required");
        }
        let mut recipients = event.tags.iter().filter_map(|tag| match tag.as_slice() {
            [name, key, ..] if name == "p" => Some(key.parse::<PublicKey>()),
            _ => None,
        });
        if !matches!(recipients.next(), Some(Ok(key)) if self.recipients.contains(&key))
            || recipients.next().is_some()
        {
            return Err("blocked: fixture recipient required");
        }
        let mut gifts = self.gifts.lock().unwrap();
        if gifts.iter().any(|gift| gift.event.id == event.id) {
            return Ok(());
        }
        if gifts.len() >= MAX_GIFTS {
            return Err("restricted: fixture gift capacity reached");
        }
        let gift = Gift {
            slot: gifts.len() + 1,
            event: Arc::new(event),
        };
        gifts.push(gift.clone());
        println!("{}", json!({"gift_stored": gift.slot}));
        let _ = self.deliveries.send(Delivery {
            gift,
            replay: false,
        });
        Ok(())
    }

    fn replay(&self, slot: usize) -> bool {
        let gifts = self.gifts.lock().unwrap();
        if let Some(gift) = gifts.iter().find(|gift| gift.slot == slot) {
            println!("{}", json!({"replay_requested": slot}));
            let _ = self.deliveries.send(Delivery {
                gift: gift.clone(),
                replay: true,
            });
            return true;
        }
        false
    }

    fn permitted_filter(&self, filter: &Filter) -> bool {
        let key = SingleLetterTag::LOWERCASE_P;
        filter.generic_tags.get(&key).is_some_and(|keys| {
            !keys.is_empty()
                && keys.len() <= self.recipients.len()
                && keys.iter().all(|key| {
                    key.parse::<PublicKey>()
                        .is_ok_and(|key| self.recipients.contains(&key))
                })
        })
    }
}

struct Subscription {
    filters: Vec<Filter>,
    sent: BTreeSet<usize>,
}

impl Subscription {
    fn matches(&self, gift: &Gift) -> bool {
        self.filters
            .iter()
            .any(|filter| filter.match_event(&gift.event, MatchEventOptions::default()))
    }
}

async fn emit<S>(
    socket: &mut WebSocketStream<S>,
    connection: u64,
    subscription: &str,
    gift: &Gift,
    source: &str,
) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    socket
        .send(Message::Text(
            json!(["EVENT", subscription, gift.event.as_ref()])
                .to_string()
                .into(),
        ))
        .await?;
    println!(
        "{}",
        json!({"gift_sent": gift.slot, "connection": connection, "source": source})
    );
    Ok(())
}

async fn handle_message<S>(
    socket: &mut WebSocketStream<S>,
    relay: &Relay,
    connection: u64,
    subscriptions: &mut BTreeMap<String, Subscription>,
    raw: &str,
) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let parsed = serde_json::from_str::<Vec<Value>>(raw).unwrap_or_default();
    match parsed.as_slice() {
        [action, input] if action == "EVENT" => {
            let reply = match serde_json::from_value::<Event>(input.clone()) {
                Ok(event) => {
                    let id = event.id;
                    match relay.publish(event) {
                        Ok(()) => json!(["OK", id, true, ""]),
                        Err(reason) => json!(["OK", id, false, reason]),
                    }
                }
                Err(_) => json!(["NOTICE", "invalid event"]),
            };
            socket.send(Message::Text(reply.to_string().into())).await?;
        }
        [action, id, raw_filters @ ..] if action == "REQ" => {
            let Some(id) = id.as_str().filter(|id| !id.is_empty() && id.len() <= 64) else {
                return Ok(());
            };
            if !(1..=MAX_FILTERS).contains(&raw_filters.len())
                || (subscriptions.len() >= MAX_SUBSCRIPTIONS && !subscriptions.contains_key(id))
            {
                socket
                    .send(Message::Text(
                        json!(["CLOSED", id, "restricted: fixture subscription bounds"])
                            .to_string()
                            .into(),
                    ))
                    .await?;
                return Ok(());
            }
            let filters: Vec<_> = raw_filters
                .iter()
                .filter_map(|filter| serde_json::from_value::<Filter>(filter.clone()).ok())
                .filter(|filter| relay.permitted_filter(filter))
                .collect();
            let mut subscription = Subscription {
                filters,
                sent: BTreeSet::new(),
            };
            let mut gifts = relay.gifts.lock().unwrap().clone();
            gifts.sort_unstable_by(|a, b| {
                b.event
                    .created_at
                    .cmp(&a.event.created_at)
                    .then(a.event.id.cmp(&b.event.id))
            });
            for filter in &subscription.filters {
                for gift in gifts
                    .iter()
                    .filter(|gift| filter.match_event(&gift.event, MatchEventOptions::default()))
                    .take(filter.limit.unwrap_or(MAX_GIFTS))
                {
                    if subscription.sent.insert(gift.slot) {
                        emit(socket, connection, id, gift, "history").await?;
                    }
                }
            }
            socket
                .send(Message::Text(json!(["EOSE", id]).to_string().into()))
                .await?;
            subscriptions.insert(id.to_owned(), subscription);
        }
        [action, id] if action == "CLOSE" => {
            if let Some(id) = id.as_str() {
                subscriptions.remove(id);
            }
        }
        _ => {}
    }
    Ok(())
}

async fn serve_connection<S>(stream: S, relay: Arc<Relay>, connection: u64)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let config = WebSocketConfig::default()
        .max_message_size(Some(131_072))
        .max_frame_size(Some(131_072));
    let Ok(Ok(mut socket)) = tokio::time::timeout(
        Duration::from_secs(5),
        accept_async_with_config(stream, Some(config)),
    )
    .await
    else {
        return;
    };
    let mut deliveries = relay.deliveries.subscribe();
    let mut subscriptions = BTreeMap::new();
    loop {
        tokio::select! {
            frame = socket.next() => match frame {
                Some(Ok(Message::Text(raw))) => {
                    if handle_message(&mut socket, &relay, connection, &mut subscriptions, &raw).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Ping(_))) => {
                    if socket.flush().await.is_err() { break; }
                }
                Some(Ok(Message::Pong(_))) => {}
                _ => break,
            },
            notice = deliveries.recv() => {
                let Ok(Delivery { gift, replay }) = notice else { break };
                for (id, subscription) in &mut subscriptions {
                    if subscription.matches(&gift) && (subscription.sent.insert(gift.slot) || replay)
                        && emit(&mut socket, connection, id, &gift, if replay { "replay" } else { "live" }).await.is_err()
                    {
                        return;
                    }
                }
            }
        }
    }
}

fn recipient_from_request(request: &str, mint: &Url, relay: &Url) -> io::Result<PublicKey> {
    let request =
        LockedRequest::parse(request.trim(), mint, std::slice::from_ref(relay)).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "locked request does not match staging",
            )
        })?;
    request
        .transport_key()
        .to_string()
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid transport public key"))
}

#[tokio::main]
async fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: staging_relay <loopback port> <staging mint HTTPS URL> <staging WSS relay> <locked request file> [more requests]",
        )
    };
    let port = args
        .next()
        .and_then(|port| port.parse::<u16>().ok())
        .ok_or_else(invalid)?;
    let mint: Url = args
        .next()
        .and_then(|mint| mint.parse().ok())
        .ok_or_else(invalid)?;
    let service: Url = args
        .next()
        .and_then(|relay| relay.parse().ok())
        .ok_or_else(invalid)?;
    let paths: Vec<_> = args.take(5).collect();
    if mint.scheme() != "https" || !valid_relay(&service) || !(1..=4).contains(&paths.len()) {
        return Err(invalid());
    }
    let mut recipients = BTreeSet::new();
    for path in paths {
        let mut request = String::new();
        File::open(path)?.take(8193).read_to_string(&mut request)?;
        if request.len() > 8192
            || !recipients.insert(recipient_from_request(&request, &mint, &service)?)
        {
            return Err(invalid());
        }
    }
    let relay = Arc::new(Relay::new(recipients));
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    println!(
        "{}",
        json!({"listening_port": listener.local_addr()?.port()})
    );

    let (shutdown, mut stopped) = oneshot::channel();
    let controls = relay.clone();
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            let line = line.trim();
            if line == "quit" {
                break;
            }
            if !line
                .strip_prefix("replay ")
                .and_then(|slot| slot.parse().ok())
                .is_some_and(|slot| controls.replay(slot))
            {
                eprintln!("Use replay <stored gift slot> or quit.");
            }
        }
        let _ = shutdown.send(());
    });

    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut connection = 0;
    loop {
        tokio::select! {
            _ = &mut stopped => return Ok(()),
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
                connection += 1;
                let relay = relay.clone();
                tokio::spawn(async move {
                    let _slot = slot;
                    serve_connection(stream, relay, connection).await;
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nostr::prelude::{
        EventBuilder, FinalizeEvent, Keys, PrivateDirectMessageBuilder, Tag, nip59,
    };
    use tokio::io::DuplexStream;
    use tokio_tungstenite::client_async;

    #[test]
    fn derives_the_transport_key_from_a_locked_request_scoped_to_the_fixture() {
        let mint = "https://mint.example.com/".parse().unwrap();
        let relay = "wss://relay.example.com/".parse().unwrap();
        let other_relay = "wss://other.example.com/".parse().unwrap();
        let locked = include_str!("../tests/fixtures/android-locked.txt");
        let ordinary = include_str!("../tests/fixtures/android-unlocked.txt");
        assert_eq!(
            recipient_from_request(locked, &mint, &relay)
                .unwrap()
                .to_hex(),
            "c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5",
        );
        assert!(recipient_from_request(locked, &mint, &other_relay).is_err());
        assert!(recipient_from_request(ordinary, &mint, &relay).is_err());
    }

    async fn peer(relay: Arc<Relay>, connection: u64) -> WebSocketStream<DuplexStream> {
        let (client, server) = tokio::io::duplex(16_384);
        tokio::spawn(serve_connection(server, relay, connection));
        client_async("ws://127.0.0.1/", client).await.unwrap().0
    }

    async fn send(socket: &mut WebSocketStream<DuplexStream>, message: Value) {
        socket
            .send(Message::Text(message.to_string().into()))
            .await
            .unwrap();
    }

    async fn receive(socket: &mut WebSocketStream<DuplexStream>) -> Value {
        let message = tokio::time::timeout(Duration::from_secs(2), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap();
        serde_json::from_str(&message).unwrap()
    }

    #[tokio::test]
    async fn replays_original_gift_to_matching_subscription_only() {
        let signer = Keys::generate();
        let first = Keys::generate();
        let second = Keys::generate();
        let relay = Arc::new(Relay::new([first.public_key(), second.public_key()].into()));
        let gift = PrivateDirectMessageBuilder::new(first.public_key(), "fixture message")
            .finalize(&signer)
            .unwrap();
        let mut publisher = peer(relay.clone(), 1).await;
        send(&mut publisher, json!(["EVENT", gift])).await;
        assert_eq!(
            receive(&mut publisher).await,
            json!(["OK", gift.id, true, ""])
        );

        let mut wallet = peer(relay.clone(), 2).await;
        let filter = json!({"kinds":[1059], "#p":[first.public_key()]});
        send(&mut wallet, json!(["REQ", "first", filter])).await;
        let first_delivery = receive(&mut wallet).await;
        assert_eq!(first_delivery, json!(["EVENT", "first", gift]));
        assert_eq!(receive(&mut wallet).await, json!(["EOSE", "first"]));
        let received: Event = serde_json::from_value(first_delivery[2].clone()).unwrap();
        assert_eq!(
            nip59::extract_rumor(&first, &received)
                .unwrap()
                .rumor
                .content,
            "fixture message",
        );

        let mut other = peer(relay.clone(), 3).await;
        send(
            &mut other,
            json!(["REQ", "other", {"kinds":[1059], "#p":[second.public_key()]}]),
        )
        .await;
        assert_eq!(receive(&mut other).await, json!(["EOSE", "other"]));
        send(&mut publisher, json!(["EVENT", gift])).await;
        assert_eq!(
            receive(&mut publisher).await,
            json!(["OK", gift.id, true, ""])
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(30), wallet.next())
                .await
                .is_err()
        );

        assert!(!relay.replay(2));
        assert!(relay.replay(1));
        assert_eq!(receive(&mut wallet).await, first_delivery);
        assert!(
            tokio::time::timeout(Duration::from_millis(30), other.next())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn rejects_gifts_outside_configured_recipients_and_skips_unscoped_queries() {
        let signer = Keys::generate();
        let recipient = Keys::generate();
        let relay = Arc::new(Relay::new([recipient.public_key()].into()));
        let unlisted = PrivateDirectMessageBuilder::new(Keys::generate().public_key(), "fixture")
            .finalize(&signer)
            .unwrap();
        let mut client = peer(relay.clone(), 1).await;
        send(&mut client, json!(["EVENT", unlisted])).await;
        assert_eq!(receive(&mut client).await[2], false);
        let plaintext = EventBuilder::new(Kind::GiftWrap, "fixture plaintext")
            .tags([Tag::public_key(recipient.public_key())])
            .finalize(&signer)
            .unwrap();
        send(&mut client, json!(["EVENT", plaintext])).await;
        assert_eq!(receive(&mut client).await[2], false);
        assert!(!relay.replay(1));
        let gift = PrivateDirectMessageBuilder::new(recipient.public_key(), "fixture")
            .finalize(&signer)
            .unwrap();
        send(&mut client, json!(["EVENT", gift])).await;
        assert_eq!(receive(&mut client).await[2], true);
        send(&mut client, json!(["REQ", "unscoped", {"kinds":[1059]}])).await;
        assert_eq!(receive(&mut client).await, json!(["EOSE", "unscoped"]));
    }
}
