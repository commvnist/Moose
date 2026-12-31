#[path = "tests/names_test.rs"]
mod names_test;
use names_test as names;

use super::*;
use moose_identity::address::Address;
use moose_identity::identity::{
    DocumentContent, RecoveryKey, issue_device_certificate, sign_document, sign_recovery_change,
    sign_rotation, verify_document,
};
use moose_proto::encoding::{WireType, encode_key, encode_varint};
use names::{NamesKey, NamesKeys, PLACEHOLDER};

mod carried;
mod parted;
mod shadows;

struct Person {
    key: SigningKey,
    recovery: RecoveryKey,
}

impl Clone for Person {
    fn clone(&self) -> Self {
        Self {
            key: SigningKey::from_seed(&self.key.to_seed()),
            recovery: RecoveryKey::parse(&self.recovery.to_display()).unwrap(),
        }
    }
}

impl Person {
    fn new() -> Self {
        Self {
            key: SigningKey::generate(),
            recovery: RecoveryKey::generate(),
        }
    }

    fn id(&self) -> PublicKey {
        self.key.public()
    }

    fn document_by(&self, key: &SigningKey, version: u64) -> Signed {
        sign_document(
            key,
            &DocumentContent {
                recovery: self.recovery.public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Someone".into(),
                devices: vec![],
                revoked: vec![],
                version,
            },
        )
    }

    fn document(&self) -> Signed {
        self.document_by(&self.key, 1)
    }
}

/// A log under construction and the state it replays to.
#[derive(Clone)]
struct Log {
    entries: Vec<Signed>,
    state: Community,
    time: u64,
}

impl Log {
    fn found(owner: &Person) -> Self {
        Self::found_kind(owner, pb::SpaceKind::Community)
    }

    fn found_kind(owner: &Person, kind: pb::SpaceKind) -> Self {
        let change = PbChange::Found(pb::Found {
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Friends".into(),
            owner_document: Some(owner.document()),
            kind: kind as i32,
        });
        let first = sign_entry(&owner.key, 0, None, 1000, change);
        let (state, _) = Community::found(&first).unwrap();
        Log {
            entries: vec![first],
            state,
            time: 1000,
        }
    }

    fn next(&mut self, author: &SigningKey, change: PbChange) -> Signed {
        self.time += 10;
        sign_entry(
            author,
            self.state.head_sequence + 1,
            Some(self.state.head_hash),
            self.time,
            change,
        )
    }

    fn try_key(&mut self, author: &SigningKey, change: PbChange) -> Result<Applied, EntryError> {
        let signed = self.next(author, change);
        let applied = self.state.apply(&signed)?;
        self.entries.push(signed);
        Ok(applied)
    }

    fn try_by(&mut self, author: &Person, change: PbChange) -> Result<Applied, EntryError> {
        self.try_key(&author.key, change)
    }

    fn by(&mut self, author: &Person, change: PbChange) -> Applied {
        self.try_by(author, change).unwrap()
    }

    /// Adds a member through a fresh invite created by `inviter`.
    fn admit(&mut self, inviter: &Person, person: &Person) {
        let code = person.id().to_vec();
        self.by(inviter, invite(&code, 0, 0));
        self.by(person, join(person, &code));
    }
}

fn invite(code: &[u8], expires_at: u64, max_uses: u32) -> PbChange {
    PbChange::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        expires_at,
        max_uses,
        ..Default::default()
    })
}

fn join(person: &Person, code: &[u8]) -> PbChange {
    PbChange::Join(pb::Join {
        invite_code: code.to_vec(),
        identity_document: Some(person.document()),
        ..Default::default()
    })
}

fn role(name: &str, permissions: Permissions) -> PbChange {
    PbChange::CreateRole(pb::CreateRole {
        sealed_name: Default::default(),
        name: name.into(),
        color: 0,
        permissions: permissions.0,
        hoist: false,
        mentionable: false,
    })
}

fn set_roles(member: &Person, roles: &[Id]) -> PbChange {
    PbChange::SetMemberRoles(pb::SetMemberRoles {
        member: member.id().to_vec(),
        roles: roles.to_vec(),
    })
}

fn channel(name: &str, category: Id) -> PbChange {
    PbChange::CreateChannel(pb::CreateChannel {
        forum: false,
        sealed_name: Default::default(),
        sealed_topic: Default::default(),
        kind: pb::ChannelKind::Text as i32,
        name: name.into(),
        category,
        topic: String::new(),
        position: 0,
        ..Default::default()
    })
}

fn category(name: &str) -> PbChange {
    PbChange::CreateCategory(pb::CreateCategory {
        sealed_name: Default::default(),
        name: name.into(),
        position: 0,
    })
}

fn overwrite(
    target: pb::set_overwrite::Target,
    subject: Subject,
    allow: Permissions,
    deny: Permissions,
) -> PbChange {
    PbChange::SetOverwrite(pb::SetOverwrite {
        target: Some(target),
        subject: Some(match subject {
            Subject::Role(id) => pb::set_overwrite::Subject::Role(id),
            Subject::Member(key) => pb::set_overwrite::Subject::Member(key.to_vec()),
        }),
        allow: allow.0,
        deny: deny.0,
    })
}

fn kick(member: &Person) -> PbChange {
    PbChange::Kick(pb::Kick {
        member: member.id().to_vec(),
        ..Default::default()
    })
}

fn ban(member: &Person) -> PbChange {
    PbChange::Ban(pb::Ban {
        sealed_reason: Default::default(),
        member: member.id().to_vec(),
        reason: String::new(),
    })
}

fn rotate(statement: Signed, new_document: Signed) -> PbChange {
    PbChange::RotateIdentity(pb::RotateIdentity {
        statement: Some(statement),
        new_document: Some(new_document),
    })
}

const VIEW: Permissions = Permissions::VIEW_CHANNEL;

// -- The log itself ---------------------------------------------------------

#[test]
fn replaying_the_log_reaches_the_state_built_entry_by_entry() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let moderators = log
        .by(&owner, role("Moderators", Permissions::KICK_MEMBERS))
        .sequence;
    log.by(&owner, set_roles(&alice, &[moderators]));
    log.by(&owner, channel("general", 0));

    let replayed = Community::replay(&log.entries).unwrap();
    assert_eq!(replayed.head_hash, log.state.head_hash);
    assert_eq!(replayed.head_sequence, 5);
    assert_eq!(
        replayed.members[&alice.id()].roles,
        BTreeSet::from([moderators])
    );
    assert_eq!(replayed.roles[&moderators].name, "Moderators");
    assert_eq!(replayed.channels.len(), 1);
}

#[test]
fn replay_reports_the_index_of_a_tampered_entry() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    log.by(&owner, channel("general", 0));
    log.by(&owner, channel("random", 0));
    log.entries[2].body[0] ^= 1;
    let (index, _) = Community::replay(&log.entries).unwrap_err();
    assert_eq!(index, 2);
}

#[test]
fn an_entry_must_extend_the_head_and_a_refused_entry_changes_nothing() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    let head = log.state.head_hash;
    let make = |sequence, previous, time| {
        sign_entry(&owner.key, sequence, previous, time, channel("general", 0))
    };

    assert_eq!(
        log.state.apply(&make(2, Some(head), 2000)).unwrap_err(),
        EntryError::WrongSequence { expected: 1 }
    );
    assert_eq!(
        log.state.apply(&make(1, Some([7; 32]), 2000)).unwrap_err(),
        EntryError::WrongPrevious
    );
    assert_eq!(
        log.state.apply(&make(1, Some(head), 999)).unwrap_err(),
        EntryError::TimeWentBackwards
    );
    // The same time as the previous entry is not going backwards.
    log.state.apply(&make(1, Some(head), 1000)).unwrap();

    let before = log.state.channels.len();
    let refused = log.next(
        &owner.key,
        PbChange::DeleteChannel(pb::DeleteChannel { channel: 99 }),
    );
    assert!(log.state.apply(&refused).is_err());
    assert_eq!(log.state.head_sequence, 1);
    assert_eq!(log.state.channels.len(), before);
}

#[test]
fn only_the_first_entry_founds_a_community() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    let again = PbChange::Found(pb::Found {
        name: "Again".into(),
        owner_document: Some(owner.document()),
        ..Default::default()
    });
    assert_eq!(
        log.try_by(&owner, again).unwrap_err(),
        EntryError::NotFounding
    );

    let first = sign_entry(&owner.key, 0, None, 1, channel("general", 0));
    assert_eq!(
        Community::found(&first).unwrap_err(),
        EntryError::NotFounding
    );

    let other = Person::new();
    let foreign = PbChange::Found(pb::Found {
        name: "Mine".into(),
        owner_document: Some(other.document()),
        ..Default::default()
    });
    let first = sign_entry(&owner.key, 0, None, 1, foreign);
    assert!(matches!(
        Community::found(&first),
        Err(EntryError::Invalid(_))
    ));
}

#[test]
fn an_entry_signed_by_someone_other_than_its_author_is_refused() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    let mut signed = log.next(&owner.key, channel("general", 0));
    let forger = SigningKey::generate();
    signed.signature = forger
        .sign(Purpose::CommunityEntry, signed.body.clone())
        .signature;
    assert_eq!(
        log.state.apply(&signed).unwrap_err(),
        EntryError::BadSignature
    );
}

#[test]
fn limits_are_enforced() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    assert_eq!(
        log.try_by(&owner, channel(&"x".repeat(101), 0))
            .unwrap_err(),
        EntryError::Limit("name")
    );
    log.by(&owner, channel(&"x".repeat(100), 0));
    assert_eq!(
        log.try_by(&owner, channel("", 0)).unwrap_err(),
        EntryError::Limit("name")
    );
    assert_eq!(
        log.try_by(&owner, channel("tab\there", 0)).unwrap_err(),
        EntryError::Limit("name")
    );

    let huge = PbChange::CreateChannel(pb::CreateChannel {
        topic: "x".repeat(MAX_ENTRY_BYTES),
        ..Default::default()
    });
    assert_eq!(log.try_by(&owner, huge).unwrap_err(), EntryError::TooLarge);
}

// -- Who may do what ------------------------------------------------------

#[test]
fn a_member_needs_the_permission_and_a_stranger_is_refused() {
    let owner = Person::new();
    let alice = Person::new();
    let stranger = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    assert_eq!(
        log.try_by(&alice, channel("mine", 0)).unwrap_err(),
        EntryError::NotPermitted
    );
    assert_eq!(
        log.try_by(&stranger, channel("mine", 0)).unwrap_err(),
        EntryError::NotAMember
    );

    let builders = log
        .by(&owner, role("Builders", Permissions::MANAGE_CHANNELS))
        .sequence;
    log.by(&owner, set_roles(&alice, &[builders]));
    log.by(&alice, channel("mine", 0));
}

#[test]
fn nobody_grants_a_permission_they_do_not_hold() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let managers = log
        .by(
            &owner,
            role(
                "Managers",
                Permissions::MANAGE_ROLES | Permissions::KICK_MEMBERS,
            ),
        )
        .sequence;
    log.by(&owner, set_roles(&alice, &[managers]));

    assert_eq!(
        log.try_by(&alice, role("Banners", Permissions::BAN_MEMBERS))
            .unwrap_err(),
        EntryError::NotPermitted
    );
    let kickers = log
        .by(&alice, role("Kickers", Permissions::KICK_MEMBERS))
        .sequence;

    let edit = |permissions: Permissions| {
        PbChange::EditRole(pb::EditRole {
            role: kickers,
            permissions: Some(permissions.0),
            ..Default::default()
        })
    };
    assert_eq!(
        log.try_by(&alice, edit(Permissions::BAN_MEMBERS))
            .unwrap_err(),
        EntryError::NotPermitted
    );
    // Removing a permission needs no grant.
    log.by(&alice, edit(Permissions::NONE));
    // The owner gives the role a permission Alice lacks; Alice may still
    // rename the role without taking it away.
    log.by(&owner, edit(Permissions::BAN_MEMBERS));
    log.by(
        &alice,
        PbChange::EditRole(pb::EditRole {
            role: kickers,
            name: Some("Banners".into()),
            ..Default::default()
        }),
    );
    log.by(&alice, edit(Permissions::BAN_MEMBERS));

    let general = log.by(&owner, channel("general", 0)).sequence;
    let grant_manage = overwrite(
        pb::set_overwrite::Target::Channel(general),
        Subject::Role(EVERYONE),
        Permissions::MANAGE_MESSAGES,
        Permissions::NONE,
    );
    assert_eq!(
        log.try_by(&alice, grant_manage).unwrap_err(),
        EntryError::NotPermitted
    );
}

#[test]
fn members_act_only_on_those_ranked_below_them() {
    let owner = Person::new();
    let (alice, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    for p in [&alice, &bob, &carol] {
        log.admit(&owner, p);
    }
    let helpers = log.by(&owner, role("Helpers", Permissions::NONE)).sequence;
    let mods = log
        .by(
            &owner,
            role(
                "Mods",
                Permissions::KICK_MEMBERS | Permissions::MANAGE_ROLES,
            ),
        )
        .sequence;
    // Order now: @everyone, Mods, Helpers. Put Mods on top.
    log.by(
        &owner,
        PbChange::MoveRole(pb::MoveRole {
            role: mods,
            position: 2,
        }),
    );
    assert_eq!(log.state.role_order, vec![EVERYONE, helpers, mods]);
    log.by(&owner, set_roles(&alice, &[mods]));
    log.by(&owner, set_roles(&bob, &[mods]));

    // An equal rank is not above.
    assert_eq!(
        log.try_by(&alice, kick(&bob)).unwrap_err(),
        EntryError::Hierarchy
    );
    assert_eq!(
        log.try_by(&alice, kick(&owner)).unwrap_err(),
        EntryError::Hierarchy
    );
    // Alice may give Carol a role below her own, but not her own.
    log.by(&alice, set_roles(&carol, &[helpers]));
    assert_eq!(
        log.try_by(&alice, set_roles(&carol, &[helpers, mods]))
            .unwrap_err(),
        EntryError::Hierarchy
    );
    // Nor move a role to her own rank or above.
    assert_eq!(
        log.try_by(
            &alice,
            PbChange::MoveRole(pb::MoveRole {
                role: helpers,
                position: 2
            })
        )
        .unwrap_err(),
        EntryError::Hierarchy
    );
    assert!(matches!(
        log.try_by(&alice, set_roles(&carol, &[EVERYONE]))
            .unwrap_err(),
        EntryError::Invalid(_)
    ));
    log.by(&alice, kick(&carol));
    assert!(!log.state.is_member(&carol.id()));
    assert_eq!(
        log.try_by(&owner, PbChange::Leave(pb::Leave {}))
            .unwrap_err(),
        EntryError::Invalid("the owner cannot leave")
    );
}

// -- Invites and joining --------------------------------------------------

#[test]
fn an_invite_is_valid_until_its_expiry_and_use_limit() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    // Entries are 10 seconds apart: the invite is at +10, the channel at
    // +20 and Alice's join at +30.
    let expires = log.time + 30;
    log.by(&owner, invite(b"soon", expires, 0));
    log.by(&owner, channel("general", 0));
    let alice = Person::new();
    log.by(&alice, join(&alice, b"soon")); // at the expiry: still valid
    let bob = Person::new();
    assert_eq!(
        log.try_by(&bob, join(&bob, b"soon")).unwrap_err(),
        EntryError::Invalid("the invite is no longer valid")
    );

    log.by(&owner, invite(b"once", 0, 1));
    log.by(&bob, join(&bob, b"once"));
    let carol = Person::new();
    assert_eq!(
        log.try_by(&carol, join(&carol, b"once")).unwrap_err(),
        EntryError::Invalid("the invite is no longer valid")
    );
    assert_eq!(
        log.try_by(&carol, join(&carol, b"never made")).unwrap_err(),
        EntryError::NotFound("invite")
    );

    log.by(&owner, invite(b"revoked", 0, 0));
    log.by(
        &owner,
        PbChange::RevokeInvite(pb::RevokeInvite {
            code_hash: invite_code_hash(b"revoked").to_vec(),
        }),
    );
    assert_eq!(
        log.try_by(&carol, join(&carol, b"revoked")).unwrap_err(),
        EntryError::Invalid("the invite is no longer valid")
    );
}

#[test]
fn joining_without_an_invite_needs_an_open_community() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    assert_eq!(
        log.try_by(&alice, join(&alice, b"")).unwrap_err(),
        EntryError::Invalid("this community needs an invite")
    );
    let open = PbChange::SetCommunity(pb::SetCommunity {
        join_policy: Some(pb::JoinPolicy::Open as i32),
        ..Default::default()
    });
    log.by(&owner, open);
    assert_eq!(
        log.by(&alice, join(&alice, b"")).effect,
        Effect::MemberJoined(alice.id())
    );
    assert_eq!(
        log.try_by(&alice, join(&alice, b"")).unwrap_err(),
        EntryError::Invalid("already a member")
    );
}

#[test]
fn a_join_must_carry_the_joiners_own_document() {
    let owner = Person::new();
    let (alice, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.by(&owner, invite(b"code", 0, 0));
    let wrong = PbChange::Join(pb::Join {
        invite_code: b"code".to_vec(),
        identity_document: Some(bob.document()),
        ..Default::default()
    });
    assert!(matches!(
        log.try_by(&alice, wrong).unwrap_err(),
        EntryError::Invalid(_)
    ));
}

#[test]
fn a_ban_removes_the_member_and_keeps_them_out_until_lifted() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let effect = log.by(&owner, ban(&alice)).effect;
    assert_eq!(
        effect,
        Effect::MemberRemoved {
            member: alice.id(),
            banned: true
        }
    );
    log.by(&owner, invite(b"again", 0, 0));
    assert_eq!(
        log.try_by(&alice, join(&alice, b"again")).unwrap_err(),
        EntryError::Invalid("banned")
    );
    log.by(
        &owner,
        PbChange::Unban(pb::Unban {
            member: alice.id().to_vec(),
        }),
    );
    log.by(&alice, join(&alice, b"again"));
    assert_eq!(
        log.try_by(&owner, ban(&owner)).unwrap_err(),
        EntryError::Invalid("cannot ban yourself")
    );
}

// -- Channels and overwrites ----------------------------------------------

#[test]
fn a_synced_channel_follows_its_category_until_its_own_overwrite_is_set() {
    let owner = Person::new();
    let (alice, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    for p in [&alice, &bob, &carol] {
        log.admit(&owner, p);
    }
    let staff = log.by(&owner, role("Staff", Permissions::NONE)).sequence;
    log.by(&owner, set_roles(&alice, &[staff]));
    let private = log.by(&owner, category("Staff only")).sequence;
    let room = log.by(&owner, channel("staff-room", private)).sequence;
    log.by(
        &owner,
        overwrite(
            pb::set_overwrite::Target::Category(private),
            Subject::Role(EVERYONE),
            Permissions::NONE,
            VIEW,
        ),
    );
    log.by(
        &owner,
        overwrite(
            pb::set_overwrite::Target::Category(private),
            Subject::Role(staff),
            VIEW,
            Permissions::NONE,
        ),
    );

    assert_eq!(
        log.state.channel_viewers(room),
        BTreeSet::from([owner.id(), alice.id()])
    );
    // What a role is shown to do is what those who hold only it can do.
    for (holder, held) in [(&alice, staff), (&bob, EVERYONE)] {
        assert_eq!(
            log.state.role_permissions(held, room),
            log.state.channel_permissions(&holder.id(), room, 0)
        );
    }

    // Letting Bob in on the channel itself copies the category's overwrites
    // first, so Staff keeps its access and the channel stops following.
    log.by(
        &owner,
        overwrite(
            pb::set_overwrite::Target::Channel(room),
            Subject::Member(bob.id()),
            VIEW,
            Permissions::NONE,
        ),
    );
    assert!(!log.state.channels[&room].synced);
    assert_eq!(
        log.state.channel_viewers(room),
        BTreeSet::from([owner.id(), alice.id(), bob.id()])
    );
    // Later category changes no longer reach it.
    log.by(
        &owner,
        overwrite(
            pb::set_overwrite::Target::Category(private),
            Subject::Role(staff),
            Permissions::NONE,
            VIEW,
        ),
    );
    assert!(log.state.channel_viewers(room).contains(&alice.id()));
}

#[test]
fn deleting_a_category_keeps_its_channels_access() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let private = log.by(&owner, category("Private")).sequence;
    let room = log.by(&owner, channel("room", private)).sequence;
    log.by(
        &owner,
        overwrite(
            pb::set_overwrite::Target::Category(private),
            Subject::Role(EVERYONE),
            Permissions::NONE,
            VIEW,
        ),
    );
    log.by(
        &owner,
        PbChange::DeleteCategory(pb::DeleteCategory { category: private }),
    );
    assert_eq!(log.state.channels[&room].category, None);
    assert_eq!(
        log.state.channel_viewers(room),
        BTreeSet::from([owner.id()])
    );
}

#[test]
fn an_overwrite_holds_only_channel_permissions_and_never_both_ways() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    let room = log.by(&owner, channel("room", 0)).sequence;
    let target = pb::set_overwrite::Target::Channel(room);
    let server_wide = overwrite(
        target,
        Subject::Role(EVERYONE),
        Permissions::BAN_MEMBERS,
        Permissions::NONE,
    );
    assert!(matches!(
        log.try_by(&owner, server_wide).unwrap_err(),
        EntryError::Invalid(_)
    ));
    let both = overwrite(target, Subject::Role(EVERYONE), VIEW, VIEW);
    assert!(matches!(
        log.try_by(&owner, both).unwrap_err(),
        EntryError::Invalid(_)
    ));
}

#[test]
fn a_timeout_stops_sending_but_not_reading() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let room = log.by(&owner, channel("room", 0)).sequence;
    let until = log.time + 100;
    log.by(
        &owner,
        PbChange::Timeout(pb::Timeout {
            member: alice.id().to_vec(),
            until,
            ..Default::default()
        }),
    );
    let during = log.state.channel_permissions(&alice.id(), room, until - 1);
    assert!(!during.contains(Permissions::SEND_MESSAGES));
    assert!(during.contains(VIEW));
    assert!(
        log.state
            .channel_permissions(&alice.id(), room, until)
            .contains(Permissions::SEND_MESSAGES)
    );
    assert!(log.state.channel_viewers(room).contains(&alice.id()));
}

fn time_out(member: &Person, until: u64) -> PbChange {
    PbChange::Timeout(pb::Timeout {
        member: member.id().to_vec(),
        until,
        ..Default::default()
    })
}

#[test]
fn a_timeout_outlasts_leaving_and_takes_a_moderators_powers_though_old_logs_that_dont_say_so_replay()
 {
    let (owner, mod_, bob) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &mod_);
    log.admit(&owner, &bob);
    let powers = Permissions::KICK_MEMBERS | Permissions::TIMEOUT_MEMBERS;
    let moderators = log.by(&owner, role("Moderators", powers)).sequence;
    log.by(&owner, set_roles(&mod_, &[moderators]));
    log.by(&owner, invite(b"open", 0, 0));
    let until = log.time + 1000;
    log.by(&owner, time_out(&mod_, until));
    log.by(&owner, time_out(&bob, until));
    let ended = |log: &Log| {
        let mut later = log.clone();
        later.time = until;
        later
    };

    let held = [
        (&mod_, kick(&bob)),
        (&mod_, invite(b"mine", 0, 0)),
        (&bob, invite(b"mine", 0, 0)),
    ];
    for (who, change) in held {
        let entry = log.next(&who.key, change.clone());
        assert!(log.state.check_new(&entry).is_err(), "{change:?}");
        assert!(log.state.check_vouched(&entry, &who.id()).is_err());
        // One held back too lets nothing through; the owner may.
        let other = if who.id() == bob.id() { &mod_ } else { &bob };
        assert!(log.state.check_vouched(&entry, &other.id()).is_err());
        assert_eq!(log.state.check_vouched(&entry, &owner.id()), Ok(()));
        let later = ended(&log).next(&who.key, change);
        assert_eq!(log.state.check_new(&later), Ok(()));
    }

    let leave = log.next(&bob.key, PbChange::Leave(pb::Leave {}));
    assert_eq!(log.state.check_new(&leave), Ok(()));
    log.state.apply(&leave).unwrap();
    log.entries.push(leave);
    let joining = log.next(&bob.key, join(&bob, b"open"));
    assert!(log.state.check_new(&joining).is_err());
    assert_eq!(log.state.check_vouched(&joining, &owner.id()), Ok(()));
    let later = ended(&log).next(&bob.key, join(&bob, b"open"));
    assert_eq!(log.state.check_new(&later), Ok(()));

    // A server from before these rules took such entries: that log still
    // replays, to what it did then.
    log.by(&bob, join(&bob, b"open"));
    log.by(&mod_, kick(&bob));
    let replayed = Community::replay(&log.entries).unwrap();
    assert_eq!(replayed.head_hash, log.state.head_hash);
    assert!(!replayed.is_member(&bob.id()));
}

#[test]
fn deleting_a_message_needs_manage_messages_in_that_channel() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let room = log.by(&owner, channel("room", 0)).sequence;
    let delete = || {
        PbChange::DeleteMessage(pb::DeleteMessage {
            channel: room,
            message_id: vec![1; 16],
        })
    };
    assert_eq!(
        log.try_by(&alice, delete()).unwrap_err(),
        EntryError::NotPermitted
    );
    log.by(
        &owner,
        overwrite(
            pb::set_overwrite::Target::Channel(room),
            Subject::Member(alice.id()),
            Permissions::MANAGE_MESSAGES,
            Permissions::NONE,
        ),
    );
    assert_eq!(
        log.by(&alice, delete()).effect,
        Effect::MessageDeleted {
            channel: room,
            message_id: vec![1; 16]
        }
    );
}

