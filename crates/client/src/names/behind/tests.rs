use moose_core::community::sign_entry_with;
use moose_core::identity::{
    Document, RecoveryKey, issue_device_certificate, sign_rotation, verify_document,
};
use moose_core::keys::SigningKey;
use moose_core::secrets::Secrets;
use moose_proto::Message as _;
use moose_proto::v1::ErrorCode;

use super::*;
use crate::engine::tests::engine;
use crate::names::names_keys::{Read, channel, document_of};
use crate::{Engine, Event, Intent, Keys, Pending, Reply, Request, decode_entry, entry_hash};

fn person(who: &SigningKey, version: u64) -> Document {
    verify_document(&document_of(who, version)).unwrap()
}

/// What a text of `member`'s says where `who` is behind it.
pub(crate) fn says(who: &SigningKey, version: u64, member: &SigningKey) -> Vec<u8> {
    member::bound_profile(who, &person(who, version), member)
}

/// The same with a name of their own.
pub(crate) fn says_as(name: &str, who: &SigningKey, member: &SigningKey) -> Vec<u8> {
    member::bound_profile(who, &named(name, who), member)
}

pub(crate) fn named(name: &str, who: &SigningKey) -> Document {
    Document {
        display_name: name.into(),
        ..person(who, 1)
    }
}

/// The same of an app from before 0.18.
pub(crate) fn says_unbound(who: &SigningKey, version: u64, member: &SigningKey) -> Vec<u8> {
    member::profile(who, &person(who, version), &member.public())
}

pub(crate) fn commitment(member: &SigningKey, who: &SigningKey) -> Vec<u8> {
    let salt = member::salt(member);
    member::commitment(&salt, &member.public(), &who.public()).to_vec()
}

fn member_document(key: &SigningKey, of: &Document) -> pb::Signed {
    member::document(key, RecoveryKey::generate().public(), of)
}

/// A member who joins under a key of their own, as an app of 0.17.2 has them.
pub(crate) fn comes(r: &mut Read, key: &SigningKey) {
    comes_with(r, key, &RecoveryKey::generate());
}

pub(crate) fn comes_with(r: &mut Read, key: &SigningKey, recovery: &RecoveryKey) {
    joins(r, key, recovery, Vec::new());
}

/// One who joins with `bound` in the entry that does it.
fn joins(r: &mut Read, key: &SigningKey, recovery: &RecoveryKey, bound: Vec<u8>) {
    let code = SigningKey::generate().public().to_vec();
    let code_hash = moose_core::community::invite_code_hash(&code).to_vec();
    let invite = pb::CreateInvite {
        code_hash,
        // One for anybody can't stand where servers keep copies.
        invitee: key.public().to_vec(),
        ..Default::default()
    };
    let by = r.owner_key();
    r.write(&by, Change::CreateInvite(invite), None);
    let join = pb::Join {
        invite_code: code,
        identity_document: Some(member::document(
            key,
            recovery.public(),
            &person(&SigningKey::generate(), 1),
        )),
        ..Default::default()
    };
    let c = r.log();
    let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
    let entry = sign_entry_with(key, next, head, r.e.now(), Change::Join(join), None, bound);
    r.e.take_entry(&entry);
    assert_eq!(r.log().head_hash, entry_hash(&entry));
}

/// The entry by which `member` is bound to `who`, next in the log.
pub(crate) fn binding(r: &Read, member: &SigningKey, who: &SigningKey) -> pb::Signed {
    let c = r.log();
    let change = Change::BindIdentity(pb::BindIdentity {});
    let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
    let bound = commitment(member, who);
    sign_entry_with(member, next, head, r.e.now(), change, None, bound)
}

pub(crate) fn binds(r: &mut Read, member: &SigningKey, who: &SigningKey) {
    let entry = binding(r, member, who);
    let judged = r.log().clone().apply(&entry).map(|_| ());
    r.e.take_entry(&entry);
    let taken = r.log().head_hash == entry_hash(&entry);
    assert!(taken, "{judged:?}");
}

pub(crate) fn reads(e: &mut Engine, member: &SigningKey, plain: &[u8]) {
    let written = Written {
        server_time: e.now(),
        head: None,
    };
    e.offer_profile(&member.public(), plain, &[], &written);
}

/// A text from before 0.18: `who` sealed under the names key.
fn reads_old(
    e: &mut Engine,
    first: &names::NamesKey,
    member: &SigningKey,
    who: &SigningKey,
    written: &Written,
) {
    let sealed = names::seal(first, names::Field::Profile, &says_unbound(who, 5, member));
    e.offer_profile(&member.public(), &[], &sealed, written);
}

/// Who it is for certain, whether somebody may be using the key, and whether
/// any name is known.
pub(crate) fn seen(e: &Engine, member: &SigningKey) -> (Option<PublicKey>, bool, bool) {
    let member = member.public();
    let is = e.member_profile(&member).map(|p| p.identity_key);
    (is, e.doubted(&member), e.name_behind(&member).is_some())
}

/// `e` as a state of 0.17.2 brings it back, which has the profiles alone.
pub(crate) fn from_before(e: &Engine) -> Engine {
    let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
    state.behind_keys.clear();
    let mut before = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
    before.set_now(e.now());
    before.set_now_ms(e.now_ms());
    before
}

