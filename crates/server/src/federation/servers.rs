//! This server as other servers and apps see it: its server key, the card
//! that publishes it, the probe apps time their round trips with, and
//! reading other servers' cards.
//!
//! The key is made on the first start and kept in the database, so every
//! process serving the domain signs with the same one. A card read from
//! another server is trusted because it came from that server's own
//! domain over HTTPS, from a public address, with no redirect (record
//! 0002's rules for fetching what another server publishes).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt as _;
use moose_crypto::keys::{PublicKey, Purpose, SigningKey};
use moose_identity::address::Host;
use moose_identity::member::MEMBER_DOMAIN;
use moose_proto::Message as _;
use moose_proto::v1 as pb;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use webauthn_rs::prelude::Url;

use crate::account::Failure;
use crate::config::Config;
use crate::doors::{Door, Give};
use crate::error::ServerError;
use crate::gateway::client_ip;
use crate::limits::{Episodes, Limiter, Places};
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

/// How long the key of a server not met any more is kept.
const PEER_KEPT_DAYS: i32 = 90;
/// How often the keys of the servers this one deals with are read, and how
/// many at once.
const KEYS_EVERY: Duration = Duration::from_secs(3600);
const KEYS_AT_ONCE: usize = 8;

/// How often the load card is measured and signed again.
pub const LOAD_EVERY: Duration = Duration::from_secs(60);

/// This server's key and card.
pub struct ServerIdentity {
    key: SigningKey,
    /// The signed card, as served.
    card: axum::body::Bytes,
    domain: String,
    /// The signed load card, as served, and the CPU time this process had
    /// used when it was measured.
    load: Mutex<(axum::body::Bytes, CpuSample)>,
}

/// The CPU time this process had used, in nanoseconds, at an instant;
/// `None` where the system doesn't say.
#[derive(Clone, Copy)]
struct CpuSample {
    at: Instant,
    used_ns: Option<u64>,
}

impl CpuSample {
    fn now() -> Self {
        Self {
            at: Instant::now(),
            used_ns: cpu_used_ns(),
        }
    }
}

/// The CPU time every thread of this process has used, in nanoseconds:
/// user and system time from Linux's `/proc/self/stat`; `None` elsewhere.
fn cpu_used_ns() -> Option<u64> {
    // Clock ticks per second (USER_HZ, `getconf CLK_TCK`): 100 on x86-64 and Arm, where the server runs; reading sysconf would need a dependency the server doesn't have.
    const TICKS_PER_SECOND: u64 = 100;
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // The command name, field 2, is in parentheses and may hold spaces or
    // parentheses itself, so fields are counted from after the last ')'.
    // That text starts at field 3, so utime (14) and stime (15) are the
    // 12th and 13th words.
    let mut fields = stat
        .get(stat.rfind(')')? + 1..)?
        .split_whitespace()
        .skip(11);
    let user: u64 = fields.next()?.parse().ok()?;
    let system: u64 = fields.next()?.parse().ok()?;
    Some((user + system) * (1_000_000_000 / TICKS_PER_SECOND))
}

/// The share of `cpus` CPUs, in percent, left unused by a process that
/// used `used_ns` of CPU time over `wall_ns`.
fn cpu_spare_pct(used_ns: u64, wall_ns: u64, cpus: u64) -> u32 {
    let capacity = u128::from(wall_ns) * u128::from(cpus.max(1));
    if capacity == 0 {
        return 100;
    }
    let busy = (u128::from(used_ns) * 100 / capacity).min(100);
    100 - busy as u32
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
        let (seed, made_at): (Vec<u8>, i64) = sqlx::query_as(
            "SELECT seed, extract(epoch FROM created_at)::bigint FROM server_key WHERE id = 1",
        )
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
            networks: crate::network::id_of(config, &key.public())
                .into_iter()
                .collect(),
            accepts: Some(pb::ServerAccepts {
                hosting: true,
                replicas: config.replicas,
                calls: config.federated_calls && config.livekit.is_some(),
                members: config.hub_moves && config.host_for_members,
                community_copies: config.replicas,
                friends_doors: true,
            }),
            key_made_at: made_at.try_into().unwrap_or(0),
        };
        let card = key
            .sign(Purpose::ServerCard, card.encode_to_vec())
            .encode_to_vec()
            .into();
        // Until the first measurement, a second after start, none is spare.
        let unmeasured = pb::LoadCard {
            domain: config.domain.to_string(),
            at: crate::gateway::now_seconds(),
            cpu_spare_pct: 0,
        };
        let unmeasured = key
            .sign(Purpose::LoadCard, unmeasured.encode_to_vec())
            .encode_to_vec()
            .into();
        Ok(Self {
            key,
            card,
            domain: config.domain.to_string(),
            load: Mutex::new((unmeasured, CpuSample::now())),
        })
    }

    /// Measures the CPU this process used since the last measurement and
    /// signs a new load card with it. Where the system doesn't tell this
    /// process's CPU time, the card says none is spare, so apps never
    /// choose this server for a conversation by a load it can't see.
    pub fn measure_load(&self) {
        let now = CpuSample::now();
        let mut load = self.load.lock().expect("load lock");
        let last = load.1;
        let spare = match (now.used_ns, last.used_ns) {
            (Some(used), Some(before)) => {
                let wall = now.at.duration_since(last.at).as_nanos();
                let cpus = std::thread::available_parallelism().map_or(1, |n| n.get() as u64);
                cpu_spare_pct(
                    used.saturating_sub(before),
                    u64::try_from(wall).unwrap_or(u64::MAX),
                    cpus,
                )
            }
            _ => 0,
        };
        let card = pb::LoadCard {
            domain: self.domain.clone(),
            at: crate::gateway::now_seconds(),
            cpu_spare_pct: spare,
        };
        let signed = self.key.sign(Purpose::LoadCard, card.encode_to_vec());
        *load = (signed.encode_to_vec().into(), now);
    }

    pub fn public(&self) -> PublicKey {
        self.key.public()
    }

    /// A secret only this server has, the same in each of its processes,
    /// for the use `label` names.
    pub(crate) fn secret(&self, label: &[u8]) -> [u8; 32] {
        Sha256::digest([label, &self.key.to_seed()].concat()).into()
    }

    /// `body` signed with the server key for `purpose`.
    pub fn sign(&self, purpose: Purpose, body: Vec<u8>) -> pb::Signed {
        self.key.sign(purpose, body)
    }
}

/// `GET /.well-known/moose/server`: this server's signed card. Any site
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

