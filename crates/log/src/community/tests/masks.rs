//! Conversations whose members go by masks ([`super::super::masks`]).

use super::super::beginning::beginnings;
use super::*;
use crate::community::Word;
use crate::community::masks::{INVITE_LASTS, MAX_MASK_KEYS, is_of_now};
use crate::community::parted::Lacked;
use moose_identity::proof::DAY;

const NAMED: [u8; 16] = [7; 16];

fn group() -> (Log, Masked) {
    let owner = Masked::new();
    (
        Log::found_masked(&owner, pb::SpaceKind::Group, NAMED),
        owner,
    )
}

/// A group of its founder and another.
fn two() -> (Log, Masked, Masked) {
    let (mut log, owner) = group();
    let alice = Masked::new();
    log.admit_masked(&owner, &alice);
    (log, owner, alice)
}

fn time_out_of(mask: &PublicKey) -> PbChange {
    PbChange::Timeout(pb::Timeout {
        member: mask.to_vec(),
        until: 7 * DAY,
        ..Default::default()
    })
}

fn devices(c: pb::MaskDevices) -> PbChange {
    PbChange::MaskDevices(c)
}

fn adds(log: &Log, who: &Masked, keys: &[&SigningKey]) -> PbChange {
    let listing = |key: &&SigningKey| log.listing(&who.mask, key);
    devices(pb::MaskDevices {
        add: keys.iter().map(listing).collect(),
        ..Default::default()
    })
}

fn removes(keys: &[&SigningKey], new_root: Option<&SigningKey>) -> PbChange {
    devices(pb::MaskDevices {
        remove: keys.iter().map(|key| key.public().to_vec()).collect(),
        new_root: new_root.map_or(vec![], |root| root.public().to_vec()),
        ..Default::default()
    })
}

fn listed(log: &Log, who: &Masked) -> BTreeSet<PublicKey> {
    let member = &log.state.members[&who.mask];
    member.account.devices().copied().collect()
}

fn set_of(keys: &[&SigningKey]) -> BTreeSet<PublicKey> {
    keys.iter().map(|key| key.public()).collect()
}

/// Whether the change stands by `key` with `root`, leaving no trace where it
/// doesn't.
fn judged(
    log: &Log,
    who: &Masked,
    key: &SigningKey,
    root: Option<&SigningKey>,
    change: PbChange,
) -> Result<(), EntryError> {
    let mut log = log.clone();
    let before = format!("{:?}", log.state);
    let result = log.try_masked(&who.mask, key, root, change).map(|_| ());
    if result.is_err() {
        assert_eq!(format!("{:?}", log.state), before);
    }
    result
}

fn is_invalid(result: Result<(), EntryError>) -> bool {
    matches!(result, Err(EntryError::Invalid(_)))
}

#[test]
fn a_mask_speaks_by_the_keys_it_lists() {
    let (mut log, owner, alice) = two();
    assert_eq!(log.state.mask_space(), Some(&owner.mask));
    assert_eq!(log.state.members.len(), 2);
    assert!(log.state.account(&alice.mask).is_none());
    assert_eq!(listed(&log, &alice), set_of(&[&alice.key]));
    let phone = SigningKey::generate();
    let leave = || PbChange::Leave(pb::Leave {});
    let unlisted = Err(EntryError::UnlistedDevice);
    assert_eq!(judged(&log, &alice, &phone, None, leave()), unlisted);
    assert_eq!(judged(&log, &alice, &owner.key, None, leave()), unlisted);
    assert_eq!(judged(&log, &alice, &alice.root, None, leave()), unlisted);
    // A new key lists itself, by the root.
    let change = adds(&log, &alice, &[&phone]);
    let applied = log.try_masked(&alice.mask, &phone, Some(&alice.root), change);
    assert_eq!(applied.unwrap().effect, Effect::MemberChanged(alice.mask));
    assert!(!log.state.names_key_due);
    log.try_masked(&alice.mask, &phone, None, leave()).unwrap();
    Community::replay(&log.entries).unwrap();
}

