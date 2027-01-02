//! Members' accounts: whose steps the log takes from whom, and what a device
//! that was taken off can still do, which is nothing.

use super::parted::stands;
use super::*;
use crate::community::Word;
use crate::community::beginning::beginnings;
use moose_identity::chain::{CLOCK_SLACK, MAX_STEPS, StepDraft, WAYS_ONLY_FROM, consent};
use moose_identity::testing::adding;

fn leave() -> PbChange {
    PbChange::Leave(pb::Leave {})
}

/// What `change` by `who` comes to in a copy of `log`.
fn tried(log: &Log, who: Signer<'_>, change: PbChange) -> Result<(), EntryError> {
    log.clone().try_key(who, change).map(|_| ())
}

fn devices_of(log: &Log, who: &Person) -> Vec<PublicKey> {
    let account = &log.state.members[&who.id()].account;
    account.devices().keys().copied().collect()
}

/// A log with Alice, who has a laptop and a phone, both listed there.
fn with_phone() -> (Log, Person, Person, SigningKey) {
    let (owner, mut alice) = (Person::new(), Person::new());
    let phone = alice.add_device();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    (log, owner, alice, phone)
}

#[test]
fn steps_entry_by_any_member_moves_a_members_devices() {
    let (mut log, owner, mut alice, phone) = with_phone();
    let bob = Person::new();
    log.admit(&owner, &bob);
    let tablet = alice.add_device();
    alice.remove(&phone.public());
    let change = steps(&alice, 2);
    let stranger = Person::new();
    let refused = tried(&log, stranger.signer(), change.clone());
    assert_eq!(refused, Err(EntryError::NotAMember));
    // A time-out keeps nobody from it.
    log.by(&owner, time_out(&bob, log.time + 1000));
    let entry = log.next(bob.signer(), change.clone());
    assert_eq!(log.state.check_new(&entry), Ok(()));
    let applied = log.by(&bob, change);
    assert_eq!(applied.effect, Effect::MemberChanged(alice.id()));
    let listed: Vec<_> = alice.state.devices().keys().copied().collect();
    assert_eq!(devices_of(&log, &alice), listed);
    assert!(listed.contains(&tablet.public()));
    assert_eq!(tried(&log, alice.by(&tablet), leave()), Ok(()));
    let gone = tried(&log, alice.by(&phone), leave());
    assert_eq!(gone, Err(EntryError::UnlistedDevice));
    // Of somebody who isn't a member there is nothing to bring.
    let strangers = tried(&log, bob.signer(), steps(&stranger, 0));
    assert_eq!(strangers, Err(EntryError::NotFound("member")));
    let replayed = Community::replay(&log.entries).unwrap();
    assert_eq!(
        replayed.members[&alice.id()].account,
        log.state.members[&alice.id()].account
    );
}

#[test]
fn steps_known_already_or_parted_are_refused() {
    let (mut log, owner, mut alice, _) = with_phone();
    let bring = |log: &Log, change| tried(log, owner.signer(), change);
    let known = Err(EntryError::Invalid("the steps are known"));
    assert_eq!(bring(&log, steps(&alice, 0)), known);
    assert_eq!(bring(&log, steps(&alice, 1)), known);
    assert_eq!(bring(&log, account(&alice, vec![])), known);

    let mut other = alice.clone();
    alice.rename("Alice");
    alice.rename("Alice B");
    let step = |error| Err(EntryError::Steps(error));
    // With one missing in between, and under somebody else's name.
    assert_eq!(bring(&log, steps(&alice, 3)), step(StepError::Order));
    let owners = account(&owner, alice.state.signed());
    assert_eq!(bring(&log, owners), step(StepError::OtherAccount));
    log.by(&owner, steps(&alice, 2));
    assert_eq!(bring(&log, steps(&alice, 3)), known);
    // Made without knowing of those.
    let lost = other.add_device().public();
    let parted = Err(EntryError::StepsParted);
    assert_eq!(bring(&log, steps(&other, 0)), parted);
    assert_eq!(bring(&log, steps(&other, 2)), parted);
    // Renewed after that, it takes the place of those that weren't.
    other.remove(&lost);
    log.by(&owner, steps(&other, 2));
    let held = &log.state.members[&alice.id()].account;
    assert_eq!(**held, other.state);
    assert_eq!(bring(&log, steps(&alice, 2)), parted);
}

