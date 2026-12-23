//! What is sealed under a key or to one: names, profiles, a vault and its
//! wrappings, a device lock, a link between devices, files.

use std::sync::OnceLock;

use moose_core::account::VaultKey;
use moose_core::keys::Purpose;
use moose_core::names::{self, Field, KeyId, NamesKey, NamesKeys};
use moose_core::{attachment, device_lock, link, member};
use moose_proto::Message;
use moose_proto::v1 as pb;

use crate::log::{COMMUNITY, start};
use crate::people::{self, people};
use crate::reach::reached;
use crate::records::Records;
use crate::sealing::{boxed, public, with_nonce};

const KEY: [u8; 32] = [21; 32];
const FIELDS: [Field; 11] = [
    Field::CommunityName,
    Field::CategoryName,
    Field::ChannelName,
    Field::ChannelTopic,
    Field::RoleName,
    Field::Nickname,
    Field::BanReason,
    Field::Reason,
    Field::Profile,
    Field::OlderKey,
    Field::Status,
];

/// What a record is the content of.
pub const NAME: u8 = 0;
pub const PROFILE: u8 = 1;
pub const ITEM: u8 = 2;
pub const VAULT_RECOVERY: u8 = 3;
pub const MEMBER_RECOVERY: u8 = 4;
pub const LINK: u8 = 5;
pub const FILE: u8 = 6;
/// A file's sizes and chunk numbers, 8 bytes each.
pub const SIZES: u8 = 7;
/// A device lock's salt and cost.
pub const LOCK: u8 = 8;
/// Sealed bytes as they are, for every opener.
pub const SEALED: u8 = 9;
pub const KINDS: u8 = 10;

/// The first three bytes say which sealed byte changes, and how.
pub fn sealed(data: &[u8]) {
    let Some((&[low, high, flip], rest)) = data.split_first_chunk() else {
        return;
    };
    let at = usize::from(u16::from_le_bytes([low, high]));
    // Opens what was sealed, and never once a byte of it changed.
    let try_both = |what: &str, mut sealed: Vec<u8>, open: &dyn Fn(&[u8]) -> bool| {
        if open(&sealed) {
            reached(what);
        }
        if flip != 0 {
            let at = at % sealed.len();
            sealed[at] ^= flip;
            assert!(!open(&sealed), "a changed seal opened");
        }
    };
    let keys = names_keys();
    let recovery = &people()[0].recovery;
    let recovery_key: [u8; 32] = recovery
        .public()
        .seal_key
        .try_into()
        .expect("a seal key is 32 bytes");
    for (tag, bytes) in Records(rest).take(4) {
        let choice = usize::from(tag / KINDS);
        match tag % KINDS {
            NAME => {
                let field = FIELDS[choice % FIELDS.len()];
                let own = names::seal(&KEY, field, bytes);
                assert_eq!(names::open(&KEY, field, &own).as_deref(), Some(bytes));
                try_both(&format!("{field:?}"), name(&KEY, field, bytes), &|s| {
                    let _ = names::open_text(&KEY, field, s);
                    let _ = names::show(keys, field, "", s);
                    let _ = names::open_nickname(keys, "", s);
                    names::open(&KEY, field, s).is_some()
                });
            }
            PROFILE => profile(bytes),
            ITEM => try_both("vault item", with_nonce(&KEY, b"item", bytes), &|s| {
                VaultKey::from_bytes(KEY).open("item", s).is_ok()
            }),
            VAULT_RECOVERY => try_both(
                "vault key",
                boxed(b"moose.v1 vault-wrap recovery", &recovery_key, bytes),
                &|s| VaultKey::open_with_recovery(recovery, s).is_ok(),
            ),
            MEMBER_RECOVERY => try_both(
                "member key",
                boxed(b"moose.v1 member-recovery", &recovery_key, bytes),
                &|s| member::open_recovery(recovery, s).is_some(),
            ),
            LINK => {
                let to = public(&KEY);
                let up = boxed(b"moose link v1: to the signed-in device", &to, bytes);
                try_both("link up", up, &|s| link::open_as_signed_in(&KEY, s).is_ok());
                let down = boxed(b"moose link v1: to the new device", &to, bytes);
                try_both("link down", down, &|s| {
                    link::open_as_new_device(&KEY, s).is_ok()
                });
            }
            FILE => {
                let sealed = attachment::seal(&KEY, bytes);
                assert_eq!(
                    sealed.len() as u64,
                    attachment::sealed_len(bytes.len() as u64)
                );
                assert_eq!(attachment::open(&KEY, &sealed).as_deref(), Ok(bytes));
                try_both("file", sealed, &|s| attachment::open(&KEY, s).is_ok());
            }
            SIZES => {
                let numbers = bytes.as_chunks::<8>().0;
                let number = |n: usize| numbers.get(n).map_or(0, |b| u64::from_le_bytes(*b));
                let (size, padded) = (number(0), number(1));
                for padded in [padded, attachment::padme(size)] {
                    if let Some(fetched) = attachment::fetch_len(size, padded) {
                        assert!(fetched > size, "a file's tags take room");
                        reached("size");
                    }
                }
                let mut chunk = bytes.to_vec();
                let _ = attachment::open_chunk(&KEY, size, choice % 2 == 1, &mut chunk);
            }
            LOCK => {
                let cost = |n: usize| {
                    let at = bytes.get(n * 4..n * 4 + 4)?;
                    Some(u32::from_le_bytes(at.try_into().expect("4 bytes")))
                };
                let [memory, passes, lanes] = [0, 1, 2].map(|n| cost(n).unwrap_or(1));
                // What the bounds let through is slow by design.
                if memory <= 1024 || memory > 256 * 1024 {
                    let salt = bytes.get(12..).unwrap_or_default();
                    if device_lock::pin_secret(b"1234", salt, memory, passes, lanes).is_ok() {
                        reached("lock");
                    }
                }
            }
            _ => {
                for field in FIELDS {
                    let _ = names::open(&KEY, field, bytes);
                }
                let vault = VaultKey::from_bytes(KEY);
                assert!(vault.open("item", bytes).is_err());
                assert!(VaultKey::unwrap_with_passkey(&KEY, b"id", bytes).is_err());
                assert!(VaultKey::unwrap_with_password(&KEY, bytes).is_err());
                assert!(VaultKey::open_with_recovery(recovery, bytes).is_err());
                assert!(member::open_recovery(recovery, bytes).is_none());
                assert!(link::open_as_new_device(&KEY, bytes).is_err());
                let _ = attachment::open(&KEY, bytes);
            }
        }
    }
}

