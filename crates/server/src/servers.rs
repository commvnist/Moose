//! This server as other servers and apps see it: its server key, the card
//! that publishes it, the probe apps time their round trips with, and
//! reading other servers' cards.
//!
//! The key is made on the first start and kept in the database, so every
//! process serving the domain signs with the same one. A card read from
//! another server is trusted because it came from that server's own
//! domain over HTTPS, from a public address, with no redirect (record
//! 0002's rules for fetching what another server publishes).

use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use comvoip_core::address::Host;
use comvoip_core::keys::{PublicKey, Purpose, SigningKey};
use comvoip_proto::Message as _;
use comvoip_proto::v1 as pb;
use sqlx::PgPool;
use webauthn_rs::prelude::Url;

use crate::account::Failure;
use crate::config::Config;
use crate::error::ServerError;
use crate::gateway::client_ip;
use crate::{App, community};

/// How long a card read from another server is used before it is read
/// again: as long as its server says it may be cached.
const CARD_KEPT: Duration = Duration::from_secs(3600);
/// A card kept at least this long is read again when a signature fails
/// with its key, in case the key changed.
const CARD_RECHECK: Duration = Duration::from_secs(300);
/// The whole read of a card: connecting, the answer and its body.
const CARD_TIMEOUT: Duration = Duration::from_secs(3);
/// A card's largest size; real ones are under 200 bytes.
const CARD_MAX_BYTES: usize = 16 * 1024;
/// Other servers' cards kept at once; past it the cache starts again.
const CARDS_KEPT: usize = 1024;
/// How long a domain whose card couldn't be read isn't asked again, so
/// requests naming it can't make this server fetch from it each time.
const FAILURE_KEPT: Duration = Duration::from_secs(60);

/// This server's key and card.
pub struct ServerIdentity {
    key: SigningKey,
    /// The signed card, as served.
    card: axum::body::Bytes,
}

impl ServerIdentity {
    /// Reads the server key, making it on the first start, and signs the
    /// card for `config`.
    pub async fn load(pool: &PgPool, config: &Config) -> Result<Self, ServerError> {
        // Processes starting together each offer a key; the first stored
        // is everyone's.
        let offered = SigningKey::generate().to_seed();
        sqlx::query("INSERT INTO server_key (id, seed) VALUES (1, $1) ON CONFLICT (id) DO NOTHING")
            .bind(offered.as_slice())
            .execute(pool)
            .await?;
        let seed: Vec<u8> = sqlx::query_scalar("SELECT seed FROM server_key WHERE id = 1")
            .fetch_one(pool)
            .await?;
        let seed: [u8; 32] = seed
            .try_into()
            .map_err(|_| ServerError::Corrupt("the server key is not 32 bytes".into()))?;
        let key = SigningKey::from_seed(&seed);
        let card = pb::ServerCard {
            domain: config.domain.to_string(),
            server_key: key.public().to_vec(),
            version: 1,
            networks: vec![],
            accepts: Some(pb::ServerAccepts {
                hosting: true,
                replicas: config.replicas,
                calls: config.federated_calls && config.livekit.is_some(),
            }),
        };
        let card = key
            .sign(Purpose::ServerCard, card.encode_to_vec())
            .encode_to_vec()
            .into();
        Ok(Self { key, card })
    }

    pub fn public(&self) -> PublicKey {
        self.key.public()
    }

    /// `body` signed with the server key for `purpose`.
    pub fn sign(&self, purpose: Purpose, body: Vec<u8>) -> pb::Signed {
        self.key.sign(purpose, body)
    }
}

/// `GET /.well-known/comvoip/server`: this server's signed card. Any site
/// may read it.
pub async fn card(State(app): State<Arc<App>>) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/x-protobuf"),
            (header::CACHE_CONTROL, "max-age=3600"),
        ],
        app.server.card.clone(),
    )
        .into_response()
}

