//! What takes the second signature of whoever does it
//! ([`crate::permissions::gives_power`]), and who the deputy is.

use std::time::{Duration, Instant};

use super::super::beginning::beginnings;
use super::*;
use crate::community::Word;

const ADMIN: Permissions = Permissions::ADMINISTRATOR;
const SERVER: Permissions = Permissions::MANAGE_SERVER;
const ROLES: Permissions = Permissions::MANAGE_ROLES;
const KICK: Permissions = Permissions::KICK_MEMBERS;
const THREE: [Permissions; 3] = [ADMIN, SERVER, ROLES];

/// A community with somebody of each kind. The roles from the lowest: `idle`,
/// which nobody has and which may manage roles; `helper`, Hal's; `crew`, which
/// only kicks, and Mo's too; `mods`, Mo's, which manages roles; `quiet`, which
/// may nothing; `admins`, Ada's.
struct Town {
    log: Log,
    owner: Person,
    ada: Person,
    mo: Person,
    hal: Person,
    bob: Person,
    bot: BotKeys,
    idle: Id,
    helper: Id,
    crew: Id,
    mods: Id,
    quiet: Id,
    admins: Id,
    room: Id,
    group: Id,
}

fn move_to(role: Id, position: u32) -> PbChange {
    PbChange::MoveRole(pb::MoveRole { role, position })
}

fn may(role: Id, permissions: Permissions) -> PbChange {
    PbChange::EditRole(pb::EditRole {
        role,
        permissions: Some(permissions.0),
        ..Default::default()
    })
}

impl Town {
    fn new() -> Self {
        let [owner, ada, mo, hal, bob] = [(); 5].map(|()| Person::new());
        let bot = BotKeys::new();
        let mut log = Log::found(&owner);
        for who in [&ada, &mo, &hal, &bob] {
            log.admit(&owner, who);
        }
        let mut makes = |change| log.by(&owner, change).sequence;
        // Each new one starts just above @everyone.
        let admins = makes(role("Admins", ADMIN));
        let quiet = makes(role("Quiet", Permissions::NONE));
        let mods = makes(role("Mods", ROLES.union(KICK)));
        let crew = makes(role("Crew", KICK));
        let helper = makes(role("Helper", KICK));
        let idle = makes(role("Idle", ROLES));
        let group = makes(category("rooms"));
        let room = makes(channel("room", group));
        makes(set_roles(&ada, &[admins]));
        makes(set_roles(&mo, &[mods, crew]));
        makes(set_roles(&hal, &[helper]));
        makes(add_bot(&bot, vec![grant(room, VIEW)]));
        makes(invite(b"open", 0, 0));
        assert_eq!(
            log.state.role_order,
            [EVERYONE, idle, helper, crew, mods, quiet, admins]
        );
        Self {
            log,
            owner,
            ada,
            mo,
            hal,
            bob,
            bot,
            idle,
            helper,
            crew,
            mods,
            quiet,
            admins,
            room,
            group,
        }
    }

    fn says_anew(&self) -> PbChange {
        let lost = &self.log.entries[3..4];
        PbChange::NewBeginning(beginnings(2, lost).remove(0))
    }
}

/// Every kind of change, each named, so that none is forgotten here.
fn kind(change: &PbChange) -> &'static str {
    match change {
        PbChange::Found(_) => "found",
        PbChange::SetCommunity(_) => "set_community",
        PbChange::CreateCategory(_) => "create_category",
        PbChange::EditCategory(_) => "edit_category",
        PbChange::DeleteCategory(_) => "delete_category",
        PbChange::CreateChannel(_) => "create_channel",
        PbChange::EditChannel(_) => "edit_channel",
        PbChange::DeleteChannel(_) => "delete_channel",
        PbChange::CreateRole(_) => "create_role",
        PbChange::EditRole(_) => "edit_role",
        PbChange::DeleteRole(_) => "delete_role",
        PbChange::MoveRole(_) => "move_role",
        PbChange::SetMemberRoles(_) => "set_member_roles",
        PbChange::SetOverwrite(_) => "set_overwrite",
        PbChange::CreateInvite(_) => "create_invite",
        PbChange::RevokeInvite(_) => "revoke_invite",
        PbChange::Join(_) => "join",
        PbChange::Leave(_) => "leave",
        PbChange::Kick(_) => "kick",
        PbChange::Ban(_) => "ban",
        PbChange::Unban(_) => "unban",
        PbChange::Timeout(_) => "timeout",
        PbChange::SetNickname(_) => "set_nickname",
        PbChange::DeleteMessage(_) => "delete_message",
        PbChange::TakeOver(_) => "take_over",
        PbChange::Deputy(_) => "deputy",
        PbChange::NewAddress(_) => "new_address",
        PbChange::NewBeginning(_) => "new_beginning",
        PbChange::Account(_) => "account",
        PbChange::AddBot(_) => "add_bot",
        PbChange::EditBot(_) => "edit_bot",
        PbChange::RemoveBot(_) => "remove_bot",
        // Of masks alone, which have no power over accounts.
        PbChange::MaskDevices(_)
        | PbChange::HubMove(_)
        | PbChange::ReplicaSet(_)
        | PbChange::LostBranch(_)
        | PbChange::CreateWebhook(_)
        | PbChange::RotateWebhook(_)
        | PbChange::DeleteWebhook(_) => "no log takes it, or it does nothing",
    }
}

const KINDS: usize = 32;

