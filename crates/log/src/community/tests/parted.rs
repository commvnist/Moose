//! What a server put back to an older state, that went on from there, lacks
//! ([`super::super::parted`]).

use super::*;

/// How things stood where the two records part.
struct Base {
    log: Log,
    owner: Person,
    cleo: Person,
    dave: Person,
    bot: BotKeys,
    role: Id,
    other: Id,
    room: Id,
    group: Id,
}

impl Base {
    fn new() -> Self {
        let [owner, cleo, dave] = [(); 3].map(|()| Person::new());
        let bot = BotKeys::new();
        let mut log = Log::found(&owner);
        log.admit(&owner, &cleo);
        log.admit(&owner, &dave);
        let mut makes = |change| log.by(&owner, change).sequence;
        let role = makes(role(
            "Helpers",
            Permissions::SEND_MESSAGES | Permissions::KICK_MEMBERS,
        ));
        let other = makes(super::role("Others", Permissions::NONE));
        makes(set_roles(&cleo, &[role]));
        let group = makes(category("all"));
        let room = makes(channel("room", group));
        makes(add_bot(
            &bot,
            vec![grant(room, VIEW | Permissions::SEND_MESSAGES)],
        ));
        makes(invite(b"open", 0, 0));
        makes(set(pb::SetCommunity {
            join_policy: Some(pb::JoinPolicy::Open as i32),
            ..Default::default()
        }));
        Base {
            log,
            owner,
            cleo,
            dave,
            bot,
            role,
            other,
            room,
            group,
        }
    }

    /// What `theirs`, the server's record after `there`, lacks of this one
    /// after `here`.
    fn lacks(&self, here: &Log, there: &Log) -> Vec<Lack> {
        let now = here.time.max(there.time);
        here.state.lacked_by(&there.state, &self.log.state, now)
    }

    /// What stands in `there`, the server's record, that `here` has to judge.
    fn stands(&self, here: &Log, there: &Log) -> Vec<Stands> {
        stands(&self.log, here, there)
    }
}

/// What stands in `there`, which parts from `here` after `base`, beside what
/// it lacks.
pub(super) fn stands(base: &Log, here: &Log, there: &Log) -> Vec<Stands> {
    let now = here.time.max(there.time);
    let (since, ours) = (after_fork(here, base), here.state.clone());
    let mut onward = Onward::new(base.state.clone(), ours, &since);
    for signed in after_fork(there, base) {
        onward.take(&signed).unwrap();
    }
    let lacks = here.state.lacked_by(&there.state, &base.state, now);
    onward.stands(&lacks, now)
}

fn set(change: pb::SetCommunity) -> PbChange {
    PbChange::SetCommunity(change)
}

/// `who` loses every device and comes back on a new one.
fn moves(log: &mut Log, who: &Person) -> Person {
    let (mut now, held) = (who.clone(), who.state.steps().len());
    now.come_back();
    log.by(&now, steps(&now, held));
    now
}

