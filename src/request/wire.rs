use std::collections::BTreeSet;

use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use bech32::{Bech32, Bech32m, Hrp, primitives::decode::CheckedHrpstring};
use serde::{Deserialize, Serialize};

use super::RequestError::{self, Encoding, Lock, Terms, Transport as InvalidTransport};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub i: Option<String>,
    pub a: Option<u64>,
    pub u: Option<String>,
    pub s: Option<bool>,
    pub m: Option<Vec<String>>,
    #[serde(rename = "d")]
    _description: Option<String>,
    pub t: Option<Vec<Transport>>,
    pub nut10: Option<LockFields>,
    #[serde(rename = "mp")]
    _mint_preferred: Option<bool>,
    pub sm: Option<Vec<ciborium::Value>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Transport {
    pub t: String,
    pub a: String,
    pub g: Option<Vec<Vec<String>>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LockFields {
    pub k: String,
    pub d: String,
    pub t: Option<Vec<Vec<String>>>,
}

pub(super) fn decode(input: &str) -> Result<Request, RequestError> {
    if let Some(encoded) = input.strip_prefix("creqA") {
        let bytes = if encoded.ends_with('=') {
            URL_SAFE.decode(encoded)
        } else {
            URL_SAFE_NO_PAD.decode(encoded)
        }
        .map_err(|_| Encoding)?;
        // Decode to a value first so CBOR semantic tags and non-text field names
        // cannot be silently interpreted as enrollment fields by the typed decoder.
        let mut reader = bytes.as_slice();
        let request: ciborium::Value =
            ciborium::de::from_reader_with_recursion_limit(&mut reader, 12)
                .map_err(|_| Encoding)?;
        if !reader.is_empty() || !matches!(request, ciborium::Value::Map(_)) {
            return Err(Encoding);
        }
        check_cbor_fields(&request)?;
        request.deserialized().map_err(|_| Encoding)
    } else {
        decode_tlv_request(input)
    }
}

fn check_cbor_fields(value: &ciborium::Value) -> Result<(), RequestError> {
    use ciborium::Value;
    match value {
        Value::Map(fields) => {
            let mut names = BTreeSet::new();
            for (name, value) in fields {
                let Value::Text(name) = name else {
                    return Err(Encoding);
                };
                if !names.insert(name) {
                    return Err(Encoding);
                }
                check_cbor_fields(value)?;
            }
            Ok(())
        }
        Value::Array(values) => values.iter().try_for_each(check_cbor_fields),
        Value::Tag(..) => Err(Encoding),
        _ => Ok(()),
    }
}

fn decode_tlv_request(input: &str) -> Result<Request, RequestError> {
    let checked = CheckedHrpstring::new::<Bech32m>(input).map_err(|_| Encoding)?;
    if !checked.hrp().as_str().eq_ignore_ascii_case("creqb") {
        return Err(Encoding);
    }
    checked.validate_segwit_padding().map_err(|_| Encoding)?;
    let bytes: Vec<_> = checked.byte_iter().collect();
    let mut request = Request::default();
    for (tag, bytes) in tlvs(&bytes, &[1, 2, 3, 4, 6, 8, 9])? {
        match tag {
            1 => request.i = Some(string(bytes)?),
            2 | 10 => return Err(Terms),
            3 if bytes == [0] || bytes == b"sat" => request.u = Some("sat".into()),
            3 => return Err(Terms),
            4 => request.s = Some(boolean(bytes)?),
            5 => request.m.get_or_insert_with(Vec::new).push(string(bytes)?),
            6 => request._description = Some(string(bytes)?),
            7 => request
                .t
                .get_or_insert_with(Vec::new)
                .push(decode_transport(bytes)?),
            8 => request.nut10 = Some(decode_lock(bytes)?),
            9 => request._mint_preferred = Some(boolean(bytes)?),
            _ => return Err(Encoding),
        }
    }
    Ok(request)
}

fn decode_lock(bytes: &[u8]) -> Result<LockFields, RequestError> {
    let mut kind = false;
    let mut key = None;
    for (tag, bytes) in tlvs(bytes, &[1, 2])? {
        match tag {
            1 if bytes == [0] => kind = true,
            2 => key = Some(string(bytes)?),
            _ => return Err(Lock),
        }
    }
    if !kind {
        return Err(Lock);
    }
    Ok(LockFields {
        k: "P2PK".into(),
        d: key.ok_or(Lock)?,
        t: None,
    })
}

fn decode_transport(bytes: &[u8]) -> Result<Transport, RequestError> {
    let mut nostr = false;
    let mut key = None;
    let mut relays = Vec::new();
    let mut nip17 = false;
    for (tag, bytes) in tlvs(bytes, &[1, 2])? {
        match tag {
            1 if bytes == [0] => nostr = true,
            2 if bytes.len() == 32 => key = Some(bytes),
            3 => {
                let (name, value) = tag_field(bytes)?;
                let (value, remainder) = tag_field(value)?;
                if !remainder.is_empty() {
                    return Err(InvalidTransport);
                }
                match name {
                    b"n" if value == b"17" && !nip17 => nip17 = true,
                    b"r" => relays.push(value),
                    _ => return Err(InvalidTransport),
                }
            }
            _ => return Err(InvalidTransport),
        }
    }
    if !nostr || !nip17 || !(1..=super::MAX_RELAYS).contains(&relays.len()) {
        return Err(InvalidTransport);
    }
    let mut profile = vec![0, 32];
    profile.extend_from_slice(key.ok_or(InvalidTransport)?);
    for relay in relays {
        profile.extend([1, u8::try_from(relay.len()).map_err(|_| InvalidTransport)?]);
        profile.extend_from_slice(relay);
    }
    Ok(Transport {
        t: "nostr".into(),
        a: bech32::encode::<Bech32>(Hrp::parse("nprofile").map_err(|_| Encoding)?, &profile)
            .map_err(|_| InvalidTransport)?,
        g: Some(vec![vec!["n".into(), "17".into()]]),
    })
}

fn tag_field(bytes: &[u8]) -> Result<(&[u8], &[u8]), RequestError> {
    let (length, value) = bytes.split_first().ok_or(InvalidTransport)?;
    value
        .split_at_checked(usize::from(*length))
        .ok_or(InvalidTransport)
}

fn tlvs<'a>(mut bytes: &'a [u8], singleton: &[u8]) -> Result<Vec<(u8, &'a [u8])>, RequestError> {
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    while !bytes.is_empty() {
        let [tag, high, low, tail @ ..] = bytes else {
            return Err(Encoding);
        };
        let length = usize::from(u16::from_be_bytes([*high, *low]));
        let (value, rest) = tail.split_at_checked(length).ok_or(Encoding)?;
        if singleton.contains(tag) && !seen.insert(*tag) {
            return Err(Encoding);
        }
        result.push((*tag, value));
        bytes = rest;
    }
    Ok(result)
}

fn string(value: &[u8]) -> Result<String, RequestError> {
    String::from_utf8(value.to_vec()).map_err(|_| Encoding)
}

fn boolean(value: &[u8]) -> Result<bool, RequestError> {
    match value {
        [0] => Ok(false),
        [1] => Ok(true),
        _ => Err(Encoding),
    }
}

pub(super) fn encode_direct(
    id: Option<&str>,
    mint: &str,
    key: &str,
    transport: &Transport,
) -> Result<String, RequestError> {
    #[derive(Serialize)]
    struct PublicRequest<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        i: Option<&'a str>,
        u: &'static str,
        m: [&'a str; 1],
        t: [&'a Transport; 1],
        nut10: PublicLock<'a>,
    }
    #[derive(Serialize)]
    struct PublicLock<'a> {
        k: &'static str,
        d: &'a str,
    }
    let request = PublicRequest {
        i: id,
        u: "sat",
        m: [mint],
        t: [transport],
        nut10: PublicLock { k: "P2PK", d: key },
    };
    let mut bytes = Vec::new();
    ciborium::ser::into_writer(&request, &mut bytes).map_err(|_| Encoding)?;
    Ok(format!("creqA{}", URL_SAFE_NO_PAD.encode(bytes)))
}