/// What `member` is called, as the page and the engine's own words have it.
pub(crate) fn shown(e: &Engine, member: &PublicKey) -> String {
    let Called { name, unsure } = e.called(member);
    let name = name.unwrap_or_else(|| "nobody".into());
    unsure.map_or(name.clone(), |u| format!("{name} ({})", u.words()))
}

fn restarted(r: &Read) -> Engine {
    Engine::restore(&r.e.snapshot(), "chat.example").unwrap()
}

pub(crate) fn people<const N: usize>() -> [SigningKey; N] {
    std::array::from_fn(|_| SigningKey::generate())
}

/// Whoever holds a stolen member key can sign what they like under it: only the
/// identity that the log binds the key to is the member, in whatever order an
/// app reads what is there.
#[test]
fn only_the_identity_the_log_binds_a_member_key_to_is_the_member() {
    for thief_first in [false, true] {
        let mut r = Read::joined();
        let [key, ada, eve] = people();
        comes(&mut r, &key);
        binds(&mut r, &key, &ada);
        if thief_first {
            reads(&mut r.e, &key, &says(&eve, 9, &key));
            // Nobody yet, and never by the other's name.
            assert_eq!(seen(&r.e, &key), (None, true, false));
        }
        reads(&mut r.e, &key, &says(&ada, 1, &key));
        let is = Some(ada.public());
        assert_eq!(seen(&r.e, &key), (is, thief_first, true));
        for _ in 0..20 {
            reads(&mut r.e, &key, &says(&SigningKey::generate(), 90, &key));
        }
        reads(&mut r.e, &key, &says_unbound(&eve, 99, &key));
        assert_eq!(seen(&r.e, &key), (is, true, true));
        // A second commitment changes nothing.
        binds(&mut r, &key, &eve);
        assert_eq!(seen(&r.e, &key), (is, true, true));
        assert_eq!(seen(&restarted(&r), &key), (is, true, true));
        assert!(r.e.former_behind(&key.public()).is_empty());
    }
}

/// Who took part before 0.18 is bound by nothing yet: only an app that had them
/// before is sure of them, and a second identity makes it uncertain for good.
#[test]
fn until_a_member_key_is_bound_nobody_is_certain_by_being_seen_first() {
    for right in [0, 1] {
        for had in [false, true] {
            let mut r = Read::joined();
            let key = SigningKey::generate();
            let both: [SigningKey; 2] = people();
            comes(&mut r, &key);
            reads(&mut r.e, &key, &says_unbound(&both[0], 1, &key));
            assert_eq!(seen(&r.e, &key), (None, false, true));
            assert!(r.e.unconfirmed(&key.public()));
            if had {
                r.e = from_before(&r.e);
                assert!(!r.e.unconfirmed(&key.public()));
            }
            let first = had.then(|| both[0].public());
            assert_eq!(seen(&r.e, &key), (first, false, true));
            assert_eq!(seen(&restarted(&r), &key), (first, false, true));
            reads(&mut r.e, &key, &says(&both[1], 1, &key));
            for e in [&r.e, &restarted(&r)] {
                assert_eq!(seen(e, &key), (None, true, had));
            }
            // The first's app of 0.18 writes, which binds nothing by itself.
            reads(&mut r.e, &key, &says(&both[0], 1, &key));
            assert_eq!(seen(&r.e, &key), (None, true, had));
            binds(&mut r, &key, &both[right]);
            for e in [&r.e, &restarted(&r)] {
                assert_eq!(seen(e, &key), (Some(both[right].public()), true, true));
            }
        }
    }
}

/// The key stays where it is sealed to a recovery key that is gone.
#[test]
fn signed_changes_of_keys_make_two_identities_behind_one_member_key_one_person() {
    for bound in [None, Some(0), Some(1)] {
        for newest_first in [false, true] {
            let mut r = Read::joined();
            let key = SigningKey::generate();
            let both: [SigningKey; 2] = people();
            comes(&mut r, &key);
            if let Some(to) = bound {
                binds(&mut r, &key, &both[to]);
            }
            let mut order = [0, 1];
            if newest_first {
                order.reverse();
            }
            for one in order {
                reads(&mut r.e, &key, &says(&both[one], one as u64 + 1, &key));
            }
            let member = key.public();
            assert!(r.e.doubted(&member), "{bound:?}");
            assert!(r.e.doubted_lately(&member) && !restarted(&r).doubted_lately(&member));
            let (held, others) = r.e.both_behind(&member).expect("two");
            let (held, other) = (held.identity_key, others[0].identity_key);
            assert_eq!(others.len(), 1);
            assert!(!r.e.settle_behind(&member, &held, &held, true));
            let newer = other == both[1].public();
            assert!(r.e.settle_behind(&member, &held, &other, newer));
            assert!(!r.e.settle_behind(&member, &held, &other, true), "once");
            let certain = bound.is_some().then(|| both[1].public());
            for mut e in [restarted(&r), r.e] {
                assert_eq!(seen(&e, &key), (certain, false, true), "{bound:?}");
                assert_eq!(e.former_behind(&member), [both[0].public()]);
                // What they wrote before says nothing against it.
                reads(&mut e, &key, &says(&both[0], 7, &key));
                assert_eq!(seen(&e, &key), (certain, false, true));
                reads(&mut e, &key, &says(&SigningKey::generate(), 7, &key));
                let named = bound.is_some();
                assert_eq!(seen(&e, &key), (certain, true, named));
            }
        }
    }
}

