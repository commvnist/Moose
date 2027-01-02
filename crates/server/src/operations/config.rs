//! Settings, read once from the environment at start.

use std::fmt;
use std::net::SocketAddr;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_crypto::keys::PublicKey;
use moose_identity::address::Host;
use sha2::{Digest, Sha256};
use webauthn_rs::prelude::Url;

/// The most files a release may be allowed.
pub(crate) const MOST_RELEASE_FILES: u32 = 1000;
/// The longest endpoint taken for a push or a notice.
const MAX_ENDPOINT: usize = 2048;
const INVITE_SCHEME: &str = "moose-network:";

/// How long a friend's or device's answer waits at least (`helpers::evened`).
/// A test that asks thousands of times shortens it in the configuration.
pub(crate) const HELPER_STEP: std::time::Duration = std::time::Duration::from_millis(100);

/// The addresses of a name.
pub type LookUp = fn(&str) -> std::io::Result<Vec<std::net::IpAddr>>;

/// A door: 32 characters of `0-9a-f`. Never logged.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Door(String);

impl Door {
    pub fn parse(text: &str) -> Option<Self> {
        let fits = text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        fits.then(|| Self(text.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// What is stored of this server's own.
    pub(crate) fn hash(&self) -> Vec<u8> {
        Sha256::digest(self.0.as_bytes()).to_vec()
    }
}

impl fmt::Debug for Door {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Door(..)")
    }
}

/// A network's invite: its id, the key of the server keeping its list,
/// and that server's domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub id: PublicKey,
    pub keeper: Host,
}

impl Invite {
    /// Reads `moose-network:{id}#{keeper}`, the id a 32-byte key in
    /// base64url without padding; `None` for anything else.
    pub fn parse(text: &str) -> Option<Invite> {
        let (id, keeper) = text.trim().strip_prefix(INVITE_SCHEME)?.split_once('#')?;
        let id = PublicKey::from_bytes(&B64.decode(id).ok()?).ok()?;
        Some(Invite {
            id,
            keeper: Host::parse(keeper).ok()?,
        })
    }
}

impl fmt::Display for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{INVITE_SCHEME}{}#{}",
            B64.encode(self.id.as_bytes()),
            self.keeper
        )
    }
}

/// `said` as an address this server may send to: over HTTPS to a host given by
/// name, for a client that resolves names by [`crate::public_only::PublicOnly`].
pub(crate) fn https_by_name(said: &str) -> Option<reqwest::Url> {
    address(said, false)
}

/// `said` as an address pushes or notices may go to; `any_endpoint` allows
/// HTTP and IP addresses for tests.
pub(crate) fn address(said: &str, any_endpoint: bool) -> Option<reqwest::Url> {
    if said.len() > MAX_ENDPOINT {
        return None;
    }
    let url = reqwest::Url::parse(said).ok()?;
    let scheme_ok = url.scheme() == "https" || (any_endpoint && url.scheme() == "http");
    // A host given as an IP address is connected to without the resolver
    // that keeps pushes to public addresses: only names are taken.
    let named = url.host_str().is_some_and(|h| {
        h.trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_err()
    });
    let right = scheme_ok
        && url.host_str().is_some()
        && (named || any_endpoint)
        && url.username().is_empty()
        && url.password().is_none();
    right.then_some(url)
}

