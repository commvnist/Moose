//! Settings, read once from the environment at start.

use std::fmt;
use std::net::SocketAddr;

use moose_identity::address::Host;
use sha2::{Digest, Sha256};
use url::Url;

use crate::marks::MarksKey;

/// The most files a release may be allowed.
pub(crate) const MOST_RELEASE_FILES: u32 = 1000;
/// The longest endpoint taken for a push or a notice.
const MAX_ENDPOINT: usize = 2048;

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
    /// The key that the marks in this database are made with
    /// (`MOOSE_MARKS_KEY`, marks.rs).
    pub marks_key: MarksKey,
    pub listen: SocketAddr,
    /// When true, the client address is the last `X-Forwarded-For` entry,
    /// as the reverse proxy in front of the server appends it.
    pub behind_proxy: bool,
    /// How long a connection may send nothing before it is closed. Not read
    /// from the environment: clients are built around 120 seconds.
    pub idle_timeout: std::time::Duration,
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
    /// Where the web app runs. Defaults to
    /// `https://{domain}`.
    pub web_origin: Url,
    /// The built web app, served at every path the API doesn't use.
    /// Defaults to `/usr/share/moose/web`, where the image puts it; a
    /// missing folder serves no app.
    pub web_dir: std::path::PathBuf,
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
    /// Whether bots may be added or widened (`AddBot`, `EditBot`). Off
    /// until apps in use replay these entries; removing a bot is always
    /// taken.
    pub bots: bool,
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
    /// (`MOOSE_MEDIA_MAX_GB`, default 20; moose-host sets it from the
    /// disk's free space).
    pub media_max_gb: u64,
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
        let marks_key = lookup("MOOSE_MARKS_KEY")
            .filter(|key| !key.is_empty())
            .ok_or(ConfigError::Missing(
                "MOOSE_MARKS_KEY",
                "the key that this server's database was made with, which each backup has in its \
                 settings, or for a new database to 64 random characters of 0-9 and a-f",
            ))?;
        let marks_key = MarksKey::parse(&marks_key).ok_or_else(|| {
            let why = "it is not 64 characters of 0-9 and a-f";
            ConfigError::Invalid("MOOSE_MARKS_KEY", why.into())
        })?;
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
        let livekit = livekit(&lookup)?;
        let (door, door_before, private) = private_mode(&lookup)?;
        let open_signup = switch(&lookup, "MOOSE_OPEN_SIGNUP", false)?;
        let network_bans = switch(&lookup, "MOOSE_NETWORK_BANS", false)?;
        let bots = switch(&lookup, "MOOSE_BOTS", false)?;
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
            livekit,
            door,
            door_before,
            private,
            open_signup,
            network_bans,
            bots,
            push_any_endpoint: false,
            push_look_up: None,
            web_origin,
            web_dir,
            domain,
            database_url,
            marks_key,
            listen,
            behind_proxy,
            idle_timeout: std::time::Duration::from_secs(120),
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
/// else is refused, without saying what was set, since moose-host shows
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
                .or_else(|| (name == "MOOSE_MARKS_KEY").then(|| "ab".repeat(32)))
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
        let with_key = |key| {
            Config::from_lookup(lookup(&[
                ("MOOSE_DOMAIN", "a.example"),
                ("MOOSE_DATABASE_URL", "postgres://x"),
                ("MOOSE_MARKS_KEY", key),
            ]))
            .unwrap_err()
            .to_string()
        };
        assert!(with_key("").starts_with("MOOSE_MARKS_KEY is not set"));
        let short = with_key("abcdef");
        assert!(short.starts_with("MOOSE_MARKS_KEY is invalid") && !short.contains("abcdef"));
    }
}
