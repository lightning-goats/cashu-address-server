use base64::{Engine, engine::general_purpose::URL_SAFE};
use bech32::{Bech32, Bech32m, Hrp};
use cashu_address_server::request::{LockedRequest, RequestError};
use ciborium::Value;
use url::Url;

const MINT: &str = "https://mint.example.com";
const RELAY: &str = "wss://relay.example.com";
const SPENDING: &str = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
const TRANSPORT: &str = "c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5";

fn transport_bytes() -> [u8; 32] {
    TRANSPORT
        .parse::<secp256k1::XOnlyPublicKey>()
        .unwrap()
        .to_byte_array()
}

fn parse(request: &str) -> Result<LockedRequest, RequestError> {
    LockedRequest::parse(request, &MINT.parse().unwrap(), &[RELAY.parse().unwrap()])
}

fn text(value: &str) -> Value {
    Value::Text(value.into())
}

fn map(fields: &[(&str, Value)]) -> Value {
    Value::Map(
        fields
            .iter()
            .map(|(key, value)| (text(key), value.clone()))
            .collect(),
    )
}

fn tags() -> Value {
    Value::Array(vec![Value::Array(vec![text("n"), text("17")])])
}

fn profile(relay: &str) -> String {
    let mut bytes = vec![0, 32];
    bytes.extend(transport_bytes());
    bytes.extend([1, relay.len().try_into().unwrap()]);
    bytes.extend(relay.as_bytes());
    bech32::encode::<Bech32>(Hrp::parse("nprofile").unwrap(), &bytes).unwrap()
}

fn cbor_fields() -> Vec<(&'static str, Value)> {
    vec![
        ("i", text("synthetic-wallet")),
        ("a", Value::Null),
        ("u", text("sat")),
        ("s", Value::Null),
        ("d", Value::Null),
        (
            "t",
            Value::Array(vec![map(&[
                ("t", text("nostr")),
                ("a", text(&profile(RELAY))),
                ("g", tags()),
            ])]),
        ),
        ("nut10", map(&[("k", text("P2PK")), ("d", text(SPENDING))])),
    ]
}

fn cbor_request(fields: &[(&str, Value)], trailing_byte: bool) -> String {
    let mut bytes = Vec::new();
    ciborium::ser::into_writer(&map(fields), &mut bytes).unwrap();
    if trailing_byte {
        bytes.push(0);
    }
    format!("creqA{}", URL_SAFE.encode(bytes))
}

fn append_tlv(out: &mut Vec<u8>, tag: u8, value: &[u8]) {
    out.push(tag);
    out.extend(u16::try_from(value.len()).unwrap().to_be_bytes());
    out.extend(value);
}

fn nut26_request(mutate: impl FnOnce(&mut Vec<u8>)) -> String {
    let mut top = Vec::new();
    let mut transport = Vec::new();
    let mut lock = Vec::new();
    let mut relay_tag = vec![1, b'r', RELAY.len().try_into().unwrap()];
    relay_tag.extend(RELAY.as_bytes());
    append_tlv(&mut transport, 1, &[0]);
    append_tlv(&mut transport, 2, &transport_bytes());
    append_tlv(&mut transport, 3, &relay_tag);
    append_tlv(&mut transport, 3, b"\x01n\x0217");
    append_tlv(&mut lock, 1, &[0]);
    append_tlv(&mut lock, 2, SPENDING.as_bytes());
    append_tlv(&mut top, 1, b"synthetic-wallet");
    append_tlv(&mut top, 3, &[0]);
    append_tlv(&mut top, 7, &transport);
    append_tlv(&mut top, 8, &lock);
    mutate(&mut top);
    bech32::encode_upper::<Bech32m>(Hrp::parse("creqb").unwrap(), &top).unwrap()
}

