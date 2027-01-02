//! Whose device signs what: nothing counts that is signed by a device the
//! member's own chain doesn't list where the entry stands.

use super::*;
use moose_identity::chain::StepDraft;
use moose_identity::testing::adding;

/// A log of an owner and Alice, with a second device, which her chain in the
/// log doesn't list. Her own steps don't add it either.
fn two_devices() -> (Log, [Person; 2], SigningKey) {
    let (owner, alice) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    (log, [owner, alice], SigningKey::generate())
}

/// Alice's log once she took her first device off, by her second. She still
/// signs by the first.
fn first_removed() -> (Log, [Person; 2], SigningKey) {
    let (mut log, [owner, mut alice], second) = two_devices();
    let first = alice.device.public();
    alice.let_in(&second);
    log.by(&alice, steps(&alice, 1));
    let mut later = on(&alice, &second);
    later.remove(&first);
    log.by(&later, steps(&later, 2));
    let alice = on(&later, &alice.device);
    (log, [owner, alice], second)
}

/// `change` is refused to `who`, and nothing comes of it.
fn refused(log: &Log, who: Signer<'_>, change: PbChange) {
    refused_as(log, who, change, EntryError::UnlistedDevice);
}

fn refused_as(log: &Log, who: Signer<'_>, change: PbChange, error: EntryError) {
    let mut log = log.clone();
    let before = format!("{:?}", log.state);
    let refused = log.try_key(who, change).map(|_| ());
    assert_eq!(refused, Err(error));
    assert_eq!(format!("{:?}", log.state), before);
}

#[test]
fn entry_by_unlisted_device_is_refused_until_the_log_lists_it() {
    let (mut log, [mut owner, mut alice], second) = two_devices();
    let leave = || PbChange::Leave(pb::Leave {});
    refused(&log, alice.by(&second), leave());
    // A way is no device, and another member's is theirs.
    refused(&log, alice.by(&alice.password), leave());
    refused(&log, alice.by(&alice.recovery.signing_key()), leave());
    refused(&log, alice.by(&owner.device), leave());
    refused(&log, owner.by(&alice.device), channel("mine", 0));
    // Nor does bringing somebody's steps let a device in that they list.
    owner.let_in(&second);
    refused(&log, alice.by(&second), steps(&owner, 1));
    // Alice's own, which list it, do.
    alice.let_in(&second);
    log.try_key(alice.by(&second), steps(&alice, 1)).unwrap();
    let (me, second) = (alice.id(), on(&alice, &second));
    assert!(log.state.lists_device(&me, &second.device.public()));
    log.by(&second, leave());
    assert!(!log.state.lists_device(&me, &second.device.public()));
    Community::replay(&log.entries).unwrap();
}

#[test]
fn entry_by_removed_device_is_refused_whatever_steps_it_brings() {
    let (mut log, [_, mut alice], second) = first_removed();
    let lost = || PbChange::Leave(pb::Leave {});
    refused(&log, alice.signer(), lost());
    // Newer steps of hers, or some that take it back, don't help it.
    let first = SigningKey::from_seed(&alice.device.to_seed());
    let back = StepError::UsedBefore;
    let again = alice.draft(&second, None, |draft| {
        adding(draft, &first, "laptop", &alice.secrets)
    });
    let change = account(&alice, vec![again]);
    refused_as(&log, alice.signer(), change, EntryError::Steps(back));
    alice.device = second;
    alice.rename("Alice");
    refused(&log, alice.by(&first), steps(&alice, 3));
    log.by(&alice, lost());
}

#[test]
fn entry_signed_before_its_device_was_removed_is_judged_by_its_place() {
    let (mut log, [_, mut alice], second) = two_devices();
    alice.let_in(&second);
    log.by(&alice, steps(&alice, 1));
    let before = log.clone();
    let signed = log.next(alice.signer(), PbChange::Leave(pb::Leave {}));
    let mut later = on(&alice, &second);
    later.remove(&alice.device.public());
    log.by(&later, steps(&later, 2));
    // The removal took its place, and after that it has none.
    let late = log.state.clone().apply(&signed).unwrap_err();
    assert!(matches!(late, EntryError::WrongSequence { .. }));
    refused(&log, alice.signer(), PbChange::Leave(pb::Leave {}));
    // Where it came first it stands, and what was signed then stays.
    let mut before = before;
    before.state.apply(&signed).unwrap();
}