#[test]
fn only_the_root_changes_devices() {
    let (log, owner, alice) = two();
    let (phone, other) = (SigningKey::generate(), SigningKey::generate());
    for root in [None, Some(&owner.root), Some(&alice.key), Some(&other)] {
        for change in [
            adds(&log, &alice, &[&phone]),
            removes(&[], Some(&other)),
            removes(&[&alice.key], None),
        ] {
            let refused = Err(match root {
                None => EntryError::NeedsSecond,
                Some(_) => EntryError::NotAWay,
            });
            assert_eq!(judged(&log, &alice, &alice.key, root, change), refused);
        }
    }
    // The approval is for this entry, and for no other.
    let mut next = log.clone();
    let change = adds(&log, &alice, &[&phone]);
    let signed = next.next_masked(&alice.mask, &alice.key, Some(&alice.root), change);
    let mut changed = signed.clone();
    changed.second[0] ^= 1;
    assert_eq!(
        log.state.clone().apply(&changed).map(|_| ()),
        Err(EntryError::BadSignature)
    );
    changed.second.clear();
    assert_eq!(
        log.state.clone().apply(&changed).map(|_| ()),
        Err(EntryError::BadSignature)
    );
    log.state.clone().apply(&signed).unwrap();
    // And for this conversation: it names the founding entry.
    let change = adds(&log, &alice, &[&phone]);
    let elsewhere = sign_approved(
        Signer {
            account: alice.mask,
            device: &alice.key,
        },
        Some((&alice.root, &[9; 32])),
        log.state.head_sequence + 1,
        Some(log.state.head_hash),
        log.time + 10,
        change,
        None,
    );
    assert!(is_invalid(log.state.clone().apply(&elsewhere).map(|_| ())));
    // Nothing else takes one.
    let leave = PbChange::Leave(pb::Leave {});
    let by_root = judged(&log, &alice, &alice.key, Some(&alice.root), leave);
    assert_eq!(by_root, Err(EntryError::NotAWay));
}

#[test]
fn a_mask_brings_a_new_root_when_it_takes_another_key_off() {
    let (mut log, _, alice) = two();
    let phone = SigningKey::generate();
    let change = adds(&log, &alice, &[&phone]);
    log.try_masked(&alice.mask, &alice.key, Some(&alice.root), change)
        .unwrap();
    let root = Some(&alice.root);
    let next = SigningKey::generate();
    assert_eq!(
        judged(&log, &alice, &alice.key, root, removes(&[&phone], None)),
        Err(EntryError::UnlistedDevice)
    );
    let tablet = SigningKey::generate();
    let PbChange::MaskDevices(mut swaps) = adds(&log, &alice, &[&tablet]) else {
        unreachable!()
    };
    swaps.remove = vec![phone.public().to_vec()];
    let swaps = devices(swaps);
    assert!(is_invalid(judged(&log, &alice, &alice.key, root, swaps)));
    // The one that is taken off doesn't sign for itself and a new root.
    let off = removes(&[&phone], Some(&next));
    assert_eq!(
        judged(&log, &alice, &phone, root, off.clone()),
        Err(EntryError::UnlistedDevice)
    );
    // It may sign out alone.
    judged(&log, &alice, &phone, root, removes(&[&phone], None)).unwrap();
    log.try_masked(&alice.mask, &alice.key, root, off).unwrap();
    assert_eq!(listed(&log, &alice), set_of(&[&alice.key]));
    assert!(log.state.names_key_due);
    assert_eq!(log.state.rights, log.state.head_sequence);
    let member = &log.state.members[&alice.mask].account;
    assert!(member.was_device(&phone.public()));
    assert!(member.had_device(&phone.public(), log.time));
    // What it sent that day before is theirs, as the log says the day alone.
    let over = DAY + CLOCKS_DIFFER_SECONDS;
    assert!(member.had_device(&phone.public(), over - 1));
    assert!(!member.had_device(&phone.public(), over));
    // The old root counts for nothing, and the new one does.
    let tablet = SigningKey::generate();
    let more = adds(&log, &alice, &[&tablet]);
    assert_eq!(
        judged(&log, &alice, &alice.key, root, more.clone()),
        Err(EntryError::NotAWay)
    );
    judged(&log, &alice, &alice.key, Some(&next), more).unwrap();
    Community::replay(&log.entries).unwrap();
}

