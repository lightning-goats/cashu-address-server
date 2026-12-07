//! Observe a disposable mint's stock-wallet acceptance proofs without spending them.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read},
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::URL_SAFE};
use cashu_address_server::{
    issuance::Proof,
    proof_state::{ProofStatus, PublicMintStatus, SpendState},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

const MAX_INPUT: u64 = 128 * 1024;
const MAX_PAYMENTS: usize = 3;
const MAX_PROOFS: usize = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InboxExport {
    token: String,
    sats: u64,
}

#[derive(Deserialize)]
struct CashuToken {
    token: Vec<MintProofs>,
    unit: String,
}

#[derive(Deserialize)]
struct MintProofs {
    mint: Url,
    proofs: Vec<Proof>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexedProof {
    y: String,
    amount: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptIndex {
    mint: Url,
    payments: Vec<Vec<IndexedProof>>,
}

impl ReceiptIndex {
    fn from_exports(mint: &Url, exports: Vec<InboxExport>) -> Result<Self, &'static str> {
        if !(1..=MAX_PAYMENTS).contains(&exports.len()) {
            return Err("expected one to three invoice exports");
        }
        let mut payments = Vec::new();
        for export in exports {
            let token = URL_SAFE
                .decode(
                    export
                        .token
                        .trim()
                        .strip_prefix("cashuA")
                        .ok_or("expected a CAS inbox export")?,
                )
                .map_err(|_| "invalid inbox export encoding")?;
            let token: CashuToken =
                serde_json::from_slice(&token).map_err(|_| "invalid inbox export body")?;
            let [group] = &token.token[..] else {
                return Err("each export must contain exactly one mint's proofs");
            };
            if &group.mint != mint || token.unit != "sat" {
                return Err("export mint or unit mismatch");
            }
            let proof_sum = group
                .proofs
                .iter()
                .try_fold(0_u64, |total, proof| total.checked_add(proof.amount));
            if proof_sum != Some(export.sats) {
                return Err("the export does not match its stated sats");
            }
            let mut payment = group
                .proofs
                .iter()
                .map(|proof| {
                    Ok(IndexedProof {
                        y: proof.state_id().map_err(|_| "invalid proof secret")?,
                        amount: proof.amount,
                    })
                })
                .collect::<Result<Vec<_>, &'static str>>()?;
            payment.sort_unstable_by(|a, b| a.y.cmp(&b.y));
            payments.push(payment);
        }
        let index = Self {
            mint: mint.clone(),
            payments,
        };
        index.ids(mint)?;
        Ok(index)
    }

    fn ids(&self, mint: &Url) -> Result<Vec<String>, &'static str> {
        if &self.mint != mint || !(1..=MAX_PAYMENTS).contains(&self.payments.len()) {
            return Err("index mint or payment count mismatch");
        }
        let mut unique = BTreeSet::new();
        let mut ids = Vec::new();
        for payment in &self.payments {
            if payment.is_empty() {
                return Err("each payment must contain proofs");
            }
            for proof in payment {
                let point = proof
                    .y
                    .parse::<secp256k1::PublicKey>()
                    .map_err(|_| "invalid NUT-07 lookup point")?;
                if point.to_string() != proof.y || proof.amount == 0 || !unique.insert(&proof.y) {
                    return Err("invalid or repeated proof across indexed payments");
                }
                ids.push(proof.y.clone());
            }
        }
        if ids.len() > MAX_PROOFS {
            return Err("too many proofs for one mint observation");
        }
        Ok(ids)
    }

    fn summarize(
        &self,
        states: &BTreeMap<String, SpendState>,
        expected: SpendState,
    ) -> Result<Value, &'static str> {
        let payments = self
            .payments
            .iter()
            .map(|payment| {
                let face_sat = payment.iter().try_fold(0_u64, |total, proof| {
                    if states.get(&proof.y) != Some(&expected) {
                        return Err("original proof set does not match the expected mint state");
                    }
                    total
                        .checked_add(proof.amount)
                        .ok_or("invalid proof totals")
                })?;
                Ok(json!({"face_sat": face_sat, "proof_count": payment.len()}))
            })
            .collect::<Result<Vec<_>, &'static str>>()?;
        let fingerprint =
            Sha256::digest(serde_json::to_vec(self).map_err(|_| "invalid receipt index")?);
        let observed_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "invalid observer clock")?
            .as_secs();
        let proof_state = match expected {
            SpendState::Unspent => "unspent",
            SpendState::Spent => "spent",
            SpendState::Pending => "pending",
        };
        Ok(json!({
            "index_sha256": hex::encode(fingerprint),
            "observed_unix": observed_unix,
            "proof_state": proof_state,
            "payments": payments,
        }))
    }
}

