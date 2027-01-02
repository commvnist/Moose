//! What is sealed under a key or to one: names, a vault and its
//! wrappings, a device lock, a link between devices, files.

use std::sync::OnceLock;

use moose_crypto::keys::Purpose;
use moose_crypto::sealed_box::agreement_key;
use moose_e2ee::names::{self, Field, KeyId, NamesKey, NamesKeys};
use moose_e2ee::status::Status;
use moose_e2ee::{attachment, status};
use moose_identity::account::VaultKey;
use moose_identity::details::Details;
use moose_identity::secrets::{self, Secrets};
use moose_identity::ways::vault_id;
use moose_identity::{device_lock, link, pieces};
use moose_log::community::Community;
use moose_proto::Message;
use moose_proto::v1 as pb;

use crate::log::{COMMUNITY, complete_step, start};
use crate::people::{PEOPLE, Person, people};
use crate::reach::reached;
use crate::records::Records;
use crate::sealing::{boxed, derived, public, with_nonce};

const KEY: [u8; 32] = [21; 32];
const FIELDS: [Field; 13] = [
    Field::CommunityName,
    Field::CategoryName,
    Field::ChannelName,
    Field::ChannelTopic,
    Field::RoleName,
    Field::Nickname,
    Field::BanReason,
    Field::Reason,
    Field::OlderKey,
    Field::Status,
    Field::TagName,
    Field::Automod,
    Field::Proof,
];

/// What a record is the content of.
pub const NAME: u8 = 0;
pub const ITEM: u8 = 1;
pub const VAULT_RECOVERY: u8 = 2;
pub const LINK: u8 = 3;
pub const FILE: u8 = 4;
/// A file's sizes and chunk numbers, 8 bytes each.
pub const SIZES: u8 = 5;
/// A device lock's salt and cost.
pub const LOCK: u8 = 6;
/// Sealed bytes as they are, for every opener.
pub const SEALED: u8 = 7;
/// What a member says of themselves, by the member the tag names.
pub const STATUS: u8 = 8;
/// An invite's preview: the community's name, sealed under the names key its
/// first byte means, and the steps back to that from the one the tag means.
pub const STEPS: u8 = 9;
/// What a piece of a vault holds before it is sealed.
pub const PIECE: u8 = 10;
/// A vault's key and the number of the secret that came with it, which the
/// first person's device seals to that of whom the tag names.
pub const RENEWED: u8 = 11;
/// What an account's devices know of the device of whom the tag names.
pub const DETAILS: u8 = 12;
pub const KINDS: u8 = 13;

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
    let recovery_key = agreement_key(&recovery.signing_key().public()).expect("a good key");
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
                    let _ = names::open_own_name(keys, s);
                    names::open(&KEY, field, s).is_some()
                });
            }
            ITEM => try_both("vault item", with_nonce(&KEY, b"item", bytes), &|s| {
                VaultKey::from_bytes(KEY).open("item", s).is_ok()
            }),
            PIECE => {
                let name = [5; pieces::NAME];
                let mut plain = bytes.to_vec();
                plain.resize(pieces::SEALED - 24 - 16, 0);
                let label = [b"moose.v1 vault-piece".as_slice(), &name].concat();
                try_both("vault piece", with_nonce(&KEY, &label, &plain), &|s| {
                    let opened = pieces::open(&VaultKey::from_bytes(KEY), [(&name, s)]);
                    opened.items.iter().any(|i| i.bytes.is_some())
                })
            }
            VAULT_RECOVERY => try_both(
                "vault key",
                boxed(b"moose.v1 vault-wrap recovery", &recovery_key, bytes),
                &|s| VaultKey::open_with_recovery(recovery, s).is_ok(),
            ),
            LINK => {
                let to = public(&KEY);
                // The new device's key comes first, and its link showed it.
                let new = [9; 32];
                let whole = [new.as_slice(), bytes].concat();
                let up = boxed(b"moose link v2: to the signed-in device", &to, &whole);
                try_both("link up", up, &|s| {
                    link::open_as_signed_in(&KEY, &link::shown(&new), s).is_ok()
                });
                let down = boxed(b"moose link v2: to the new device", &to, bytes);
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
            STATUS => {
                let who = &people()[choice % PEOPLE];
                try_both("status", said(who, bytes), &|s| status_of(who, s).is_some());
            }
            STEPS => steps(choice as u8, bytes),
            RENEWED => {
                let to = &people()[choice % PEOPLE];
                try_both("vault renewed", renewed(to, bytes), &|s| {
                    secrets::open_as_device(&to.device, s).is_some()
                });
            }
            DETAILS => {
                let of = &people()[choice % PEOPLE];
                try_both("details", details(of, bytes), &|s| {
                    Details::open(&of.secrets, &of.device.public(), s).is_some()
                });
            }
            _ => {
                for field in FIELDS {
                    let _ = names::open(&KEY, field, bytes);
                }
                let vault = VaultKey::from_bytes(KEY);
                assert!(vault.open("item", bytes).is_err());
                assert!(VaultKey::unwrap_with_password(&KEY, bytes).is_err());
                assert!(VaultKey::open_with_recovery(recovery, bytes).is_err());
                assert!(link::open_as_new_device(&KEY, bytes).is_err());
                let who = &people()[0];
                assert!(secrets::open_as_device(&who.device, bytes).is_none());
                assert!(Details::open(&who.secrets, &who.device.public(), bytes).is_none());
                if let Some(read) = Secrets::from_bytes(bytes) {
                    assert_eq!(read.to_bytes()[..], *bytes, "secrets read as others");
                    reached("secrets");
                }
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
        Field::OlderKey => b"moose.v1 name older-key",
        Field::Status => b"moose.v1 name status",
        Field::TagName => b"moose.v1 name tag",
        Field::Automod => b"moose.v1 name automod",
        Field::Proof => b"moose.v1 name proof",
    };
    // A seal starts with what names its key.
    let named = names::check(key);
    [&named[..], &with_nonce(key, label, plain)].concat()
}

