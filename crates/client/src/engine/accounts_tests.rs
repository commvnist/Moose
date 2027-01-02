//! Accounts' chains as they reach the engine from the app, the server and the
//! log: what is taken, what is told, and what goes on to whom.

use moose_core::chain::CLOCK_SLACK;
use moose_core::community::{Community, entry_hash};
use moose_core::testing::Person;
use moose_proto::v1::event::Event as E;

use crate::accounts::Accounts;
use crate::engine::tests::{engine_of, restored};
use crate::names::names_keys::Read;
use crate::signing::{sign_entry, steps_for};
use crate::*;

/// A member, signed in, and the person whose app it is.
fn member() -> (Read, Person) {
    let me = Person::new();
    let mut r = Read::member(engine_of(&me));
    r.requests();
    r.e.events_mut().clear();
    (r, me)
}

fn steps(who: &Person, skip: usize) -> pb::Account {
    who.state.to_proto(skip)
}

/// The server tells of the steps of `who` after the first `skip`.
fn hears(r: &mut Read, who: &Person, skip: usize) {
    let event = E::AccountSteps(steps(who, skip));
    let frame = pb::ServerFrame {
        frame: Some(Frame::Event(pb::Event { event: Some(event) })),
        space: r.e.space(),
    };
    let now = r.e.now_ms();
    r.e.receive(&frame.encode_to_vec(), now).unwrap();
}

fn told(r: &mut Read, is: fn(&Event) -> bool) -> usize {
    let told = std::mem::take(r.e.events_mut());
    told.iter().filter(|e| is(e)).count()
}

fn parted(e: &Event) -> bool {
    matches!(e, Event::AccountParted { .. })
}

fn taken_off(e: &Event) -> bool {
    matches!(e, Event::TakenOff { .. })
}

fn known(r: &Read, who: &Person) -> u32 {
    r.e.account_of(&who.id()).unwrap().number()
}

/// The changes the engine asks the server to take into the log.
fn submitted(r: &mut Read) -> Vec<Signed> {
    r.e.pump();
    let asked = r.requests().into_iter();
    asked
        .filter_map(|(_, request)| match request {
            Request::SubmitEntry(s) => s.entry,
            _ => None,
        })
        .collect()
}

fn change_of(entry: &Signed) -> Change {
    decode_entry(entry).unwrap().change.unwrap()
}

/// The server takes the change it was last asked to.
fn takes(r: &mut Read, entry: &Signed) {
    r.e.take_entry(entry);
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        Reply::EntryAccepted(pb::EntryAccepted::default()),
    );
}

/// The steps given to the server, with how many came before them.
fn given(r: &mut Read) -> Option<(u32, usize)> {
    r.e.pump();
    r.requests().into_iter().find_map(|(_, q)| match q {
        Request::GiveSteps(g) => {
            let steps = g.account?.steps;
            let first = pb::AccountStep::decode(steps[0].body.as_slice()).unwrap();
            Some((first.number, steps.len()))
        }
        _ => None,
    })
}

fn nickname(who: &Person, name: &str) -> Change {
    Change::SetNickname(pb::SetNickname {
        member: who.id().to_vec(),
        nickname: name.into(),
        ..Default::default()
    })
}

