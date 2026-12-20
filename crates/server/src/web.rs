//! The web app's files, served at every path the API leaves free.
//!
//! The app is a single page: `/claim`, `/invite` and `/` all load
//! `index.html`, and the page reads the rest from the URL fragment, which
//! never reaches the server. Files under `/assets/` carry a hash in their
//! names, so they are cached for good; everything else is checked again on
//! every load, so an update reaches users at their next visit. The service
//! worker (`/sw.js`) is never kept and carries no date, so a browser always
//! compares the worker it runs with the one served, a release rolled back
//! included. An asset with a `.gz` copy beside it goes compressed to
//! browsers that accept it.

use axum::Router;
use axum::http::{HeaderName, HeaderValue, header};
use axum::response::Response;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

use crate::config::Config;

/// The app's routes, or None when `config.web_dir` holds no built app.
pub fn routes<S: Clone + Send + Sync + 'static>(config: &Config) -> Option<Router<S>> {
    let dir = &config.web_dir;
    let index = dir.join("index.html");
    if !index.is_file() {
        tracing::warn!(
            web_dir = %dir.display(),
            "no web app found there (index.html is missing); serving the API only"
        );
        return None;
    }
    let assets = Router::new()
        .nest_service(
            "/assets",
            ServeDir::new(dir.join("assets")).precompressed_gzip(),
        )
        .layer(axum::middleware::map_response(cache_found_assets));
    let worker = Router::new()
        .route_service("/sw.js", ServeFile::new(dir.join("sw.js")))
        .layer(axum::middleware::map_response(never_kept))
        .layer(axum::middleware::map_request(whole));
    let pages = Router::new()
        .fallback_service(ServeDir::new(dir).fallback(ServeFile::new(index)))
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ));
    let mut app = assets.merge(worker).merge(pages);
    for (name, value) in security_headers(config) {
        app = app.layer(SetResponseHeaderLayer::overriding(name, value));
    }
    Some(app)
}

/// Drops a request's "changed since?" questions, so the answer is whole.
async fn whole(mut request: axum::extract::Request) -> axum::extract::Request {
    let headers = request.headers_mut();
    for name in [
        header::IF_MODIFIED_SINCE,
        header::IF_NONE_MATCH,
        header::IF_UNMODIFIED_SINCE,
        header::IF_MATCH,
        header::IF_RANGE,
    ] {
        headers.remove(name);
    }
    request
}

/// The service worker's script is fetched whole every time: a browser
/// holding a dated copy would ask "changed since?", and a server whose file
/// is dated the same second, or earlier (a rollback), would answer no.
async fn never_kept(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.remove(header::LAST_MODIFIED);
    headers.remove(header::ETAG);
    response
}

/// Hashed assets never change, so a found one is kept for good; a missing
/// one is not, so a later deploy that adds it is seen.
async fn cache_found_assets(mut response: Response) -> Response {
    if response.status().is_success() {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
    }
    response
}

/// Headers that keep the page's code to this server's own files: no
/// inline or foreign scripts and no framing. Connections may reach other
/// servers, since the app joins communities hosted anywhere, but only over
/// TLS when the page itself came over TLS. desktop/src/main.js
/// `appHeaders` and the Android app's `AppWebViewClient.HEADERS` send the
/// same headers on the apps' pages; change all three together.
fn security_headers(config: &Config) -> Vec<(HeaderName, HeaderValue)> {
    let connect = if config.web_origin.scheme() == "https" {
        "wss: https:"
    } else {
        "ws: wss: http: https:"
    };
    let policy = format!(
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; \
         connect-src 'self' {connect}; img-src 'self' data: blob:; media-src blob:; style-src 'self'; \
         font-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; \
         form-action 'self'"
    );
    let mut headers = vec![
        (
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ),
        (
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ),
        (
            HeaderName::from_static("permissions-policy"),
            HeaderValue::from_static(
                "publickey-credentials-create=(self), publickey-credentials-get=(self), \
                 microphone=(self), camera=(self), geolocation=()",
            ),
        ),
    ];
    // The origin comes from the server's own settings and was parsed as a
    // URL, so it holds no characters a header refuses.
    if let Ok(value) = HeaderValue::from_str(&policy) {
        headers.push((header::CONTENT_SECURITY_POLICY, value));
    }
    headers
}