/// `GET /.well-known/moose/load`: this server's signed load card, as
/// measured in the last minute. Any site may read it.
pub async fn load_card(State(app): State<Arc<App>>) -> Response {
    let card = app.server.load.lock().expect("load lock").0.clone();
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/x-protobuf"),
            (header::CACHE_CONTROL, "max-age=60"),
        ],
        card,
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
                || (s[0] & 0xffc0) == 0xfec0 // site-local
                || (s[0] == 0x0064 && s[1] == 0xff9b) // NAT64, an IPv4 address in disguise
                || s[0] == 0x2002 // 6to4, the same
                || (s[0] == 0x2001 && s[1] == 0) // Teredo, the same
                || s[..6] == [0, 0, 0, 0, 0, 0]) // IPv4-compatible
        }
    }
}

/// Resolves names to their public addresses only, so a fetch can't be
/// aimed at this server's own network, by its name or by a DNS answer
/// that changes between check and connection.
pub(crate) struct PublicOnly;

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| public_address(a.ip()))
                .collect();
            if found.is_empty() {
                return Err("it has no public address".into());
            }
            let addrs: reqwest::dns::Addrs = Box::new(found.into_iter());
            Ok(addrs)
        })
    }
}

/// How many of the names people give are looked up at once: each holds one
/// of the threads that all of this server's work off the runtime shares, for
/// as long as the name server takes.
const LOOKED_UP: usize = 8;

/// That a name leads nowhere public is said at a whole one of these after it
/// was asked, so that the time doesn't tell a name in this server's own
/// network from one that nobody has.
const SAID_EACH: Duration = Duration::from_secs(1);

/// Whether a look-up failed because no name server answered, which says
/// nothing about the name. Rust passes on only the C library's words: the
/// first are glibc's, the others musl's.
fn unanswered(e: &std::io::Error) -> bool {
    let said = e.to_string();
    said.contains("Temporary failure") || said.contains("Try again")
}

/// The names people whom this server serves give as their push service's,
/// looked up as they give them.
pub(crate) struct Names {
    /// One look-up a minute for each person, ten at first.
    by_person: Limiter<String>,
    asking: Arc<Places<String>>,
    wait: Duration,
    /// Answers instead of a name server (`Config::push_look_up`).
    answers: Option<crate::config::LookUp>,
    /// By person, the name last found to lead nowhere public: what holds
    /// for it while they have none looked up.
    private: Mutex<HashMap<String, String>>,
}

impl Default for Names {
    fn default() -> Self {
        Self {
            by_person: Limiter::new(1.0 / 60.0, 10.0),
            asking: Places::new(1, LOOKED_UP),
            wait: Duration::from_secs(5),
            answers: None,
            private: Mutex::default(),
        }
    }
}

impl Names {
    pub(crate) fn answered_by(answers: Option<crate::config::LookUp>) -> Self {
        Self {
            answers,
            ..Self::default()
        }
    }

    /// Whether the name `host`, which `person` gave, leads to no public
    /// address, and [`PublicOnly`] never connects to another; no while it
    /// can't be told, as where too many are being looked up. A name that
    /// leads nowhere counts like one in this server's own network, or the
    /// answer would tell which names there are.
    pub(crate) async fn only_private(&self, person: &str, host: &str) -> bool {
        let (name, answers) = (host.to_string(), self.answers);
        self.only_private_by(person, host, async move {
            if let Some(answers) = answers {
                return answers(&name);
            }
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            Ok(found.map(|a| a.ip()).collect())
        })
        .await
    }

    async fn only_private_by(
        &self,
        person: &str,
        host: &str,
        look: impl Future<Output = std::io::Result<Vec<IpAddr>>> + Send + 'static,
    ) -> bool {
        let (person, asked) = (person.to_string(), tokio::time::Instant::now());
        let before = || {
            let private = self.private.lock().expect("names lock");
            private.get(&person).is_some_and(|h| h == host)
        };
        let Some(place) = self.asking.take(person.clone()) else {
            return before();
        };
        if self.by_person.take(&person, Instant::now()).is_err() {
            return before();
        }
        // On its own, so that it keeps its place until it ends, however
        // short a time it is waited for.
        let looked = tokio::spawn(async move {
            let found = look.await;
            drop(place);
            found
        });
        let Ok(looked) = tokio::time::timeout(self.wait, looked).await else {
            return before();
        };
        let nowhere = match looked {
            Ok(Ok(found)) => !found.into_iter().any(public_address),
            Ok(Err(e)) => !unanswered(&e),
            Err(_) => false,
        };
        {
            let mut private = self.private.lock().expect("names lock");
            if nowhere {
                private.insert(person, host.to_string());
            } else {
                private.remove(&person);
            }
        }
        if nowhere {
            let steps = asked.elapsed().as_nanos() / SAID_EACH.as_nanos() + 1;
            let steps = u32::try_from(steps).unwrap_or(u32::MAX);
            tokio::time::sleep_until(asked + SAID_EACH * steps).await;
        }
        nowhere
    }
}

/// A failure reading another server's card.
#[derive(Debug, thiserror::Error)]
#[error("reading its server card: {cause}")]
pub struct PeerError {
    cause: String,
}

/// What another server's card says, as this server uses it.
#[derive(Clone, Debug)]
pub struct Card {
    pub key: PublicKey,
    /// The ids of the networks it joined.
    pub networks: Vec<String>,
}

/// Other servers' keys, read from their cards.
pub struct Peers {
    /// For `https://{domain}`, at public addresses only.
    public: reqwest::Client,
    /// For the origins `MOOSE_PEER_ORIGINS` names, as given.
    listed: reqwest::Client,
    origins: BTreeMap<Host, Url>,
    /// This server's own door, which some of those it signs requests to are
    /// told ([`crate::doors::given`]).
    door: Option<Door>,
    /// Whose server this is, which knows who may be told; none is until it
    /// is set.
    app: OnceLock<Weak<App>>,
    /// The doors of others that gave one.
    ways: Mutex<HashMap<Host, Way>>,
    /// Cards read through doors that requests gave: `None` where that
    /// didn't lead to one.
    behind: Mutex<HashMap<Tried, (Option<Card>, Instant)>>,
    /// The doors being tried for requests now.
    trying: Mutex<HashMap<Tried, Weak<tokio::sync::Mutex<()>>>>,
    cards: Mutex<HashMap<Host, (Card, Instant)>>,
    /// Domains whose card read failed, and when.
    failed: Mutex<HashMap<Host, Instant>>,
    /// The names whose cards are being read for requests now.
    reading: Mutex<HashMap<Host, Weak<tokio::sync::Mutex<()>>>>,
    /// Requests waiting for the card of a server this one has dealings
    /// with ([`Peers::key_known`]), by its name:
    /// who sent one shows only once the card is read, so one that answers
    /// slowly keeps no more than these waiting.
    waiting: Arc<Places<Host>>,
    strangers: Strangers,
    people: People,
}

/// A door a request gave as its sender's, and that sender.
type Tried = (Host, Door);

/// How to reach another server that gave its door.
struct Way {
    door: Door,
    /// Whether it last answered through its door, and not without.
    by_door: bool,
}

