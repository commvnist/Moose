//! User addresses (`name@home.example`) and server hosts.
//!
//! Letter case is not significant in either part, so both are lowercased on
//! parse; every other deviation from the grammar below is refused.
//!
//! * name: 1 to 32 of `a-z 0-9 . _ -`, starting and ending with a letter or
//!   digit.
//! * host: a DNS name of labels `a-z 0-9 -` (1 to 63 each, not starting or
//!   ending with `-`), at most 253 characters, optionally followed by
//!   `:port` (1 to 65535). Internationalised names must be given in their
//!   ASCII (punycode) form. IP addresses, in any spelling, are refused.

use std::fmt;

#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum AddressError {
    #[error("an address looks like name@server.example")]
    MissingAt,
    #[error(
        "a name is 1 to 32 letters, digits, dots, dashes or underscores, starting and ending with a letter or digit"
    )]
    BadName,
    #[error("a server must be a domain name like chat.example.org, optionally with :port")]
    BadHost,
}

/// A server's host, canonical (lowercase), with an optional port.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Host(String);

impl Host {
    pub fn parse(input: &str) -> Result<Self, AddressError> {
        let lower = input.to_ascii_lowercase();
        let (name, port) = match lower.rsplit_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (lower.as_str(), None),
        };
        if let Some(port) = port {
            let valid = !port.is_empty()
                && port.len() <= 5
                && port.bytes().all(|b| b.is_ascii_digit())
                && !port.starts_with('0')
                && port.parse::<u32>().is_ok_and(|p| (1..=65535).contains(&p));
            if !valid {
                return Err(AddressError::BadHost);
            }
        }
        if name.is_empty() || name.len() > 253 || !name.split('.').all(valid_label) {
            return Err(AddressError::BadHost);
        }
        // A name whose last label is a number is an IP address in some
        // spelling (WHATWG URL "ends in a number"); servers are named by
        // domain only, so one server cannot have two addresses.
        let last = name.rsplit('.').next().unwrap_or_default();
        if last.bytes().all(|b| b.is_ascii_digit()) || last.starts_with("0x") {
            return Err(AddressError::BadHost);
        }
        Ok(Self(lower))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn valid_label(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !label.starts_with('-')
        && !label.ends_with('-')
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A user's address: their name at their home server.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Address {
    name: String,
    host: Host,
}

impl Address {
    pub fn parse(input: &str) -> Result<Self, AddressError> {
        let (name, host) = input
            .trim()
            .split_once('@')
            .ok_or(AddressError::MissingAt)?;
        Ok(Self {
            name: parse_name(name)?,
            host: Host::parse(host)?,
        })
    }

    pub fn new(name: &str, host: Host) -> Result<Self, AddressError> {
        Ok(Self {
            name: parse_name(name)?,
            host,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn host(&self) -> &Host {
        &self.host
    }
}

/// Parses a user name, lowercasing it.
pub fn parse_name(input: &str) -> Result<String, AddressError> {
    let name = input.to_ascii_lowercase();
    let bytes = name.as_bytes();
    let edge_ok = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    let valid = (1..=32).contains(&bytes.len())
        && bytes
            .iter()
            .all(|&b| edge_ok(b) || b == b'.' || b == b'_' || b == b'-')
        && edge_ok(bytes[0])
        && edge_ok(bytes[bytes.len() - 1]);
    if valid {
        Ok(name)
    } else {
        Err(AddressError::BadName)
    }
}

/// Suggests a user name from a display name: lowercase ASCII letters and
/// digits kept, runs of anything else turned into one `.`, trimmed to 24
/// characters so a numeric suffix can make it unique. Falls back to "user".
pub fn suggest_name(display_name: &str) -> String {
    let mut out = String::new();
    let mut pending_dot = false;
    for c in display_name.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if pending_dot && !out.is_empty() {
                out.push('.');
            }
            pending_dot = false;
            out.push(c);
        } else {
            pending_dot = true;
        }
        if out.len() >= 24 {
            break;
        }
    }
    let trimmed = out.trim_end_matches('.').to_string();
    if trimmed.is_empty() {
        "user".to_string()
    } else {
        trimmed
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.name, self.host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_lowercased() {
        let address = Address::parse("Alice@Chat.Example.ORG").unwrap();
        assert_eq!(address.to_string(), "alice@chat.example.org");
    }

    #[test]
    fn address_grammar_edges() {
        let cases: &[(&str, Result<&str, AddressError>)] = &[
            ("a@b", Ok("a@b")),
            ("a.b_c-d@x.y", Ok("a.b_c-d@x.y")),
            ("bob@localhost:8443", Ok("bob@localhost:8443")),
            ("bob", Err(AddressError::MissingAt)),
            ("@x.y", Err(AddressError::BadName)),
            (".bob@x.y", Err(AddressError::BadName)),
            ("bob.@x.y", Err(AddressError::BadName)),
            ("b ob@x.y", Err(AddressError::BadName)),
            ("bob@-x.y", Err(AddressError::BadHost)),
            ("bob@x..y", Err(AddressError::BadHost)),
            ("bob@x.y:0", Err(AddressError::BadHost)),
            ("bob@x.y:65536", Err(AddressError::BadHost)),
            ("bob@x.y:08", Err(AddressError::BadHost)),
            ("bob@exämple.org", Err(AddressError::BadHost)),
            ("bob@127.0.0.1", Err(AddressError::BadHost)),
            ("bob@2130706433", Err(AddressError::BadHost)),
            ("bob@0x7f.1", Err(AddressError::BadHost)),
            ("bob@127.1", Err(AddressError::BadHost)),
            ("bob@10.0.0.1:5432", Err(AddressError::BadHost)),
            ("bob@0x7f", Err(AddressError::BadHost)),
            ("bob@chat.0x7f", Err(AddressError::BadHost)),
            ("bob@1x.example", Ok("bob@1x.example")),
        ];
        for (input, expected) in cases {
            let got = Address::parse(input).map(|a| a.to_string());
            assert_eq!(
                got.as_deref().map_err(Clone::clone),
                *expected,
                "input {input:?}"
            );
        }
    }

    #[test]
    fn name_length_limit_is_inclusive_at_32() {
        assert!(parse_name(&"a".repeat(32)).is_ok());
        assert_eq!(parse_name(&"a".repeat(33)), Err(AddressError::BadName));
    }

    #[test]
    fn host_label_and_total_length_limits() {
        assert!(Host::parse(&"a".repeat(63)).is_ok());
        assert_eq!(Host::parse(&"a".repeat(64)), Err(AddressError::BadHost));
        let long = vec!["a".repeat(63); 4].join("."); // 255 characters
        assert_eq!(Host::parse(&long), Err(AddressError::BadHost));
        assert!(Host::parse(long[..253].trim_end_matches('.')).is_ok());
    }

    #[test]
    fn suggested_names_are_valid() {
        for (display, expected) in [
            ("Erin", "erin"),
            ("Mary-Jane O'Neil", "mary.jane.o.neil"),
            ("  !!", "user"),
            ("李雷", "user"),
            ("Zoë 99", "zo.99"),
        ] {
            let name = suggest_name(display);
            assert_eq!(name, expected);
            assert!(parse_name(&name).is_ok());
        }
    }
}