/// Without a second signature `change` is refused, and nothing comes of it;
/// with either of the author's two it counts.
fn is_grave(log: &Log, author: &Person, change: &PbChange) -> bool {
    let before = format!("{:?}", log.state);
    let mut plain = log.clone();
    let grave = match plain.try_with(author, None, change.clone()) {
        Ok(_) => false,
        Err(EntryError::NeedsSecond) => {
            assert_eq!(format!("{:?}", plain.state), before, "{change:?}");
            true
        }
        Err(e) => panic!("{change:?}: {e}"),
    };
    let asks = log.state.needs_second(&author.id(), change, log.time + 10);
    assert_eq!(asks, grave, "{change:?}");
    for way in [&author.password, &author.recovery.signing_key()] {
        let mut twice = log.clone();
        twice.try_with(author, Some(way), change.clone()).unwrap();
        Community::replay(&twice.entries).unwrap();
    }
    grave
}

/// Whatever `change` does or fails at, it can be taken back as though it had
/// never been.
fn comes_back(log: &Log, author: &Person, change: &PbChange) {
    let mut state = log.state.clone();
    let (before, was) = (format!("{state:?}"), state.begin());
    let time = log.time + 10;
    let context = Context {
        author: author.id(),
        device: author.device.public(),
        sequence: state.head_sequence + 1,
        time,
        approver: Some(author.password.public()),
        brings: state.brings(&author.id(), change, time).unwrap_or(None),
    };
    let _ = state.change(&context, change.clone());
    state.undo(was);
    assert_eq!(format!("{state:?}"), before, "{change:?}");
}

