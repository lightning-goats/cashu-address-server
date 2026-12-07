//! Direct WSS publication with public-address enforcement and event-bound ACKs.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use nostr::{Event, JsonUtil};
use serde_json::Value;
use tokio::net::{TcpStream, lookup_host};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, client_async_tls_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use url::{Host, Url};

pub trait RelaySink {
    fn publish(&self, relay: &Url, event: &Event) -> impl Future<Output = bool> + Send;
}

pub struct DirectRelay;

impl RelaySink for DirectRelay {
    async fn publish(&self, relay: &Url, event: &Event) -> bool {
        tokio::time::timeout(Duration::from_secs(5), publish_direct(relay, event))
            .await
            .unwrap_or(false)
    }
}

pub fn valid_relay(relay: &Url) -> bool {
    relay.scheme() == "wss"
        && matches!(relay.host(), Some(Host::Domain(host)) if host.contains('.'))
        && relay.port_or_known_default() == Some(443)
        && relay.username().is_empty()
        && relay.password().is_none()
        && relay.query().is_none()
        && relay.fragment().is_none()
}

async fn publish_direct(relay: &Url, event: &Event) -> bool {
    let Some(mut ws) = connect_public(relay).await else {
        return false;
    };
    publish_on_socket(&mut ws, &event.as_json(), &event.id.to_hex()).await
}

pub(crate) async fn publish_on_socket<S>(ws: &mut WebSocketStream<S>, raw: &str, id: &str) -> bool
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let frame = format!("[\"EVENT\",{raw}]");
    if ws.send(Message::Text(frame.into())).await.is_err() {
        return false;
    }
    for _ in 0..16 {
        match ws.next().await {
            Some(Ok(Message::Text(frame))) => {
                if let Some(accepted) = ack(&frame, id) {
                    return accepted;
                }
            }
            Some(Ok(Message::Ping(_))) => {
                if ws.flush().await.is_err() {
                    return false;
                }
            }
            Some(Ok(Message::Pong(_))) => {}
            _ => return false,
        }
    }
    false
}

pub(crate) async fn connect_public(
    relay: &Url,
) -> Option<WebSocketStream<MaybeTlsStream<TcpStream>>> {
    if !valid_relay(relay) {
        return None;
    }
    let host = relay.host_str()?;
    let addresses = lookup_host((host, 443)).await.ok()?;
    connect_vetted(
        relay,
        addresses.filter(|address| public_ip(address.ip())),
        None,
    )
    .await
}

async fn connect_vetted(
    relay: &Url,
    addresses: impl Iterator<Item = SocketAddr>,
    connector: Option<Connector>,
) -> Option<WebSocketStream<MaybeTlsStream<TcpStream>>> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(131_072))
        .max_frame_size(Some(131_072));
    for address in addresses.take(3) {
        // Keep the original DNS name for SNI and certificate validation, and
        // use only the vetted address for TCP. An address is usable only after
        // the TLS and WebSocket handshakes both complete.
        let attempt = async {
            let tcp = TcpStream::connect(address).await.ok()?;
            client_async_tls_with_config(relay.as_str(), tcp, Some(config), connector.clone())
                .await
                .ok()
                .map(|(socket, _)| socket)
        };
        if let Ok(Some(socket)) = tokio::time::timeout(Duration::from_millis(1500), attempt).await {
            return Some(socket);
        }
    }
    None
}

fn ack(frame: &str, event: &str) -> Option<bool> {
    let decoded: Value = serde_json::from_str(frame).ok()?;
    let fields = decoded.as_array()?;
    match fields.as_slice() {
        [kind, id, accepted, ..] if kind == "OK" && id == event => accepted.as_bool(),
        _ => None,
    }
}

pub(crate) fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_ipv4(ip),
        IpAddr::V6(ip) => public_ipv6(ip),
    }
}

fn public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || a >= 224
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && ((b == 0 && matches!(c, 0 | 2)) || b == 168 || (b == 88 && c == 99)))
        || (a == 198 && (matches!(b, 18 | 19) || (b == 51 && c == 100)))
        || (a == 203 && b == 0 && c == 113))
}

fn public_ipv6(ip: Ipv6Addr) -> bool {
    let [a, b, _, _, _, _, _, _] = ip.segments();
    (a & 0xe000) == 0x2000
        && !(a == 0x2001 && (b < 0x0200 || b == 0x0db8))
        && a != 0x2002
        && (a & 0xfff0) != 0x3ff0
}

#[cfg(test)]
#[path = "relay_tls_tests.rs"]
mod relay_tls_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_internal_addrs_and_an_ack_for_the_wrong_event() {
        for addr in [
            "127.0.0.1",
            "169.254.169.254",
            "192.168.0.1",
            "100.64.12.3",
            "::1",
            "::ffff:127.0.0.1",
            "fc00::1",
            "fe80::1",
            "2001:db8::1",
            "2002:7f00:1::",
        ] {
            assert!(!public_ip(addr.parse().unwrap()), "{addr}");
        }
        assert!(public_ip("1.1.1.1".parse().unwrap()));
        assert!(public_ip("2606:4700::1111".parse().unwrap()));
        assert_eq!(ack(r#"["OK","different",true,""]"#, "expected"), None);
        assert_eq!(
            ack(r#"["OK","expected",false,""]"#, "expected"),
            Some(false)
        );
        assert_eq!(ack(r#"["OK","expected",true,""]"#, "expected"), Some(true));
    }
}