/// The replay takes one all the same, or a log that holds one would end there.
#[test]
fn a_new_deletion_names_a_message_there_can_be() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    let room = log.by(&owner, channel("room", 0)).sequence;
    let highest = i64::MAX as u64;
    let id = |n: u64| n.to_be_bytes().to_vec();
    for (message_id, taken) in [
        (id(1), true),
        (id(highest), true),
        (id(0), false),
        (id(highest + 1), false),
        (id(u64::MAX), false),
        (vec![1; 7], false),
        (vec![1; 9], false),
    ] {
        let delete = PbChange::DeleteMessage(pb::DeleteMessage {
            channel: room,
            message_id: message_id.clone(),
        });
        let entry = log.next(&owner.key, delete);
        let checked = log.state.check_new(&entry);
        assert_eq!(checked.is_ok(), taken, "{message_id:?}: {checked:?}");
        log.state.apply(&entry).unwrap();
    }
}

// -- Identities -----------------------------------------------------------

#[test]
fn a_rotation_moves_the_member_their_roles_overwrites_and_ownership() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let staff = log.by(&owner, role("Staff", Permissions::NONE)).sequence;
    log.by(&owner, set_roles(&alice, &[staff]));
    let room = log.by(&owner, channel("room", 0)).sequence;
    log.by(
        &owner,
        overwrite(
            pb::set_overwrite::Target::Channel(room),
            Subject::Member(alice.id()),
            Permissions::MANAGE_MESSAGES,
            Permissions::NONE,
        ),
    );

    // Alice lost her key: she posts the rotation with her new one.
    let new_key = SigningKey::generate();
    let statement = sign_rotation(&alice.recovery, alice.id(), new_key.public(), log.time);
    let effect = log
        .try_key(&new_key, rotate(statement, alice.document_by(&new_key, 1)))
        .unwrap()
        .effect;
    assert_eq!(
        effect,
        Effect::IdentityRotated {
            old: alice.id(),
            new: new_key.public()
        }
    );
    assert!(!log.state.is_member(&alice.id()));
    assert_eq!(
        log.state.members[&new_key.public()].roles,
        BTreeSet::from([staff])
    );
    assert!(
        log.state
            .channel_permissions(&new_key.public(), room, 0)
            .contains(Permissions::MANAGE_MESSAGES)
    );

    let new_owner = SigningKey::generate();
    let statement = sign_rotation(&owner.recovery, owner.id(), new_owner.public(), log.time);
    log.by(&owner, rotate(statement, owner.document_by(&new_owner, 1)));
    assert_eq!(log.state.owner, new_owner.public());
    assert_eq!(
        Community::replay(&log.entries).unwrap().owner,
        new_owner.public()
    );
}

#[test]
fn a_rotation_not_signed_by_the_recovery_key_is_refused() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let thief = SigningKey::generate();
    let forged = sign_rotation(
        &RecoveryKey::generate(),
        alice.id(),
        thief.public(),
        log.time,
    );
    let err = log
        .try_key(&thief, rotate(forged, alice.document_by(&thief, 1)))
        .unwrap_err();
    assert_eq!(err, EntryError::Identity(IdentityError::NotRecoveryKey));
    assert!(log.state.is_member(&alice.id()));
}

#[test]
fn two_rotations_from_one_key_dispute_the_identity_until_someone_invites_it_again() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    log.by(&owner, invite(b"before", 0, 0));
    let mine = SigningKey::generate();
    let statement = sign_rotation(&alice.recovery, alice.id(), mine.public(), log.time);
    log.try_key(&mine, rotate(statement, alice.document_by(&mine, 1)))
        .unwrap();

    // Someone else holding Alice's recovery key rotates the same old key.
    let theirs = SigningKey::generate();
    let statement = sign_rotation(&alice.recovery, alice.id(), theirs.public(), log.time);
    let effect = log
        .try_key(&theirs, rotate(statement, alice.document_by(&theirs, 1)))
        .unwrap()
        .effect;
    assert_eq!(effect, Effect::IdentityDisputed(mine.public()));
    assert!(!log.state.is_member(&mine.public()));
    for key in [alice.id(), mine.public(), theirs.public()] {
        assert!(log.state.disputed.contains_key(&key));
    }

    let rejoin = |code: &[u8]| {
        PbChange::Join(pb::Join {
            invite_code: code.to_vec(),
            identity_document: Some(alice.document_by(&theirs, 2)),
            ..Default::default()
        })
    };
    // An invite made before the dispute vouches for nobody involved in it.
    assert_eq!(
        log.try_key(&theirs, rejoin(b"before")).unwrap_err(),
        EntryError::Identity(IdentityError::Disputed)
    );
    let open = PbChange::SetCommunity(pb::SetCommunity {
        join_policy: Some(pb::JoinPolicy::Open as i32),
        ..Default::default()
    });
    log.by(&owner, open);
    assert_eq!(
        log.try_key(&theirs, rejoin(b"")).unwrap_err(),
        EntryError::Identity(IdentityError::Disputed)
    );
    log.by(&owner, invite(b"after", 0, 0));
    log.try_key(&theirs, rejoin(b"after")).unwrap();
}

#[test]
fn a_replaced_recovery_key_naming_another_successor_disputes_the_identity() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let staff = log.by(&owner, role("Staff", Permissions::NONE)).sequence;
    log.by(&owner, set_roles(&owner, &[staff]));

    let change = |p: &Person, successor: &RecoveryKey, now| {
        PbChange::ChangeRecovery(pb::ChangeRecovery {
            statement: Some(sign_recovery_change(
                &p.recovery,
                p.id(),
                successor.public(),
                now,
            )),
        })
    };
    let next = RecoveryKey::generate();
    log.by(&alice, change(&alice, &next, log.time));
    assert_eq!(
        log.state.members[&alice.id()]
            .identity
            .recovery()
            .sign_key
            .to_vec(),
        next.public().sign_key
    );
    let other = RecoveryKey::generate();
    assert_eq!(
        log.by(&owner, change(&alice, &other, log.time)).effect,
        Effect::IdentityDisputed(alice.id())
    );
    assert!(!log.state.is_member(&alice.id()));

    // A disputed owner stays owner, without roles, and is marked.
    log.by(&owner, change(&owner, &next, log.time));
    log.by(&owner, change(&owner, &other, log.time));
    assert_eq!(log.state.owner, owner.id());
    assert!(log.state.members[&owner.id()].roles.is_empty());
    assert!(log.state.members[&owner.id()].identity.is_disputed());
}

// -- Gossip ----------------------------------------------------------------

#[test]
fn equivocation_is_two_different_entries_by_one_author_at_one_place() {
    let owner = Person::new();
    let log = Log::found(&owner);
    let head = Some(log.state.head_hash);
    let a = sign_entry(&owner.key, 1, head, 2000, channel("a", 0));
    let b = sign_entry(&owner.key, 1, head, 2000, channel("b", 0));
    assert_eq!(equivocation(&a, &b), Some(owner.id()));
    assert_eq!(equivocation(&a, &a.clone()), None);
    let other = SigningKey::generate();
    assert_eq!(
        equivocation(&a, &sign_entry(&other, 1, head, 2000, channel("b", 0))),
        None
    );
    assert_eq!(
        equivocation(&a, &sign_entry(&owner.key, 2, head, 2000, channel("b", 0))),
        None
    );
}

#[test]
fn an_attestation_verifies_only_for_a_member_of_the_same_community() {
    let owner = Person::new();
    let log = Log::found(&owner);
    let signed = sign_attestation(&owner.key, &log.state, 5000);
    let attested = verify_attestation(&log.state, &owner.id(), &signed).unwrap();
    assert_eq!(
        (
            attested.head_sequence,
            attested.head_hash,
            attested.created_at
        ),
        (0, log.state.head_hash, 5000)
    );

    let stranger = Person::new();
    let theirs = sign_attestation(&stranger.key, &log.state, 5000);
    assert_eq!(
        verify_attestation(&log.state, &stranger.id(), &theirs).unwrap_err(),
        EntryError::NotAMember
    );

    let elsewhere = Log::found(&Person::new());
    let foreign = sign_attestation(&owner.key, &elsewhere.state, 5000);
    assert!(matches!(
        verify_attestation(&log.state, &owner.id(), &foreign),
        Err(EntryError::Invalid(_))
    ));
    assert_eq!(
        verify_attestation(&log.state, &stranger.id(), &signed).unwrap_err(),
        EntryError::NotAMember
    );
}

#[test]
fn a_rotation_is_posted_by_a_member_or_by_its_new_key() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let new_key = SigningKey::generate();
    let statement = sign_rotation(&alice.recovery, alice.id(), new_key.public(), log.time);
    let stranger = SigningKey::generate();
    let change = rotate(statement, alice.document_by(&new_key, 1));
    assert_eq!(
        log.try_key(&stranger, change.clone()).unwrap_err(),
        EntryError::NotAMember
    );
    log.by(&owner, change);
    assert!(log.state.is_member(&new_key.public()));
}

// -- What binds a member key ------------------------------------------------

/// `change` by `by`, whose key it binds to `commitment`.
fn bound_by(log: &mut Log, by: &SigningKey, change: PbChange, commitment: &[u8]) -> Signed {
    log.time += 10;
    let (next, head) = (log.state.head_sequence + 1, Some(log.state.head_hash));
    let commitment = commitment.to_vec();
    sign_entry_with(by, next, head, log.time, change, None, commitment)
}

fn bind() -> PbChange {
    PbChange::BindIdentity(pb::BindIdentity {})
}

/// Someone who takes part under a key made for this community.
fn under_a_member_key() -> (SigningKey, Signed) {
    let person = Person::new();
    let of = verify_document(&person.document()).unwrap();
    let document = moose_identity::member::document(&person.key, person.recovery.public(), &of);
    (person.key, document)
}

fn joins(document: &Signed, code: &[u8]) -> PbChange {
    PbChange::Join(pb::Join {
        invite_code: code.to_vec(),
        identity_document: Some(document.clone()),
        ..Default::default()
    })
}

#[test]
fn the_first_commitment_of_a_member_key_binds_it_for_good_and_nothing_else_does() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    log.by(&owner, invite(b"open", 0, 0));
    let (key, document) = under_a_member_key();
    let me = key.public();
    let take = |log: &mut Log, entry: Signed| {
        log.state.apply(&entry).unwrap();
        log.entries.push(entry);
    };
    // One of another length is passed over, and stops no log.
    for wrong in [&[1; 31][..], &[1; 33], &[1]] {
        let mut log = log.clone();
        let entry = bound_by(&mut log, &key, joins(&document, b"open"), wrong);
        assert!(log.state.check_new(&entry).is_err());
        take(&mut log, entry);
        assert!(log.state.is_member(&me) && log.state.bound.is_empty());
        let entry = bound_by(&mut log, &key, bind(), &[2; 32]);
        assert_eq!(log.state.check_new(&entry), Ok(()));
        take(&mut log, entry);
        assert_eq!(log.state.bound[&me], [2; 32]);
    }
    let entry = bound_by(&mut log, &key, joins(&document, b"open"), &[3; 32]);
    assert_eq!(log.state.check_new(&entry), Ok(()));
    take(&mut log, entry);
    assert_eq!(log.state.bound[&me], [3; 32]);
    let rights = log.state.rights;
    // Another says nothing more, which a server refuses.
    let entry = bound_by(&mut log, &key, bind(), &[4; 32]);
    assert!(log.state.check_new(&entry).is_err());
    take(&mut log, entry);
    // One that comes with something else goes through.
    let leave = bound_by(&mut log, &key, PbChange::Leave(pb::Leave {}), &[5; 32]);
    assert_eq!(log.state.check_new(&leave), Ok(()));
    take(&mut log, leave);
    let entry = bound_by(&mut log, &key, joins(&document, b"open"), &[6; 32]);
    take(&mut log, entry);
    assert_eq!(log.state.bound[&me], [3; 32]);
    assert!(log.state.rights >= rights);
    // Without one, or by nobody here, it says nothing at all.
    let entry = bound_by(&mut log, &key, bind(), &[]);
    assert!(log.state.check_new(&entry).is_err());
    let entry = bound_by(&mut log, &SigningKey::generate(), bind(), &[7; 32]);
    assert!(log.state.clone().apply(&entry).is_err());
    // An identity needs none.
    let entry = bound_by(&mut log, &owner.key, channel("plans", 0), &[8; 32]);
    take(&mut log, entry);
    let replayed = Community::replay(&log.entries).unwrap();
    assert_eq!(replayed.bound, BTreeMap::from([(me, [3; 32])]));
}

#[test]
fn a_new_key_is_bound_by_what_it_signs_itself_and_not_by_who_posts_its_change() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    log.by(&owner, invite(b"open", 0, 0));
    let (person, next) = (Person::new(), SigningKey::generate());
    let of = verify_document(&person.document()).unwrap();
    let document =
        |key: &SigningKey| moose_identity::member::document(key, person.recovery.public(), &of);
    let entry = bound_by(
        &mut log,
        &person.key,
        joins(&document(&person.key), b"open"),
        &[1; 32],
    );
    log.state.apply(&entry).unwrap();
    let (other, theirs) = under_a_member_key();
    let entry = bound_by(&mut log, &other, joins(&theirs, b"open"), &[]);
    log.state.apply(&entry).unwrap();
    let statement = sign_rotation(&person.recovery, person.id(), next.public(), log.time);
    let change = rotate(statement, document(&next));
    for (by, bound) in [(&other, None), (&next, Some([2; 32]))] {
        let mut log = log.clone();
        let entry = bound_by(&mut log, by, change.clone(), &[2; 32]);
        log.state.apply(&entry).unwrap();
        assert!(log.state.is_member(&next.public()));
        assert_eq!(log.state.bound.get(&next.public()).copied(), bound);
        assert_eq!(log.state.bound[&person.id()], [1; 32]);
    }
}

#[test]
fn a_member_timed_out_may_still_say_who_they_are() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    log.by(&owner, invite(b"open", 0, 0));
    let (key, document) = under_a_member_key();
    log.try_key(&key, joins(&document, b"open")).unwrap();
    let until = log.time + 1_000;
    let held = PbChange::Timeout(pb::Timeout {
        member: key.public().to_vec(),
        until,
        ..Default::default()
    });
    log.by(&owner, held);
    let entry = bound_by(&mut log, &key, bind(), &[1; 32]);
    assert_eq!(log.state.check_new(&entry), Ok(()));
}

// -- Review round 1 --------------------------------------------------------

#[test]
fn a_role_manager_cannot_give_themselves_a_lower_role_holding_more() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let admins = log
        .by(&owner, role("Admins", Permissions::ADMINISTRATOR))
        .sequence;
    let managers = log
        .by(&owner, role("Managers", Permissions::MANAGE_ROLES))
        .sequence;
    // New roles start just above @everyone; put Managers above Admins.
    log.by(
        &owner,
        PbChange::MoveRole(pb::MoveRole {
            role: managers,
            position: 2,
        }),
    );
    log.by(&owner, set_roles(&alice, &[managers]));
    assert_eq!(
        log.try_by(&alice, set_roles(&alice, &[managers, admins]))
            .unwrap_err(),
        EntryError::NotPermitted
    );
    assert!(
        !log.state
            .base_permissions(&alice.id())
            .contains(Permissions::ADMINISTRATOR)
    );
}

#[test]
fn a_key_rotated_away_from_cannot_join_again() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let new_key = SigningKey::generate();
    let statement = sign_rotation(&alice.recovery, alice.id(), new_key.public(), log.time);
    log.try_key(&new_key, rotate(statement, alice.document_by(&new_key, 1)))
        .unwrap();

    // Whoever still holds the old key tries to come back.
    log.by(&owner, invite(b"open", 0, 0));
    assert_eq!(
        log.try_by(&alice, join(&alice, b"open")).unwrap_err(),
        EntryError::Invalid("this key was rotated away from")
    );
    assert!(log.state.retired.contains(&alice.id()));
}

#[test]
fn a_disputed_owner_keeps_the_owners_place_but_none_of_its_powers() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let change = |successor: &RecoveryKey, now| {
        PbChange::ChangeRecovery(pb::ChangeRecovery {
            statement: Some(sign_recovery_change(
                &owner.recovery,
                owner.id(),
                successor.public(),
                now,
            )),
        })
    };
    log.by(&owner, change(&RecoveryKey::generate(), log.time));
    assert!(!log.state.names_key_due);
    log.by(&owner, change(&RecoveryKey::generate(), log.time));
    assert!(log.state.names_key_due);
    assert_eq!(log.state.owner, owner.id());
    assert!(!log.state.acts_as_owner(&owner.id()));
    assert_eq!(
        log.state.base_permissions(&owner.id()),
        log.state.roles[&EVERYONE].permissions
    );
    assert_eq!(
        log.try_by(&owner, kick(&alice)).unwrap_err(),
        EntryError::NotPermitted
    );
}

#[test]
fn a_former_member_cannot_write_to_the_log() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    log.by(&alice, invite(b"alices", 0, 0));
    log.by(&owner, ban(&alice));
    let revoke = PbChange::RevokeInvite(pb::RevokeInvite {
        code_hash: invite_code_hash(b"alices").to_vec(),
    });
    assert_eq!(
        log.try_by(&alice, revoke.clone()).unwrap_err(),
        EntryError::NotAMember
    );
    log.by(&owner, revoke.clone());
    assert_eq!(
        log.try_by(&owner, revoke).unwrap_err(),
        EntryError::Invalid("the invite is already revoked")
    );
}

#[test]
fn nobody_kicks_themselves() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    assert_eq!(
        log.try_by(&owner, kick(&owner)).unwrap_err(),
        EntryError::Invalid("cannot kick yourself")
    );
    assert!(log.state.is_member(&owner.id()));
}

#[test]
fn entries_that_change_nothing_are_refused() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let timeout = || {
        PbChange::Timeout(pb::Timeout {
            member: alice.id().to_vec(),
            until: 5000,
            ..Default::default()
        })
    };
    log.by(&owner, timeout());
    assert!(matches!(
        log.try_by(&owner, timeout()),
        Err(EntryError::Invalid(_))
    ));
    assert!(matches!(
        log.try_by(&owner, set_roles(&alice, &[])),
        Err(EntryError::Invalid(_))
    ));
    let nickname = || {
        PbChange::SetNickname(pb::SetNickname {
            sealed_nickname: Default::default(),
            member: alice.id().to_vec(),
            nickname: "Al".into(),
        })
    };
    log.by(&owner, nickname());
    assert!(matches!(
        log.try_by(&owner, nickname()),
        Err(EntryError::Invalid(_))
    ));
}

/// Every entry a non-owner can sign that changes roles or overwrites, tried
/// against a community with ranked roles: whatever is accepted gives no
/// member a permission that neither they nor the author held, and touches
/// no member or role at or above the author.
#[test]
fn no_accepted_entry_grants_more_than_its_author_holds_or_reaches_above_them() {
    let owner = Person::new();
    let people: Vec<Person> = (0..4).map(|_| Person::new()).collect();
    let mut log = Log::found(&owner);
    for p in &people {
        log.admit(&owner, p);
    }
    let low = log
        .by(
            &owner,
            role("Low", Permissions::BAN_MEMBERS | Permissions::KICK_MEMBERS),
        )
        .sequence;
    let mid = log
        .by(
            &owner,
            role(
                "Mid",
                Permissions::MANAGE_ROLES
                    | Permissions::KICK_MEMBERS
                    | Permissions::VIEW_CHANNEL
                    | Permissions::MANAGE_MESSAGES,
            ),
        )
        .sequence;
    let top = log
        .by(&owner, role("Top", Permissions::ADMINISTRATOR))
        .sequence;
    // Low holds Ban Members, which Mid lacks, so Mid handing out Low is the
    // escalation to catch. Order: @everyone, Top, Mid, Low -> make it
    // @everyone, Low, Mid, Top.
    log.by(
        &owner,
        PbChange::MoveRole(pb::MoveRole {
            role: low,
            position: 1,
        }),
    );
    log.by(
        &owner,
        PbChange::MoveRole(pb::MoveRole {
            role: top,
            position: 3,
        }),
    );
    assert_eq!(log.state.role_order, vec![EVERYONE, low, mid, top]);
    log.by(&owner, set_roles(&people[0], &[mid]));
    log.by(&owner, set_roles(&people[1], &[low]));
    log.by(&owner, set_roles(&people[3], &[top]));
    let room = log.by(&owner, channel("room", 0)).sequence;
    let hall = log.by(&owner, category("hall")).sequence;

    let roles = [low, mid, top];
    let mut members: Vec<PublicKey> = people.iter().map(Person::id).collect();
    members.push(owner.id());
    let mut candidates = Vec::new();
    for target in &members {
        for mask in 0..8u32 {
            let set: Vec<Id> = (0..3)
                .filter(|i| mask & (1 << i) != 0)
                .map(|i| roles[i])
                .collect();
            candidates.push(PbChange::SetMemberRoles(pb::SetMemberRoles {
                member: target.to_vec(),
                roles: set,
            }));
        }
    }
    let mut subjects: Vec<Subject> = [EVERYONE, low, mid, top].map(Subject::Role).to_vec();
    subjects.extend(members.iter().map(|m| Subject::Member(*m)));
    for &(bit, _) in Permissions::NAMED {
        candidates.push(role("New", bit));
        for r in roles {
            let current = log.state.roles[&r].permissions;
            candidates.push(PbChange::EditRole(pb::EditRole {
                role: r,
                permissions: Some(current.union(bit).0),
                ..Default::default()
            }));
        }
        if Permissions::CHANNEL.contains(bit) {
            for subject in &subjects {
                for target in [
                    pb::set_overwrite::Target::Channel(room),
                    pb::set_overwrite::Target::Category(hall),
                ] {
                    candidates.push(overwrite(target, *subject, bit, Permissions::NONE));
                }
            }
        }
    }

    let mut accepted = 0;
    for author in &people {
        let before = &log.state;
        let author_holds = before.base_permissions(&author.id());
        let author_rank = before.rank(&author.id());
        for change in &candidates {
            let mut after = before.clone();
            let signed = sign_entry(
                &author.key,
                before.head_sequence + 1,
                Some(before.head_hash),
                log.time + 1,
                change.clone(),
            );
            if after.apply(&signed).is_err() {
                continue;
            }
            accepted += 1;
            for m in &members {
                let ceiling = before.base_permissions(m).union(author_holds);
                assert!(
                    ceiling.contains(after.base_permissions(m)),
                    "{change:?} by a member holding {author_holds:?} raised {:?}",
                    after.base_permissions(m)
                );
                let ceiling = before.channel_permissions(m, room, 0).union(author_holds);
                assert!(
                    ceiling.contains(after.channel_permissions(m, room, 0)),
                    "{change:?} raised channel access"
                );
                if after.members[m].roles != before.members[m].roles && *m != author.id() {
                    assert!(
                        before.rank(m) < author_rank,
                        "{change:?} reached a member at or above its author"
                    );
                }
            }
            for r in roles {
                if after.roles.get(&r) != before.roles.get(&r) {
                    assert!(
                        before.role_rank(r).unwrap() < author_rank,
                        "{change:?} edited a role at or above its author"
                    );
                }
            }
        }
    }
    // The check means something only if real changes got through.
    assert!(accepted > 50, "only {accepted} entries were accepted");
}

#[test]
fn a_disputed_owner_stands_above_nobody() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let mods = log.by(&owner, role("Mods", Permissions::NONE)).sequence;
    let everyone = log.state.roles[&EVERYONE].permissions;
    log.by(
        &owner,
        PbChange::EditRole(pb::EditRole {
            role: EVERYONE,
            permissions: Some(
                everyone
                    .union(Permissions::KICK_MEMBERS)
                    .union(Permissions::MANAGE_ROLES)
                    .0,
            ),
            ..Default::default()
        }),
    );
    let change = |successor: &RecoveryKey, now| {
        PbChange::ChangeRecovery(pb::ChangeRecovery {
            statement: Some(sign_recovery_change(
                &owner.recovery,
                owner.id(),
                successor.public(),
                now,
            )),
        })
    };
    log.by(&owner, change(&RecoveryKey::generate(), log.time));
    log.by(&owner, change(&RecoveryKey::generate(), log.time));
    // @everyone may kick and manage roles, but the owner's place no longer
    // ranks above anyone.
    assert_eq!(
        log.try_by(&owner, kick(&alice)).unwrap_err(),
        EntryError::Hierarchy
    );
    assert_eq!(
        log.try_by(&owner, PbChange::DeleteRole(pb::DeleteRole { role: mods }))
            .unwrap_err(),
        EntryError::Hierarchy
    );
    assert!(log.state.is_member(&alice.id()));
    assert!(log.state.roles.contains_key(&mods));
}

#[test]
fn a_key_rotated_away_from_cannot_be_rotated_back_to() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let new_key = SigningKey::generate();
    let away = sign_rotation(&alice.recovery, alice.id(), new_key.public(), log.time);
    log.try_key(&new_key, rotate(away, alice.document_by(&new_key, 1)))
        .unwrap();
    let back = sign_rotation(&alice.recovery, new_key.public(), alice.id(), log.time);
    assert_eq!(
        log.try_key(&new_key, rotate(back, alice.document_by(&alice.key, 2)))
            .unwrap_err(),
        EntryError::Invalid("the new key is already in use here")
    );
    assert!(log.state.is_member(&new_key.public()));
}

#[test]
fn a_join_carrying_the_largest_identity_document_fits_an_entry_and_a_larger_one_is_refused() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    let document = |revoked: usize| {
        sign_document(
            &alice.key,
            &DocumentContent {
                recovery: alice.recovery.public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "x".repeat(64),
                devices: vec![],
                revoked: (0..revoked)
                    .map(|_| SigningKey::generate().public())
                    .collect(),
                version: 1,
            },
        )
    };
    let largest = (0..400)
        .map(document)
        .take_while(|d| d.body.len() <= identity::MAX_DOCUMENT_BYTES)
        .last()
        .unwrap();
    assert!(largest.body.len() > identity::MAX_DOCUMENT_BYTES - 40);
    let code = b"alice";
    log.by(&owner, invite(code, 0, 0));
    let join_with = |doc: Signed| {
        PbChange::Join(pb::Join {
            invite_code: code.to_vec(),
            identity_document: Some(doc),
            ..Default::default()
        })
    };
    let over = document(largest_revoked(&largest) + 1);
    assert_eq!(
        log.try_by(&alice, join_with(over)).unwrap_err(),
        EntryError::Identity(IdentityError::TooLarge)
    );
    log.by(&alice, join_with(largest));
}

