//! What is sealed under a key or to one: names, profiles, a vault and its
//! wrappings, a device lock, a link between devices, files.

use std::sync::OnceLock;

use moose_identity::account::VaultKey;
use moose_identity::address::Address;
use moose_log::community::Community;
use moose_identity::helpers::{self, HelperSet};
use moose_crypto::keys::Purpose;
use moose_e2ee::names::{self, Field, KeyId, NamesKey, NamesKeys};
use moose_e2ee::status::Status;
use moose_e2ee::{attachment, status};
use moose_identity::{device_lock, link, member};
use moose_proto::Message;
use moose_proto::v1 as pb;

use crate::log::{COMMUNITY, complete_step, start};
use crate::patch::patched;
use crate::people::{self, PEOPLE, Person, people};
use crate::reach::reached;
use crate::records::Records;
use crate::sealing::{boxed, public, with_nonce};

const KEY: [u8; 32] = [21; 32];
const FIELDS: [Field; 12] = [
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
    Field::TagName,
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
/// What a member says of themselves, by the member the tag names.
pub const STATUS: u8 = 10;
/// An invite's preview: the community's name, sealed under the names key its
/// first byte means, and the steps back to that from the one the tag means.
pub const STEPS: u8 = 11;
/// Friends who can give an account back: changes to what its home and they
/// pass on, or what one of them passes on of their own.
pub const HELPERS: u8 = 12;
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
            HELPERS if choice % 2 == 0 => helpers_changed(bytes),
            HELPERS => helper_lies(choice, bytes),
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
                let all: Vec<_> = (0..5).map(|slot| (slot, bytes.to_vec())).collect();
                assert!(give_back(&all, bytes).is_none(), "made up from nothing");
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
        Field::TagName => b"moose.v1 name tag",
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
    status::open(log, names_keys(), &who.key.public(), sealed)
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

/// An account's four friends, what each passes on to a request, and what the
/// account's home keeps.
struct Helped {
    set: HelperSet,
    passed: Vec<Vec<u8>>,
}

/// What the person's code ties to the request.
const TIE: [u8; 32] = [41; 32];
/// The request's one-time key.
const REQUEST: [u8; 32] = [42; 32];

fn helped_at() -> Address {
    Address::parse("someone@home.example").expect("an address")
}

fn helped() -> &'static Helped {
    static HELPED: OnceLock<Helped> = OnceLock::new();
    HELPED.get_or_init(|| {
        let owner = &people()[0];
        let friends: Vec<_> = people()[1..5].iter().map(|p| p.key.public()).collect();
        let set = HelperSet::make(&owner.key, &helped_at(), &friends, &owner.recovery)
            .expect("four friends are enough");
        let passed = (0..4)
            .map(|slot| pass_on(&set, slot, &set.slots[slot].share).expect("their own share"))
            .collect();
        Helped { set, passed }
    })
}

fn pass_on(set: &HelperSet, slot: usize, share: &[u8]) -> Option<Vec<u8>> {
    let (own, owner) = (&people()[1 + slot].key, people()[0].key.public());
    let (at, to) = (helped_at(), public(&REQUEST));
    helpers::pass_on(own, &owner, &at, &set.id, slot as u8, share, &TIE, &to).ok()
}

/// Whether the device that asked gets the account of it, which is never
/// another one than its person's.
fn give_back(passed: &[(u8, Vec<u8>)], boxes: &[u8]) -> Option<()> {
    let id = &helped().set.id;
    let back = helpers::give_back(&REQUEST, &helped_at(), id, &TIE, passed, boxes);
    let (recovery, owner) = back.ok()?;
    assert_eq!(recovery.public(), people()[0].recovery.public());
    assert_eq!(owner, people()[0].key.public(), "another's account");
    Some(())
}

/// What the home keeps and passes on, changed: each part opens as it was made
/// or not at all.
fn helpers_changed(patches: &[u8]) {
    let Helped { set, passed } = helped();
    let (answer, share) = (&set.slots[0].answer, &set.slots[0].share);
    let parts = [
        answer, share, &passed[0], &passed[1], &passed[2], &set.boxes,
    ];
    let whole = parts.map(|p| &p[..]).concat();
    let changed = patched(&whole, patches);
    let mut rest = &changed[..];
    let [answer_now, share_now, one, two, three, boxes] = parts.map(|part| {
        let (now, after) = rest.split_at(part.len().min(rest.len()));
        rest = after;
        now
    });
    let own = &people()[1].key;
    if helpers::open_answer(own, &helped_at(), &set.id, 0, answer_now).is_ok() {
        assert_eq!(answer_now, answer, "a changed answer key opened");
        reached("answer key");
    }
    if pass_on(set, 0, share_now).is_some() {
        assert_eq!(share_now, share, "a changed share opened");
        reached("share passed on");
    }
    let now = [one, two, three].map(<[u8]>::to_vec);
    let same = now[..] == passed[..3];
    let now: Vec<_> = (0..).zip(now).collect();
    if give_back(&now, boxes).is_some() {
        assert!(same, "a changed share gave the account");
        reached("given back");
    }
}

/// Friends who were told the code pass on whatever they like, one of them
/// beside three who help, or all of them.
fn helper_lies(choice: usize, bytes: &[u8]) {
    let Helped { set, passed } = helped();
    let lie = |slot: u8| {
        let mut label = b"moose.v1 helper-pass".to_vec();
        label.extend_from_slice(&set.id);
        label.push(slot);
        label.extend_from_slice(helped_at().to_string().as_bytes());
        label.push(0);
        label.extend_from_slice(&TIE);
        (slot, boxed(&label, &public(&REQUEST), bytes))
    };
    let mut all: Vec<_> = (0..).zip(passed.iter().cloned()).collect();
    let liar = choice / 2 % all.len();
    all[liar] = lie(liar as u8);
    let back = give_back(&all, &set.boxes);
    back.expect("three who help are enough, whatever the fourth does");
    reached("given back");
    // A share they made up is none that the boxes were sealed with.
    let made_up: Vec<_> = (0..4).map(lie).collect();
    assert!(give_back(&made_up, &set.boxes).is_none(), "made up");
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
