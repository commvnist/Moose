//! Whose an upload to a conversation is, until it is sent. PostgreSQL keeps
//! what a row held for a while after it changes, in the row's old copy and
//! in its write-ahead log, so the row never holds the account: it holds a
//! mark made from it with a key that only the server's memory has, gone when
//! it restarts.
//!
//! An upload marked with a key that is gone belongs to whoever names it: its
//! id is 128 random bits that only its uploader was told, and that reach
//! others only sealed, once it is sent and nobody can send it again. So no
//! message waits for a key, and nobody has to do anything.
//!
//! Claims of keyring requests are marked so too, with the device's key
//! ([`crate::delivery::Delivery::claim_keyring_request`]).

use moose_crypto::keys::PublicKey;
use sha2::{Digest, Sha256};

/// The key's id, and the account's hash with the key.
const KEY_ID_BYTES: usize = 8;
pub const MARK_BYTES: usize = KEY_ID_BYTES + 32;

struct Key([u8; 32]);

impl Key {
    fn id(&self) -> [u8; KEY_ID_BYTES] {
        let id = Sha256::digest([b"moose upload key".as_slice(), &self.0].concat());
        *id.first_chunk().expect("32 bytes")
    }

    fn mark(&self, who: &PublicKey) -> Vec<u8> {
        let hash = Sha256::digest([self.0, *who.as_bytes()].concat());
        [self.id().as_slice(), &hash].concat()
    }
}

/// What the rows of one person's uploads may hold.
pub struct Marks {
    /// The account itself, as versions before 0.10 stored it, and its mark,
    /// last.
    pub theirs: Vec<Vec<u8>>,
    /// The id of the key in use: a mark with another is nobody's.
    /// None for whom no such upload is taken from.
    pub keys: Option<Vec<Vec<u8>>>,
}

impl Marks {
    /// A sealed upload's, whose uploader is its secret.
    pub(crate) fn sealed(uploader: [u8; 32]) -> Self {
        Self {
            theirs: vec![uploader.to_vec()],
            keys: None,
        }
    }

    /// The one for a new row.
    pub fn newest(&self) -> &[u8] {
        self.theirs.last().expect("the account itself")
    }
}

/// Whether a row of `blobs` is the uploader's whose [`Marks`] are the
/// parameters named.
macro_rules! uploaded_by {
    ($theirs:literal, $keys:literal) => {
        concat!(
            "(uploader = ANY(",
            $theirs,
            ") OR (length(uploader) = 40 AND substr(uploader, 1, 8) <> ALL(",
            $keys,
            ")))"
        )
    };
}
pub(crate) use uploaded_by;

pub struct Uploaders {
    key: Key,
}

impl Uploaders {
    /// With a key of its own.
    pub fn new() -> Self {
        Self {
            key: Key(crate::random_bytes()),
        }
    }

    /// The marks of `who`'s uploads.
    pub fn marks(&self, who: &PublicKey) -> Marks {
        Marks {
            theirs: vec![who.as_bytes().to_vec(), self.key.mark(who)],
            keys: Some(vec![self.key.id().to_vec()]),
        }
    }
}

impl Default for Uploaders {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_tells_its_key_and_not_its_person() {
        let who = |n| moose_crypto::keys::SigningKey::from_seed(&[n; 32]).public();
        let (a, b) = (Key([1; 32]), Key([2; 32]));
        let mark = a.mark(&who(1));
        assert_eq!(mark.len(), MARK_BYTES);
        assert_eq!(mark[..KEY_ID_BYTES], a.id());
        assert_ne!(a.id(), b.id());
        assert_ne!(mark, a.mark(&who(2)));
        assert_ne!(mark[KEY_ID_BYTES..], b.mark(&who(1))[KEY_ID_BYTES..]);
        assert_ne!(mark[KEY_ID_BYTES..], Sha256::digest(who(1).as_bytes())[..]);
    }
}