/// Each thing that can be taken away or decided: it is named where the server
/// lacks it, nothing is where it was done there too, and what is done again
/// makes it so there.
#[test]
fn whatever_was_taken_away_is_named_and_done_again() {
    use pb::set_overwrite::Target;
    let b = Base::new();
    let none = Permissions::NONE;
    let send = Permissions::SEND_MESSAGES;
    let (role, room, cleo, dave) = (b.role, b.room, b.cleo.id(), b.dave.id());
    let everyone = Subject::Role(EVERYONE);
    let cases: Vec<(PbChange, Vec<Lacked>)> = vec![
        (kick(&b.cleo), vec![Lacked::Removed(cleo)]),
        (ban(&b.cleo), vec![Lacked::Banned(cleo)]),
        (remove_bot(&b.bot), vec![Lacked::Removed(b.bot.person.id())]),
        (
            PbChange::Timeout(pb::Timeout {
                member: dave.to_vec(),
                until: 1_000_000,
                ..Default::default()
            }),
            vec![Lacked::TimedOut(dave)],
        ),
        (set_roles(&b.cleo, &[]), vec![Lacked::Roles(cleo)]),
        (
            PbChange::EditBot(pb::EditBot {
                bot: b.bot.person.id().to_vec(),
                grants: vec![grant(room, VIEW)],
                card: None,
            }),
            vec![Lacked::Grants(b.bot.person.id())],
        ),
        (
            PbChange::DeleteRole(pb::DeleteRole { role }),
            vec![Lacked::RoleDeleted(role)],
        ),
        (
            PbChange::EditRole(pb::EditRole {
                role,
                permissions: Some(send.0),
                ..Default::default()
            }),
            vec![Lacked::Role(role)],
        ),
        (
            overwrite(Target::Channel(room), everyone, none, send),
            vec![Lacked::InChannel(room, everyone)],
        ),
        (
            overwrite(Target::Category(b.group), everyone, none, send),
            vec![Lacked::InCategory(b.group, everyone)],
        ),
        (
            PbChange::RevokeInvite(pb::RevokeInvite {
                code_hash: invite_code_hash(b"open").to_vec(),
            }),
            vec![Lacked::Invite(invite_code_hash(b"open"))],
        ),
        (
            set(pb::SetCommunity {
                join_policy: Some(pb::JoinPolicy::InviteOnly as i32),
                ..Default::default()
            }),
            vec![Lacked::Joining],
        ),
        (
            set(pb::SetCommunity {
                verification_level: Some(pb::VerificationLevel::Approval as i32),
                ..Default::default()
            }),
            vec![Lacked::Verification],
        ),
        (
            set(pb::SetCommunity {
                retention_days: Some(7),
                ..Default::default()
            }),
            vec![Lacked::Retention],
        ),
        (
            set(pb::SetCommunity {
                message_timer_seconds: Some(86_400),
                ..Default::default()
            }),
            vec![Lacked::Timer],
        ),
    ];
    for (change, lacked) in cases {
        let (mut here, mut there) = (b.log.clone(), b.log.clone());
        here.by(&b.owner, change.clone());
        there.by(&b.owner, channel("meanwhile", 0));
        let lacks = b.lacks(&here, &there);
        let what: Vec<_> = lacks.iter().map(|lack| lack.what.clone()).collect();
        assert_eq!(what, lacked, "{change:?}");
        for lack in lacks {
            let again = lack.again.unwrap();
            there.try_by(&b.owner, again).unwrap();
        }
        assert_eq!(b.lacks(&here, &there), [], "{change:?}");
        // The other way about nothing was taken here.
        let nothing = there.state.lacked_by(&here.state, &b.log.state, here.time);
        assert_eq!(nothing, [], "{change:?}");
    }
    // What nobody does again unasked.
    let (mut here, there) = (b.log.clone(), b.log.clone());
    here.by(
        &b.owner,
        PbChange::DeleteChannel(pb::DeleteChannel { channel: room }),
    );
    let lacks = b.lacks(&here, &there);
    let what: Vec<_> = lacks.iter().map(|l| (&l.what, l.again.is_some())).collect();
    assert_eq!(what, [(&Lacked::Channel(room), false)]);
}

/// Who was removed or banned here is known there whichever device they have by
/// then.
#[test]
fn who_was_removed_is_found_there_on_a_new_device() {
    for (how, twice) in [
        ("kick", false),
        ("kick", true),
        ("ban", false),
        ("leave", false),
    ] {
        let b = Base::new();
        let (mut here, mut there) = (b.log.clone(), b.log.clone());
        let named = b.cleo.id();
        let expected = match how {
            "kick" => {
                here.by(&b.owner, kick(&b.cleo));
                Lacked::Removed(named)
            }
            "ban" => {
                here.by(&b.owner, ban(&b.cleo));
                Lacked::Banned(named)
            }
            _ => {
                here.by(&b.cleo, PbChange::Leave(pb::Leave::default()));
                Lacked::Left(named)
            }
        };
        let mut now = moves(&mut there, &b.cleo);
        if twice {
            now = moves(&mut there, &now);
        }
        let lacks = b.lacks(&here, &there);
        let [lack] = &lacks[..] else {
            panic!("{how} {twice} {lacks:?}");
        };
        assert_eq!(
            (&lack.what, lack.there),
            (&expected, Some(now.id())),
            "{how}"
        );
        let there_too = there.try_by(&b.owner, lack.again.clone().unwrap());
        there_too.unwrap();
        assert!(!there.state.is_member(&now.id()), "{how}");
        assert_eq!(b.lacks(&here, &there), [], "{how}");
    }
}