#[derive(Clone, Debug)]
pub struct Config {
    /// The domain clients address this server by, e.g. `chat.example.org`.
    pub domain: Host,
    pub database_url: String,
    pub listen: SocketAddr,
    /// When true, the client address is the last `X-Forwarded-For` entry,
    /// as the reverse proxy in front of the server appends it.
    pub behind_proxy: bool,
    /// How long a connection may send nothing before it is closed. Not read
    /// from the environment: clients are built around 120 seconds.
    pub idle_timeout: std::time::Duration,
    /// How long an answer to a device or friend that isn't signed in takes at
    /// least (`helpers::evened`). Not read from the environment: a test that
    /// asks thousands of times shortens it.
    pub helper_step: std::time::Duration,
    /// How long a device may take to answer a ping before what it was sent
    /// counts as missed, and to come back after its connection ended
    /// (missed.rs). Not read from the environment.
    pub answer_within: std::time::Duration,
    /// How long a frame may take to send, beyond the time its size needs on
    /// the slowest link, before the connection is closed. Not read from the
    /// environment.
    pub large_reply_timeout: std::time::Duration,
    /// The slowest link a frame is given time for, in bytes a second
    /// (1 Mbit/s): its bound grows by its size at this rate.
    pub slowest_link_bytes_per_second: u64,
    /// The size of every part of a commit sent in parts but the last,
    /// which may be smaller (`COMMIT_PART_BYTES`, 8 MiB). Not read from
    /// the environment: clients split at that size.
    pub commit_part_bytes: usize,
    /// How text channels are given MLS groups: one per set of readers
    /// (`MOOSE_GROUP_MODE=shared`, the default), or one each
    /// (`per-channel`, the way back if sharing must be turned off).
    pub group_mode: moose_log::encryption::GroupMode,
    /// Where the web app runs; passkeys are bound to its host. Defaults to
    /// `https://{domain}`.
    pub web_origin: Url,
    /// The built web app, served at every path the API doesn't use.
    /// Defaults to `/usr/share/moose/web`, where the image puts it; a
    /// missing folder serves no app.
    pub web_dir: std::path::PathBuf,
    /// Valkey, through which several processes serve one community
    /// (`redis://host:6379`). Unset, one process serves it alone.
    pub valkey_url: Option<String>,
    /// The call service. Unset, calls are unavailable and text works.
    pub livekit: Option<LiveKitConfig>,
    /// The secret first part of this server's addresses' path
    /// (`MOOSE_DOOR`), which leads here whether private mode is on or not.
    pub door: Option<Door>,
    /// The one before the last change (`MOOSE_DOOR_BEFORE`), which Caddy
    /// lets in until the owner ends it.
    pub door_before: Option<Door>,
    /// Whether nobody gets in without the door (`MOOSE_PRIVATE`), so that
    /// links carry it. Caddy sees to it that nobody does.
    pub private: bool,
    /// Whether calls may run on another server's call service, and this
    /// one's on others' behalf (`MOOSE_FEDERATED_CALLS`, default on):
    /// off, every call of this server's spaces uses its own LiveKit, and
    /// no other server's ticket is redeemed here.
    pub federated_calls: bool,
    /// Whether conversations may move between this server and others
    /// (`MOOSE_HUB_MOVES`, default on): off, no other server's request
    /// is answered, no conversation moves here, and none hosted here
    /// moves away.
    pub hub_moves: bool,
    /// Whether bots may be added or widened (`AddBot`, `EditBot`) and
    /// webhooks made, renewed (`CreateWebhook`, `RotateWebhook`) and posted
    /// to. Off until apps in use replay these entries; removing a bot or
    /// webhook is always taken.
    pub bots: bool,
    /// Whether this server keeps copies of conversations hosted elsewhere
    /// for its home accounts among their members, and serves its own
    /// conversations' copies to their members' homes (`MOOSE_REPLICAS`,
    /// default on); its card then says it keeps copies of communities for
    /// its network too. Off, it keeps none, and answers other servers only
    /// as `hub_moves` allows.
    pub replicas: bool,
    /// Whether a conversation may move here when none of its members has
    /// an account here but every one is a member of this server's
    /// community (`MOOSE_HOST_FOR_MEMBERS`, default off), so members who
    /// share it can talk through it when it is nearest them all. It costs
    /// this server's bandwidth and storage for people it isn't home to.
    /// Needs `hub_moves`.
    pub host_for_members: bool,
    /// Whether anyone may make an account here without an invite
    /// (`MOOSE_OPEN_SIGNUP`, default off), once the server's owner has
    /// claimed it. Such an account joins no community: joining one still
    /// takes its invite. Sign-ups are limited to 3 an hour per network.
    pub open_signup: bool,
    /// Whether a ban extends to the network the banned member last
    /// connected from (`MOOSE_NETWORK_BANS`, default off): on, the
    /// server keeps each member's network prefix for 30 days, and joins
    /// from a banned network need an invite made after the ban. Off, it
    /// keeps no member's address and deletes those it kept at start.
    pub network_bans: bool,
    /// Whether this server makes accounts, and takes home moves, for the
    /// communities whose hub it is besides its own, by their invites and
    /// their members, as it does for its own community
    /// (`MOOSE_ACCOUNTS_FOR_HOSTED`, default on). A community becomes
    /// hosted here only by a move to the copy this server keeps of it for
    /// its network; its founding server admits no one by it after that.
    pub accounts_for_hosted: bool,
    /// Whether this server passes its home accounts' requests for
    /// conversations it keeps replicas of on to their hubs, and takes
    /// requests other servers relay for their own accounts in the
    /// conversations it hosts (`MOOSE_RELAY`, default on). Off, devices
    /// reach those hubs directly. Relaying for its own accounts needs
    /// `replicas`.
    pub relay: bool,
    /// Whether a member may fail a conversation over to its replica here
    /// once its hub has been out of reach from here for `failover_after`
    /// (`MOOSE_FAILOVER`, default on). Off, such moves are refused here,
    /// and moves made by hand still go through the old hub. Needs
    /// `replicas` and `hub_moves`.
    pub failover: bool,
    /// How long a replica's hub must have been out of reach from here
    /// before a failover to it is taken (15 minutes). Not read from the
    /// environment.
    pub failover_after: std::time::Duration,
    /// The server network this server is in, if any: the one it keeps the
    /// list of (`MOOSE_NETWORK_SERVERS`, the other servers' domains,
    /// comma-separated), or the one it joined by the invite pasted into
    /// `MOOSE_NETWORK`. Servers in one network keep copies of each
    /// other's conversations whose logs name them (network.rs).
    pub network: Option<NetworkConfig>,
    /// How often a server in a network asks its peers which conversations
    /// to copy (30 seconds). Not read from the environment.
    pub network_every: std::time::Duration,
    /// How often what each replica holds is counted again, so files and
    /// messages expired since don't count against its bounds, and whether
    /// it is still kept here is asked again: this server, or its hub, may
    /// have left the network (an hour). Not read from the environment.
    pub recount_every: std::time::Duration,
    /// For tests and development only: where to reach named servers
    /// (`MOOSE_PEER_ORIGINS`, as `domain=http://127.0.0.1:8092,...`),
    /// instead of `https://{domain}` at a public address. Empty in any
    /// deployment.
    pub peer_origins: std::collections::BTreeMap<Host, Url>,
    /// Whether push subscriptions may name any endpoint, `http` and
    /// private addresses included. Not read from the environment: only
    /// tests, whose stand-in push service listens on 127.0.0.1, set it.
    pub push_any_endpoint: bool,
    /// What looking up the name of a push service someone gives answers,
    /// instead of asking a name server. Not read from the environment: only
    /// tests set it. Where a push goes is looked up as ever.
    pub push_look_up: Option<LookUp>,
    /// Where attachments' sealed bytes are kept. Defaults to
    /// `/var/lib/moose/media`, where the image makes it.
    pub media_dir: std::path::PathBuf,
    /// The file in which the machine notes for the owner how it is doing
    /// (`MOOSE_HOST_STATE`, host.rs). Unset, there is none.
    pub host_state: Option<std::path::PathBuf>,
    /// The folder with the two files in which the owner's buttons are handed to
    /// the machine (`MOOSE_HOST_ASKED`, asks.rs). Unset, there are none.
    pub host_asked: Option<std::path::PathBuf>,
    /// Who else hears that something is wrong with the server
    /// (`MOOSE_NOTICE_URL`, trouble.rs): only who runs the machine sets it.
    pub notice_url: Option<reqwest::Url>,
    /// The largest file, in megabytes of 1,000,000 bytes, before sealing
    /// (`MOOSE_MAX_FILE_MB`, default 100).
    pub max_file_mb: u64,
    /// The largest file in a library, in megabytes
    /// (`MOOSE_MAX_LIBRARY_FILE_MB`, default 2000). Half of `media_max_gb`
    /// holds no larger one, whatever is set.
    pub max_library_file_mb: u64,
    /// How many files one release may have
    /// (`MOOSE_MAX_RELEASE_FILES`, default 100, at most 1000).
    pub max_release_files: u32,
    /// All files together, in gigabytes of 10^9 bytes, sealed
    /// (`MOOSE_MEDIA_MAX_GB`, default 20; the installer sets it from the
    /// disk's free space).
    pub media_max_gb: u64,
    /// The most one conversation moved here from another server may
    /// store, in bytes: its log, commits, messages and files together. A
    /// tenth of `media_max_gb`, not a setting of its own.
    pub move_max_bytes: u64,
    /// How long a complete copy of a conversation moving here waits for
    /// the move naming it, and its old hub may stay unreachable, before
    /// it is given up (10 minutes). Not read from the environment.
    pub move_wait: std::time::Duration,
    /// How long after this server last told a conversation's old hub that
    /// its copy is complete a move naming the copy may still be stored
    /// there (2 minutes): the old hub's ask is bounded by 30 seconds, and
    /// it stores the move once the writes under way when it asked finish.
    /// Not read from the environment.
    pub move_answer_window: std::time::Duration,
    /// How long a server a file is copied from may send nothing of it before
    /// it is given up (a minute): one that keeps sending is waited for,
    /// however long it takes. Not read from the environment.
    pub copy_file_idle: std::time::Duration,
    /// How long a file being copied may hold its places at a time (10
    /// minutes): one still coming then gives them back, and goes on once it
    /// has them again. Not read from the environment.
    pub copy_file_turn: std::time::Duration,
}