/// Others' doors held in memory at once; past it they start again, from
/// those stored.
const WAYS_KEPT: usize = 4096;
/// How long what a door led to is kept: one that led nowhere only as long
/// as the requests that come together, since the other server's Caddy may
/// take a new door a moment after that server gives it.
const BEHIND_KEPT: Duration = Duration::from_secs(60);
const NOTHING_BEHIND_KEPT: Duration = Duration::from_secs(3);

fn behind_serves(card: Option<&Card>, at: Instant) -> bool {
    at.elapsed()
        < match card {
            Some(_) => BEHIND_KEPT,
            None => NOTHING_BEHIND_KEPT,
        }
}

/// Whether `response` is of something other than Moose in the way: a
/// private server's Caddy, asked without the right door, answers 404 with
/// nothing in it, and a server without that door may answer with its app's
/// page.
fn astray(response: &reqwest::Response) -> bool {
    let is = |kind: &str| {
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|v| v.as_bytes().starts_with(kind.as_bytes()))
    };
    let missing = matches!(
        response.status(),
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
    );
    is("text/html") || (missing && !is("application/json"))
}

/// Requests that may wait at once for other servers' cards, where they give
/// way to none of those under way (`requests::MOST`): for the card of one
/// server this one has dealings with; of one network (`community::site`)
/// naming others; and
/// of either kind in all. A wait is at most `CARD_TIMEOUT`, and for a minute
/// after it the name is answered for without reading.
const WAITING_FOR_ONE: usize = 50;
const WAITING_OF_ONE: usize = 100;
const WAITING: usize = 1000;
/// And of one person this server serves, for the server of a call.
const WAITING_OF_PERSON: usize = 5;

/// What people this server serves, who showed who they are, may make it
/// read: apart from strangers, so that none of those holds up their calls.
struct People {
    by_person: Limiter<[u8; 32]>,
    waiting: Arc<Places<[u8; 32]>>,
}

/// What requests that nothing yet shows to be from a server may make this
/// one read: cards of names it never read one from. The wide network keeps
/// one hoster's customer from using up what there is for everyone.
struct Strangers {
    by_site: Limiter<String>,
    by_wide_network: Limiter<String>,
    all: Limiter<()>,
    refused: Episodes<()>,
    /// Their requests waiting for a card, by `community::site`.
    waiting: Arc<Places<String>>,
}

impl Strangers {
    /// Takes one card read for a request from `ip`; else the seconds to wait.
    fn may_have_read(&self, ip: IpAddr, now: Instant) -> Result<(), u64> {
        self.by_site
            .take(&crate::community::site(ip), now)
            .and_then(|()| self.by_wide_network.take(&crate::community::wide(ip), now))
            .and_then(|()| self.all.take(&(), now))
            .inspect_err(|_| {
                if self.refused.first((), now) {
                    tracing::warn!(
                        "a network named more servers unknown here than are looked up for one; more are refused for now"
                    );
                }
            })
    }
}

impl Default for Strangers {
    fn default() -> Self {
        Self {
            // A home is one name at one address, but a hoster may run many
            // at one: thirty, and ten a minute.
            by_site: Limiter::new(10.0 / 60.0, 30.0),
            by_wide_network: Limiter::new(1.0, 200.0),
            // After a restart every home is new: 500 at once.
            all: Limiter::new(5.0, 500.0),
            refused: Episodes::default(),
            waiting: Places::new(WAITING_OF_ONE, WAITING),
        }
    }
}

/// Whether a card read `at` still serves; `again` wants a newer one.
fn serves(at: Instant, again: bool) -> bool {
    let age = at.elapsed();
    age < CARD_KEPT && !(again && age > CARD_RECHECK)
}

/// Why another server's key can't be had for a request.
pub enum NoKey {
    /// The sender had too many names looked up: seconds to wait.
    Limited(u64),
    Unread(PeerError),
}