/// They had a new device here as they were removed: there they have the one
/// before.
#[test]
fn who_changed_devices_and_was_removed_then_is_found() {
    let b = Base::new();
    let (mut here, there) = (b.log.clone(), b.log.clone());
    let new = moves(&mut here, &b.cleo);
    here.by(&b.owner, kick(&new));
    let lacks = b.lacks(&here, &there);
    let [lack] = &lacks[..] else {
        panic!("{lacks:?}");
    };
    assert_eq!(lack.what, Lacked::Removed(b.cleo.id()));
    assert_eq!(lack.there, Some(b.cleo.id()));
}

/// Whoever holds what somebody replaced has no place there unnoticed.
#[test]
fn ways_replaced_here_that_count_there_are_named_and_replaced_again() {
    let b = Base::new();
    let who = b.cleo.id();
    let (mut here, mut there) = (b.log.clone(), b.log.clone());
    // A device more is nothing that was taken away.
    let mut cleo = b.cleo.clone();
    cleo.add_device();
    here.by(&cleo, steps(&cleo, 1));
    assert_eq!(b.lacks(&here, &there), []);
    // The devices stay, and the recovery key from before counts there.
    let way = cleo.recovery.signing_key();
    cleo.renew_by(&way, |draft| {
        draft.recovery(&RecoveryKey::generate().signing_key())
    });
    here.by(&cleo, steps(&cleo, 2));
    let lacks = b.lacks(&here, &there);
    let [lack] = &lacks[..] else {
        panic!("{lacks:?}");
    };
    assert_eq!((&lack.what, lack.there), (&Lacked::Devices(who), Some(who)));
    let mut stolen = there.clone();
    there.by(&b.owner, lack.again.clone().unwrap());
    assert_eq!(b.lacks(&here, &there), []);
    let account = |log: &Log| log.state.members[&who].account.clone();
    assert_eq!(account(&there), account(&here));

    // Somebody used it there meanwhile: neither chain takes the other's place,
    // and a person has to see to it.
    let thief = moves(&mut stolen, &b.cleo);
    assert_eq!(b.lacks(&here, &stolen), []);
    let stands = b.stands(&here, &stolen);
    assert_eq!(stands.len(), 1, "{stands:?}");
    assert_eq!(stands[0].what, Undue::Devices(who));
    assert!(!stands[0].by_right());
    assert!(!here.state.lists_device(&who, &thief.device.public()));
}

/// A device removed here counts there, until the removal is brought there too.
#[test]
fn a_device_removed_here_that_counts_there_is_named() {
    let b = Base::new();
    let mut who = Person::new();
    let phone = who.add_device();
    let mut base = b.log.clone();
    base.by(&who, join(&who, b""));
    let (mut here, mut there) = (base.clone(), base.clone());
    who.remove(&phone.public());
    here.by(&who, steps(&who, 2));
    let lacks = |there: &Log| {
        let now = here.time.max(there.time);
        here.state.lacked_by(&there.state, &base.state, now)
    };
    let found = lacks(&there);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].what, Lacked::Devices(who.id()));
    assert_eq!(found[0].there, Some(who.id()));
    there.by(&b.owner, found[0].again.clone().unwrap());
    assert!(!there.state.lists_device(&who.id(), &phone.public()));
    assert_eq!(lacks(&there), []);
    // The other way about nothing was taken.
    let nothing = there.state.lacked_by(&here.state, &base.state, here.time);
    assert_eq!(nothing, []);
}