async fn run() -> Result<Value, &'static str> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [action, origin] = args.as_slice() else {
        return Err("usage: staging_receipt <index|unspent|spent> <approved HTTPS mint URL>");
    };
    let expected = match action.as_str() {
        "index" => None,
        "unspent" => Some(SpendState::Unspent),
        "spent" => Some(SpendState::Spent),
        _ => return Err("expected index, unspent, or spent"),
    };
    let mint: Url = origin.parse().map_err(|_| "invalid mint origin")?;
    // Use the production NUT-07 client. Even if the input names a different
    // destination, only the origin supplied separately by the operator is used.
    let observer =
        PublicMintStatus::new(mint.clone()).map_err(|_| "invalid public HTTPS mint origin")?;
    let mut input = Vec::new();
    io::stdin()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut input)
        .map_err(|_| "unable to read receipt input")?;
    if input.len() as u64 > MAX_INPUT {
        return Err("receipt input is too large");
    }
    let Some(expected) = expected else {
        let exports = serde_json::from_slice(&input).map_err(|_| "invalid inbox export list")?;
        let index = ReceiptIndex::from_exports(&mint, exports)?;
        return serde_json::to_value(index).map_err(|_| "unable to encode receipt index");
    };
    let index: ReceiptIndex =
        serde_json::from_slice(&input).map_err(|_| "invalid receipt index")?;
    let ids = index.ids(&mint)?;
    let states = observer
        .states(&mint, &ids)
        .await
        .map_err(|_| "unable to verify original proof states at the mint")?;
    index.summarize(&states, expected)
}

#[tokio::main]
async fn main() -> io::Result<()> {
    let report = run().await.map_err(io::Error::other)?;
    serde_json::to_writer(io::stdout(), &report).map_err(io::Error::other)?;
    println!();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cashu_address_server::issuance::ProofDleq;

    fn export(mint: &Url, secret: &str) -> InboxExport {
        let proof = Proof {
            amount: 16,
            id: "0011223344556677".into(),
            secret: secret.into(),
            signature: "unused synthetic signature".into(),
            dleq: ProofDleq {
                e: String::new(),
                s: String::new(),
                r: String::new(),
            },
        };
        let group = json!({"mint": mint, "proofs": [proof]});
        let token = serde_json::to_vec(&json!({"token": [group], "unit": "sat"})).unwrap();
        InboxExport {
            token: format!("cashuA{}", URL_SAFE.encode(token)),
            sats: 16,
        }
    }

    #[test]
    fn reports_same_two_independent_proof_sets_in_both_observations() {
        let mint = "https://mint.example.net/".parse().unwrap();
        let other = "https://other.example.net/".parse().unwrap();
        let index = ReceiptIndex::from_exports(
            &mint,
            vec![export(&mint, "first secret"), export(&mint, "other secret")],
        )
        .unwrap();
        let ids = index.ids(&mint).unwrap();
        assert_ne!(ids[0], ids[1]);
        assert!(index.ids(&other).is_err());
        let unspent = ids
            .iter()
            .map(|id| (id.clone(), SpendState::Unspent))
            .collect();
        let spent = ids
            .iter()
            .map(|id| (id.clone(), SpendState::Spent))
            .collect();
        let initial = index.summarize(&unspent, SpendState::Unspent).unwrap();
        let final_state = index.summarize(&spent, SpendState::Spent).unwrap();
        assert_eq!(initial["index_sha256"], final_state["index_sha256"]);
        assert_eq!(initial["proof_state"], "unspent");
        assert_eq!(final_state["proof_state"], "spent");
        assert_eq!(
            final_state["payments"],
            json!([
                {"face_sat":16,"proof_count":1}, {"face_sat":16,"proof_count":1}
            ])
        );
        let report = final_state.to_string();
        assert!(!report.contains("example.net"));
        assert!(ids.iter().all(|id| !report.contains(id)));
        let indexed = serde_json::to_string(&index).unwrap();
        assert!(!indexed.contains("first secret") && !indexed.contains("other secret"));
        assert!(!indexed.contains("cashuA") && !indexed.contains("synthetic signature"));
    }

    #[test]
    fn rejects_duplicate_exports_wrong_origin_and_incomplete_states() {
        let mint = "https://mint.example.net/".parse().unwrap();
        let foreign_mint = "https://other.example.net/".parse().unwrap();
        assert!(
            ReceiptIndex::from_exports(&mint, vec![export(&mint, "same"), export(&mint, "same")])
                .is_err()
        );
        assert!(ReceiptIndex::from_exports(&mint, vec![export(&foreign_mint, "foreign")]).is_err());
        let mut wrong_total = export(&mint, "wrong total");
        wrong_total.sats = 1;
        assert!(ReceiptIndex::from_exports(&mint, vec![wrong_total]).is_err());
        let index = ReceiptIndex::from_exports(&mint, vec![export(&mint, "one")]).unwrap();
        let id = index.ids(&mint).unwrap().pop().unwrap();
        assert!(
            index
                .summarize(&BTreeMap::new(), SpendState::Spent)
                .is_err()
        );
        assert!(
            index
                .summarize(&[(id, SpendState::Pending)].into(), SpendState::Spent)
                .is_err()
        );
    }
}
