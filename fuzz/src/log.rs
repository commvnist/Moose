//! Entries of a community's log.

use std::sync::OnceLock;

use moose_crypto::keys::{PublicKey, Purpose};
use moose_e2ee::names::{self, Field, NamesKey, NamesKeys};
use moose_log::community::{
    Community, EntryError, check_lengths, invite_code_hash, invite_code_key, invite_proof,
    sign_entry, sign_entry_with,
};
use moose_log::permissions::Permissions;
use moose_proto::Message;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, Signed};

use crate::people::{self, BOT, PEOPLE, Person, people};
use crate::reach::{reached, variant};
use crate::records::{Records, push};
use crate::seals::{NAMES_KEYS, name, names_key};

/// The code of the fixed invite that has a code key, and the one without.
pub const PROVEN_CODE: &[u8] = &[1; 17];
pub const SHOWN_CODE: &[u8] = &[2; 16];
/// The most changes of one input that are tried.
const MOST: usize = 16;

/// A log being written, and what it replays to.
#[derive(Clone)]
pub struct Log {
    pub entries: Vec<Signed>,
    pub state: Community,
    pub time: u64,
}

impl Log {
    fn found(kind: pb::SpaceKind) -> Self {
        let owner = &people()[0];
        let change = Change::Found(pb::Found {
            name: "Friends".into(),
            owner_document: Some(owner.signed_document(1)),
            kind: kind as i32,
            ..Default::default()
        });
        let first = sign_entry(&owner.key, 0, None, 100_000, change);
        let (state, _) = Community::found(&first).expect("the fixed log stands");
        Log {
            entries: vec![first],
            state,
            time: 100_000,
        }
    }

    fn sign(&self, who: &Person, change: Change, names_key: Option<pb::NamesKeyStep>) -> Signed {
        sign_entry_with(
            &who.key,
            self.state.head_sequence + 1,
            Some(self.state.head_hash),
            self.time,
            change,
            names_key,
            Vec::new(),
        )
    }

    /// Adds a change that must stand and gives its entry's sequence.
    pub fn by(&mut self, who: usize, mut change: Change) -> u64 {
        self.time += 10;
        complete(&self.state, &mut change, self.time);
        let signed = self.sign(&people()[who], change, None);
        if let Err(e) = self.state.apply(&signed) {
            panic!("the change is refused: {e}");
        }
        self.entries.push(signed);
        self.state.head_sequence
    }

    /// The change `bytes` hold, signed on this log as it stands: who makes it
    /// and how much later is in the record's tag.
    pub fn next(&mut self, tag: u8, bytes: &[u8]) -> Option<Signed> {
        let entry = pb::CommunityEntry::decode(bytes).ok()?;
        let (mut change, mut step) = (entry.change?, entry.names_key);
        step.iter_mut().for_each(complete_step);
        self.time += LATER[usize::from(tag) / PEOPLE % LATER.len()];
        complete(&self.state, &mut change, self.time);
        Some(self.sign(&people()[usize::from(tag) % PEOPLE], change, step))
    }
}

/// The logs inputs go on from, by an input's first byte.
pub const COMMUNITY: u8 = 0;
pub const GROUP: u8 = 1;
/// A group moved to another hub by a failover.
pub const SPLIT: u8 = 2;

/// What the fixed community holds, by the sequence of its entry.
#[derive(Clone, Copy, Debug)]
pub struct Ids {
    pub managers: u64,
    pub helpers: u64,
    pub guests: u64,
    pub category: u64,
    pub hidden_category: u64,
    pub general: u64,
    pub voice: u64,
    pub in_category: u64,
    pub hidden: u64,
    pub webhook: u64,
}

struct Fixed {
    community: Log,
    group: Log,
    split: Log,
    ids: Ids,
}

pub fn ids() -> Ids {
    fixed().ids
}

/// The fixed log an input whose first byte is `which` goes on from.
pub fn start(which: u8) -> &'static Log {
    match which % 3 {
        COMMUNITY => &fixed().community,
        GROUP => &fixed().group,
        _ => &fixed().split,
    }
}

