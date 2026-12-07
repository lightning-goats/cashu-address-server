//! JSON stdin/stdout adapter for the disposable mint harness.
use std::io;

use cashu_address_server::{
    invoice::{InvoiceTerms, verify_invoice},
    issuance::{BlindSignature, ClaimPlan, Keyset, Proof},
    request::LockedRequest,
};
use lightning_invoice::Currency;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct FixtureKeys {
    id: String,
    denominations: std::collections::BTreeMap<u64, String>,
    input_fee_ppk: u64,
}

impl TryFrom<FixtureKeys> for Keyset {
    type Error = secp256k1::Error;

    fn try_from(keys: FixtureKeys) -> Result<Self, Self::Error> {
        let denominations = keys
            .denominations
            .into_iter()
            .map(|(amount, point)| point.parse().map(|point| (amount, point)))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            id: keys.id,
            input_fee_ppk: keys.input_fee_ppk,
            denominations,
        })
    }
}

fn run(input: Value) -> Option<Value> {
    let command = input["command"].as_str()?;
    match command {
        "direct_request" => {
            let mint = input["mint"].as_str()?.parse().ok()?;
            let relays = match input["relays"].as_array() {
                Some(relays) => relays
                    .iter()
                    .map(|relay| relay.as_str()?.parse().ok())
                    .collect::<Option<Vec<_>>>()?,
                None => vec![input["relay"].as_str()?.parse().ok()?],
            };
            let request = LockedRequest::parse(input["request"].as_str()?, &mint, &relays).ok()?;
            Some(json!(request.direct_request()))
        }
        "prepare" => {
            let keys = Keyset::try_from(
                serde_json::from_value::<FixtureKeys>(input["keys"].clone()).ok()?,
            )
            .ok()?;
            let recipient = input["recipient"].as_str()?.parse().ok()?;
            let plan = ClaimPlan::prepare(input["amount"].as_u64()?, recipient, &keys).ok()?;
            Some(
                json!({ "claim_pubkey": plan.claim_pubkey().ok()?.to_string(), "fee": plan.redemption_fee(), "plan": plan }),
            )
        }
        "invoice" => {
            let invoice = verify_invoice(
                input["invoice"].as_str()?,
                InvoiceTerms {
                    amount_msat: input["amount_msat"].as_u64()?,
                    description: input["description"].as_str()?.as_bytes(),
                    currency: Currency::Bitcoin,
                    mint_invoice_key: input["invoice_key"].as_str()?.parse().ok()?,
                    current_time: input["now"].as_u64()?,
                    maximum_lifetime: 900,
                },
            )
            .ok()?;
            Some(
                json!({"payment_hash": hex::encode(invoice.payment_hash), "expiry": invoice.expires_at}),
            )
        }
        "sign" => {
            let plan: ClaimPlan = serde_json::from_value(input["plan"].clone()).ok()?;
            let signature = plan.sign_quote(input["quote"].as_str()?).ok()?;
            Some(
                json!({"outputs": plan.outputs().collect::<Vec<_>>(), "signature": signature.to_string()}),
            )
        }
        "recover" => {
            let keys = Keyset::try_from(
                serde_json::from_value::<FixtureKeys>(input["keys"].clone()).ok()?,
            )
            .ok()?;
            let plan: ClaimPlan = serde_json::from_value(input["plan"].clone()).ok()?;
            let signatures: Vec<BlindSignature> =
                serde_json::from_value(input["signatures"].clone()).ok()?;
            serde_json::to_value(plan.verify_issuance(&keys, &signatures).ok()?).ok()
        }
        "proof_state_ids" => {
            let proofs: Vec<Proof> = serde_json::from_value(input["proofs"].clone()).ok()?;
            let ids = proofs
                .iter()
                .map(Proof::state_id)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            Some(json!(ids))
        }
        _ => None,
    }
}

fn main() -> io::Result<()> {
    let output = serde_json::from_reader(io::stdin().lock())
        .ok()
        .and_then(run);
    match output {
        Some(output) => {
            serde_json::to_writer(io::stdout().lock(), &output).map_err(io::Error::other)
        }
        None => Err(io::Error::other("fixture request failed verification")),
    }
}