#[test]
fn steps_dated_ahead_are_taken_from_nobody() {
    let (mut r, mut me) = member();
    let mut eve = Person::new();
    r.admit(&eve);
    let now = r.e.now();
    for who in [&mut me, &mut eve] {
        who.at = now + CLOCK_SLACK + 1;
        who.rename("Later");
    }
    // Told by the server, of somebody else and of this account.
    hears(&mut r, &eve, 1);
    hears(&mut r, &me, 1);
    assert_eq!((known(&r, &eve), known(&r, &me)), (0, 0));
    // In its answers.
    let asked = Pending::OwnSteps { skip: 1 };
    r.e.answered(asked, Reply::Account(steps(&me, 1))).unwrap();
    let given = Pending::GiveSteps { skip: 1 };
    r.e.answered(given, Reply::Account(steps(&me, 1))).unwrap();
    let refusal = pb::Error {
        code: ErrorCode::DeviceRevoked.into(),
        account: Some(steps(&me, 0)),
        ..Default::default()
    };
    r.e.failed(Pending::Auth, refusal).unwrap();
    // From the app.
    let took = r.e.take_account(&steps(&me, 0), now * 1000);
    assert!(matches!(took, Took::Ahead));
    // In the log, by an entry of theirs or by one of somebody new.
    let c = r.log();
    let (next, head, at) = (c.head_sequence + 1, c.head_hash, now + CLOCK_SLACK + 1);
    let brings = steps_for(c, &eve);
    let entry = sign_entry(&eve, next, Some(head), at, brings);
    r.e.take_entry(&entry);
    assert_eq!(r.log().head_sequence, next - 1);
    assert_eq!((known(&r, &eve), known(&r, &me)), (0, 0));
    assert_eq!(told(&mut r, taken_off), 0);

    // Once it is that late they are.
    r.e.set_time((now + 2) * 1000);
    r.e.take_entry(&entry);
    assert_eq!((r.log().head_sequence, known(&r, &eve)), (next, 1));
    hears(&mut r, &me, 1);
    assert_eq!(known(&r, &me), 1);
}

#[test]
fn a_parted_chain_is_not_followed_and_is_told_once() {
    let (mut r, me) = member();
    let eve = Person::new();
    r.admit(&eve);
    for who in [&me, &eve] {
        let (mut one, mut other) = (who.clone(), who.clone());
        one.rename("One");
        other.rename("Other");
        hears(&mut r, &one, 1);
        told(&mut r, parted);
        for _ in 0..2 {
            hears(&mut r, &other, 1);
        }
        assert_eq!(told(&mut r, parted), 1);
        let held = r.e.account_of(&who.id()).unwrap();
        assert_eq!(held.display_name(), "One");
    }
}

/// An old password renews what parted from a renewal that is known here.
#[test]
fn a_renewal_by_an_old_password_takes_no_account_that_was_renewed() {
    let (mut r, _) = member();
    let mut cara = Person::new();
    r.admit(&cara);
    let mut thief = cara.clone();
    cara.renew(&[]);
    hears(&mut r, &cara, 1);
    assert_eq!(told(&mut r, parted), 0);
    let laptop = cara.device.public();
    thief.device = thief.add_device();
    thief.renew(&[laptop]);
    hears(&mut r, &thief, 1);
    assert_eq!(told(&mut r, parted), 1);
    let held = r.e.account_of(&cara.id()).unwrap();
    assert_eq!(held.head(), cara.state.head());
    // Nor where the log is given it first: what counts of them now is what
    // both say.
    let change = steps_for(r.log(), &thief);
    r.write(&thief, change, None);
    let held = r.e.account_of(&cara.id()).unwrap();
    assert_eq!(held.head(), cara.state.head());
    let accounts = Accounts::default();
    let lists = |accounts, who: &Person| {
        let log = Some(r.log());
        crate::accounts::Whose { log, accounts }.lists(&cara.id(), &who.device.public())
    };
    assert!(lists(&accounts, &thief), "by the log alone");
    assert!(!lists(&r.e.accounts, &thief));
}