/// Somebody who changed keys twice while this app was closed is one person, and a
/// stranger among them stays one: neither takes the other's place.
#[test]
fn each_other_identity_is_kept_until_it_is_shown_to_be_the_members_own() {
    let mut r = Read::joined();
    let [key, ada, second, third, eve] = people();
    let member = key.public();
    comes(&mut r, &key);
    binds(&mut r, &key, &ada);
    for who in [&ada, &second, &eve, &third] {
        reads(&mut r.e, &key, &says(who, 1, &key));
    }
    r.e = restarted(&r);
    let (_, others) = r.e.both_behind(&member).unwrap();
    let others: Vec<_> = others.iter().map(|o| o.identity_key).collect();
    assert_eq!(others, [&second, &eve, &third].map(SigningKey::public));
    let settles = |r: &mut Read, held: &SigningKey, other: &SigningKey, newer| {
        r.e.settle_behind(&member, &held.public(), &other.public(), newer)
    };
    assert!(settles(&mut r, &ada, &third, true));
    assert!(settles(&mut r, &third, &second, false));
    assert_eq!(seen(&r.e, &key), (Some(third.public()), true, true));
    // One of many is no less somebody else for not being kept.
    for n in 0..9 {
        reads(&mut r.e, &key, &says(&SigningKey::generate(), n, &key));
    }
    r.e = restarted(&r);
    let (_, others) = r.e.both_behind(&member).unwrap();
    let others: Vec<_> = others.iter().map(|o| o.identity_key).collect();
    assert_eq!(others.len(), OTHERS_KEPT);
    for other in &others {
        assert!(r.e.settle_behind(&member, &third.public(), other, false));
    }
    assert_eq!(
        seen(&restarted(&r), &key),
        (Some(third.public()), true, true)
    );
}

/// Two changes of keys are asked about at once, each against who counted then, and
/// the answers come in any order. The newest counts in the end, and a verdict
/// against somebody who counts no more decides nothing.
#[test]
fn whichever_of_two_changes_of_keys_is_settled_first_the_newest_counts() {
    for newest_first in [false, true] {
        let mut r = Read::joined();
        let [key, ada, second, third] = people();
        let member = key.public();
        comes(&mut r, &key);
        binds(&mut r, &key, &ada);
        for who in [&ada, &second, &third] {
            reads(&mut r.e, &key, &says(who, 1, &key));
        }
        let (first, last) = match newest_first {
            true => (&third, &second),
            false => (&second, &third),
        };
        let settles = |r: &mut Read, held: &SigningKey, other: &SigningKey, newer| {
            r.e.settle_behind(&member, &held.public(), &other.public(), newer)
        };
        assert!(settles(&mut r, &ada, first, true));
        assert!(!settles(&mut r, &ada, last, true), "{newest_first}");
        // It is still open, between these two.
        let (held, others) = r.e.both_behind(&member).unwrap();
        assert_eq!(held.identity_key, first.public());
        let others: Vec<_> = others.iter().map(|o| o.identity_key).collect();
        assert_eq!(others, [last.public()]);
        assert!(settles(&mut r, first, last, !newest_first));
        r.e = restarted(&r);
        let newest = (Some(third.public()), false, true);
        assert_eq!(seen(&r.e, &key), newest, "{newest_first}");
        // What they write now is theirs, and no old text brings one back.
        for who in [&third, &second, &ada] {
            reads(&mut r.e, &key, &says(who, 2, &key));
        }
        assert_eq!(seen(&r.e, &key), newest, "{newest_first}");
    }
}

