//! Private mode's doors. A server's door is a secret first part of its
//! addresses' path; in private mode its Caddy lets nobody through who
//! doesn't know it (deploy/Caddyfile).

use std::fmt;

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
}

impl fmt::Debug for Door {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Door(..)")
    }
}