/// Also after the app was closed. Only what was on its way to the server then
/// goes once more before them, as it may be in the log already.
#[test]
fn own_steps_go_into_the_log_before_what_waits() {
    for closed in [false, true] {
        let mut me = Person::new();
        let mut r = Read::owned_by(me.clone());
        r.requests();
        let now = r.e.now_ms();
        for color in [1, 2] {
            let role = pb::CreateRole {
                name: "Role".into(),
                color,
                ..Default::default()
            };
            assert!(r.e.change(Change::CreateRole(role), now));
        }
        let sent = submitted(&mut r);
        assert_eq!(sent.len(), 1);
        r.e.disconnected();
        me.add_device();
        let took = r.e.take_account(&steps(&me, 1), now);
        assert!(matches!(took, Took::Newer(_)));
        if closed {
            let (saved, key) = (r.e.snapshot(), r.first);
            r.e = restored(&pb::ClientState::decode(saved.as_slice()).unwrap());
            r.e.set_time(now);
            r.e.offer_names_key(key);
            r.e.set_member(true);
        }
        r.e.set_signed_in(true);
        r.e.caught_up();
        let mut order = Vec::new();
        for _ in 0..4 {
            let now = r.e.now_ms() + 60_000;
            r.e.tick(now);
            for entry in submitted(&mut r) {
                order.push(match change_of(&entry) {
                    Change::Account(_) => 0,
                    Change::CreateRole(role) => role.color,
                    other => panic!("{other:?}"),
                });
                takes(&mut r, &entry);
            }
        }
        assert_eq!(order, [1, 0, 2], "{closed}");
        assert_eq!(r.log().account(&me.id()).unwrap().head(), me.state.head());
    }
}

#[test]
fn steps_that_somebody_else_put_into_the_log_are_not_sent_again() {
    let (mut r, mut me) = member();
    me.add_device();
    let now = r.e.now_ms();
    r.e.take_account(&steps(&me, 1), now);
    let sent = submitted(&mut r);
    assert!(matches!(change_of(&sent[0]), Change::Account(_)));
    // The owner's app had heard of them too, and was first.
    let (by, change) = (r.owner_key(), steps_for(r.log(), &me));
    r.write(&by, change, None);
    let stale = Reply::Error(pb::Error {
        code: ErrorCode::StaleHead.into(),
        ..Default::default()
    });
    r.answer(|p| matches!(p, Pending::Submit(_)), stale);
    r.e.caught_up();
    for _ in 0..3 {
        let now = r.e.now_ms() + 60_000;
        r.e.tick(now);
        assert!(submitted(&mut r).is_empty());
    }
}

#[test]
fn a_server_that_is_behind_is_given_the_steps_it_lacks() {
    let (mut r, mut me) = member();
    let first = *me.state.head();
    me.rename("Bee");
    me.rename("Cee");
    let now = r.e.now_ms();
    r.e.take_account(&steps(&me, 1), now);
    r.requests();
    r.e.compare_account(0, &first);
    assert_eq!(given(&mut r), Some((1, 2)));
    // It holds less than it said, or something else: all of it, once.
    let stale = || {
        Reply::Error(pb::Error {
            code: ErrorCode::StaleHead.into(),
            ..Default::default()
        })
    };
    r.answer(|p| matches!(p, Pending::GiveSteps { .. }), stale());
    assert_eq!(given(&mut r), Some((0, 3)));
    r.answer(|p| matches!(p, Pending::GiveSteps { .. }), stale());
    assert_eq!(given(&mut r), None);
    // As far as this device: nothing to do.
    r.e.compare_account(2, me.state.head());
    assert_eq!(given(&mut r), None);
}

#[test]
fn a_server_that_is_ahead_is_asked_for_its_steps() {
    let (mut r, mut me) = member();
    me.add_device();
    r.e.compare_account(1, me.state.head());
    r.e.pump();
    let asked = r.requests().into_iter().find_map(|(_, q)| match q {
        Request::GetSteps(g) => Some((g.account, g.skip)),
        _ => None,
    });
    assert_eq!(asked, Some((me.id().to_vec(), 1)));
    r.answer(
        |p| matches!(p, Pending::OwnSteps { .. }),
        Reply::Account(steps(&me, 1)),
    );
    assert_eq!(r.e.account().head(), me.state.head());
    assert_eq!(told(&mut r, |e| matches!(e, Event::OwnAccount { .. })), 1);
    // And the log gets them from here.
    let sent = submitted(&mut r);
    assert!(matches!(change_of(&sent[0]), Change::Account(_)));
}