/// A text from before 0.18 has nothing to check it by. Where all that shows says
/// that it was written before the key was bound, it gives its name, which
/// isn't confirmed; one written since names nobody.
#[test]
fn a_text_that_cant_be_checked_gives_a_name_only_from_before_the_key_was_bound() {
    let [ada, eve] = people();
    let (unconfirmed, doubted) = ((None, false, true), (None, true, false));
    let shows = |e: &Engine, key: &SigningKey, what, of: &str| {
        let e = [e, &Engine::restore(&e.snapshot(), "chat.example").unwrap()].map(|e| {
            assert_eq!(seen(e, key), what, "{of}");
            e.unconfirmed(&key.public())
        });
        assert_eq!(e, [what == unconfirmed; 2], "{of}");
    };
    let read_first = |joined_bound: bool| {
        let mut r = Read::joined();
        let key = SigningKey::generate();
        if joined_bound {
            let bound = commitment(&key, &ada);
            joins(&mut r, &key, &RecoveryKey::generate(), bound);
        } else {
            comes(&mut r, &key);
        }
        let head = r.e.log().last().cloned().unwrap();
        r.e.advance_now(1_000);
        if !joined_bound {
            binds(&mut r, &key, &ada);
        }
        (r, key, head)
    };
    let (mut r, key, before) = read_first(false);
    let bound = r.e.log().last().cloned().unwrap();
    let at = r.e.now();
    // What the server's clock says, and what the sender signed.
    for (of, server_time, head, what) in [
        ("before", at - 900, Some(&before), unconfirmed),
        ("before, naming no entry", at - 900, None, unconfirmed),
        // The member's clock may be off by as much.
        ("clocks that differ", at + 300, Some(&before), unconfirmed),
        (
            "live, signed with an old entry",
            at + 301,
            Some(&before),
            doubted,
        ),
        (
            "said to be old, signed since",
            at - 900,
            Some(&bound),
            doubted,
        ),
        ("live", at + 301, Some(&bound), doubted),
    ] {
        for who in [&ada, &eve] {
            let mut e = restarted(&r);
            let written = Written { server_time, head };
            reads_old(&mut e, &r.first, &key, who, &written);
            shows(&e, &key, what, of);
            // One more of before changes nothing where one since was read.
            let early = Written {
                server_time: at - 900,
                head: Some(&before),
            };
            reads_old(&mut e, &r.first, &key, who, &early);
            shows(&e, &key, what, of);
            // The member's own of today says who they are.
            reads(&mut e, &key, &says(&ada, 6, &key));
            let other = who.public() != ada.public();
            assert_eq!(seen(&e, &key), (Some(ada.public()), other, true), "{of}");
            assert!(!e.unconfirmed(&key.public()));
            reads_old(&mut e, &r.first, &key, &ada, &early);
            assert_eq!(seen(&e, &key), (Some(ada.public()), other, true), "{of}");
        }
    }
    // Every app of today says more than this in its texts.
    let mut e = restarted(&r);
    reads(&mut e, &key, &says_unbound(&eve, 5, &key));
    shows(&e, &key, doubted, "without what opens the commitment");
    // Two of before contradict each other, in either order; and one since
    // puts the one of before in doubt.
    let early = Written {
        server_time: at - 900,
        head: Some(&before),
    };
    let live = Written {
        server_time: at + 900,
        head: Some(&bound),
    };
    for (one, other) in [(&early, &early), (&early, &live), (&live, &early)] {
        for (a, b) in [(&ada, &eve), (&eve, &ada)] {
            let mut e = restarted(&r);
            reads_old(&mut e, &r.first, &key, a, one);
            reads_old(&mut e, &r.first, &key, b, other);
            shows(&e, &key, doubted, "two of them");
        }
    }
    let first = r.first;
    reads_old(&mut r.e, &first, &key, &ada, &early);
    reads_old(&mut r.e, &first, &key, &ada, &live);
    shows(&r.e, &key, doubted, "the same name since");
    // Whose key was bound as it came never wrote one.
    let (mut r, key, head) = read_first(true);
    let written = Written {
        server_time: 1,
        head: Some(&head),
    };
    let first = r.first;
    reads_old(&mut r.e, &first, &key, &eve, &written);
    shows(&r.e, &key, doubted, "bound as they joined");
}

/// The day after the update: everybody's key is bound, few have written since,
/// and whoever is new, or has a new device, reads only what they wrote before.
#[test]
fn whoever_comes_after_the_update_is_warned_of_nobody() {
    let mut r = Read::joined();
    let members: [(SigningKey, SigningKey); 6] =
        std::array::from_fn(|_| (SigningKey::generate(), SigningKey::generate()));
    for (key, _) in &members {
        comes(&mut r, key);
    }
    let (sent, head) = (r.e.now(), r.e.log().last().cloned());
    // One who was here all along read it then.
    let texts = |e: &mut Engine, first: &names::NamesKey| {
        for (key, who) in &members {
            let written = Written {
                server_time: sent,
                head: head.as_ref(),
            };
            reads_old(e, first, key, who, &written);
        }
    };
    let mut there = restarted(&r);
    texts(&mut there, &r.first);
    there = from_before(&there);
    r.e.advance_now(86_400);
    for (key, who) in &members {
        let entry = binding(&r, key, who);
        r.e.take_entry(&entry);
        there.take_entry(&entry);
    }
    let mut new = restarted(&r);
    texts(&mut new, &r.first);
    for (key, who) in &members {
        assert_eq!(seen(&there, key), (Some(who.public()), false, true));
        assert!(!there.unconfirmed(&key.public()));
        assert_eq!(seen(&new, key), (None, false, true));
        assert!(new.unconfirmed(&key.public()));
        let name = |e: &Engine| e.name_behind(&key.public()).map(str::to_owned);
        assert_eq!(name(&new), name(&there));
    }
    // Each is confirmed by what they write next.
    let (key, who) = &members[0];
    reads(&mut new, key, &says(who, 1, key));
    assert_eq!(seen(&new, key), (Some(who.public()), false, true));
}

/// A person's own device knows who they are, whatever texts under their key
/// name and whatever the log binds it to.
#[test]
fn a_member_is_never_in_doubt_about_themselves() {
    let (mut r, me) = member();
    let [ada, later, eve] = people();
    binds(&mut r, &me, &eve);
    for who in [&ada, &later] {
        r.e.set_member_profile(says(who, 1, &me));
        assert_eq!(seen(&r.e, &me), (Some(who.public()), false, true));
        reads(&mut r.e, &me, &says(&eve, 9, &me));
        assert_eq!(seen(&r.e, &me), (Some(who.public()), false, true));
    }
}

