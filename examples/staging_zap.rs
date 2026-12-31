//! Observe and verify a staging zap receipt without publishing to the relay.

use std::{
    io::{self, Read},
    time::Duration,
};

use bitcoin::hashes::Hash;
use cashu_address_server::relay::valid_relay;
use futures_util::{SinkExt, StreamExt};
use lightning_invoice::{Bolt11Invoice, Bolt11InvoiceDescriptionRef};
use nostr::prelude::{Event, Kind, PublicKey};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::{
    WebSocketStream, connect_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use url::Url;

const MAX_INPUT: u64 = 32 * 1024;
const MAX_FRAME: usize = 128 * 1024;
const SUBSCRIPTION: &str = "cas-staging-zap";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    recipient: PublicKey,
    signer: PublicKey,
    amount_msat: u64,
    invoice: String,
    request: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Captured {
    expected: Expected,
    receipt: Event,
}

fn tags<'a>(event: &'a Event, name: &'a str) -> impl Iterator<Item = &'a [String]> {
    event
        .tags
        .iter()
        .map(|tag| tag.as_slice())
        .filter(move |tag| tag.first().is_some_and(|key| key == name))
}

fn value<'a>(event: &'a Event, name: &'a str) -> Result<Option<&'a str>, &'static str> {
    let mut matches = tags(event, name);
    match (matches.next(), matches.next()) {
        (None, _) => Ok(None),
        (Some(tag), None) if tag.len() >= 2 => Ok(Some(&tag[1])),
        _ => Err("malformed or repeated zap tag"),
    }
}

impl Expected {
    fn check(&self) -> Result<(Event, Bolt11Invoice), &'static str> {
        let request: Event =
            serde_json::from_str(&self.request).map_err(|_| "invalid zap request JSON")?;
        request
            .verify()
            .map_err(|_| "invalid zap request signature")?;
        let recipient = self.recipient.to_hex();
        let signer = self.signer.to_hex();
        if request.kind != Kind::ZapRequest
            || value(&request, "p")? != Some(&recipient)
            || value(&request, "P")?.is_some_and(|key| key != signer)
            || value(&request, "amount")?
                .is_some_and(|amount| amount != self.amount_msat.to_string())
        {
            return Err("zap request does not match the expected payment");
        }
        let invoice: Bolt11Invoice = self.invoice.parse().map_err(|_| "invalid BOLT11 invoice")?;
        let commitment: [u8; 32] = Sha256::digest(self.request.as_bytes()).into();
        if self.amount_msat == 0
            || invoice.amount_milli_satoshis() != Some(self.amount_msat)
            || !matches!(invoice.description(), Bolt11InvoiceDescriptionRef::Hash(hash)
                if hash.0.to_byte_array() == commitment)
        {
            return Err("invoice amount or zap request commitment mismatch");
        }
        Ok((request, invoice))
    }

    fn receipt(
        &self,
        request: &Event,
        invoice: &Bolt11Invoice,
        receipt: &Event,
    ) -> Result<Value, &'static str> {
        receipt.verify().map_err(|_| "invalid receipt signature")?;
        let payer = request.pubkey.to_hex();
        if receipt.kind != Kind::ZapReceipt
            || receipt.pubkey != self.signer
            || !receipt.content.is_empty()
            || value(receipt, "bolt11")? != Some(&self.invoice)
            || value(receipt, "description")? != Some(&self.request)
            || value(receipt, "P")? != Some(&payer)
            || ["p", "e", "a", "k"]
                .iter()
                .any(|name| tags(receipt, name).ne(tags(request, name)))
        {
            return Err("receipt does not match the expected zap and signer");
        }
        let preimage = value(receipt, "preimage")?;
        if let Some(raw) = preimage {
            let mut bytes = [0; 32];
            hex::decode_to_slice(raw, &mut bytes).map_err(|_| "invalid zap preimage")?;
            let hash: [u8; 32] = Sha256::digest(bytes).into();
            if hash != invoice.payment_hash().to_byte_array() {
                return Err("zap preimage does not match the invoice");
            }
        }
        Ok(json!({
            "zap_receipt": "verified",
            "amount_msat": self.amount_msat,
            "preimage_verified": preimage.is_some()
        }))
    }
}