fn fixed() -> &'static Fixed {
    static FIXED: OnceLock<Fixed> = OnceLock::new();
    FIXED.get_or_init(|| {
        let (community, ids) = community();
        let mut group = Log::found(pb::SpaceKind::Group);
        channel(&mut group, "general", 0, pb::ChannelKind::Text);
        admit_all(&mut group);
        let mut split = group.clone();
        split.time += 2_000;
        let at = split.time;
        let change = failover(&split.state, &[0, 1, 2], at);
        split.by(0, change);
        Fixed {
            community,
            group,
            split,
            ids,
        }
    })
}

/// A failover to another hub with a report by each of `reporters`.
pub fn failover(state: &Community, reporters: &[usize], at: u64) -> Change {
    let report = |&n: &usize| {
        people::unsigned(&pb::Reachability {
            member: people()[n].id(),
            root_hash: state.root_hash.to_vec(),
            hub: "home.example".into(),
            since: at - 1_000,
            at,
        })
    };
    Change::HubMove(pb::HubMove {
        space: 7,
        to_domain: "other.example".into(),
        reason: pb::MoveReason::Failover as i32,
        base_sequence: state.head_sequence,
        reachability: reporters.iter().map(report).collect(),
    })
}

fn channel(log: &mut Log, name: &str, category: u64, kind: pb::ChannelKind) -> u64 {
    log.by(
        0,
        Change::CreateChannel(pb::CreateChannel {
            kind: kind as i32,
            name: name.into(),
            category,
            ..Default::default()
        }),
    )
}

fn invite(code: &[u8], proven: bool) -> Change {
    Change::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        code_key: if proven {
            invite_code_key(code).public().to_vec()
        } else {
            vec![]
        },
        ..Default::default()
    })
}

/// A join by `who` with an invite's code, shown or proven.
pub fn join(who: usize, code: &[u8]) -> Change {
    let proven = code == PROVEN_CODE;
    Change::Join(pb::Join {
        invite_code: if proven { vec![] } else { code.to_vec() },
        identity_document: Some(people::unsigned(&people()[who].document(1))),
        // A single byte stands for the proof, which `complete` makes.
        code_proof: if proven { vec![0] } else { vec![] },
        code_hash: if proven {
            invite_code_hash(code).to_vec()
        } else {
            vec![]
        },
    })
}

fn admit_all(log: &mut Log) {
    log.by(0, invite(PROVEN_CODE, true));
    log.by(0, invite(SHOWN_CODE, false));
    for who in 1..4 {
        log.by(
            who,
            join(who, if who == 1 { PROVEN_CODE } else { SHOWN_CODE }),
        );
    }
}

pub fn bot_card(commands: Vec<pb::BotCommand>) -> Signed {
    people::unsigned(&pb::BotCard {
        identity_document: Some(people::unsigned(&people()[BOT].document(1))),
        name: "Helper".into(),
        command_key: vec![9; 32],
        commands,
    })
}

/// Hides `target` from everyone but the role `but`.
fn hide(log: &mut Log, target: pb::set_overwrite::Target, but: u64) {
    use pb::set_overwrite::Subject;
    let view = Permissions::VIEW_CHANNEL.0;
    for (role, allow, deny) in [(but, view, 0), (0, 0, view)] {
        log.by(
            0,
            Change::SetOverwrite(pb::SetOverwrite {
                target: Some(target),
                subject: Some(Subject::Role(role)),
                allow,
                deny,
            }),
        );
    }
}

