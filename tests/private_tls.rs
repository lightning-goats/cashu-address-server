use std::{env, fs, path::Path};

use cashu_address_server::{
    provider::{ClaimRequest, PrivateHttp, QuoteRequest},
    quote::{Mint, ProviderError},
};

#[tokio::test]
#[ignore = "requires the disposable TLS fixture driven by tools/private-tls/test.sh"]
async fn requires_pinned_tls_client_identity_and_token() {
    let directory = env::var("CAS_TEST_PRIVATE_TLS_DIR").unwrap();
    let origin = env::var("CAS_TEST_PRIVATE_TLS_ORIGIN").unwrap();
    let bearer = fs::read_to_string(Path::new(&directory).join("token")).unwrap();
    let load = |name: &str| fs::read(Path::new(&directory).join(name)).unwrap();
    let client = |cert, anchor, token| {
        PrivateHttp::new(origin.parse().unwrap(), &load(anchor), &load(cert), token).unwrap()
    };

    let good = client("claimant.pem", "ca.crt", bearer.trim());
    assert_eq!(good.keyset(None).await.unwrap().denominations.len(), 1);
    assert!(matches!(
        client("claimant.pem", "wrong-ca.crt", bearer.trim())
            .keyset(None)
            .await,
        Err(ProviderError::Unavailable)
    ));
    assert!(matches!(
        client("edge.pem", "ca.crt", bearer.trim())
            .keyset(None)
            .await,
        Err(ProviderError::Unavailable)
    ));
    let mut wrong_token = bearer.trim().to_owned();
    wrong_token.push('x');
    assert!(matches!(
        client("claimant.pem", "ca.crt", &wrong_token)
            .keyset(None)
            .await,
        Err(ProviderError::Unavailable)
    ));

    let operation = "00000000-0000-4000-8000-000000000001".parse().unwrap();
    let recovery_token = fs::read_to_string(Path::new(&directory).join("recovery-token")).unwrap();
    let recovery = client("recovery.pem", "ca.crt", recovery_token.trim());
    let recovered = recovery.lookup_recovery(operation).await.unwrap();
    assert_eq!(recovered.quote.operation, operation);
    assert_eq!(recovered.settled_at, Some(1_800_000_000));
    assert!(recovered.issued);
    for unauthorized in [&good, &client("recovery.pem", "ca.crt", bearer.trim())] {
        assert!(matches!(
            unauthorized.lookup_recovery(operation).await,
            Err(ProviderError::Unavailable)
        ));
    }
    let quote = QuoteRequest {
        operation,
        amount_sat: 1,
        unit: "sat",
        description_hash: "00".repeat(32),
        claim_pubkey: "synthetic-claim-key".into(),
        keyset_id: "009aa77b12345678".into(),
        outputs: vec![],
    };
    assert!(matches!(
        good.create(&quote).await,
        Err(ProviderError::Conflict)
    ));
    assert!(matches!(
        recovery.create(&quote).await,
        Err(ProviderError::Unavailable)
    ));
    assert!(matches!(
        recovery
            .issue(
                operation,
                &ClaimRequest {
                    outputs: &[],
                    signature: String::new()
                }
            )
            .await,
        Err(ProviderError::Unavailable)
    ));
}