#[test]
fn steps_ahead_are_refused_in_found_join_account_and_card() {
    // Each log's next entry is made at 1020.
    let (next, ahead) = (1020, Err(EntryError::StepsAhead));
    let (newest, too_new) = (next + CLOCK_SLACK, next + CLOCK_SLACK + 1);
    for (at, good) in [(newest, true), (too_new, false)] {
        let judged = |outcome: Result<(), EntryError>| match good {
            true => assert_eq!(outcome, Ok(())),
            false => assert_eq!(outcome, ahead),
        };
        // Only the newest step's date lies there.
        let person = |bot: bool| {
            let mut person = match bot {
                true => Person::bot(1),
                false => Person::new(),
            };
            person.at = at;
            person.rename("Late");
            person
        };
        let founder = person(false);
        let found = PbChange::Found(pb::Found {
            name: "Friends".into(),
            steps: founder.state.signed(),
            ..Default::default()
        });
        let first = sign_entry(founder.signer(), 0, None, next, found);
        judged(Community::found(&first).map(|_| ()));

        let owner = Person::new();
        let mut log = Log::found(&owner);
        log.by(&owner, invite(b"open", 0, 0));
        assert_eq!(log.time, next - 10);
        let joiner = person(false);
        judged(tried(&log, joiner.signer(), join(&joiner, b"open")));
        let bot = BotKeys {
            person: person(true),
            command: [7; 32],
        };
        judged(tried(&log, owner.signer(), add_bot(&bot, vec![])));
        let mut late = owner.clone();
        late.at = at;
        late.rename("Late");
        judged(tried(&log, owner.signer(), steps(&late, 1)));
    }
}

#[test]
fn removed_device_cannot_return() {
    let (mut log, owner, mut alice, phone) = with_phone();
    let bob = Person::new();
    log.admit(&owner, &bob);
    log.by(&owner, invite(b"open", 0, 0));
    // What whoever holds the phone knows: the chain, and the password too.
    let thief = on(&alice, &phone);
    alice.remove(&phone.public());
    log.by(&alice, steps(&alice, 2));
    let unlisted = Err(EntryError::UnlistedDevice);
    let refused = |log: &Log, who: &Person, change| {
        let outcome = tried(log, who.signer(), change);
        outcome.expect_err("nothing of it counts")
    };

    // It signs nothing for her, so it can't take her out either.
    for change in [leave(), channel("mine", 0), invite(b"mine", 0, 0)] {
        assert_eq!(tried(&log, thief.signer(), change), unlisted);
    }
    // The chain from before brings nothing back, nor what goes on from it,
    // whoever carries it.
    let (mut lets_in, mut renews) = (thief.clone(), thief.clone());
    let other = lets_in.add_device();
    renews.remove(&alice.device.public());
    for who in [&thief, &bob, &on(&thief, &other)] {
        let known = EntryError::Invalid("the steps are known");
        assert_eq!(refused(&log, who, steps(&thief, 0)), known);
        let parted = EntryError::StepsParted;
        assert_eq!(refused(&log, who, steps(&lets_in, 0)), parted);
        assert_eq!(refused(&log, who, steps(&renews, 0)), parted);
    }
    // On the newest chain it has no way, and the same key comes in no more,
    // even where Alice lets it.
    let newest = on(&alice, &phone);
    let adds = |way: Option<&SigningKey>, by: &SigningKey, new: &SigningKey| {
        let step = newest.draft(by, way, |draft| adding(draft, new, "x", &alice.secrets));
        account(&alice, vec![step])
    };
    let new = SigningKey::generate();
    for (change, error) in [
        (adds(None, &phone, &phone), StepError::NeedsWay),
        (
            adds(Some(&thief.password), &phone, &phone),
            StepError::UnknownWay,
        ),
        (
            adds(Some(&thief.password), &new, &new),
            StepError::UnknownWay,
        ),
        (adds(None, &phone, &new), StepError::UnknownDevice),
        (adds(None, &alice.device, &phone), StepError::UsedBefore),
        (
            adds(Some(&alice.password), &phone, &phone),
            StepError::UsedBefore,
        ),
    ] {
        assert_eq!(refused(&log, &bob, change), EntryError::Steps(error));
    }

    // Once she left, or was taken out, it doesn't bring her in again: neither
    // with the chain from before nor with all of it.
    let (mut left, mut kicked) = (log.clone(), log.clone());
    left.by(&alice, leave());
    kicked.by(&owner, kick(&alice));
    for mut log in [left, kicked] {
        for chain in [&thief, &alice] {
            let joins = join(chain, b"open");
            assert_eq!(tried(&log, thief.signer(), joins), unlisted);
        }
        for chain in [&lets_in, &renews] {
            let error = refused(&log, chain, join(chain, b"open"));
            assert_eq!(error, EntryError::StepsParted);
        }
        // She comes back as she was, also by a chain that lacks the removal.
        log.by(&alice, join(&thief, b"open"));
        assert_eq!(devices_of(&log, &alice), [alice.device.public()]);
        assert_eq!(tried(&log, thief.signer(), leave()), unlisted);
    }
}

