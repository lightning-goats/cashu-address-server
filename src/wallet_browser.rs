//! Browser access for the explicitly selected wallet-to-CAS API routes.

use axum::{
    Router,
    http::{HeaderValue, Method, header},
};
use tower_http::cors::CorsLayer;
use url::Url;

pub(crate) fn https_origin(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    (url.scheme() == "https"
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

pub struct WalletBrowser(HeaderValue);

impl WalletBrowser {
    pub fn new(origin: &str) -> Result<Self, &'static str> {
        let url = https_origin(origin).ok_or("CAS_WALLET_API_ORIGIN must be an HTTPS origin")?;
        let origin = HeaderValue::from_str(&url.origin().ascii_serialization())
            .map_err(|_| "invalid CAS_WALLET_API_ORIGIN")?;
        Ok(Self(origin))
    }

    pub(crate) fn allow(&self, router: Router) -> Router {
        router.layer(
            CorsLayer::new()
                .allow_origin(self.0.clone())
                .allow_methods([Method::POST])
                .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]),
        )
    }

    pub(crate) fn allow_lnurl(&self, router: Router) -> Router {
        router.layer(
            CorsLayer::new()
                .allow_origin(self.0.clone())
                .allow_methods([Method::GET]),
        )
    }
}