#[test]
fn a_mask_gets_no_key_or_root_that_was_here() {
    let (mut log, owner, alice) = two();
    let (phone, next) = (SigningKey::generate(), SigningKey::generate());
    let change = adds(&log, &alice, &[&phone]);
    log.try_masked(&alice.mask, &alice.key, Some(&alice.root), change)
        .unwrap();
    let change = removes(&[&phone], Some(&next));
    log.try_masked(&alice.mask, &alice.key, Some(&alice.root), change)
        .unwrap();
    let by = |change| judged(&log, &alice, &alice.key, Some(&next), change);
    let used = [
        &phone,
        &alice.key,
        &alice.root,
        &next,
        &owner.key,
        &owner.root,
    ];
    for key in used {
        assert!(is_invalid(by(adds(&log, &alice, &[key]))));
        assert!(is_invalid(by(removes(&[], Some(key)))));
    }
    // Nor twice in one entry.
    let new = SigningKey::generate();
    assert!(is_invalid(by(adds(&log, &alice, &[&new, &new]))));
    let PbChange::MaskDevices(mut both) = adds(&log, &alice, &[&new]) else {
        unreachable!()
    };
    both.new_root = new.public().to_vec();
    assert!(is_invalid(by(devices(both))));
}

#[test]
fn a_mask_that_left_or_was_kicked_stays_out() {
    let (mut log, owner, alice) = two();
    let kick = PbChange::Kick(pb::Kick {
        member: alice.mask.to_vec(),
        ..Default::default()
    });
    log.try_masked(&owner.mask, &owner.key, None, kick).unwrap();
    assert!(!log.state.is_member(&alice.mask));
    let back = log.joining(&owner, &alice);
    let root = Some(&alice.root);
    assert!(is_invalid(judged(&log, &alice, &alice.key, root, back)));
    // Nor do its keys under another mask.
    let again = Masked {
        key: SigningKey::from_seed(&alice.key.to_seed()),
        ..Masked::new()
    };
    let back = log.joining(&owner, &again);
    let root = Some(&again.root);
    assert!(is_invalid(judged(&log, &again, &again.key, root, back)));
    log.admit_masked(&owner, &Masked::new());
}

#[test]
fn mask_devices_by_table() {
    let (log, owner, alice) = two();
    let new = || SigningKey::generate();
    let (phone, gone) = (new(), new());
    let one = log.listing(&alice.mask, &phone);
    let with = |change: &dyn Fn(&mut pb::MaskDevice)| {
        let mut one = one.clone();
        change(&mut one);
        devices(pb::MaskDevices {
            add: vec![one],
            ..Default::default()
        })
    };
    let for_owner = log.listing(&owner.mask, &phone).consent;
    let elsewhere = mask_consent(&alice.mask, &alice.mask, &phone);
    let others: Vec<SigningKey> = (0..MAX_MASK_KEYS).map(|_| new()).collect();
    let others: Vec<&SigningKey> = others.iter().collect();
    type Is = fn(&Result<(), EntryError>) -> bool;
    let invalid: Is = |r| matches!(r, Err(EntryError::Invalid(_)));
    let good: Is = |r| r.is_ok();
    let table: [(&str, PbChange, Is); 12] = [
        ("as it should be", with(&|_| {}), good),
        ("nothing", devices(pb::MaskDevices::default()), invalid),
        ("a new root alone", removes(&[], Some(&new())), good),
        ("no consent", with(&|one| one.consent.clear()), invalid),
        (
            "consent to another mask",
            with(&|one| one.consent = for_owner.clone()),
            invalid,
        ),
        (
            "consent in another conversation",
            with(&|one| one.consent = elsewhere.clone()),
            invalid,
        ),
        ("no proof", with(&|one| one.sealed_proof.clear()), invalid),
        (
            "a proof of a length that tells",
            with(&|one| one.sealed_proof.push(0)),
            invalid,
        ),
        ("no key", with(&|one| one.key.clear()), |r| {
            *r == Err(EntryError::Malformed)
        }),
        ("too many", adds(&log, &alice, &others), |r| {
            *r == Err(EntryError::Limit("devices"))
        }),
        (
            "as many as there may be",
            adds(&log, &alice, &others[1..]),
            good,
        ),
        (
            "one that isn't listed",
            removes(&[&gone], Some(&new())),
            |r| *r == Err(EntryError::NotFound("device")),
        ),
    ];
    for (name, change, is) in table {
        let result = judged(&log, &alice, &alice.key, Some(&alice.root), change);
        assert!(is(&result), "{name}: {result:?}");
    }
}