/// The network a server is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetworkConfig {
    /// This server keeps the network's list, naming these servers besides
    /// itself; the network's id is this server's key.
    Keep(std::collections::BTreeSet<Host>),
    /// This server joined the network `id`, whose list `keeper` keeps.
    Join(Invite),
}

/// Where LiveKit is and the key the server signs its tokens with.
#[derive(Clone)]
pub struct LiveKitConfig {
    /// The address apps connect to, e.g. `wss://chat.example.org/livekit`.
    pub public_url: String,
    /// The address this server reaches LiveKit's room service at, e.g.
    /// `http://livekit:7880`.
    pub api_url: String,
    pub api_key: String,
    pub api_secret: String,
}

impl std::fmt::Debug for LiveKitConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveKitConfig")
            .field("public_url", &self.public_url)
            .field("api_url", &self.api_url)
            .field("api_key", &self.api_key)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0} is not set; set it to {1}")]
    Missing(&'static str, &'static str),
    #[error("{0} is invalid: {1}")]
    Invalid(&'static str, String),
    #[error("{0} must be from {1} to {2}")]
    OutOfRange(&'static str, u32, u32),
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Reads settings through `lookup`, so tests need no process environment.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let domain = lookup("MOOSE_DOMAIN").ok_or(ConfigError::Missing(
            "MOOSE_DOMAIN",
            "the domain users reach this server at",
        ))?;
        let domain = Host::parse(&domain)
            .map_err(|e| ConfigError::Invalid("MOOSE_DOMAIN", e.to_string()))?;
        let database_url = lookup("MOOSE_DATABASE_URL").ok_or(ConfigError::Missing(
            "MOOSE_DATABASE_URL",
            "a postgres:// connection URL",
        ))?;
        let listen = lookup("MOOSE_LISTEN")
            .unwrap_or_else(|| "0.0.0.0:8080".into())
            .parse()
            .map_err(|e: std::net::AddrParseError| {
                ConfigError::Invalid("MOOSE_LISTEN", e.to_string())
            })?;
        let behind_proxy = switch(&lookup, "MOOSE_BEHIND_PROXY", false)?;
        let web_origin = match lookup("MOOSE_WEB_ORIGIN") {
            Some(origin) => Url::parse(&origin)
                .map_err(|e| ConfigError::Invalid("MOOSE_WEB_ORIGIN", e.to_string()))?,
            None => Url::parse(&format!("https://{domain}"))
                .map_err(|e| ConfigError::Invalid("MOOSE_DOMAIN", e.to_string()))?,
        };
        if web_origin.host_str().is_none() {
            return Err(ConfigError::Invalid(
                "MOOSE_WEB_ORIGIN",
                "it names no host".into(),
            ));
        }
        let web_dir = lookup("MOOSE_WEB_DIR")
            .unwrap_or_else(|| "/usr/share/moose/web".into())
            .into();
        let valkey_url = lookup("MOOSE_VALKEY_URL").filter(|url| !url.is_empty());
        let livekit = livekit(&lookup)?;
        let (door, door_before, private) = private_mode(&lookup)?;
        let federated_calls = switch(&lookup, "MOOSE_FEDERATED_CALLS", true)?;
        let hub_moves = switch(&lookup, "MOOSE_HUB_MOVES", true)?;
        let replicas = switch(&lookup, "MOOSE_REPLICAS", true)?;
        let host_for_members = switch(&lookup, "MOOSE_HOST_FOR_MEMBERS", false)?;
        let open_signup = switch(&lookup, "MOOSE_OPEN_SIGNUP", false)?;
        let network_bans = switch(&lookup, "MOOSE_NETWORK_BANS", false)?;
        let accounts_for_hosted = switch(&lookup, "MOOSE_ACCOUNTS_FOR_HOSTED", true)?;
        let relay = switch(&lookup, "MOOSE_RELAY", true)?;
        let failover = switch(&lookup, "MOOSE_FAILOVER", true)?;
        let bots = switch(&lookup, "MOOSE_BOTS", false)?;
        let peer_origins = peer_origins(&lookup)?;
        let network = network(&lookup, &domain)?;
        let media_dir = lookup("MOOSE_MEDIA_DIR")
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "/var/lib/moose/media".into())
            .into();
        let host_state = lookup("MOOSE_HOST_STATE")
            .filter(|f| !f.is_empty())
            .map(Into::into);
        let host_asked = lookup("MOOSE_HOST_ASKED")
            .filter(|f| !f.is_empty())
            .map(Into::into);
        let notice_url = lookup("MOOSE_NOTICE_URL")
            .filter(|url| !url.is_empty())
            .map(|url| {
                https_by_name(&url).ok_or_else(|| {
                    // Not shown: who knows the address may read what is sent there.
                    let why = "it takes an https:// address with a name in it, not an IP address";
                    ConfigError::Invalid("MOOSE_NOTICE_URL", why.into())
                })
            })
            .transpose()?;
        let max_file_mb = positive(&lookup, "MOOSE_MAX_FILE_MB", 100)?;
        let media_max_gb = positive(&lookup, "MOOSE_MEDIA_MAX_GB", 20)?;
        let max_library_file_mb = positive(&lookup, "MOOSE_MAX_LIBRARY_FILE_MB", 2000)?;
        let max_release_files = match lookup("MOOSE_MAX_RELEASE_FILES").filter(|v| !v.is_empty()) {
            None => 100,
            Some(v) => v
                .trim()
                .parse()
                .ok()
                .filter(|n| (1..=MOST_RELEASE_FILES).contains(n))
                .ok_or(ConfigError::OutOfRange(
                    "MOOSE_MAX_RELEASE_FILES",
                    1,
                    MOST_RELEASE_FILES,
                ))?,
        };
        let group_mode = match lookup("MOOSE_GROUP_MODE").as_deref() {
            None | Some("") | Some("shared") => moose_log::encryption::GroupMode::Shared,
            Some("per-channel") => moose_log::encryption::GroupMode::PerChannel,
            Some(other) => {
                return Err(ConfigError::Invalid(
                    "MOOSE_GROUP_MODE",
                    format!("{other:?} is not shared or per-channel"),
                ));
            }
        };
        Ok(Config {
            media_dir,
            host_state,
            host_asked,
            notice_url,
            max_file_mb,
            max_library_file_mb,
            max_release_files,
            media_max_gb,
            move_max_bytes: media_max_gb.saturating_mul(100_000_000),
            move_wait: std::time::Duration::from_secs(600),
            move_answer_window: std::time::Duration::from_secs(120),
            copy_file_idle: std::time::Duration::from_secs(60),
            copy_file_turn: std::time::Duration::from_secs(600),
            livekit,
            door,
            door_before,
            private,
            federated_calls,
            hub_moves,
            replicas,
            host_for_members,
            open_signup,
            network_bans,
            accounts_for_hosted,
            relay,
            failover,
            bots,
            failover_after: std::time::Duration::from_secs(
                moose_log::community::FAILOVER_AFTER_SECONDS,
            ),
            network,
            network_every: std::time::Duration::from_secs(30),
            recount_every: std::time::Duration::from_secs(3600),
            peer_origins,
            push_any_endpoint: false,
            push_look_up: None,
            valkey_url,
            web_origin,
            web_dir,
            domain,
            database_url,
            listen,
            behind_proxy,
            idle_timeout: std::time::Duration::from_secs(120),
            helper_step: HELPER_STEP,
            answer_within: std::time::Duration::from_secs(15),
            large_reply_timeout: std::time::Duration::from_secs(30),
            slowest_link_bytes_per_second: 131_072,
            commit_part_bytes: moose_proto::COMMIT_PART_BYTES,
            group_mode,
        })
    }

    /// `address`, one of this server's own, as whoever is to reach it has to
    /// ask for it: through the door in private mode.
    pub fn reached(&self, address: &str) -> String {
        let Some(door) = self.door.as_ref().filter(|_| self.private) else {
            return address.to_owned();
        };
        self.through(door, address)
    }

    /// `address`, one of this server's own, through `door`.
    pub(crate) fn through(&self, door: &Door, address: &str) -> String {
        let start = address.find("://").map_or(0, |at| at + 3);
        let end = address[start..]
            .find('/')
            .map_or(address.len(), |at| start + at);
        // As the domain names its own port: 443 where neither says one. At
        // another, Caddy isn't what answers.
        let place = |at: &str| {
            let (host, port) = at.split_once(':').unwrap_or((at, "443"));
            (host.to_ascii_lowercase(), port.to_owned())
        };
        if place(&address[start..end]) != place(self.domain.as_str()) {
            return address.to_owned();
        }
        format!("{}/{}{}", &address[..end], door.as_str(), &address[end..])
    }
}

