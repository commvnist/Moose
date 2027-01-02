//! Names key ids, checks and fields shared with replay. Sealing and opening
//! live in moose-e2ee.

use hkdf::Hkdf;
use sha2::{Digest, Sha256};

use moose_crypto::keys::random_bytes;
use moose_identity::secrets::{Secret, Secrets};

pub type NamesKey = [u8; 32];
/// What a log names its names key by: a random salt (8 bytes) and the key's
/// check (8 bytes).
pub type KeyId = [u8; 16];

/// What a writer puts in a plain field beside a sealed value, which apps
/// from before sealed names show.
pub const PLACEHOLDER: &str = "…";

/// The placeholder a sealed value takes where [`PLACEHOLDER`] would equal
/// the plain value it replaces: a member's name written again under the same
/// seal still has to change something.
pub const OTHER_PLACEHOLDER: &str = "⋯";

/// The placeholder other than `current`.
pub fn other_placeholder(current: &str) -> &'static str {
    if current == PLACEHOLDER {
        OTHER_PLACEHOLDER
    } else {
        PLACEHOLDER
    }
}

const KEY_ID_LABEL: &[u8] = b"moose.v1 names-key";
const DERIVE_LABEL: &[u8] = b"moose.v1 names-key derive";
const SALT: usize = 8;
pub const CHECK: usize = 8;
/// The most older keys one step links ([`next_step`]).
pub const MAX_OLDER: usize = 4;
pub const NONCE: usize = 24;
pub const TAG: usize = 16;
pub const MIN_PLAIN: usize = 32;
/// What the proof of whose a mask is is padded to: the last has room for a chain
/// of steps as long as they get, in an entry of the largest size.
pub const PROOF_PLAIN: [usize; 5] = [1024, 4 * 1024, 16 * 1024, 64 * 1024, 120 * 1024];
/// The longest name of a person, in characters.
pub const MAX_OWN_NAME: usize = moose_identity::proof::MAX_NAME;
/// What a person's name is padded to, whatever its length: room for the
/// longest, of four bytes a character, and its length.
const OWN_NAME_PLAIN: usize = 4 + 4 * MAX_OWN_NAME;
/// What automod's rules are padded to: at least the first, doubling up to the
/// second, then the third, which an entry still has room for.
const AUTOMOD_PLAIN: [usize; 3] = [1024, 8 * 1024, 14 * 1024];
/// The longest encoded rules that are sealed.
pub const MAX_AUTOMOD_BYTES: usize = AUTOMOD_PLAIN[2] - 4;
/// Every sealed name of a person is of this many bytes, so that none tells its
/// length.
pub const SEALED_OWN_NAME: usize = CHECK + NONCE + OWN_NAME_PLAIN + TAG;

/// A new names key for a log, made from the account secret `secret` of whoever
/// names it, and the id the log names it by.
pub fn new_key(secret: &Secret) -> (NamesKey, KeyId) {
    let salt: [u8; SALT] = random_bytes();
    let key = derive(secret, &salt);
    (key, key_id(salt, &key))
}

/// The key that `id` names, if the account of `secrets` made it, whichever of
/// them it was made from.
pub fn recover(secrets: &Secrets, id: &KeyId) -> Option<NamesKey> {
    let salt: [u8; SALT] = id[..SALT].try_into().expect("8 of 16 bytes");
    secrets
        .all()
        .map(|secret| derive(secret, &salt))
        .find(|key| names(id, key))
}

fn derive(secret: &Secret, salt: &[u8; SALT]) -> NamesKey {
    let mut key = [0u8; 32];
    Hkdf::<Sha256>::new(Some(salt), secret.as_bytes())
        .expand(DERIVE_LABEL, &mut key)
        .expect("32 bytes is a valid HKDF length");
    key
}

/// The id naming `key` with `salt`.
pub fn key_id(salt: [u8; SALT], key: &NamesKey) -> KeyId {
    let mut id = [0u8; 16];
    id[..SALT].copy_from_slice(&salt);
    id[SALT..].copy_from_slice(&check(key));
    id
}

/// Whether `id` names `key`.
pub fn names(id: &KeyId, key: &NamesKey) -> bool {
    id[SALT..] == check(key)
}

/// The half of a key's id that tells it from others, which a value sealed
/// under it starts with.
pub type Check = [u8; CHECK];

