//! Enrollment policy for reusable, recipient-only NUT-18 and NUT-26 requests.

mod wire;

use std::{error::Error, fmt};

use bech32::{Bech32, primitives::decode::CheckedHrpstring};
use secp256k1::{PublicKey, XOnlyPublicKey};
use url::{Host, Url};

const MAX_REQUEST_BYTES: usize = 8192;
const MAX_RELAYS: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestError {
    Encoding,
    Terms,
    Mint,
    Lock,
    Transport,
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Encoding => "Use a valid Cashu payment request.",
            Self::Terms => {
                "Use an amountless, reusable sat request with no required payment method."
            }
            Self::Mint => "Select the configured mint or leave the request unrestricted.",
            Self::Lock => {
                "Use Receive Locked Ecash with one compressed P2PK key and no other conditions."
            }
            Self::Transport => {
                "Enable NIP-17 receipt and configure up to eight approved secure relays."
            }
        })
    }
}

impl Error for RequestError {}

#[derive(Clone, Eq, PartialEq)]
pub struct LockedRequest {
    id: Option<String>,
    spending_key: PublicKey,
    transport_key: XOnlyPublicKey,
    relays: Vec<Url>,
    direct_request: String,
}

impl LockedRequest {
    /// Use a verified replacement transport with the original request ID and spending lock.
    pub(crate) fn retarget(
        original: &str,
        replacement: &str,
        mint: &Url,
        approved_relays: &[Url],
    ) -> Result<Self, RequestError> {
        let original = wire::decode(original)?;
        let replacement = Self::parse(replacement, mint, approved_relays)?;
        let lock = original.nut10.ok_or(RequestError::Lock)?;
        if lock.k != "P2PK" || lock.t.is_some() || lock.d != replacement.spending_key.to_string() {
            return Err(RequestError::Lock);
        }
        let wire = wire::decode(replacement.direct_request())?;
        let [transport] = wire.t.as_deref().unwrap_or_default() else {
            return Err(RequestError::Transport);
        };
        let direct_request =
            wire::encode_direct(original.i.as_deref(), mint.as_str(), &lock.d, transport)?;
        Self::parse(&direct_request, mint, approved_relays)
    }
    /// `approved_relays` is operator policy, applied to exact normalized URLs.
    /// The relay worker must separately enforce public-address egress at connection time.
    pub fn parse(
        input: &str,
        mint_url: &Url,
        approved_relays: &[Url],
    ) -> Result<Self, RequestError> {
        let input = input.trim();
        if !input.is_ascii() || input.len() > MAX_REQUEST_BYTES {
            return Err(RequestError::Encoding);
        }

        let request = wire::decode(input)?;
        if request.a.is_some()
            || request.s == Some(true)
            || request.sm.is_some_and(|methods| !methods.is_empty())
            || request.u.as_deref() != Some("sat")
            || request.i.as_ref().is_some_and(|id| {
                id.is_empty() || id.len() > 128 || id.chars().any(char::is_control)
            })
        {
            return Err(RequestError::Terms);
        }
        validate_mints(request.m.as_deref(), mint_url)?;

        let lock = request.nut10.ok_or(RequestError::Lock)?;
        if lock.k != "P2PK" || lock.d.len() != 66 || lock.t.is_some() {
            return Err(RequestError::Lock);
        }
        let spending_key = lock
            .d
            .parse::<PublicKey>()
            .map_err(|_| RequestError::Lock)?;

        let [transport] = request.t.as_deref().unwrap_or_default() else {
            return Err(RequestError::Transport);
        };
        if transport.t != "nostr"
            || transport.g.as_deref() != Some(&[vec!["n".into(), "17".into()]])
        {
            return Err(RequestError::Transport);
        }
        let (transport_key, relays) = profile(&transport.a, approved_relays)?;
        let direct_request = wire::encode_direct(
            request.i.as_deref(),
            mint_url.as_str(),
            &spending_key.to_string(),
            transport,
        )?;
        Ok(Self {
            id: request.i,
            spending_key,
            transport_key,
            relays,
            direct_request,
        })
    }

    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    pub fn spending_key(&self) -> PublicKey {
        self.spending_key
    }

    pub fn transport_key(&self) -> XOnlyPublicKey {
        self.transport_key
    }

    pub fn relays(&self) -> &[Url] {
        &self.relays
    }

    /// Return the mint-restricted NUT-18 form for a consent-gated public profile.
    pub fn direct_request(&self) -> &str {
        &self.direct_request
    }
}

fn validate_mints(mints: Option<&[String]>, mint: &Url) -> Result<(), RequestError> {
    if mints.is_none()
        || mints.is_some_and(|mints| {
            mints.iter().any(|candidate| {
                Url::parse(candidate).is_ok_and(|candidate| {
                    candidate.as_str().trim_end_matches('/') == mint.as_str().trim_end_matches('/')
                })
            })
        })
    {
        Ok(())
    } else {
        Err(RequestError::Mint)
    }
}

fn profile(
    target: &str,
    approved_relays: &[Url],
) -> Result<(XOnlyPublicKey, Vec<Url>), RequestError> {
    let checked = CheckedHrpstring::new::<Bech32>(target).map_err(|_| RequestError::Transport)?;
    if !checked.hrp().as_str().eq_ignore_ascii_case("nprofile") {
        return Err(RequestError::Transport);
    }
    checked
        .validate_segwit_padding()
        .map_err(|_| RequestError::Transport)?;
    let bytes: Vec<u8> = checked.byte_iter().collect();
    let mut raw = bytes.as_slice();
    let mut key = None;
    let mut relays = Vec::new();
    let mut relay_count = 0;
    while !raw.is_empty() {
        let [tag, length, tail @ ..] = raw else {
            return Err(RequestError::Transport);
        };
        let (value, rest) = tail
            .split_at_checked(usize::from(*length))
            .ok_or(RequestError::Transport)?;
        raw = rest;
        match tag {
            0 if key.is_none() => {
                let bytes = value.try_into().map_err(|_| RequestError::Transport)?;
                key = Some(
                    XOnlyPublicKey::from_byte_array(bytes).map_err(|_| RequestError::Transport)?,
                );
            }
            1 if relay_count < MAX_RELAYS => {
                relay_count += 1;
                let url = std::str::from_utf8(value).map_err(|_| RequestError::Transport)?;
                let relay = Url::parse(url).map_err(|_| RequestError::Transport)?;
                if relay.scheme() != "wss"
                    || !matches!(relay.host(), Some(Host::Domain(host)) if host.contains('.'))
                    || !relay.username().is_empty()
                    || relay.password().is_some()
                    || relay.fragment().is_some()
                    || relay.query().is_some()
                    || !approved_relays.contains(&relay)
                {
                    return Err(RequestError::Transport);
                }
                if !relays.contains(&relay) {
                    relays.push(relay);
                }
            }
            _ => return Err(RequestError::Transport),
        }
    }
    if relays.is_empty() {
        return Err(RequestError::Transport);
    }
    Ok((key.ok_or(RequestError::Transport)?, relays))
}
