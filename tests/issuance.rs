use std::collections::BTreeMap;

use cashu_address_server::issuance::{ClaimPlan, IssuanceError, Keyset};
use secp256k1::{SECP256K1, SecretKey};

#[test]
fn denomination_boundaries_fee_and_retry_material() {
    let wallet = SecretKey::from_byte_array([3; 32])
        .unwrap()
        .public_key(SECP256K1);
    let mint_key = SecretKey::from_byte_array([4; 32])
        .unwrap()
        .public_key(SECP256K1);
    let mut keys = Keyset {
        id: "009aa77b12345678".into(),
        denominations: BTreeMap::from([(1, mint_key), (2, mint_key), (4, mint_key), (8, mint_key)]),
        input_fee_ppk: 100,
    };
    assert!(matches!(
        ClaimPlan::prepare(0, wallet, &keys),
        Err(IssuanceError::Amount)
    ));
    assert!(matches!(
        ClaimPlan::prepare(1, wallet, &keys),
        Err(IssuanceError::Uneconomic)
    ));
    assert!(matches!(
        ClaimPlan::prepare(16, wallet, &keys),
        Err(IssuanceError::Keyset)
    ));
    let first = ClaimPlan::prepare(15, wallet, &keys).unwrap();
    let second = ClaimPlan::prepare(15, wallet, &keys).unwrap();
    assert_eq!(first.face_value(), 15);
    assert_eq!(first.redemption_fee(), 1);
    assert_eq!(
        first
            .outputs()
            .map(|output| output.amount)
            .collect::<Vec<_>>(),
        [1, 2, 4, 8]
    );
    assert!(
        first
            .outputs()
            .zip(second.outputs())
            .all(|(first, second)| first.blinded != second.blinded)
    );

    let recovered: ClaimPlan =
        serde_json::from_slice(&serde_json::to_vec(&first).unwrap()).unwrap();
    let quote = "fixture-quote";
    assert_eq!(
        recovered.quote_digest(quote).unwrap(),
        first.quote_digest(quote).unwrap()
    );
    assert_eq!(
        recovered.claim_pubkey().unwrap(),
        first.claim_pubkey().unwrap()
    );
    let (key, _) = recovered.claim_pubkey().unwrap().x_only_public_key();
    let signature = recovered.sign_quote(quote).unwrap();
    assert!(
        signature
            .verify(&recovered.quote_digest(quote).unwrap(), &key)
            .is_ok()
    );
    assert!(
        signature
            .verify(&recovered.quote_digest("other-quote").unwrap(), &key)
            .is_err()
    );

    keys.input_fee_ppk = 0;
    assert_eq!(
        ClaimPlan::prepare(1, wallet, &keys)
            .unwrap()
            .redemption_fee(),
        0
    );
    keys.input_fee_ppk = u64::MAX;
    assert!(matches!(
        ClaimPlan::prepare(15, wallet, &keys),
        Err(IssuanceError::Uneconomic)
    ));
}