/// The server turns the device away: what it shows decides, not its word.
#[test]
fn a_device_is_taken_off_by_a_step_that_holds_alone() {
    let (_, mut me) = member();
    let here = me.device.public();
    let before = me.clone();
    me.device = me.add_device();
    me.remove(&here);
    let forged = {
        let mut steps = steps(&me, 0);
        steps.steps[2].signature[0] ^= 1;
        steps
    };
    let stranger = {
        let mut stranger = Person::new();
        let own = stranger.device.public();
        stranger.device = stranger.add_device();
        stranger.remove(&own);
        steps(&stranger, 0)
    };
    let cases = [
        ("nothing", None, 0),
        ("the chain known here", Some(steps(&before, 0)), 0),
        ("one that doesn't hold", Some(forged), 0),
        ("somebody else's", Some(stranger), 0),
        ("the step", Some(steps(&me, 0)), 1),
    ];
    for (what, account, times) in cases {
        let mut r = Read::member(engine_of(&before));
        r.e.events_mut().clear();
        let refusal = pb::Error {
            code: ErrorCode::DeviceRevoked.into(),
            message: "This device was taken off.".into(),
            account,
            ..Default::default()
        };
        r.e.failed(Pending::Auth, refusal).unwrap();
        assert_eq!(told(&mut r, taken_off), times, "{what}");
    }
    // As an entry of the log says it.
    let mut r = Read::member(engine_of(&before));
    r.e.events_mut().clear();
    let change = steps_for(r.log(), &me);
    r.write(&me, change, None);
    assert_eq!(told(&mut r, taken_off), 1);
    // Which then signs nothing.
    let now = r.e.now_ms();
    r.e.change(nickname(&me, "Bee"), now);
    assert!(submitted(&mut r).is_empty());
}

/// A device just let in, by steps this server hasn't heard of.
#[test]
fn a_sign_in_the_server_refuses_for_lack_of_steps_hands_them_in() {
    let (mut r, me) = Read::unlisted();
    r.e.events_mut().clear();
    let first = pb::Account {
        account: me.id().to_vec(),
        steps: me.state.signed()[..1].to_vec(),
    };
    let refusal = || pb::Error {
        code: ErrorCode::DeviceRevoked.into(),
        account: Some(first.clone()),
        ..Default::default()
    };
    let again = |e: &Event| matches!(e, Event::ConnectAgain);
    r.e.failed(Pending::Auth, refusal()).unwrap();
    assert_eq!(told(&mut r, again), 1);
    let challenge = Frame::Challenge(pb::Challenge {
        nonce: vec![1; 32],
        server_name: r.e.server_name().into(),
    });
    r.e.disconnected();
    let hands_in = |r: &mut Read| {
        let frame = pb::ServerFrame {
            frame: Some(challenge.clone()),
            space: 0,
        };
        let now = r.e.now_ms();
        r.e.receive(&frame.encode_to_vec(), now).unwrap();
        let sent = r.requests().into_iter().find_map(|(_, q)| match q {
            Request::Auth(a) => Some(a.steps),
            _ => None,
        });
        sent.expect("it signs in")
    };
    assert_eq!(hands_in(&mut r), me.state.signed_after(1));
    // Once: a server that refuses them too isn't asked for ever.
    r.e.failed(Pending::Auth, refusal()).unwrap();
    assert_eq!(told(&mut r, again), 0);
}

/// Somebody follows a log that another app wrote: what it says of an account
/// reaches this one too.
#[test]
fn own_steps_in_a_log_are_taken_from_there() {
    let (mut r, mut me) = member();
    me.add_device();
    let change = steps_for(r.log(), &me);
    r.write(&me, change, None);
    assert_eq!(r.e.account().head(), me.state.head());
    assert_eq!(told(&mut r, |e| matches!(e, Event::OwnAccount { .. })), 1);
    assert!(submitted(&mut r).is_empty());
    let replayed = Community::replay(r.e.log()).unwrap();
    assert_eq!(replayed.head_hash, entry_hash(r.e.log().last().unwrap()));
}