/// An engine whose own member takes part under a member key, unbound as yet.
pub(crate) fn member() -> (Read, SigningKey) {
    let engine = engine();
    let me = SigningKey::from_seed(&engine.keys().identity.to_seed());
    let device = member::device_key(&me, &engine.keys().device.public());
    let keys = Keys {
        secrets: Secrets::first(me.to_seed()),
        certificate: issue_device_certificate(&me, device.public(), "", 0),
        document: member_document(&me, &verify_document(&engine.keys().document).unwrap()),
        identity: SigningKey::from_seed(&me.to_seed()),
        device,
    };
    let e = Engine::new(keys, "chat.example", Intent::SignIn).unwrap();
    (Read::member(e), me)
}

/// The entries sent once `ms` have passed.
fn after(r: &mut Read, ms: u64) -> Vec<pb::CommunityEntry> {
    let now = r.e.now_ms() + ms;
    r.e.tick(now);
    r.e.pump();
    let requests = r.requests().into_iter();
    let entries = requests.filter_map(|(_, request)| match request {
        Request::SubmitEntry(s) => decode_entry(&s.entry?),
        _ => None,
    });
    entries.collect()
}

fn refuses(r: &mut Read, code: ErrorCode) {
    r.e.events_mut().clear();
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        Reply::Error(pb::Error {
            code: code.into(),
            ..Default::default()
        }),
    );
    let failed = |e: &Event| matches!(e, Event::Failed { .. });
    assert!(!r.e.events().iter().any(failed), "{:?}", r.e.events());
}

fn accepts(r: &mut Read) {
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        Reply::EntryAccepted(pb::EntryAccepted::default()),
    );
}

fn is_binding(entries: &[pb::CommunityEntry], commitment: &[u8]) -> bool {
    matches!(entries, [e] if e.identity_commitment == commitment
        && matches!(e.change, Some(Change::BindIdentity(_))))
}

#[test]
fn an_app_binds_its_members_key_once_and_not_all_at_the_same_time() {
    let mut times = std::collections::BTreeSet::new();
    for _ in 0..12 {
        let (mut r, me) = member();
        let who = SigningKey::generate();
        r.e.set_member_profile(says(&who, 1, &me));
        let at = r.e.binding_wakeup().expect("it is planned") - r.e.now_ms();
        assert!(at < BIND_WITHIN_MS);
        times.insert(at / 1_000);
        if at > 0 {
            assert_eq!(after(&mut r, at - 1), []);
        }
        assert!(is_binding(&after(&mut r, 1), &commitment(&me, &who)));
        accepts(&mut r);
        assert_eq!(r.log().bound.len(), 1);
        for _ in 0..5 {
            r.e.disconnected();
            r.e.set_signed_in(true);
            r.e.plan_binding();
            assert_eq!(r.e.binding_wakeup(), None);
            assert_eq!(after(&mut r, DAY_MS), []);
        }
    }
    assert!(times.len() > 6, "{times:?}");
}

#[test]
fn a_refused_binding_waits_an_hour_then_longer_and_nobody_is_told() {
    let (mut r, me) = member();
    let who = SigningKey::generate();
    r.e.set_member_profile(says(&who, 1, &me));
    let mut wait = BIND_WITHIN_MS;
    for n in 0..8 {
        assert!(is_binding(&after(&mut r, wait), &commitment(&me, &who)));
        refuses(&mut r, ErrorCode::NotPermitted);
        // Another connection doesn't shorten it.
        r.e.disconnected();
        r.e.set_signed_in(true);
        r.e.plan_binding();
        let least = (BIND_AGAIN_MS << n.min(5)).min(DAY_MS);
        assert_eq!(after(&mut r, least - 1), [], "{n}");
        wait = BIND_WITHIN_MS + 1;
    }
}

/// Another entry landed first: it reads the log again, and has all of it.
fn catches_up(r: &mut Read) {
    let head = pb::Head {
        sequence: r.log().head_sequence,
        hash: r.log().head_hash.to_vec(),
        ..Default::default()
    };
    let entries = pb::Entries {
        entries: vec![],
        head: Some(head),
    };
    r.answer(|p| matches!(p, Pending::Entries), Reply::Entries(entries));
}

#[test]
fn a_binding_that_met_another_entry_or_lost_its_answer_goes_again_soon() {
    let (mut r, me) = member();
    let who = SigningKey::generate();
    r.e.set_member_profile(says(&who, 1, &me));
    assert_eq!(after(&mut r, BIND_WITHIN_MS).len(), 1);
    refuses(&mut r, ErrorCode::StaleHead);
    catches_up(&mut r);
    let again = after(&mut r, BIND_WITHIN_MS);
    assert!(is_binding(&again, &commitment(&me, &who)));
    r.e.disconnected();
    r.e.set_signed_in(true);
    assert_eq!(r.e.changes_waiting(), 0);
    r.e.plan_binding();
    let again = after(&mut r, BIND_WITHIN_MS);
    assert!(is_binding(&again, &commitment(&me, &who)));
}