#[test]
fn gives_power_says_of_every_kind_of_entry_whether_it_does() {
    use pb::set_overwrite::Target;
    let t = Town::new();
    let (owner, room) = (&t.owner, t.room);
    let none = Permissions::NONE;
    let everyone = t.log.state.roles[&EVERYONE].permissions;
    let edit = |edit: pb::EditRole| PbChange::EditRole(edit);
    let set = |set: pb::SetCommunity| PbChange::SetCommunity(set);
    let mut offered = t.log.clone();
    offered.by(owner, offer(t.bob.id()));
    let mut deputised = t.log.clone();
    deputised.by(owner, deputy(Some(t.hal.id())));
    const NEW: &str = "chat.new.example";
    let key = SigningKey::from_seed(&[3; 32]).public();
    let moves = |to: &str| new_address(to, &key);
    let mut moving = t.log.clone();
    moving.by(owner, moves(NEW));
    let mut banned = t.log.clone();
    banned.by(owner, ban(&t.bob));
    let mut renewed = t.ada.clone();
    renewed.renew(&[]);
    let joins = Person::new();
    let bot = t.bot.person.id().to_vec();
    let all: Vec<(&str, &Log, &Person, PbChange, bool)> = vec![
        // Roles.
        ("a role that kicks", &t.log, owner, role("New", KICK), false),
        (
            "a role that administers",
            &t.log,
            owner,
            role("New", ADMIN),
            true,
        ),
        (
            "a role that manages the server",
            &t.log,
            &t.ada,
            role("New", SERVER),
            true,
        ),
        (
            "a role that manages roles",
            &t.log,
            &t.mo,
            role("New", ROLES),
            true,
        ),
        (
            "its name",
            &t.log,
            owner,
            edit(pb::EditRole {
                role: t.admins,
                name: Some("Heads".into()),
                ..Default::default()
            }),
            false,
        ),
        (
            "the same rights",
            &t.log,
            owner,
            may(t.mods, ROLES.union(KICK)),
            false,
        ),
        (
            "more, of no weight",
            &t.log,
            owner,
            may(t.mods, ROLES.union(KICK).union(VIEW)),
            false,
        ),
        (
            "one of the three to one nobody has",
            &t.log,
            owner,
            may(t.quiet, SERVER),
            true,
        ),
        (
            "another of the three",
            &t.log,
            owner,
            may(t.mods, SERVER),
            true,
        ),
        (
            "all in place of one",
            &t.log,
            owner,
            may(t.mods, ADMIN),
            true,
        ),
        (
            "one in place of all",
            &t.log,
            owner,
            may(t.admins, ROLES),
            false,
        ),
        (
            "all named beside all",
            &t.log,
            owner,
            may(t.admins, Permissions::ALL),
            false,
        ),
        (
            "one to everybody",
            &t.log,
            owner,
            may(EVERYONE, everyone.union(ROLES)),
            true,
        ),
        ("none", &t.log, owner, may(t.admins, none), false),
        (
            "a role goes",
            &t.log,
            owner,
            PbChange::DeleteRole(pb::DeleteRole { role: t.quiet }),
            false,
        ),
        // Where they stand.
        (
            "one with power rises",
            &t.log,
            owner,
            move_to(t.mods, 5),
            true,
        ),
        (
            "another sinks below it",
            &t.log,
            owner,
            move_to(t.quiet, 1),
            true,
        ),
        (
            "one with power sinks below one without",
            &t.log,
            owner,
            move_to(t.admins, 5),
            false,
        ),
        (
            "one sinks below its holder's other",
            &t.log,
            owner,
            move_to(t.mods, 3),
            true,
        ),
        (
            "one with power sinks, and so another rises",
            &t.log,
            owner,
            move_to(t.admins, 1),
            true,
        ),
        (
            "one without, whom nobody with any has",
            &t.log,
            owner,
            move_to(t.helper, 1),
            false,
        ),
        (
            "one that nobody has",
            &t.log,
            owner,
            move_to(t.idle, 6),
            false,
        ),
        (
            "one without, above its holder's",
            &t.log,
            owner,
            move_to(t.crew, 5),
            true,
        ),
        (
            "one without, below its holder's",
            &t.log,
            owner,
            move_to(t.crew, 2),
            false,
        ),
        // Who has them.
        (
            "one of no weight",
            &t.log,
            owner,
            set_roles(&t.bob, &[t.crew]),
            false,
        ),
        (
            "one that administers",
            &t.log,
            owner,
            set_roles(&t.bob, &[t.admins]),
            true,
        ),
        (
            "one that manages roles",
            &t.log,
            &t.ada,
            set_roles(&t.bob, &[t.idle]),
            true,
        ),
        (
            "another to who has as much",
            &t.log,
            owner,
            set_roles(&t.ada, &[t.admins, t.mods]),
            false,
        ),
        (
            "one higher to who has power",
            &t.log,
            owner,
            set_roles(&t.mo, &[t.mods, t.crew, t.quiet]),
            true,
        ),
        ("fewer", &t.log, owner, set_roles(&t.mo, &[]), false),
        (
            "the owner's own",
            &t.log,
            owner,
            set_roles(owner, &[t.admins]),
            false,
        ),
        // Whose it is.
        ("an offer", &t.log, owner, offer(t.bob.id()), true),
        (
            "an offer to another",
            &offered,
            owner,
            offer(t.hal.id()),
            true,
        ),
        ("the same again", &offered, owner, offer(t.bob.id()), true),
        ("an offer taken back", &offered, owner, take_back(), false),
        ("taking it over", &offered, &t.bob, take_over(owner), false),
        (
            "the one offered it goes",
            &offered,
            owner,
            kick(&t.bob),
            false,
        ),
        ("a deputy", &t.log, owner, deputy(Some(t.hal.id())), true),
        ("another", &deputised, owner, deputy(Some(t.bob.id())), true),
        ("none any more", &deputised, owner, deputy(None), true),
        (
            "the deputy goes",
            &deputised,
            &t.hal,
            PbChange::Leave(pb::Leave {}),
            false,
        ),
        (
            "the deputy is banned",
            &deputised,
            &t.ada,
            ban(&t.hal),
            false,
        ),
        ("another address", &t.log, owner, moves(NEW), true),
        (
            "one more",
            &moving,
            owner,
            moves("chat.third.example"),
            true,
        ),
        ("the server stays", &moving, owner, moves(""), true),
        ("a new beginning", &t.log, owner, t.says_anew(), true),
        ("one by the deputy", &deputised, &t.hal, t.says_anew(), true),
        // Whoever comes, goes or is held back.
        (
            "a name",
            &t.log,
            &t.ada,
            set(pb::SetCommunity {
                name: Some("Town".into()),
                ..Default::default()
            }),
            false,
        ),
        (
            "anybody may join",
            &t.log,
            &t.ada,
            set(pb::SetCommunity {
                join_policy: Some(pb::JoinPolicy::Open as i32),
                ..Default::default()
            }),
            false,
        ),
        ("an invite", &t.log, owner, invite(b"new", 0, 0), false),
        (
            "an invite's end",
            &t.log,
            owner,
            PbChange::RevokeInvite(pb::RevokeInvite {
                code_hash: invite_code_hash(b"open").to_vec(),
            }),
            false,
        ),
        (
            "somebody joins",
            &t.log,
            &joins,
            join(&joins, b"open"),
            false,
        ),
        (
            "somebody leaves",
            &t.log,
            &t.ada,
            PbChange::Leave(pb::Leave {}),
            false,
        ),
        (
            "an administrator is out",
            &t.log,
            owner,
            kick(&t.ada),
            false,
        ),
        ("a ban", &t.log, owner, ban(&t.ada), false),
        (
            "its end",
            &banned,
            owner,
            PbChange::Unban(pb::Unban {
                member: t.bob.id().to_vec(),
            }),
            false,
        ),
        (
            "a time-out",
            &t.log,
            owner,
            time_out(&t.ada, 9_000_000),
            false,
        ),
        (
            "a nickname",
            &t.log,
            owner,
            PbChange::SetNickname(pb::SetNickname {
                member: t.bob.id().to_vec(),
                nickname: "Bobby".into(),
                ..Default::default()
            }),
            false,
        ),
        ("a new password", &t.log, &t.ada, steps(&renewed, 1), false),
        (
            "a bot",
            &t.log,
            owner,
            add_bot(&BotKeys::new(), vec![grant(room, VIEW)]),
            false,
        ),
        (
            "its grants",
            &t.log,
            owner,
            PbChange::EditBot(pb::EditBot {
                bot,
                grants: vec![grant(room, VIEW.union(Permissions::SEND_MESSAGES))],
                card: None,
            }),
            false,
        ),
        ("no bot", &t.log, owner, remove_bot(&t.bot), false),
        // Rooms.
        ("a category", &t.log, owner, category("more"), false),
        (
            "a category's name",
            &t.log,
            owner,
            PbChange::EditCategory(pb::EditCategory {
                category: t.group,
                name: Some("less".into()),
                ..Default::default()
            }),
            false,
        ),
        (
            "no category",
            &t.log,
            owner,
            PbChange::DeleteCategory(pb::DeleteCategory { category: t.group }),
            false,
        ),
        ("a channel", &t.log, owner, channel("new", 0), false),
        (
            "a channel's place",
            &t.log,
            owner,
            PbChange::EditChannel(pb::EditChannel {
                channel: room,
                category: Some(0),
                ..Default::default()
            }),
            false,
        ),
        (
            "no channel",
            &t.log,
            owner,
            PbChange::DeleteChannel(pb::DeleteChannel { channel: room }),
            false,
        ),
        (
            "all that a channel's settings can allow",
            &t.log,
            owner,
            overwrite(
                Target::Channel(room),
                Subject::Member(t.bob.id()),
                Permissions::CHANNEL,
                none,
            ),
            false,
        ),
        (
            "a message's end",
            &t.log,
            owner,
            PbChange::DeleteMessage(pb::DeleteMessage {
                channel: room,
                message_id: 5u64.to_be_bytes().to_vec(),
            }),
            false,
        ),
    ];
    let mut kinds = BTreeSet::from(["found"]);
    for (what, log, author, change, grave) in &all {
        comes_back(log, author, change);
        // The entry `steps(&renewed)` is signed by ways that it replaces.
        if let PbChange::Account(_) = change {
            let mut log = (*log).clone();
            log.try_with(author, None, change.clone()).unwrap();
        } else {
            assert_eq!(is_grave(log, author, change), *grave, "{what}");
        }
        kinds.insert(kind(change));
    }
    assert_eq!(kinds.len(), KINDS, "{kinds:?}");
}