fn largest_revoked(document: &Signed) -> usize {
    identity::verify_document(document).unwrap().revoked.len()
}

fn invite_for(code: &[u8], invitee: &Person) -> PbChange {
    PbChange::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        invitee: invitee.id().to_vec(),
        ..Default::default()
    })
}

#[test]
fn a_conversation_holds_at_most_its_kinds_members() {
    for (kind, limit) in [(pb::SpaceKind::Direct, 2), (pb::SpaceKind::Group, 10)] {
        let owner = Person::new();
        let mut log = Log::found_kind(&owner, kind);
        assert!(log.state.is_conversation());
        for _ in 1..limit {
            log.admit(&owner, &Person::new());
        }
        assert_eq!(log.state.members.len(), limit);
        let late = Person::new();
        log.by(&owner, invite(b"late", 0, 0));
        assert_eq!(
            log.try_by(&late, join(&late, b"late")).unwrap_err(),
            EntryError::Limit("members")
        );
    }
}

#[test]
fn an_invite_naming_an_identity_admits_only_that_identity() {
    let owner = Person::new();
    let (bob, eve) = (Person::new(), Person::new());
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Group);
    log.by(&owner, invite_for(b"for-bob", &bob));
    assert_eq!(
        log.try_by(&eve, join(&eve, b"for-bob")).unwrap_err(),
        EntryError::Invalid("the invite is for someone else")
    );
    log.by(&bob, join(&bob, b"for-bob"));
    assert!(log.state.is_member(&bob.id()));
}

#[test]
fn a_conversations_owner_may_leave_and_the_earliest_member_left_owns_it() {
    let owner = Person::new();
    let (bob, carol) = (Person::new(), Person::new());
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Group);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    log.by(&owner, PbChange::Leave(pb::Leave {}));
    assert!(!log.state.is_member(&owner.id()));
    assert_eq!(log.state.owner, bob.id());
    // The new owner holds the owner's powers.
    log.by(&bob, kick(&carol));
    log.by(&bob, PbChange::Leave(pb::Leave {}));
    assert!(log.state.members.is_empty());
}

#[test]
fn a_later_joiner_dated_as_the_earlier_one_does_not_take_ownership() {
    let owner = Person::new();
    let carol = Person::new();
    // Dave's key sorts before Carol's, so a tie on time would favour him.
    let dave = std::iter::repeat_with(Person::new)
        .find(|p| p.id() < carol.id())
        .unwrap();
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Group);
    for person in [&carol, &dave] {
        log.by(&owner, invite(&person.id().to_vec(), 0, 0));
    }
    log.by(&carol, join(&carol, &carol.id().to_vec()));
    // Dave dates his Join with the time of Carol's, the entry before it.
    log.time -= 10;
    log.by(&dave, join(&dave, &dave.id().to_vec()));
    assert_eq!(
        log.state.members[&dave.id()].joined_at,
        log.state.members[&carol.id()].joined_at
    );
    log.by(&owner, PbChange::Leave(pb::Leave {}));
    assert_eq!(log.state.owner, carol.id(), "Carol joined first");
}

#[test]
fn a_communitys_owner_still_cannot_leave() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    assert_eq!(
        log.try_by(&owner, PbChange::Leave(pb::Leave {}))
            .unwrap_err(),
        EntryError::Invalid("the owner cannot leave")
    );
}

/// The offer of the community as `log` stands to `to`, by the recovery key
/// of `owner`.
fn offer(log: &Log, owner: &Person, to: PublicKey) -> PbChange {
    PbChange::SetCommunity(log.state.offer(&owner.recovery, &to).unwrap())
}

fn take_back() -> PbChange {
    PbChange::SetCommunity(pb::SetCommunity {
        offer_to: Some(vec![]),
        ..Default::default()
    })
}

fn take_over(from: &Person) -> PbChange {
    PbChange::TakeOver(pb::TakeOver {
        from: from.id().to_vec(),
    })
}

#[test]
fn a_community_changes_hands_once_the_member_offered_it_accepts() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let helper = log
        .by(&owner, role("Helper", Permissions::KICK_MEMBERS))
        .sequence;
    log.by(&owner, set_roles(&owner, &[helper]));
    log.by(&owner, offer(&log, &owner, bob.id()));
    assert_eq!(log.state.owner, owner.id(), "an offer alone moves nothing");
    log.try_by(&carol, take_over(&owner)).unwrap_err();
    log.by(&bob, take_over(&owner));
    let head = log.state.head_sequence;
    assert_eq!(log.state.rights, head, "send tokens from before go stale");

    // Bob has the owner's powers, the owner before what their role gives.
    let state = Community::replay(&log.entries).unwrap();
    assert_eq!((state.owner, state.offered_to), (bob.id(), None));
    assert!(state.base_permissions(&bob.id()) == Permissions::ALL);
    let left = state.base_permissions(&owner.id());
    assert!(left.contains(Permissions::KICK_MEMBERS));
    assert!(!left.contains(Permissions::MANAGE_SERVER));
    log.try_by(&owner, kick(&bob)).unwrap_err();
    log.try_by(&bob, PbChange::Leave(pb::Leave {})).unwrap_err();
    // Bob alone can give it back.
    log.try_by(&owner, take_over(&bob)).unwrap_err();
    let mut back = log.clone();
    back.by(&bob, offer(&back, &bob, owner.id()));
    back.by(&owner, take_over(&bob));
    assert_eq!(back.state.owner, owner.id());
    log.by(&owner, PbChange::Leave(pb::Leave {}));
    assert!(!log.state.is_member(&owner.id()));
}

#[test]
fn an_offer_of_the_community_ends_with_what_it_rested_on() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.by(&owner, invite(b"again", 0, 0));
    log.by(&owner, offer(&log, &owner, bob.id()));
    let accepts = |mut log: Log| log.try_by(&bob, take_over(&owner)).is_ok();
    assert!(accepts(log.clone()));

    let mut taken_back = log.clone();
    taken_back.by(&owner, take_back());
    assert!(!accepts(taken_back));

    let mut timed_out = log.clone();
    timed_out.by(&owner, time_out(&bob, log.time + 1000));
    assert!(!accepts(timed_out.clone()));
    timed_out.time += 2000;
    assert!(accepts(timed_out));

    let mut came_back = log.clone();
    came_back.by(&bob, PbChange::Leave(pb::Leave {}));
    came_back.by(&bob, join(&bob, b"again"));
    assert!(!accepts(came_back));

    // The offer names the key replaced.
    let new = SigningKey::generate();
    let statement = sign_rotation(&owner.recovery, owner.id(), new.public(), log.time);
    let mut rekeyed = log.clone();
    rekeyed
        .try_key(&new, rotate(statement, owner.document_by(&new, 1)))
        .unwrap();
    assert_eq!(rekeyed.state.offered_to, None);
    // And another successor disputes them: they offer nothing then.
    let other = SigningKey::generate();
    let statement = sign_rotation(&owner.recovery, owner.id(), other.public(), log.time);
    let mut disputed = rekeyed.clone();
    let again = offer(&disputed, &owner, bob.id());
    disputed.try_key(&new, again).unwrap();
    disputed
        .try_key(&other, rotate(statement, owner.document_by(&other, 1)))
        .unwrap();
    assert_eq!(disputed.state.owner, new.public());
    assert_eq!(disputed.state.offered_to, None);
}

#[test]
fn only_the_owner_offers_the_community_and_only_to_someone_who_could_act_as_its_owner() {
    let (owner, admin, bob) = (Person::new(), Person::new(), Person::new());
    let bot = BotKeys::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &admin);
    log.admit(&owner, &bob);
    log.by(&owner, add_bot(&bot, vec![]));
    let admins = log
        .by(&owner, role("Admins", Permissions::ADMINISTRATOR))
        .sequence;
    log.by(&owner, set_roles(&admin, &[admins]));
    // One invited again after a dispute would own it without its powers.
    let (mine, theirs) = (SigningKey::generate(), SigningKey::generate());
    for key in [&mine, &theirs] {
        let statement = sign_rotation(&bob.recovery, bob.id(), key.public(), log.time);
        log.try_key(key, rotate(statement, bob.document_by(key, 1)))
            .unwrap();
    }
    log.by(&owner, invite(b"after", 0, 0));
    let again = PbChange::Join(pb::Join {
        invite_code: b"after".to_vec(),
        identity_document: Some(bob.document_by(&mine, 2)),
        ..Default::default()
    });
    log.try_key(&mine, again).unwrap();

    let stranger = Person::new().id();
    let to_admin = offer(&log, &owner, admin.id());
    let to = |who| offer(&log, &owner, who);
    let refused = [
        (&admin.key, to_admin.clone()),
        (&owner.key, to(mine.public())),
        (&owner.key, to(bot.person.id())),
        (&owner.key, to(owner.id())),
        (&owner.key, to(stranger)),
    ];
    for (author, change) in refused {
        let entry = log.next(author, change);
        assert!(log.state.check_new(&entry).is_err());
        // Releases before offers take such an entry, so replay does too,
        // and offers nothing by it.
        let mut state = log.state.clone();
        state.apply(&entry).unwrap();
        assert_eq!(state.offered_to, None);
    }
    let entry = log.next(&owner.key, to_admin);
    log.state.check_new(&entry).unwrap();
}

/// Else a key change, which gives the owner everything else back, wouldn't
/// give them their community.
#[test]
fn whoever_only_got_at_the_owners_sign_in_gives_the_community_to_nobody() {
    let (owner, thief) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &thief);
    let real = log.state.offer(&owner.recovery, &thief.id()).unwrap();
    assert!(log.state.offer(&thief.recovery, &thief.id()).is_none());
    let mut unsigned = real.clone();
    unsigned.offer_order = None;
    let body = real.offer_order.as_ref().unwrap().body.clone();
    let mut by_identity = real.clone();
    by_identity.offer_order = Some(owner.key.sign(Purpose::HandOver, body));
    // One made and taken back serves no more.
    let mut used = log.clone();
    used.by(&owner, PbChange::SetCommunity(real.clone()));
    used.by(&owner, take_back());
    for (mut log, offer) in [(log.clone(), unsigned), (log, by_identity), (used, real)] {
        let entry = log.next(&owner.key, PbChange::SetCommunity(offer));
        assert!(log.state.check_new(&entry).is_err());
        let mut state = log.state.clone();
        state.apply(&entry).unwrap();
        assert_eq!(state.offered_to, None);
    }
}

#[test]
fn a_community_handed_over_on_the_side_a_failover_lost_keeps_its_owner() {
    let (mut at_fork, [owner, bob, ..]) = community_kept_on_b();
    at_fork.by(&owner, offer(&at_fork, &owner, bob.id()));
    let (mut old, mut new) = (at_fork.clone(), at_fork.clone());
    let head = at_fork.state.head_sequence;
    let reports = vec![report(&at_fork, &owner, FAILOVER_AFTER_SECONDS)];
    new.by(&owner, failover("b.example", 7, head, reports));
    old.by(&bob, take_over(&owner));
    old.by(&owner, PbChange::Leave(pb::Leave {}));
    let entries = after_fork(&old, &at_fork);
    new.by(&bob, PbChange::LostBranch(pb::LostBranch { entries }));
    assert_eq!(new.state.owner, owner.id());
    assert!(new.state.is_member(&owner.id()));
    new.by(&bob, take_over(&owner));

    // An offer the owner took back there is none here either.
    let (mut old, mut new) = (at_fork.clone(), at_fork.clone());
    let reports = vec![report(&at_fork, &owner, FAILOVER_AFTER_SECONDS)];
    new.by(&owner, failover("b.example", 7, head, reports));
    old.by(&owner, take_back());
    let entries = after_fork(&old, &at_fork);
    new.by(&bob, PbChange::LostBranch(pb::LostBranch { entries }));
    assert_eq!(new.state.offered_to, None);
}

/// Which side of a split wins, for every length of the two branches, the
/// first by row: true for `ours`. Whoever holds either side picks the same,
/// and as a branch grows the verdict changes once at most: servers that hold
/// different lengths of one would otherwise each give way to the other.
fn verdicts(at_fork: &Log, ours: &[Signed], theirs: &[Signed]) -> Vec<Vec<bool>> {
    let verdict = |i: usize, j: usize| {
        let (ours, theirs) = (&ours[..=i], &theirs[..=j]);
        let ours_wins = winning_side(&at_fork.state, ours, theirs).unwrap() == Side::Ours;
        let turned = winning_side(&at_fork.state, theirs, ours).unwrap() == Side::Theirs;
        assert_eq!(ours_wins, turned, "lengths {i} and {j}");
        ours_wins
    };
    let rows: Vec<Vec<bool>> = (0..ours.len())
        .map(|i| (0..theirs.len()).map(|j| verdict(i, j)).collect())
        .collect();
    let columns = (0..theirs.len()).map(|j| rows.iter().map(|row| row[j]).collect());
    for line in rows.iter().cloned().chain(columns) {
        let changes = line.windows(2).filter(|w| w[0] != w[1]).count();
        assert!(changes <= 1, "{rows:?}");
    }
    rows
}

/// A failover from before a handover, which its signer can date back, loses
/// to the side that made it, whoever signs it and whatever they may do.
#[test]
fn a_failover_from_before_a_community_was_handed_over_does_not_undo_it() {
    let (mut log, [owner, bob, carol, dave]) = community_kept_on_b();
    let admin = log
        .by(&owner, role("Admin", Permissions::ADMINISTRATOR))
        .sequence;
    log.by(&owner, set_roles(&owner, &[admin]));
    log.by(&owner, set_roles(&carol, &[admin]));
    let hands_over = |log: &mut Log, from: &Person, to: &Person| {
        log.by(from, offer(log, from, to.id()));
        log.by(to, take_over(from));
    };
    let failed_over = |at_fork: &Log, signer: &Person| {
        let mut side = at_fork.clone();
        let reports = vec![report(&side, signer, FAILOVER_AFTER_SECONDS)];
        let head = side.state.head_sequence;
        side.by(signer, failover("b.example", 7, head, reports));
        side
    };

    // It wins while the community is only offered, and no more from the
    // handover on, handed back or not.
    let mut old = log.clone();
    hands_over(&mut old, &owner, &bob);
    hands_over(&mut old, &bob, &owner);
    let old = after_fork(&old, &log);
    for signer in [&owner, &carol] {
        let side = after_fork(&failed_over(&log, signer), &log);
        assert_eq!(verdicts(&log, &side, &old), [[true, false, false, false]]);
    }

    // The owner's new key isn't someone else's.
    let mut rekeyed = log.clone();
    let new = SigningKey::generate();
    let statement = sign_rotation(&owner.recovery, owner.id(), new.public(), log.time);
    rekeyed
        .try_key(&new, rotate(statement, owner.document_by(&new, 1)))
        .unwrap();
    let side = after_fork(&failed_over(&log, &carol), &log);
    assert_eq!(verdicts(&log, &side, &after_fork(&rekeyed, &log)), [[true]]);

    // Where the side that handed it over had failed over itself, another
    // failover from the same entry doesn't win by denying the first one's
    // signer the right to it, however its entry hashes.
    let mut first = failed_over(&log, &carol);
    hands_over(&mut first, &owner, &bob);
    let first = after_fork(&first, &log);
    for later in 0..16 {
        let mut at = log.clone();
        at.time += later;
        let mut second = failed_over(&at, &owner);
        second.by(&owner, set_roles(&carol, &[]));
        let demotes = after_fork(&second, &log);
        assert_eq!(verdicts(&log, &first, &demotes)[2], [true, true]);
        // Two handovers: whichever hashes lower, as for any two failovers.
        hands_over(&mut second, &owner, &dave);
        verdicts(&log, &first, &after_fork(&second, &log));
    }
}

fn hub_move(to: &str, space: u64, base_sequence: u64) -> PbChange {
    PbChange::HubMove(pb::HubMove {
        space,
        to_domain: to.into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence,
        reachability: vec![],
    })
}

#[test]
fn a_conversation_moves_only_by_a_member_building_on_the_entry_before() {
    let owner = Person::new();
    let (bob, carol) = (Person::new(), Person::new());
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Group);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let member_until = log.state.head_sequence;
    log.by(&owner, kick(&bob));
    let head = log.state.head_sequence;

    // A server's own key, or anyone else outside the conversation.
    let server = SigningKey::generate();
    assert_eq!(
        log.try_key(&server, hub_move("b.example", 7, head))
            .unwrap_err(),
        EntryError::NotAMember
    );
    // A removed member, naming the head from while they were a member.
    assert_eq!(
        log.try_by(&bob, hub_move("b.example", 7, member_until))
            .unwrap_err(),
        EntryError::NotAMember
    );
    // A member's move built on an earlier head.
    assert_eq!(
        log.try_by(&carol, hub_move("b.example", 7, head - 1))
            .unwrap_err(),
        EntryError::Invalid("a move builds on the entry before it")
    );
    assert!(log.state.hub.is_none());

    let applied = log.by(&carol, hub_move("b.example", 7, head));
    let hub = Hub {
        domain: Host::parse("b.example").unwrap(),
        space: 7,
    };
    assert_eq!(applied.effect, Effect::HubMoved(hub.clone()));
    assert_eq!(log.state.hub, Some(hub));
    assert_eq!(log.state.hub_moved_at, Some(head + 1));
}

/// A community moves only by a member with "Manage server", by hand, to
/// a server its log names to keep its copy, and never to space 0.
#[test]
fn a_community_moves_only_by_manage_server_to_a_server_keeping_its_copy() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.by(&owner, invite_for(b"alice's", &alice));
    log.by(&alice, join(&alice, b"alice's"));
    let head = log.state.head_sequence;
    assert_eq!(
        log.try_by(&owner, hub_move("b.example", 7, head))
            .unwrap_err(),
        EntryError::Invalid("a community moves only to a server keeping its copy")
    );
    log.by(&owner, community_copies(&["b.example"], &[]));
    let head = log.state.head_sequence;
    assert_eq!(
        log.try_by(&alice, hub_move("b.example", 7, head))
            .unwrap_err(),
        EntryError::NotPermitted
    );
    let mut placement = hub_move("b.example", 7, head);
    if let PbChange::HubMove(m) = &mut placement {
        m.reason = pb::MoveReason::Placement as i32;
    }
    assert_eq!(
        log.try_by(&owner, placement).unwrap_err(),
        EntryError::Invalid("a community moves only by hand or by failover")
    );
    assert_eq!(
        log.try_by(&owner, hub_move("b.example", 0, head))
            .unwrap_err(),
        EntryError::Invalid("a moved space is never 0")
    );
    let admin = log
        .by(&owner, role("Admin", Permissions::MANAGE_SERVER))
        .sequence;
    log.by(&owner, set_roles(&alice, &[admin]));
    let head = log.state.head_sequence;
    let hub = Hub {
        domain: Host::parse("b.example").unwrap(),
        space: 7,
    };
    assert_eq!(
        log.by(&alice, hub_move("b.example", 7, head)).effect,
        Effect::HubMoved(hub.clone())
    );
    assert_eq!(log.state.hub, Some(hub));
    // The hub's copy stays named while it is the hub.
    assert_eq!(
        log.try_by(&owner, community_copies(&[], &["b.example"]))
            .unwrap_err(),
        EntryError::Invalid("the community's server keeps its copy while it is the hub")
    );
}

fn replica_homes(homes: pb::ReplicaHomes) -> PbChange {
    PbChange::ReplicaSet(pb::ReplicaSet {
        add: vec![],
        remove: vec![],
        homes: homes as i32,
    })
}

/// A server can't turn a conversation's copies off (or on) for its
/// members, nor can anyone outside it; a community keeps none.
#[test]
fn only_a_member_turns_a_conversations_copies_on_homes_off_or_on() {
    let owner = Person::new();
    let bob = Person::new();
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Direct);
    log.admit(&owner, &bob);
    assert!(log.state.replicas_on_homes);

    let server = SigningKey::generate();
    assert_eq!(
        log.try_key(&server, replica_homes(pb::ReplicaHomes::Off))
            .unwrap_err(),
        EntryError::NotAMember
    );
    assert_eq!(
        log.try_by(&bob, replica_homes(pb::ReplicaHomes::On))
            .unwrap_err(),
        EntryError::Invalid("the copies change nothing")
    );
    assert!(log.state.replicas_on_homes);

    let applied = log.by(&bob, replica_homes(pb::ReplicaHomes::Off));
    assert_eq!(applied.effect, Effect::ReplicasChanged);
    assert!(!log.state.replicas_on_homes);
    log.by(&owner, replica_homes(pb::ReplicaHomes::On));
    assert!(log.state.replicas_on_homes);

    let mut community = Log::found(&owner);
    assert!(!community.state.replicas_on_homes);
    assert_eq!(
        community
            .try_by(&owner, replica_homes(pb::ReplicaHomes::On))
            .unwrap_err(),
        EntryError::Invalid("a community keeps no copies on its members' servers")
    );
}

fn replica_servers(add: &[&str], remove: &[&str]) -> PbChange {
    PbChange::ReplicaSet(pb::ReplicaSet {
        add: add.iter().map(|d| d.to_string()).collect(),
        remove: remove.iter().map(|d| d.to_string()).collect(),
        homes: pb::ReplicaHomes::On as i32,
    })
}

/// Any member names the servers keeping copies besides members' homes,
/// each once and at most 16, and removes only one named; a server can't.
#[test]
fn a_member_names_the_servers_keeping_copies_of_a_conversation() {
    let owner = Person::new();
    let bob = Person::new();
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Direct);
    log.admit(&owner, &bob);

    let server = SigningKey::generate();
    assert_eq!(
        log.try_key(&server, replica_servers(&["c.example"], &[]))
            .unwrap_err(),
        EntryError::NotAMember
    );
    log.by(&bob, replica_servers(&["C.example", "d.example"], &[]));
    let named = |log: &Log| -> Vec<String> {
        log.state
            .replica_servers
            .iter()
            .map(|h| h.to_string())
            .collect()
    };
    assert_eq!(named(&log), ["c.example", "d.example"]);
    for (add, remove, why) in [
        (
            &["c.example"][..],
            &[][..],
            "a server is added only while it keeps no copies",
        ),
        (
            &["e.example", "e.example"][..],
            &[][..],
            "a server is added only while it keeps no copies",
        ),
        (
            &[][..],
            &["e.example"][..],
            "only a server keeping copies is removed",
        ),
        (
            &["not a domain"][..],
            &[][..],
            "copies are kept on servers named by domain",
        ),
        (&[][..], &[][..], "the copies change nothing"),
    ] {
        assert_eq!(
            log.try_by(&owner, replica_servers(add, remove))
                .unwrap_err(),
            EntryError::Invalid(why),
            "{add:?} {remove:?}"
        );
    }
    log.by(&owner, replica_servers(&["e.example"], &["c.example"]));
    assert_eq!(named(&log), ["d.example", "e.example"]);

    let more: Vec<String> = (0..14).map(|n| format!("s{n}.example")).collect();
    let more: Vec<&str> = more.iter().map(String::as_str).collect();
    log.by(&owner, replica_servers(&more, &[]));
    assert_eq!(log.state.replica_servers.len(), 16);
    assert_eq!(
        log.try_by(&owner, replica_servers(&["f.example"], &[]))
            .unwrap_err(),
        EntryError::Invalid("copies are kept on at most 16 servers")
    );
}

/// `cargo test --release -p moose-core replay_benchmark -- --ignored --nocapture`
#[test]
#[ignore = "run by hand with --release"]
fn replay_benchmark_a_year_of_a_1000_member_community() {
    let start = std::time::Instant::now();
    let result = benchmark_replay(1000, 4000, &|| start.elapsed().as_secs_f64() * 1000.0).unwrap();
    println!("{result:?}");
    assert_eq!((result.entries, result.members), (4002, 1002));
    // About 3,000 devices read the channels nobody is kept from.
    assert!(result.devices >= 3000, "{result:?}");
    // Under the 3 s join-time target, which the network also needs; the
    // bound catches a return of per-entry work that grows with the
    // community (it was 165 s before).
    assert!(result.tracked_ms < 2000.0, "{result:?}");
}

#[test]
fn the_replay_benchmark_runs_on_a_small_log() {
    let start = std::time::Instant::now();
    let result = benchmark_replay(3, 400, &|| start.elapsed().as_secs_f64() * 1000.0).unwrap();
    assert_eq!((result.entries, result.members), (402, 5));
}

fn failover(to: &str, space: u64, base_sequence: u64, reports: Vec<Signed>) -> PbChange {
    PbChange::HubMove(pb::HubMove {
        space,
        to_domain: to.into(),
        reason: pb::MoveReason::Failover as i32,
        base_sequence,
        reachability: reports,
    })
}

/// `member`'s report that the hub at a.example was out of reach from
/// `since` until the log's next entry's time.
fn report(log: &Log, member: &Person, since_before: u64) -> Signed {
    let at = log.time + 10;
    sign_reachability(
        &member.key,
        &log.state,
        &Host::parse("a.example").unwrap(),
        at - since_before,
        at,
    )
}