#[test]
fn a_mask_with_no_key_left_comes_back_by_its_root() {
    let (mut log, _, alice) = two();
    let root = Some(&alice.root);
    log.try_masked(&alice.mask, &alice.key, root, removes(&[&alice.key], None))
        .unwrap();
    assert!(listed(&log, &alice).is_empty());
    let phone = SigningKey::generate();
    let change = adds(&log, &alice, &[&phone]);
    log.try_masked(&alice.mask, &phone, root, change).unwrap();
    assert_eq!(listed(&log, &alice), set_of(&[&phone]));
    // Whose it is, the first key's proof tells still.
    let mask = log.state.behind(&alice.mask).unwrap().mask().unwrap();
    assert_eq!(*mask.first().0, alice.key.public());
}

#[test]
fn mask_entry_in_a_community_is_refused() {
    let owner = Person::new();
    for kind in [pb::SpaceKind::Community, pb::SpaceKind::Group] {
        let mut log = Log::found_kind(&owner, kind);
        let change = devices(pb::MaskDevices {
            new_root: SigningKey::generate().public().to_vec(),
            ..Default::default()
        });
        assert!(is_invalid(log.try_by(&owner, change).map(|_| ())));
        let (code, joiner) = (b"code", Person::new());
        log.by(&owner, invite(code, 0, 0));
        let PbChange::Join(mut change) = join(&joiner, code) else {
            unreachable!()
        };
        change.root = joiner.id().to_vec();
        let refused = log.try_by(&joiner, PbChange::Join(change)).map(|_| ());
        assert!(is_invalid(refused));
        // Nor does a key approve anything there that is no way of an account.
        log.time += 10;
        let signed = sign_approved(
            owner.signer(),
            Some((&SigningKey::generate(), &log.state.root_hash)),
            log.state.head_sequence + 1,
            Some(log.state.head_hash),
            log.time,
            invite(b"more", 0, 0),
            None,
        );
        let refused = log.state.apply(&signed).map(|_| ());
        assert_eq!(refused, Err(EntryError::NotAWay));
    }
}

#[test]
fn account_entry_in_a_conversation_is_refused() {
    let (mut log, owner, alice) = two();
    let person = Person::new();
    let mut joins = log.joining(&owner, &Masked::new());
    if let PbChange::Join(c) = &mut joins {
        c.steps = person.state.signed();
    }
    let mut named = log.joining(&owner, &Masked::new());
    if let PbChange::Join(c) = &mut named {
        c.sealed_name = vec![1; SEALED_OWN_NAME];
    }
    let invites = |change: fn(&mut pb::CreateInvite)| {
        let mut invite = pb::CreateInvite {
            code_hash: invite_code_hash(b"other").to_vec(),
            code_key: invite_code_key(b"other").public().to_vec(),
            expires_at: 2 * DAY,
            max_uses: 1,
            ..Default::default()
        };
        change(&mut invite);
        PbChange::CreateInvite(invite)
    };
    for change in [
        steps(&person, 0),
        take_over(&person),
        deputy(Some(alice.mask)),
        deputy(None),
        joins,
        named,
        // What somebody is called is in the proof.
        PbChange::SetNickname(pb::SetNickname {
            member: alice.mask.to_vec(),
            nickname: PLACEHOLDER.into(),
            sealed_nickname: vec![1; SEALED_OWN_NAME],
        }),
        // It would name whom it is for, or let the server use the code.
        invites(|c| c.invitee = SigningKey::generate().public().to_vec()),
        invites(|c| c.code_key.clear()),
        // It would let in more than one, for ever, or say when it was made.
        invites(|c| c.max_uses = 0),
        invites(|c| c.max_uses = 2),
        invites(|c| c.expires_at = 0),
        invites(|c| c.expires_at += 1),
        invites(|c| c.expires_at = INVITE_LASTS + 2 * DAY),
        time_out_of(&alice.mask),
        PbChange::SetCommunity(pb::SetCommunity {
            join_policy: Some(pb::JoinPolicy::Open as i32),
            ..Default::default()
        }),
    ] {
        for who in [&owner, &alice] {
            let refused = judged(&log, who, &who.key, None, change.clone());
            assert!(is_invalid(refused), "{change:?}");
        }
    }
    judged(&log, &owner, &owner.key, None, invites(|_| {})).unwrap();
}

