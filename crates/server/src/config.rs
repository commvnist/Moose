//! Settings, read once from the environment at start.

use std::net::SocketAddr;

use comvoip_core::address::Host;
use webauthn_rs::prelude::Url;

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
    /// How long a reply that may approach the frame limit (commits, a
    /// welcome) may take to send, beyond the time its size needs on the
    /// slowest link, before the connection is closed. Not read from the
    /// environment.
    pub large_reply_timeout: std::time::Duration,
    /// The slowest link a large reply is given time for, in bytes a
    /// second (1 Mbit/s): its bound grows by its size at this rate.
    pub slowest_link_bytes_per_second: u64,
    /// Where the web app runs; passkeys are bound to its host. Defaults to
    /// `https://{domain}`.
    pub web_origin: Url,
    /// The built web app, served at every path the API doesn't use.
    /// Defaults to `/usr/share/comvoip/web`, where the image puts it; a
    /// missing folder serves no app.
    pub web_dir: std::path::PathBuf,
    /// Valkey, through which several processes serve one community
    /// (`redis://host:6379`). Unset, one process serves it alone.
    pub valkey_url: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0} is not set; set it to {1}")]
    Missing(&'static str, &'static str),
    #[error("{0} is invalid: {1}")]
    Invalid(&'static str, String),
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Reads settings through `lookup`, so tests need no process environment.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let domain = lookup("COMVOIP_DOMAIN").ok_or(ConfigError::Missing(
            "COMVOIP_DOMAIN",
            "the domain users reach this server at",
        ))?;
        let domain = Host::parse(&domain)
            .map_err(|e| ConfigError::Invalid("COMVOIP_DOMAIN", e.to_string()))?;
        let database_url = lookup("COMVOIP_DATABASE_URL").ok_or(ConfigError::Missing(
            "COMVOIP_DATABASE_URL",
            "a postgres:// connection URL",
        ))?;
        let listen = lookup("COMVOIP_LISTEN")
            .unwrap_or_else(|| "0.0.0.0:8080".into())
            .parse()
            .map_err(|e: std::net::AddrParseError| {
                ConfigError::Invalid("COMVOIP_LISTEN", e.to_string())
            })?;
        let behind_proxy = match lookup("COMVOIP_BEHIND_PROXY").as_deref() {
            None | Some("false") | Some("0") => false,
            Some("true") | Some("1") => true,
            Some(other) => {
                return Err(ConfigError::Invalid(
                    "COMVOIP_BEHIND_PROXY",
                    format!("{other:?} is not true or false"),
                ));
            }
        };
        let web_origin = match lookup("COMVOIP_WEB_ORIGIN") {
            Some(origin) => Url::parse(&origin)
                .map_err(|e| ConfigError::Invalid("COMVOIP_WEB_ORIGIN", e.to_string()))?,
            None => Url::parse(&format!("https://{domain}"))
                .map_err(|e| ConfigError::Invalid("COMVOIP_DOMAIN", e.to_string()))?,
        };
        if web_origin.host_str().is_none() {
            return Err(ConfigError::Invalid(
                "COMVOIP_WEB_ORIGIN",
                "it names no host".into(),
            ));
        }
        let web_dir = lookup("COMVOIP_WEB_DIR")
            .unwrap_or_else(|| "/usr/share/comvoip/web".into())
            .into();
        let valkey_url = lookup("COMVOIP_VALKEY_URL").filter(|url| !url.is_empty());
        Ok(Config {
            valkey_url,
            web_origin,
            web_dir,
            domain,
            database_url,
            listen,
            behind_proxy,
            idle_timeout: std::time::Duration::from_secs(120),
            large_reply_timeout: std::time::Duration::from_secs(30),
            slowest_link_bytes_per_second: 131_072,
        })
    }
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
            ("COMVOIP_DOMAIN", "Chat.Example.org"),
            ("COMVOIP_DATABASE_URL", "postgres://x"),
        ]))
        .unwrap();
        assert_eq!(config.domain.to_string(), "chat.example.org");
        assert_eq!(config.listen.to_string(), "0.0.0.0:8080");
        assert!(!config.behind_proxy);
        assert_eq!(config.web_origin.as_str(), "https://chat.example.org/");
    }

    #[test]
    fn a_missing_or_invalid_setting_names_itself() {
        let err =
            Config::from_lookup(lookup(&[("COMVOIP_DATABASE_URL", "postgres://x")])).unwrap_err();
        assert!(err.to_string().starts_with("COMVOIP_DOMAIN is not set"));
        let err = Config::from_lookup(lookup(&[
            ("COMVOIP_DOMAIN", "a.example"),
            ("COMVOIP_DATABASE_URL", "postgres://x"),
            ("COMVOIP_BEHIND_PROXY", "yes"),
        ]))
        .unwrap_err();
        assert!(
            err.to_string()
                .starts_with("COMVOIP_BEHIND_PROXY is invalid")
        );
    }
}