#[test]
fn a_failover_takes_its_signers_report_and_fresh_reports_from_members_and_most_exempt_it() {
    let owner = Person::new();
    let (bob, carol, stranger) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Group);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let head = log.state.head_sequence;
    let long = FAILOVER_AFTER_SECONDS;
    let refusals = [
        (vec![], "a failover carries its signer's own report"),
        (
            vec![report(&log, &carol, long)],
            "a failover carries its signer's own report",
        ),
        (
            vec![report(&log, &bob, long - 1)],
            "a failover waits until the hub was out of reach for 15 minutes",
        ),
        (
            vec![report(&log, &bob, long), report(&log, &bob, long)],
            "a failover carries one report per member",
        ),
    ];
    for (reports, why) in refusals {
        assert_eq!(
            log.clone()
                .try_by(&bob, failover("b.example", 7, head, reports))
                .unwrap_err(),
            EntryError::Invalid(why)
        );
    }
    let mut stale = log.clone();
    let old = report(&stale, &bob, long);
    stale.time += REPORT_FRESH_SECONDS + 10;
    assert_eq!(
        stale
            .try_by(&bob, failover("b.example", 7, head, vec![old]))
            .unwrap_err(),
        EntryError::Invalid("a reachability report is out of date")
    );
    assert_eq!(
        log.clone()
            .try_by(
                &bob,
                failover(
                    "b.example",
                    7,
                    head,
                    vec![report(&log, &bob, long), report(&log, &stranger, long)]
                )
            )
            .unwrap_err(),
        EntryError::NotAMember
    );
    // A report naming the server the move goes to is no reason to go there.
    assert_eq!(
        log.clone()
            .try_by(
                &bob,
                failover("a.example", 7, head, vec![report(&log, &bob, long)])
            )
            .unwrap_err(),
        EntryError::Invalid("a reachability report names the hub the conversation leaves")
    );
    // A move made by hand carries none.
    let mut by_hand = log.clone();
    let mut change = hub_move("b.example", 7, head);
    if let PbChange::HubMove(m) = &mut change {
        m.reachability = vec![report(&by_hand, &bob, long)];
    }
    assert_eq!(
        by_hand.try_by(&bob, change).unwrap_err(),
        EntryError::Invalid("only a failover carries reachability reports")
    );

    // One of three reporting: taken, but counted against the weekly limit.
    let mut one = log.clone();
    one.by(
        &bob,
        failover("b.example", 7, head, vec![report(&log, &bob, long)]),
    );
    assert!(!one.state.hub_move_exempt);
    assert_eq!(
        one.state.failover_base.as_ref().unwrap().head_sequence,
        head
    );
    // Two of three: exempt.
    let both = vec![report(&log, &bob, long), report(&log, &carol, long)];
    log.by(&bob, failover("b.example", 7, head, both));
    assert!(log.state.hub_move_exempt);
    assert_eq!(
        log.state.hub.as_ref().unwrap().domain.to_string(),
        "b.example"
    );

    // In a direct conversation, half is not most.
    let mut direct = Log::found_kind(&owner, pb::SpaceKind::Direct);
    direct.admit(&owner, &bob);
    let head = direct.state.head_sequence;
    let own = vec![report(&direct, &bob, long)];
    direct.by(&bob, failover("b.example", 7, head, own));
    assert!(!direct.state.hub_move_exempt);
}

/// A report gathered from another member counts only for the
/// conversation it names: Carol's report for another conversation she and
/// Bob are in is refused, though signed by her and naming the same hub.
#[test]
fn a_failover_refuses_a_gathered_report_for_another_conversation() {
    let owner = Person::new();
    let (bob, carol) = (Person::new(), Person::new());
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Group);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    // Bob started the other one.
    let mut other = Log::found_kind(&bob, pb::SpaceKind::Group);
    other.admit(&bob, &carol);
    other.time = log.time;
    let head = log.state.head_sequence;
    let long = FAILOVER_AFTER_SECONDS;
    let reports = vec![report(&log, &bob, long), report(&other, &carol, long)];
    assert_eq!(
        log.try_by(&bob, failover("b.example", 7, head, reports))
            .unwrap_err(),
        EntryError::Invalid("a report for another conversation")
    );
}

/// A group of three at the fork point (owner, Bob, Carol); the old hub's
/// side and the side failing over to b.example, its move by `signer`.
fn split(signer_is_bob: bool) -> (Person, Person, Person, Log, Log, Log) {
    let owner = Person::new();
    let (bob, carol) = (Person::new(), Person::new());
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Group);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let at_fork = log.clone();
    let signer = if signer_is_bob { &bob } else { &carol };
    let mut failed_over = log.clone();
    let head = log.state.head_sequence;
    let reports = vec![report(&failed_over, signer, FAILOVER_AFTER_SECONDS)];
    failed_over.by(signer, failover("b.example", 7, head, reports));
    (owner, bob, carol, at_fork, log, failed_over)
}

fn after_fork(log: &Log, at_fork: &Log) -> Vec<Signed> {
    log.entries[at_fork.entries.len()..].to_vec()
}

#[test]
fn a_split_follows_the_failover_unless_its_signer_was_removed_on_the_other_side_or_that_side_moved()
{
    // The old hub took a message's worth of change meanwhile.
    let (owner, _bob, carol, at_fork, mut old, mut new) = split(true);
    old.by(&owner, invite(b"later", 0, 0));
    new.by(&carol, invite(b"other", 0, 0));
    let (o, n) = (after_fork(&old, &at_fork), after_fork(&new, &at_fork));
    assert_eq!(winning_side(&at_fork.state, &o, &n), Some(Side::Theirs));
    assert_eq!(winning_side(&at_fork.state, &n, &o), Some(Side::Ours));

    // Bob, kicked on the old hub's side, signed the failover on the
    // replica's, built on an entry from before his kick: void.
    let (owner, bob, _carol, at_fork, mut old, new) = split(true);
    old.by(&owner, kick(&bob));
    let (o, n) = (after_fork(&old, &at_fork), after_fork(&new, &at_fork));
    assert_eq!(winning_side(&at_fork.state, &o, &n), Some(Side::Ours));
    assert_eq!(winning_side(&at_fork.state, &n, &o), Some(Side::Theirs));
    // Carol's failover stands though Bob was kicked.
    let (owner, bob, _carol, at_fork, mut old, new) = split(false);
    old.by(&owner, kick(&bob));
    let (o, n) = (after_fork(&old, &at_fork), after_fork(&new, &at_fork));
    assert_eq!(winning_side(&at_fork.state, &o, &n), Some(Side::Theirs));

    // The old hub's side moved by hand meanwhile: its move stands.
    let (owner, _bob, _carol, at_fork, mut old, new) = split(true);
    let head = old.state.head_sequence;
    old.by(&owner, invite(b"x", 0, 0));
    old.by(&owner, hub_move("c.example", 9, head + 1));
    let (o, n) = (after_fork(&old, &at_fork), after_fork(&new, &at_fork));
    assert_eq!(winning_side(&at_fork.state, &o, &n), Some(Side::Ours));

    // Two replicas failed over at once: the lower hash wins, either way.
    let (_owner, _bob, carol, at_fork, _old, by_bob) = split(true);
    let mut by_carol = at_fork.clone();
    let head = at_fork.state.head_sequence;
    let carol_report = report(&by_carol, &carol, FAILOVER_AFTER_SECONDS);
    by_carol.by(&carol, failover("c.example", 9, head, vec![carol_report]));
    let (b, c) = (
        after_fork(&by_bob, &at_fork),
        after_fork(&by_carol, &at_fork),
    );
    let lower = if entry_hash(&b[0]) < entry_hash(&c[0]) {
        Side::Ours
    } else {
        Side::Theirs
    };
    assert_eq!(winning_side(&at_fork.state, &b, &c), Some(lower));
    let flipped = if lower == Side::Ours {
        Side::Theirs
    } else {
        Side::Ours
    };
    assert_eq!(winning_side(&at_fork.state, &c, &b), Some(flipped));

    // No failover: a split this rule doesn't settle.
    let (owner, bob, _carol, at_fork, mut one, _) = split(true);
    let mut other = at_fork.clone();
    one.by(&owner, invite(b"1", 0, 0));
    other.by(&bob, invite(b"2", 0, 0));
    let (a, b) = (after_fork(&one, &at_fork), after_fork(&other, &at_fork));
    assert_eq!(winning_side(&at_fork.state, &a, &b), None);
}

#[test]
fn a_hub_holds_members_to_what_the_lost_side_narrows_until_it_is_carried() {
    let (owner, bob, carol, at_fork, mut old, mut new) = split(true);
    old.by(&owner, kick(&carol));
    old.by(&owner, invite(b"later", 0, 0));
    let lost = after_fork(&old, &at_fork);

    let held = new.state.narrowed_by_lost(&lost).unwrap().unwrap();
    assert!(!held.is_member(&carol.id()) && held.is_member(&bob.id()));
    // Entries that don't follow on from the split narrow nothing.
    assert_eq!(
        new.state.narrowed_by_lost(&lost[1..]).unwrap_err(),
        EntryError::WrongSequence {
            expected: at_fork.state.head_sequence + 1
        }
    );
    // Once a member carried the first entry, the rest is still held;
    // once all of it, nothing is.
    new.by(
        &bob,
        PbChange::LostBranch(pb::LostBranch {
            entries: lost[..1].to_vec(),
        }),
    );
    assert!(new.state.narrowed_by_lost(&lost).unwrap().is_some());
    new.by(
        &bob,
        PbChange::LostBranch(pb::LostBranch {
            entries: lost[1..].to_vec(),
        }),
    );
    assert!(new.state.narrowed_by_lost(&lost).unwrap().is_none());
    assert!(at_fork.state.narrowed_by_lost(&lost).unwrap().is_none());
}

#[test]
fn a_lost_branch_narrows_access_here_and_widens_none() {
    let (owner, bob, carol, at_fork, mut old, mut new) = split(true);
    let dave = Person::new();
    // On the old hub's side: Carol kicked, @everyone loses a permission,
    // and Dave joins.
    old.by(&owner, kick(&carol));
    old.by(
        &owner,
        PbChange::EditRole(pb::EditRole {
            role: EVERYONE,
            permissions: Some(
                Permissions::EVERYONE_DEFAULT
                    .minus(Permissions::EMBED_LINKS)
                    .0,
            ),
            ..Default::default()
        }),
    );
    old.admit(&owner, &dave);
    let lost = after_fork(&old, &at_fork);

    // Before the failover, nothing is carried.
    let mut plain = at_fork.clone();
    assert_eq!(
        plain
            .try_by(
                &bob,
                PbChange::LostBranch(pb::LostBranch {
                    entries: lost.clone()
                })
            )
            .unwrap_err(),
        EntryError::Invalid("only a log a failover split carries a lost branch")
    );
    // A branch holding a move isn't one this side won against.
    let mut moved = at_fork.clone();
    let head = moved.state.head_sequence;
    moved.by(&owner, hub_move("c.example", 3, head));
    let with_move = after_fork(&moved, &at_fork);
    assert_eq!(
        new.clone()
            .try_by(
                &bob,
                PbChange::LostBranch(pb::LostBranch { entries: with_move })
            )
            .unwrap_err(),
        EntryError::Invalid("a lost branch holding a move would have won")
    );

    // In two parts, each following on from the last.
    let (first, second) = lost.split_at(2);
    new.by(
        &bob,
        PbChange::LostBranch(pb::LostBranch {
            entries: first.to_vec(),
        }),
    );
    assert!(!new.state.is_member(&carol.id()));
    assert!(
        !new.state.roles[&EVERYONE]
            .permissions
            .contains(Permissions::EMBED_LINKS)
    );
    // The first part again says nothing new.
    assert_eq!(
        new.clone()
            .try_by(
                &bob,
                PbChange::LostBranch(pb::LostBranch {
                    entries: first.to_vec()
                })
            )
            .unwrap_err(),
        EntryError::Invalid("a lost branch carries what is new")
    );
    new.by(
        &bob,
        PbChange::LostBranch(pb::LostBranch {
            entries: second.to_vec(),
        }),
    );
    // Dave's joining there widened: not taken.
    assert!(!new.state.is_member(&dave.id()));
    assert!(new.state.is_member(&bob.id()) && new.state.is_member(&owner.id()));

    // A role an overwrite on the winning side denies something to stays
    // with a member the losing side took it from: losing it would widen.
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Group);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let muted = log.by(&owner, role("Muted", Permissions::NONE)).sequence;
    log.by(&owner, set_roles(&carol, &[muted]));
    let general = log.by(&owner, channel("general", 0)).sequence;
    let at_fork = log.clone();
    let mut old = log.clone();
    old.by(&owner, set_roles(&carol, &[]));
    let lost = after_fork(&old, &at_fork);
    let mut new = log;
    let head = new.state.head_sequence;
    let reports = vec![report(&new, &bob, FAILOVER_AFTER_SECONDS)];
    new.by(&bob, failover("b.example", 7, head, reports));
    new.by(
        &owner,
        overwrite(
            pb::set_overwrite::Target::Channel(general),
            Subject::Role(muted),
            Permissions::NONE,
            Permissions::SEND_MESSAGES,
        ),
    );
    new.by(&bob, PbChange::LostBranch(pb::LostBranch { entries: lost }));
    assert!(new.state.members[&carol.id()].roles.contains(&muted));
    assert!(
        !new.state
            .channel_permissions(&carol.id(), general, 0)
            .contains(Permissions::SEND_MESSAGES)
    );
}

/// What the lost side made itself, a change there may name: its author is
/// judged by their rights here all the same.
#[test]
fn a_change_that_names_what_the_lost_side_made_is_judged_by_its_authors_rights() {
    let [owner, eve, carol, dave, frank] = std::array::from_fn(|_| Person::new());
    let mut log = Log::found(&owner);
    for person in [&eve, &carol, &dave] {
        let code = person.id().to_vec();
        log.by(&owner, invite_for(&code, person));
        log.by(person, join(person, &code));
    }
    let staff = Permissions::MANAGE_ROLES
        .union(Permissions::KICK_MEMBERS)
        .union(Permissions::BAN_MEMBERS)
        .union(Permissions::CREATE_INVITE)
        .union(Permissions::SEND_MESSAGES);
    let move_role = |role, position| PbChange::MoveRole(pb::MoveRole { role, position });
    let regular = log.by(&owner, role("Regular", Permissions::NONE)).sequence;
    let staff = log.by(&owner, role("Staff", staff)).sequence;
    log.by(&owner, move_role(staff, 2));
    log.by(&owner, set_roles(&eve, &[staff]));
    log.by(&owner, set_roles(&carol, &[regular]));
    let general = log.by(&owner, channel("general", 0)).sequence;
    log.by(&owner, community_copies(&["b.example"], &[]));
    let at_fork = log.clone();
    let made = at_fork.state.head_sequence + 1;
    let muted = |subject| {
        let target = pb::set_overwrite::Target::Channel(general);
        overwrite(
            target,
            subject,
            Permissions::NONE,
            Permissions::SEND_MESSAGES,
        )
    };
    let head = at_fork.state.head_sequence;
    for by in [&owner, &eve] {
        let sides: [Vec<(&Person, PbChange)>; 4] = [
            vec![
                (by, role("Guests", Permissions::NONE)),
                (by, set_roles(&carol, &[made])),
                (by, kick(&dave)),
            ],
            vec![
                (by, role("Muted", Permissions::NONE)),
                (by, muted(Subject::Role(made))),
                (by, ban(&dave)),
            ],
            vec![
                (by, invite_for(b"frank", &frank)),
                (&frank, join(&frank, b"frank")),
                (by, muted(Subject::Member(frank.id()))),
                (by, kick(&dave)),
            ],
            vec![
                (by, role("Guests", Permissions::NONE)),
                (by, move_role(made, 2)),
                (by, set_roles(&carol, &[made])),
                (by, kick(&dave)),
            ],
        ];
        for (nth, side) in sides.into_iter().enumerate() {
            let most = side.len();
            let mut old = at_fork.clone();
            side.into_iter().for_each(|(by, change)| {
                old.by(by, change);
            });
            let lost = after_fork(&old, &at_fork);
            let mut new = at_fork.clone();
            let reports = vec![report(&new, &owner, FAILOVER_AFTER_SECONDS)];
            new.by(&owner, failover("b.example", 7, head, reports));
            let time = new.time;
            let none: Vec<Signed> = vec![];
            assert_eq!(new.state.passed_over(&lost, time), none, "{nth}");
            // Not once they may do it here no more, or are gone.
            let takes = lost[most - 2..].to_vec();
            for since in [set_roles(&eve, &[]), kick(&eve)] {
                let mut new = new.clone();
                new.by(&owner, since);
                let beyond = if by.id() == eve.id() {
                    takes.clone()
                } else {
                    vec![]
                };
                assert_eq!(new.state.passed_over(&lost, time), beyond, "{nth}");
            }
        }
    }
}

/// Whoever was removed here has not even everybody's rights.
#[test]
fn somebody_removed_here_takes_nothing_by_what_everybody_may_do() {
    let [owner, eve] = std::array::from_fn(|_| Person::new());
    let mut log = Log::found(&owner);
    log.by(&owner, invite_for(b"eve", &eve));
    log.by(&eve, join(&eve, b"eve"));
    let general = log.by(&owner, channel("general", 0)).sequence;
    let all = Permissions::EVERYONE_DEFAULT.union(Permissions::MANAGE_ROLES);
    log.by(
        &owner,
        PbChange::EditRole(pb::EditRole {
            role: EVERYONE,
            permissions: Some(all.0),
            ..Default::default()
        }),
    );
    log.by(&owner, community_copies(&["b.example"], &[]));
    let at_fork = log.clone();
    let mut old = log.clone();
    old.by(
        &eve,
        overwrite(
            pb::set_overwrite::Target::Channel(general),
            Subject::Role(EVERYONE),
            Permissions::NONE,
            Permissions::SEND_MESSAGES,
        ),
    );
    let lost = after_fork(&old, &at_fork);
    let reports = vec![report(&log, &owner, FAILOVER_AFTER_SECONDS)];
    let head = log.state.head_sequence;
    log.by(&owner, failover("b.example", 7, head, reports));
    assert!(log.state.passed_over(&lost, log.time).is_empty());
    log.by(&owner, kick(&eve));
    assert_eq!(log.state.passed_over(&lost, log.time), lost[..1]);
}

#[test]
fn a_member_s_new_recovery_key_and_a_rotation_it_signs_are_followed_from_their_documents() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    // The log pins Alice's first recovery key; her next document names a
    // new one and carries the change her first key signed.
    let second = RecoveryKey::generate();
    let changed = moose_identity::identity::change_recovery(
        &alice.key,
        &alice.document(),
        &alice.recovery,
        &second,
        log.time,
    )
    .unwrap();
    log.by(
        &alice,
        PbChange::UpdateIdentity(pb::UpdateIdentity {
            document: Some(changed.clone()),
        }),
    );
    // Later she loses her key: the rotation is signed by the new recovery
    // key, which a log that missed the update learns from the document.
    let mut missed = Log::found(&owner);
    missed.admit(&owner, &alice);
    let new_key = SigningKey::generate();
    let certificate = moose_identity::identity::issue_device_certificate(
        &new_key,
        SigningKey::generate().public(),
        "Laptop",
        missed.time,
    );
    let (statement, next) = moose_identity::identity::rotate_identity(
        &second,
        &changed,
        &new_key,
        &certificate,
        missed.time,
    )
    .unwrap();
    for log in [&mut log, &mut missed] {
        let effect = log
            .try_key(&new_key, rotate(statement.clone(), next.clone()))
            .unwrap()
            .effect;
        assert_eq!(
            effect,
            Effect::IdentityRotated {
                old: alice.id(),
                new: new_key.public()
            }
        );
    }
}

#[test]
fn a_refused_lost_branch_narrows_nothing() {
    let (owner, bob, carol, at_fork, mut old, mut new) = split(true);
    old.by(&owner, kick(&carol));
    let mut lost = after_fork(&old, &at_fork);
    // The kick again does not follow on from itself.
    lost.push(lost[0].clone());
    let head = new.state.head_sequence;
    assert!(
        new.try_by(&bob, PbChange::LostBranch(pb::LostBranch { entries: lost }))
            .is_err()
    );
    assert_eq!(new.state.head_sequence, head);
    assert!(new.state.is_member(&carol.id()));
    assert!(new.state.carried.is_none());
}

fn proven_invite(code: &[u8]) -> PbChange {
    PbChange::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        code_key: invite_code_key(code).public().to_vec(),
        ..Default::default()
    })
}

fn proven_join(log: &Log, person: &Person, code: &[u8]) -> PbChange {
    PbChange::Join(pb::Join {
        code_proof: invite_proof(
            code,
            &log.state.root_hash,
            &person.id(),
            &log.state.head_hash,
        ),
        code_hash: invite_code_hash(code).to_vec(),
        identity_document: Some(person.document()),
        ..Default::default()
    })
}

#[test]
fn a_join_proves_an_invites_code_and_no_reader_of_the_log_can_join_with_it() {
    let owner = Person::new();
    let (alice, mallory) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    let code = new_invite_code();
    assert!(is_proven_code(&code));
    log.by(&owner, proven_invite(&code));
    let alices = proven_join(&log, &alice, &code);
    log.by(&alice, alices.clone());
    assert!(log.state.is_member(&alice.id()));

    // Alice's proof, read from the log, is hers, at her place.
    let PbChange::Join(mut copied) = alices else {
        unreachable!()
    };
    copied.identity_document = Some(mallory.document());
    assert_eq!(
        log.clone()
            .try_by(&mallory, PbChange::Join(copied))
            .unwrap_err(),
        EntryError::Invalid("the invite proof doesn't verify")
    );
    // A proof made with another code.
    let mut guessed = proven_join(&log, &mallory, &new_invite_code());
    if let PbChange::Join(j) = &mut guessed {
        j.code_hash = invite_code_hash(&code).to_vec();
    }
    assert_eq!(
        log.clone().try_by(&mallory, guessed).unwrap_err(),
        EntryError::Invalid("the invite proof doesn't verify")
    );
    // Shown rather than proven, the code is refused.
    assert_eq!(
        log.clone()
            .try_by(&mallory, join(&mallory, &code))
            .unwrap_err(),
        EntryError::Invalid("this invite's code is proven, never shown")
    );
    // An invite without a code key is still joined by showing its code.
    log.by(&owner, invite(b"older", 0, 0));
    assert_eq!(
        log.clone()
            .try_by(&mallory, proven_join(&log, &mallory, b"older"))
            .unwrap_err(),
        EntryError::Invalid("this invite has no code key to prove")
    );
    log.by(&mallory, join(&mallory, b"older"));
}

#[test]
fn a_proof_made_for_one_joiner_admits_no_one_else_at_the_same_place() {
    let owner = Person::new();
    let (alice, mallory) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    let code = new_invite_code();
    log.by(&owner, proven_invite(&code));
    // Whoever orders Alice's Join sees her proof before it lands.
    let PbChange::Join(mut taken) = proven_join(&log, &alice, &code) else {
        unreachable!()
    };
    taken.identity_document = Some(mallory.document());
    assert_eq!(
        log.clone()
            .try_by(&mallory, PbChange::Join(taken))
            .unwrap_err(),
        EntryError::Invalid("the invite proof doesn't verify")
    );
    log.by(&alice, proven_join(&log, &alice, &code));
}

fn set_level(level: pb::VerificationLevel) -> PbChange {
    PbChange::SetCommunity(pb::SetCommunity {
        verification_level: Some(level as i32),
        ..Default::default()
    })
}

fn approve(member: &Person, until: u64) -> PbChange {
    PbChange::Timeout(pb::Timeout {
        member: member.id().to_vec(),
        until,
        approve: true,
        ..Default::default()
    })
}

#[test]
fn approval_level_holds_back_only_members_who_join_after_it_until_approved() {
    let (owner, alice, bea) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    let room = log.by(&owner, channel("room", 0)).sequence;
    log.admit(&owner, &alice);
    log.by(&owner, set_level(pb::VerificationLevel::Approval));
    log.admit(&owner, &bea);
    let now = log.time;
    let send = |log: &Log, who: &Person| {
        log.state
            .channel_permissions(&who.id(), room, now)
            .contains(Permissions::SEND_MESSAGES)
    };
    assert!(
        send(&log, &alice),
        "a member before the level stays able to send"
    );
    assert!(!send(&log, &bea));
    assert!(
        log.state
            .channel_permissions(&bea.id(), room, now)
            .contains(VIEW | Permissions::CONNECT),
        "a member held back still reads and listens"
    );
    log.by(&owner, approve(&bea, 1));
    assert!(send(&log, &bea));
    // Lowering and raising the level again approves whoever is a member.
    let cy = Person::new();
    log.admit(&owner, &cy);
    log.by(&owner, set_level(pb::VerificationLevel::None));
    log.by(&owner, set_level(pb::VerificationLevel::Approval));
    assert!(send(&log, &cy));
}

#[test]
fn wait_level_counts_ten_minutes_from_the_join_and_roles_exempt() {
    let (owner, alice) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    let room = log.by(&owner, channel("room", 0)).sequence;
    log.by(&owner, set_level(pb::VerificationLevel::Wait));
    log.admit(&owner, &alice);
    let joined = log.state.members[&alice.id()].joined_at;
    let send = |log: &Log, at: u64| {
        log.state
            .channel_permissions(&alice.id(), room, at)
            .contains(Permissions::SEND_MESSAGES)
    };
    assert!(!send(&log, joined + VERIFICATION_WAIT_SECONDS - 1));
    assert!(send(&log, joined + VERIFICATION_WAIT_SECONDS));
    let helper = log.by(&owner, role("helper", Permissions::NONE)).sequence;
    log.by(&owner, set_roles(&alice, &[helper]));
    assert!(send(&log, joined));
}

#[test]
fn slow_mode_holds_a_member_for_what_it_is_set_to_at_most_and_nobody_who_manages_the_channel() {
    let (owner, alice) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    let room = log.by(&owner, channel("room", 0)).sequence;
    log.by(
        &owner,
        PbChange::EditChannel(pb::EditChannel {
            channel: room,
            slowmode_seconds: Some(60),
            ..Default::default()
        }),
    );
    log.admit(&owner, &alice);
    let wait = |log: &Log, last| log.state.slowmode_wait(&alice.id(), room, last, 1_000_000);
    assert_eq!(wait(&log, 1_000_000 - 20), 40);
    assert_eq!(wait(&log, 1_000_000), 60);
    // Stored a second, a day or a month from now, by a clock that was wrong
    // then: it holds nobody back.
    for later in [1, 86_400, 30 * 86_400] {
        assert_eq!(wait(&log, 1_000_000 + later), 0);
    }
    let manages = role("managers", Permissions::MANAGE_CHANNELS);
    let manages = log.by(&owner, manages).sequence;
    log.by(&owner, set_roles(&alice, &[manages]));
    assert!(log.state.slowmode_exempt(&alice.id(), room, 1_000_000));
    assert_eq!(wait(&log, 1_000_000), 0);
}