#[test]
fn any_entry_a_member_writes_binds_their_key_and_none_follows() {
    let (mut r, me) = member();
    let who = SigningKey::generate();
    r.e.set_member_profile(says(&who, 1, &me));
    let nickname = Change::SetNickname(pb::SetNickname {
        member: me.public().to_vec(),
        nickname: "Bee".into(),
        ..Default::default()
    });
    let now = r.e.now_ms();
    assert!(r.e.change(nickname, now));
    let entries = after(&mut r, 1);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].identity_commitment, commitment(&me, &who));
    accepts(&mut r);
    assert_eq!(after(&mut r, BIND_WITHIN_MS), []);
    // Nor do later ones carry it.
    let nickname = Change::SetNickname(pb::SetNickname {
        member: me.public().to_vec(),
        nickname: "Bea".into(),
        ..Default::default()
    });
    let now = r.e.now_ms();
    assert!(r.e.change(nickname, now));
    assert!(after(&mut r, 1)[0].identity_commitment.is_empty());
}

#[test]
fn no_app_binds_a_key_where_its_member_may_not_write_or_seems_offline() {
    type Alter = fn(&mut Read);
    let alter: [(&str, Alter); 4] = [
        ("appears offline", |r| r.e.seem_offline()),
        ("another log than the server's", |r| r.e.found_to_differ()),
        ("not signed in", |r| r.e.set_signed_in(false)),
        ("no member", |r| r.e.set_member(false)),
    ];
    for (what, change) in alter {
        let (mut r, me) = member();
        r.e.set_member_profile(says(&SigningKey::generate(), 1, &me));
        change(&mut r);
        for _ in 0..3 {
            assert_eq!(after(&mut r, BIND_WITHIN_MS), [], "{what}");
        }
    }
    // One who takes part under their identity has nothing to bind.
    let mut r = Read::joined();
    r.e.plan_binding();
    assert_eq!(r.e.binding_wakeup(), None);
}

/// Whoever appears offline and says something is there for all to see, so that is
/// when their key is bound: nothing else would do it. What the app sends by
/// itself shows nobody anything.
#[test]
fn an_app_binds_the_key_of_one_who_appears_offline_as_they_write_and_not_before() {
    let text = |r: &mut Read| r.e.send_text(r.channel, "hello", r.e.now_ms());
    let reaction = |quiet: bool| {
        move |r: &mut Read| {
            let kind = pb::content::Kind::Reaction(pb::Reaction {
                target: 7,
                target_ref: vec![1; 16],
                emoji: "👋".into(),
                ..Default::default()
            });
            let content = pb::Content { kind: Some(kind) };
            let now = r.e.now_ms();
            if quiet {
                r.e.send_quietly(r.channel, content, now);
            } else {
                r.e.send_content(r.channel, content, None, now);
            }
        }
    };
    let taken = |r: &mut Read, send: &dyn Fn(&mut Read), id: u64| {
        send(r);
        let head = r.log().head_sequence;
        r.send_queued(head).expect("it goes out");
        r.accept(id, r.e.now());
    };
    let offline = || {
        let (mut r, me) = member();
        let who = SigningKey::generate();
        r.e.set_member_profile(says(&who, 1, &me));
        r.e.seem_offline();
        for _ in 0..3 {
            assert_eq!(after(&mut r, BIND_WITHIN_MS), []);
        }
        (r, commitment(&me, &who))
    };
    for (what, send) in [
        ("a text", &text as &dyn Fn(&mut Read)),
        ("a reaction", &reaction(false)),
    ] {
        let (mut r, bound) = offline();
        taken(&mut r, send, 50);
        assert!(
            is_binding(&after(&mut r, BIND_AGAIN_WITHIN_MS), &bound),
            "{what}"
        );
        // Refused, it waits its hour, whatever they write meanwhile, and goes
        // with what they write after it.
        refuses(&mut r, ErrorCode::NotPermitted);
        taken(&mut r, send, 51);
        assert_eq!(after(&mut r, BIND_AGAIN_WITHIN_MS), [], "{what}");
        for _ in 0..9 {
            assert_eq!(after(&mut r, BIND_WITHIN_MS), [], "{what}");
        }
        taken(&mut r, send, 52);
        assert!(
            is_binding(&after(&mut r, BIND_AGAIN_WITHIN_MS), &bound),
            "{what}"
        );
        // Another entry landed first: it goes again as soon.
        refuses(&mut r, ErrorCode::StaleHead);
        let soon = r.e.now_ms() + BIND_AGAIN_WITHIN_MS;
        assert!(r.e.bind_at().is_some_and(|at| at <= soon), "{what}");
    }
    let (mut r, _) = offline();
    taken(&mut r, &reaction(true), 50);
    for _ in 0..3 {
        assert_eq!(after(&mut r, BIND_WITHIN_MS), [], "by itself");
    }
    // Nor does the app look every few seconds whether they still do, where
    // another server took over and the key is to be bound soon.
    let c = r.e.community_mut().as_mut().unwrap();
    c.failover_base = Some(std::sync::Arc::new(c.clone()));
    r.e.plan_binding();
    let (until, mut looks) = (r.e.now_ms() + 3_600_000, 0);
    while let Some(at) = r.e.binding_wakeup().filter(|at| *at < until) {
        let wait = at - r.e.now_ms();
        assert_eq!(after(&mut r, wait), []);
        looks += 1;
    }
    assert!((1..60).contains(&looks), "{looks}");
}

fn shows_to_all_but(channel: Id, who: &SigningKey, hides: bool) -> Change {
    let view = moose_core::permissions::Permissions::VIEW_CHANNEL.0;
    let member = who.public().to_vec();
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(pb::set_overwrite::Subject::Member(member)),
        allow: 0,
        deny: if hides { view } else { 0 },
    })
}