async fn observe<S>(
    mut socket: WebSocketStream<S>,
    expected: &Expected,
    request: &Event,
    invoice: &Bolt11Invoice,
) -> Result<Value, &'static str>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let subscribe = json!(["REQ", SUBSCRIPTION, {
        "authors": [expected.signer],
        "kinds": [9735],
        "#p": [expected.recipient],
        "since": request.created_at.as_secs().saturating_sub(60)
    }]);
    socket
        .send(Message::Text(subscribe.to_string().into()))
        .await
        .map_err(|_| "could not subscribe to the receipt relay")?;
    while let Some(frame) = socket.next().await {
        match frame.map_err(|_| "receipt relay transport failed")? {
            Message::Text(raw) => {
                let Ok(frame) = serde_json::from_str::<Vec<Value>>(&raw) else {
                    continue;
                };
                match frame.as_slice() {
                    [kind, subscription, event]
                        if kind == "EVENT" && subscription == SUBSCRIPTION =>
                    {
                        let Ok(event) = serde_json::from_value::<Event>(event.clone()) else {
                            continue;
                        };
                        if event.pubkey == expected.signer
                            && (tags(&event, "bolt11")
                                .any(|tag| tag.get(1) == Some(&expected.invoice))
                                || tags(&event, "description")
                                    .any(|tag| tag.get(1) == Some(&expected.request)))
                            && let Ok(report) = expected.receipt(request, invoice, &event)
                        {
                            let _ = socket.close(None).await;
                            return Ok(report);
                        }
                    }
                    [kind, subscription, ..]
                        if kind == "CLOSED" && subscription == SUBSCRIPTION =>
                    {
                        return Err("receipt relay closed the subscription");
                    }
                    _ => {}
                }
            }
            Message::Ping(_) => {
                socket
                    .flush()
                    .await
                    .map_err(|_| "receipt relay ping failed")?;
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    Err("receipt relay disconnected before a valid receipt was observed")
}

async fn run() -> Result<Value, &'static str> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let relay = match args.as_slice() {
        [mode] if mode == "verify" => None,
        [mode, relay] if mode == "observe" => {
            let relay: Url = relay.parse().map_err(|_| "invalid receipt relay URL")?;
            if !valid_relay(&relay) {
                return Err("expected an approved WSS receipt relay");
            }
            Some(relay)
        }
        _ => {
            return Err(
                "usage: staging_zap verify | staging_zap observe <approved WSS receipt relay>",
            );
        }
    };
    let mut input = Vec::new();
    io::stdin()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut input)
        .map_err(|_| "could not read expected zap data")?;
    if input.len() as u64 > MAX_INPUT {
        return Err("expected zap data exceeds size limit");
    }
    let Some(relay) = relay else {
        let captured: Captured =
            serde_json::from_slice(&input).map_err(|_| "invalid captured zap data")?;
        let (request, invoice) = captured.expected.check()?;
        return captured
            .expected
            .receipt(&request, &invoice, &captured.receipt);
    };
    let expected: Expected =
        serde_json::from_slice(&input).map_err(|_| "invalid expected zap data")?;
    let (request, invoice) = expected.check()?;
    let mut selected = tags(&request, "relays");
    if !selected.next().is_some_and(|tag| {
        tag[1..]
            .iter()
            .any(|name| name.parse::<Url>().is_ok_and(|url| url == relay))
    }) || selected.next().is_some()
    {
        return Err("the signed request does not select the approved receipt relay");
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME));
    tokio::time::timeout(Duration::from_secs(60), async {
        let (socket, _) = connect_async_with_config(relay.as_str(), Some(config), false)
            .await
            .map_err(|_| "could not connect to the receipt relay over WSS")?;
        observe(socket, &expected, &request, &invoice).await
    })
    .await
    .map_err(|_| "no valid zap receipt observed within 60 seconds")?
}

