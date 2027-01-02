//! For tests: what people sign with their own device, and an engine's own
//! account as a person who can go on with it.

use std::sync::Arc;

use moose_core::chain::AccountState;
use moose_core::community::{self, Community, Hash};
use moose_core::keys::{PublicKey, SigningKey};
use moose_core::testing::Person;
use moose_proto::v1::client_frame::Request;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, NamesKeyStep, Signed};

use crate::names::names_keys::{Read, channel};
use crate::{Engine, Keys, Pending, Reply, decode_entry};

pub(crate) fn sign_entry(
    who: &Person,
    sequence: u64,
    previous: Option<Hash>,
    at: u64,
    change: Change,
) -> Signed {
    sign_entry_with(who, sequence, previous, at, change, None)
}

pub(crate) fn sign_entry_with(
    who: &Person,
    sequence: u64,
    previous: Option<Hash>,
    at: u64,
    change: Change,
    step: Option<NamesKeyStep>,
) -> Signed {
    community::sign_entry_with(who.signer(), sequence, previous, at, change, step)
}

/// `change` by `who` at `at`, next in `c`, approved by their password where the
/// log asks for that.
pub(crate) fn sign_on(
    c: &mut Community,
    who: &Person,
    at: u64,
    change: Change,
    step: Option<NamesKeyStep>,
) -> Signed {
    let asks = c.would_need_second(&who.id(), &change, at);
    let way = asks.then_some((&who.password, &c.root_hash));
    let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
    community::sign_approved(who.signer(), way, next, head, at, change, step)
}

pub(crate) fn sign_card(bot: &Person) -> Signed {
    let steps = bot.state.signed();
    community::sign_card(&bot.device, steps, "Weather", [7; 32], &[])
}

/// What an app on `who`'s device holds.
pub(crate) fn keys_of(who: &Person) -> Keys {
    let who = who.clone();
    Keys {
        secrets: who.secrets,
        device: who.device,
        account: Arc::new(who.state),
    }
}

/// The saved state of an app on `who`'s device that holds `log`.
pub(crate) fn saved(who: &Person, log: Vec<Signed>) -> pb::ClientState {
    pb::ClientState {
        secrets: who.secrets.to_bytes().to_vec(),
        device_seed: who.device.to_seed().to_vec(),
        account: Some(who.state.to_proto(0)),
        log,
        ..Default::default()
    }
}

/// Whoever `e` is the app of. Their password and recovery key are made up: a
/// test that renews the account keeps the person it made the engine of.
pub(crate) fn me_of(e: &Engine) -> Person {
    let mut me = Person::new();
    me.device = SigningKey::from_seed(&e.keys().device.to_seed());
    me.secrets = e.keys().secrets.clone();
    me.state = AccountState::clone(e.account());
    me.at = me.state.made_at();
    me
}

/// `e`'s own account goes as far as `who` took it, unknown to any log.
pub(crate) fn goes_to(e: &mut Engine, who: &Person) {
    e.keys_mut().account = Arc::new(who.state.clone());
}

/// `e`'s device lets in another, which no log knows of.
pub(crate) fn lets_in(e: &mut Engine) -> PublicKey {
    let mut me = me_of(e);
    let phone = me.add_device().public();
    goes_to(e, &me);
    phone
}

/// The entry by which `c` learns what it lacks of `who`'s account.
pub(crate) fn steps_for(c: &Community, who: &Person) -> Change {
    let there = c.account(&who.id()).expect("they were here");
    Change::Account(
        who.state
            .to_proto(crate::accounts::common(there, &who.state)),
    )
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

/// The password was changed a moment ago and the log doesn't know it yet: the
/// steps go there before what it approves.
#[test]
fn a_new_password_hands_the_community_over_at_once() {
    let mut r = Read::owned();
    let (mut me, eve, now) = (r.owner_key(), Person::new(), r.e.now_ms());
    r.admit(&eve);
    r.requests();
    me.renew(&[]);
    goes_to(&mut r.e, &me);
    let offer = moose_core::community::offer_to(&eve.id());
    assert!(r.e.takes_approval(&offer));
    let way = SigningKey::from_seed(&me.password.to_seed());
    assert!(r.e.change_approved(offer.clone(), way, now, false));
    let first = submitted(&mut r).expect("its steps go");
    assert!(matches!(first.change, Some(Change::Account(_))));
    assert!(first.approver.is_empty());
    let then = submitted(&mut r).expect("the offer goes");
    assert_eq!(then.change, Some(offer));
    assert_eq!(then.approver, me.password.public().to_vec());
    assert_eq!(r.log().offered_to, Some(eve.id()));
}

/// What a device signs counts from where the log lists it. A phone let it in,
/// and nobody told this log.
#[test]
fn a_device_the_log_doesnt_list_yet_puts_its_steps_there_before_its_changes() {
    let mut r = Read::owned();
    let mut me = r.owner_key();
    let new = me.add_device();
    let mut keys = keys_of(&me);
    keys.device = SigningKey::from_seed(&new.to_seed());
    let state = pb::ClientState {
        device_seed: new.to_seed().to_vec(),
        ..saved(&me, r.e.log().to_vec())
    };
    let (first_key, now) = (r.first, r.e.now_ms());
    r.e = crate::engine::tests::restored(&state);
    r.e.offer_names_key(first_key);
    r.e.set_time(now);
    r.requests();
    let before = r.log().channels.len();
    assert!(r.e.change(channel("plans"), now));
    let first = submitted(&mut r).expect("its steps go");
    assert!(matches!(first.change, Some(Change::Account(_))));
    let then = submitted(&mut r).expect("its change goes");
    assert!(matches!(then.change, Some(Change::CreateChannel(_))));
    for entry in [first, then] {
        assert_eq!(entry.author, me.id().to_vec());
        assert_eq!(entry.device, new.public().to_vec());
    }
    assert_eq!(r.log().channels.len(), before + 1);
}

/// As what somebody else makes up: it stops no one.
#[test]
fn a_change_by_a_device_its_account_took_off_is_passed_over() {
    let mut r = Read::owned();
    let mut me = r.owner_key();
    let phone = SigningKey::generate();
    let by_phone = |r: &Read, name: &str| {
        let c = r.log();
        let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
        let signer = r.owner_key();
        community::sign_entry(signer.by(&phone), next, head, c.head_time, channel(name))
    };
    let early = by_phone(&r, "early");
    r.e.take_entry(&early);
    me.let_in(&phone);
    let change = steps_for(r.log(), &me);
    r.write(&me, change, None);
    let entry = by_phone(&r, "listed");
    r.e.take_entry(&entry);
    me.remove(&phone.public());
    let change = steps_for(r.log(), &me);
    r.write(&me, change, None);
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