/// The door and whether private mode is on, as Caddy takes them: anything
/// else is refused, without saying what was set, since the installer shows
/// and logs it.
fn private_mode(
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<(Option<Door>, Option<Door>, bool), ConfigError> {
    let door = |name| match lookup(name).map(|value| Door::parse(&value)) {
        None => Ok(None),
        Some(Some(door)) => Ok(Some(door)),
        Some(None) => Err(ConfigError::Invalid(
            name,
            "it is not 32 characters of 0-9 and a-f".into(),
        )),
    };
    let now = door("MOOSE_DOOR")?;
    let before = door("MOOSE_DOOR_BEFORE")?;
    let private = match lookup("MOOSE_PRIVATE").as_deref() {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => {
            return Err(ConfigError::Invalid(
                "MOOSE_PRIVATE",
                "it is neither true nor false".into(),
            ));
        }
    };
    if now.is_none() && (private || before.is_some()) {
        return Err(ConfigError::Missing(
            "MOOSE_DOOR",
            "32 characters of 0-9 and a-f, which private mode needs",
        ));
    }
    Ok((now, before, private))
}

/// On or off in the ways people write it (`true`, `yes`, `on`, `1` and
/// their opposites, in any case), or `default` when unset or empty.
fn switch(
    lookup: &impl Fn(&str) -> Option<String>,
    name: &'static str,
    default: bool,
) -> Result<bool, ConfigError> {
    let Some(value) = lookup(name) else {
        return Ok(default);
    };
    match value.trim().to_ascii_lowercase().as_str() {
        "" => Ok(default),
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => Err(ConfigError::Invalid(
            name,
            format!("{value:?} is not true or false"),
        )),
    }
}

/// `domain=origin` pairs, comma-separated: each domain a server name, each
/// origin an `http://` or `https://` address with no path.
fn peer_origins(
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<std::collections::BTreeMap<Host, Url>, ConfigError> {
    const NAME: &str = "MOOSE_PEER_ORIGINS";
    let mut origins = std::collections::BTreeMap::new();
    let Some(value) = lookup(NAME) else {
        return Ok(origins);
    };
    for pair in value.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let invalid = |why: String| ConfigError::Invalid(NAME, format!("{pair:?}: {why}"));
        let (domain, origin) = pair
            .split_once('=')
            .ok_or_else(|| invalid("not domain=origin".into()))?;
        let domain = Host::parse(domain).map_err(|e| invalid(e.to_string()))?;
        let origin = Url::parse(origin).map_err(|e| invalid(e.to_string()))?;
        if !matches!(origin.scheme(), "http" | "https")
            || origin.host_str().is_none()
            || origin.path() != "/"
            || origin.query().is_some()
        {
            return Err(invalid("the origin must be http(s)://host[:port]".into()));
        }
        origins.insert(domain, origin);
    }
    Ok(origins)
}

/// The network to keep (`MOOSE_NETWORK_SERVERS`) or to join
/// (`MOOSE_NETWORK`), at most one of them; none when both are unset or
/// empty.
fn network(
    lookup: &impl Fn(&str) -> Option<String>,
    domain: &Host,
) -> Result<Option<NetworkConfig>, ConfigError> {
    const KEEP: &str = "MOOSE_NETWORK_SERVERS";
    const JOIN: &str = "MOOSE_NETWORK";
    let keep = lookup(KEEP).filter(|v| !v.trim().is_empty());
    let join = lookup(JOIN).filter(|v| !v.trim().is_empty());
    match (keep, join) {
        (None, None) => Ok(None),
        (Some(_), Some(_)) => Err(ConfigError::Invalid(
            JOIN,
            format!("a server keeps a network ({KEEP}) or joins one, not both"),
        )),
        (None, Some(invite)) => Invite::parse(&invite)
            .map(|i| Some(NetworkConfig::Join(i)))
            .ok_or_else(|| {
                ConfigError::Invalid(
                    JOIN,
                    "not an invite: paste the moose-network:… line the keeping server's operator gave".into(),
                )
            }),
        (Some(servers), None) => {
            let mut listed = std::collections::BTreeSet::new();
            for server in servers.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let host = Host::parse(server)
                    .map_err(|e| ConfigError::Invalid(KEEP, format!("{server:?}: {e}")))?;
                if host != *domain {
                    listed.insert(host);
                }
            }
            Ok(Some(NetworkConfig::Keep(listed)))
        }
    }
}