#[test]
fn entry_whose_device_was_changed_is_refused() {
    let (mut log, [_, mut alice], second) = two_devices();
    alice.let_in(&second);
    log.by(&alice, steps(&alice, 1));
    let signed = log.next(alice.signer(), PbChange::Leave(pb::Leave {}));
    let named = |device: Vec<u8>| {
        let mut entry = open_entry(&signed).unwrap().0;
        entry.device = device;
        let body = entry.encode_to_vec();
        log.state.clone().apply(&Signed {
            body,
            ..signed.clone()
        })
    };
    let bad = EntryError::BadSignature;
    assert_eq!(named(second.public().to_vec()).unwrap_err(), bad);
    assert_eq!(named(alice.id().to_vec()).unwrap_err(), bad);
    assert_eq!(named(Vec::new()).unwrap_err(), EntryError::Malformed);
    named(alice.device.public().to_vec()).unwrap();
}

#[test]
fn entry_that_brings_a_chain_is_signed_by_a_device_it_lists() {
    let (owner, mut bob, other) = (Person::new(), Person::new(), SigningKey::generate());
    let found = PbChange::Found(pb::Found {
        name: "Friends".into(),
        steps: owner.state.signed(),
        ..Default::default()
    });
    for device in [&other, &owner.password] {
        let first = sign_entry(owner.by(device), 0, None, 1000, found.clone());
        let refused = Community::found(&first).unwrap_err();
        assert_eq!(refused, EntryError::UnlistedDevice);
    }
    let mut log = Log::found(&owner);
    log.by(&owner, invite(b"open", 0, 0));
    refused(&log, bob.by(&other), join(&bob, b"open"));
    // One that lists it without the account's signature is refused for that.
    let mut forged = bob.clone();
    forged.let_in(&other);
    let mut chain = forged.state.signed();
    chain[1].signature[0] ^= 1;
    let joins = PbChange::Join(pb::Join {
        invite_code: b"open".to_vec(),
        steps: chain,
        ..Default::default()
    });
    let bad = log.clone().try_key(bob.by(&other), joins).unwrap_err();
    assert!(matches!(bad, EntryError::Steps(StepError::Signature(_))));
    // One that took it off is as good as one that never listed it.
    let old = SigningKey::from_seed(&bob.device.to_seed());
    bob.come_back();
    refused(&log, bob.by(&old), join(&bob, b"open"));
    log.by(&bob, join(&bob, b"open"));
    refused(&log, bob.by(&old), PbChange::Leave(pb::Leave {}));
    // A device that comes in by a way signs the entry that says so.
    let old = SigningKey::from_seed(&bob.device.to_seed());
    bob.come_back();
    refused(&log, bob.by(&old), steps(&bob, 2));
    log.by(&bob, steps(&bob, 2));
    refused(&log, bob.by(&old), PbChange::Leave(pb::Leave {}));
    log.by(&bob, PbChange::Leave(pb::Leave {}));
}

#[test]
fn attestation_names_its_device_and_counts_as_the_log_lists_it() {
    let (log, [owner, alice], second) = first_removed();
    let state = &log.state;
    let hash = state.head_hash;
    let signs = |who: Signer<'_>| {
        let vouch = sign_vouch(who, state, state.head_sequence, hash, 5000);
        [sign_attestation(who, state, 5000), vouch]
    };
    let opens = |account: &PublicKey, [attestation, vouch]: &[Signed; 2]| {
        let attested = verify_attestation(state, account, attestation)?;
        assert_eq!(verify_vouch(state, account, vouch)?, attested);
        Ok::<_, EntryError>(attested)
    };
    let listed = |who: Signer<'_>| {
        let attested = opens(&who.account, &signs(who)).unwrap();
        assert_eq!(attested.device, who.device.public());
        state.lists_device(&who.account, &attested.device)
    };
    assert!(listed(alice.by(&second)));
    // By the device that left, by one of the account's ways, by another's.
    assert!(!listed(alice.signer()));
    assert!(!listed(alice.by(&alice.password)));
    assert!(!listed(alice.by(&owner.device)));
    // One member's is never another's.
    let owners = signs(owner.signer());
    assert!(matches!(
        opens(&alice.id(), &owners),
        Err(EntryError::Invalid(_))
    ));
    // Nor is the device it names changed.
    let [mut changed, _] = signs(alice.signer());
    let mut said = pb::Attestation::decode(changed.body.as_slice()).unwrap();
    said.device = second.public().to_vec();
    changed.body = said.encode_to_vec();
    assert_eq!(
        verify_attestation(state, &alice.id(), &changed),
        Err(EntryError::BadSignature)
    );
}