/// Doing it again takes nothing that was given there since, and what was
/// taken and given back here is nothing missing.
#[test]
fn doing_it_again_takes_no_more_than_was_taken() {
    let b = Base::new();
    let (mut here, mut there) = (b.log.clone(), b.log.clone());
    here.by(&b.owner, set_roles(&b.cleo, &[]));
    there.by(&b.owner, set_roles(&b.cleo, &[b.role, b.other]));
    let bot = |may| {
        PbChange::EditBot(pb::EditBot {
            bot: b.bot.person.id().to_vec(),
            grants: vec![grant(b.room, may)],
            card: None,
        })
    };
    here.by(&b.owner, bot(VIEW));
    there.by(
        &b.owner,
        bot(VIEW | Permissions::SEND_MESSAGES | Permissions::ATTACH_FILES),
    );
    for lack in b.lacks(&here, &there) {
        there.by(&b.owner, lack.again.unwrap());
    }
    assert_eq!(
        there.state.members[&b.cleo.id()].roles,
        BTreeSet::from([b.other])
    );
    let grants = &there.state.members[&b.bot.person.id()]
        .bot
        .as_ref()
        .unwrap()
        .grants;
    assert_eq!(grants[&b.room], VIEW | Permissions::ATTACH_FILES);

    let (mut here, there) = (b.log.clone(), b.log.clone());
    here.by(&b.owner, set_roles(&b.cleo, &[]));
    here.by(&b.owner, set_roles(&b.cleo, &[b.role]));
    here.by(&b.owner, kick(&b.dave));
    here.by(&b.owner, invite(b"again", 0, 0));
    here.by(&b.dave, join(&b.dave, b"again"));
    assert_eq!(b.lacks(&here, &there), []);
}

/// An invite used up here and open there is a way in again only once nobody
/// who came by one since is missing there: they may need it to get back.
#[test]
fn a_used_up_invite_is_a_way_in_once_nobody_needs_it() {
    let mut b = Base::new();
    b.log.by(&b.owner, invite(b"once", 0, 1));
    b.log.by(&b.owner, invite(b"twice", 0, 2));
    let hash = invite_code_hash(b"once");
    let came = Person::new();
    let mut here = b.log.clone();
    here.by(&came, join(&came, b"once"));
    // By another way, so that the one is still open there.
    let mut both = b.log.clone();
    both.admit(&b.owner, &came);
    let mut kicked = here.clone();
    kicked.by(&b.owner, kick(&came));
    let mut uses_left = b.log.clone();
    uses_left.by(&came, join(&came, b"twice"));
    let there = b.log.clone();
    for (name, here, there, named) in [
        ("missing there", &here, &there, false),
        ("in both", &here, &both, true),
        ("removed since", &kicked, &there, true),
        ("uses left", &uses_left, &there, false),
    ] {
        let lacks = b.lacks(here, there);
        let what: Vec<_> = lacks.iter().map(|lack| lack.what.clone()).collect();
        let expected = if named {
            vec![Lacked::Invite(hash)]
        } else {
            vec![]
        };
        assert_eq!(what, expected, "{name}");
        if named {
            let again = PbChange::RevokeInvite(pb::RevokeInvite {
                code_hash: hash.to_vec(),
            });
            assert_eq!(lacks[0].again, Some(again), "{name}");
        }
        // The same of a server's record that went on.
        let since = after_fork(here, &b.log);
        let mut onward = Onward::new(b.log.state.clone(), here.state.clone(), &since);
        for signed in after_fork(there, &b.log) {
            onward.take(&signed).unwrap();
        }
        let stands = onward.stands(&[], here.time.max(there.time));
        let open = |stands: &Stands| stands.what == Undue::Invite(hash);
        assert_eq!(stands.iter().any(open), named, "{name}");
    }
}

/// Somebody this record never knew is nobody's removal, nor is one who was
/// out where the two part and was let in there since, unless they were banned
/// here meanwhile.
#[test]
fn who_came_there_since_is_not_missing() {
    let b = Base::new();
    let mut base = b.log.clone();
    base.by(&b.owner, kick(&b.dave));
    let (mut here, mut there) = (base.clone(), base.clone());
    there.admit(&b.owner, &Person::new());
    there.by(&b.owner, invite(b"again", 0, 0));
    there.by(&b.dave, join(&b.dave, b"again"));
    let lacks = |here: &Log, there: &Log| {
        let now = here.time.max(there.time);
        here.state.lacked_by(&there.state, &base.state, now)
    };
    assert_eq!(lacks(&here, &there), []);
    here.by(&b.owner, ban(&b.dave));
    let found = lacks(&here, &there);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].what, Lacked::Banned(b.dave.id()));
    // And where they aren't in there, they could come back.
    let found = lacks(&here, &base);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].what, Lacked::BannedOut(b.dave.id()));
}