#[test]
fn moderation_fields_past_their_limits_are_refused_when_made_and_skipped_on_replay() {
    // A server that predates these fields stores entries breaking their
    // limits; replay must take each such entry and skip the field.
    let (owner, alice) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    let room = log.by(&owner, channel("room", 0)).sequence;
    log.by(&owner, set_level(pb::VerificationLevel::Approval));
    log.admit(&owner, &alice);
    let rule = pb::AutomodRule {
        name: "r".into(),
        trigger: Some(pb::automod_rule::Trigger::Keywords(pb::Keywords {
            terms: vec!["spam".into()],
            allow: vec![],
        })),
        ..Default::default()
    };
    let good = PbChange::SetCommunity(pb::SetCommunity {
        automod: Some(pb::AutomodRules {
            rules: vec![rule.clone()],
        }),
        ..Default::default()
    });
    log.by(&owner, good);
    // Each change, and whether it is refused when made.
    let breaking = [
        (
            true,
            PbChange::SetCommunity(pb::SetCommunity {
                automod: Some(pb::AutomodRules {
                    rules: vec![rule.clone(); 11],
                }),
                ..Default::default()
            }),
        ),
        (
            true,
            PbChange::SetCommunity(pb::SetCommunity {
                verification_level: Some(7),
                ..Default::default()
            }),
        ),
        (
            true,
            PbChange::EditChannel(pb::EditChannel {
                channel: room,
                slowmode_seconds: Some(MAX_SLOWMODE_SECONDS + 1),
                ..Default::default()
            }),
        ),
        // Alice is timed out: an approval doesn't hold, so this reads as
        // a timeout that ended at 1.
        (
            false,
            PbChange::Timeout(pb::Timeout {
                member: alice.id().to_vec(),
                until: log.time + 1000,
                ..Default::default()
            }),
        ),
        (true, approve(&alice, 1)),
    ];
    for (refused, change) in breaking {
        let signed = log.next(&owner.key, change);
        let checked = log.state.check_new(&signed);
        assert_eq!(checked.is_err(), refused, "{checked:?}");
        log.state.apply(&signed).unwrap();
        log.entries.push(signed);
    }
    let replayed = Community::replay(&log.entries).unwrap();
    assert_eq!(replayed.head_hash, log.state.head_hash);
    assert_eq!(replayed.automod, vec![rule]);
    assert_eq!(replayed.verification, Verification::Approval);
    assert_eq!(replayed.channels[&room].slowmode_seconds, 0);
    let alice_now = &replayed.members[&alice.id()];
    assert!(!alice_now.approved);
    assert_eq!(alice_now.timeout_until, 1);
}

#[test]
fn an_approval_must_carry_the_past_time_it_is_read_by() {
    let (owner, alice) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.by(&owner, set_level(pb::VerificationLevel::Approval));
    log.admit(&owner, &alice);
    let signed = log.next(&owner.key, approve(&alice, 2));
    assert!(log.state.check_new(&signed).is_err());
    let signed = log.next(&owner.key, approve(&alice, 1));
    assert_eq!(log.state.check_new(&signed), Ok(()));
    log.state.apply(&signed).unwrap();
    let again = log.next(&owner.key, approve(&alice, 2));
    assert!(log.state.check_new(&again).is_err(), "already approved");
}

#[test]
fn a_conversation_takes_no_verification_level() {
    let owner = Person::new();
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Group);
    let signed = log.next(&owner.key, set_level(pb::VerificationLevel::Wait));
    assert!(log.state.check_new(&signed).is_err());
    log.state.apply(&signed).unwrap();
    assert_eq!(log.state.verification, Verification::None);
}

/// All of a group's members may hold Manage Server, to name it. What else
/// that right sets in a community is refused in a conversation where an
/// entry is made, and still replays from a log that holds it.
#[test]
fn a_conversation_takes_a_name_and_no_other_setting() {
    let rule = pb::AutomodRule {
        name: "r".into(),
        trigger: Some(pb::automod_rule::Trigger::Keywords(pb::Keywords {
            terms: vec!["spam".into()],
            allow: vec![],
        })),
        ..Default::default()
    };
    let settings = [
        pb::SetCommunity {
            retention_days: Some(1),
            ..Default::default()
        },
        pb::SetCommunity {
            join_policy: Some(pb::JoinPolicy::Open as i32),
            ..Default::default()
        },
        pb::SetCommunity {
            icon: Some(vec![1; 32]),
            ..Default::default()
        },
        pb::SetCommunity {
            automod: Some(pb::AutomodRules { rules: vec![rule] }),
            ..Default::default()
        },
        // One beside a name too.
        pb::SetCommunity {
            name: Some("Hike".into()),
            retention_days: Some(1),
            ..Default::default()
        },
    ];
    for kind in [pb::SpaceKind::Group, pb::SpaceKind::Direct] {
        let owner = Person::new();
        let mut log = Log::found_kind(&owner, kind);
        for names in [
            pb::SetCommunity {
                name: Some("Hike".into()),
                ..Default::default()
            },
            pb::SetCommunity {
                name: Some("…".into()),
                sealed_name: Some(vec![1; 40]),
                ..Default::default()
            },
            pb::SetCommunity {
                names_key_id: Some(vec![1; 16]),
                ..Default::default()
            },
        ] {
            let signed = log.next(&owner.key, PbChange::SetCommunity(names));
            assert_eq!(log.state.check_new(&signed), Ok(()));
        }
        for setting in &settings {
            let signed = log.next(&owner.key, PbChange::SetCommunity(setting.clone()));
            assert!(log.state.check_new(&signed).is_err(), "{setting:?}");
            log.state.apply(&signed).unwrap();
            log.entries.push(signed);
        }
        let replayed = Community::replay(&log.entries).unwrap();
        assert_eq!(replayed.head_hash, log.state.head_hash);
        assert_eq!(replayed.retention_days, 1);
    }
    // A community's settings are taken as before.
    let owner = Person::new();
    let mut log = Log::found(&owner);
    for setting in settings {
        let signed = log.next(&owner.key, PbChange::SetCommunity(setting));
        assert_eq!(log.state.check_new(&signed), Ok(()));
    }
}

// -- Bots -------------------------------------------------------------------

const SEND: Permissions = Permissions::SEND_MESSAGES;

/// A bot's keys and the card it signs for them.
struct BotKeys {
    person: Person,
    command: [u8; 32],
}

impl BotKeys {
    fn new() -> Self {
        Self {
            person: Person::new(),
            command: [7; 32],
        }
    }

    fn card(&self) -> Signed {
        sign_card(
            &self.person.key,
            self.person.document(),
            "Weather",
            self.command,
            &[("weather".into(), "Today's forecast".into())],
        )
    }
}

fn grant(channel: Id, permissions: Permissions) -> pb::ChannelGrant {
    pb::ChannelGrant {
        channel,
        permissions: permissions.0,
    }
}

fn add_bot(bot: &BotKeys, grants: Vec<pb::ChannelGrant>) -> PbChange {
    PbChange::AddBot(pb::AddBot {
        card: Some(bot.card()),
        grants,
    })
}

fn remove_bot(bot: &BotKeys) -> PbChange {
    PbChange::RemoveBot(pb::RemoveBot {
        bot: bot.person.id().to_vec(),
    })
}

/// A community with two channels no overwrite touches, which @everyone
/// may view, and a bot granted only the first.
fn with_bot() -> (Person, BotKeys, Log, Id, Id) {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    let ops = log.by(&owner, channel("ops", 0)).sequence;
    let general = log.by(&owner, channel("general", 0)).sequence;
    let bot = BotKeys::new();
    log.by(&owner, add_bot(&bot, vec![grant(ops, VIEW.union(SEND))]));
    (owner, bot, log, ops, general)
}

fn devices(key: &PublicKey) -> Option<Vec<PublicKey>> {
    Some(vec![*key])
}

#[test]
fn a_bot_reads_only_the_channels_granted_by_replay_and_by_each_entry() {
    let (_owner, bot, log, ops, general) = with_bot();
    let bot = bot.person.id();
    // Whole recompute: the state the log replays to.
    let replayed = Community::replay(&log.entries).unwrap();
    for (channel, reads) in [(ops, true), (general, false)] {
        let readers = crate::encryption::Readers::of_channel(&replayed, channel, &devices);
        assert_eq!(
            readers.devices.contains_key(&bot),
            reads,
            "channel {channel}"
        );
    }
    // Entry by entry, as servers and apps follow a log: the AddBot is one
    // member's change.
    let mut tracker = crate::encryption::ReaderTracker::with_history();
    let (mut state, applied) = Community::found(&log.entries[0]).unwrap();
    tracker.observe(&state, &applied.effect, &devices);
    for entry in &log.entries[1..] {
        let applied = state.apply(entry).unwrap();
        tracker.observe(&state, &applied.effect, &devices);
    }
    for (channel, reads) in [(ops, true), (general, false)] {
        let readers = tracker.readers_at(channel, state.head_sequence).unwrap();
        assert_eq!(
            readers.devices.contains_key(&bot),
            reads,
            "channel {channel}"
        );
    }
}

#[test]
fn an_edited_grant_moves_the_bot_between_channels_entry_by_entry() {
    let (owner, bot, mut log, ops, general) = with_bot();
    let mut tracker = crate::encryption::ReaderTracker::with_history();
    let mut state = Community::replay(&log.entries).unwrap();
    tracker.observe(&state, &Effect::AccessChanged, &devices);
    let id = bot.person.id();
    // A whole recompute, as when a device starts following a log.
    let reads_now = |tracker: &crate::encryption::ReaderTracker, state: &Community, c| {
        tracker
            .readers_at(c, state.head_sequence)
            .unwrap()
            .devices
            .contains_key(&id)
    };
    assert!(reads_now(&tracker, &state, ops));
    assert!(!reads_now(&tracker, &state, general));
    let entry = log.next(
        &owner.key,
        PbChange::EditBot(pb::EditBot {
            bot: bot.person.id().to_vec(),
            grants: vec![grant(general, VIEW)],
            card: None,
        }),
    );
    let applied = state.apply(&entry).unwrap();
    tracker.observe(&state, &applied.effect, &devices);
    assert!(!reads_now(&tracker, &state, ops));
    assert!(reads_now(&tracker, &state, general));
}

#[test]
fn a_bot_holds_its_grant_whatever_roles_and_overwrites_say() {
    let (owner, bot, mut log, ops, general) = with_bot();
    let id = bot.person.id();
    let later = log.by(&owner, channel("later", 0)).sequence;
    assert_eq!(log.state.channel_permissions(&id, ops, 0), VIEW.union(SEND));
    assert_eq!(
        log.state.channel_permissions(&id, general, 0),
        Permissions::NONE
    );
    assert_eq!(
        log.state.channel_permissions(&id, later, 0),
        Permissions::NONE
    );
    assert_eq!(log.state.base_permissions(&id), Permissions::NONE);
    // An @everyone deny on ops narrows people, not the bot.
    log.by(
        &owner,
        overwrite(
            pb::set_overwrite::Target::Channel(ops),
            Subject::Role(EVERYONE),
            Permissions::NONE,
            SEND,
        ),
    );
    assert_eq!(log.state.channel_permissions(&id, ops, 0), VIEW.union(SEND));
    // A channel every person views hides from the bot all the same, and
    // still hides nothing from people.
    assert!(log.state.hides_from_a_bot(general));
    assert!(!log.state.hides_from_a_bot(ops));
    assert!(log.state.everyone_may_view(general));
    // A removal hidden there leaks nothing to the bot, so people's
    // sending doesn't pause for it.
    assert!(!crate::gossip::sending_paused(
        &log.state,
        general,
        crate::gossip::Trust::Paused
    ));
    // Roles and member overwrites can't be set on a bot.
    assert!(log.try_by(&owner, set_roles(&bot.person, &[])).is_err());
    assert_eq!(
        log.try_by(
            &owner,
            overwrite(
                pb::set_overwrite::Target::Channel(general),
                Subject::Member(id),
                VIEW,
                Permissions::NONE,
            ),
        )
        .unwrap_err(),
        EntryError::Invalid("a bot's grants are set with EditBot")
    );
}

#[test]
fn adding_a_bot_needs_manage_server_and_each_right_granted() {
    let owner = Person::new();
    let admin = Person::new();
    let mut log = Log::found(&owner);
    let ops = log.by(&owner, channel("ops", 0)).sequence;
    let managers = log
        .by(
            &owner,
            role(
                "managers",
                Permissions::MANAGE_SERVER.union(Permissions::MANAGE_ROLES),
            ),
        )
        .sequence;
    log.admit(&owner, &admin);
    let bot = BotKeys::new();
    // Without Manage Server.
    assert_eq!(
        log.try_by(&admin, add_bot(&bot, vec![grant(ops, VIEW)]))
            .unwrap_err(),
        EntryError::NotPermitted
    );
    log.by(&owner, set_roles(&admin, &[managers]));
    // Denied Send in ops, so cannot grant it there.
    log.by(
        &owner,
        overwrite(
            pb::set_overwrite::Target::Channel(ops),
            Subject::Member(admin.id()),
            Permissions::NONE,
            SEND,
        ),
    );
    assert_eq!(
        log.try_by(&admin, add_bot(&bot, vec![grant(ops, VIEW.union(SEND))]))
            .unwrap_err(),
        EntryError::NotPermitted
    );
    // Rights outside what bots hold, even ones the owner has.
    assert!(matches!(
        log.try_by(
            &owner,
            add_bot(
                &bot,
                vec![grant(ops, VIEW.union(Permissions::MANAGE_MESSAGES))]
            )
        ),
        Err(EntryError::Invalid(_))
    ));
    log.by(&admin, add_bot(&bot, vec![grant(ops, VIEW)]));
    assert!(log.state.is_bot(&bot.person.id()));
}

#[test]
fn a_card_not_signed_by_its_bot_is_refused() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    let ops = log.by(&owner, channel("ops", 0)).sequence;
    let bot = BotKeys::new();
    let forger = Person::new();
    let forged = sign_card(&forger.key, bot.person.document(), "Weather", [7; 32], &[]);
    assert_eq!(
        log.try_by(
            &owner,
            PbChange::AddBot(pb::AddBot {
                card: Some(forged),
                grants: vec![grant(ops, VIEW)],
            }),
        )
        .unwrap_err(),
        EntryError::BadSignature
    );
}

#[test]
fn a_bot_signs_only_its_own_leaving_and_document() {
    let (owner, bot, mut log, ops, _) = with_bot();
    assert_eq!(
        log.try_by(&bot.person, invite(b"code", 0, 0)).unwrap_err(),
        EntryError::NotPermitted
    );
    assert_eq!(
        log.try_by(&bot.person, channel("mine", 0)).unwrap_err(),
        EntryError::NotPermitted
    );
    // Any person may carry another member's newer document; a bot may not.
    let owner_newer = owner.document_by(&owner.key, 2);
    assert_eq!(
        log.try_by(
            &bot.person,
            PbChange::UpdateIdentity(pb::UpdateIdentity {
                document: Some(owner_newer),
            }),
        )
        .unwrap_err(),
        EntryError::NotPermitted
    );
    let newer = bot.person.document_by(&bot.person.key, 2);
    log.by(
        &bot.person,
        PbChange::UpdateIdentity(pb::UpdateIdentity {
            document: Some(newer),
        }),
    );
    assert!(
        log.state
            .bot(&bot.person.id())
            .unwrap()
            .grants
            .contains_key(&ops)
    );
    log.by(&bot.person, PbChange::Leave(pb::Leave {}));
    assert!(!log.state.is_member(&bot.person.id()));
}

#[test]
fn a_removed_bot_cannot_join_as_a_person_until_added_again() {
    for removal in ["remove", "kick"] {
        let (owner, bot, mut log, ops, _) = with_bot();
        let change = if removal == "remove" {
            remove_bot(&bot)
        } else {
            kick(&bot.person)
        };
        let applied = log.by(&owner, change);
        assert!(
            matches!(applied.effect, Effect::MemberRemoved { .. }),
            "{removal}"
        );
        assert!(!log.state.is_member(&bot.person.id()));
        let code = b"open door".to_vec();
        log.by(&owner, invite(&code, 0, 0));
        assert!(
            log.try_by(&bot.person, join(&bot.person, &code)).is_err(),
            "{removal}"
        );
        log.by(&owner, add_bot(&bot, vec![grant(ops, VIEW)]));
        assert!(log.state.is_bot(&bot.person.id()), "{removal}");
    }
}

#[test]
fn conversations_take_no_bots() {
    let owner = Person::new();
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Group);
    let ops = log.by(&owner, channel("ops", 0)).sequence;
    assert!(matches!(
        log.try_by(&owner, add_bot(&BotKeys::new(), vec![grant(ops, VIEW)])),
        Err(EntryError::Invalid(_))
    ));
}

#[test]
fn no_verification_level_holds_back_a_bot_an_admin_added() {
    for level in [pb::VerificationLevel::Wait, pb::VerificationLevel::Approval] {
        let owner = Person::new();
        let mut log = Log::found(&owner);
        log.by(&owner, set_level(level));
        let ops = log.by(&owner, channel("ops", 0)).sequence;
        let bot = BotKeys::new();
        log.by(&owner, add_bot(&bot, vec![grant(ops, VIEW.union(SEND))]));
        let id = bot.person.id();
        let joined_at = log.state.members[&id].joined_at;
        assert!(!log.state.is_unverified(&id, joined_at), "{level:?}");
        assert!(
            log.state
                .channel_permissions(&id, ops, joined_at)
                .contains(SEND),
            "{level:?}"
        );
        assert_eq!(log.state.wait_counts_from(&id), None, "{level:?}");
    }
}

// -- Webhooks ---------------------------------------------------------------

fn create_webhook(channel: Id, relay_bot: Option<&BotKeys>) -> PbChange {
    PbChange::CreateWebhook(pb::CreateWebhook {
        channel,
        name: "CI".into(),
        token_hash: [1; 32].to_vec(),
        relay_bot: relay_bot
            .map(|b| b.person.id().to_vec())
            .unwrap_or_default(),
    })
}

#[test]
fn a_webhooks_named_bot_relays_it_while_it_may_send_and_people_otherwise() {
    let (owner, bot, mut log, ops, general) = with_bot();
    let alice = Person::new();
    log.admit(&owner, &alice);
    // A bot that may not send in #general can't be its relayer.
    assert!(matches!(
        log.try_by(&owner, create_webhook(general, Some(&bot))),
        Err(EntryError::Invalid(_))
    ));
    let by_bot = log.by(&owner, create_webhook(ops, Some(&bot))).sequence;
    let by_people = log.by(&owner, create_webhook(ops, None)).sequence;
    let bot_id = bot.person.id();
    assert_eq!(log.state.relayers(by_bot, 0), [bot_id].into());
    // Only its relayer's text, in its own channel, shows as the webhook's.
    assert!(log.state.relayed(ops, &bot_id, by_bot, 0));
    assert!(!log.state.relayed(ops, &alice.id(), by_bot, 0));
    assert!(!log.state.relayed(general, &bot_id, by_bot, 0));
    // People relay a webhook naming no bot, and a bot never does.
    assert_eq!(
        log.state.relayers(by_people, 0),
        [owner.id(), alice.id()].into()
    );
    // Once the bot may not send there, people relay its webhook.
    log.by(
        &owner,
        PbChange::EditBot(pb::EditBot {
            bot: bot_id.to_vec(),
            grants: vec![grant(ops, VIEW)],
            card: None,
        }),
    );
    assert_eq!(
        log.state.relayers(by_bot, 0),
        [owner.id(), alice.id()].into()
    );
    // Deleting the channel ends its webhooks.
    log.by(
        &owner,
        PbChange::DeleteChannel(pb::DeleteChannel { channel: ops }),
    );
    assert!(log.state.webhooks.is_empty());
}

#[test]
fn a_webhook_needs_manage_channels_and_send_in_its_channel() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    let ops = log.by(&owner, channel("ops", 0)).sequence;
    let managers = log
        .by(&owner, role("managers", Permissions::MANAGE_CHANNELS))
        .sequence;
    log.admit(&owner, &alice);
    assert_eq!(
        log.try_by(&alice, create_webhook(ops, None)).unwrap_err(),
        EntryError::NotPermitted
    );
    log.by(&owner, set_roles(&alice, &[managers]));
    log.by(
        &owner,
        overwrite(
            pb::set_overwrite::Target::Channel(ops),
            Subject::Member(alice.id()),
            Permissions::NONE,
            SEND,
        ),
    );
    assert_eq!(
        log.try_by(&alice, create_webhook(ops, None)).unwrap_err(),
        EntryError::NotPermitted
    );
    let hook = log.by(&owner, create_webhook(ops, None)).sequence;
    // Alice may still delete it: deleting needs Manage Channels alone.
    log.by(
        &alice,
        PbChange::DeleteWebhook(pb::DeleteWebhook { webhook: hook }),
    );
    assert!(log.state.webhooks.is_empty());
}

// -- Sealed names ---------------------------------------------------------------

#[test]
fn sealed_names_replay_beside_placeholders_and_show_only_under_the_named_key() {
    let owner = Person::new();
    let bob = Person::new();
    let (key, id) = names::new_key(&owner.key);
    let mut found = PbChange::Found(pb::Found {
        name: "Friends".into(),
        owner_document: Some(owner.document()),
        names_key_id: id.to_vec(),
        ..Default::default()
    });
    names::seal_change(&mut found, &key, false);
    let first = sign_entry(&owner.key, 0, None, 1000, found);
    let (state, _) = Community::found(&first).unwrap();
    let mut log = Log {
        entries: vec![first],
        state,
        time: 1000,
    };
    log.admit(&owner, &bob);
    let sealed = |log: &mut Log, mut change: PbChange| {
        names::seal_change(&mut change, &key, false);
        log.by(&owner, change);
    };
    sealed(
        &mut log,
        PbChange::CreateChannel(pb::CreateChannel {
            name: "plans".into(),
            topic: "the trip".into(),
            ..Default::default()
        }),
    );
    let channel = log.state.head_sequence;
    sealed(
        &mut log,
        PbChange::SetNickname(pb::SetNickname {
            member: bob.id().to_vec(),
            nickname: "B".into(),
            ..Default::default()
        }),
    );
    // As in replays from before sealed names, the plain value alone decides
    // whether a nickname changes: the same placeholder sealed again is
    // refused (writers use the other placeholder).
    let mut again = PbChange::SetNickname(pb::SetNickname {
        member: bob.id().to_vec(),
        nickname: "C".into(),
        ..Default::default()
    });
    names::seal_change(&mut again, &key, false);
    assert!(matches!(
        log.try_by(&owner, again),
        Err(EntryError::Invalid("the nickname changes nothing"))
    ));
    // A plain rename by an app without the key drops the sealed name.
    log.by(
        &owner,
        PbChange::CreateRole(pb::CreateRole {
            name: "Mods".into(),
            ..Default::default()
        }),
    );

    let c = &log.state;
    assert_eq!(c.names_key_id, Some(id));
    assert_eq!(
        (c.name.as_str(), c.channels[&channel].name.as_str()),
        (PLACEHOLDER, PLACEHOLDER)
    );
    let shown = names::shown(c, &names::NamesKeys::of(c, [key]));
    assert_eq!(shown.name, "Friends");
    assert_eq!(shown.channels[&channel].name, "plans");
    assert_eq!(shown.channels[&channel].topic, "the trip");
    assert_eq!(shown.members[&bob.id()].nickname, "B");
    assert!(shown.roles.values().any(|r| r.name == "Mods"));
    // Another key, or none: placeholders, plain names still shown.
    for other in [None, Some(names::new_key(&owner.key).0)] {
        let shown = names::shown(c, &names::NamesKeys::of(c, other));
        assert_eq!(shown.channels[&channel].name, PLACEHOLDER);
        assert!(shown.roles.values().any(|r| r.name == "Mods"));
    }
}

#[test]
fn the_first_names_key_is_named_once() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    assert_eq!(log.state.names_key_id, None);
    let (first, second) = (names::new_key(&owner.key).1, names::new_key(&owner.key).1);
    log.by(&owner, names::naming(&first));
    log.by(&owner, names::naming(&second));
    assert_eq!(log.state.names_key_id, Some(first));
    assert_eq!(log.state.names_key_newest, Some(first));
}

/// A log whose names are sealed, as an app writes it: the keys each person
/// holds, and a new key with the first name after one is due.
struct Named {
    log: Log,
    key: NamesKey,
}

impl Named {
    fn found(owner: &Person) -> Self {
        Self::on(Log::found(owner), owner)
    }

    fn on(mut log: Log, owner: &Person) -> Self {
        let (key, id) = names::new_key(&owner.key);
        log.by(owner, names::naming(&id));
        Named { log, key }
    }

    fn keys(&self, given: NamesKey) -> NamesKeys {
        NamesKeys::of(&self.log.state, [given])
    }

    /// `change` as `author`'s app signs it, under a new key where one is due
    /// or `renew` asks for it.
    fn signed(&mut self, author: &Person, mut change: PbChange, renew: bool) -> Signed {
        let mut step = None;
        if renew || self.log.state.names_key_due {
            let held = self.keys(self.key);
            let (key, next) = names::next_step(&author.key, &self.log.state, &held);
            (self.key, step) = (key, Some(next));
        }
        names::seal_change(&mut change, &self.key, false);
        let entry = self.log.next(&author.key, change);
        match step {
            Some(step) => with_step(author, &entry, step),
            None => entry,
        }
    }

    /// Takes `entry` as a server takes a new one.
    fn take(&mut self, entry: Signed) {
        self.log.state.check_new(&entry).unwrap();
        check_lengths(&open_entry(&entry).unwrap().0, entry.body.len()).unwrap();
        self.log.state.apply(&entry).unwrap();
        self.log.entries.push(entry);
    }