/// `GET /v1/probe`: nothing, as fast as possible, for an app timing its
/// round trip here. Nothing of the caller is kept or logged beyond its
/// network's rate limit, held in memory.
pub async fn probe(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    app.probe_limits
        .take(&community::prefix(ip), Instant::now())
        .map_err(Failure::limited)?;
    Ok((
        StatusCode::NO_CONTENT,
        [(header::CACHE_CONTROL, "no-store")],
    )
        .into_response())
}

/// Whether `ip` is an address on the public internet: not loopback,
/// private, link-local, shared (CGNAT), multicast, documentation,
/// benchmarking or reserved, in either IP version, an IPv4 address inside
/// IPv6 judged as IPv4.
pub fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_unspecified()
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || a == 0
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (18..20).contains(&b))
                || a >= 240)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return public_address(IpAddr::V4(v4));
            }
            let s = v6.segments();
            !(v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80 // link-local
                || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
                || (s[0] == 0x0064 && s[1] == 0xff9b) // NAT64, an IPv4 address in disguise
                || s[..6] == [0, 0, 0, 0, 0, 0]) // IPv4-compatible
        }
    }
}

/// Resolves names to their public addresses only, so a fetch can't be
/// aimed at this server's own network, by its name or by a DNS answer
/// that changes between check and connection.
struct PublicOnly;

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| public_address(a.ip()))
                .collect();
            if found.is_empty() {
                return Err(format!("{host} has no public address").into());
            }
            let addrs: reqwest::dns::Addrs = Box::new(found.into_iter());
            Ok(addrs)
        })
    }
}

/// A failure reading another server's card.
#[derive(Debug, thiserror::Error)]
#[error("reading {domain}'s server card: {cause}")]
pub struct PeerError {
    domain: String,
    cause: String,
}

/// Other servers' keys, read from their cards.
pub struct Peers {
    /// For `https://{domain}`, at public addresses only.
    public: reqwest::Client,
    /// For the origins `COMVOIP_PEER_ORIGINS` names, as given.
    listed: reqwest::Client,
    origins: BTreeMap<Host, Url>,
    cards: Mutex<HashMap<Host, (PublicKey, Instant)>>,
    /// Domains whose card read failed, and when.
    failed: Mutex<HashMap<Host, Instant>>,
}

impl Peers {
    pub fn new(origins: BTreeMap<Host, Url>) -> Self {
        let builder = || {
            reqwest::Client::builder()
                .timeout(CARD_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                // A proxy would choose the address itself.
                .no_proxy()
        };
        Self {
            public: builder()
                .https_only(true)
                .dns_resolver(Arc::new(PublicOnly))
                .build()
                .expect("an HTTP client"),
            listed: builder().build().expect("an HTTP client"),
            origins,
            cards: Mutex::new(HashMap::new()),
            failed: Mutex::new(HashMap::new()),
        }
    }

    /// `domain`'s server key, from its card: the one read within the hour,
    /// else read now. With `again`, a card read more than 5 minutes ago is
    /// read again, for a signature that failed with the key it gave. A
    /// domain whose read failed in the last minute fails at once.
    pub async fn key(&self, domain: &Host, again: bool) -> Result<PublicKey, PeerError> {
        if let Some((key, at)) = self.cards.lock().expect("cards lock").get(domain).copied() {
            let age = at.elapsed();
            if age < CARD_KEPT && !(again && age > CARD_RECHECK) {
                return Ok(key);
            }
        }
        let failed_at = self
            .failed
            .lock()
            .expect("failed lock")
            .get(domain)
            .copied();
        if failed_at.is_some_and(|at| at.elapsed() < FAILURE_KEPT) {
            return Err(PeerError {
                domain: domain.to_string(),
                cause: "its last read failed under a minute ago; not read again yet".into(),
            });
        }
        let key = match self.read(domain).await {
            Ok(key) => key,
            Err(cause) => {
                let mut failed = self.failed.lock().expect("failed lock");
                let now = Instant::now();
                if failed.len() >= CARDS_KEPT {
                    failed.retain(|_, at| now.duration_since(*at) < FAILURE_KEPT);
                }
                failed.insert(domain.clone(), now);
                return Err(PeerError {
                    domain: domain.to_string(),
                    cause,
                });
            }
        };
        self.failed.lock().expect("failed lock").remove(domain);
        let mut cards = self.cards.lock().expect("cards lock");
        if cards.len() >= CARDS_KEPT {
            cards.clear();
        }
        cards.insert(domain.clone(), (key, Instant::now()));
        Ok(key)
    }

    /// The client and URL that reach `path` (with its query) at `domain`.
    fn locate(&self, domain: &Host, path: &str) -> (&reqwest::Client, String) {
        match self.origins.get(domain) {
            Some(origin) => (
                &self.listed,
                format!("{}{}", origin.as_str().trim_end_matches('/'), path),
            ),
            None => (&self.public, format!("https://{domain}{path}")),
        }
    }

    /// `GET path` at `domain` with the `ComVOIP-Peer` header `signature`,
    /// under the same fetch rules as cards: HTTPS to a public address (or
    /// the origin `COMVOIP_PEER_ORIGINS` names), no redirects. The whole
    /// call (connecting, the answer and its body) has `timeout`; a body
    /// past `max_bytes` fails it. Answers the status and the body.
    pub async fn get(
        &self,
        domain: &Host,
        path: &str,
        signature: &str,
        timeout: Duration,
        max_bytes: usize,
    ) -> Result<(reqwest::StatusCode, Vec<u8>), String> {
        let (client, url) = self.locate(domain, path);
        let mut response = client
            .get(&url)
            .header(crate::peer::HEADER, signature)
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            if body.len() + chunk.len() > max_bytes {
                return Err(format!("{url} answered more than {max_bytes} bytes"));
            }
            body.extend_from_slice(&chunk);
        }
        Ok((response.status(), body))
    }