/// No overwrite holds one of the three rights, whoever signs it how often.
#[test]
fn gives_power_by_no_overwrite_at_all() {
    use pb::set_overwrite::Target;
    let t = Town::new();
    for right in THREE {
        for target in [Target::Channel(t.room), Target::Category(t.group)] {
            for whose in [Subject::Role(EVERYONE), Subject::Member(t.bob.id())] {
                let change = overwrite(target, whose, right, Permissions::NONE);
                let way = Some(&t.owner.password);
                let refused = t.log.clone().try_with(&t.owner, way, change);
                assert!(matches!(refused, Err(EntryError::Invalid(_))));
                // Were one to, the function would say so.
                let mut after = t.log.state.clone();
                let was = after.begin();
                let set = Overwrite {
                    allow: right,
                    deny: Permissions::NONE,
                };
                let rooms = &mut after.categories.get_mut(&t.group).unwrap().overwrites;
                rooms.insert(whose, set);
                assert!(after.gave_power(&was));
            }
        }
    }
}

/// Whoever would come in with roles is compared with what everybody had.
#[test]
fn gives_power_to_somebody_new_where_they_have_more_than_everybody() {
    let t = Town::new();
    let mut log = t.log.clone();
    let new = Person::new();
    log.by(&new, join(&new, b"open"));
    for (role, more) in [(t.crew, false), (t.idle, true), (t.admins, true)] {
        let mut comes = log.state.members[&new.id()].clone();
        comes.roles = [role].into();
        let mut after = t.log.state.clone();
        let was = after.begin();
        after.members.insert(new.id(), comes);
        assert_eq!(after.gave_power(&was), more);
    }
}

#[test]
fn a_community_is_founded_and_a_conversation_left_by_one_signature() {
    let [owner, bob, carol] = [(); 3].map(|()| Person::new());
    Log::found(&owner);
    let mut log = Log::found_kind(&owner, pb::SpaceKind::Group);
    for who in [&bob, &carol] {
        log.by(&owner, invite_for(who.id().as_bytes(), who));
        log.by(who, join(who, who.id().as_bytes()));
    }
    log.try_with(&owner, None, PbChange::Leave(pb::Leave {}))
        .unwrap();
    assert_eq!(log.state.owner, bob.id());
}

#[test]
fn grave_needs_second_by_a_way_of_the_author_at_that_place() {
    let t = Town::new();
    let change = || set_roles(&t.bob, &[t.admins]);
    let tries = |log: &Log, author: &Person, way: Option<&SigningKey>| {
        let mut log = log.clone();
        log.try_with(author, way, change()).map(|_| ())
    };
    let (owner, recovery) = (&t.owner, t.owner.recovery.signing_key());
    assert_eq!(tries(&t.log, owner, None), Err(EntryError::NeedsSecond));
    for way in [&owner.password, &recovery] {
        tries(&t.log, owner, Some(way)).unwrap();
    }
    for way in [
        &owner.device,
        &t.ada.password,
        &t.ada.recovery.signing_key(),
        &SigningKey::generate(),
    ] {
        assert_eq!(tries(&t.log, owner, Some(way)), Err(EntryError::NotAWay));
    }

    // The signature is over this entry, by the key it names.
    let log = t.log.clone();
    let good = log
        .clone()
        .next_with(owner.signer(), Some(&owner.password), change());
    let bare = log.clone().next_with(owner.signer(), None, change());
    let other = {
        let way = Some(&owner.password);
        log.clone().next_with(owner.signer(), way, channel("x", 0))
    };
    let taking = |second: Vec<u8>, of: &Signed| Signed {
        second,
        ..of.clone()
    };
    for (what, signed) in [
        ("taken off", taking(Vec::new(), &good)),
        ("half", taking(good.second[..32].to_vec(), &good)),
        ("another entry's", taking(other.second.clone(), &good)),
        ("the first one again", taking(good.signature.clone(), &good)),
        ("where none is named", taking(good.second.clone(), &bare)),
    ] {
        let refused = log.state.clone().apply(&signed).unwrap_err();
        assert_eq!(refused, EntryError::BadSignature, "{what}");
    }

    // Nor for another community.
    let elsewhere = sign_approved(
        owner.signer(),
        Some((&owner.password, &[9; 32])),
        log.state.head_sequence + 1,
        Some(log.state.head_hash),
        log.time,
        change(),
        None,
    );
    let refused = log.state.clone().apply(&elsewhere).unwrap_err();
    assert!(matches!(refused, EntryError::Invalid(_)), "{refused}");

    // A new password counts from its step on, and the old one no more; a
    // recovery key that the password brought waits.
    let (mut later, new) = (owner.clone(), RecoveryKey::generate());
    later.at = log.time;
    let way = SigningKey::from_seed(&owner.password.to_seed());
    let step = later.renew_by(&way, |draft| draft.recovery(&new.signing_key()));
    let mut log = log;
    log.by(owner, account(&later, vec![step]));
    let now = |log: &Log, way: &SigningKey| tries(log, owner, Some(way));
    assert_eq!(now(&log, &owner.password), Err(EntryError::NotAWay));
    now(&log, &later.password).unwrap();
    now(&log, &recovery).unwrap();
    assert_eq!(now(&log, &new.signing_key()), Err(EntryError::NotAWay));
    log.time += moose_identity::chain::WAIT;
    now(&log, &new.signing_key()).unwrap();
    assert_eq!(now(&log, &recovery), Err(EntryError::NotAWay));
}