fn sends(r: &mut Read, channel: Id, id: u64) {
    let public = std::mem::replace(&mut r.channel, channel);
    r.e.send_text(channel, "hello", r.e.now_ms());
    let head = r.log().head_sequence;
    r.send_queued(head).expect("it goes out");
    r.accept(id, r.e.now());
    r.channel = public;
}

/// The log is open to every member: an entry that follows a text shows whoever
/// can't see the text that its author is there, and when.
#[test]
fn what_not_every_member_can_see_binds_nobodys_key() {
    let offline = || {
        let (mut r, me) = member();
        let [who, other] = people();
        r.admit(&other);
        let by = r.owner_key();
        r.write(&by, channel("staff"), None);
        let staff = r.log().head_sequence;
        r.write(&by, shows_to_all_but(staff, &other, true), None);
        r.e.set_member_profile(says(&who, 1, &me));
        r.e.seem_offline();
        assert_eq!(after(&mut r, BIND_WITHIN_MS), []);
        (r, staff, other, commitment(&me, &who))
    };
    let stays_unbound = |r: &mut Read, what: &str| {
        for _ in 0..3 {
            assert_eq!(after(r, BIND_AGAIN_WITHIN_MS), [], "{what}");
        }
        for _ in 0..3 {
            assert_eq!(after(r, BIND_WITHIN_MS), [], "{what}");
        }
    };
    let (mut r, staff, _, bound) = offline();
    sends(&mut r, staff, 50);
    stays_unbound(&mut r, "a private channel");
    // One that everybody sees counts, whatever else they write.
    let public = r.channel;
    sends(&mut r, public, 51);
    sends(&mut r, staff, 52);
    assert!(is_binding(&after(&mut r, BIND_AGAIN_WITHIN_MS), &bound));

    // By the time the entry would go, not everybody sees it any more.
    type Happens = fn(&mut Read, &SigningKey);
    let meanwhile: [(&str, Happens); 2] = [
        ("the channel was closed to one", |r, other| {
            let by = r.owner_key();
            let change = shows_to_all_but(r.channel, other, true);
            r.write(&by, change, None);
        }),
        ("somebody came", |r, _| r.admit(&SigningKey::generate())),
    ];
    for (what, happens) in meanwhile {
        let (mut r, _, other, _) = offline();
        let public = r.channel;
        sends(&mut r, public, 50);
        assert!(r.e.may_bind(), "{what}");
        happens(&mut r, &other);
        stays_unbound(&mut r, what);
        // The same with the entry met by another, which it then goes after.
        let (mut r, _, other, bound) = offline();
        let public = r.channel;
        sends(&mut r, public, 50);
        assert!(is_binding(&after(&mut r, BIND_AGAIN_WITHIN_MS), &bound));
        refuses(&mut r, ErrorCode::StaleHead);
        happens(&mut r, &other);
        catches_up(&mut r);
        stays_unbound(&mut r, what);
    }
}

/// Else a server could tell from an entry that follows a text whose that is, of
/// everybody who writes as they come.
#[test]
fn what_is_written_before_it_is_known_whether_one_appears_offline_waits_for_that() {
    let undecided = || {
        let (mut r, me) = member();
        let who = SigningKey::generate();
        r.e.set_member_profile(says(&who, 1, &me));
        // No time drawn gets in between.
        r.e.set_bind_at(Some(r.e.now_ms() + BIND_WITHIN_MS));
        r.e.seem_undecided();
        let public = r.channel;
        sends(&mut r, public, 50);
        (r, commitment(&me, &who))
    };
    let (mut r, _) = undecided();
    let drawn = r.e.bind_at();
    for _ in 0..3 {
        assert_eq!(after(&mut r, crate::presence::UNDECIDED_MS), []);
    }
    assert_eq!((r.e.appears_offline(), r.e.bind_at()), (Some(false), drawn));

    let (mut r, bound) = undecided();
    assert_eq!(after(&mut r, 1_000), []);
    assert_eq!(r.e.bind_at(), drawn_far(&r));
    r.e.seem_offline();
    // It is looked at with the next tick, and binds within seconds.
    let mut sent = after(&mut r, 1);
    sent.extend(after(&mut r, BIND_AGAIN_WITHIN_MS));
    assert!(is_binding(&sent, &bound));
}

/// Still the time that [`BIND_WITHIN_MS`] gave.
fn drawn_far(r: &Read) -> Option<u64> {
    r.e.bind_at()
        .filter(|at| *at > r.e.now_ms() + BIND_AGAIN_WITHIN_MS)
}

/// A ban holds for a member key, so none is dropped on leaving.
#[test]
fn a_key_that_left_and_came_back_is_still_the_same_persons() {
    let mut r = Read::joined();
    let [key, ada, eve] = people();
    comes(&mut r, &key);
    binds(&mut r, &key, &ada);
    r.write(&key, Change::Leave(pb::Leave {}), None);
    let by = r.owner_key();
    r.write(&by, channel("later"), None);
    comes(&mut r, &key);
    binds(&mut r, &key, &eve);
    reads(&mut r.e, &key, &says(&ada, 1, &key));
    assert_eq!(seen(&r.e, &key), (Some(ada.public()), false, true));
}