/// One member may manage roles and channels, one may manage messages and
/// people, and one holds no role; each sees every channel but two.
fn community() -> (Log, Ids) {
    use pb::set_overwrite::Target;
    let mut log = Log::found(pb::SpaceKind::Community);
    let role = |log: &mut Log, name: &str, permissions: Permissions| {
        log.by(
            0,
            Change::CreateRole(pb::CreateRole {
                name: name.into(),
                permissions: permissions.0,
                ..Default::default()
            }),
        )
    };
    let guests = role(&mut log, "guests", Permissions::NONE);
    let helpers = role(
        &mut log,
        "helpers",
        Permissions::KICK_MEMBERS
            .union(Permissions::BAN_MEMBERS)
            .union(Permissions::TIMEOUT_MEMBERS)
            .union(Permissions::MANAGE_MESSAGES)
            .union(Permissions::MANAGE_NICKNAMES),
    );
    let managers = role(
        &mut log,
        "managers",
        Permissions::MANAGE_ROLES
            .union(Permissions::MANAGE_CHANNELS)
            .union(Permissions::MANAGE_SERVER)
            .union(Permissions::EVERYONE_DEFAULT),
    );
    let category_named = |log: &mut Log, name: &str| {
        log.by(
            0,
            Change::CreateCategory(pb::CreateCategory {
                name: name.into(),
                ..Default::default()
            }),
        )
    };
    let category = category_named(&mut log, "open");
    let hidden_category = category_named(&mut log, "hidden");
    let general = channel(&mut log, "general", 0, pb::ChannelKind::Text);
    let voice = channel(&mut log, "voice", 0, pb::ChannelKind::Voice);
    let in_category = channel(&mut log, "talk", category, pb::ChannelKind::Text);
    let hidden = channel(&mut log, "plans", 0, pb::ChannelKind::Text);
    hide(&mut log, Target::Channel(hidden), guests);
    hide(&mut log, Target::Category(hidden_category), guests);
    channel(
        &mut log,
        "more plans",
        hidden_category,
        pb::ChannelKind::Text,
    );
    admit_all(&mut log);
    for (who, role) in [(1, managers), (2, helpers)] {
        log.by(
            0,
            Change::SetMemberRoles(pb::SetMemberRoles {
                member: people()[who].id(),
                roles: vec![role],
            }),
        );
    }
    log.by(
        0,
        Change::AddBot(pb::AddBot {
            card: Some(bot_card(vec![])),
            grants: vec![pb::ChannelGrant {
                channel: general,
                permissions: Permissions::VIEW_CHANNEL.0 | Permissions::SEND_MESSAGES.0,
            }],
        }),
    );
    let webhook = log.by(
        0,
        Change::CreateWebhook(pb::CreateWebhook {
            channel: general,
            name: "News".into(),
            token_hash: vec![3; 32],
            relay_bot: vec![],
        }),
    );
    let ids = Ids {
        managers,
        helpers,
        guests,
        category,
        hidden_category,
        general,
        voice,
        in_category,
        hidden,
        webhook,
    };
    (log, ids)
}

/// The names key that an id of one byte stands for, whose id takes its place.
fn known_key(id: &mut Vec<u8>) -> Option<NamesKey> {
    let &[n] = id.as_slice() else {
        return None;
    };
    let (key, known) = names_key(n);
    *id = known.to_vec();
    Some(key)
}

/// Seals each older key the step links and holds no seal of.
pub fn complete_step(step: &mut pb::NamesKeyStep) {
    let new = known_key(&mut step.key_id);
    for link in &mut step.older {
        if let (Some(older), Some(new)) = (known_key(&mut link.key_id), new)
            && link.sealed.is_empty()
        {
            let mut plain = [&32u32.to_be_bytes()[..], &older].concat();
            plain.resize(64, 0);
            link.sealed = name(&new, Field::OlderKey, &plain);
        }
    }
}