/// The log went back to an older state, and its entries are given back: each
/// counts by what its author's password was where it stands, whatever it is now.
#[test]
fn grave_needs_second_as_it_was_when_an_entry_is_given_back() {
    let t = Town::new();
    let (mut log, both) = (t.log.clone(), t.log.entries.len());
    log.by(&t.owner, set_roles(&t.bob, &[t.admins]));
    let mut later = t.owner.clone();
    let had = later.state.steps().len();
    later.renew(&[]);
    log.by(&t.owner, steps(&later, had));
    log.by(&later, set_roles(&t.hal, &[t.admins]));
    let mut restored = t.log.state.clone();
    for signed in &log.entries[both..] {
        restored.check_relayed(signed, &t.ada.id()).unwrap();
        restored.apply(signed).unwrap();
    }
    assert_eq!(restored.head_hash, log.state.head_hash);
    // Without the step between, the last one is by a password unknown there.
    let mut early = t.log.clone();
    early.by(&t.owner, channel("x", 0));
    early.by(&t.owner, channel("y", 0));
    let way = Some(&later.password);
    let refused = early.try_with(&t.owner, way, set_roles(&t.hal, &[t.admins]));
    assert_eq!(refused.unwrap_err(), EntryError::NotAWay);
}

/// Each of these gives power in two steps of which neither alone seems to.
#[test]
fn grave_needs_second_in_one_of_two_steps_at_least() {
    let t = Town::new();
    let owner = &t.owner;
    let pairs: Vec<(&str, [PbChange; 2])> = vec![
        (
            "an empty role rises, then somebody gets it",
            [move_to(t.idle, 5), set_roles(&t.bob, &[t.idle])],
        ),
        (
            "the same, to who has as much already",
            [
                move_to(t.idle, 5),
                set_roles(&t.mo, &[t.mods, t.crew, t.idle]),
            ],
        ),
        (
            "a role without rights rises, then who has power gets it",
            [
                move_to(t.helper, 5),
                set_roles(&t.mo, &[t.mods, t.crew, t.helper]),
            ],
        ),
        (
            "somebody gets a role, then it gets rights",
            [set_roles(&t.bob, &[t.quiet]), may(t.quiet, ROLES)],
        ),
        (
            "a role gets rights, then somebody gets it",
            [may(t.quiet, ADMIN), set_roles(&t.bob, &[t.quiet])],
        ),
        (
            "a role loses them for a moment",
            [may(t.mods, KICK), may(t.mods, KICK.union(ROLES))],
        ),
        (
            "a role is free of holders for a moment",
            [
                set_roles(&t.mo, &[t.crew]),
                set_roles(&t.mo, &[t.crew, t.mods]),
            ],
        ),
        (
            "one is out, and their role rises",
            [kick(&t.mo), set_roles(&t.bob, &[t.mods])],
        ),
    ];
    for (what, [first, second]) in pairs {
        let mut log = t.log.clone();
        let first = log.try_with(owner, None, first);
        let second = log.try_with(owner, None, second);
        let refused =
            |done: Result<Applied, EntryError>| matches!(done, Err(EntryError::NeedsSecond));
        assert!(refused(first) || refused(second), "{what}");
    }
}

/// Which of the three rights `who` has, and how many roles are below them
/// where they have any. By what the community lets them do, not by what
/// [`gives_power`] compares.
fn power(c: &Community, who: &PublicKey) -> (Permissions, BTreeSet<Id>) {
    let held = c.base_permissions(who);
    let mut rights = Permissions::NONE;
    for right in THREE.into_iter().filter(|right| held.contains(*right)) {
        rights = rights.union(right);
    }
    if held.contains(ADMIN) {
        rights = ADMIN.union(SERVER).union(ROLES);
    }
    let rank = c.rank(who).min(c.role_order.len());
    let below = { c.role_order[..rank].iter().copied() };
    (rights, below.filter(|_| !rights.is_empty()).collect())
}