/// The server was put back to before the removal, and lists the phone again.
#[test]
fn removed_device_after_restore_loses() {
    let (mut base, owner, alice, phone) = with_phone();
    let bob = Person::new();
    base.admit(&owner, &bob);
    let kicks = role("Mods", Permissions::KICK_MEMBERS);
    let mods = base.by(&owner, kicks).sequence;
    base.by(&owner, set_roles(&alice, &[mods]));
    let mut later = alice.clone();
    later.remove(&phone.public());
    let mut here = base.clone();
    here.by(&later, steps(&later, 2));
    let (me, thief) = (alice.id(), on(&alice, &phone));
    let lacks = |there: &Log| {
        let now = here.time.max(there.time);
        here.state.lacked_by(&there.state, &base.state, now)
    };
    let named = |there: &Log| -> Vec<Undue> {
        let stands = stands(&base, &here, there).into_iter();
        stands.filter(|s| !s.by_right()).map(|s| s.what).collect()
    };

    // It goes on as her, by the chain from before or with a device more.
    let mut let_in = thief.clone();
    let other = let_in.add_device();
    let mut there = base.clone();
    there.by(&thief, kick(&bob));
    there.by(&thief, steps(&let_in, 2));
    let found = lacks(&there);
    let [lack] = &found[..] else {
        panic!("{found:?}");
    };
    assert_eq!((&lack.what, lack.there), (&Lacked::Devices(me), Some(me)));
    // What it did is nothing that she may do.
    assert_eq!(named(&there), [Undue::Gone(bob.id())]);
    let by_her = {
        let mut there = base.clone();
        there.by(&alice, kick(&bob));
        there
    };
    assert_eq!(named(&by_her), []);
    // The removal, which anybody brings, takes both off.
    there.by(&owner, lack.again.clone().unwrap());
    assert_eq!(devices_of(&there, &alice), [alice.device.public()]);
    for device in [&phone, &other] {
        let refused = tried(&there, alice.by(device), leave());
        assert_eq!(refused, Err(EntryError::UnlistedDevice));
    }
    assert_eq!(lacks(&there), []);

    // With the password from before it renewed her account there. Neither
    // chain takes the other's place, so somebody has to see to it.
    let mut renewed = thief.clone();
    renewed.remove(&alice.device.public());
    let mut there = base.clone();
    there.by(&thief, steps(&renewed, 2));
    let found = lacks(&there);
    let [lack] = &found[..] else {
        panic!("{found:?}");
    };
    assert_eq!((&lack.what, &lack.again), (&Lacked::Devices(me), &None));
    // Also where the phone itself is gone.
    let moved = renewed.add_device();
    let mut moved = on(&renewed, &moved);
    moved.remove(&phone.public());
    there.by(&moved, steps(&moved, 3));
    assert_eq!(lacks(&there), []);
    assert_eq!(named(&there), [Undue::Devices(me)]);
}