/// `text` as a names key seals it: its length before it, then nothing up to
/// `size`.
pub fn padded(text: &[u8], size: usize) -> Vec<u8> {
    let mut plain = [&(text.len() as u32).to_be_bytes()[..], text].concat();
    plain.resize(size.max(plain.len()), 0);
    plain
}

/// A `MemberStatus` with what `who` leaves out: where they say it, their
/// device and its signature. Sealed under `key`.
pub fn member_status(log: &Community, key: &NamesKey, who: &Person, bytes: &[u8]) -> Vec<u8> {
    let mut body = bytes.to_vec();
    if let Ok(mut said) = pb::MemberStatus::decode(bytes) {
        if said.place.is_empty() {
            said.place = log.root_hash[..16].to_vec();
        }
        if said.device.is_empty() {
            said.device = who.device.public().to_vec();
        }
        body = said.encode_to_vec();
    }
    let signed = who.device.sign(Purpose::MemberStatus, body);
    name(key, Field::Status, &padded(&signed.encode_to_vec(), 512))
}

/// What the community that names [`KEY`] shows `who` to say.
fn status_of(who: &Person, sealed: &[u8]) -> Option<Status> {
    let log = &start(COMMUNITY).state;
    status::open(log, names_keys(), &who.public(), sealed)
}

/// What `who` says there, sealed.
fn said(who: &Person, bytes: &[u8]) -> Vec<u8> {
    let log = &start(COMMUNITY).state;
    let sealed = member_status(log, &KEY, who, bytes);
    if let Some(status) = status_of(who, &sealed) {
        let others = people().iter().filter(|p| p.id() != who.id());
        for other in others {
            assert!(status_of(other, &sealed).is_none(), "taken as another's");
        }
        let again = status::seal(log, &KEY, &who.device, &status).expect("it fitted before");
        assert_eq!(status_of(who, &again).as_ref(), Some(&status));
        for now in [0, status.state_until, status.text_until, u64::MAX] {
            let _ = (status.state_at(now), status.words_at(now));
        }
    }
    sealed
}

/// What a renewal by the first person's device tells `to`.
fn renewed(to: &Person, bytes: &[u8]) -> Vec<u8> {
    let by = &people()[0].device;
    let mut plain = bytes.to_vec();
    if let Some((key, number)) = bytes.split_first_chunk::<32>() {
        let id = vault_id(&VaultKey::from_bytes(*key));
        let body = [&to.device.public().as_bytes()[..], &id, number].concat();
        let signature = by.sign(Purpose::VaultRenewed, body).signature;
        plain.extend_from_slice(by.public().as_bytes());
        plain.extend(signature);
    }
    let key = agreement_key(&to.device.public()).expect("a good key");
    let sealed = boxed(b"moose.v1 vault-wrap device", &key, &plain);
    if let Some(told) = secrets::open_as_device(&to.device, &sealed) {
        assert_eq!(told.by, by.public());
        assert_eq!(told.key[..], bytes[..32]);
        // Sealed on by whom it was told, it is no word of the first one's.
        for other in people().iter().filter(|p| p.id() != to.id()) {
            let key = agreement_key(&other.device.public()).expect("a good key");
            let on = boxed(b"moose.v1 vault-wrap device", &key, &plain);
            assert!(secrets::open_as_device(&other.device, &on).is_none());
        }
    }
    sealed
}

/// `plain` sealed as the details of the device of `of`.
fn details(of: &Person, plain: &[u8]) -> Vec<u8> {
    let (label, device) = (b"moose.v1 device-details", of.device.public());
    let key = derived(of.secrets.newest().as_bytes(), label);
    let bound = [&label[..], device.as_bytes()].concat();
    let sealed = with_nonce(&key, &bound, plain);
    if let Some(read) = Details::open(&of.secrets, &device, &sealed) {
        let other = &people()[usize::from(of.id() == people()[0].id())];
        let others = Details::open(&of.secrets, &other.device.public(), &sealed);
        assert!(others.is_none(), "taken as another device's");
        assert!(Details::open(&other.secrets, &device, &sealed).is_none());
        let again = read.seal(&of.secrets, &device);
        let again = Details::open(&of.secrets, &device, &again).expect("it was sealed here");
        // Of a long name only the beginning is kept.
        assert!(read.label.starts_with(&again.label));
        assert!(again.label == read.label || again.label.len() > 20);
        let times = |d: &Details| (d.added_at, d.started_from);
        assert_eq!(times(&again), times(&read));
    }
    sealed
}

fn steps(from: u8, bytes: &[u8]) {
    let Ok(mut preview) = pb::InvitePreview::decode(bytes) else {
        return;
    };
    preview.names_steps.iter_mut().for_each(complete_step);
    if let Some((&n, text)) = preview.sealed_name.split_first() {
        let plain = padded(text, 64);
        preview.sealed_name = name(&names_key(n).0, Field::CommunityName, &plain);
    }
    let (key, _) = names_key(from);
    if names::open_name(&key, &preview.sealed_name, &preview.names_steps).is_some() {
        reached("name over steps");
    }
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
