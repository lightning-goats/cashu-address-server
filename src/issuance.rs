//! Recipient-only NUT-11 output preparation and NUT-12 proof verification.

use std::collections::{BTreeMap, HashSet};

use secp256k1::{Keypair, PublicKey, Scalar, SecretKey, schnorr::Signature};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MAX_SATS: u64 = 1_000_000;

#[derive(Debug, PartialEq, Eq)]
pub enum IssuanceError {
    Amount,
    Keyset,
    Uneconomic,
    Crypto,
    Binding,
}

pub struct Keyset {
    pub id: String,
    pub denominations: BTreeMap<u64, PublicKey>,
    pub input_fee_ppk: u64,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct BlindedOutput {
    pub amount: u64,
    pub id: String,
    #[serde(rename = "B_")]
    pub blinded: String,
}

#[derive(Deserialize, Serialize)]
pub struct ClaimPlan {
    claim_key: String,
    outputs: Vec<FrozenOutput>,
    denomination_keys: BTreeMap<u64, String>,
    #[serde(with = "compressed")]
    recipient: PublicKey,
    face_value: u64,
    redemption_fee: u64,
}

#[derive(Deserialize, Serialize)]
struct FrozenOutput {
    output: BlindedOutput,
    secret: String,
    blind: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct BlindSignature {
    pub amount: u64,
    pub id: String,
    #[serde(rename = "C_")]
    pub signed: String,
    pub dleq: BlindDleq,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct BlindDleq {
    pub e: String,
    pub s: String,
}

#[derive(Deserialize, Serialize)]
pub struct Proof {
    pub amount: u64,
    pub id: String,
    pub secret: String,
    #[serde(rename = "C")]
    pub signature: String,
    pub dleq: ProofDleq,
}

impl Proof {
    /// NUT-07 lookup point for this immutable bearer secret.
    pub fn state_id(&self) -> Result<String, IssuanceError> {
        proof_point(&self.secret).map(|point| point.to_string())
    }
}

#[derive(Deserialize, Serialize)]
pub struct ProofDleq {
    pub e: String,
    pub s: String,
    pub r: String,
}

impl ClaimPlan {
    pub fn prepare(
        amount: u64,
        recipient: PublicKey,
        keys: &Keyset,
    ) -> Result<Self, IssuanceError> {
        if !(1..=MAX_SATS).contains(&amount) {
            return Err(IssuanceError::Amount);
        }
        if !valid_keyset_id(&keys.id) {
            return Err(IssuanceError::Keyset);
        }
        let denominations = (0..u64::BITS)
            .map(|bit| 1_u64 << bit)
            .filter(|denom| amount & denom != 0);
        let fee = u64::from(amount.count_ones())
            .checked_mul(keys.input_fee_ppk)
            .ok_or(IssuanceError::Uneconomic)?
            .div_ceil(1000);
        if fee >= amount {
            return Err(IssuanceError::Uneconomic);
        }
        let mut outputs = Vec::new();
        let mut denomination_keys = BTreeMap::new();
        for denom in denominations {
            let key = keys
                .denominations
                .get(&denom)
                .ok_or(IssuanceError::Keyset)?;
            denomination_keys.insert(denom, key.to_string());
            let nonce = hex::encode(rand::random::<[u8; 32]>());
            let secret = serde_json::to_string(&(
                "P2PK",
                Lock {
                    nonce: &nonce,
                    data: &recipient.to_string(),
                },
            ))
            .map_err(|_| IssuanceError::Crypto)?;
            let blind = random_secret();
            let blinded = blind_point(&secret, blind)?;
            outputs.push(FrozenOutput {
                output: BlindedOutput {
                    amount: denom,
                    id: keys.id.clone(),
                    blinded: blinded.to_string(),
                },
                secret,
                blind: blind.display_secret().to_string(),
            });
        }
        Ok(Self {
            claim_key: random_secret().display_secret().to_string(),
            outputs,
            denomination_keys,
            recipient,
            face_value: amount,
            redemption_fee: fee,
        })
    }

    pub fn outputs(&self) -> impl ExactSizeIterator<Item = &BlindedOutput> {
        self.outputs.iter().map(|item| &item.output)
    }

    pub(crate) fn locked_to(&self, recipient: PublicKey) -> bool {
        self.recipient == recipient
    }

    pub fn face_value(&self) -> u64 {
        self.face_value
    }

    pub fn redemption_fee(&self) -> u64 {
        self.redemption_fee
    }

    pub fn claim_pubkey(&self) -> Result<PublicKey, IssuanceError> {
        Ok(secret_key(&self.claim_key)?.public_key())
    }

    /// NUT-20 signs the quote identifier and the ordered amount/point tuples.
    pub fn sign_quote(&self, quote: &str) -> Result<Signature, IssuanceError> {
        let digest = self.quote_digest(quote)?;
        let pair = Keypair::from_secret_key(&secret_key(&self.claim_key)?);
        Ok(secp256k1::schnorr::sign_with_aux_rand(
            &digest,
            &pair,
            &rand::random(),
        ))
    }

    pub fn quote_digest(&self, quote: &str) -> Result<[u8; 32], IssuanceError> {
        if quote.is_empty() || quote.len() > 128 {
            return Err(IssuanceError::Binding);
        }
        let mut hasher = Sha256::new();
        hasher.update(b"Cashu_MintQuoteSig_v1");
        hash_field(&mut hasher, quote.as_bytes());
        for output in self.outputs() {
            let amount = output.amount.to_be_bytes();
            let amount_len = (u64::BITS - output.amount.leading_zeros()).div_ceil(8) as usize;
            hash_field(&mut hasher, &amount[8 - amount_len..]);
            hash_field(&mut hasher, &point(&output.blinded)?.serialize());
        }
        Ok(hasher.finalize().into())
    }

    /// Returns proofs only after the entire response matches the original plan.
    pub fn verify_issuance(
        &self,
        keys: &Keyset,
        signatures: &[BlindSignature],
    ) -> Result<Vec<Proof>, IssuanceError> {
        if signatures.len() != self.outputs.len() || signatures.is_empty() {
            return Err(IssuanceError::Binding);
        }
        let mut secrets = HashSet::new();
        let mut points = HashSet::new();
        let mut proofs = Vec::with_capacity(signatures.len());
        let mut total = 0_u64;
        for (frozen, signed) in self.outputs.iter().zip(signatures) {
            let output = &frozen.output;
            if signed.amount != output.amount
                || signed.id != output.id
                || signed.id != keys.id
                || !secrets.insert(&frozen.secret)
                || !points.insert(&output.blinded)
            {
                return Err(IssuanceError::Binding);
            }
            let (kind, lock): (String, Lock<'_>) =
                serde_json::from_str(&frozen.secret).map_err(|_| IssuanceError::Binding)?;
            if kind != "P2PK"
                || lock.data != self.recipient.to_string()
                || lock.nonce.len() != 64
                || !lock.nonce.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(IssuanceError::Binding);
            }
            let key = keys
                .denominations
                .get(&signed.amount)
                .ok_or(IssuanceError::Keyset)?;
            if self.denomination_keys.get(&signed.amount) != Some(&key.to_string()) {
                return Err(IssuanceError::Keyset);
            }
            let blind = secret_key(&frozen.blind)?;
            let blinded = point(&output.blinded)?;
            if blind_point(&frozen.secret, blind)? != blinded {
                return Err(IssuanceError::Binding);
            }
            let signed_point = point(&signed.signed)?;
            verify_dleq(key, &blinded, &signed_point, &signed.dleq)?;
            let unblinded = subtract(signed_point, multiply(*key, blind)?)?;
            total = total
                .checked_add(signed.amount)
                .ok_or(IssuanceError::Amount)?;
            proofs.push(Proof {
                amount: signed.amount,
                id: signed.id.clone(),
                secret: frozen.secret.clone(),
                signature: unblinded.to_string(),
                dleq: ProofDleq {
                    e: signed.dleq.e.clone(),
                    s: signed.dleq.s.clone(),
                    r: frozen.blind.clone(),
                },
            });
        }
        if total != self.face_value {
            return Err(IssuanceError::Amount);
        }
        Ok(proofs)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock<'a> {
    nonce: &'a str,
    data: &'a str,
}

fn valid_keyset_id(id: &str) -> bool {
    matches!(id.len(), 16 | 66)
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn random_secret() -> SecretKey {
    loop {
        if let Ok(key) = SecretKey::from_secret_bytes(rand::random()) {
            return key;
        }
    }
}

fn secret_key(encoded: &str) -> Result<SecretKey, IssuanceError> {
    encoded.parse().map_err(|_| IssuanceError::Crypto)
}

fn point(encoded: &str) -> Result<PublicKey, IssuanceError> {
    let point: PublicKey = encoded.parse().map_err(|_| IssuanceError::Crypto)?;
    if point.to_string() != encoded {
        return Err(IssuanceError::Crypto);
    }
    Ok(point)
}

fn hash_field(hash: &mut Sha256, data: &[u8]) {
    hash.update((data.len() as u32).to_be_bytes());
    hash.update(data);
}

fn multiply(point: PublicKey, scalar: SecretKey) -> Result<PublicKey, IssuanceError> {
    point
        .mul_tweak(&Scalar::from(scalar))
        .map_err(|_| IssuanceError::Crypto)
}

fn subtract(left: PublicKey, right: PublicKey) -> Result<PublicKey, IssuanceError> {
    left.combine(&right.negate())
        .map_err(|_| IssuanceError::Crypto)
}

fn blind_point(secret: &str, blind: SecretKey) -> Result<PublicKey, IssuanceError> {
    proof_point(secret)?
        .combine(&blind.public_key())
        .map_err(|_| IssuanceError::Crypto)
}

/// Compute the NUT-07 lookup point from the original NUT-11 secret.
fn proof_point(secret: &str) -> Result<PublicKey, IssuanceError> {
    let mut seed = Sha256::new();
    seed.update(b"Secp256k1_HashToCurve_Cashu_");
    seed.update(secret.as_bytes());
    let seed = seed.finalize();
    let mut candidate = [2_u8; 33];
    for counter in 0_u32..65_536 {
        let mut hash = Sha256::new();
        hash.update(seed);
        hash.update(counter.to_le_bytes());
        candidate[1..].copy_from_slice(&hash.finalize());
        if let Ok(point) = PublicKey::from_slice(&candidate) {
            return Ok(point);
        }
    }
    Err(IssuanceError::Crypto)
}

fn verify_dleq(
    key: &PublicKey,
    blinded: &PublicKey,
    signed: &PublicKey,
    dleq: &BlindDleq,
) -> Result<(), IssuanceError> {
    let e = secret_key(&dleq.e)?;
    let s = secret_key(&dleq.s)?;
    let r1 = subtract(s.public_key(), multiply(*key, e)?)?;
    let r2 = subtract(multiply(*blinded, s)?, multiply(*signed, e)?)?;
    let mut hasher = Sha256::new();
    for point in [&r1, &r2, key, signed] {
        hasher.update(hex::encode(point.serialize_uncompressed()).as_bytes());
    }
    let challenge: [u8; 32] = hasher.finalize().into();
    if challenge != e.to_secret_bytes() {
        return Err(IssuanceError::Crypto);
    }
    Ok(())
}

mod compressed {
    use super::*;

    pub fn serialize<S: serde::Serializer>(
        value: &PublicKey,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<PublicKey, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        point(&encoded).map_err(|_| serde::de::Error::custom("invalid compressed key"))
    }
}