    fn write(&mut self, author: &Person, change: PbChange) {
        let entry = self.signed(author, change, false);
        self.take(entry);
    }

    /// The channel names, as whoever was given `key` reads them.
    fn read(&self, key: NamesKey) -> Vec<String> {
        let shown = names::shown(&self.log.state, &self.keys(key));
        shown.channels.into_values().map(|c| c.name).collect()
    }
}

#[test]
fn a_name_written_after_someone_went_opens_with_no_key_they_held() {
    let (owner, bob) = (Person::new(), Person::new());
    let removed = sign_document(
        &bob.key,
        &DocumentContent {
            recovery: bob.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: vec![],
            revoked: vec![SigningKey::generate().public()],
            version: 2,
        },
    );
    let new_key = SigningKey::generate();
    let statement = sign_rotation(&bob.recovery, bob.id(), new_key.public(), 1000);
    let revoke = PbChange::RevokeInvite(pb::RevokeInvite {
        code_hash: invite_code_hash(b"link").to_vec(),
    });
    let update = PbChange::UpdateIdentity(pb::UpdateIdentity {
        document: Some(removed),
    });
    let gone = [
        ("kicked", &owner.key, kick(&bob)),
        ("banned", &owner.key, ban(&bob)),
        ("left", &bob.key, PbChange::Leave(pb::Leave {})),
        ("device removed", &bob.key, update),
        (
            "keys changed",
            &new_key,
            rotate(statement, bob.document_by(&new_key, 1)),
        ),
        ("link revoked", &owner.key, revoke),
        ("banned from outside", &owner.key, ban(&Person::new())),
    ];
    for (how, author, change) in gone {
        let mut n = Named::found(&owner);
        n.log.admit(&owner, &bob);
        n.log.by(&owner, invite(b"link", 0, 0));
        n.write(&owner, channel("before", 0));
        let theirs = n.key;
        n.log.try_key(author, change).unwrap();
        n.write(&owner, channel("after", 0));
        assert_eq!(n.read(theirs), ["before", PLACEHOLDER], "{how}");
        assert_eq!(n.read(n.key), ["before", "after"], "{how}");
        // One new key serves every name until the next one goes.
        let newest = n.key;
        n.write(&owner, channel("later", 0));
        assert_eq!(n.key, newest, "{how}");
    }
}

#[test]
fn whoever_is_banned_cannot_read_why() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut n = Named::found(&owner);
    n.log.admit(&owner, &bob);
    let theirs = n.key;
    let entry = n.signed(&owner, ban_for(&bob, "spam"), true);
    n.take(entry);
    let reason = |key| names::shown(&n.log.state, &n.keys(key)).bans[&bob.id()].clone();
    assert_eq!(
        (reason(theirs).as_str(), reason(n.key).as_str()),
        (PLACEHOLDER, "spam")
    );
    // They never held the key it named: the next name needs no other.
    assert!(!n.log.state.names_key_due);
}

fn ban_for(member: &Person, reason: &str) -> PbChange {
    PbChange::Ban(pb::Ban {
        member: member.id().to_vec(),
        reason: reason.into(),
        ..Default::default()
    })
}

#[test]
fn the_newest_key_opens_every_name_before_it() {
    let owner = Person::new();
    let mut n = Named::found(&owner);
    let mut given = Vec::new();
    for name in ["one", "two", "three", "four"] {
        let entry = n.signed(&owner, channel(name, 0), true);
        n.take(entry);
        given.push(n.key);
    }
    assert_eq!(n.read(n.key), ["one", "two", "three", "four"]);
    assert_eq!(n.read(given[1]), ["one", "two", PLACEHOLDER, PLACEHOLDER]);
    // Whoever was given each on its own keeps but the newest.
    let keys = NamesKeys::of(&n.log.state, given);
    assert_eq!(keys.roots(), [n.key]);
    assert_eq!(keys.newest(&n.log.state), Some(n.key));

    // A step whose older key doesn't open parts the names before it from
    // those after; the next writer who holds both keys joins them again.
    let (alone, mut step) = names::next_step(&owner.key, &n.log.state, &NamesKeys::default());
    step.older.push(pb::OlderKey {
        key_id: n.log.state.names_key_newest.unwrap().to_vec(),
        sealed: vec![7; 112],
    });
    let entry = n.log.next(&owner.key, channel("five", 0));
    n.take(with_step(&owner, &entry, step));
    let mut keys = NamesKeys::of(&n.log.state, [alone]);
    assert_eq!(keys.roots(), [alone]);
    assert!(keys.learn(&n.log.state, n.key));
    assert_eq!(keys.roots(), [alone, n.key]);
    assert_eq!(keys.newest(&n.log.state), Some(alone));
    let (joined, step) = names::next_step(&owner.key, &n.log.state, &keys);
    let entry = n.log.next(&owner.key, channel("six", 0));
    n.take(with_step(&owner, &entry, step));
    let all = ["one", "two", "three", "four", "five", "six"];
    assert_eq!(n.read(joined), all);
    assert!(NamesKeys::of(&n.log.state, [joined]).holds(&alone));
}

/// `entry`, by `author`, signed again with `step` in it.
fn with_step(author: &Person, entry: &Signed, step: pb::NamesKeyStep) -> Signed {
    let mut entry = open_entry(entry).unwrap().0;
    entry.names_key = Some(step);
    let body = entry.encode_to_vec();
    author.key.sign(Purpose::CommunityEntry, body)
}

#[test]
fn a_names_key_that_breaks_its_rules_is_refused_when_made_and_passed_over_in_replay() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut n = Named::found(&owner);
    n.log.admit(&owner, &bob);
    let good = names::next_step(&owner.key, &n.log.state, &n.keys(n.key)).1;
    let leave = PbChange::Leave(pb::Leave {});
    let named = |key_id: Vec<u8>| pb::NamesKeyStep {
        key_id,
        ..good.clone()
    };
    let mut many = good.clone();
    many.older = vec![good.older[0].clone(); names::MAX_OLDER + 1];
    let mut short = good.clone();
    short.older[0].key_id.pop();
    let first = n.log.state.names_key_id.unwrap();
    let again = names::key_id([9; 8], &n.key);
    let cases = [
        ("a short id", &owner, channel("a", 0), named(vec![1; 15])),
        ("no id", &owner, channel("a", 0), named(vec![])),
        ("too many older keys", &owner, channel("a", 0), many),
        ("a short older id", &owner, channel("a", 0), short),
        (
            "the key there is",
            &owner,
            channel("a", 0),
            named(first.into()),
        ),
        (
            "it by a new id",
            &owner,
            channel("a", 0),
            named(again.into()),
        ),
        ("someone leaving", &bob, leave, good.clone()),
    ];
    for (what, author, change, step) in cases {
        let plain = n.log.clone().next(&author.key, change);
        let stepped = with_step(author, &plain, step);
        n.log.state.check_new(&plain).unwrap();
        assert!(n.log.state.check_new(&stepped).is_err(), "{what}");
        let replayed = |entry: &Signed| {
            let mut c = n.log.state.clone();
            c.apply(entry).unwrap();
            c.head_hash = [0; 32];
            format!("{c:?}")
        };
        assert_eq!(replayed(&stepped), replayed(&plain), "{what}");
    }
    // By someone who wasn't a member before it, too.
    let carol = Person::new();
    n.log.by(&owner, invite(b"carol", 0, 0));
    let entry = n.log.next(&carol.key, join(&carol, b"carol"));
    let entry = with_step(&carol, &entry, good);
    assert!(n.log.state.check_new(&entry).is_err());
    n.log.state.apply(&entry).unwrap();
    assert!(n.log.state.names_steps.is_empty());
}

/// A server restored from a backup is given back what releases that know no
/// steps stored, a conversation's too.
#[test]
fn an_entry_whose_names_key_breaks_its_rules_is_still_given_back() {
    let owner = Person::new();
    for kind in [pb::SpaceKind::Community, pb::SpaceKind::Group] {
        let mut n = Named::on(Log::found_kind(&owner, kind), &owner);
        let entry = n.log.next(&owner.key, channel("a", 0));
        let entry = with_step(&owner, &entry, pb::NamesKeyStep::default());
        n.log.state.check_relayed(&entry, &owner.id()).unwrap();
        assert!(n.log.state.check_new(&entry).is_err());
    }
}

#[test]
fn a_ban_reason_carried_from_a_lost_side_stays_readable_under_the_key_named_there() {
    let (at_fork, [owner, bob, carol, _]) = community_kept_on_b();
    let mut n = Named::on(at_fork, &owner);
    let at_fork = n.log.clone();
    let mut new = at_fork.clone();
    let reports = vec![report(&at_fork, &owner, FAILOVER_AFTER_SECONDS)];
    let head = at_fork.state.head_sequence;
    new.by(&owner, failover("b.example", 7, head, reports));
    // An invite revoked there: its link may hold the key used here.
    let mut revoking = at_fork.clone();
    let code_hash = revoking.state.invites.keys().next().unwrap().to_vec();
    let revoke = PbChange::RevokeInvite(pb::RevokeInvite { code_hash });
    revoking.by(&owner, revoke);
    let mut with_revoked = new.clone();
    assert!(!with_revoked.state.names_key_due);
    let entries = after_fork(&revoking, &at_fork);
    with_revoked.by(&bob, PbChange::LostBranch(pb::LostBranch { entries }));
    assert!(with_revoked.state.names_key_due);

    let entry = n.signed(&owner, ban_for(&carol, "spam"), true);
    n.take(entry);
    let entries = after_fork(&n.log, &at_fork);
    new.by(&bob, PbChange::LostBranch(pb::LostBranch { entries }));
    let c = &new.state;
    // That key opens what it sealed there, and seals nothing written here.
    assert_eq!(c.names_key_newest, at_fork.state.names_key_newest);
    assert!(c.names_key_due);
    let shown = names::shown(c, &NamesKeys::of(c, [n.key]));
    assert_eq!(shown.bans[&carol.id()], "spam");
}

/// A link carries the key of the side that went on, which opens the names
/// written there.
#[test]
fn the_newest_key_held_is_the_logs_own_whatever_a_lost_side_named() {
    let (at_fork, [owner, bob, carol, _]) = community_kept_on_b();
    let mut lost = Named::on(at_fork, &owner);
    let at_fork = lost.log.clone();
    let mut new = Named {
        log: at_fork.clone(),
        key: lost.key,
    };
    let reports = vec![report(&at_fork, &owner, FAILOVER_AFTER_SECONDS)];
    let head = at_fork.state.head_sequence;
    new.log.by(&owner, failover("b.example", 7, head, reports));
    let entry = new.signed(&owner, channel("plans", 0), true);
    new.take(entry);
    let entry = lost.signed(&owner, ban_for(&carol, "spam"), true);
    lost.take(entry);
    let entries = after_fork(&lost.log, &at_fork);
    new.log
        .by(&bob, PbChange::LostBranch(pb::LostBranch { entries }));
    let c = &new.log.state;
    for given in [[lost.key, new.key], [new.key, lost.key]] {
        let mut keys = NamesKeys::of(c, given);
        assert_eq!(keys.newest(c), Some(new.key));
        // The next key opens both.
        let (key, step) = names::next_step(&owner.key, c, &keys);
        let mut c = c.clone();
        assert!(c.take_step(&owner.id(), &step, 1000));
        assert!(keys.learn(&c, key));
        assert_eq!(keys.roots(), [key]);
    }
}

/// Past [`identity::MAX_REVOKED`], a document's list of removed devices
/// grows no more.
#[test]
fn a_new_names_key_is_due_for_every_device_removed_however_many_went_before() {
    let owner = Person::new();
    let mut n = Named::found(&owner);
    let devices: Vec<SigningKey> = (0..3).map(|_| SigningKey::generate()).collect();
    let mut content = DocumentContent {
        recovery: owner.recovery.public(),
        address: Address::parse("someone@home.example").unwrap(),
        display_name: "Someone".into(),
        devices: devices
            .iter()
            .map(|d| identity::issue_device_certificate(&owner.key, d.public(), "", 1))
            .collect(),
        revoked: (0..identity::MAX_REVOKED)
            .map(|_| SigningKey::generate().public())
            .collect(),
        version: 2,
    };
    let update = |content: &DocumentContent| {
        PbChange::UpdateIdentity(pb::UpdateIdentity {
            document: Some(sign_document(&owner.key, content)),
        })
    };
    n.write(&owner, update(&content));
    n.write(&owner, channel("before", 0));
    assert!(!n.log.state.names_key_due);
    for device in &devices[..2] {
        identity::revoke_device(&mut content, &device.public());
        content.version += 1;
        n.log.by(&owner, update(&content));
        assert!(n.log.state.names_key_due);
        n.write(&owner, channel("after", 0));
        assert!(!n.log.state.names_key_due);
    }
    // One that only changes what it says of itself.
    content.display_name = "Else".into();
    content.version += 1;
    n.log.by(&owner, update(&content));
    assert!(!n.log.state.names_key_due);
}

#[test]
fn a_new_names_key_is_judged_as_at_its_entrys_own_time() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut n = Named::found(&owner);
    n.log.admit(&owner, &bob);
    let offered = offer(&n.log, &owner, bob.id());
    n.log.by(&owner, offered);
    let until = n.log.time + 100;
    n.log.by(&owner, time_out(&bob, until));
    let step = names::next_step(&bob.key, &n.log.state, &n.keys(n.key)).1;
    let takes = n.log.next(&bob.key, take_over(&owner));
    assert!(n.log.state.clone().apply(&takes).is_err());

    n.log.time = until + 1;
    let takes = n.log.next(&bob.key, take_over(&owner));
    let takes = with_step(&bob, &takes, step);
    n.log.state.check_new(&takes).unwrap();
    n.log.state.apply(&takes).unwrap();
    assert_eq!(n.log.state.names_steps.len(), 1);
}

#[test]
fn an_invites_preview_leads_from_the_newest_key_to_a_name_sealed_under_an_older_one() {
    let owner = Person::new();
    let mut n = Named::found(&owner);
    let rename = PbChange::SetCommunity(pb::SetCommunity {
        name: Some("Friends".into()),
        ..Default::default()
    });
    let entry = n.signed(&owner, rename, true);
    n.take(entry);
    let sealed = n.log.state.sealed_name.clone();
    let mut keys = vec![n.key];
    let shown =
        |n: &Named, key: &NamesKey| names::open_name(key, &sealed, &n.log.state.steps_to_name());
    assert!(n.log.state.steps_to_name().is_empty());
    assert_eq!(shown(&n, &n.key).as_deref(), Some("Friends"));
    for i in 0..3 {
        let entry = n.signed(&owner, channel(&format!("c{i}"), 0), true);
        n.take(entry);
        keys.push(n.key);
    }
    let steps = n.log.state.steps_to_name();
    assert_eq!(steps.len(), 3);
    assert!(steps.iter().all(|s| s.older.len() == 1));
    // A link from between, too; not one from before the name.
    for key in &keys {
        assert_eq!(shown(&n, key).as_deref(), Some("Friends"));
    }
    assert_eq!(names::open_name(&keys[3], &sealed, &[]), None);
    assert_eq!(shown(&n, &[7; 32]), None);
    let first = names::recover(&owner.key, &n.log.state.names_key_id.unwrap()).unwrap();
    assert_eq!(shown(&n, &first), None);
    // Steps a server made up lead nowhere.
    let mut made_up = steps.clone();
    made_up[1].older[0].sealed = names::seal(&[7; 32], names::Field::OlderKey, &[7; 32]);
    assert_eq!(names::open_name(&keys[3], &sealed, &made_up), None);
}

/// Opening the newest of 10,000 keys, and each one before it.
#[test]
#[ignore = "a measurement: run it with --release --nocapture"]
fn measure_10_000_names_keys() {
    let owner = Person::new();
    let mut n = Named::found(&owner);
    let mut held = n.keys(n.key);
    for _ in 0..10_000 {
        let (key, step) = names::next_step(&owner.key, &n.log.state, &held);
        assert!(n.log.state.take_step(&owner.id(), &step, 1000));
        held.learn(&n.log.state, key);
        n.key = key;
    }
    let started = std::time::Instant::now();
    let keys = n.keys(n.key);
    println!(
        "opened to {:?} in {:?}",
        keys.roots().len(),
        started.elapsed()
    );
    let started = std::time::Instant::now();
    let copy = n.log.state.clone();
    println!(
        "copied {} in {:?}",
        copy.names_steps.len(),
        started.elapsed()
    );
}

#[test]
fn the_rights_sequence_moves_only_with_entries_that_may_narrow_sending() {
    let owner = Person::new();
    let alice = Person::new();
    let bob = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    log.admit(&owner, &bob);
    log.by(&owner, category("Talk"));
    assert_eq!(log.state.rights, 0);
    let kicked = log.by(&owner, kick(&bob)).sequence;
    assert_eq!(log.state.rights, kicked);
    // A document that only adds to what it lists widens nothing...
    let update = |document: Signed| {
        PbChange::UpdateIdentity(pb::UpdateIdentity {
            document: Some(document),
        })
    };
    let document = |revoked: Vec<PublicKey>, version: u64| {
        sign_document(
            &alice.key,
            &DocumentContent {
                recovery: alice.recovery.public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Alice".into(),
                devices: vec![],
                revoked,
                version,
            },
        )
    };
    log.by(&alice, update(document(vec![], 2)));
    assert_eq!(log.state.rights, kicked);
    // ...and one that removes a device moves it.
    let removed = log
        .by(
            &alice,
            update(document(vec![SigningKey::generate().public()], 3)),
        )
        .sequence;
    assert_eq!(log.state.rights, removed);
    assert_eq!(log.state.removed_unsaid, 0);
}

#[test]
fn a_removal_that_the_number_of_removed_devices_hides_is_noted_and_no_other_change_is() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let devices = [(); 2].map(|()| SigningKey::generate().public());
    let mut document = DocumentContent {
        recovery: alice.recovery.public(),
        address: Address::parse("someone@home.example").unwrap(),
        display_name: "Alice".into(),
        devices: devices
            .map(|d| issue_device_certificate(&alice.key, d, "Laptop", 1))
            .to_vec(),
        revoked: (0..identity::MAX_REVOKED)
            .map(|_| SigningKey::generate().public())
            .collect(),
        version: 2,
    };
    let write = |log: &mut Log, document: &DocumentContent| {
        let document = Some(sign_document(&alice.key, document));
        let change = PbChange::UpdateIdentity(pb::UpdateIdentity { document });
        log.by(&alice, change).sequence
    };
    let rights = write(&mut log, &document);
    assert_eq!((log.state.rights, log.state.removed_unsaid), (rights, 0));
    // Another name, and a shorter list of those removed long ago.
    document.version = 3;
    document.display_name = "Alice B".into();
    write(&mut log, &document);
    document.version = 4;
    document
        .revoked
        .drain(..identity::MAX_REVOKED - identity::REVOKED_KEPT);
    write(&mut log, &document);
    assert_eq!((log.state.rights, log.state.removed_unsaid), (rights, 0));
    // One removed as another made room for it.
    document.version = 5;
    document.revoked.remove(0);
    identity::revoke_device(&mut document, &devices[0]);
    let removed = write(&mut log, &document);
    assert_eq!(log.state.removed_unsaid, removed);
    // One dropped without a word.
    document.version = 6;
    document.devices.clear();
    let dropped = write(&mut log, &document);
    assert_eq!(log.state.removed_unsaid, dropped);
    assert_eq!(log.state.rights, rights);
}

fn community_copies(add: &[&str], remove: &[&str]) -> PbChange {
    PbChange::ReplicaSet(pb::ReplicaSet {
        add: add.iter().map(|d| d.to_string()).collect(),
        remove: remove.iter().map(|d| d.to_string()).collect(),
        homes: pb::ReplicaHomes::Off as i32,
    })
}

/// In a community only "Manage server" names the servers keeping copies,
/// and never members' homes.
#[test]
fn only_manage_server_names_the_servers_keeping_a_communitys_copies() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    log.by(&owner, invite_for(b"alice's", &alice));
    log.by(&alice, join(&alice, b"alice's"));
    assert_eq!(
        log.try_by(&alice, community_copies(&["c.example"], &[]))
            .unwrap_err(),
        EntryError::NotPermitted
    );
    let admin = log
        .by(&owner, role("Admin", Permissions::MANAGE_SERVER))
        .sequence;
    log.by(&owner, set_roles(&alice, &[admin]));
    log.by(&alice, community_copies(&["c.example"], &[]));
    assert_eq!(
        log.state
            .replica_servers
            .iter()
            .map(|h| h.to_string())
            .collect::<Vec<_>>(),
        ["c.example"]
    );
    log.by(&owner, community_copies(&[], &["c.example"]));
    assert!(log.state.replica_servers.is_empty());
}

/// A server keeping a copy reads the log, so no invite for anyone there
/// may reveal its code: copies wait until each such live invite is gone,
/// and none is made while a server keeps one.
#[test]
fn a_community_keeps_copies_only_while_its_invites_for_anyone_prove_their_code() {
    let owner = Person::new();
    let alice = Person::new();
    let mut log = Log::found(&owner);
    let blocked = EntryError::Invalid(
        "revoke the invites for anyone that reveal their code before servers keep copies",
    );
    // Neither an invite for one person, one used up, one expired nor a
    // keyed one stands in the way.
    log.by(&owner, invite_for(b"alice's", &alice));
    log.by(&owner, invite(b"once", 0, 1));
    log.by(&alice, join(&alice, b"once"));
    log.by(&owner, invite(b"lapsed", 1, 0));
    log.by(&owner, proven_invite(b"keyed"));
    log.by(&owner, invite(b"open", 0, 0));
    assert_eq!(
        log.try_by(&owner, community_copies(&["c.example"], &[]))
            .unwrap_err(),
        blocked
    );
    log.by(
        &owner,
        PbChange::RevokeInvite(pb::RevokeInvite {
            code_hash: invite_code_hash(b"open").to_vec(),
        }),
    );
    log.by(&owner, community_copies(&["c.example"], &[]));
    assert_eq!(
        log.try_by(&owner, invite(b"another", 0, 0)).unwrap_err(),
        EntryError::Invalid("while servers keep copies, an invite for anyone needs a code key")
    );
    log.by(&owner, proven_invite(b"another"));
    log.by(&owner, invite_for(b"bob's", &Person::new()));
    // Removing every copy lets plain invites be made again.
    log.by(&owner, community_copies(&[], &["c.example"]));
    log.by(&owner, invite(b"plain again", 0, 0));
}

/// A community of four (the owner, Alice, Bob, Carol) whose log names
/// b.example to keep its copy; each member joined by an invite bound to
/// them, so no invite stands in the way of the copy.
fn community_kept_on_b() -> (Log, [Person; 4]) {
    let people = [Person::new(), Person::new(), Person::new(), Person::new()];
    let mut log = Log::found(&people[0]);
    for (n, person) in people[1..].iter().enumerate() {
        let code = [n as u8];
        log.by(&people[0], invite_for(&code, person));
        log.by(person, join(person, &code));
    }
    log.by(&people[0], community_copies(&["b.example"], &[]));
    (log, people)
}

/// R2 for communities: a failover goes only from a member with "Manage
/// server" to a server keeping its copy, and is exempt from the weekly
/// limit only with reports from more than half of all members, not of
/// those who may manage the server.
#[test]
fn a_communitys_failover_without_reports_from_most_members_counts_against_the_weekly_limit() {
    let (log, [owner, alice, bob, _carol]) = community_kept_on_b();
    let head = log.state.head_sequence;
    let long = FAILOVER_AFTER_SECONDS;

    let mut refused = log.clone();
    let reports = vec![report(&refused, &alice, long)];
    assert_eq!(
        refused
            .try_by(&alice, failover("b.example", 7, head, reports))
            .unwrap_err(),
        EntryError::NotPermitted
    );
    let reports = vec![report(&refused, &owner, long)];
    assert_eq!(
        refused
            .try_by(&owner, failover("c.example", 7, head, reports))
            .unwrap_err(),
        EntryError::Invalid("a community moves only to a server keeping its copy")
    );

    let hub = Hub {
        domain: Host::parse("b.example").unwrap(),
        space: 7,
    };
    for (reporters, exempt) in [
        (vec![&owner], false),
        (vec![&owner, &alice], false),
        (vec![&owner, &alice, &bob], true),
    ] {
        let mut failed_over = log.clone();
        let reports = reporters
            .iter()
            .map(|p| report(&failed_over, p, long))
            .collect();
        let applied = failed_over.by(&owner, failover("b.example", 7, head, reports));
        assert_eq!(applied.effect, Effect::HubMoved(hub.clone()));
        assert_eq!(
            failed_over.state.hub_move_exempt,
            exempt,
            "{} of 4 members reported",
            reporters.len()
        );
    }
}

/// Bots are members but send no reachability reports: a failover's
/// majority counts only people, so bots never keep a community from
/// reaching one, and a bot's report is refused.
#[test]
fn a_communitys_failover_majority_counts_people_not_bots() {
    let (mut log, [owner, alice, bob, _carol]) = community_kept_on_b();
    let ops = log.by(&owner, channel("ops", 0)).sequence;
    let bots: Vec<BotKeys> = (0..4).map(|_| BotKeys::new()).collect();
    for bot in &bots {
        log.by(&owner, add_bot(bot, vec![grant(ops, VIEW)]));
    }
    assert_eq!(log.state.members.len(), 8);
    let head = log.state.head_sequence;
    let long = FAILOVER_AFTER_SECONDS;

    let mut failed_over = log.clone();
    let reports = [&owner, &alice, &bob]
        .iter()
        .map(|p| report(&failed_over, p, long))
        .collect();
    failed_over.by(&owner, failover("b.example", 7, head, reports));
    assert!(failed_over.state.hub_move_exempt, "3 of 4 people reported");

    let bot_report = report(&log, &bots[0].person, long);
    assert_eq!(
        verify_reachability(&log.state, &bot_report).unwrap_err(),
        EntryError::Invalid("a bot sends no reachability report")
    );
    let reports = vec![report(&log, &owner, long), bot_report];
    assert_eq!(
        log.try_by(&owner, failover("b.example", 7, head, reports))
            .unwrap_err(),
        EntryError::Invalid("a bot sends no reachability report")
    );
}

