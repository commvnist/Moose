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
    hook: Id,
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
        let hook = makes(PbChange::CreateWebhook(pb::CreateWebhook {
            channel: room,
            name: "news".into(),
            token_hash: vec![1; 32],
            ..Default::default()
        }));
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
            hook,
        }
    }

    /// What `theirs`, the server's record after `there`, lacks of this one
    /// after `here`.
    fn lacks(&self, here: &Log, there: &Log) -> Vec<Lack> {
        let me = self.owner.id();
        let now = here.time.max(there.time);
        here.state
            .lacked_by(&there.state, &self.log.state, &me, now)
    }
}

fn set(change: pb::SetCommunity) -> PbChange {
    PbChange::SetCommunity(change)
}

/// `who` changes their keys to those of `new`, whose recovery key they keep.
fn moves(log: &mut Log, who: &Person, new: &SigningKey) -> Person {
    let statement = sign_rotation(&who.recovery, who.id(), new.public(), log.time);
    log.try_key(new, rotate(statement, who.document_by(new, 2)))
        .unwrap();
    Person {
        key: SigningKey::from_seed(&new.to_seed()),
        recovery: who.clone().recovery,
    }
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
            PbChange::DeleteWebhook(pb::DeleteWebhook { webhook: b.hook }),
            vec![Lacked::Webhook(b.hook)],
        ),
        (
            PbChange::RotateWebhook(pb::RotateWebhook {
                webhook: b.hook,
                token_hash: vec![2; 32],
            }),
            vec![Lacked::WebhookAddress(b.hook)],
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
        let nothing = there
            .state
            .lacked_by(&here.state, &b.log.state, &b.owner.id(), here.time);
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

/// Who was removed or banned here is known there by whichever key they have
/// by then, and removed by that.
#[test]
fn who_was_removed_is_found_there_after_changing_keys() {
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
        let mut now = moves(&mut there, &b.cleo, &SigningKey::generate());
        if twice {
            now = moves(&mut there, &now, &SigningKey::generate());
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

/// Removed here by a key of after the backup: there they have the one before.
#[test]
fn who_changed_keys_and_was_removed_then_is_found_by_the_old_one() {
    let b = Base::new();
    let (mut here, there) = (b.log.clone(), b.log.clone());
    let new = moves(&mut here, &b.cleo, &SigningKey::generate());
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
fn keys_replaced_here_that_count_there_are_named() {
    let b = Base::new();
    let named = b.cleo.id();
    // The key itself: the old one counts, or somebody made another of it.
    let (mut here, mut there) = (b.log.clone(), b.log.clone());
    moves(&mut here, &b.cleo, &SigningKey::generate());
    let what = |lacks: Vec<Lack>| -> Vec<Lacked> { lacks.into_iter().map(|l| l.what).collect() };
    assert_eq!(what(b.lacks(&here, &there)), [Lacked::Keys(named, true)]);
    let thief = moves(&mut there, &b.cleo, &SigningKey::generate());
    let lacks = b.lacks(&here, &there);
    assert_eq!(lacks[0].there, Some(thief.id()));
    assert_eq!(what(lacks), [Lacked::Keys(named, false)]);

    // The recovery key.
    let (mut here, mut there) = (b.log.clone(), b.log.clone());
    let changes = |log: &Log, next: &RecoveryKey| {
        let statement = sign_recovery_change(&b.cleo.recovery, named, next.public(), log.time);
        PbChange::ChangeRecovery(pb::ChangeRecovery {
            statement: Some(statement),
        })
    };
    let change = changes(&here, &RecoveryKey::generate());
    here.by(&b.cleo, change.clone());
    assert_eq!(what(b.lacks(&here, &there)), [Lacked::Recovery(named)]);
    // Nor by one that moves the key with it, which the new one would refuse.
    let mut stolen = there.clone();
    moves(&mut stolen, &b.cleo, &SigningKey::generate());
    assert_eq!(what(b.lacks(&here, &stolen)), [Lacked::Recovery(named)]);
    there.by(&b.cleo, change);
    assert_eq!(b.lacks(&here, &there), []);
}

/// A device removed here counts there.
#[test]
fn a_device_removed_here_that_counts_there_is_named() {
    let b = Base::new();
    let who = Person::new();
    let device = SigningKey::generate();
    let document = |version, revoked: Vec<PublicKey>| {
        sign_document(
            &who.key,
            &DocumentContent {
                recovery: who.recovery.public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Someone".into(),
                devices: vec![issue_device_certificate(&who.key, device.public(), "A", 1)],
                revoked,
                version,
            },
        )
    };
    let mut base = b.log.clone();
    base.by(
        &who,
        PbChange::Join(pb::Join {
            identity_document: Some(document(1, vec![])),
            ..Default::default()
        }),
    );
    let (mut here, there) = (base.clone(), base.clone());
    let removes = PbChange::UpdateIdentity(pb::UpdateIdentity {
        document: Some(document(2, vec![device.public()])),
    });
    here.by(&who, removes);
    let lacks = here
        .state
        .lacked_by(&there.state, &base.state, &b.owner.id(), here.time);
    assert_eq!(lacks.len(), 1, "{lacks:?}");
    assert_eq!(lacks[0].what, Lacked::Devices(who.id()));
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
        let (me, now) = (b.owner.id(), here.time.max(there.time));
        here.state.lacked_by(&there.state, &base.state, &me, now)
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

/// A library made at the server that went on is one here too.
#[test]
fn a_library_stays_one_going_onward() {
    let b = Base::new();
    let mut there = b.log.clone();
    let made = PbChange::CreateChannel(pb::CreateChannel {
        name: "downloads".into(),
        library: true,
        ..Default::default()
    });
    let library = there.by(&b.owner, made).sequence;
    let mut onward = Onward::new(b.log.state.clone(), b.log.state.clone(), &[]);
    for signed in after_fork(&there, &b.log) {
        onward.take(&signed).unwrap();
    }
    assert!(onward.here().channels[&library].library);
}

/// Tags are names: what the server's record did to them changes none here,
/// also where the same entry changes more.
#[test]
fn tags_keep_their_names_going_onward() {
    let mut b = Base::new();
    let made = PbChange::CreateChannel(pb::CreateChannel {
        name: "ideas".into(),
        forum: true,
        ..Default::default()
    });
    let forum = b.log.by(&b.owner, made).sequence;
    let tagged = |name: &str, slowmode_seconds| {
        let tag = pb::ForumTag {
            id: 1,
            name: name.into(),
            sealed_name: Vec::new(),
        };
        PbChange::EditChannel(pb::EditChannel {
            channel: forum,
            tags: Some(pb::ForumTags { tags: vec![tag] }),
            slowmode_seconds,
            ..Default::default()
        })
    };
    b.log.by(&b.owner, tagged("bug", None));
    let mut there = b.log.clone();
    there.by(&b.owner, tagged("fault", Some(30)));
    let mut onward = Onward::new(b.log.state.clone(), b.log.state.clone(), &[]);
    for signed in after_fork(&there, &b.log) {
        onward.take(&signed).unwrap();
    }
    let channel = &onward.here().channels[&forum];
    assert_eq!(channel.slowmode_seconds, 30);
    assert_eq!(channel.tags[0].name, "bug");
}

/// Signed sending that a server's record turned on is off here: it lasts a
/// while, and somebody here can turn it on.
#[test]
fn going_onward_leaves_it_off() {
    let b = Base::new();
    let mut there = b.log.clone();
    let on = PbChange::EditChannel(pb::EditChannel {
        channel: b.room,
        signed_until: Some(there.time + 3600),
        ..Default::default()
    });
    there.by(&b.owner, on);
    assert!(there.state.channels[&b.room].signed_until > 0);
    let mut onward = Onward::new(b.log.state.clone(), b.log.state.clone(), &[]);
    for signed in after_fork(&there, &b.log) {
        onward.take(&signed).unwrap();
    }
    assert_eq!(onward.here().channels[&b.room].signed_until, 0);
}