/// As above, where the device was the owner's.
#[test]
fn removed_device_of_the_owner_begins_nothing_anew_after_a_restore() {
    let mut owner = Person::new();
    let phone = owner.add_device();
    let base = Log::found(&owner);
    let parted = base.state.head_sequence;
    let thief = on(&owner, &phone);
    let mut here = base.clone();
    owner.remove(&phone.public());
    here.by(&owner, steps(&owner, 2));
    let says = beginnings(parted, &after_fork(&here, &base));
    let word = |there: &Log| here.state.word_on(&there.state, &after_fork(there, &base));
    let (mut lets_in, mut renews) = (thief.clone(), thief.clone());
    let other = lets_in.add_device();
    renews.remove(&owner.device.public());
    let cases = [
        (thief.clone(), None),
        (on(&lets_in, &other), Some(steps(&lets_in, 2))),
        (renews.clone(), Some(steps(&renews, 2))),
    ];
    for (who, brings) in cases {
        let mut there = base.clone();
        if let Some(change) = brings {
            there.by(&who, change);
        }
        for change in says.clone() {
            there.by(&who, PbChange::NewBeginning(change));
        }
        assert_eq!(word(&there), Word::NotTheOwner(owner.id()));
    }
    let mut there = base.clone();
    // The log learns of the password they have now before it approves anything.
    there.by(&owner, steps(&owner, 2));
    for change in says {
        there.by(&owner, PbChange::NewBeginning(change));
    }
    assert!(matches!(word(&there), Word::Counts(_)));
}

/// A bot whose one device is `device`.
fn bot_on(device: &SigningKey) -> BotKeys {
    let mut person = on(&Person::bot(1), device);
    let first = StepDraft::begin(1, |draft| {
        let agrees = consent(draft.account(), device);
        draft.add(&device.public(), agrees, vec![], pb::DeviceKind::Bot)
    });
    person.state = AccountState::begin(&first).unwrap();
    BotKeys {
        person,
        command: [7; 32],
    }
}

#[test]
fn device_listed_by_two_accounts_is_refused() {
    let (mut log, owner, mut alice, phone) = with_phone();
    let mut bob = Person::new();
    log.by(&owner, invite(b"open", 0, 0));
    let before = bob.clone();
    bob.let_in(&phone);
    let bot = bot_on(&phone);
    let mut with_bob = log.clone();
    with_bob.by(&before, join(&before, b"open"));
    let tries = |log: &Log, with_bob: &Log| {
        [
            tried(log, bob.signer(), join(&bob, b"open")),
            tried(with_bob, before.signer(), steps(&bob, 1)),
            tried(log, owner.signer(), add_bot(&bot, vec![])),
        ]
    };
    let hers = Err(EntryError::Invalid("another member has this device"));
    for outcome in tries(&log, &with_bob) {
        assert_eq!(outcome, hers);
    }
    // Nor does the bot's device become a person's.
    let mut with_bot = Log::found(&owner);
    with_bot.by(&owner, add_bot(&bot, vec![]));
    with_bot.by(&owner, invite(b"open", 0, 0));
    for who in [&alice, &bob] {
        let joins = tried(&with_bot, who.signer(), join(who, b"open"));
        assert_eq!(joins, hers);
    }

    // It is nobody's once she took it off, or went.
    let mut out = [log.clone(), with_bob.clone()];
    out.iter_mut().for_each(|log| {
        log.by(&alice, leave());
    });
    assert_eq!(tries(&out[0], &out[1]), [Ok(()), Ok(()), Ok(())]);
    // And she doesn't come back with what is another's by then.
    let [mut out, _] = out;
    out.by(&bob, join(&bob, b"open"));
    assert_eq!(tried(&out, alice.signer(), join(&alice, b"open")), hers);
    alice.remove(&phone.public());
    for log in [&mut log, &mut with_bob] {
        log.by(&alice, steps(&alice, 2));
    }
    assert_eq!(tries(&log, &with_bob), [Ok(()), Ok(()), Ok(())]);
    out.by(&alice, join(&alice, b"open"));
}