/// A name's seal around `plain` as it is, its length and padding included.
pub fn name(key: &NamesKey, field: Field, plain: &[u8]) -> Vec<u8> {
    let label: &[u8] = match field {
        Field::CommunityName => b"moose.v1 name community",
        Field::CategoryName => b"moose.v1 name category",
        Field::ChannelName => b"moose.v1 name channel",
        Field::ChannelTopic => b"moose.v1 name topic",
        Field::RoleName => b"moose.v1 name role",
        Field::Nickname => b"moose.v1 name nickname",
        Field::BanReason => b"moose.v1 name ban-reason",
        Field::Reason => b"moose.v1 name reason",
        Field::Profile => b"moose.v1 name profile",
        Field::OlderKey => b"moose.v1 name older-key",
        Field::Status => b"moose.v1 name status",
    };
    // A seal starts with what names its key.
    let named = names::check(key);
    [&named[..], &with_nonce(key, label, plain)].concat()
}

/// The names key an input means by `n`, and its id.
pub fn names_key(n: u8) -> (NamesKey, KeyId) {
    let key = [30 + n % NAMES_KEYS; 32];
    (key, names::key_id([0; 8], &key))
}

/// How many of them there are.
pub const NAMES_KEYS: u8 = 8;

/// [`KEY`], held in a community that names it.
fn names_keys() -> &'static NamesKeys {
    static KEYS: OnceLock<NamesKeys> = OnceLock::new();
    KEYS.get_or_init(|| {
        let mut state = start(COMMUNITY).state.clone();
        state.names_key_id = Some(names::key_id([0; 8], &KEY));
        NamesKeys::of(&state, [KEY])
    })
}

fn profile(bytes: &[u8]) {
    let mut bytes = bytes.to_vec();
    if let Ok(mut profile) = pb::MemberProfile::decode(&bytes[..]) {
        profile
            .identity_document
            .iter_mut()
            .for_each(people::document);
        if let Some(binding) = &mut profile.binding {
            people::by_identity(binding, Purpose::MemberBinding, |b: &pb::MemberBinding| {
                &b.identity_key
            });
        }
        bytes = profile.encode_to_vec();
    }
    let member = people()[1].key.public();
    let named = member::read_profile(&bytes);
    if member::open_profile(&bytes, &member).is_ok() {
        assert_eq!(named.expect("it opened").0, member);
        reached("profile");
    }
}