/// No password is asked for where members go by masks: its key would name the
/// account. Where they go by accounts it is, in a conversation too.
#[test]
fn mask_gives_rights_without_a_password_and_an_account_does_not() {
    let all = PbChange::EditRole(pb::EditRole {
        role: EVERYONE,
        permissions: Some(Permissions::MANAGE_SERVER.0),
        ..Default::default()
    });
    let (log, owner, alice) = two();
    assert!(!log.state.needs_second(&owner.mask, &all, log.time + 10));
    judged(&log, &owner, &owner.key, None, all.clone()).unwrap();
    // Nor does the root stand in for one.
    let by_root = judged(&log, &owner, &owner.key, Some(&owner.root), all.clone());
    assert_eq!(by_root, Err(EntryError::NotAWay));
    assert!(judged(&log, &alice, &alice.key, None, all.clone()).is_err());
    let person = Person::new();
    for kind in [
        pb::SpaceKind::Community,
        pb::SpaceKind::Group,
        pb::SpaceKind::Direct,
    ] {
        let mut log = Log::found_kind(&person, kind);
        assert!(log.state.mask_space().is_none());
        let plain = log.try_with(&person, None, all.clone()).map(|_| ());
        assert_eq!(plain, Err(EntryError::NeedsSecond));
    }
}

/// Of a log put back to an older state its founder says that it counts, by a key
/// that the others know as theirs.
#[test]
fn a_mask_says_that_a_log_counts_by_a_key_that_is_still_theirs() {
    let (mut log, owner, _) = two();
    let phone = SigningKey::generate();
    let change = adds(&log, &owner, &[&phone]);
    log.try_masked(&owner.mask, &owner.key, Some(&owner.root), change)
        .unwrap();
    let base = log.clone();
    let parted = log.state.head_sequence;
    let change = removes(&[&phone], Some(&SigningKey::generate()));
    log.try_masked(&owner.mask, &owner.key, Some(&owner.root), change)
        .unwrap();
    let says = |key: &SigningKey| {
        let mut there = base.clone();
        let lost = &log.entries[base.entries.len()..];
        let anew = PbChange::NewBeginning(beginnings(parted, lost).remove(0));
        there.try_masked(&owner.mask, key, None, anew).unwrap();
        let since = &there.entries[base.entries.len()..];
        log.state.word_on(&there.state, since)
    };
    assert!(matches!(says(&owner.key), Word::Counts(_)));
    assert_eq!(says(&phone), Word::NotTheOwner(owner.mask));
}

#[test]
fn a_mask_founds_what_it_may() {
    let owner = Masked::new();
    let listing = Masked::listing(&owner.mask, &owner.mask, &owner.key, no_proof());
    let found = pb::Found {
        kind: pb::SpaceKind::Direct as i32,
        name: "Friends".into(),
        names_key_id: NAMED.to_vec(),
        root: owner.mask.to_vec(),
        devices: vec![listing],
        ..Default::default()
    };
    let founds = |change: &dyn Fn(&mut pb::Found), root: Option<&SigningKey>| {
        let mut found = found.clone();
        change(&mut found);
        let signer = Signer {
            account: owner.mask,
            device: &owner.key,
        };
        let signed = match root {
            Some(root) => sign_founding(signer, root, 1000, found),
            None => sign_entry(signer, 0, None, 0, PbChange::Found(found)),
        };
        Community::found(&signed).map(|_| ())
    };
    let root = Some(&owner.root);
    founds(&|_| {}, root).unwrap();
    assert_eq!(founds(&|_| {}, None), Err(EntryError::NeedsSecond));
    assert_eq!(founds(&|_| {}, Some(&owner.key)), Err(EntryError::NotAWay));
    let other = SigningKey::generate().public();
    let refused: [&dyn Fn(&mut pb::Found); 7] = [
        &|c| c.kind = pb::SpaceKind::Community as i32,
        &|c| c.steps = Person::new().state.signed(),
        &|c| c.names_key_id.clear(),
        &|c| c.sealed_own_name = vec![1; SEALED_OWN_NAME],
        &|c| c.root = other.to_vec(),
        &|c| c.devices[0].consent.clear(),
        &|c| c.devices.push(c.devices[0].clone()),
    ];
    for (n, change) in refused.iter().enumerate() {
        assert!(is_invalid(founds(change, root)), "{n}");
    }
    assert_eq!(
        founds(&|c| c.devices.clear(), root),
        Err(EntryError::Malformed)
    );
}