    async fn read(&self, domain: &Host) -> Result<PublicKey, String> {
        let path = "/.well-known/comvoip/server";
        let (client, url) = self.locate(domain, path);
        let mut response = client.get(&url).send().await.map_err(|e| e.to_string())?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(format!("{url} answered {}", response.status()));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            if body.len() + chunk.len() > CARD_MAX_BYTES {
                return Err(format!("{url} answered more than {CARD_MAX_BYTES} bytes"));
            }
            body.extend_from_slice(&chunk);
        }
        let signed = pb::Signed::decode(body.as_slice()).map_err(|e| e.to_string())?;
        let card = pb::ServerCard::decode(signed.body.as_slice()).map_err(|e| e.to_string())?;
        let key = PublicKey::from_bytes(&card.server_key).map_err(|e| e.to_string())?;
        key.verify(Purpose::ServerCard, &signed)
            .map_err(|_| "the card isn't signed by the key it gives".to_string())?;
        if Host::parse(&card.domain).ok().as_ref() != Some(domain) {
            return Err(format!("the card names {:?}", card.domain));
        }
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_card_that_couldnt_be_read_isnt_asked_for_again_within_a_minute() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::AsyncWriteExt;
        // A server answering every request with 404, counting them.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let asked = Arc::new(AtomicUsize::new(0));
        let counted = asked.clone();
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                counted.fetch_add(1, Ordering::SeqCst);
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                    )
                    .await;
            }
        });
        let domain = Host::parse("gone.example").unwrap();
        let peers = Peers::new(BTreeMap::from([(domain.clone(), origin)]));
        assert!(peers.key(&domain, false).await.is_err());
        assert!(peers.key(&domain, true).await.is_err());
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn only_public_addresses_are_public() {
        for private in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "0.1.2.3",
            "192.0.0.8",
            "198.18.0.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "192.0.2.1",
            "::1",
            "::",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "::7f00:1",
        ] {
            assert!(!public_address(private.parse().unwrap()), "{private}");
        }
        for public in [
            "1.1.1.1",
            "93.184.215.14",
            "100.128.0.1",
            "172.32.0.1",
            "2606:4700::1111",
            "::ffff:1.1.1.1",
        ] {
            assert!(public_address(public.parse().unwrap()), "{public}");
        }
    }
}
