//! Same-origin, dependency-pinned browser pages.

use axum::{
    Router,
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
}

async fn document() -> Response {
    page(include_str!("../web/site.html"))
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

fn page(html: &'static str) -> Response {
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