/// The check of the key `id` names.
pub fn check_of(id: &KeyId) -> Check {
    id[SALT..].try_into().expect("8 of 16 bytes")
}

/// The check of `key`.
pub fn check(key: &NamesKey) -> Check {
    let digest = Sha256::new()
        .chain_update(KEY_ID_LABEL)
        .chain_update(key)
        .finalize();
    digest[..CHECK].try_into().expect("8 of 32 bytes")
}

/// What an entry holds of a sealed name that travels beside it. The seal's
/// random nonce goes into it too, so it tells neither a name that somebody
/// guesses nor that two names are the same.
pub fn hash_of(sealed: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"moose.v1 sealed-name")
        .chain_update(sealed)
        .finalize()
        .into()
}

/// The kind of field a sealed value fills, bound into its seal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    CommunityName,
    CategoryName,
    ChannelName,
    ChannelTopic,
    RoleName,
    /// What a member is called.
    Nickname,
    BanReason,
    /// Automod's rules, encoded.
    Automod,
    /// Why someone was removed or timed out.
    Reason,
    /// An older names key, under a newer one.
    OlderKey,
    /// A member's status ([`crate::status`]).
    Status,
    /// The name of one of a forum's tags.
    TagName,
    /// Whose a mask is: a `MaskProof` ([`crate::community::masks`]).
    Proof,
}

/// Whether a sealed proof has this length.
pub fn is_sealed_proof(len: usize) -> bool {
    PROOF_PLAIN
        .iter()
        .any(|plain| CHECK + NONCE + plain + TAG == len)
}

impl Field {
    pub fn label(self) -> &'static [u8] {
        match self {
            Field::CommunityName => b"moose.v1 name community",
            Field::CategoryName => b"moose.v1 name category",
            Field::ChannelName => b"moose.v1 name channel",
            Field::ChannelTopic => b"moose.v1 name topic",
            Field::RoleName => b"moose.v1 name role",
            Field::Nickname => b"moose.v1 name nickname",
            Field::BanReason => b"moose.v1 name ban-reason",
            Field::Automod => b"moose.v1 name automod",
            Field::Reason => b"moose.v1 name reason",
            Field::OlderKey => b"moose.v1 name older-key",
            Field::Status => b"moose.v1 name status",
            Field::TagName => b"moose.v1 name tag",
            Field::Proof => b"moose.v1 name proof",
        }
    }

    /// The most characters a shown value of this field may hold, as the
    /// log's limits for the plain field; none for keys, statuses, rules and
    /// proofs,
    /// which are bytes.
    pub fn max_chars(self) -> Option<usize> {
        match self {
            Field::CommunityName | Field::CategoryName | Field::ChannelName | Field::RoleName => {
                Some(100)
            }
            Field::ChannelTopic | Field::BanReason | Field::Reason => Some(1024),
            Field::Nickname => Some(MAX_OWN_NAME),
            Field::TagName => Some(30),
            Field::OlderKey | Field::Status | Field::Automod | Field::Proof => None,
        }
    }

    /// The most bytes [`seal`] makes of a value this field allows (four to
    /// a character at most); none for those of no set size.
    pub fn max_sealed(self) -> Option<usize> {
        let bytes = match self {
            Field::OlderKey => 32,
            Field::Proof => PROOF_PLAIN[PROOF_PLAIN.len() - 1] - 4,
            Field::Automod => MAX_AUTOMOD_BYTES,
            _ => 4 * self.max_chars()?,
        };
        Some(CHECK + NONCE + self.padded(bytes) + TAG)
    }

    /// The bytes a value of `len` bytes is padded to, its length before it.
    /// Statuses are all of one size, and so are people's names, so none is
    /// told by it.
    pub fn padded(self, len: usize) -> usize {
        if self == Field::Proof {
            let fits = PROOF_PLAIN.into_iter().find(|plain| 4 + len <= *plain);
            return fits.unwrap_or(4 + len);
        }
        let least = match self {
            Field::Nickname => return OWN_NAME_PLAIN.max(4 + len),
            Field::Automod if 4 + len > AUTOMOD_PLAIN[1] => {
                return AUTOMOD_PLAIN[2].max(4 + len);
            }
            Field::Automod => AUTOMOD_PLAIN[0],
            Field::Status => 512,
            _ => MIN_PLAIN,
        };
        (4 + len).next_power_of_two().max(least)
    }
}
