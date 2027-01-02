//! For tests: who a key is signs with their first device, whose key is found
//! from theirs, and their documents list it.

use moose_core::community::{self, Hash, first_device};
use moose_core::identity::{Document, DocumentContent, issue_device_certificate, sign_document};
use moose_core::keys::{PublicKey, Purpose, Signer, SigningKey};
use moose_core::member;
use moose_proto::Message as _;
use moose_proto::v1::client_frame::Request;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, NamesKeyStep, RecoveryPublic, Signed};

use crate::names::names_keys::{Read, channel};
use crate::{Engine, Pending, Reply, decode_entry};

/// The certificate by which `who`'s document lists their first device.
pub(crate) fn first_certificate(who: &SigningKey) -> Signed {
    issue_device_certificate(who, first_device(who).public(), "Laptop", 1)
}

pub(crate) fn sign_entry(
    who: &SigningKey,
    sequence: u64,
    previous: Option<Hash>,
    at: u64,
    change: Change,
) -> Signed {
    sign_entry_with(who, sequence, previous, at, change, None, Vec::new())
}

pub(crate) fn sign_entry_with(
    who: &SigningKey,
    sequence: u64,
    previous: Option<Hash>,
    at: u64,
    change: Change,
    step: Option<NamesKeyStep>,
    bound: Vec<u8>,
) -> Signed {
    let signer = Signer {
        account: who.public(),
        device: &first_device(who),
    };
    community::sign_entry_with(signer, sequence, previous, at, change, step, bound)
}

pub(crate) fn sign_card(bot: &SigningKey, document: Signed) -> Signed {
    community::sign_card(&first_device(bot), document, "Weather", [7; 32], &[])
}

/// The document of the member key `member`, for somebody whose own is `of`.
pub(crate) fn member_document(
    member: &SigningKey,
    recovery: RecoveryPublic,
    of: &Document,
) -> Signed {
    let content = DocumentContent {
        recovery,
        address: member::address(&member.public()),
        display_name: String::new(),
        devices: vec![first_certificate(member)],
        revoked: vec![],
        version: of.version,
    };
    sign_document(member, &content)
}

/// The document of `e`'s person at `version`, listing `devices` and with
/// `revoked` taken off.
pub(crate) fn listing(
    e: &Engine,
    version: u64,
    devices: &[PublicKey],
    revoked: &[PublicKey],
) -> Signed {
    let who = &e.keys().identity;
    let mut body = pb::IdentityDocument::decode(e.keys().document.body.as_slice()).unwrap();
    let certificate = |d: &PublicKey| issue_device_certificate(who, *d, "Device", 1);
    body.devices = devices.iter().map(certificate).collect();
    body.revoked_devices = revoked.iter().map(|d| d.to_vec()).collect();
    body.version = version;
    who.sign(Purpose::IdentityDocument, body.encode_to_vec())
}

pub(crate) fn updates(document: Signed) -> Change {
    Change::UpdateIdentity(pb::UpdateIdentity {
        document: Some(document),
    })
}

fn submitted(r: &mut Read) -> Option<pb::CommunityEntry> {
    r.e.pump();
    let sent = r.requests().into_iter().find_map(|(_, q)| match q {
        Request::SubmitEntry(s) => s.entry,
        _ => None,
    })?;
    let entry = decode_entry(&sent);
    r.e.take_entry(&sent);
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        Reply::EntryAccepted(pb::EntryAccepted::default()),
    );
    entry
}

/// What a device signs counts from where the log lists it.
#[test]
fn a_device_the_log_doesnt_list_yet_puts_its_document_there_before_its_changes() {
    let mut r = Read::owned();
    let (me, mine) = (r.owner_key(), r.e.keys().device.public());
    let phone = SigningKey::generate().public();
    let others = listing(&r.e, 2, &[phone], &[]);
    r.e.keys_mut().document = listing(&r.e, 3, &[phone, mine], &[]);
    r.write(&me, updates(others), None);
    r.requests();
    let (now, before) = (r.e.now_ms(), r.log().channels.len());
    assert!(r.e.change(channel("plans"), now));
    let first = submitted(&mut r).expect("its document goes");
    assert!(matches!(first.change, Some(Change::UpdateIdentity(_))));
    let then = submitted(&mut r).expect("its change goes");
    assert!(matches!(then.change, Some(Change::CreateChannel(_))));
    for entry in [first, then] {
        assert_eq!(entry.author, me.public().to_vec());
        assert_eq!(entry.device, mine.to_vec());
    }
    assert_eq!(r.log().channels.len(), before + 1);
}

/// As what somebody else makes up: it stops no one.
#[test]
fn a_change_by_a_device_its_account_took_off_is_passed_over() {
    let mut r = Read::owned();
    let (me, mine) = (r.owner_key(), r.e.keys().device.public());
    let phone = SigningKey::generate();
    let both = [mine, phone.public()];
    let by_phone = |r: &Read, name: &str| {
        let signer = Signer {
            account: me.public(),
            device: &phone,
        };
        let c = r.log();
        let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
        community::sign_entry(signer, next, head, c.head_time, channel(name))
    };
    let early = by_phone(&r, "early");
    r.e.take_entry(&early);
    let with = listing(&r.e, 2, &both, &[]);
    r.write(&me, updates(with), None);
    let entry = by_phone(&r, "listed");
    r.e.take_entry(&entry);
    let without = listing(&r.e, 3, &both, &both[1..]);
    r.write(&me, updates(without), None);
    let (late, head) = (by_phone(&r, "late"), r.log().head_sequence);
    r.e.events_mut().clear();
    r.e.take_entry(&late);
    assert_eq!(r.log().head_sequence, head);
    assert!(r.e.events_mut().is_empty());
    r.write(&me, channel("after"), None);
    let named = |name: &str| r.log().channels.values().any(|c| c.name == name);
    let made = ["early", "listed", "late", "after"].map(named);
    assert_eq!(made, [false, true, false, true]);
}