/// Whether anybody has more power in `after` than in `before`.
fn somebody_gained(before: &Community, after: &Community) -> Option<String> {
    for who in after
        .members
        .keys()
        .filter(|who| !before.acts_as_owner(who))
    {
        let (mut had, above) = power(before, who);
        if !before.is_member(who) {
            let everyone = before.roles[&EVERYONE].permissions;
            had = match everyone.contains(ADMIN) {
                true => ADMIN.union(SERVER).union(ROLES),
                false => everyone,
            };
        }
        let (has, now) = power(after, who);
        let handed = after.acts_as_owner(who) && before.offered_to == Some(*who);
        let mut risen = now.iter().filter(|id| before.roles.contains_key(id));
        if !handed && (!has.minus(had).is_empty() || risen.any(|id| !above.contains(id))) {
            return Some(format!("{who:?}"));
        }
    }
    for (id, role) in &after.roles {
        let had = { before.roles.get(id) }.map_or(Permissions::NONE, |r| r.permissions);
        let gained = |right| role.permissions.contains(right) && !had.contains(right);
        if !had.contains(ADMIN) && THREE.into_iter().any(gained) {
            return Some(format!("role {id}"));
        }
    }
    let named = |c: &Community| (c.offered_to.zip(Some(c.offer_changed)), c.begun().len());
    let (was, is) = (named(before), named(after));
    let handed = before.offered_to == Some(after.owner);
    if after.owner != before.owner && !handed {
        return Some("another owner".into());
    }
    if is.0.is_some() && is.0 != was.0 {
        return Some("an offer".into());
    }
    if after.new_address != before.new_address {
        return Some("another address".into());
    }
    if is.1 > was.1 {
        return Some("a new beginning".into());
    }
    let deputy_goes = before.deputy.is_some_and(|who| !after.is_member(&who));
    if after.deputy != before.deputy && !(after.deputy.is_none() && (handed || deputy_goes)) {
        return Some("another deputy".into());
    }
    None
}

/// Numbers that look like chance, the same ones for each `seed`.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }

    fn of<'a, T>(&mut self, all: &'a [T]) -> &'a T {
        &all[self.below(all.len())]
    }

    fn rights(&mut self) -> Permissions {
        let mut rights = Permissions::NONE;
        for _ in 0..self.below(3) {
            let (right, _) = *self.of(Permissions::NAMED);
            let right = if self.below(2) == 0 {
                *self.of(&THREE)
            } else {
                right
            };
            rights = rights.union(right);
        }
        rights
    }
}

/// Any change at all, of whatever makes sense in `log` or hardly.
fn any_change(dice: &mut Dice, t: &Town, log: &Log, people: &[&Person]) -> PbChange {
    use pb::set_overwrite::Target;
    let roles: Vec<Id> = log.state.roles.keys().copied().collect();
    let places = u32::try_from(log.state.role_order.len()).unwrap() + 1;
    let who = *dice.of(people);
    let some = |dice: &mut Dice| -> Vec<Id> {
        let n = dice.below(4);
        let held = log.state.members.get(&who.id()).map(|m| m.roles.clone());
        let held = held.into_iter().flatten().filter(|_| dice.below(3) > 0);
        let held: Vec<Id> = held.collect();
        let more = (0..n)
            .map(|_| *dice.of(&roles))
            .filter(|id| *id != EVERYONE);
        held.into_iter().chain(more).collect()
    };
    match dice.below(24) {
        0 | 1 => role("New", dice.rights()),
        2..=4 => may(*dice.of(&roles), dice.rights()),
        5 => PbChange::DeleteRole(pb::DeleteRole {
            role: *dice.of(&roles),
        }),
        6..=8 => move_to(
            *dice.of(&roles),
            u32::try_from(dice.below(places as usize)).unwrap(),
        ),
        9..=13 => set_roles(who, &some(dice)),
        14 => {
            let whose = match dice.below(2) {
                0 => Subject::Role(*dice.of(&roles)),
                _ => Subject::Member(who.id()),
            };
            let target = match dice.below(2) {
                0 => Target::Channel(t.room),
                _ => Target::Category(t.group),
            };
            overwrite(target, whose, dice.rights(), Permissions::NONE)
        }
        15 => offer(who.id()),
        16 => {
            let from = dice.of(people);
            take_over(from)
        }
        17 => deputy((dice.below(3) > 0).then(|| who.id())),
        18 => t.says_anew(),
        19 => kick(who),
        20 => PbChange::Leave(pb::Leave {}),
        21 => join(who, b"open"),
        22 => take_back(),
        _ => time_out(who, log.time + 15),
    }
}