/// A community's split is settled as a conversation's, but its failover
/// is void where the other side took "Manage server" from its signer;
/// what the losing side narrowed is carried over as for a conversation.
#[test]
fn a_communitys_failover_by_an_admin_demoted_on_the_other_side_loses_and_its_lost_branch_is_carried()
 {
    let (mut log, [owner, alice, bob, carol]) = community_kept_on_b();
    let admin = log
        .by(&owner, role("Admin", Permissions::MANAGE_SERVER))
        .sequence;
    log.by(&owner, set_roles(&alice, &[admin]));
    let at_fork = log.clone();
    let head = log.state.head_sequence;
    let mut failed_over = log.clone();
    let reports = vec![report(&failed_over, &alice, FAILOVER_AFTER_SECONDS)];
    failed_over.by(&alice, failover("b.example", 7, head, reports));
    let new = after_fork(&failed_over, &at_fork);

    // Alice keeps "Manage server" on the old hub's side: her failover wins
    // though that side kicked Carol, and the kick is carried over.
    let mut old = log.clone();
    old.by(&owner, kick(&carol));
    let lost = after_fork(&old, &at_fork);
    assert_eq!(
        winning_side(&at_fork.state, &lost, &new),
        Some(Side::Theirs)
    );
    let held = failed_over.state.narrowed_by_lost(&lost).unwrap().unwrap();
    assert!(!held.is_member(&carol.id()));
    failed_over.by(
        &bob,
        PbChange::LostBranch(pb::LostBranch {
            entries: lost.clone(),
        }),
    );
    assert!(!failed_over.state.is_member(&carol.id()));

    // Demoted there instead, her failover is void.
    let mut demoted = log.clone();
    demoted.by(&owner, set_roles(&alice, &[]));
    let lost = after_fork(&demoted, &at_fork);
    assert_eq!(winning_side(&at_fork.state, &lost, &new), Some(Side::Ours));
    assert_eq!(
        winning_side(&at_fork.state, &new, &lost),
        Some(Side::Theirs)
    );
}

/// Each field takes the longest value it may seal and not a byte more, and
/// an entry a few fields of a later release but no bulk in them.
#[test]
fn a_new_entry_holds_nothing_longer_than_its_fields_need() {
    use names::{Field, seal};
    let judged = |change: PbChange, unknown: usize| {
        let mut body = CommunityEntry {
            change: Some(change),
            ..Default::default()
        }
        .encode_to_vec();
        // Field 2047, bytes: one no release has.
        body.extend([0xfa, 0x7f]);
        body.extend([
            unknown as u8 | 0x80,
            (unknown >> 7) as u8 | 0x80,
            (unknown >> 14) as u8,
        ]);
        body.extend(vec![7; unknown]);
        let entry = CommunityEntry::decode(body.as_slice()).unwrap();
        check_lengths(&entry, body.len())
    };
    type Make = fn(Vec<u8>) -> PbChange;
    let sealed: [(Field, usize, Make); 11] = [
        (Field::CommunityName, 100, |v| {
            PbChange::Found(pb::Found {
                sealed_name: v,
                ..Default::default()
            })
        }),
        (Field::CommunityName, 100, |v| {
            PbChange::SetCommunity(pb::SetCommunity {
                sealed_name: Some(v),
                ..Default::default()
            })
        }),
        (Field::CategoryName, 100, |v| {
            PbChange::CreateCategory(pb::CreateCategory {
                sealed_name: v,
                ..Default::default()
            })
        }),
        (Field::CategoryName, 100, |v| {
            PbChange::EditCategory(pb::EditCategory {
                sealed_name: Some(v),
                ..Default::default()
            })
        }),
        (Field::ChannelName, 100, |v| {
            PbChange::CreateChannel(pb::CreateChannel {
                sealed_name: v,
                ..Default::default()
            })
        }),
        (Field::ChannelTopic, 1024, |v| {
            PbChange::CreateChannel(pb::CreateChannel {
                sealed_topic: v,
                ..Default::default()
            })
        }),
        (Field::ChannelTopic, 1024, |v| {
            PbChange::EditChannel(pb::EditChannel {
                sealed_topic: Some(v),
                ..Default::default()
            })
        }),
        (Field::RoleName, 100, |v| {
            PbChange::CreateRole(pb::CreateRole {
                sealed_name: v,
                ..Default::default()
            })
        }),
        (Field::RoleName, 100, |v| {
            PbChange::EditRole(pb::EditRole {
                sealed_name: Some(v),
                ..Default::default()
            })
        }),
        (Field::BanReason, 1024, |v| {
            PbChange::Ban(pb::Ban {
                sealed_reason: v,
                ..Default::default()
            })
        }),
        (Field::Nickname, 32, |v| {
            PbChange::SetNickname(pb::SetNickname {
                sealed_nickname: v,
                ..Default::default()
            })
        }),
    ];
    for (field, characters, change) in sealed {
        // Four bytes each, the most a character takes.
        let mut value = seal(&[7; 32], field, "🦊".repeat(characters).as_bytes());
        assert_eq!(judged(change(value.clone()), 100), Ok(()), "{field:?}");
        value.push(0);
        assert!(judged(change(value), 100).is_err(), "{field:?}");
    }
    let leave = || PbChange::Leave(pb::Leave {});
    assert_eq!(judged(leave(), 1000), Ok(()));
    assert!(judged(leave(), 16_000).is_err());
}

// -- Who may let whom in, judged where an entry is made ---------------------

#[test]
fn nobody_new_comes_in_by_a_banned_persons_invite_though_a_log_that_holds_one_still_replays() {
    let (owner, mod_, mallory) = (Person::new(), Person::new(), Person::new());
    let (friend, other) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &mod_);
    log.admit(&owner, &mallory);
    let banning = log
        .by(&owner, role("Moderators", Permissions::BAN_MEMBERS))
        .sequence;
    log.by(&owner, set_roles(&mod_, &[banning]));
    log.by(&mallory, invite(b"left behind", 0, 0));
    log.by(&mod_, ban(&mallory));

    // Refused, and no better with a vouch by the joiner, or by a member
    // who doesn't decide on bans.
    let joining = log.next(&friend.key, join(&friend, b"left behind"));
    let refused = Err(EntryError::Invalid("the invite is no longer valid"));
    assert_eq!(log.state.check_new(&joining), refused);
    assert_eq!(log.state.check_vouched(&joining, &friend.id()), refused);
    let mut with_member = log.clone();
    with_member.admit(&owner, &other);
    assert_eq!(
        with_member.state.check_vouched(&joining, &other.id()),
        refused
    );
    // Someone who does may give back a join made before this rule.
    assert_eq!(log.state.check_vouched(&joining, &mod_.id()), Ok(()));

    // A server from before this rule took it: every version replays that
    // log to the same state.
    let mut older = log.clone();
    older.state.apply(&joining).unwrap();
    older.entries.push(joining);
    let replayed = Community::replay(&older.entries).unwrap();
    assert_eq!(replayed.head_hash, older.state.head_hash);
    assert!(replayed.is_member(&friend.id()));

    // Unbanned, their invites let people in again unless cancelled.
    log.by(
        &owner,
        PbChange::Unban(pb::Unban {
            member: mallory.id().to_vec(),
        }),
    );
    let joining = log.next(&friend.key, join(&friend, b"left behind"));
    assert_eq!(log.state.check_new(&joining), Ok(()));
}

#[test]
fn a_rotation_naming_a_member_or_ban_is_refused_though_old_logs_holding_one_replay() {
    let (owner, alice, bob, carol) = (Person::new(), Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    log.by(&owner, ban(&bob));
    let next = RecoveryKey::generate();
    log.by(
        &alice,
        PbChange::ChangeRecovery(pb::ChangeRecovery {
            statement: Some(sign_recovery_change(
                &alice.recovery,
                alice.id(),
                next.public(),
                log.time,
            )),
        }),
    );
    // Signed with the recovery key Alice replaced, so it only disputes
    // her identity, naming someone else's key as hers.
    fn naming(log: &mut Log, alice: &Person, named: PublicKey) -> Signed {
        let statement = sign_rotation(&alice.recovery, alice.id(), named, log.time);
        log.next(&alice.key, rotate(statement, alice.document()))
    }
    let refused = Err(EntryError::Invalid("the new key is already in use here"));
    for named in [owner.id(), carol.id(), bob.id()] {
        let entry = naming(&mut log, &alice, named);
        assert_eq!(log.state.check_new(&entry), refused);
        // Given back for its author, or by a member, it is refused too;
        // the owner may give back a log an older server took it into.
        assert_eq!(log.state.check_vouched(&entry, &alice.id()), refused);
        assert_eq!(log.state.check_vouched(&entry, &carol.id()), refused);
        assert_eq!(log.state.check_vouched(&entry, &owner.id()), Ok(()));
    }
    // A key nobody here holds still disputes the identity.
    let fresh = naming(&mut log, &alice, SigningKey::generate().public());
    assert_eq!(log.state.check_new(&fresh), Ok(()));

    // A server from before this rule took one naming the owner: every
    // version replays that log to the same state.
    let taken = naming(&mut log, &alice, owner.id());
    let mut older = log.clone();
    older.state.apply(&taken).unwrap();
    older.entries.push(taken);
    let replayed = Community::replay(&older.entries).unwrap();
    assert_eq!(replayed.head_hash, older.state.head_hash);
    assert_eq!(replayed.disputed, older.state.disputed);
}

#[test]
fn a_dispute_names_no_key_once_used_here_though_old_logs_holding_one_replay() {
    let (owner, alice, bob) = (Person::new(), Person::new(), Person::new());
    let (carol, dave, erin) = (Person::new(), Person::new(), Person::new());
    let frank = Person::new();
    let mut log = Log::found(&owner);
    for person in [&alice, &bob, &carol, &dave, &erin, &frank] {
        log.admit(&owner, person);
    }
    let replace_recovery = |log: &mut Log, p: &Person| {
        let statement = sign_recovery_change(
            &p.recovery,
            p.id(),
            RecoveryKey::generate().public(),
            log.time,
        );
        log.by(
            p,
            PbChange::ChangeRecovery(pb::ChangeRecovery {
                statement: Some(statement),
            }),
        );
    };
    // Bob left; Dave changed keys, so his first one is retired; Erin's
    // dispute named a key nobody held, which is now disputed.
    log.by(&bob, PbChange::Leave(pb::Leave {}));
    let daves = SigningKey::generate();
    let statement = sign_rotation(&dave.recovery, dave.id(), daves.public(), log.time);
    log.try_key(&daves, rotate(statement, dave.document_by(&daves, 1)))
        .unwrap();
    replace_recovery(&mut log, &erin);
    let unheld = SigningKey::generate().public();
    let statement = sign_rotation(&erin.recovery, erin.id(), unheld, log.time);
    assert_eq!(
        log.by(&erin, rotate(statement, erin.document())).effect,
        Effect::IdentityDisputed(erin.id())
    );
    assert!(log.state.disputed.contains_key(&unheld));
    // Frank changed keys, then left; a bot was added, then removed.
    let franks = SigningKey::generate();
    let statement = sign_rotation(&frank.recovery, frank.id(), franks.public(), log.time);
    log.try_key(&franks, rotate(statement, frank.document_by(&franks, 1)))
        .unwrap();
    log.try_key(&franks, PbChange::Leave(pb::Leave {})).unwrap();
    let bot = BotKeys::new();
    log.by(&owner, add_bot(&bot, Vec::new()));
    log.by(&owner, remove_bot(&bot));

    // Alice's own dispute, by the recovery key she replaced.
    replace_recovery(&mut log, &alice);
    fn naming(log: &mut Log, alice: &Person, named: PublicKey) -> Signed {
        let statement = sign_rotation(&alice.recovery, alice.id(), named, log.time);
        log.next(&alice.key, rotate(statement, alice.document()))
    }
    let refused = Err(EntryError::Invalid(
        "a dispute names no key that was ever used here",
    ));
    for named in [
        bob.id(),
        dave.id(),
        unheld,
        franks.public(),
        bot.person.id(),
    ] {
        let entry = naming(&mut log, &alice, named);
        assert_eq!(log.state.check_new(&entry), refused, "{named:?}");
        assert_eq!(log.state.check_vouched(&entry, &carol.id()), refused);
        assert_eq!(log.state.check_vouched(&entry, &owner.id()), Ok(()));
    }
    let fresh = naming(&mut log, &alice, SigningKey::generate().public());
    assert_eq!(log.state.check_new(&fresh), Ok(()));
    // A change of keys that applies may still take a key someone left with.
    let statement = sign_rotation(&carol.recovery, carol.id(), bob.id(), log.time);
    let honest = log.next(&bob.key, rotate(statement, carol.document_by(&bob.key, 1)));
    assert_eq!(log.state.check_new(&honest), Ok(()));

    // A server from before this rule took one naming Bob: every version
    // replays that log to the same state, and Bob's key is disputed.
    let taken = naming(&mut log, &alice, bob.id());
    let mut older = log.clone();
    older.state.apply(&taken).unwrap();
    older.entries.push(taken);
    let replayed = Community::replay(&older.entries).unwrap();
    assert_eq!(replayed.head_hash, older.state.head_hash);
    assert_eq!(replayed.disputed, older.state.disputed);
    assert!(replayed.disputed.contains_key(&bob.id()));
}

#[test]
fn manage_channels_alone_opens_no_private_channel_though_older_logs_that_did_still_replay() {
    use pb::set_overwrite::Target;
    let (owner, mallory, keeper) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &mallory);
    log.admit(&owner, &keeper);
    let channels = log
        .by(&owner, role("Channels", Permissions::MANAGE_CHANNELS))
        .sequence;
    let keeping = Permissions::MANAGE_CHANNELS.union(Permissions::MANAGE_ROLES);
    let keepers = log.by(&owner, role("Keepers", keeping)).sequence;
    log.by(&owner, set_roles(&mallory, &[channels]));
    log.by(&owner, set_roles(&keeper, &[keepers]));
    let closed = log.by(&owner, category("Staff")).sequence;
    let everyone = Subject::Role(EVERYONE);
    let hide = |to| overwrite(to, everyone, Permissions::NONE, VIEW);
    log.by(&owner, hide(Target::Category(closed)));
    let room = log.by(&owner, channel("room", closed)).sequence;
    let open = log.by(&mallory, category("Open")).sequence;
    let sees = |c: &Community| c.channel_permissions(&mallory.id(), room, 0).contains(VIEW);
    assert!(!sees(&log.state));

    // Each way an app could be changed to open it.
    let edit = |f: &dyn Fn(&mut pb::EditChannel)| {
        let mut e = pb::EditChannel {
            channel: room,
            ..Default::default()
        };
        f(&mut e);
        PbChange::EditChannel(e)
    };
    let ways = [
        edit(&|e| e.category = Some(0)),
        edit(&|e| e.category = Some(open)),
        edit(&|e| e.synced_with_category = Some(false)),
    ];
    for way in ways {
        let signed = log.next(&mallory.key, way.clone());
        assert_eq!(log.state.check_new(&signed), Err(EntryError::OpensChannel));
        assert_eq!(
            log.state.check_vouched(&signed, &mallory.id()),
            Err(EntryError::OpensChannel)
        );
        assert_eq!(log.state.check_vouched(&signed, &owner.id()), Ok(()));
        // Releases before this rule took it, and every one replays it.
        let mut older = log.clone();
        older.state.apply(&signed).unwrap();
        older.entries.push(signed);
        assert!(sees(&Community::replay(&older.entries).unwrap()));

        // Who manages roles may once they see it, not before.
        let signed = log.next(&keeper.key, way.clone());
        assert_eq!(
            log.state.check_new(&signed),
            Err(EntryError::OpensHiddenChannel)
        );
        let mut seen = log.clone();
        let keeper_sees = Subject::Member(keeper.id());
        for to in [Target::Category(closed), Target::Category(open)] {
            seen.by(&owner, overwrite(to, keeper_sees, VIEW, Permissions::NONE));
        }
        let signed = seen.next(&keeper.key, way);
        assert_eq!(seen.state.check_new(&signed), Ok(()));
    }
    // An app that gets one all the same judges it so, whichever rule it
    // breaks first.
    let out = || edit(&|e| e.category = Some(open));
    let by_mallory = log.next(&mallory.key, out());
    assert!(log.state.breaks_sight(&by_mallory));
    let none = Permissions::NONE;
    let (speaks, moderates) = (Permissions::SEND_MESSAGES, Permissions::MANAGE_MESSAGES);
    let above = Subject::Member(mallory.id());
    let cases = || {
        [
            (
                Subject::Role(keepers),
                moderates,
                none,
                EntryError::NotPermitted,
            ),
            (Subject::Role(channels), none, speaks, EntryError::Hierarchy),
            (above, none, speaks, EntryError::Hierarchy),
        ]
    };
    // Also where who moves it saw it before.
    for (keeper_saw, (subject, allow, deny, refused)) in [false, true]
        .into_iter()
        .flat_map(|saw| cases().map(|case| (saw, case)))
    {
        let mut log = log.clone();
        for to in [Target::Category(closed), Target::Category(open)] {
            if keeper_saw {
                let keeper = Subject::Member(keeper.id());
                log.by(&owner, overwrite(to, keeper, VIEW, none));
            }
        }
        let change = overwrite(Target::Category(closed), subject, allow, deny);
        log.by(&owner, change);
        let signed = log.next(&keeper.key, out());
        assert_eq!(log.state.check_new(&signed), Err(refused));
        assert!(log.state.breaks_sight(&signed));
        let mut taken = log.state.clone();
        taken.apply(&signed).unwrap();
        assert!(
            taken
                .channel_permissions(&mallory.id(), room, 0)
                .contains(VIEW)
        );
    }
    // What doesn't change who sees it needs Manage Channels alone.
    let renamed = edit(&|e| e.name = Some("lounge".into()));
    let signed = log.next(&mallory.key, renamed);
    assert_eq!(log.state.check_new(&signed), Ok(()));
    let second = log.by(&owner, category("Staff too")).sequence;
    log.by(&owner, hide(Target::Category(second)));
    let signed = log.next(&mallory.key, edit(&|e| e.category = Some(second)));
    assert_eq!(log.state.check_new(&signed), Ok(()));
}

/// A community with places Mallory, who manages roles and channels, can't
/// see, and Kim, who does too from a higher role, can. @everyone holds no
/// View Channels; Bob has it from a role, Dave holds no role.
struct Hidden {
    log: Log,
    owner: Person,
    kim: Person,
    mallory: Person,
    bob: Person,
    /// Let into every place, and allowed nothing else.
    sara: Person,
    /// Each change that opens one, and whether that lets a member into a
    /// channel (or only a role nobody holds, or into an empty category).
    ways: Vec<(&'static str, PbChange, bool)>,
    den: Id,
    idle: Id,
    staff: Id,
}

fn hidden_places() -> Hidden {
    use pb::set_overwrite::Target;
    let [owner, kim, mallory, bob, sara, dave] = std::array::from_fn(|_| Person::new());
    let mut log = Log::found(&owner);
    for person in [&kim, &mallory, &bob, &sara, &dave] {
        log.admit(&owner, person);
    }
    let manages = Permissions::MANAGE_CHANNELS | Permissions::MANAGE_ROLES | VIEW;
    // Each new role is the lowest.
    let mut add = |name, permissions| log.by(&owner, role(name, permissions)).sequence;
    let heads = add("Heads", manages);
    let keepers = add("Keepers", manages);
    let staff = add("Staff", Permissions::NONE);
    let muted = add("Muted", Permissions::NONE);
    let readers = add("Readers", VIEW);
    let guests = add("Guests", Permissions::NONE);
    let idle = add("Idle", Permissions::NONE);
    log.by(&owner, set_roles(&kim, &[heads, staff]));
    log.by(&owner, set_roles(&mallory, &[keepers, muted]));
    log.by(&owner, set_roles(&bob, &[readers, muted]));
    log.by(&owner, set_roles(&sara, &[staff]));
    let allowed = |role, permissions: Permissions| {
        PbChange::EditRole(pb::EditRole {
            role,
            permissions: Some(permissions.0),
            ..Default::default()
        })
    };
    let unseeing = Permissions::EVERYONE_DEFAULT.minus(VIEW);
    log.by(&owner, allowed(EVERYONE, unseeing));

    let none = Permissions::NONE;
    let set = |log: &mut Log, to: Target, role, allow, deny| {
        log.by(&owner, overwrite(to, Subject::Role(role), allow, deny));
    };
    let close = |log: &mut Log, to: Target| {
        set(log, to, EVERYONE, none, VIEW);
        set(log, to, staff, VIEW, none);
    };
    let closed = log.by(&owner, category("Staff")).sequence;
    let vault = log.by(&owner, category("Vault")).sequence;
    let open = log.by(&owner, category("Open")).sequence;
    close(&mut log, Target::Category(closed));
    close(&mut log, Target::Category(vault));
    let room = log.by(&owner, channel("room", closed)).sequence;
    let den = log.by(&owner, channel("den", 0)).sequence;
    close(&mut log, Target::Channel(den));
    // Closed to one role, whose holders would see it without.
    let club = log.by(&owner, channel("club", 0)).sequence;
    set(&mut log, Target::Channel(club), muted, none, VIEW);
    let attic = log.by(&owner, channel("attic", 0)).sequence;
    set(&mut log, Target::Channel(attic), keepers, none, VIEW);
    for to in [club, attic] {
        set(&mut log, Target::Channel(to), staff, VIEW, none);
    }

    let mut ways = Vec::new();
    for subject in [
        Subject::Member(mallory.id()),
        Subject::Member(bob.id()),
        Subject::Role(idle),
        Subject::Role(EVERYONE),
    ] {
        for (to, held) in [
            (Target::Channel(room), true),
            (Target::Channel(den), true),
            (Target::Category(closed), true),
            (Target::Category(vault), false),
        ] {
            let lets_in = held && subject != Subject::Role(idle);
            ways.push(("an overwrite", overwrite(to, subject, VIEW, none), lets_in));
        }
    }
    let given = [
        ("a role to oneself", &mallory, vec![keepers, muted, staff]),
        ("a role to another", &bob, vec![readers, muted, staff]),
        ("a role off oneself", &mallory, vec![keepers]),
        ("a role off another", &bob, vec![readers]),
    ];
    for (way, who, roles) in given {
        ways.push((way, set_roles(who, &roles), true));
    }
    let delete = PbChange::DeleteRole(pb::DeleteRole { role: muted });
    let edit = |category, synced_with_category| {
        PbChange::EditChannel(pb::EditChannel {
            channel: room,
            category,
            synced_with_category,
            ..Default::default()
        })
    };
    ways.extend([
        ("a role deleted", delete, true),
        ("a role nobody holds may view", allowed(guests, VIEW), false),
        (
            "everyone may view",
            allowed(EVERYONE, unseeing | VIEW),
            true,
        ),
        ("into an open category", edit(Some(open), None), true),
        ("out of its category", edit(Some(0), None), true),
        ("following none", edit(None, Some(false)), true),
    ]);
    Hidden {
        log,
        owner,
        kim,
        mallory,
        bob,
        sara,
        ways,
        den,
        idle,
        staff,
    }
}

#[test]
fn who_cannot_see_a_channel_opens_it_to_nobody_though_older_logs_that_did_still_replay() {
    let mut h = hidden_places();
    let refused = Err(EntryError::OpensHiddenChannel);
    let viewers = |c: &Community| -> Vec<_> {
        let channels = c.channels.keys();
        channels.map(|&id| (id, c.channel_viewers(id))).collect()
    };
    for (way, change, lets_in) in h.ways {
        let signed = h.log.next(&h.mallory.key, change);
        let c = &h.log.state;
        assert_eq!(c.check_new(&signed), refused, "{way}");
        assert_eq!(c.check_vouched(&signed, &h.mallory.id()), refused, "{way}");
        // Seeing it without being able to do this isn't enough.
        assert_eq!(c.check_vouched(&signed, &h.sara.id()), refused, "{way}");
        assert_eq!(c.check_vouched(&signed, &h.kim.id()), Ok(()), "{way}");
        assert_eq!(c.check_vouched(&signed, &h.owner.id()), Ok(()), "{way}");

        let mut older = h.log.clone();
        older.state.apply(&signed).unwrap();
        older.entries.push(signed);
        let replayed = Community::replay(&older.entries).unwrap();
        assert_eq!(replayed.head_hash, older.state.head_hash);
        assert_eq!(viewers(&replayed), viewers(&older.state));
        assert_eq!(viewers(&replayed) != viewers(c), lets_in, "{way}");
    }
}

#[test]
fn who_sees_a_channel_still_manages_who_does() {
    use pb::set_overwrite::Target;
    let mut h = hidden_places();
    for (way, change, _) in h.ways {
        for author in [&h.kim, &h.owner] {
            let signed = h.log.next(&author.key, change.clone());
            assert_eq!(h.log.state.check_new(&signed), Ok(()), "{way}");
            h.log.state.clone().apply(&signed).unwrap();
        }
    }
    // Mallory makes a channel private and public again, as the app does it.
    let (log, mallory) = (&mut h.log, &h.mallory);
    let own = log.by(mallory, channel("own", 0)).sequence;
    let everyone = Subject::Role(EVERYONE);
    let none = Permissions::NONE;
    for (subject, allow, deny) in [
        (Subject::Member(mallory.id()), VIEW, none),
        (everyone, none, VIEW),
        (Subject::Member(h.bob.id()), VIEW, none),
        (everyone, none, none),
    ] {
        let change = overwrite(Target::Channel(own), subject, allow, deny);
        let signed = log.next(&mallory.key, change);
        assert_eq!(log.state.check_new(&signed), Ok(()));
        log.state.apply(&signed).unwrap();
    }
}

#[test]
fn a_channel_one_cannot_see_may_be_closed_further_and_its_readers_roles_changed() {
    use pb::set_overwrite::Target;
    let mut h = hidden_places();
    let den = Target::Channel(h.den);
    let none = Permissions::NONE;
    let renamed = pb::EditRole {
        role: h.staff,
        name: Some("Crew".into()),
        permissions: Some(none.0),
        ..Default::default()
    };
    for change in [
        overwrite(den, Subject::Role(h.staff), none, VIEW),
        overwrite(den, Subject::Role(h.staff), none, none),
        overwrite(den, Subject::Member(h.sara.id()), none, VIEW),
        set_roles(&h.sara, &[]),
        PbChange::EditRole(renamed),
        PbChange::DeleteRole(pb::DeleteRole { role: h.staff }),
        // One the member sees already by another.
        set_roles(&h.sara, &[h.staff, h.idle]),
    ] {
        let signed = h.log.next(&h.mallory.key, change);
        assert_eq!(h.log.state.check_new(&signed), Ok(()));
    }
}

/// Raw fields put after an entry's own, as their bytes on the wire.
fn with_fields(entry: &CommunityEntry, author: &SigningKey, fields: &[u8]) -> Signed {
    let mut body = entry.encode_to_vec();
    body.extend_from_slice(fields);
    author.sign(Purpose::CommunityEntry, body)
}

fn field(number: u32, wire: WireType, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    encode_key(number, wire, &mut out);
    if wire == WireType::LengthDelimited {
        encode_varint(value.len() as u64, &mut out);
    }
    out.extend_from_slice(value);
    if wire == WireType::StartGroup {
        encode_key(number, WireType::EndGroup, &mut out);
    }
    out
}

/// Releases from before a field skip whatever it holds.
#[test]
fn a_later_field_that_does_not_decode_counts_as_absent_in_replay_and_is_refused_when_made() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let named = PbChange::SetNickname(pb::SetNickname {
        member: bob.id().to_vec(),
        nickname: "Bobby".into(),
        ..Default::default()
    });
    let settings = pb::SetCommunity {
        retention_days: Some(7),
        ..Default::default()
    };
    let nicknamed = open_entry(&log.next(&bob.key, named)).unwrap().0;
    let set = PbChange::SetCommunity(settings.clone());
    let set = open_entry(&log.next(&owner.key, set)).unwrap().0;
    let within = |fields: &[u8]| field(11, WireType::LengthDelimited, fields);

