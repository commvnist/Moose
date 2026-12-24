//! The web app's files: served at its pages, with headers that keep the
//! page's code to the server's own files.
//!
//! Set MOOSE_TEST_DATABASE_URL as for the gateway tests.

mod common;

use common::*;

/// A folder holding a stand-in for the built app.
fn built_app() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "moose-web-{}",
        rand_core::RngCore::next_u64(&mut rand_core::OsRng)
    ));
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(
        dir.join("index.html"),
        "<!doctype html><title>the app</title>",
    )
    .unwrap();
    std::fs::write(dir.join("assets/index-abc123.js"), "console.log('app')").unwrap();
    std::fs::write(dir.join("sw.js"), "// the service worker").unwrap();
    std::fs::write(dir.join("assets/index-abc123.js.gz"), b"gzip bytes").unwrap();
    dir
}

async fn get(server: &TestServer, path: &str) -> reqwest::Response {
    reqwest::get(format!("http://{}{path}", server.addr))
        .await
        .unwrap()
}

fn header<'a>(response: &'a reqwest::Response, name: &str) -> &'a str {
    response
        .headers()
        .get(name)
        .map(|v| v.to_str().unwrap())
        .unwrap_or("")
}

#[tokio::test]
async fn the_app_loads_at_its_pages_with_headers_that_keep_its_code_its_own() {
    let dir = built_app();
    let server =
        TestServer::start_configured(fresh_database().await, |c| c.web_dir = dir.clone()).await;

    for page in ["/", "/invite", "/claim"] {
        let response = get(&server, page).await;
        assert_eq!(response.status(), 200, "{page}");
        assert_eq!(header(&response, "cache-control"), "no-cache", "{page}");
        let policy = header(&response, "content-security-policy").to_owned();
        for part in [
            "default-src 'self'",
            "script-src 'self' 'wasm-unsafe-eval';",
            "connect-src 'self' wss: https:;",
            "frame-ancestors 'none'",
            "media-src blob:;",
            "object-src 'none'",
            "base-uri 'none'",
        ] {
            assert!(
                policy.contains(part),
                "{page}: {part:?} missing from {policy:?}"
            );
        }
        assert_eq!(header(&response, "x-content-type-options"), "nosniff");
        assert_eq!(header(&response, "referrer-policy"), "no-referrer");
        assert!(response.text().await.unwrap().contains("the app"), "{page}");
    }

    // The service worker is never kept and carries no date, so a browser
    // never asks whether it changed since a time: it compares it whole.
    let worker = get(&server, "/sw.js").await;
    assert_eq!(worker.status(), 200);
    assert_eq!(header(&worker, "cache-control"), "no-store");
    assert_eq!(header(&worker, "last-modified"), "");
    assert_eq!(header(&worker, "etag"), "");
    assert!(header(&worker, "content-type").contains("javascript"));
    assert!(header(&worker, "content-security-policy").contains("default-src 'self'"));
    let asked = reqwest::Client::new()
        .get(format!("http://{}/sw.js", server.addr))
        .header("if-modified-since", "Fri, 01 Jan 2100 00:00:00 GMT")
        .send()
        .await
        .unwrap();
    assert_eq!(asked.status(), 200);
    assert_eq!(asked.text().await.unwrap(), "// the service worker");

    // Nor is a page: a browser holding a dated one, as 0.6.0 sent them, gets
    // the page served now, also when that is an older release's.
    let dated = reqwest::Client::new()
        .get(format!("http://{}/", server.addr))
        .header("if-modified-since", "Fri, 01 Jan 2100 00:00:00 GMT")
        .send()
        .await
        .unwrap();
    assert_eq!(dated.status(), 200);
    assert_eq!(header(&dated, "last-modified"), "");
    assert!(dated.text().await.unwrap().contains("the app"));

    // Nor a part of one, which a browser could join to another release's.
    let part = reqwest::Client::new()
        .get(format!("http://{}/", server.addr))
        .header("range", "bytes=10-")
        .send()
        .await
        .unwrap();
    assert_eq!(part.status(), 200);
    assert!(part.text().await.unwrap().starts_with("<!doctype html>"));

    let asset = get(&server, "/assets/index-abc123.js").await;
    assert_eq!(asset.status(), 200);
    // For a cache in between, also where this one went out plain.
    assert_eq!(header(&asset, "vary"), "accept-encoding");
    assert_eq!(header(&asset, "content-encoding"), "");
    assert_eq!(
        header(&asset, "cache-control"),
        "public, max-age=31536000, immutable"
    );
    assert!(header(&asset, "content-type").contains("javascript"));

    let compressed = reqwest::Client::new()
        .get(format!("http://{}/assets/index-abc123.js", server.addr))
        .header("accept-encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(header(&compressed, "content-encoding"), "gzip");
    assert!(header(&compressed, "content-type").contains("javascript"));
    assert_eq!(compressed.bytes().await.unwrap().as_ref(), b"gzip bytes");

    // As browsers ask over TLS: the smallest there is, also where a build
    // made only the other.
    std::fs::write(dir.join("assets/late-def456.js"), "late").unwrap();
    std::fs::write(dir.join("assets/late-def456.js.br"), b"brotli bytes").unwrap();
    std::fs::write(dir.join("assets/late-def456.js.gz"), b"more gzip bytes").unwrap();
    for (name, encoding, bytes) in [
        ("late-def456.js", "br", &b"brotli bytes"[..]),
        ("index-abc123.js", "gzip", b"gzip bytes"),
    ] {
        let answer = reqwest::Client::new()
            .get(format!("http://{}/assets/{name}", server.addr))
            .header("accept-encoding", "gzip, deflate, br, zstd")
            .send()
            .await
            .unwrap();
        assert_eq!(header(&answer, "content-encoding"), encoding);
        assert_eq!(header(&answer, "vary"), "accept-encoding");
        assert!(header(&answer, "content-type").contains("javascript"));
        assert!(header(&answer, "cache-control").contains("immutable"));
        assert_eq!(answer.bytes().await.unwrap().as_ref(), bytes);
    }

    // A copy asked for by its own name is a file as any, sent as
    // scripts/web-files.sh says.
    for (name, kind, bytes) in [
        (
            "late-def456.js.br",
            "application/octet-stream",
            &b"brotli bytes"[..],
        ),
        ("late-def456.js.gz", "application/gzip", b"more gzip bytes"),
    ] {
        let copy = get(&server, &format!("/assets/{name}")).await;
        assert_eq!(copy.status(), 200);
        assert_eq!(header(&copy, "content-type"), kind);
        assert_eq!(header(&copy, "content-encoding"), "");
        assert_eq!(copy.bytes().await.unwrap().as_ref(), bytes);
    }

    // A missing asset is missing, not the page: a stale page asking for an
    // old file fails visibly instead of running HTML as a script.
    let missing = get(&server, "/assets/index-old.js").await;
    assert_eq!(missing.status(), 404);
    // ...and not remembered as missing for a year.
    assert!(!header(&missing, "cache-control").contains("immutable"));
    // The API keeps its own answers.
    assert_eq!(get(&server, "/healthz").await.status(), 200);
    let api = reqwest::Client::new()
        .post(format!("http://{}/v1/invite", server.addr))
        .json(&serde_json::json!({ "invite_code": "x" }))
        .send()
        .await
        .unwrap();
    assert!(header(&api, "content-type").contains("json"));
    // An API path the server doesn't know is a JSON 404, not the page.
    let unknown = get(&server, "/v1/no-such-thing").await;
    assert_eq!(unknown.status(), 404);
    assert!(header(&unknown, "content-type").contains("json"));

    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn without_a_built_app_only_the_api_is_served() {
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.web_dir = std::env::temp_dir().join("moose-web-absent")
    })
    .await;
    assert_eq!(get(&server, "/").await.status(), 404);
    assert_eq!(get(&server, "/healthz").await.status(), 200);
}