#[test]
fn a_bot_is_no_person() {
    let (owner, bot) = (Person::new(), BotKeys::new());
    let mut log = Log::found(&owner);
    log.by(&owner, invite(b"open", 0, 0));
    let joins = tried(&log, bot.person.signer(), join(&bot.person, b"open"));
    let no_person = EntryError::Invalid("a bot can't join as a person");
    assert_eq!(joins, Err(no_person));
    let found = PbChange::Found(pb::Found {
        name: "Bots".into(),
        steps: bot.person.state.signed(),
        ..Default::default()
    });
    let first = sign_entry(bot.person.signer(), 0, None, 1000, found);
    let founds = Community::found(&first).map(|_| ());
    assert_eq!(
        founds,
        Err(EntryError::Invalid("a bot founds no community"))
    );
    // Nor is a person a bot.
    let person = BotKeys {
        person: Person::new(),
        command: [7; 32],
    };
    let persons = Err(EntryError::Invalid("the card is a person's"));
    assert_eq!(open_card(&person.card()).map(|_| ()), persons);
    assert_eq!(
        tried(&log, owner.signer(), add_bot(&person, vec![])),
        persons
    );
}

#[test]
fn removal_without_a_way_is_refused_by_the_log() {
    let (log, owner, alice, phone) = with_phone();
    let off = |draft: StepDraft| draft.remove(&phone.public());
    let made_up = SigningKey::generate();
    let owners = &owner.password;
    for (way, error) in [
        (None, StepError::NeedsWay),
        (Some(&made_up), StepError::UnknownWay),
        (Some(owners), StepError::UnknownWay),
        // It has to bring a new password and new secrets too.
        (Some(&alice.password), StepError::NeedsRenewal),
    ] {
        let step = alice.draft(&alice.device, way, off);
        let change = account(&alice, vec![step]);
        let refused = [&alice, &owner].map(|who| tried(&log, who.signer(), change.clone()));
        let error = Err(EntryError::Steps(error));
        assert_eq!((&refused[0], &refused[1]), (&error, &error));
    }
    // Somebody else's renewal does nothing to her, nor does one that names
    // the password's approval and isn't signed by it.
    let mut later = alice.clone();
    let mut step = later.remove(&phone.public());
    step.second = owner
        .password
        .sign(Purpose::AccountStep, step.body.clone())
        .signature;
    let forged = tried(&log, owner.signer(), account(&alice, vec![step]));
    assert!(matches!(
        forged,
        Err(EntryError::Steps(StepError::Signature(_)))
    ));
    assert_eq!(tried(&log, alice.by(&phone), leave()), Ok(()));
    // A device signs itself out without one. Another has to bring that.
    let out = alice.draft(&phone, None, off);
    let change = account(&alice, vec![out]);
    let by_itself = tried(&log, alice.by(&phone), change.clone());
    assert_eq!(by_itself, Err(EntryError::UnlistedDevice));
    let mut log = log;
    log.by(&owner, change);
    assert_eq!(devices_of(&log, &alice), [alice.device.public()]);
}

#[test]
fn one_removal_step_takes_a_device_off_in_the_log() {
    let (mut log, owner, mut alice, phone) = with_phone();
    let tablet = alice.add_device();
    log.by(&alice, steps(&alice, 2));
    assert_eq!((log.state.rights, log.state.names_key_due), (0, false));
    let held = alice.state.steps().len();
    let step = alice.renew(&[phone.public(), tablet.public()]);
    assert_eq!(alice.state.steps().len(), held + 1);
    let applied = log.by(&owner, account(&alice, vec![step]));
    assert_eq!(applied.effect, Effect::MemberChanged(alice.id()));
    assert_eq!(devices_of(&log, &alice), [alice.device.public()]);
    for device in [&phone, &tablet] {
        let (id, key) = (alice.id(), device.public());
        assert!(!log.state.lists_device(&id, &key));
        let left = alice.state.removed_at(&key).unwrap();
        assert!(log.state.sender_known(&id, &key, left));
        assert!(!log.state.sender_known(&id, &key, left + 301));
        let refused = tried(&log, alice.by(device), leave());
        assert_eq!(refused, Err(EntryError::UnlistedDevice));
    }
    // What was handed out to them before counts no more.
    assert_eq!(log.state.rights, applied.sequence);
    assert!(log.state.names_key_due);
}