/// Fills in what no input could hold: signatures, proofs, and the hashes
/// they stand on. `time` is the entry's.
fn complete(state: &Community, change: &mut Change, time: u64) {
    match change {
        Change::Found(c) => c.owner_document.iter_mut().for_each(people::document),
        Change::UpdateIdentity(c) => c.document.iter_mut().for_each(people::document),
        Change::RotateIdentity(c) => {
            c.statement.iter_mut().for_each(people::rotation);
            c.new_document.iter_mut().for_each(people::document);
        }
        Change::ChangeRecovery(c) => c.statement.iter_mut().for_each(people::recovery_change),
        Change::AddBot(c) => c.card.iter_mut().for_each(people::card),
        Change::EditBot(c) => c.card.iter_mut().for_each(people::card),
        Change::Join(c) => {
            c.identity_document.iter_mut().for_each(people::document);
            let joiner = c.identity_document.as_ref().and_then(|d| {
                let body = pb::IdentityDocument::decode(d.body.as_slice()).ok()?;
                Some(people::person(&body.identity_key)?.key.public())
            });
            if c.code_proof.len() == 1
                && let Some(joiner) = joiner
            {
                c.code_proof =
                    invite_proof(PROVEN_CODE, &state.root_hash, &joiner, &state.head_hash);
            }
        }
        Change::SetCommunity(c) => {
            c.names_key_id.iter_mut().for_each(|id| {
                known_key(id);
            });
            if let (Some(order), Some(to)) = (&mut c.offer_order, &c.offer_to) {
                let owner = people::person(state.owner.as_bytes());
                let to = PublicKey::from_bytes(to);
                if order.body.is_empty()
                    && let (Some(owner), Ok(to)) = (owner, to)
                    && let Some(offer) = state.offer(&owner.recovery, &to)
                {
                    *order = offer.offer_order.expect("an offer carries its order");
                } else {
                    people::hand_over(order);
                }
            }
        }
        Change::HubMove(c) => {
            if c.base_sequence == 0 {
                c.base_sequence = state.head_sequence;
            }
            for report in &mut c.reachability {
                people::by_identity(report, Purpose::Reachability, |r: &pb::Reachability| {
                    &r.member
                });
            }
        }
        Change::LostBranch(c) => {
            let carried = state.carried.as_deref().and_then(|c| c.end());
            let base = carried.or(state.failover_base.as_deref());
            let Some(mut lost) = base.cloned() else {
                return;
            };
            for signed in c.entries.iter_mut().take(MOST) {
                if signed.signature.is_empty() {
                    let Ok(entry) = pb::CommunityEntry::decode(signed.body.as_slice()) else {
                        continue;
                    };
                    let (Some(author), Some(mut change)) =
                        (people::person(&entry.author), entry.change)
                    else {
                        continue;
                    };
                    let mut step = entry.names_key;
                    step.iter_mut().for_each(complete_step);
                    let time = lost.head_time.max(entry.created_at.min(time));
                    if !matches!(change, Change::LostBranch(_)) {
                        complete(&lost, &mut change, time);
                    }
                    *signed = sign_entry_with(
                        &author.key,
                        lost.head_sequence + 1,
                        Some(lost.head_hash),
                        time,
                        change,
                        step,
                        Vec::new(),
                    );
                }
                let _ = lost.apply(signed);
            }
        }
        _ => {}
    }
}

/// How far each change's time is after the one before, by its author's byte.
const LATER: [u64; 8] = [0, 1, 60, 700, 4_000, 90_000, 700_000, 40_000_000];

/// An input for [`entry`]: `changes` on the fixed log `which`, each with who
/// makes it and how much later ([`LATER`]).
pub fn input(which: u8, changes: &[(usize, usize, Change)]) -> Vec<u8> {
    let changes = changes.iter().cloned();
    let changes: Vec<_> = changes
        .map(|(who, later, c)| (who, later, c, None))
        .collect();
    naming(which, &changes)
}

/// The same, with the names key each entry names.
pub fn naming(which: u8, changes: &[Naming]) -> Vec<u8> {
    let mut out = vec![which];
    for (who, later, change, names_key) in changes {
        let entry = pb::CommunityEntry {
            change: Some(change.clone()),
            names_key: names_key.clone(),
            ..Default::default()
        };
        push(
            &mut out,
            (later * PEOPLE + who) as u8,
            &entry.encode_to_vec(),
        );
    }
    out
}

/// Who, how much later, what, and the names key it names.
pub type Naming = (usize, usize, Change, Option<pb::NamesKeyStep>);

pub fn same(a: &Community, b: &Community) -> bool {
    format!("{a:?}") == format!("{b:?}")
}

/// The bytes as changes by the fixed people, each signed on the log as it
/// then stands. Returns what became of each.
pub fn entry(data: &[u8]) -> Vec<Result<(), EntryError>> {
    let Some((&which, rest)) = data.split_first() else {
        return vec![];
    };
    let mut log = start(which).clone();
    let mut results = vec![];
    for (tag, bytes) in Records(rest).take(MOST) {
        let Some(signed) = log.next(tag, bytes) else {
            continue;
        };
        results.push(take(&mut log, signed));
    }
    replays_the_same(start(which), &log);
    reads_names(&log.state);
    results
}

