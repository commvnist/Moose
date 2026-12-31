//! Whose an upload to a conversation is, until it is sent. PostgreSQL keeps
//! what a row held for a while after it changes, in the row's old copy and
//! in its write-ahead log, so the row never holds the account: it holds a
//! mark made from it with a key that only Valkey's memory has, the same for
//! every process and gone when Valkey restarts.
//!
//! An upload marked with a key that is gone belongs to whoever names it: its
//! id is 128 random bits that only its uploader was told, and that reach
//! others only sealed, once it is sent and nobody can send it again. So no
//! message waits for a key, and nobody has to do anything.
//!
//! Claims of keyring requests are marked so too, with the device's key
//! ([`crate::delivery::Delivery::claim_keyring_request`]).

use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

use moose_crypto::keys::PublicKey;
use sha2::{Digest, Sha256};

use crate::bus::Bus;
use crate::limits::Episodes;

/// The key's id, and the account's hash with the key.
const KEY_ID_BYTES: usize = 8;
pub const MARK_BYTES: usize = KEY_ID_BYTES + 32;
/// Keys remembered: Valkey's, and those it had, or this process used while
/// it couldn't be asked.
const KEYS_KEPT: usize = 8;

#[derive(Clone, Copy, PartialEq)]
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
    /// The account itself, as versions before 0.10 stored it, and its marks,
    /// the newest last.
    pub theirs: Vec<Vec<u8>>,
    /// The ids of the keys known here: a mark with another is nobody's.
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
    bus: Option<Arc<Bus>>,
    /// The newest last.
    keys: Mutex<Vec<Key>>,
    failing: Episodes<()>,
}

impl Uploaders {
    pub fn new(bus: Option<Arc<Bus>>) -> Self {
        Self {
            bus,
            keys: Mutex::default(),
            failing: Episodes::default(),
        }
    }

    /// The marks of `who`'s uploads, once the key in use is known here: one
    /// of this process's own where there is no Valkey to ask.
    pub async fn marks(&self, who: &PublicKey) -> Marks {
        let shared = self.shared().await;
        {
            let mut keys = self.keys.lock().expect("keys lock");
            if let Some(key) = shared {
                keys.retain(|k| *k != key);
                keys.push(key);
            } else if keys.is_empty() {
                keys.push(Key(crate::random_bytes()));
            }
            let over = keys.len().saturating_sub(KEYS_KEPT);
            keys.drain(..over);
        }
        self.known(who)
    }

    /// As [`Uploaders::marks`], by the keys known here now.
    pub fn known(&self, who: &PublicKey) -> Marks {
        let keys = self.keys.lock().expect("keys lock");
        let marks = keys.iter().map(|key| key.mark(who));
        Marks {
            theirs: std::iter::once(who.as_bytes().to_vec())
                .chain(marks)
                .collect(),
            keys: Some(keys.iter().map(|key| key.id().to_vec()).collect()),
        }
    }

    /// The key every process uses, made by the first that asks for it.
    async fn shared(&self) -> Option<Key> {
        static SCRIPT: LazyLock<redis::Script> = LazyLock::new(|| {
            redis::Script::new(
                "redis.call('SET', KEYS[1], ARGV[1], 'NX') return redis.call('GET', KEYS[1])",
            )
        });
        let bus = self.bus.as_ref().filter(|bus| !bus.cut_off())?;
        let mut call = SCRIPT.prepare_invoke();
        call.key(bus.key("upload-key"))
            .arg(crate::random_bytes::<32>().as_slice());
        let key: Result<Vec<u8>, String> = bus.run_script(call).await;
        match key.map(<[u8; 32]>::try_from) {
            Ok(Ok(key)) => Some(Key(key)),
            failed => {
                if self.failing.first((), Instant::now()) {
                    let error = failed.err().unwrap_or_else(|| "not a key".into());
                    tracing::warn!(%error, "the key that marks uploads can't be had from Valkey; this process uses one of its own meanwhile");
                }
                None
            }
        }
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