#[test]
fn a_direct_conversation_has_two_masks() {
    let owner = Masked::new();
    let mut log = Log::found_masked(&owner, pb::SpaceKind::Direct, NAMED);
    log.admit_masked(&owner, &Masked::new());
    let third = Masked::new();
    let join = log.joining(&owner, &third);
    assert_eq!(
        judged(&log, &third, &third.key, Some(&third.root), join),
        Err(EntryError::Limit("members"))
    );
}

/// A record put back to before a key was taken off, that went on from there,
/// is told to lack that, and no word of the key counts here.
#[test]
fn a_mask_key_taken_off_stays_off_where_records_part() {
    let (mut log, _, alice) = two();
    let phone = SigningKey::generate();
    let change = adds(&log, &alice, &[&phone]);
    log.try_masked(&alice.mask, &alice.key, Some(&alice.root), change)
        .unwrap();
    let (base, mut there) = (log.clone(), log.clone());
    let next = SigningKey::generate();
    let change = removes(&[&phone], Some(&next));
    log.try_masked(&alice.mask, &alice.key, Some(&alice.root), change)
        .unwrap();
    // The stolen phone lists one more there.
    let tablet = SigningKey::generate();
    let change = adds(&there, &alice, &[&tablet]);
    there
        .try_masked(&alice.mask, &phone, Some(&alice.root), change)
        .unwrap();
    let lacks = log.state.lacked_by(&there.state, &base.state, log.time);
    let lacks: Vec<_> = lacks.iter().map(|l| (&l.what, &l.again)).collect();
    assert_eq!(lacks, [(&Lacked::Devices(alice.mask), &None)]);
    assert!(
        there
            .state
            .lacked_by(&log.state, &base.state, log.time)
            .is_empty()
    );
    let (here, other) = (
        log.state.behind(&alice.mask).unwrap(),
        there.state.behind(&alice.mask).unwrap(),
    );
    assert!(!here.follows(other) && other.follows(here));
    let takes = |device: &SigningKey| {
        log.state
            .takes_device(&alice.mask, &device.public(), Some(other))
    };
    assert!(takes(&alice.key) && !takes(&phone) && !takes(&tablet));
    // What the root before approved there, or the one that counts, is theirs;
    // not what another did.
    let first = base.state.behind(&alice.mask).unwrap();
    let way = |root: &SigningKey| first.takes_way(&root.public(), 0, Some(here));
    assert!(way(&alice.root) && way(&next) && !way(&phone));
    assert!(!here.takes_way(&alice.root.public(), 0, Some(other)));
    // What was only added goes on from either.
    let before = base.state.behind(&alice.mask).unwrap();
    assert!(before.follows(other) && other.follows(before));
}