#[test]
fn encodings_agree_and_direct_request_keeps_the_binding() {
    let cbor = parse(&cbor_request(&cbor_fields(), false)).unwrap();
    let tlv = parse(&nut26_request(|_| {})).unwrap();
    assert_eq!(cbor.id(), Some("synthetic-wallet"));
    assert_eq!(cbor.spending_key().to_string(), SPENDING);
    assert_eq!(cbor.transport_key().to_string(), TRANSPORT);
    assert_eq!(cbor.relays(), &[Url::parse(RELAY).unwrap()]);
    assert!(cbor == tlv);
    assert!(parse(cbor.direct_request()).unwrap() == cbor);
    assert_eq!(
        LockedRequest::parse(
            cbor.direct_request(),
            &"https://wrong.example.com".parse().unwrap(),
            &[RELAY.parse().unwrap()]
        )
        .err(),
        Some(RequestError::Mint)
    );
}

#[test]
fn rejects_unlocked_and_alternate_conditions() {
    let mut fields = cbor_fields();
    fields.pop();
    assert_eq!(
        parse(&cbor_request(&fields, false)).err(),
        Some(RequestError::Lock)
    );
    fields.push((
        "nut10",
        map(&[
            ("k", text("P2PK")),
            ("d", text(SPENDING)),
            (
                "t",
                Value::Array(vec![Value::Array(vec![text("refund"), text(SPENDING)])]),
            ),
        ]),
    ));
    assert_eq!(
        parse(&cbor_request(&fields, false)).err(),
        Some(RequestError::Lock)
    );
}

#[test]
fn rejects_amount_single_use_wrong_mint_and_unapproved_relay() {
    for (field, value, error) in [
        ("a", Value::Integer(1.into()), RequestError::Terms),
        ("s", Value::Bool(true), RequestError::Terms),
        (
            "m",
            Value::Array(vec![text("https://wrong.example.com")]),
            RequestError::Mint,
        ),
        (
            "t",
            Value::Array(vec![map(&[
                ("t", text("nostr")),
                ("a", text(&profile("wss://unapproved.example.com"))),
                ("g", tags()),
            ])]),
            RequestError::Transport,
        ),
    ] {
        let mut fields = cbor_fields();
        fields.retain(|(name, _)| *name != field);
        fields.push((field, value));
        assert_eq!(
            parse(&cbor_request(&fields, false)).err(),
            Some(error),
            "{field}"
        );
    }
}

#[test]
fn rejects_ambiguous_duplicate_and_truncated_fields() {
    let mut fields = cbor_fields();
    assert_eq!(
        parse(&cbor_request(&fields, true)).err(),
        Some(RequestError::Encoding)
    );
    fields.push(("u", text("sat")));
    assert_eq!(
        parse(&cbor_request(&fields, false)).err(),
        Some(RequestError::Encoding)
    );
    assert_eq!(
        parse(&nut26_request(|top| append_tlv(top, 3, &[0]))).err(),
        Some(RequestError::Encoding)
    );
    assert_eq!(
        parse(&nut26_request(|top| top.extend([5, 0, 2, 1]))).err(),
        Some(RequestError::Encoding)
    );
    assert_eq!(
        parse(&nut26_request(|top| append_tlv(top, 2, &[0; 8]))).err(),
        Some(RequestError::Terms)
    );
}

#[test]
fn stock_android_builder_and_independent_nutshell_encoder_interoperate() {
    let locked = include_str!("fixtures/android-locked.txt");
    let unlocked = include_str!("fixtures/android-unlocked.txt");
    let nut26 = include_str!("fixtures/nutshell-nut26.txt");
    let stock = parse(locked).unwrap();

    assert_eq!(stock.id(), Some("synthetic-wallet"));
    assert_eq!(stock.spending_key().to_string(), SPENDING);
    assert_eq!(stock.transport_key().to_string(), TRANSPORT);
    assert!(parse(nut26).unwrap() == stock);
    assert!(parse(stock.direct_request()).unwrap() == stock);
    assert_eq!(parse(unlocked).err(), Some(RequestError::Lock));
}