/// Whatever is tried in whatever order: no entry without a second signature
/// gives anybody power, and the log is as it was where one is refused. Between
/// them the owners do by theirs what they like.
#[test]
fn gives_power_to_nobody_without_a_second_signature_in_a_random_search() {
    let t = Town::new();
    let people = [&t.owner, &t.ada, &t.mo, &t.hal, &t.bob];
    let until = Instant::now() + Duration::from_secs(5);
    let (mut taken, mut refused, mut approved) = (0, 0, 0);
    let mut seed = 1;
    while seed <= 20 || Instant::now() < until {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15 ^ (seed * 0x1_0001));
        let mut log = t.log.clone();
        for step in 0..60 {
            let change = any_change(&mut dice, &t, &log, &people);
            let author = match dice.below(2) {
                0 => people.iter().find(|p| p.id() == log.state.owner).unwrap(),
                _ => *dice.of(&people),
            };
            comes_back(&log, author, &change);
            let before = log.state.clone();
            let way = (dice.below(4) == 0).then_some(&author.password);
            let said = format!("seed {seed}, step {step}: {change:?}");
            match log.try_with(author, way, change) {
                Ok(_) if way.is_some() => approved += 1,
                Ok(_) => {
                    taken += 1;
                    let gained = somebody_gained(&before, &log.state);
                    assert_eq!(gained, None, "{said}");
                }
                Err(e) => {
                    refused += i32::from(e == EntryError::NeedsSecond);
                    let (was, is) = (format!("{before:?}"), format!("{:?}", log.state));
                    assert_eq!(was, is, "{said}");
                }
            }
        }
        seed += 1;
    }
    println!("{seed} runs: {taken} taken, {refused} refused, {approved} by a second signature");
    assert!(taken > 100 && refused > 100 && approved > 100);
}

// -- The deputy -------------------------------------------------------------

/// A town whose server was put back to before Ada was banned, with Hal as the
/// deputy in both records.
fn with_deputy() -> (Town, Log, Log) {
    let mut t = Town::new();
    t.log.by(&t.owner, deputy(Some(t.hal.id())));
    let (mut here, mut there) = (t.log.clone(), t.log.clone());
    here.by(&t.owner, ban(&t.ada));
    there.by(&t.ada, channel("still here", 0));
    (t, here, there)
}

fn says(base: &Log, here: &Log) -> Vec<PbChange> {
    let lost = after_fork(here, base);
    let all = beginnings(base.state.head_sequence, &lost).into_iter();
    all.map(PbChange::NewBeginning).collect()
}

fn word(base: &Log, here: &Log, there: &Log) -> Word {
    here.state.word_on(&there.state, &after_fork(there, base))
}

#[test]
fn deputy_signs_only_new_beginnings() {
    let (t, here, mut there) = with_deputy();
    let hal = &t.hal;
    // Nothing that Hal's roles don't let them do.
    for change in [
        offer(hal.id()),
        deputy(Some(t.bob.id())),
        deputy(None),
        take_back(),
        take_over(&t.owner),
        role("Mine", ADMIN),
        set_roles(hal, &[t.admins]),
        move_to(t.helper, 6),
        ban(&t.ada),
        kick(&t.owner),
        channel("mine", 0),
        set_level(pb::VerificationLevel::Wait),
    ] {
        let tried = there
            .clone()
            .try_with(hal, Some(&hal.password), change.clone());
        assert!(tried.is_err(), "{change:?}");
    }
    assert_eq!(there.state.base_permissions(&hal.id()), {
        let mut plain = there.state.clone();
        plain.deputy = None;
        plain.base_permissions(&hal.id())
    });

    // That they do by their own second signature, and each app follows it.
    for change in says(&t.log, &here) {
        for way in [None, Some(&t.owner.password), Some(&hal.device)] {
            assert!(there.clone().try_with(hal, way, change.clone()).is_err());
        }
        assert!(there.clone().try_by(&t.mo, change.clone()).is_err());
        there.by(hal, change);
    }
    assert!(matches!(word(&t.log, &here, &there), Word::Counts(begun) if begun.by == hal.id()));
}

/// An app that knows that somebody is the deputy no more, or never was, follows
/// them nowhere, though the server's record says they are.
#[test]
fn deputy_by_an_old_record_begins_nothing_anew() {
    let (t, mut here, mut there) = with_deputy();
    here.by(&t.owner, deputy(None));
    for change in says(&t.log, &here) {
        there.by(&t.hal, change);
    }
    let not = |who: &Person| Word::NotTheOwner(who.id());
    assert_eq!(word(&t.log, &here, &there), not(&t.hal));

    // Nor by a password that they changed since, or that isn't theirs.
    let (t, mut here, there) = with_deputy();
    let mut later = t.hal.clone();
    let had = later.state.steps().len();
    later.renew(&[]);
    here.by(&t.hal, steps(&later, had));
    let (mut by_old, mut by_new) = (there.clone(), there);
    for change in says(&t.log, &here) {
        by_old.by(&t.hal, change);
    }
    assert_eq!(word(&t.log, &here, &by_old), not(&t.hal));
    by_new.by(&t.hal, steps(&later, had));
    for change in says(&t.log, &here) {
        by_new.by(&later, change);
    }
    assert!(matches!(word(&t.log, &here, &by_new), Word::Counts(_)));
}

