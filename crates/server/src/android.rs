//! What lets the Android app use this server's passkeys: the file by which a
//! website names the apps that may, and the origin such an app signs in with.
//! Both name the app by the certificate its releases are signed with
//! (`android/release-certificate`), so no other build can.

use axum::http::header;
use axum::response::IntoResponse;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use webauthn_rs::prelude::Url;

const PACKAGE: &str = "io.github.commvnist.moose";
/// The SHA-256 of that certificate.
const CERTIFICATE: [u8; 32] = [
    0x05, 0xE6, 0x6B, 0xDC, 0x8F, 0x62, 0x86, 0x64, 0x7A, 0xD4, 0x01, 0x27, 0x87, 0x7A, 0x80, 0xCB,
    0x1A, 0x45, 0x35, 0xCB, 0xF4, 0x17, 0x4D, 0xC3, 0x03, 0x1B, 0x4B, 0x01, 0x55, 0x5F, 0xC2, 0x0D,
];

/// The origin Android has the app sign for.
pub fn origin() -> Url {
    let hash = URL_SAFE_NO_PAD.encode(CERTIFICATE);
    Url::parse(&format!("android:apk-key-hash:{hash}")).expect("a fixed address")
}

fn fingerprint() -> String {
    CERTIFICATE.map(|b| format!("{b:02X}")).join(":")
}

/// `GET /.well-known/assetlinks.json`, always the same. Android's passkey
/// managers want both permissions named; the app opens no web links for it.
/// A private server's Caddy doesn't let them read it.
pub async fn links() -> impl IntoResponse {
    let app = serde_json::json!([{
        "relation": [
            "delegate_permission/common.handle_all_urls",
            "delegate_permission/common.get_login_creds",
        ],
        "target": {
            "namespace": "android_app",
            "package_name": PACKAGE,
            "sha256_cert_fingerprints": [fingerprint()],
        },
    }]);
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CACHE_CONTROL, "public, max-age=3600"),
    ];
    (headers, app.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_names_the_certificate_releases_are_signed_with() {
        let kept = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../android/release-certificate"
        );
        let kept = std::fs::read_to_string(kept).unwrap();
        assert_eq!(fingerprint(), kept.trim());
        assert_eq!(
            origin().as_str(),
            "android:apk-key-hash:BeZr3I9ihmR61AEnh3qAyxpFNcv0F03DAxtLAVVfwg0"
        );
    }
}
