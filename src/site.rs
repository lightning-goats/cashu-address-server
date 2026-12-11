//! Same-origin, dependency-pinned browser pages.

use axum::{
    Extension, Router,
    http::{HeaderValue, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};

macro_rules! asset {
    ($name:ident, $path:literal, $mime:literal) => {
        async fn $name() -> Response {
            (
                [
                    (header::CONTENT_TYPE, $mime),
                    (header::CACHE_CONTROL, "public, max-age=300"),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                ],
                include_str!($path),
            )
                .into_response()
        }
    };
}

asset!(stylesheet, "../web/site.css", "text/css; charset=utf-8");
asset!(script, "../web/site.js", "text/javascript; charset=utf-8");
asset!(
    recovery_file,
    "../web/recovery-file.mjs",
    "text/javascript; charset=utf-8"
);
asset!(
    encoder,
    "../web/vendor/qrcode.js",
    "text/javascript; charset=utf-8"
);
asset!(
    scanner,
    "../web/vendor/jsQR.js",
    "text/javascript; charset=utf-8"
);

pub fn router() -> Router {
    Router::new()
        .route("/cas", get(document))
        .route("/cas/setup", get(document))
        .route("/cas/inbox", get(document))
        .route("/cas/recovery", get(document))
        .route("/cas/assets/site.css", get(stylesheet))
        .route("/cas/assets/site.js", get(script))
        .route("/cas/assets/recovery.mjs", get(recovery_file))
        .route("/cas/assets/qrcode.js", get(encoder))
        .route("/cas/assets/jsQR.js", get(scanner))
        .route("/cas/assets/lightning-goats.png", get(goats_logo))
}

async fn goats_logo() -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=300"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        include_bytes!("../web/lightning-goats.png").as_slice(),
    )
        .into_response()
}

pub fn appearance_router(
    brand: Option<&str>,
    wallet: Option<&str>,
    landing: Option<&str>,
    service: Option<&str>,
) -> Result<Router, &'static str> {
    let lightning_goats = match brand {
        None | Some("default") => false,
        Some("lightning-goats") => true,
        Some(_) => return Err("invalid CAS_SITE_BRAND"),
    };
    let origin = |value: Option<&str>, message| {
        value
            .map(|value| crate::wallet_browser::https_origin(value).ok_or(message))
            .transpose()
            .map(|url| url.map(|url| url.to_string()))
    };
    let appearance = serde_json::json!({
        "lightning_goats": lightning_goats,
        "wallet_url": origin(wallet, "CAS_BROWSER_WALLET_ORIGIN must be an HTTPS origin")?,
        "landing_url": origin(landing, "CAS_BROWSER_LANDING_ORIGIN must be an HTTPS origin")?,
        "service_url": if landing.is_some() {
            origin(Some(service.ok_or("CAS_ORIGIN is required for a separate landing origin")?),
                "CAS_ORIGIN must be an HTTPS origin")?
        } else { None },
    });
    Ok(Router::new().route(
        "/cas/assets/appearance.json",
        get(move || async move {
            (
                [
                    (header::CACHE_CONTROL, "no-store"),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                ],
                axum::Json(appearance),
            )
        }),
    ))
}

#[derive(Clone)]
pub struct PrivatePilotUi;

async fn document(private_pilot: Option<Extension<PrivatePilotUi>>) -> Response {
    let html = include_str!("../web/site.html");
    if private_pilot.is_some() {
        page(html.replacen("<body>", "<body data-private-pilot>", 1))
    } else {
        page(html)
    }
}

pub async fn payment_document() -> Response {
    page(include_str!("../web/site.html"))
}

pub(crate) async fn member_document() -> Response {
    page(include_str!("../web/site.html"))
}

pub(crate) async fn overlay_document() -> Response {
    page(include_str!("../web/site.html"))
}

pub(crate) async fn organization_document() -> Response {
    page(include_str!("../web/site.html"))
}

fn page(html: impl IntoResponse) -> Response {
    let mut response = Html(html).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' blob:; media-src 'self' blob:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::appearance_router;

    #[test]
    fn browser_appearance_accepts_an_optional_https_wallet_origin() {
        assert!(appearance_router(None, None, None, None).is_ok());
        assert!(
            appearance_router(
                Some("lightning-goats"),
                Some("https://wallet.example.com"),
                Some("https://cashu.example.com"),
                Some("https://example.com"),
            )
            .is_ok()
        );
        assert!(appearance_router(Some("unknown"), None, None, None).is_err());
        assert!(appearance_router(None, None, Some("https://cashu.example.com"), None).is_err());
        for invalid in [
            "http://wallet.example.com",
            "https://user@wallet.example.com",
            "https://wallet.example.com/path",
            "https://wallet.example.com/?next=http://example.com",
            "https://wallet.example.com/#login",
        ] {
            assert!(
                appearance_router(None, Some(invalid), None, None).is_err(),
                "{invalid}"
            );
        }
    }
}