/// Nobody comes back by an invite of their own, nor does a lost device bring
/// somebody in by one it made.
#[test]
fn an_invite_of_a_mask_ends_with_it_and_with_its_root() {
    let kick = |who: &Masked| {
        PbChange::Kick(pb::Kick {
            member: who.mask.to_vec(),
            ..Default::default()
        })
    };
    let (mut log, owner, alice) = two();
    log.time = 5 * DAY;
    let again = Masked::new();
    let join = log.joining(&alice, &again);
    let root = Some(&again.root);
    judged(&log, &again, &again.key, root, join.clone()).unwrap();
    let ban = PbChange::Ban(pb::Ban {
        member: alice.mask.to_vec(),
        ..Default::default()
    });
    let leave = PbChange::Leave(pb::Leave {});
    let next = SigningKey::generate();
    let ends = [
        (&owner, None, kick(&alice)),
        (&owner, None, ban),
        (&alice, None, leave),
        (&alice, Some(&alice.root), removes(&[], Some(&next))),
    ];
    for (who, by, change) in ends {
        let mut log = log.clone();
        log.try_masked(&who.mask, &who.key, by, change).unwrap();
        assert!(log.state.names_key_due);
        // The proof of the code names the newest entry.
        let PbChange::Join(mut join) = join.clone() else {
            unreachable!()
        };
        join.code_proof = log.code_proof(&again.mask);
        let refused = judged(&log, &again, &again.key, root, PbChange::Join(join));
        assert_eq!(
            refused,
            Err(EntryError::Invalid("the invite is no longer valid"))
        );
    }
    // Another key beside it changes nothing.
    let phone = SigningKey::generate();
    let change = adds(&log, &alice, &[&phone]);
    log.try_masked(&alice.mask, &alice.key, Some(&alice.root), change)
        .unwrap();
    let PbChange::Join(mut join) = join else {
        unreachable!()
    };
    join.code_proof = log.code_proof(&again.mask);
    let join = PbChange::Join(join);
    // It works through the day it names, and not after.
    log.time = 12 * DAY + DAY / 2;
    judged(&log, &again, &again.key, root, join.clone()).unwrap();
    // By the clock as well, which the server and the apps ask.
    let invite = log.state.invites.values().find(|i| i.uses == 0).unwrap();
    let late = |now| log.state.is_late(invite, now);
    assert!(!late(12 * DAY) && !late(13 * DAY - 1) && late(13 * DAY));
    log.time = 13 * DAY;
    assert!(is_invalid(judged(&log, &again, &again.key, root, join)));
}

#[test]
fn an_entry_among_masks_says_the_day_alone() {
    let (mut log, _, alice) = two();
    log.time = 3 * DAY + 5_000;
    assert_eq!(log.state.dated(log.time), 3 * DAY);
    let signed = |log: &Log, at| {
        sign_approved(
            Signer {
                account: alice.mask,
                device: &alice.key,
            },
            None,
            log.state.head_sequence + 1,
            Some(log.state.head_hash),
            at,
            PbChange::Leave(pb::Leave {}),
            None,
        )
    };
    for at in [3 * DAY + 5_000, 3 * DAY - 1, 1] {
        let refused = log.state.clone().apply(&signed(&log, at)).map(|_| ());
        assert!(is_invalid(refused), "{at}");
    }
    log.state.clone().apply(&signed(&log, 3 * DAY)).unwrap();
    // Nor is it dated before the last one.
    log.state.head_time = 4 * DAY;
    assert_eq!(log.state.dated(log.time), 4 * DAY);
    // The founding entry neither.
    let founder = Masked::new();
    let first = Log::found_masked(&founder, pb::SpaceKind::Group, NAMED);
    let (mut entry, _) = open_entry(&first.entries[0]).unwrap();
    entry.created_at = 1_000;
    let signed = founder
        .key
        .sign(Purpose::CommunityEntry, entry.encode_to_vec());
    let signed = founder
        .root
        .sign_second(Purpose::CommunityEntry, signed)
        .unwrap();
    assert!(is_invalid(Community::found(&signed).map(|_| ())));
    // Where members go by accounts the second stays.
    let plain = Log::found(&Person::new()).state;
    assert_eq!(plain.dated(5_000), 5_000);

    // Made now is what says today, or yesterday just after midnight.
    let of_now = |at, now| is_of_now(true, at, now, 300);
    assert!(of_now(3 * DAY, 3 * DAY + 80_000));
    assert!(of_now(2 * DAY, 3 * DAY + 299) && !of_now(2 * DAY, 3 * DAY + 300));
    assert!(of_now(4 * DAY, 4 * DAY - 300) && !of_now(4 * DAY, 4 * DAY - 301));
    assert!(is_of_now(false, 700, 1_000, 300) && !is_of_now(false, 699, 1_000, 300));
}

/// A message may be as young as the end of the day the timer was changed on.
#[test]
fn messages_among_masks_may_be_timed_a_day_longer() {
    let (mut log, owner, _) = two();
    log.time = 3 * DAY + 50_000;
    let timer = |seconds| {
        PbChange::SetCommunity(pb::SetCommunity {
            message_timer_seconds: Some(seconds),
            ..Default::default()
        })
    };
    for seconds in [2 * DAY as u32, 0] {
        log.try_masked(&owner.mask, &owner.key, None, timer(seconds))
            .unwrap();
    }
    assert!(log.state.has_timed_messages(log.time + 2 * DAY));
    assert!(!log.state.has_timed_messages(6 * DAY));
}