#[test]
fn a_chain_near_its_most_steps_fits_an_entry_or_is_refused_as_too_large() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    log.by(&owner, invite(b"open", 0, 0));
    // As many as there can be, most of them changes of the name.
    let mut alice = Person::new();
    while alice.state.steps().len() < WAYS_ONLY_FROM {
        alice.rename("Alice");
    }
    while alice.state.steps().len() < MAX_STEPS {
        alice.renew(&[]);
    }
    log.by(&alice, join(&alice, b"open"));
    let body = log.entries.last().unwrap().body.len();
    assert!(
        body > MAX_ENTRY_BYTES && body <= MAX_STEPS_ENTRY_BYTES,
        "{body}"
    );
    let more = alice.draft(&alice.device, Some(&alice.password), |draft| {
        draft.display_name("Al")
    });
    let more = tried(&log, alice.signer(), account(&alice, vec![more]));
    assert_eq!(more, Err(EntryError::Steps(StepError::TooLong)));

    // As long as they can be: all at once they don't fit, and for who holds
    // the first of them the rest does.
    let mut bob = Person::new();
    let first = bob.clone();
    let name = "\u{1f98a}".repeat(64);
    while bob.state.steps().len() < MAX_STEPS {
        let (way, new) = (bob.recovery.signing_key(), RecoveryKey::generate());
        bob.renew_by(&way, |draft| {
            draft.recovery(&new.signing_key()).display_name(&name)
        });
        bob.recovery = new;
    }
    let all = tried(&log, bob.signer(), join(&bob, b"open"));
    assert_eq!(all, Err(EntryError::TooLarge));
    log.by(&first, join(&first, b"open"));
    let all = tried(&log, bob.signer(), steps(&bob, 1));
    assert_eq!(all, Err(EntryError::TooLarge));
    for from in [1, 100, 200] {
        let mut part = bob.state.signed_after(from);
        part.truncate(100);
        log.by(&bob, account(&bob, part));
    }
    assert_eq!(
        log.state.members[&bob.id()].account.steps().len(),
        MAX_STEPS
    );

    // A card goes into an entry of the usual length.
    let mut bot = BotKeys::new();
    log.by(&owner, add_bot(&bot, vec![]));
    log.by(&owner, remove_bot(&bot));
    while bot.card().body.len() <= MAX_ENTRY_BYTES {
        bot.person.rename("Rain");
    }
    let adds = tried(&log, owner.signer(), add_bot(&bot, vec![]));
    assert_eq!(adds, Err(EntryError::TooLarge));
}

/// Alice lost every device. With her recovery key she comes back as who she
/// was, and so does the owner.
#[test]
fn whoever_lost_every_device_comes_back_with_all_that_was_theirs() {
    let (mut log, mut owner, mut alice, phone) = with_phone();
    let staff = log.by(&owner, role("Staff", Permissions::NONE)).sequence;
    log.by(&owner, set_roles(&alice, &[staff]));
    let room = log.by(&owner, channel("room", 0)).sequence;
    let to = pb::set_overwrite::Target::Channel(room);
    let (may, none) = (Permissions::MANAGE_MESSAGES, Permissions::NONE);
    log.by(
        &owner,
        overwrite(to, Subject::Member(alice.id()), may, none),
    );

    // Somebody who has neither way doesn't.
    let thief = SigningKey::generate();
    let forged = alice.draft(&thief, Some(&thief), |draft| {
        adding(draft, &thief, "x", &alice.secrets)
    });
    let forged = tried(&log, alice.by(&thief), account(&alice, vec![forged]));
    assert_eq!(forged, Err(EntryError::Steps(StepError::UnknownWay)));

    let lost = on(&alice, &alice.device);
    alice.come_back();
    log.by(&alice, steps(&alice, 2));
    assert_eq!(devices_of(&log, &alice), [alice.device.public()]);
    for device in [&lost.device, &phone] {
        let refused = tried(&log, alice.by(device), leave());
        assert_eq!(refused, Err(EntryError::UnlistedDevice));
    }
    assert_eq!(
        log.state.members[&alice.id()].roles,
        BTreeSet::from([staff])
    );
    let holds = log.state.channel_permissions(&alice.id(), room, 0);
    assert!(holds.contains(may));

    owner.come_back();
    log.by(&owner, steps(&owner, 1));
    let replayed = Community::replay(&log.entries).unwrap();
    assert_eq!(replayed.owner, owner.id());
    log.by(&owner, kick(&alice));
}