/// What a device sent is its person's while the log lists it, and from before
/// it was taken off or they went.
#[test]
fn a_sender_is_known_by_the_devices_the_log_lists() {
    let (mut log, [_, alice], second) = first_removed();
    let (me, lost, kept) = (alice.id(), alice.device.public(), second.public());
    let at = log.state.account(&me).unwrap().removed_at(&lost).unwrap();
    assert!(log.state.sender_known(&me, &kept, at + 1_000_000));
    for (at, known) in [(at - 1, true), (at + 300, true), (at + 301, false)] {
        assert_eq!(log.state.sender_known(&me, &lost, at), known);
    }
    log.by(&on(&alice, &second), PbChange::Leave(pb::Leave {}));
    let went = log.time;
    for (device, at, known) in [
        (&kept, went, true),
        (&kept, went + 300, true),
        (&kept, went + 301, false),
        (&lost, at, true),
        (&lost, at + 301, false),
    ] {
        assert_eq!(log.state.sender_known(&me, device, at), known);
    }
}

#[test]
fn bots_key_signs_for_no_person_and_no_persons_for_the_bot() {
    let owner = Person::new();
    let bot = BotKeys::new();
    let mut log = Log::found(&owner);
    log.by(&owner, add_bot(&bot, vec![]));
    let leave = || PbChange::Leave(pb::Leave {});
    refused(&log, owner.by(&bot.person.device), channel("mine", 0));
    refused(&log, bot.person.by(&owner.device), leave());
    log.by(&bot.person, leave());
}

/// A bot's next step, by which `new` takes its device's place.
fn replaces(bot: &Person, new: &SigningKey) -> [Signed; 2] {
    let adds = bot.draft(&bot.device, None, |draft: StepDraft| {
        let agrees = moose_identity::chain::consent(draft.account(), new);
        draft.add(&new.public(), agrees, vec![], pb::DeviceKind::Bot)
    });
    let mut later = bot.clone();
    later.take(adds.clone());
    // Each device of a bot signs itself out.
    let leaves = later.draft(&bot.device, None, |draft| {
        draft.remove(&bot.device.public())
    });
    [adds, leaves]
}

#[test]
fn bot_card_is_signed_by_a_device_its_chain_lists() {
    let mut bot = BotKeys::new();
    let opened = |steps: Vec<Signed>, device: &SigningKey| {
        open_card(&sign_card(device, steps, "Weather", [7; 32], &[])).map(|_| ())
    };
    let chain = bot.person.state.signed();
    assert_eq!(opened(chain.clone(), &bot.person.device), Ok(()));
    let unlisted = Err(EntryError::UnlistedDevice);
    let new = SigningKey::generate();
    assert_eq!(opened(chain, &new), unlisted);
    let mut card = bot.card();
    card.signature[0] ^= 1;
    assert_eq!(open_card(&card).err(), Some(EntryError::BadSignature));

    // A card from before its device went is good by itself, and not for a log
    // that knows better.
    let (owner, old) = (Person::new(), bot.card());
    let mut log = Log::found(&owner);
    log.by(&owner, add_bot(&bot, vec![]));
    let replaced = replaces(&bot.person, &new);
    log.by(&owner, account(&bot.person, replaced.to_vec()));
    let before = SigningKey::from_seed(&bot.person.device.to_seed());
    for step in replaced {
        bot.person.take(step);
    }
    assert_eq!(opened(bot.person.state.signed(), &before), unlisted);
    assert_eq!(open_card(&old).map(|_| ()), Ok(()));
    let id = bot.person.id();
    let edits = |card: Signed| {
        PbChange::EditBot(pb::EditBot {
            bot: id.to_vec(),
            grants: vec![],
            card: Some(card),
        })
    };
    let adds = |card: Signed| {
        PbChange::AddBot(pb::AddBot {
            card: Some(card),
            grants: vec![],
        })
    };
    refused(&log, owner.signer(), edits(old.clone()));
    let mut out = log.clone();
    out.by(&owner, remove_bot(&bot));
    refused(&out, owner.signer(), adds(old));
    bot.person.device = new;
    let card = bot.card();
    log.by(&owner, edits(card.clone()));
    out.by(&owner, adds(card));
    assert!(out.state.is_bot(&bot.person.id()));
}