/// Whoever holds some of a log's names keys holds what the fewest of them
/// open, and reads its names.
fn reads_names(state: &Community) {
    let all = (0..NAMES_KEYS).map(|n| names_key(n).0);
    let held = NamesKeys::of(state, all.clone());
    let again = NamesKeys::of(state, held.roots().iter().copied());
    for key in all {
        let named = state.names_key(&names::check(&key)).is_some();
        assert_eq!(held.holds(&key), named, "a key is held as the log names it");
        assert_eq!(again.holds(&key), named, "the fewest keys open the rest");
    }
    assert_eq!(held.newest(state).is_some(), !held.roots().is_empty());
    let _ = names::shown(state, &held);
}

/// What the log took replays to the state it is in: so whatever it refused
/// left no trace, and a second replay goes as the first.
pub fn replays_the_same(from: &Log, log: &Log) {
    let mut again = from.state.clone();
    for signed in &log.entries[from.entries.len()..] {
        again
            .apply(signed)
            .expect("what each entry stood on is the same");
    }
    assert!(same(&again, &log.state), "a replay ends elsewhere");
}

/// Has the checks of a new entry judge `signed`, then the log take it.
pub fn take(log: &mut Log, signed: Signed) -> Result<(), EntryError> {
    let before = log.state.clone();
    let new = log.state.check_new(&signed);
    // Either costs what the rest does together, so they take turns.
    let [first, second] = [0, 1].map(|n: usize| people()[n].key.public());
    let _ = if signed.body.len().is_multiple_of(2) {
        log.state.check_relayed(&signed, &first).map(|_| ())
    } else {
        log.state.check_vouched(&signed, &second).map(|_| ())
    };
    let mut changed = String::new();
    if let Ok(entry) = pb::CommunityEntry::decode(signed.body.as_slice()) {
        let _ = check_lengths(&entry, signed.body.len());
        changed = entry.change.as_ref().map(variant).unwrap_or_default();
    }
    log.state.apply(&signed)?;
    if new.is_ok() {
        opens_nothing_unseen(&before, &log.state, &signed, log.time);
    }
    log.entries.push(signed);
    if new.is_ok() {
        reached(changed);
    }
    new
}

/// The community with a channel in each category that follows it, so that
/// a category without one is judged too.
fn with_probes(state: &Community, time: u64) -> Community {
    let mut probed = state.clone();
    let Some(owner) = people::person(state.owner.as_bytes()) else {
        return probed;
    };
    for &category in state.categories.keys() {
        let change = Change::CreateChannel(pb::CreateChannel {
            name: format!("in {category}"),
            category,
            ..Default::default()
        });
        let (next, head) = (probed.head_sequence + 1, probed.head_hash);
        let _ = probed.apply(&sign_entry(&owner.key, next, Some(head), time, change));
    }
    probed
}

/// Whoever makes a change that new entries may hold lets no one into a
/// channel they can't see themselves.
fn opens_nothing_unseen(before: &Community, after: &Community, signed: &Signed, time: u64) {
    let Ok(entry) = pb::CommunityEntry::decode(signed.body.as_slice()) else {
        return;
    };
    // The owner's order lets a new owner in.
    if before.is_conversation() || matches!(entry.change, Some(Change::TakeOver(_))) {
        return;
    }
    let author = PublicKey::from_bytes(&entry.author).expect("signed");
    let (before, after) = (with_probes(before, time), with_probes(after, time));
    let view = Permissions::VIEW_CHANNEL;
    let named = |c: &Community, name: &str| {
        c.channels
            .iter()
            .find(|(_, ch)| ch.name == name)
            .map(|(&id, _)| id)
    };
    for (&id, channel) in &before.channels {
        let now = if channel.name.starts_with("in ") {
            named(&after, &channel.name)
        } else {
            after.channels.contains_key(&id).then_some(id)
        };
        let Some(now) = now else { continue };
        if before.channel_permissions(&author, id, time).contains(view) {
            continue;
        }
        for member in before
            .members
            .keys()
            .filter(|m| after.members.contains_key(m))
        {
            assert!(
                before.channel_permissions(member, id, time).contains(view)
                    || !after.channel_permissions(member, now, time).contains(view),
                "a member is let into a channel the author can't see"
            );
        }
        for &role in before.roles.keys().filter(|r| after.roles.contains_key(r)) {
            assert!(
                before.role_permissions(role, id).contains(view)
                    || !after.role_permissions(role, now).contains(view),
                "a role is let into a channel the author can't see"
            );
        }
    }
}