/// The log knows Alice by her first recovery key. She replaced it and came
/// back by the new one: that follows from her steps, whether the log was told
/// of each or of all at once, and the old one brings nobody in.
#[test]
fn a_new_recovery_key_counts_by_the_steps_that_bring_it() {
    let (log, owner, mut alice, _) = with_phone();
    let old = alice.clone();
    let (way, new) = (alice.recovery.signing_key(), RecoveryKey::generate());
    alice.renew_by(&way, |draft| draft.recovery(&new.signing_key()));
    alice.recovery = new;
    let (mut told, mut missed) = (log.clone(), log);
    told.by(&owner, steps(&alice, 2));
    let mut by_old = on(&alice, &alice.device);
    by_old.recovery = RecoveryKey::parse(&old.recovery.to_display()).unwrap();
    let new_device = SigningKey::generate();
    let back = by_old.draft(&new_device, Some(&way), |draft| {
        adding(draft, &new_device, "x", &alice.secrets)
    });
    let refused = tried(&told, owner.signer(), account(&alice, vec![back]));
    assert_eq!(refused, Err(EntryError::Steps(StepError::UnknownWay)));
    alice.come_back();
    for log in [&mut told, &mut missed] {
        log.by(&alice, steps(&alice, 0));
        assert_eq!(devices_of(log, &alice), [alice.device.public()]);
    }
}

/// Somebody banned stays out on every device and with every step since, and
/// a device they took off brings them back in no case.
#[test]
fn a_ban_keeps_somebody_out_on_every_device() {
    let (mut log, owner, mut alice, _) = with_phone();
    let lost = alice.clone();
    alice.come_back();
    log.by(&alice, steps(&alice, 2));
    log.by(&owner, ban(&alice));
    log.by(&owner, invite(b"open", 0, 0));
    let mut third = alice.clone();
    third.come_back();
    let back = |log: &Log, who: &Person| tried(log, who.signer(), join(who, b"open"));
    let banned = Err(EntryError::Invalid("banned"));
    assert_eq!(back(&log, &alice), banned);
    assert_eq!(back(&log, &third), banned);
    let brought = tried(&log, owner.signer(), steps(&third, 0));
    assert_eq!(brought, Err(EntryError::NotFound("member")));
    let unlisted = Err(EntryError::UnlistedDevice);
    assert_eq!(back(&log, &lost), unlisted);
    let member = alice.id().to_vec();
    log.by(&owner, PbChange::Unban(pb::Unban { member }));
    assert_eq!(back(&log, &lost), unlisted);
    assert_eq!(back(&log, &alice), Ok(()));
    assert_eq!(back(&log, &third), Ok(()));
}

/// Who reads a channel is told by the devices in the log, entry by entry and
/// from the state alone.
#[test]
fn readers_are_the_devices_that_the_log_lists() {
    use crate::encryption::{ReaderTracker, Readers};
    let (mut log, owner, mut alice, phone) = with_phone();
    let room = log.by(&owner, channel("room", 0)).sequence;
    let mut tracker = ReaderTracker::with_history();
    tracker.observe(&log.state, &Effect::AccessChanged, &|_| None);
    alice.add_device();
    alice.remove(&phone.public());
    for skip in [2, 3] {
        let before = log.state.head_sequence;
        let next = alice.state.signed_after(skip)[..1].to_vec();
        let applied = log.by(&owner, account(&alice, next));
        tracker.observe(&log.state, &applied.effect, &|_| None);
        let readers = Readers::of_channel(&log.state, room, &|_| None);
        assert_eq!(tracker.readers[&room].devices, readers.devices);
        let mut listed = devices_of(&log, &alice);
        listed.extend(devices_of(&log, &owner));
        listed.sort();
        assert!(readers.devices.keys().eq(&listed), "after step {skip}");
        assert!(tracker.read_since(room, &owner.device.public(), before));
    }
    assert!(!tracker.readers[&room].devices.contains_key(&phone.public()));
}