#[tokio::main]
async fn main() -> io::Result<()> {
    let report = run().await.map_err(io::Error::other)?;
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcoin::{hashes::sha256, secp256k1 as invoice_secp};
    use lightning_invoice::{Currency, InvoiceBuilder, PaymentSecret};
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Tag};
    use tokio_tungstenite::tungstenite::protocol::Role;

    fn payment() -> (Expected, Keys, Event) {
        let signer = Keys::generate();
        let recipient = Keys::generate().public_key();
        let request = EventBuilder::new(Kind::ZapRequest, "fixture zap")
            .tags([
                Tag::public_key(recipient),
                Tag::parse(["amount", "15000"]).unwrap(),
                Tag::parse(["relays", "wss://relay.example.com/"]).unwrap(),
            ])
            .finalize(&Keys::generate())
            .unwrap();
        let request_json = serde_json::to_string_pretty(&request).unwrap();
        let secret = invoice_secp::SecretKey::from_slice(&[42; 32]).unwrap();
        let context = invoice_secp::Secp256k1::new();
        let invoice = InvoiceBuilder::new(Currency::Bitcoin)
            .description_hash(sha256::Hash::hash(request_json.as_bytes()))
            .payment_hash(sha256::Hash::hash(&[4; 32]))
            .payment_secret(PaymentSecret([5; 32]))
            .duration_since_epoch(Duration::from_secs(request.created_at.as_secs()))
            .min_final_cltv_expiry_delta(18)
            .amount_milli_satoshis(15_000)
            .build_signed(|msg| context.sign_ecdsa_recoverable(msg, &secret))
            .unwrap();
        let expected = Expected {
            recipient,
            signer: signer.public_key(),
            amount_msat: 15_000,
            invoice: invoice.to_string(),
            request: request_json,
        };
        (expected, signer, request)
    }

    fn receipt(expected: &Expected, signer: &Keys, request: &Event, preimage: &str) -> Event {
        EventBuilder::new(Kind::ZapReceipt, "")
            .tags([
                Tag::public_key(expected.recipient),
                Tag::parse(["bolt11", &expected.invoice]).unwrap(),
                Tag::parse(["description", &expected.request]).unwrap(),
                Tag::parse(["P", &request.pubkey.to_hex()]).unwrap(),
                Tag::parse(["preimage", preimage]).unwrap(),
            ])
            .finalize(signer)
            .unwrap()
    }

    #[test]
    fn requires_exact_signed_request_bytes_and_verified_preimage_when_present() {
        let (mut expected, signer, request) = payment();
        let valid = receipt(&expected, &signer, &request, &hex::encode([4; 32]));
        let wrong_preimage = receipt(&expected, &signer, &request, &hex::encode([6; 32]));
        let (_, invoice) = expected.check().unwrap();
        let report = expected.receipt(&request, &invoice, &valid).unwrap();
        assert_eq!(
            report,
            json!({"zap_receipt":"verified","amount_msat":15000,"preimage_verified":true})
        );
        assert!(
            expected
                .receipt(&request, &invoice, &wrong_preimage)
                .is_err()
        );
        expected.request = serde_json::to_string(&request).unwrap();
        assert_eq!(
            expected.check().unwrap_err(),
            "invoice amount or zap request commitment mismatch"
        );
    }

    #[tokio::test]
    async fn reads_only_the_expected_subscription_and_verified_signer() {
        let (expected, signer, request) = payment();
        let (_, invoice) = expected.check().unwrap();
        let valid = receipt(&expected, &signer, &request, &hex::encode([4; 32]));
        let other_signer = receipt(
            &expected,
            &Keys::generate(),
            &request,
            &hex::encode([4; 32]),
        );
        let (client, server) = tokio::io::duplex(MAX_FRAME);
        let client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        let mut server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
        let browser = tokio::spawn(async move {
            let subscription = server.next().await.unwrap().unwrap().into_text().unwrap();
            let message: Value = serde_json::from_str(&subscription).unwrap();
            assert_eq!(message[0], "REQ");
            assert_eq!(message[1], SUBSCRIPTION);
            assert_eq!(message[2]["kinds"], json!([9735]));
            for frame in [
                json!(["EOSE", SUBSCRIPTION]),
                json!(["EVENT", SUBSCRIPTION, other_signer]),
                json!(["EVENT", "unrelated subscription", valid]),
                json!(["EVENT", SUBSCRIPTION, valid]),
            ] {
                server
                    .send(Message::Text(frame.to_string().into()))
                    .await
                    .unwrap();
            }
            assert!(matches!(server.next().await, Some(Ok(Message::Close(_)))));
        });
        let report = observe(client, &expected, &request, &invoice)
            .await
            .unwrap();
        assert_eq!(report["amount_msat"], 15000);
        browser.await.unwrap();
    }
}