/// Hal was named after the state that the server was put back to: the entry that
/// named them shows it.
#[test]
fn deputy_named_in_what_was_lost_shows_it() {
    let t = Town::new();
    let base = t.log.clone();
    let mut here = base.clone();
    here.by(&t.owner, ban(&t.ada));
    let early = here.clone();
    here.by(&t.owner, deputy(Some(t.hal.id())));
    let lost = after_fork(&here, &base);
    let shows = here.state.deputy_since(&t.hal.id(), &lost).unwrap();
    assert_eq!(here.state.deputy_since(&t.bob.id(), &lost), None);
    let shown = |shows: pb::OwnerSince| {
        let PbChange::NewBeginning(first) = says(&base, &here).remove(0) else {
            unreachable!()
        };
        PbChange::NewBeginning(pb::NewBeginning {
            known_after: 0,
            known: Vec::new(),
            owner_since: Some(shows),
            ..first
        })
    };
    let mut there = base.clone();
    assert!(
        there
            .clone()
            .try_by(&t.hal, says(&base, &here).remove(0))
            .is_err()
    );
    let unapproved = there.try_with(&t.hal, None, shown(shows.clone()));
    assert_eq!(unapproved.unwrap_err(), EntryError::NeedsSecond);
    for other in [&t.bob, &t.ada, &t.owner] {
        assert!(there.try_by(other, shown(shows.clone())).is_err());
    }
    // One that only the owner's device signed, or somebody else.
    for (who, way) in [
        (&t.owner, None),
        (&t.owner, Some(&t.ada.password)),
        (&t.ada, Some(&t.ada.password)),
    ] {
        let mut made = base.clone();
        let forged = made.next_with(who.signer(), way, deputy(Some(t.hal.id())));
        let forged = pb::OwnerSince {
            offer: Some(forged),
            taken: None,
        };
        assert!(there.try_by(&t.hal, shown(forged)).is_err());
    }
    there.by(&t.hal, shown(shows.clone()));
    assert_eq!(
        (there.state.deputy, there.state.owner),
        (Some(t.hal.id()), t.owner.id())
    );
    for change in says(&base, &here) {
        there.by(&t.hal, change);
    }
    assert!(matches!(word(&base, &here, &there), Word::Counts(_)));
    // So for an app that was closed before.
    assert!(!early.state.may_begin_anew(&t.hal.id()));
    assert!(matches!(word(&base, &early, &there), Word::Counts(_)));
    let mut ended = here.clone();
    ended.by(&t.owner, deputy(Some(t.bob.id())));
    assert!(matches!(word(&base, &ended, &there), Word::NotTheOwner(_)));
}

#[test]
fn deputy_ends_with_owner_and_with_membership() {
    let mut t = Town::new();
    t.log.by(&t.owner, deputy(Some(t.hal.id())));
    let now = |log: &Log| log.state.deputy;
    assert_eq!(now(&t.log), Some(t.hal.id()));
    assert!(t.log.state.may_begin_anew(&t.hal.id()));

    let mut handed = t.log.clone();
    handed.by(&t.owner, offer(t.bob.id()));
    handed.by(&t.bob, take_over(&t.owner));
    assert_eq!(now(&handed), None);
    assert!(!handed.state.may_begin_anew(&t.hal.id()));
    // Given back, the one from before doesn't come back.
    handed.by(&t.bob, offer(t.owner.id()));
    handed.by(&t.owner, take_over(&t.bob));
    assert_eq!(now(&handed), None);

    for (who, change) in [
        (&t.hal, PbChange::Leave(pb::Leave {})),
        (&t.ada, kick(&t.hal)),
        (&t.ada, ban(&t.hal)),
    ] {
        let mut log = t.log.clone();
        let banned = matches!(change, PbChange::Ban(_));
        log.by(who, change);
        assert_eq!(now(&log), None);
        if banned {
            let member = t.hal.id().to_vec();
            log.by(&t.owner, PbChange::Unban(pb::Unban { member }));
        }
        log.by(&t.owner, invite(b"back", 0, 0));
        log.by(&t.hal, join(&t.hal, b"back"));
        assert_eq!(now(&log), None);
    }

    // It is nobody who couldn't own the community, nor in a conversation.
    let mut log = t.log.clone();
    for who in [
        t.owner.id(),
        t.bot.person.id(),
        Person::new().id(),
        t.hal.id(),
    ] {
        assert!(log.try_by(&t.owner, deputy(Some(who))).is_err());
    }
    log.by(&t.owner, time_out(&t.bob, log.time + 1000));
    assert!(log.try_by(&t.owner, deputy(Some(t.bob.id()))).is_err());
    let mut group = Log::found_kind(&t.owner, pb::SpaceKind::Group);
    group.by(&t.owner, invite_for(b"bob", &t.bob));
    group.by(&t.bob, join(&t.bob, b"bob"));
    assert!(group.try_by(&t.owner, deputy(Some(t.bob.id()))).is_err());
}

/// The server's record still has a deputy whom the owner let go: that is named,
/// and done again by their second signature.
#[test]
fn deputy_let_go_is_let_go_again_after_a_restore() {
    let mut t = Town::new();
    t.log.by(&t.owner, deputy(Some(t.hal.id())));
    let base = t.log.clone();
    for next in [None, Some(t.bob.id())] {
        let (mut here, mut there) = (base.clone(), base.clone());
        here.by(&t.owner, deputy(next));
        there.by(&t.owner, channel("on", 0));
        let lacks = here.state.lacked_by(&there.state, &base.state, here.time);
        assert_eq!(lacks.len(), 1);
        assert_eq!(lacks[0].what, Lacked::Deputy(t.hal.id()));
        let again = lacks[0].again.clone().unwrap();
        assert!(is_grave(&there, &t.owner, &again));
        there.by(&t.owner, again);
        assert_eq!(there.state.deputy, next);
    }
    // One whom somebody named there by the owner's device and another password.
    let mut there = base.clone();
    there.by(&t.owner, deputy(Some(t.bob.id())));
    let mut later = t.owner.clone();
    let had = later.state.steps().len();
    later.renew(&[]);
    let mut here = base.clone();
    here.by(&t.owner, steps(&later, had));
    let stands = parted::stands(&base, &here, &there);
    let named = stands.iter().find(|s| s.what == Undue::Deputy(t.bob.id()));
    assert!(named.is_some_and(|s| !s.by_right()), "{stands:?}");
}