/// Changing keys is the way out for everybody: it brings a new member key, bound
/// as it comes, and the old one is worth nothing any more. Leaving and coming
/// back with the same key changes nothing.
#[test]
fn a_doubt_ends_for_everybody_as_the_member_changes_their_keys_and_not_as_they_leave() {
    for thief_bound_it in [false, true] {
        let mut r = Read::joined();
        let [key, ada, eve, fresh, later] = people();
        let recovery = RecoveryKey::generate();
        comes_with(&mut r, &key, &recovery);
        binds(&mut r, &key, if thief_bound_it { &eve } else { &ada });
        for (who, version) in [(&ada, 1), (&eve, 2)] {
            reads(&mut r.e, &key, &says(who, version, &key));
        }
        assert!(r.e.doubted(&key.public()));
        r.write(&key, Change::Leave(pb::Leave {}), None);
        comes_with(&mut r, &key, &recovery);
        assert!(r.e.doubted(&key.public()), "{thief_bound_it}");

        let rotation = pb::RotateIdentity {
            statement: Some(sign_rotation(&recovery, key.public(), fresh.public(), 2)),
            new_document: Some(member::document(
                &fresh,
                recovery.public(),
                &person(&later, 2),
            )),
        };
        let c = r.log();
        let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
        let change = Change::RotateIdentity(rotation);
        let bound = commitment(&fresh, &later);
        let entry = sign_entry_with(&fresh, next, head, r.e.now(), change, None, bound);
        r.e.take_entry(&entry);
        assert_eq!(r.log().head_hash, entry_hash(&entry));
        let members = &r.log().members;
        assert!(members.contains_key(&fresh.public()) && !members.contains_key(&key.public()));
        assert!(!r.e.doubted(&fresh.public()), "nothing read yet");

        // Everybody there, after a start, and one who comes only now.
        let mut newcomer = r.beside(engine());
        newcomer.e.set_community(r.e.community().cloned());
        for mut e in [restarted(&r), newcomer.e] {
            reads(&mut e, &fresh, &says(&later, 2, &fresh));
            assert_eq!(seen(&e, &fresh), (Some(later.public()), false, true));
            // Who still has the old one can't bind the new one.
            assert_eq!(
                e.community().unwrap().bound[&fresh.public()].to_vec(),
                commitment(&fresh, &later)
            );
        }
    }
}

/// The member is told, who alone can end it, and nobody else is: not for an
/// identity they had themselves.
#[test]
fn a_member_learns_that_somebody_else_may_be_using_their_key() {
    let [ada, eve, before] = people();
    let told = |bound: Option<&SigningKey>, text: Option<Vec<u8>>, me: SigningKey, mut r: Read| {
        r.e.set_own_former(vec![before.public()]);
        r.e.set_member_profile(says(&ada, 3, &me));
        assert!(!r.e.own_key_taken());
        if let Some(who) = bound {
            binds(&mut r, &me, who);
        }
        if let Some(text) = text {
            reads(&mut r.e, &me, &text);
        }
        r.e.own_key_taken()
    };
    for (who, is) in [(&ada, false), (&before, false), (&eve, true)] {
        let (r, me) = member();
        assert_eq!(told(Some(who), None, me, r), is);
        let (r, me) = member();
        let text = says(who, 1, &me);
        assert_eq!(told(Some(&ada), Some(text), me, r), is);
        // One from before 0.18 may be of keys they had then.
        let (r, me) = member();
        let text = says_unbound(who, 1, &me);
        assert!(!told(Some(&ada), Some(text), me, r));
    }
    // Other keys of their own under the one that has to stay mend nothing.
    let (mut r, me) = member();
    r.e.set_member_profile(says(&ada, 1, &me));
    for who in [&eve, &before] {
        reads(&mut r.e, &me, &says(who, 1, &me));
    }
    r.e.set_own_former(vec![ada.public(), before.public()]);
    r.e.set_member_profile(says(&SigningKey::generate(), 2, &me));
    assert!(r.e.own_key_taken());
    // Nor did somebody else have it where all of them were theirs.
    r.e.set_own_former([&ada, &before, &eve].map(SigningKey::public).to_vec());
    assert!(!r.e.own_key_taken());
    // Whoever was there before their own app said who they are is somebody else.
    let (mut r, me) = member();
    reads(&mut r.e, &me, &says(&eve, 1, &me));
    r.e.set_member_profile(says(&ada, 1, &me));
    assert!(r.e.own_key_taken());
    // Under their identity itself there is nothing to take.
    assert!(!Read::joined().e.own_key_taken());
    // It lasts past a start, and other people's keys say nothing of it.
    let (mut r, me) = member();
    r.e.set_member_profile(says(&ada, 1, &me));
    let other = SigningKey::generate();
    comes(&mut r, &other);
    binds(&mut r, &other, &ada);
    reads(&mut r.e, &other, &says(&eve, 1, &other));
    assert!(!r.e.own_key_taken());
    reads(&mut r.e, &me, &says(&eve, 1, &me));
    let mut again = restarted(&r);
    again.keys_mut().identity = SigningKey::from_seed(&me.to_seed());
    again.set_member(true);
    again.set_member_profile(says(&ada, 1, &me));
    assert!(again.own_key_taken());
}
