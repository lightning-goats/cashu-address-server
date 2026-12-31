//! Keep the public WebPKI roots separate from private service trust anchors.

use reqwest::{Certificate, Client, ClientBuilder};
use rustls::{ClientConfig, RootCertStore, crypto::aws_lc_rs};

/// Match the original WebPKI-only trust policy, including in test clients.
/// Reqwest 0.13 otherwise selects the platform verifier.
pub fn builder() -> ClientBuilder {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = ClientConfig::builder_with_provider(aws_lc_rs::default_provider().into())
        .with_safe_default_protocol_versions()
        .expect("AWS-LC supports the default TLS protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Client::builder().tls_backend_preconfigured(tls)
}

/// Reqwest handles the private PEM identity and verifies the hostname against
/// the configured service root.
pub(crate) fn private_builder(root: Certificate) -> ClientBuilder {
    Client::builder()
        .tls_backend_rustls()
        .tls_certs_only([root])
}
