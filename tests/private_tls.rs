use std::{env, fs, path::Path};

use cashu_address_server::{
    provider::PrivateHttp,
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
}