impl Peers {
    pub fn new(origins: BTreeMap<Host, Url>, door: Option<Door>) -> Self {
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
            door,
            app: OnceLock::new(),
            ways: Mutex::default(),
            behind: Mutex::default(),
            trying: Mutex::default(),
            cards: Mutex::new(HashMap::new()),
            failed: Mutex::new(HashMap::new()),
            reading: Mutex::default(),
            waiting: Places::new(WAITING_FOR_ONE, WAITING),
            strangers: Strangers::default(),
            people: People {
                // One for each unknown server whose call somebody joins.
                by_person: Limiter::new(1.0 / 60.0, 10.0),
                waiting: Places::new(WAITING_OF_PERSON, WAITING),
            },
        }
    }

    /// As [`Peers::key`], for a request from `ip` that says it is from
    /// `domain`, or names it: one that has to wait for a card does so
    /// within what strangers may have waiting, since a card read before
    /// shows no more than that the name had one. A name no card was read
    /// from lately is read within what strangers may have read.
    pub async fn key_for(
        &self,
        domain: &Host,
        again: bool,
        ip: IpAddr,
    ) -> Result<PublicKey, NoKey> {
        let within = |now| self.strangers.may_have_read(ip, now);
        let waits = || self.strangers.waiting.take(crate::community::site(ip));
        self.key_within(domain, again, waits, within).await
    }

    /// As [`Peers::key`], for `person`, whom this server serves and who
    /// showed it, within what one person may have read and waiting.
    pub async fn key_for_person(
        &self,
        domain: &Host,
        again: bool,
        person: &PublicKey,
    ) -> Result<PublicKey, NoKey> {
        let waits = || self.people.waiting.take(*person.as_bytes());
        let within = |now| self.people.by_person.take(person.as_bytes(), now);
        self.key_within(domain, again, waits, within).await
    }

    /// As [`Peers::key`]: where it has to wait for a card, with a place of
    /// `waits`; a name no card was read from lately is read only if
    /// `within` allows it.
    async fn key_within<K: std::hash::Hash + Eq + Clone>(
        &self,
        domain: &Host,
        again: bool,
        waits: impl FnOnce() -> Option<crate::limits::Place<K>>,
        within: impl FnOnce(Instant) -> Result<(), u64>,
    ) -> Result<PublicKey, NoKey> {
        let known = || {
            self.cards.lock().expect("cards lock").contains_key(domain)
                || self.failed_lately(domain)
        };
        if self.answers_at_once(domain, again) {
            return self.key(domain, again).await.map_err(NoKey::Unread);
        }
        let Some(_waits) = waits() else {
            return Err(NoKey::Limited(1));
        };
        // Read once for all who ask meanwhile: a server's first requests
        // often come together.
        let reading = self.reading(domain);
        let _one = reading.lock().await;
        if !known() {
            within(Instant::now()).map_err(NoKey::Limited)?;
        }
        self.key(domain, again).await.map_err(NoKey::Unread)
    }

    /// As [`Peers::key`], for a request that says it is from `domain`, a
    /// server of this one's network or one a space here deals with, or names
    /// it: within the requests that may wait for that server's card, which
    /// is read once for them all.
    pub async fn key_known(&self, domain: &Host, again: bool) -> Result<PublicKey, NoKey> {
        let mut _turn = None;
        if !self.answers_at_once(domain, again) {
            let Some(waits) = self.waiting.take(domain.clone()) else {
                return Err(NoKey::Limited(1));
            };
            _turn = Some((self.reading(domain).lock_owned().await, waits));
        }
        self.key(domain, again).await.map_err(NoKey::Unread)
    }

    /// Whether [`Peers::card`] answers without reading the card.
    fn answers_at_once(&self, domain: &Host, again: bool) -> bool {
        let held = {
            let cards = self.cards.lock().expect("cards lock");
            cards.get(domain).is_some_and(|(_, at)| serves(*at, again))
        };
        held || self.failed_lately(domain)
    }

    /// Held while `domain`'s card is read for a request.
    fn reading(&self, domain: &Host) -> Arc<tokio::sync::Mutex<()>> {
        let mut reading = self.reading.lock().expect("reading lock");
        if let Some(one) = reading.get(domain).and_then(Weak::upgrade) {
            return one;
        }
        reading.retain(|_, one| one.strong_count() > 0);
        let one = Arc::default();
        reading.insert(domain.clone(), Arc::downgrade(&one));
        one
    }

    /// Whether reading `domain`'s card failed in the last minute.
    fn failed_lately(&self, domain: &Host) -> bool {
        let failed = self.failed.lock().expect("failed lock");
        failed
            .get(domain)
            .is_some_and(|at| at.elapsed() < FAILURE_KEPT)
    }

    /// `domain`'s server key, from its card: the one read within the hour,
    /// else read now. With `again`, a card read more than 5 minutes ago is
    /// read again, for a signature that failed with the key it gave. A
    /// domain whose read failed in the last minute fails at once.
    pub async fn key(&self, domain: &Host, again: bool) -> Result<PublicKey, PeerError> {
        Ok(self.card(domain, again).await?.key)
    }

    /// `domain`'s card, read as [`Peers::key`] reads it.
    pub async fn card(&self, domain: &Host, again: bool) -> Result<Card, PeerError> {
        if let Some((card, at)) = self.cards.lock().expect("cards lock").get(domain).cloned()
            && serves(at, again)
        {
            return Ok(card);
        }
        if self.failed_lately(domain) {
            return Err(PeerError {
                cause: "its last read failed under a minute ago; not read again yet".into(),
            });
        }
        let card = match self.read(domain).await {
            Ok(card) => card,
            Err(cause) => {
                let mut failed = self.failed.lock().expect("failed lock");
                let now = Instant::now();
                if failed.len() >= CARDS_KEPT {
                    failed.retain(|_, at| now.duration_since(*at) < FAILURE_KEPT);
                }
                failed.insert(domain.clone(), now);
                return Err(PeerError { cause });
            }
        };
        self.hold(domain, card.clone());
        Ok(card)
    }

    /// Keeps `card`, read from `domain` now, for the requests to come.
    fn hold(&self, domain: &Host, card: Card) {
        self.failed.lock().expect("failed lock").remove(domain);
        let mut cards = self.cards.lock().expect("cards lock");
        // The ones read longest ago go, so names without end don't push out
        // the cards of every server in use.
        if cards.len() >= CARDS_KEPT && !cards.contains_key(domain) {
            let mut read: Vec<Instant> = cards.values().map(|(_, at)| *at).collect();
            let (_, oldest, _) = read.select_nth_unstable(CARDS_KEPT / 8);
            let oldest = *oldest;
            cards.retain(|_, (_, at)| *at > oldest);
        }
        cards.insert(domain.clone(), (card, Instant::now()));
    }

    /// The door `domain` gave, if it gave one.
    pub(crate) fn door_of(&self, domain: &Host) -> Option<Door> {
        let ways = self.ways.lock().expect("ways lock");
        ways.get(domain).map(|way| way.door.clone())
    }

    /// Takes the door stored for `domain`.
    pub(crate) fn know(&self, domain: Host, door: Door) {
        let mut ways = self.ways.lock().expect("ways lock");
        if ways.get(&domain).is_none_or(|way| way.door != door) {
            let by_door = true;
            ways.insert(domain, Way { door, by_door });
        }
    }

    /// The key on `domain`'s card, read through `door`, which a request from
    /// `ip` gives as its own: `None` where that leads to no such card, or
    /// where that network has had enough read.
    pub(crate) async fn behind(&self, domain: &Host, door: &Door, ip: IpAddr) -> Option<PublicKey> {
        let at = (domain.clone(), door.clone());
        let tried = || {
            let behind = self.behind.lock().expect("behind lock");
            let (card, read) = behind.get(&at)?;
            behind_serves(card.as_ref(), *read).then(|| card.as_ref().map(|card| card.key))
        };
        if let Some(key) = tried() {
            return key;
        }
        let _waits = self.strangers.waiting.take(crate::community::site(ip))?;
        // Once for all who come with it meanwhile, and apart from those who
        // give another: a made-up door holds up nobody.
        let trying = {
            let mut trying = self.trying.lock().expect("trying lock");
            match trying.get(&at).and_then(Weak::upgrade) {
                Some(one) => one,
                None => {
                    trying.retain(|_, one| one.strong_count() > 0);
                    let one = Arc::default();
                    trying.insert(at.clone(), Arc::downgrade(&one));
                    one
                }
            }
        };
        let _one = trying.lock().await;
        if let Some(key) = tried() {
            return key;
        }
        self.strangers.may_have_read(ip, Instant::now()).ok()?;
        let (client, url) = self.locate(domain, CARD_PATH, Some(door));
        let card = card_of(client.get(url).send().await, domain).await;
        let card = card
            .inspect_err(
                |e| tracing::debug!(error = %e, "a door a server gave didn't lead to its card"),
            )
            .ok();
        let key = card.as_ref().map(|card| card.key);
        let mut behind = self.behind.lock().expect("behind lock");
        if behind.len() >= CARDS_KEPT {
            behind.retain(|_, (card, at)| behind_serves(card.as_ref(), *at));
            if behind.len() >= CARDS_KEPT {
                behind.clear();
            }
        }
        behind.insert(at, (card, Instant::now()));
        key
    }

    /// Keeps `door` for `domain`, whose key signed the request that gave it,
    /// if its card was read through it. Whether it was.
    pub(crate) fn keep(&self, domain: &Host, door: &Door) -> bool {
        let card = {
            let behind = self.behind.lock().expect("behind lock");
            let at = (domain.clone(), door.clone());
            behind.get(&at).and_then(|(card, _)| card.clone())
        };
        let Some(card) = card else {
            return false;
        };
        {
            let mut ways = self.ways.lock().expect("ways lock");
            if ways.len() >= WAYS_KEPT && !ways.contains_key(domain) {
                ways.clear();
            }
            let way = Way {
                door: door.clone(),
                by_door: true,
            };
            ways.insert(domain.clone(), way);
        }
        self.hold(domain, card);
        true
    }

    /// The cards held of `domains`: whose, the key each gave, and when it
    /// was read.
    fn held(&self, domains: BTreeSet<Host>) -> Vec<(Host, PublicKey, Instant)> {
        let cards = self.cards.lock().expect("cards lock");
        domains
            .into_iter()
            .filter_map(|domain| {
                let (card, at) = cards.get(&domain)?;
                Some((domain, card.key, *at))
            })
            .collect()
    }

    /// The client and URL that reach `path` (with its query) at `domain`,
    /// through `door` if given.
    fn locate(&self, domain: &Host, path: &str, door: Option<&Door>) -> (&reqwest::Client, String) {
        let door = door.map_or(String::new(), |door| format!("/{}", door.as_str()));
        match self.origins.get(domain) {
            Some(origin) => (
                &self.listed,
                format!("{}{door}{path}", origin.as_str().trim_end_matches('/')),
            ),
            None => (&self.public, format!("https://{domain}{door}{path}")),
        }
    }

    /// Sends what `request` makes for `path` at `domain`: the way that
    /// server last answered, through its door or without, and where Moose
    /// didn't answer that, the other way once. Nothing took the first then.
    pub(crate) async fn ask(
        &self,
        domain: &Host,
        path: &str,
        request: impl Fn(&reqwest::Client, String) -> reqwest::RequestBuilder,
    ) -> reqwest::Result<reqwest::Response> {
        let way = {
            let ways = self.ways.lock().expect("ways lock");
            ways.get(domain).map(|way| (way.door.clone(), way.by_door))
        };
        let send = |door: Option<&Door>| {
            let (client, url) = self.locate(domain, path, door);
            request(client, url).send()
        };
        let Some((door, by_door)) = way else {
            return send(None).await;
        };
        let first = send(by_door.then_some(&door)).await?;
        if !astray(&first) {
            return Ok(first);
        }
        let Ok(other) = send((!by_door).then_some(&door)).await else {
            return Ok(first);
        };
        if astray(&other) {
            return Ok(first);
        }
        let mut ways = self.ways.lock().expect("ways lock");
        if let Some(way) = ways.get_mut(domain).filter(|way| way.door == door) {
            way.by_door = !by_door;
        }
        Ok(other)
    }

    /// Set once, as the server starts.
    pub(crate) fn belong_to(&self, app: &Arc<App>) {
        let _ = self.app.set(Arc::downgrade(app));
    }

    pub(crate) fn owner(&self) -> Option<Arc<App>> {
        self.app.get()?.upgrade()
    }

    /// This server's door, if a request going to `domain` now carries it.
    async fn door_for(&self, domain: &Host, give: Give<'_>) -> Option<&Door> {
        let door = self.door.as_ref()?;
        let app = self.owner()?;
        crate::doors::given(&app, domain, give)
            .await
            .then_some(door)
    }

    /// `request` with the `Moose-Peer` header `signature`, and `door`, as
    /// [`Peers::door_for`] gave it for the server it goes to.
    fn signed(
        &self,
        request: reqwest::RequestBuilder,
        signature: &str,
        door: Option<&Door>,
    ) -> reqwest::RequestBuilder {
        let request = request.header(crate::peer::HEADER, signature);
        match door {
            Some(door) => {
                let mut value = header::HeaderValue::from_str(door.as_str()).expect("hex digits");
                value.set_sensitive(true);
                request.header(crate::doors::HEADER, value)
            }
            None => request,
        }
    }

    /// `GET path` at `domain` with the `Moose-Peer` header `signature`, and
    /// this server's door if that server is given it (and the `Moose-Grant` header
    /// `grant`, when given), under the same fetch rules as cards: HTTPS to a
    /// public address (or the origin `MOOSE_PEER_ORIGINS` names), no
    /// redirects. The whole call (connecting, the answer and its body) has `timeout`; a body
    /// past `max_bytes` fails it.
    pub async fn get(
        &self,
        domain: &Host,
        path: &str,
        (signature, give): (&str, Give<'_>),
        grant: Option<&str>,
        timeout: Duration,
        max_bytes: usize,
    ) -> Result<Answer, String> {
        let door = self.door_for(domain, give).await;
        let request = |client: &reqwest::Client, url| {
            let request = self.signed(client.get(url).timeout(timeout), signature, door);
            match grant {
                Some(grant) => request.header(crate::peer::GRANT_HEADER, grant),
                None => request,
            }
        };
        let answer = self.ask(domain, path, request).await;
        let answer = body_within(answer, max_bytes).await?;
        Ok(Answer {
            door: door.is_some(),
            ..answer
        })
    }

    /// As [`Peers::get`], for a file, from byte `from` on: the response once
    /// its head came within `timeout`, its body read by the caller, for at
    /// most `lasting`.
    #[allow(clippy::too_many_arguments)]
    pub async fn get_from(
        &self,
        domain: &Host,
        path: &str,
        (signature, give): (&str, Give<'_>),
        grant: Option<&str>,
        from: u64,
        timeout: Duration,
        lasting: Duration,
    ) -> Result<reqwest::Response, String> {
        let door = self.door_for(domain, give).await;
        let request = |client: &reqwest::Client, url| {
            let mut request = self.signed(client.get(url).timeout(lasting), signature, door);
            if let Some(grant) = grant {
                request = request.header(crate::peer::GRANT_HEADER, grant);
            }
            match from {
                0 => request,
                from => request.header(header::RANGE, format!("bytes={from}-")),
            }
        };
        tokio::time::timeout(timeout, self.ask(domain, path, request))
            .await
            .map_err(|_| format!("it didn't answer within {timeout:?}"))?
            .map_err(said)
    }

    /// `POST path` at `domain` with `body` and the `Moose-Peer` header
    /// `signature`, under the fetch rules of [`Peers::get`] and with its
    /// bounds. Answers the status and the body.
    pub async fn post(
        &self,
        domain: &Host,
        path: &str,
        (signature, give): (&str, Give<'_>),
        body: Vec<u8>,
        timeout: Duration,
        max_bytes: usize,
    ) -> Result<(reqwest::StatusCode, Vec<u8>), String> {
        let body = axum::body::Bytes::from(body);
        let door = self.door_for(domain, give).await;
        let request = |client: &reqwest::Client, url| {
            self.signed(client.post(url), signature, door)
                .header(header::CONTENT_TYPE, "application/x-protobuf")
                .body(body.clone())
                .timeout(timeout)
        };
        let mut response = self.ask(domain, path, request).await.map_err(said)?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(said)? {
            if body.len() + chunk.len() > max_bytes {
                return Err(format!("it answered more than {max_bytes} bytes"));
            }
            body.extend_from_slice(&chunk);
        }
        Ok((response.status(), body))
    }

    /// As [`Peers::post`], for an answer that streams: the response once
    /// its head came within `timeout`, its body read by the caller, for at
    /// most `lasting`.
    pub async fn post_streaming(
        &self,
        domain: &Host,
        path: &str,
        (signature, give): (&str, Give<'_>),
        body: Vec<u8>,
        timeout: Duration,
        lasting: Duration,
    ) -> Result<reqwest::Response, String> {
        let body = axum::body::Bytes::from(body);
        let door = self.door_for(domain, give).await;
        let request = |client: &reqwest::Client, url| {
            self.signed(client.post(url), signature, door)
                .header(header::CONTENT_TYPE, "application/x-protobuf")
                .body(body.clone())
                .timeout(lasting)
        };
        tokio::time::timeout(timeout, self.ask(domain, path, request))
            .await
            .map_err(|_| format!("it didn't answer within {timeout:?}"))?
            .map_err(said)
    }

    /// `GET path` at `domain`, unsigned, under the same fetch rules as
    /// [`Peers::get`]: what a server publishes to anyone.
    pub async fn get_public(
        &self,
        domain: &Host,
        path: &str,
        timeout: Duration,
        max_bytes: usize,
    ) -> Result<Answer, String> {
        let request = |client: &reqwest::Client, url| client.get(url).timeout(timeout);
        let answer = self.ask(domain, path, request).await;
        body_within(answer, max_bytes).await
    }

    /// As [`Peers::get_public`], and through `door` where that server isn't
    /// reached as this one knows it; `None` where something other than Moose
    /// answered. The door isn't kept: only an app here vouches for it.
    pub(crate) async fn get_published(
        &self,
        domain: &Host,
        path: &str,
        door: Option<&Door>,
        timeout: Duration,
        max_bytes: usize,
    ) -> Result<Option<Answer>, String> {
        let request = |client: &reqwest::Client, url| client.get(url).timeout(timeout);
        let mut answer = self.ask(domain, path, request).await;
        if answer.as_ref().is_ok_and(astray)
            && let Some(door) = door
        {
            let (client, url) = self.locate(domain, path, Some(door));
            answer = request(client, url).send().await;
        }
        if answer.as_ref().is_ok_and(astray) {
            return Ok(None);
        }
        body_within(answer, max_bytes).await.map(Some)
    }

    async fn read(&self, domain: &Host) -> Result<Card, String> {
        let answer = self.ask(domain, CARD_PATH, |client, url| client.get(url));
        card_of(answer.await, domain).await
    }
}

/// Where a server publishes its card.
const CARD_PATH: &str = "/.well-known/moose/server";

/// The card in `domain`'s `answer`.
async fn card_of(
    answer: reqwest::Result<reqwest::Response>,
    domain: &Host,
) -> Result<Card, String> {
    let Answer { status, body, .. } = body_within(answer, CARD_MAX_BYTES).await?;
    if status != reqwest::StatusCode::OK {
        return Err(format!("it answered {status}"));
    }
    read_card(&body, domain)
}

/// The card in `body`, if it is `domain`'s, signed by the key it gives.
pub(crate) fn read_card(body: &[u8], domain: &Host) -> Result<Card, String> {
    let signed = pb::Signed::decode(body).map_err(|e| e.to_string())?;
    let card = pb::ServerCard::decode(signed.body.as_slice()).map_err(|e| e.to_string())?;
    let key = PublicKey::from_bytes(&card.server_key).map_err(|e| e.to_string())?;
    key.verify(Purpose::ServerCard, &signed)
        .map_err(|_| "the card isn't signed by the key it gives".to_string())?;
    if Host::parse(&card.domain).ok().as_ref() != Some(domain) {
        return Err("the card names another server".into());
    }
    Ok(Card {
        key,
        networks: card.networks,
    })
}

/// The servers this one deals with: its network's, its members' homes, and
/// those that keep copies of a space here or gave one. Strangers may have it
/// read others' cards, which say nothing of anyone here.
pub(crate) async fn dealt_with(app: &App) -> Result<BTreeSet<Host>, ServerError> {
    let mut hosts = app.spaces.dealt_with().await?;
    app.community.add_homes(&mut hosts).await;
    hosts.extend(app.network.listed(&app.config.domain));
    // Nobody's: the addresses of members who joined with no account.
    hosts.retain(|host| *host != app.config.domain && host.as_str() != MEMBER_DOMAIN);
    Ok(hosts)
}

/// Reads the cards of the servers this one deals with each hour until the
/// server stops, and notes their keys: requests may need none of them, as
/// where a server only gives a copy. Read apart from the cards held for
/// requests, so that many homes push none of those out, and one that
/// doesn't answer here is still asked when it calls.
pub async fn read_keys(app: Arc<App>) {
    let mut tick = tokio::time::interval(KEYS_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let hosts = match dealt_with(&app).await {
            Ok(hosts) => hosts,
            Err(e) => {
                tracing::warn!(error = %e, "which servers this one deals with couldn't be read; retrying in an hour");
                continue;
            }
        };
        futures_util::stream::iter(hosts)
            .for_each_concurrent(KEYS_AT_ONCE, async |domain| {
                let key = match app.peers.read(&domain).await {
                    Ok(card) => card.key,
                    Err(e) => {
                        tracing::debug!(error = %e, server = %domain, "another server's key couldn't be read; retrying in an hour");
                        return;
                    }
                };
                if let Err(e) = note(&app.pool, vec![(domain, key, Instant::now())]).await {
                    tracing::warn!(error = %e, "another server's key couldn't be stored; retrying in an hour");
                }
            })
            .await;
    }
}

/// Notes the keys in the cards held of the servers this one deals with,
/// also of one that wasn't among them when its card was read.
pub async fn note_keys(app: &App) -> Result<(), ServerError> {
    let held = app.peers.held(dealt_with(app).await?);
    note(&app.pool, held).await
}

/// Stores `keys`, read when each says. Another process may have read a card
/// since, whose key then stands. A card noted again comes out within a
/// moment of its first time, and writes nothing.
async fn note(pool: &PgPool, keys: Vec<(Host, PublicKey, Instant)>) -> Result<(), ServerError> {
    if keys.is_empty() {
        return Ok(());
    }
    let mut domains = Vec::new();
    let mut read = Vec::new();
    let mut ages = Vec::new();
    for (domain, key, at) in keys {
        domains.push(domain.to_string());
        read.push(key.as_bytes().to_vec());
        ages.push(at.elapsed().as_secs_f64());
    }
    sqlx::query(
        "INSERT INTO peers (domain, server_key, read_at)
         SELECT domain, key, now() - make_interval(secs => age)
         FROM unnest($1::text[], $2::bytea[], $3::float8[]) AS read (domain, key, age)
         ORDER BY domain
         ON CONFLICT (domain) DO UPDATE SET
             changed_at = CASE WHEN peers.server_key = EXCLUDED.server_key
                               THEN peers.changed_at ELSE EXCLUDED.read_at END,
             server_key = EXCLUDED.server_key, read_at = EXCLUDED.read_at
         WHERE peers.read_at < EXCLUDED.read_at
             AND (peers.server_key <> EXCLUDED.server_key
                  OR peers.read_at < EXCLUDED.read_at - interval '1 second')",
    )
    .bind(domains)
    .bind(read)
    .bind(ages)
    .execute(pool)
    .await?;
    Ok(())
}

/// The servers whose key changed lately, for the owner: in one row, as
/// `moosed status` reads it.
pub const CHANGED_KEYS: &str = "SELECT coalesce(array_agg(domain ORDER BY domain), '{}') FROM peers \
     WHERE changed_at > now() - interval '14 days'";

/// Forgets servers not met for long, but none this one deals with, however
/// long out of reach: one that comes back with another key is told of. None
/// while a space stored here can't be read, since it may name some.
pub async fn expire(app: &App) -> Result<(), ServerError> {
    let mut hosts = dealt_with(app).await?;
    for space in app.spaces.all_stored().await? {
        space.add_homes(&mut hosts).await;
    }
    hosts.retain(|host| *host != app.config.domain && host.as_str() != MEMBER_DOMAIN);
    crate::doors::settle(app, &hosts).await?;
    let kept: Vec<String> = hosts.iter().map(Host::to_string).collect();
    sqlx::query(
        "DELETE FROM peers
         WHERE read_at < now() - make_interval(days => $1) AND domain <> ALL($2)",
    )
    .bind(PEER_KEPT_DAYS)
    .bind(kept)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// The most another server's refusal may take.
const REFUSAL_BYTES: usize = 4096;

/// What another server answered.
pub struct Answer {
    pub status: reqwest::StatusCode,
    /// `Retry-After`, in seconds, if it named one.
    pub retry_after: Option<u64>,
    pub body: Vec<u8>,
    /// Whether the request carried this server's door.
    pub door: bool,
}

/// What went wrong with a request to another server, without the address it
/// was sent to: a private server's has its secret in it, a path may name a
/// person, and where people are at home isn't for the log.
pub(crate) fn said(e: reqwest::Error) -> String {
    e.without_url().to_string()
}

/// What `answer`, to a request to another server, says, failing past
/// `max_bytes` of body.
pub(crate) async fn body_within(
    answer: reqwest::Result<reqwest::Response>,
    max_bytes: usize,
) -> Result<Answer, String> {
    let mut response = answer.map_err(said)?;
    let retry_after = response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|wait| wait.to_str().ok()?.parse().ok());
    // Why it refuses may take more than the small file asked for.
    let max_bytes = if response.status().is_success() {
        max_bytes
    } else {
        max_bytes.max(REFUSAL_BYTES)
    };
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(said)? {
        if body.len() + chunk.len() > max_bytes {
            return Err(format!("it answered more than {max_bytes} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Answer {
        status: response.status(),
        retry_after,
        body,
        door: false,
    })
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
        let peers = Peers::new(BTreeMap::from([(domain.clone(), origin)]), None);
        assert!(peers.key(&domain, false).await.is_err());
        assert!(peers.key(&domain, true).await.is_err());
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn few_requests_wait_for_one_known_server_whose_card_is_read_once_for_them() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let domain = Host::parse("slow.example").unwrap();
        let peers = Peers::new(BTreeMap::from([(domain.clone(), origin)]), None);
        let asks = (0..WAITING_FOR_ONE + 5).map(|_| peers.key_known(&domain, false));
        let answers = futures_util::future::join_all(asks).await;
        let refused = answers
            .iter()
            .filter(|a| matches!(a, Err(NoKey::Limited(_))));
        assert_eq!(refused.count(), 5);
        // One connection, to which nothing was answered.
        listener.accept().await.unwrap();
        let more = tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
        assert!(more.is_err(), "its card was read more than once");
    }

    /// A name costs nothing, and a card read from it once says little: only
    /// the network the requests come from bounds those that wait for it.
    #[tokio::test]
    async fn few_requests_of_one_network_wait_for_names_read_before() {
        // Never answers.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let names: Vec<Host> = (0..4)
            .map(|n| Host::parse(&format!("n{n}.example")).unwrap())
            .collect();
        let peers = Peers::new(
            names.iter().map(|n| (n.clone(), origin.clone())).collect(),
            None,
        );
        let key = SigningKey::generate().public();
        for name in &names[..3] {
            let card = Card {
                key,
                networks: vec![],
            };
            let read = Instant::now().checked_sub(2 * CARD_KEPT).unwrap();
            peers
                .cards
                .lock()
                .unwrap()
                .insert(name.clone(), (card, read));
        }
        let ip: IpAddr = "192.0.2.1".parse().unwrap();
        let asks = (0..WAITING_OF_ONE + 5).map(|n| peers.key_for(&names[n % 3], false, ip));
        let answers = futures_util::future::join_all(asks).await;
        let refused = answers
            .iter()
            .filter(|a| matches!(a, Err(NoKey::Limited(_))));
        assert_eq!(refused.count(), 5);
        // Nor does one person have many wait, whom this server serves.
        let asks = (0..WAITING_OF_PERSON + 2).map(|_| peers.key_for_person(&names[3], false, &key));
        let answers = futures_util::future::join_all(asks).await;
        let refused = answers
            .iter()
            .filter(|a| matches!(a, Err(NoKey::Limited(_))));
        assert_eq!(refused.count(), 2);
    }

    /// A name server that never answers holds a thread for each name asked.
    #[tokio::test]
    async fn few_names_are_looked_up_at_once_until_each_look_up_ends() {
        let names = Names {
            wait: Duration::from_millis(20),
            ..Names::default()
        };
        let private = || async { Ok(vec!["10.0.0.1".parse().unwrap()]) };
        assert!(names.only_private_by("ada", "a.example", private()).await);
        let public = async { Ok(["10.0.0.1", "9.9.9.9"].map(|a| a.parse().unwrap()).to_vec()) };
        assert!(!names.only_private_by("ada", "a.example", public).await);

        // Never answers until told to: no longer waited for, it holds its place.
        let (end, ended) = tokio::sync::oneshot::channel::<()>();
        let hangs = async move {
            let _ = ended.await;
            Ok(vec![])
        };
        assert!(!names.only_private_by("ada", "a.example", hangs).await);
        assert_eq!(names.asking.held(), 1);
        assert!(
            !names.only_private_by("ada", "b.example", private()).await,
            "a second at once"
        );
        assert!(names.only_private_by("bo", "a.example", private()).await);
        for n in 1..LOOKED_UP {
            assert!(
                !names
                    .only_private_by(&format!("p{n}"), "a.example", std::future::pending())
                    .await
            );
        }
        assert!(
            !names.only_private_by("bo", "b.example", private()).await,
            "more than all may"
        );
        end.send(()).unwrap();
        while names.asking.held() == LOOKED_UP {
            tokio::task::yield_now().await;
        }
        assert!(names.only_private_by("bo", "a.example", private()).await);
    }

    #[tokio::test]
    async fn one_person_has_few_names_looked_up() {
        let names = Names::default();
        let private = || async { Ok(vec!["10.0.0.1".parse().unwrap()]) };
        for _ in 0..10 {
            assert!(names.only_private_by("ada", "a.example", private()).await);
        }
        assert!(!names.only_private_by("ada", "b.example", private()).await);
        // What was found of a name holds meanwhile.
        assert!(names.only_private_by("ada", "a.example", private()).await);
        assert!(names.only_private_by("bo", "b.example", private()).await);
    }

    /// Whoever has an account can't tell which names the server's own network
    /// has: neither by the answer nor by how long it takes.
    #[tokio::test(start_paused = true)]
    async fn a_name_in_the_servers_network_is_answered_like_one_that_nobody_has() {
        let failed = |why: &str| Err(std::io::Error::other(why.to_string()));
        let private = || Ok(vec!["10.0.0.1".parse().unwrap()]);
        let none = || failed("failed to lookup address information: Name or service not known");
        for (found, takes) in [(private(), 1), (none(), 40), (none(), 900), (Ok(vec![]), 3)] {
            let (names, asked) = (Names::default(), tokio::time::Instant::now());
            let look = async move {
                tokio::time::sleep(Duration::from_millis(takes)).await;
                found
            };
            assert!(names.only_private_by("ada", "a.example", look).await);
            let took = asked.elapsed();
            assert!(
                took >= SAID_EACH && took < SAID_EACH + Duration::from_millis(5),
                "{took:?}"
            );
        }
        // Where no name server answers, nothing is known of the name.
        let again = "failed to lookup address information: Temporary failure in name resolution";
        let look = async move { failed(again) };
        assert!(
            !Names::default()
                .only_private_by("ada", "a.example", look)
                .await
        );
    }

    /// Whether anything connects to `listener` within 200 ms.
    async fn reached(listener: &tokio::net::TcpListener) -> bool {
        tokio::time::timeout(Duration::from_millis(200), listener.accept())
            .await
            .is_ok()
    }

    /// Anyone can name a server, so the name could lead into this one's own
    /// network.
    #[tokio::test]
    async fn a_server_s_name_is_reached_at_public_addresses_only() {
        let inside = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = inside.local_addr().unwrap().port();
        let domain = Host::parse(&format!("localhost:{port}")).unwrap();
        let peers = Peers::new(BTreeMap::new(), None);
        let asked = peers.get_public(&domain, "/", Duration::from_secs(10), 100);
        assert!(asked.await.is_err());
        assert!(!reached(&inside).await, "the server connected to itself");
    }

    /// What fails is logged by many callers, none of which wants to say who
    /// has an account where.
    #[tokio::test]
    async fn an_error_names_neither_the_server_the_path_nor_the_address_asked() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let origin = Url::parse(&format!("http://{address}")).unwrap();
        let domain = Host::parse("far.example").unwrap();
        let peers = Peers::new(BTreeMap::from([(domain.clone(), origin)]), None);
        // One answer too long, then one cut short, then none.
        let answering = tokio::spawn(async move {
            for body in ["123456", "1"] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: 6\r\nconnection: close\r\n\r\n{body}"
                );
                socket.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        let within = Duration::from_secs(1);
        let mut errors = Vec::new();
        for _ in 0..2 {
            let asked = peers.get_public(&domain, "/v1/x", within, 5).await;
            errors.push(asked.err().unwrap());
        }
        answering.await.unwrap();
        errors.push(peers.key(&domain, false).await.unwrap_err().to_string());
        let posted = peers.post(&domain, "/v1/x", ("", Give::Nothing), Vec::new(), within, 5);
        errors.push(posted.await.unwrap_err());
        let streamed = peers.post_streaming(
            &domain,
            "/v1/x",
            ("", Give::Nothing),
            Vec::new(),
            within,
            within,
        );
        errors.push(streamed.await.unwrap_err());
        for error in errors {
            for told in ["far.example", "/v1/x", &address.port().to_string()] {
                assert!(!error.contains(told), "{error}");
            }
        }
    }

    /// An answer that sends the request on would choose where this server
    /// connects.
    #[tokio::test]
    async fn a_request_is_not_sent_on_to_where_a_server_s_answer_points() {
        use tokio::io::AsyncWriteExt;
        let inside = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to = inside.local_addr().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let answer = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nlocation: http://{to}/\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
            socket.write_all(answer.as_bytes()).await.unwrap();
        });
        let domain = Host::parse("points.example").unwrap();
        let peers = Peers::new(BTreeMap::from([(domain.clone(), origin)]), None);
        let answer = peers
            .get_public(&domain, "/", Duration::from_secs(1), 100)
            .await;
        assert!(!reached(&inside).await, "the server followed the answer");
        assert_eq!(answer.ok().map(|a| a.status.as_u16()), Some(307));
    }

    #[test]
    fn spare_cpu_is_the_share_of_every_cpu_left_unused() {
        let second = 1_000_000_000;
        // Half a second of one CPU's time in a second, on four CPUs.
        assert_eq!(cpu_spare_pct(second / 2, second, 4), 88);
        // Busier than all four: none spare.
        assert_eq!(cpu_spare_pct(5 * second, second, 4), 0);
        assert_eq!(cpu_spare_pct(0, 0, 4), 100);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cpu_time_counts_every_thread_of_the_process() {
        let before = cpu_used_ns().expect("Linux reports CPU time");
        // As long as it takes to be given that much: a busy machine may give
        // a thread a tenth of the time that passes.
        let mine = || {
            let told = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
            let used = told.split_whitespace().next().unwrap();
            used.parse::<u64>().unwrap()
        };
        let work = move || {
            while mine() < 300_000_000 {
                std::hint::black_box(0u64);
            }
        };
        std::thread::spawn(work).join().unwrap();
        let used = cpu_used_ns().unwrap() - before;
        assert!(
            used >= 280_000_000,
            "{used} ns counted for 300 ms of another thread's work"
        );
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
            "2002:7f00:1::1",
            "2002:c0a8:101::1",
            "2001:0:7f00:1::1",
            "fec0::1",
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