/// A whole number above 0, or `default` when unset or empty.
fn positive(
    lookup: &impl Fn(&str) -> Option<String>,
    name: &'static str,
    default: u64,
) -> Result<u64, ConfigError> {
    match lookup(name).filter(|v| !v.is_empty()) {
        None => Ok(default),
        Some(v) => match v.trim().parse::<u64>() {
            Ok(n) if n > 0 => Ok(n),
            _ => Err(ConfigError::Invalid(
                name,
                format!("{v:?} is not a whole number above 0"),
            )),
        },
    }
}

/// The LiveKit settings: all four, or none (calls unavailable).
fn livekit(lookup: &impl Fn(&str) -> Option<String>) -> Result<Option<LiveKitConfig>, ConfigError> {
    const NAMES: [&str; 4] = [
        "MOOSE_LIVEKIT_URL",
        "MOOSE_LIVEKIT_API_URL",
        "MOOSE_LIVEKIT_API_KEY",
        "MOOSE_LIVEKIT_API_SECRET",
    ];
    let values: Vec<Option<String>> = NAMES
        .iter()
        .map(|n| lookup(n).filter(|v| !v.is_empty()))
        .collect();
    if values.iter().all(Option::is_none) {
        return Ok(None);
    }
    if let Some(i) = values.iter().position(Option::is_none) {
        return Err(ConfigError::Missing(
            NAMES[i],
            "a value: the LiveKit settings are all set or all unset",
        ));
    }
    let [public_url, api_url, api_key, api_secret] = <[Option<String>; 4]>::try_from(values)
        .expect("four settings")
        .map(Option::unwrap);
    if !(public_url.starts_with("wss://") || public_url.starts_with("ws://")) {
        return Err(ConfigError::Invalid(
            "MOOSE_LIVEKIT_URL",
            format!("{public_url:?} is not a ws:// or wss:// address"),
        ));
    }
    if !(api_url.starts_with("http://") || api_url.starts_with("https://")) {
        return Err(ConfigError::Invalid(
            "MOOSE_LIVEKIT_API_URL",
            format!("{api_url:?} is not an http:// or https:// address"),
        ));
    }
    // LiveKit refuses secrets shorter than 32 characters.
    if api_secret.len() < 32 {
        return Err(ConfigError::Invalid(
            "MOOSE_LIVEKIT_API_SECRET",
            "it is shorter than 32 characters".into(),
        ));
    }
    Ok(Some(LiveKitConfig {
        public_url,
        api_url: api_url.trim_end_matches('/').to_string(),
        api_key,
        api_secret,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn defaults_apply_and_the_domain_is_canonical() {
        let config = Config::from_lookup(lookup(&[
            ("MOOSE_DOMAIN", "Chat.Example.org"),
            ("MOOSE_DATABASE_URL", "postgres://x"),
        ]))
        .unwrap();
        assert_eq!(config.domain.to_string(), "chat.example.org");
        assert_eq!(config.listen.to_string(), "0.0.0.0:8080");
        assert!(!config.behind_proxy);
        assert_eq!(config.web_origin.as_str(), "https://chat.example.org/");
        assert!(config.livekit.is_none());
        assert!(config.federated_calls);
        assert!(config.hub_moves);
        assert!(config.replicas);
        assert!(config.relay);
        assert!(config.peer_origins.is_empty());
        assert_eq!(config.max_file_mb, 100);
        assert_eq!(config.max_library_file_mb, 2000);
        assert_eq!(config.max_release_files, 100);
        assert_eq!(config.media_max_gb, 20);
        assert_eq!(config.media_dir.to_str(), Some("/var/lib/moose/media"));
        assert!(config.host_state.is_none());
        assert!(config.host_asked.is_none());
        assert!(config.notice_url.is_none());
        assert_eq!(config.group_mode, moose_log::encryption::GroupMode::Shared);
    }

    #[test]
    fn a_switch_takes_the_words_people_write_and_refuses_others() {
        let with = |value: &'static str| {
            Config::from_lookup(lookup(&[
                ("MOOSE_DOMAIN", "a.example"),
                ("MOOSE_DATABASE_URL", "postgres://x"),
                ("MOOSE_BOTS", value),
            ]))
            .map(|c| c.bots)
        };
        for on in ["true", "yes", "On", "1"] {
            assert!(with(on).unwrap(), "{on}");
        }
        for off in ["false", "No", "off", "0", ""] {
            assert!(!with(off).unwrap(), "{off}");
        }
        let err = with("ture").unwrap_err();
        assert!(err.to_string().starts_with("MOOSE_BOTS is invalid"));
    }

    #[test]
    fn a_notice_goes_only_to_a_name_over_https_and_a_refusal_keeps_it_to_itself() {
        let with = |value: &'static str| {
            Config::from_lookup(lookup(&[
                ("MOOSE_DOMAIN", "a.example"),
                ("MOOSE_DATABASE_URL", "postgres://x"),
                ("MOOSE_NOTICE_URL", value),
            ]))
            .map(|c| c.notice_url.map(String::from))
        };
        let right = "https://ntfy.example/topic";
        assert_eq!(with(right).unwrap().as_deref(), Some(right));
        assert_eq!(with("").unwrap(), None);
        for wrong in [
            "http://ntfy.example/topic",
            "https://10.0.0.1/topic",
            "https://[::1]/topic",
            "https://2130706433/topic",
            "https://me:topic@ntfy.example/",
            "file:///topic",
            "topic",
        ] {
            let said = with(wrong).unwrap_err().to_string();
            assert!(!said.contains("topic"), "{said}");
        }
    }

    #[test]
    fn group_mode_is_shared_or_per_channel() {
        let with = |value: &'static str| {
            Config::from_lookup(lookup(&[
                ("MOOSE_DOMAIN", "a.example"),
                ("MOOSE_DATABASE_URL", "postgres://x"),
                ("MOOSE_GROUP_MODE", value),
            ]))
        };
        use moose_log::encryption::GroupMode;
        assert_eq!(with("shared").unwrap().group_mode, GroupMode::Shared);
        assert_eq!(with("").unwrap().group_mode, GroupMode::Shared);
        assert_eq!(
            with("per-channel").unwrap().group_mode,
            GroupMode::PerChannel
        );
        for bad in ["Shared", "perchannel", "off"] {
            let err = with(bad).unwrap_err();
            assert!(
                err.to_string().starts_with("MOOSE_GROUP_MODE is invalid"),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn file_limits_are_whole_numbers_above_zero() {
        let base = [
            ("MOOSE_DOMAIN", "a.example"),
            ("MOOSE_DATABASE_URL", "postgres://x"),
        ];
        let with = |name: &'static str, value: &'static str| {
            let mut pairs = base.to_vec();
            pairs.push((name, value));
            Config::from_lookup(lookup(&pairs))
        };
        assert_eq!(with("MOOSE_MAX_FILE_MB", "250").unwrap().max_file_mb, 250);
        assert_eq!(with("MOOSE_MEDIA_MAX_GB", "7").unwrap().media_max_gb, 7);
        let releases = |value| with("MOOSE_MAX_RELEASE_FILES", value);
        assert_eq!(releases("1000").unwrap().max_release_files, 1000);
        for bad in ["0", "1001", "many"] {
            assert_eq!(
                releases(bad).unwrap_err().to_string(),
                "MOOSE_MAX_RELEASE_FILES must be from 1 to 1000"
            );
        }
        for bad in ["0", "-1", "1.5", "lots"] {
            let err = with("MOOSE_MAX_FILE_MB", bad).unwrap_err();
            assert!(
                err.to_string().starts_with("MOOSE_MAX_FILE_MB is invalid"),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn a_door_is_taken_as_caddy_takes_it_and_never_told() {
        const DOOR: &str = "0123456789abcdef0123456789abcdef";
        let read = |settings: &[(&str, &str)]| {
            let mut all = vec![
                ("MOOSE_DOMAIN", "a.example"),
                ("MOOSE_DATABASE_URL", "postgres://x"),
            ];
            all.extend_from_slice(settings);
            Config::from_lookup(lookup(&all))
        };
        let open = read(&[]).unwrap();
        assert!(open.door.is_none() && !open.private);
        let private = read(&[
            ("MOOSE_DOOR", DOOR),
            ("MOOSE_DOOR_BEFORE", DOOR),
            ("MOOSE_PRIVATE", "true"),
        ])
        .unwrap();
        assert!(private.private);
        assert!(!format!("{private:?}").contains(DOOR));
        let through = format!("https://a.example/{DOOR}/claim#x");
        assert_eq!(private.reached("https://a.example/claim#x"), through);
        assert_eq!(
            private.reached("wss://A.example:443"),
            format!("wss://A.example:443/{DOOR}")
        );
        for other in [
            "wss://calls.example/x",
            "wss://a.example.com/x",
            "wss://a.example:8443",
        ] {
            assert_eq!(private.reached(other), other);
        }
        let known = read(&[("MOOSE_DOOR", DOOR), ("MOOSE_PRIVATE", "false")]).unwrap();
        assert!(known.door.is_some());
        assert_eq!(known.reached("https://a.example/"), "https://a.example/");

        let upper = DOOR.to_uppercase();
        let longer = format!("{DOOR}0");
        for (name, value) in [
            ("MOOSE_DOOR", ""),
            ("MOOSE_DOOR", &upper),
            ("MOOSE_DOOR", &longer),
            ("MOOSE_DOOR", &DOOR[1..]),
            ("MOOSE_DOOR_BEFORE", &longer),
            ("MOOSE_PRIVATE", ""),
            ("MOOSE_PRIVATE", "yes"),
            ("MOOSE_PRIVATE", "True"),
        ] {
            let mut settings = vec![(name, value)];
            if name != "MOOSE_DOOR" {
                settings.push(("MOOSE_DOOR", DOOR));
            }
            let e = read(&settings).unwrap_err().to_string();
            assert!(e.starts_with(&format!("{name} is invalid: ")), "{e}");
            assert!(value.is_empty() || !e.contains(value), "{e}");
        }
        for (name, value) in [("MOOSE_PRIVATE", "true"), ("MOOSE_DOOR_BEFORE", DOOR)] {
            let e = read(&[(name, value)]).unwrap_err().to_string();
            assert!(e.starts_with("MOOSE_DOOR is not set"), "{e}");
        }
    }

    #[test]
    fn livekit_settings_are_all_or_none() {
        let base = [
            ("MOOSE_DOMAIN", "a.example"),
            ("MOOSE_DATABASE_URL", "postgres://x"),
            ("MOOSE_LIVEKIT_URL", "wss://a.example/livekit"),
            ("MOOSE_LIVEKIT_API_URL", "http://livekit:7880/"),
            ("MOOSE_LIVEKIT_API_KEY", "moose"),
            (
                "MOOSE_LIVEKIT_API_SECRET",
                "0123456789abcdef0123456789abcdef",
            ),
        ];
        let lk = Config::from_lookup(lookup(&base)).unwrap().livekit.unwrap();
        assert_eq!(lk.api_url, "http://livekit:7880");
        let err = Config::from_lookup(lookup(&base[..5])).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("MOOSE_LIVEKIT_API_SECRET is not set"),
            "{err}"
        );
        let mut short = base;
        short[5].1 = "short";
        let err = Config::from_lookup(lookup(&short)).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("MOOSE_LIVEKIT_API_SECRET is invalid")
        );
    }

    #[test]
    fn federated_calls_turn_off_and_peer_origins_name_a_server_and_its_origin() {
        let with = |pairs: &[(&'static str, &'static str)]| {
            let mut all = vec![
                ("MOOSE_DOMAIN", "a.example"),
                ("MOOSE_DATABASE_URL", "postgres://x"),
            ];
            all.extend_from_slice(pairs);
            Config::from_lookup(lookup(&all))
        };
        assert!(
            !with(&[("MOOSE_FEDERATED_CALLS", "false")])
                .unwrap()
                .federated_calls
        );
        assert!(
            with(&[("MOOSE_FEDERATED_CALLS", "1")])
                .unwrap()
                .federated_calls
        );
        let err = with(&[("MOOSE_FEDERATED_CALLS", "maybe")]).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("MOOSE_FEDERATED_CALLS is invalid")
        );

        let config = with(&[(
            "MOOSE_PEER_ORIGINS",
            "B.example=http://127.0.0.1:8092, c.example=https://c.example:8443",
        )])
        .unwrap();
        let origins: Vec<(String, String)> = config
            .peer_origins
            .iter()
            .map(|(d, o)| (d.to_string(), o.to_string()))
            .collect();
        assert_eq!(
            origins,
            [
                ("b.example".into(), "http://127.0.0.1:8092/".into()),
                ("c.example".into(), "https://c.example:8443/".into()),
            ]
        );
        for wrong in [
            "b.example",
            "b.example=ftp://b.example",
            "b.example=http://b.example/path",
            "not a domain=http://b.example",
        ] {
            let err = with(&[("MOOSE_PEER_ORIGINS", wrong)]).unwrap_err();
            assert!(
                err.to_string().starts_with("MOOSE_PEER_ORIGINS is invalid"),
                "{wrong}: {err}"
            );
        }
    }

    #[test]
    fn a_missing_or_invalid_setting_names_itself() {
        let err =
            Config::from_lookup(lookup(&[("MOOSE_DATABASE_URL", "postgres://x")])).unwrap_err();
        assert!(err.to_string().starts_with("MOOSE_DOMAIN is not set"));
        let err = Config::from_lookup(lookup(&[
            ("MOOSE_DOMAIN", "a.example"),
            ("MOOSE_DATABASE_URL", "postgres://x"),
            ("MOOSE_BEHIND_PROXY", "maybe"),
        ]))
        .unwrap_err();
        assert!(err.to_string().starts_with("MOOSE_BEHIND_PROXY is invalid"));
    }
}