    let mut group = field(5, WireType::Varint, &[1]);
    group.extend(field(6, WireType::StartGroup, &[]));
    let mut cases: Vec<(&str, Signed, Signed)> = Vec::new();
    let mut add = |what, entry: &CommunityEntry, author, bad: &dyn Fn(u32) -> Vec<u8>, number| {
        let known = with_fields(entry, author, &bad(number));
        let skipped = with_fields(entry, author, &bad(1000));
        cases.push((what, known, skipped));
    };
    let own: [(&str, WireType, &[u8]); 6] = [
        ("a number", WireType::Varint, &[7]),
        ("8 bytes", WireType::SixtyFourBit, &[1; 8]),
        ("4 bytes", WireType::ThirtyTwoBit, &[1; 4]),
        ("a group", WireType::StartGroup, &group),
        ("no message", WireType::LengthDelimited, &[0xff; 5]),
        ("a wrong type inside", WireType::LengthDelimited, &[0x08, 1]),
    ];
    for (what, wire, value) in own {
        add(what, &nicknamed, &bob.key, &|n| field(n, wire, value), 90);
    }
    let inner: [(&str, WireType, &[u8]); 3] = [
        ("a timer of bytes", WireType::LengthDelimited, &[1, 2]),
        ("a timer of 4 bytes", WireType::ThirtyTwoBit, &[1; 4]),
        ("a timer that is a group", WireType::StartGroup, &group),
    ];
    for (what, wire, value) in inner {
        let timer = |n| within(&field(n, wire, value));
        add(what, &set, &owner.key, &timer, 24);
    }
    for (what, known, skipped) in cases {
        let refused = Err(EntryError::Malformed);
        assert_eq!(log.state.check_new(&known), refused, "{what}");
        assert_eq!(log.state.check_new(&skipped), Ok(()), "{what}");
        let mut states = [known, skipped].map(|entry| {
            let mut entries = log.entries.clone();
            entries.push(entry);
            Community::replay(&entries).expect(what)
        });
        states[1].head_hash = states[0].head_hash;
        let [read, before] = states;
        assert_eq!(format!("{read:?}"), format!("{before:?}"), "{what}");
        assert_eq!(read.head_sequence, log.state.head_sequence + 1);
    }

    // One field that decodes counts beside another that doesn't.
    let mut keyed = set;
    let held = NamesKeys::default();
    keyed.names_key = Some(names::next_step(&owner.key, &log.state, &held).1);
    let timer = within(&field(24, WireType::LengthDelimited, &[1]));
    let entry = open_entry(&with_fields(&keyed, &owner.key, &timer))
        .unwrap()
        .0;
    assert_eq!(entry, keyed);

    // What no release can read stays refused by all.
    let mut other_end = field(90, WireType::StartGroup, &[]);
    other_end.truncate(2);
    encode_key(91, WireType::EndGroup, &mut other_end);
    let mut cut = field(90, WireType::LengthDelimited, &[1; 9]);
    cut.pop();
    for broken in [other_end, cut, vec![0xff; 3]] {
        let entry = with_fields(&nicknamed, &bob.key, &broken);
        let refused = log.state.clone().apply(&entry);
        assert_eq!(refused.unwrap_err(), EntryError::Malformed);
    }
}

/// Mallory manages channels and roles and can't see `plans`: whoever left
/// keeps the overwrites that name them, and has them again on coming back.
#[test]
fn a_hidden_channel_is_not_opened_to_someone_who_left_and_may_come_back() {
    use pb::set_overwrite::Target;
    let [owner, mallory, bob] = std::array::from_fn(|_| Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &mallory);
    log.admit(&owner, &bob);
    let manages = Permissions::MANAGE_CHANNELS | Permissions::MANAGE_ROLES | VIEW;
    let keepers = log.by(&owner, role("Keepers", manages)).sequence;
    log.by(&owner, set_roles(&mallory, &[keepers]));
    let none = Permissions::NONE;
    let everyone = Subject::Role(EVERYONE);
    let named = Subject::Member(bob.id());
    let plans = log.by(&owner, channel("plans", 0)).sequence;
    log.by(
        &owner,
        overwrite(Target::Channel(plans), everyone, none, VIEW),
    );
    // Kept from it by name, where everyone else will be let in.
    let cellar = log.by(&owner, channel("cellar", 0)).sequence;
    let to = Target::Channel(cellar);
    log.by(
        &owner,
        overwrite(to, Subject::Member(mallory.id()), none, VIEW),
    );
    log.by(&owner, overwrite(to, named, none, VIEW));

    let trap = log.by(&mallory, category("Trap")).sequence;
    let to = Target::Category(trap);
    log.by(
        &mallory,
        overwrite(to, Subject::Member(mallory.id()), VIEW, none),
    );
    log.by(&mallory, overwrite(to, named, VIEW, none));
    log.by(&mallory, overwrite(to, everyone, none, VIEW));
    log.by(
        &mallory,
        overwrite(to, Subject::Member(mallory.id()), none, none),
    );
    log.by(&bob, PbChange::Leave(pb::Leave {}));

    let moved = |channel| {
        PbChange::EditChannel(pb::EditChannel {
            channel,
            category: Some(trap),
            synced_with_category: Some(true),
            ..Default::default()
        })
    };
    let back = join(&bob, &bob.id().to_vec());
    let refused = Err(EntryError::OpensHiddenChannel);
    for channel in [plans, cellar] {
        let signed = log.next(&mallory.key, moved(channel));
        assert_eq!(log.state.check_new(&signed), refused);
        // What it would have come to.
        let mut older = log.clone();
        older.state.apply(&signed).unwrap();
        older.by(&bob, back.clone());
        let sees = older.state.channel_permissions(&bob.id(), channel, 0);
        assert!(sees.contains(VIEW));
    }
    // Into one that names nobody gone it may still go.
    let to = Target::Category(trap);
    log.by(&bob, back);
    log.by(&owner, overwrite(to, named, none, none));
    log.by(&bob, PbChange::Leave(pb::Leave {}));
    let signed = log.next(&mallory.key, moved(plans));
    assert_eq!(log.state.check_new(&signed), Ok(()));
}

/// [`Community::check_hidden`] read out of the permissions of each person.
fn opens_hidden(c: &Community, who: &PublicKey, change: &PbChange) -> bool {
    let Ok(after) = c.with_change(who, change, c.head_time) else {
        return false;
    };
    let views = |p: Permissions| p.contains(VIEW);
    let place = |c: &Community, kind: u8, id: Id| match kind {
        0 => c.channels.get(&id).map(|ch| c.overwrites_of(ch).clone()),
        _ => c.categories.get(&id).map(|c| c.overwrites.clone()),
    };
    // Someone who came back holds no role.
    let sees = |c: &Community, member: &PublicKey, overwrites: &BTreeMap<_, _>| {
        let mut c = c.clone();
        if !c.members.contains_key(member) {
            let mut back = c.members[&c.owner].clone();
            back.roles.clear();
            c.members.insert(*member, back);
        }
        views(c.member_permissions(member, overwrites, c.head_time))
    };
    let ids = c.channels.keys().map(|id| (0, *id));
    let places = ids.chain(c.categories.keys().map(|id| (1, *id)));
    places.into_iter().any(|(kind, id)| {
        let now = place(c, kind, id).unwrap();
        let Some(then) = place(&after, kind, id) else {
            return false;
        };
        if views(c.member_permissions(who, &now, c.head_time)) {
            return false;
        }
        let named = now.keys().chain(then.keys()).filter_map(|s| match s {
            Subject::Member(m) => Some(*m),
            Subject::Role(_) => None,
        });
        let mut people: BTreeSet<PublicKey> = named.collect();
        people.extend(c.members.keys());
        people
            .iter()
            .any(|m| sees(&after, m, &then) && !sees(c, m, &now))
            || after.roles.keys().any(|&role| {
                views(after.lone_role_permissions(role, &then))
                    && !views(c.lone_role_permissions(role, &now))
            })
    })
}

#[test]
fn the_rule_on_hidden_channels_is_what_each_persons_permissions_say() {
    use pb::set_overwrite::Target;
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut below = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let people: Vec<Person> = (0..6).map(|_| Person::new()).collect();
    let (mut judged, mut opened) = (0, 0);
    for _ in 0..12 {
        let mut log = Log::found(&people[0]);
        for person in &people[1..] {
            log.admit(&people[0], person);
        }
        let all = Permissions::MANAGE_CHANNELS | Permissions::MANAGE_ROLES | VIEW;
        let top = log.by(&people[0], role("Top", all)).sequence;
        log.by(&people[0], set_roles(&people[1], &[top]));
        let mut roles = vec![EVERYONE];
        for _ in 0..3 {
            roles.push(log.by(&people[0], role("r", Permissions::NONE)).sequence);
        }
        let categories = [0, 1].map(|_| log.by(&people[0], category("c")).sequence);
        let mut channels = Vec::new();
        for within in [0, categories[0], categories[1]] {
            channels.push(log.by(&people[0], channel("ch", within)).sequence);
        }
        for step in 0..150 {
            if step == 75 {
                log.by(&people[5], PbChange::Leave(pb::Leave {}));
            }
            let bits = [
                Permissions::NONE,
                VIEW,
                Permissions::SEND_MESSAGES,
                Permissions::ADMINISTRATOR,
            ];
            let to = match below(5) {
                n @ 0..3 => Target::Channel(channels[n]),
                n => Target::Category(categories[n - 3]),
            };
            let change = match below(6) {
                0..3 => {
                    let subject = match below(2) {
                        0 => Subject::Role(roles[below(roles.len())]),
                        _ => Subject::Member(people[1 + below(5)].id()),
                    };
                    let (allow, deny) = [
                        (VIEW, Permissions::NONE),
                        (Permissions::NONE, VIEW),
                        (Permissions::NONE, Permissions::NONE),
                        (Permissions::SEND_MESSAGES, Permissions::NONE),
                    ][below(4)];
                    overwrite(to, subject, allow, deny)
                }
                3 => PbChange::EditRole(pb::EditRole {
                    role: roles[below(roles.len())],
                    permissions: Some(bits[below(4)].0),
                    ..Default::default()
                }),
                4 => {
                    let held: Vec<Id> = roles[1..]
                        .iter()
                        .filter(|_| below(2) == 0)
                        .copied()
                        .collect();
                    set_roles(&people[2 + below(3)], &held)
                }
                _ => PbChange::EditChannel(pb::EditChannel {
                    channel: channels[below(3)],
                    category: Some([0, categories[0], categories[1]][below(3)]),
                    synced_with_category: Some(below(2) == 0),
                    ..Default::default()
                }),
            };
            let author = &people[1];
            let checked = log.state.check_hidden(&author.id(), &author.id(), &change);
            let opens = opens_hidden(&log.state, &author.id(), &change);
            assert_eq!(checked.is_err(), opens, "{change:?}");
            judged += 1;
            opened += usize::from(opens);
            let by = [&people[0], author][below(2)];
            let signed = log.next(&by.key, change);
            let mut next = log.state.clone();
            if next.apply(&signed).is_ok() {
                log.state = next;
                log.entries.push(signed);
            }
        }
    }
    assert!(opened > 50 && judged - opened > 500, "{opened} of {judged}");
}

/// The most a check may take where a change moves what 10,000 members see
/// of 480 channels its author doesn't.
#[test]
#[ignore = "a measurement: run it with --release --nocapture"]
fn measure_hidden_channels_with_10_000_members() {
    use pb::set_overwrite::Target;
    let (owner, mallory) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &mallory);
    let manages = Permissions::MANAGE_CHANNELS | Permissions::MANAGE_ROLES | VIEW;
    let keepers = log.by(&owner, role("Keepers", manages)).sequence;
    log.by(&owner, set_roles(&mallory, &[keepers]));
    let roles: Vec<Id> = (0..40)
        .map(|n| log.by(&owner, role(&format!("r{n}"), VIEW)).sequence)
        .collect();
    let mut state = log.state;
    let like = state.members[&mallory.id()].clone();
    for n in 0..10_000usize {
        let mut member = like.clone();
        member.roles = roles
            .iter()
            .enumerate()
            .filter(|(r, _)| (n * 7919 + 13) >> (r % 13) & 1 == 1 && (n + r) % 3 != 0)
            .map(|(_, role)| *role)
            .collect();
        state
            .members
            .insert(SigningKey::generate().public(), member);
    }
    let sets: BTreeSet<_> = state.members.values().map(|m| m.roles.clone()).collect();
    let keys: Vec<PublicKey> = state.members.keys().copied().collect();
    let mut sequence = state.head_sequence;
    let mut make = |state: &mut Community, change| {
        sequence += 1;
        let by = Context {
            author: owner.id(),
            sequence,
            time: state.head_time,
        };
        state.change(&by, change).unwrap();
        sequence
    };
    let none = Permissions::NONE;
    let mut first = 0;
    for n in 0..480 {
        let id = make(&mut state, channel(&format!("c{n}"), 0));
        first = if first == 0 { id } else { first };
        let to = Target::Channel(id);
        make(
            &mut state,
            overwrite(to, Subject::Role(EVERYONE), none, VIEW),
        );
        make(
            &mut state,
            overwrite(to, Subject::Role(keepers), none, VIEW),
        );
        for r in 0..6 {
            let subject = Subject::Role(roles[(n + r * 7) % roles.len()]);
            let (allow, deny) = if r % 2 == 0 {
                (VIEW, none)
            } else {
                (none, VIEW)
            };
            make(&mut state, overwrite(to, subject, allow, deny));
        }
        for m in 0..20 {
            let named = Subject::Member(keys[(n * 211 + m * 31) % keys.len()]);
            if named != Subject::Member(mallory.id()) {
                make(&mut state, overwrite(to, named, VIEW, none));
            }
        }
    }
    println!(
        "{} members, {} sets of roles, {} channels",
        state.members.len(),
        sets.len(),
        state.channels.len()
    );
    let allowed = |role, p: Permissions| {
        PbChange::EditRole(pb::EditRole {
            role,
            permissions: Some(p.0),
            ..Default::default()
        })
    };
    let everyone = state.roles[&EVERYONE].permissions;
    let bob = keys
        .iter()
        .find(|k| **k != mallory.id() && **k != owner.id());
    let given = PbChange::SetMemberRoles(pb::SetMemberRoles {
        member: bob.unwrap().to_vec(),
        roles: roles[..5].to_vec(),
    });
    let view = Subject::Role(EVERYONE);
    for (what, change) in [
        (
            "@everyone loses View",
            allowed(EVERYONE, everyone.minus(VIEW)),
        ),
        (
            "@everyone gets another right",
            allowed(EVERYONE, everyone | Permissions::MANAGE_ROLES),
        ),
        ("a role loses View", allowed(roles[3], none)),
        (
            "a role deleted",
            PbChange::DeleteRole(pb::DeleteRole { role: roles[3] }),
        ),
        ("a member's roles", given),
        (
            "an overwrite",
            overwrite(Target::Channel(first), view, none, none),
        ),
    ] {
        let who = mallory.id();
        let mut slowest = std::time::Duration::ZERO;
        let mut result = Ok(());
        for _ in 0..10 {
            let begun = std::time::Instant::now();
            result = state.check_standing(&who, &who, Some(&change));
            slowest = slowest.max(begun.elapsed());
        }
        println!("{what}: {slowest:?} at most, {result:?}");
    }
}

/// Whoever holds an identity key can sign any version: one that none could
/// follow would keep every later change of that person out.
#[test]
fn a_document_no_changes_lead_to_is_refused_when_made_though_logs_that_took_one_replay() {
    let [owner, bob, carol] = std::array::from_fn(|_| Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.by(&owner, invite(b"carols", 0, 0));
    let update = |version| {
        PbChange::UpdateIdentity(pb::UpdateIdentity {
            document: Some(bob.document_by(&bob.key, version)),
        })
    };
    let joining = |version| {
        PbChange::Join(pb::Join {
            invite_code: b"carols".to_vec(),
            identity_document: Some(carol.document_by(&carol.key, version)),
            ..Default::default()
        })
    };
    let next = Person::new();
    let rotating = |version| {
        let statement = sign_rotation(&bob.recovery, bob.id(), next.id(), 2_000);
        rotate(statement, bob.document_by(&next.key, version))
    };
    let cases = [
        (&bob.key, update(1_000_000), update(u64::MAX)),
        (&carol.key, joining(1_000_000), joining(u64::MAX)),
        (&next.key, rotating(1_000_000), rotating(u64::MAX)),
    ];
    for (author, near, far) in cases {
        let near = log.next(author, near);
        assert_eq!(log.state.check_new(&near), Ok(()));
        let far = log.next(author, far);
        assert_eq!(log.state.check_new(&far), Err(EntryError::VersionLeaps));
        let passed_on = log.state.check_vouched(&far, &owner.id());
        assert_eq!(passed_on, Err(EntryError::VersionLeaps));
        assert!(EntryError::VersionLeaps.is_later_rule());
        let mut older = log.clone();
        older.state.apply(&far).unwrap();
        older.entries.push(far);
        let replayed = Community::replay(&older.entries).unwrap();
        assert_eq!(replayed.head_hash, older.state.head_hash);
    }
}

fn set_timer(seconds: u32) -> PbChange {
    PbChange::SetCommunity(pb::SetCommunity {
        message_timer_seconds: Some(seconds),
        ..Default::default()
    })
}

/// A log holds what a server from before the timer let through: it reads as
/// it does there, but for the timer.
#[test]
fn a_timer_out_of_bounds_is_refused_when_made_and_skipped_in_replay() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    for seconds in [86_400, 31_536_000, 0, 86_400] {
        let signed = log.next(&owner.key, set_timer(seconds));
        assert_eq!(log.state.check_new(&signed), Ok(()));
        log.state.apply(&signed).unwrap();
        log.entries.push(signed);
        assert_eq!(log.state.message_timer, seconds);
    }
    for seconds in [1, 86_399, 31_536_001, u32::MAX] {
        let signed = log.next(&owner.key, set_timer(seconds));
        assert!(log.state.check_new(&signed).is_err(), "{seconds}");
        log.state.apply(&signed).unwrap();
        log.entries.push(signed);
        assert_eq!(log.state.message_timer, 86_400);
    }
    let replayed = Community::replay(&log.entries).unwrap();
    assert_eq!(replayed.head_hash, log.state.head_hash);
    assert_eq!(replayed.message_timer, 86_400);
}

/// Everybody in a group may hold Manage Server, to name it.
#[test]
fn a_groups_owner_sets_its_timer_and_either_person_that_of_a_direct_chat() {
    for (kind, either) in [
        (pb::SpaceKind::Group, false),
        (pb::SpaceKind::Direct, true),
        (pb::SpaceKind::Community, true),
    ] {
        let (owner, bob) = (Person::new(), Person::new());
        let mut log = Log::found_kind(&owner, kind);
        log.admit(&owner, &bob);
        assert!(!log.state.may_set_timer(&bob.id()));
        let signed = log.next(&bob.key, set_timer(86_400));
        assert!(log.state.clone().apply(&signed).is_err());
        let everyone = log.state.roles[&EVERYONE].permissions;
        let edit = PbChange::EditRole(pb::EditRole {
            role: EVERYONE,
            permissions: Some(everyone.union(Permissions::MANAGE_SERVER).0),
            ..Default::default()
        });
        log.by(&owner, edit);
        assert_eq!(log.state.may_set_timer(&bob.id()), either);
        assert!(log.state.may_set_timer(&owner.id()));
        let signed = log.next(&bob.key, set_timer(86_400));
        assert_eq!(log.state.check_new(&signed).is_ok(), either);
        log.state.apply(&signed).unwrap();
        assert_eq!(log.state.message_timer != 0, either);
        log.entries.push(signed);
        let signed = log.next(&owner.key, set_timer(172_800));
        assert_eq!(log.state.check_new(&signed), Ok(()));
        log.state.apply(&signed).unwrap();
        assert_eq!(log.state.message_timer, 172_800);
    }
}

#[test]
fn messages_sent_under_a_timer_may_be_here_until_its_length_after_it_ended() {
    let day = 86_400;
    let owner = Person::new();
    let mut log = Log::found(&owner);
    assert!(!log.state.has_timed_messages(log.time));
    log.by(&owner, set_timer(30 * day));
    assert!(log.state.has_timed_messages(u64::MAX));
    log.by(&owner, set_timer(7 * day));
    let shortened = log.time;
    log.by(&owner, set_timer(0));
    let last = shortened + 30 * u64::from(day);
    assert!(log.state.has_timed_messages(last - 1));
    assert!(!log.state.has_timed_messages(last));
    log.by(&owner, set_timer(0));
    assert!(!log.state.has_timed_messages(last));
}

/// A record from before somebody changed their keys knows them by the
/// changes since, and by nobody else's or a made-up one.
#[test]
fn whoever_changed_their_keys_since_is_told_by_what_their_recovery_key_signed() {
    let (owner, alice, eve) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    log.admit(&owner, &eve);
    let keys: Vec<SigningKey> = (0..3).map(|_| SigningKey::generate()).collect();
    let change = |by: &RecoveryKey, of: &Person, old: PublicKey, new: &SigningKey| {
        let PbChange::RotateIdentity(change) = rotate(
            sign_rotation(by, old, new.public(), log.time),
            of.document_by(new, 1),
        ) else {
            unreachable!()
        };
        change
    };
    let first = change(&alice.recovery, &alice, alice.id(), &keys[0]);
    let second = change(&alice.recovery, &alice, keys[0].public(), &keys[1]);
    let both = [first.clone(), second.clone()];
    let behind = |c: &Community, key: &SigningKey, changes: &[pb::RotateIdentity]| {
        c.member_behind(&key.public(), changes)
    };
    let c = &log.state;
    assert_eq!(behind(c, &keys[0], &both[..1]), Some(alice.id()));
    assert_eq!(behind(c, &keys[1], &both), Some(alice.id()));
    // Not whoever the last isn't to, nor with one missing in between.
    assert_eq!(behind(c, &keys[0], &both), None);
    assert_eq!(behind(c, &keys[2], &both), None);
    assert_eq!(behind(c, &keys[1], &both[1..]), None);
    assert_eq!(behind(c, &keys[1], &[]), None);
    // A thief of her old key has no recovery key of hers; Eve has only her own.
    let stolen = RecoveryKey::from_seed(alice.key.to_seed());
    let thiefs = change(&stolen, &alice, alice.id(), &keys[2]);
    assert_eq!(behind(c, &keys[2], &[thiefs]), None);
    let eves = change(&eve.recovery, &eve, alice.id(), &keys[2]);
    assert_eq!(behind(c, &keys[2], &[eves]), None);
    // Somebody banned gets in under no key.
    let mut banned = log.clone();
    banned.by(&owner, ban(&eve));
    let own = change(&eve.recovery, &eve, eve.id(), &keys[2]);
    assert_eq!(
        behind(&log.state, &keys[2], std::slice::from_ref(&own)),
        Some(eve.id())
    );
    assert_eq!(behind(&banned.state, &keys[2], &[own]), None);

    // A record that holds the first already, and one whose holder took
    // another key instead: the one it doesn't hold counts for nothing.
    let mut after = log.clone();
    after
        .try_key(&keys[0], PbChange::RotateIdentity(first))
        .unwrap();
    assert_eq!(
        behind(&after.state, &keys[1], &both),
        Some(keys[0].public())
    );
    assert_eq!(
        behind(&after.state, &keys[1], &both[1..]),
        Some(keys[0].public())
    );
    let other = change(&alice.recovery, &alice, alice.id(), &keys[2]);
    assert_eq!(behind(&after.state, &keys[2], &[other]), None);
}
