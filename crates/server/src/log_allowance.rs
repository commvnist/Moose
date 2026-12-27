//! How fast one person, and many together, may grow a space's log.
//!
//! A log is never pruned: every member's app and this server read and check
//! all of it, and past 64 MiB or 100,000 entries it can't be copied or moved
//! (moves.rs). So each person has an allowance of entries and bytes per
//! space. New identities cost nothing to make where an invite or an open
//! community admits them, so those who manage nothing also share one, and
//! whoever holds it spent holds up the others it is shared with. Who shares
//! one is drawn so that this reaches as few as it can:
//!
//! - Who joined here within the last day shares with the others who did,
//!   joins included: a flood of new identities holds up newcomers only.
//! - Everyone else shares another. Holding it up takes identities made a
//!   day ahead; it bounds those together, however many there are.
//! - Moving to a new key, changing a recovery key and removing a device
//!   share smaller ones of their own, so spending the rest doesn't hold up
//!   getting rid of a thief, nor do many such moves hold up the rest. Who
//!   signed nothing with their recovery key in the last 30 days has another
//!   to do so from, which takes over a hundred identities to spend.
//! - Who manages the space, or moderates the channel an entry is for, shares
//!   none, so nothing others write keeps them from ending it.
//!
//! What is spent is read back from the log when a space is loaded, so a
//! restart refills nothing, and entries other processes store are counted
//! as they arrive. Both go by when this server stored an entry, never by the
//! time written in it, which its author and a second account that vouches
//! for it may set back. For the log of a space that moved here, or that this
//! server took over from one that went away, that says nothing: what was
//! written before counts for nothing, and whoever was in it is no newcomer.
//! Entries members give back to a server restored from a backup count as
//! written when they are given back, joins too.

use std::collections::HashMap;

use moose_core::community::{Community, EVERYONE, Effect, Member, Subject, decode_entry};
use moose_core::identity::verify_document;
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_proto::Message;
use moose_proto::v1::{self as pb, CommunityEntry, Signed, community_entry::Change};

use crate::budget::{Allowance, Budget};

const HOUR: f64 = 3600.0;
const KIB: f64 = 1024.0;

/// What a member who manages nothing may write. Their app writes an entry
/// for an invite, a new nickname, joining, leaving and each change to their
/// devices, of 250 to 1,500 bytes: 200 is inviting 100 people twice over.
/// Once spent, one entry comes back every 216 seconds, within the five
/// minutes the app may go on offering the same one.
static MEMBER: Allowance = Allowance {
    count: 200.0,
    bytes: 128.0 * KIB,
    seconds: 12.0 * HOUR,
};

/// What one who manages the space may write: 500 channels with full topics
/// (about 1.3 MiB), their permissions for several roles, and the roles or
/// invites of a thousand people, all in one sitting.
static MANAGER: Allowance = Allowance {
    count: 5_000.0,
    bytes: 4096.0 * KIB,
    seconds: 12.0 * HOUR,
};

/// What the newcomers may write together, and the same for the others who
/// manage nothing: as many entries as a community has members at most, so
/// thousands may join or rename themselves within the hour, while filling a
/// log takes days of which the owner is told.
static TOGETHER: Allowance = Allowance {
    count: 10_000.0,
    bytes: 8192.0 * KIB,
    seconds: 24.0 * HOUR,
};

/// What each person may write to remove devices the log lists, and as much
/// again signed by their recovery key, beside the rest: so whoever holds
/// their identity key can't keep them from either by spending the rest, and
/// it takes tens of identities to spend [`RECOVERING_TOGETHER`]. Such a
/// thief can spend the room for removals, by listing devices they made up
/// and removing those. A move signed by the recovery key then removes all
/// the thief listed, and the thief can't spend the room for that.
static AGAINST_THIEF: Allowance = Allowance {
    count: 10.0,
    bytes: 24.0 * KIB,
    seconds: 12.0 * HOUR,
};

/// What either may write together of that, beside [`TOGETHER`].
static RECOVERING_TOGETHER: Allowance = Allowance {
    count: 1_000.0,
    bytes: 1024.0 * KIB,
    seconds: 24.0 * HOUR,
};

/// What either may write together, beside all of these, as the first entry
/// in [`FIRST_AGAIN_SECONDS`] that someone's recovery key signed, of
/// [`FIRST_BYTES`] at most. Spending it takes over 100 identities that
/// signed none in that time, each with a move and a dispute of it, and as
/// many new ones each day to keep it spent. With it, room for 22 MiB and
/// 26,000 entries comes back a day for all who manage nothing, however many
/// they are, beside one leave for each join.
static FIRST_TOGETHER: Allowance = Allowance {
    count: 2_000.0,
    bytes: 2048.0 * KIB,
    seconds: 24.0 * HOUR,
};
/// Room for the longest document, which a move carries on: a thief may have
/// made it that long.
const FIRST_BYTES: usize = 10 * 1024;
const FIRST_AGAIN_SECONDS: u64 = 30 * 24 * 3600;

/// How long someone who joined is a newcomer.
const NEWCOMER_SECONDS: u64 = 24 * 3600;

/// Whose allowance is spent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    Person(PublicKey),
    /// All who joined within the last day and manage nothing.
    Newcomers,
    /// All others who manage nothing.
    Members,
}

/// An entry refused for now.
#[derive(Debug, PartialEq, Eq)]
pub struct Over {
    /// Seconds until it fits, if nothing else is written meanwhile.
    pub wait: u64,
    pub who: Whose,
    /// Who spent most of what is shared, if that is spent and this spell is
    /// to be logged.
    pub most: Vec<PublicKey>,
    /// Whether this spell of refusals is to be logged: its first.
    pub tell: bool,
}

/// What an entry is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Purpose {
    /// Anything, by one who manages the space, or the channel it is for, or
    /// doesn't. What someone spent of one allowance they don't owe of the
    /// other, so one who was just given a role can use it.
    Rest { manages: bool },
    /// Removing a device the log lists.
    Removal,
    /// Moving to a new key or changing the recovery key: a recovery key
    /// signed it.
    Recovery,
}

impl Purpose {
    const ALL: [Purpose; 4] = [
        Purpose::Rest { manages: false },
        Purpose::Rest { manages: true },
        Purpose::Removal,
        Purpose::Recovery,
    ];

    /// What each person may write for it.
    fn allowance(self) -> &'static Allowance {
        match self {
            Purpose::Rest { manages: false } => &MEMBER,
            Purpose::Rest { manages: true } => &MANAGER,
            Purpose::Removal | Purpose::Recovery => &AGAINST_THIEF,
        }
    }
}

/// What those who manage nothing share, newcomers and others apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Shared {
    newcomers: bool,
    part: Part,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    Rest,
    AgainstThief,
    First,
}

impl Shared {
    fn allowance(self) -> &'static Allowance {
        match self.part {
            Part::Rest => &TOGETHER,
            Part::AgainstThief => &RECOVERING_TOGETHER,
            Part::First => &FIRST_TOGETHER,
        }
    }
}

/// One way an entry may count: whose allowance for what, and what is shared
/// of it, if anything.
#[derive(Debug, Clone, Copy)]
struct Way {
    person: PublicKey,
    purpose: Purpose,
    shared: Option<Shared>,
}

/// Who wrote an entry, and what for.
struct Counted {
    /// For a move to a new key, who held the one it replaces.
    person: PublicKey,
    /// Their key in the member list, if they are in it. It differs when a
    /// thief moved them to a key and they dispute it, as the holder of the
    /// one before: then what the thief spent isn't theirs.
    member: Option<PublicKey>,
    manages: bool,
    purpose: Purpose,
}

impl Counted {
    fn new(state: &Community, entry: &CommunityEntry, signer: PublicKey) -> Self {
        let change = entry.change.as_ref();
        // A statement that names someone else's key is refused when the
        // entry is applied, and counts for nothing then.
        let person = match change {
            Some(Change::RotateIdentity(r)) => replaced(r).unwrap_or(signer),
            Some(Change::ChangeRecovery(c)) => changed(c).unwrap_or(signer),
            _ => signer,
        };
        let member = if state.is_member(&person) {
            Some(person)
        } else if person != signer {
            let held = |m: &Member| m.identity.key_history().contains(&person);
            let mut members = state.members.iter();
            members.find(|(_, m)| held(m)).map(|(key, _)| *key)
        } else {
            None
        };
        let manages = manages(state, &member.unwrap_or(person))
            || matches!(change, Some(Change::DeleteMessage(d))
                if moderates(state, &person, d.channel, entry.created_at));
        Counted {
            person,
            member,
            manages,
            purpose: match change {
                Some(Change::RotateIdentity(_) | Change::ChangeRecovery(_)) => Purpose::Recovery,
                Some(Change::UpdateIdentity(u)) if removes_a_device(state, &person, u) => {
                    Purpose::Removal
                }
                _ => Purpose::Rest { manages },
            },
        }
    }
}

/// Whether `who` owns the space or holds a role that manages it. What
/// @everyone holds makes no one a manager here: new identities hold it too.
pub(crate) fn manages(state: &Community, who: &PublicKey) -> bool {
    const MANAGING: Permissions = Permissions(
        Permissions::ADMINISTRATOR.0
            | Permissions::MANAGE_SERVER.0
            | Permissions::MANAGE_CHANNELS.0
            | Permissions::MANAGE_ROLES.0
            | Permissions::MANAGE_MESSAGES.0
            | Permissions::MANAGE_NICKNAMES.0
            | Permissions::KICK_MEMBERS.0
            | Permissions::BAN_MEMBERS.0
            | Permissions::TIMEOUT_MEMBERS.0,
    );
    state.acts_as_owner(who)
        || state.members.get(who).is_some_and(|m| {
            m.roles
                .iter()
                .filter_map(|id| state.roles.get(id))
                .any(|r| r.permissions.intersects(MANAGING))
        })
}

/// Whether `who` may delete others' messages in `channel`, unless everyone
/// may there.
fn moderates(state: &Community, who: &PublicKey, channel: u64, now: u64) -> bool {
    let deletes = |p: Permissions| p.contains(Permissions::MANAGE_MESSAGES);
    let everyone = Subject::Role(EVERYONE);
    deletes(state.channel_permissions(who, channel, now))
        && !state.roles.get(&EVERYONE).is_some_and(|r| {
            deletes(r.permissions) || r.permissions.contains(Permissions::ADMINISTRATOR)
        })
        && !state.channels.get(&channel).is_some_and(|c| {
            let overwrites = state.overwrites_of(c);
            overwrites.get(&everyone).is_some_and(|o| deletes(o.allow))
        })
}

/// Whether the new document of `who` removes a device the log lists.
fn removes_a_device(state: &Community, who: &PublicKey, u: &pb::UpdateIdentity) -> bool {
    let Some(member) = state.members.get(who) else {
        return false;
    };
    let Some(Ok(new)) = u.document.as_ref().map(verify_document) else {
        return false;
    };
    let held = member.identity.document();
    held.devices
        .iter()
        .any(|d| !held.revoked.contains(&d.device_key) && new.revoked.contains(&d.device_key))
}

/// The key a move to a new one replaces, as its statement says.
pub(crate) fn replaced(r: &pb::RotateIdentity) -> Option<PublicKey> {
    let statement = pb::RotationStatement::decode(r.statement.as_ref()?.body.as_slice()).ok()?;
    PublicKey::from_bytes(&statement.old_identity_key).ok()
}

/// Whose recovery key a change replaces, as its statement says.
fn changed(c: &pb::ChangeRecovery) -> Option<PublicKey> {
    let statement = pb::RecoveryChange::decode(c.statement.as_ref()?.body.as_slice()).ok()?;
    PublicKey::from_bytes(&statement.identity_key).ok()
}

/// What each person spent of their allowances in one space, and those who
/// manage nothing of theirs together.
#[derive(Debug, Default)]
pub struct LogAllowance {
    each: Budget<(PublicKey, Purpose)>,
    shared: Budget<Shared>,
    /// When this server stored the joins of the last day or so.
    joined: Lately,
    /// When it stored the last entry each person's recovery key signed, of
    /// the last month or so.
    recovered: Lately,
}

/// When something last happened to whom, forgotten some time after it no
/// longer matters.
#[derive(Debug, Default)]
struct Lately {
    at: HashMap<PublicKey, u64>,
    /// How many were held when the old ones were last dropped.
    swept: usize,
}

impl Lately {
    fn note(&mut self, who: PublicKey, now: u64, within: u64) {
        if self.at.len() > 2 * self.swept + 64 {
            self.at.retain(|_, at| now.saturating_sub(*at) < within);
            self.swept = self.at.len();
        }
        self.at.insert(who, now);
    }

    fn since(&self, who: &PublicKey, now: u64, within: u64) -> bool {
        let at = self.at.get(who);
        at.is_some_and(|at| now.saturating_sub(*at) < within)
    }

    fn rename(&mut self, old: &PublicKey, new: PublicKey) {
        if let Some(at) = self.at.remove(old) {
            self.at.insert(new, at);
        }
    }
}

impl LogAllowance {
    /// Whether `entry` by `signer`, `bytes` long, fits at `now`, on top of
    /// `state`; counts nothing. An entry another member vouches for
    /// (`voucher`) that its signer has no room for fits in theirs: a log
    /// restored from a backup is given back by whoever still holds it, and
    /// two accounts may write no more so than each for itself. `voucher` is
    /// who submits it, and a signer pays only for what they signed, so
    /// nobody is made to pay for another. Leaving always fits: it takes a
    /// join, which counted.
    pub fn check(
        &mut self,
        state: &Community,
        entry: &CommunityEntry,
        signer: PublicKey,
        voucher: Option<PublicKey>,
        bytes: usize,
        now: u64,
    ) -> Result<(), Over> {
        if matches!(entry.change, Some(Change::Leave(_))) {
            return Ok(());
        }
        let counted = Counted::new(state, entry, signer);
        let (_, refused) = self.way(state, &counted, voucher, bytes, now);
        let Some((wait, way, shared)) = refused else {
            return Ok(());
        };
        if let Some(shared) = shared {
            let tell = self
                .shared
                .of(shared, shared.allowance(), now)
                .first_refusal();
            return Err(Over {
                wait,
                who: if shared.newcomers {
                    Whose::Newcomers
                } else {
                    Whose::Members
                },
                most: if tell {
                    self.most(state, shared, now)
                } else {
                    vec![]
                },
                tell,
            });
        }
        let spent = self
            .each
            .of((way.person, way.purpose), way.purpose.allowance(), now);
        Err(Over {
            wait,
            who: Whose::Person(counted.person),
            most: vec![],
            // Anyone may name a key their own is to replace: the owner is
            // told of a person only by what that person signed.
            tell: counted.person == signer && spent.first_refusal(),
        })
    }

    /// The way `counted` counts, or its last one and why none has room: the
    /// seconds until one has, that one, and what is shared of it if that is
    /// what is spent.
    fn way(
        &mut self,
        state: &Community,
        counted: &Counted,
        voucher: Option<PublicKey>,
        bytes: usize,
        now: u64,
    ) -> (Way, Option<(u64, Way, Option<Shared>)>) {
        let newcomers = counted
            .member
            .is_none_or(|member| self.joined.since(&member, now, NEWCOMER_SECONDS));
        let way = |purpose, part| Way {
            person: counted.person,
            purpose,
            shared: (!counted.manages).then_some(Shared { newcomers, part }),
        };
        let first = bytes <= FIRST_BYTES
            && !self
                .recovered
                .since(&counted.person, now, FIRST_AGAIN_SECONDS);
        let rest = Purpose::Rest {
            manages: counted.manages,
        };
        let (one, other) = match counted.purpose {
            Purpose::Rest { .. } => (None, way(rest, Part::Rest)),
            // Someone who removes many devices goes on as with any change.
            Purpose::Removal => (
                Some(way(Purpose::Removal, Part::AgainstThief)),
                way(rest, Part::Rest),
            ),
            Purpose::Recovery => (
                first.then(|| way(Purpose::Recovery, Part::First)),
                way(Purpose::Recovery, Part::AgainstThief),
            ),
        };
        let mut refused: Option<(u64, Way, Option<Shared>)> = None;
        for mut way in one.into_iter().chain([other]) {
            let Some((wait, shared)) = self.refusal(state, &mut way, voucher, bytes, now) else {
                return (way, None);
            };
            if refused.is_none_or(|(least, ..)| wait <= least) {
                refused = Some((wait, way, shared));
            }
        }
        (other, refused)
    }

    /// Why `way` has no room for `bytes`: the seconds until it has, and what
    /// is shared of it if that is spent. Where only its person's room is, it
    /// goes on as the voucher's.
    fn refusal(
        &mut self,
        state: &Community,
        way: &mut Way,
        voucher: Option<PublicKey>,
        bytes: usize,
        now: u64,
    ) -> Option<(u64, Option<Shared>)> {
        if let Some(shared) = way.shared {
            let of = shared.allowance();
            if let Some(wait) = self.shared.of(shared, of, now).wait(of, bytes, now) {
                return Some((wait, Some(shared)));
            }
        }
        let mut waits = |person, purpose: Purpose| {
            let of = purpose.allowance();
            self.each
                .of((person, purpose), of, now)
                .wait(of, bytes, now)
        };
        let wait = waits(way.person, way.purpose)?;
        if let Some(voucher) = voucher.filter(|v| state.is_member(v)) {
            let purpose = Purpose::Rest {
                manages: manages(state, &voucher),
            };
            if waits(voucher, purpose).is_none() {
                (way.person, way.purpose) = (voucher, purpose);
                return None;
            }
        }
        Some((wait, None))
    }

    /// The few members who spent most of their own of what is `shared`.
    fn most(&mut self, state: &Community, shared: Shared, now: u64) -> Vec<PublicKey> {
        let joined = &self.joined;
        let spent = self.each.most(5, now, |(person, purpose)| {
            let part = match purpose {
                Purpose::Rest { manages: true } => return None,
                Purpose::Rest { manages: false } => Part::Rest,
                Purpose::Removal | Purpose::Recovery => Part::AgainstThief,
            };
            (state.is_member(person)
                && (part == Part::Rest) == (shared.part == Part::Rest)
                && joined.since(person, now, NEWCOMER_SECONDS) == shared.newcomers
                && !manages(state, person))
            .then(|| purpose.allowance())
        });
        let mut most: Vec<PublicKey> = spent.into_iter().map(|(person, _)| *person).collect();
        most.dedup();
        most
    }

    /// Counts an entry stored at `now` on top of `state`, as
    /// [`LogAllowance::check`] judged it. [`LogAllowance::follow`] takes in
    /// what it did.
    pub fn count(
        &mut self,
        state: &Community,
        signed: &Signed,
        voucher: Option<PublicKey>,
        now: u64,
    ) {
        let bytes = signed.encoded_len();
        let Some(entry) = decode_entry(&signed.body) else {
            return;
        };
        let Ok(signer) = PublicKey::from_bytes(&entry.author) else {
            return;
        };
        let counted = Counted::new(state, &entry, signer);
        let (way, _) = self.way(state, &counted, voucher, bytes, now);
        if let Some(shared) = way.shared {
            let of = shared.allowance();
            self.shared.of(shared, of, now).spend(of, bytes, now);
        }
        let of = way.purpose.allowance();
        self.each
            .of((way.person, way.purpose), of, now)
            .spend(of, bytes, now);
        self.note_recovery(&counted, now);
    }

    /// Counts an entry read from the log at `now`, that this server stored
    /// at `stored_at` on top of `state`.
    pub fn count_stored(&mut self, state: &Community, signed: &Signed, stored_at: u64, now: u64) {
        let ago = now.saturating_sub(stored_at);
        // All it spent is back by now.
        if ago < TOGETHER.seconds as u64 {
            self.count(state, signed, None, stored_at.min(now));
        } else if ago < FIRST_AGAIN_SECONDS
            && let Some(entry) = decode_entry(&signed.body)
            && let Ok(signer) = PublicKey::from_bytes(&entry.author)
        {
            self.note_recovery(&Counted::new(state, &entry, signer), stored_at);
        }
    }

    fn note_recovery(&mut self, counted: &Counted, now: u64) {
        if counted.purpose == Purpose::Recovery {
            self.recovered
                .note(counted.person, now, FIRST_AGAIN_SECONDS);
        }
    }

    /// Takes in what an entry stored at `now` did.
    pub fn follow(&mut self, effect: &Effect, now: u64) {
        match effect {
            Effect::MemberJoined(who) => {
                self.joined.note(*who, now, NEWCOMER_SECONDS);
            }
            // A person who moved to a new key spent what they did under the
            // old one, is as new, and moved once already.
            Effect::IdentityRotated { old, new } => {
                for purpose in Purpose::ALL {
                    self.each.rename(&(*old, purpose), (*new, purpose));
                }
                self.joined.rename(old, *new);
                self.recovered.rename(old, *new);
            }
            // It came here, where its entries before were stored all at
            // once; or it left, and this server takes no more.
            Effect::HubMoved(_) => *self = Self::default(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_core::address::Address;
    use moose_core::community::{invite_code_hash, sign_entry};
    use moose_core::identity::{DocumentContent, RecoveryKey, sign_document};
    use moose_core::keys::SigningKey;

    const DAY: u64 = 24 * 3600;

    /// A log of Alice's that Bob joined and renamed himself in 300 times,
    /// at `made`.
    fn busy(made: u64) -> (SigningKey, Vec<Signed>, Community) {
        let (alice, bob) = (SigningKey::generate(), SigningKey::generate());
        let document = |key: &SigningKey| {
            let content = DocumentContent {
                recovery: RecoveryKey::generate().public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Someone".into(),
                devices: vec![],
                revoked: vec![],
                version: 1,
            };
            Some(sign_document(key, &content))
        };
        let found = Change::Found(pb::Found {
            name: "Friends".into(),
            owner_document: document(&alice),
            ..Default::default()
        });
        let found = sign_entry(&alice, 0, None, made, found);
        let (mut state, _) = Community::found(&found).unwrap();
        let mut log = vec![found];
        let mut add = |by: &SigningKey, change| {
            let (at, previous) = (state.head_sequence + 1, state.head_hash);
            let entry = sign_entry(by, at, Some(previous), made, change);
            state.apply(&entry).unwrap();
            log.push(entry);
        };
        let invite = pb::CreateInvite {
            code_hash: invite_code_hash(b"bob").to_vec(),
            ..Default::default()
        };
        add(&alice, Change::CreateInvite(invite));
        let join = pb::Join {
            invite_code: b"bob".to_vec(),
            identity_document: document(&bob),
            ..Default::default()
        };
        add(&bob, Change::Join(join));
        for n in 0..300 {
            let nickname = pb::SetNickname {
                member: bob.public().to_vec(),
                nickname: format!("n{n}"),
                ..Default::default()
            };
            add(&bob, Change::SetNickname(nickname));
        }
        (bob, log, state)
    }

    /// How long Bob waits at `now` for one more entry, his log read back
    /// with every entry stored at `stored`, then moved here if `moved`.
    fn waits(made: u64, stored: u64, now: u64, moved: bool) -> Option<u64> {
        let (bob, log, state) = busy(made);
        let mut allowance = LogAllowance::default();
        let (mut replayed, _) = Community::found(&log[0]).unwrap();
        for entry in &log[1..] {
            allowance.count_stored(&replayed, entry, stored, now);
            allowance.follow(&replayed.apply(entry).unwrap().effect, stored);
        }
        if moved {
            let domain = moose_core::address::Host::parse("new.example").unwrap();
            let hub = moose_core::community::Hub { domain, space: 1 };
            allowance.follow(&Effect::HubMoved(hub), stored);
        }
        let entry = CommunityEntry::decode(log.last().unwrap().body.as_slice()).unwrap();
        let bytes = log.last().unwrap().encoded_len();
        let over = allowance.check(&state, &entry, bob.public(), None, bytes, now);
        over.err().map(|over| over.wait)
    }

    #[test]
    fn a_log_read_back_counts_its_entries_from_when_they_were_stored_here() {
        let now = 100 * DAY;
        assert_eq!(waits(now, now, now, false), Some(216));
        // However much more than it allows a log holds already, the wait
        // is no longer.
        assert_eq!(waits(now - 216, now - 216, now, false), None);
        // Dating one back by a vouch gains nothing.
        assert_eq!(waits(now - 30 * DAY, now, now, false), Some(216));
        // Years of entries a move just stored hold no one up.
        assert_eq!(waits(now - 30 * DAY, now, now, true), None);
    }

    /// Nobody writes past what they may by a field that doesn't decode.
    #[test]
    fn an_entry_counts_whatever_its_later_fields_hold() {
        let now = 100 * DAY;
        let (bob, log, state) = busy(now);
        let mut last = log.last().unwrap().clone();
        let entry = CommunityEntry::decode(last.body.as_slice()).unwrap();
        // Field 90, a message, as a number.
        last.body.extend([0xd0, 0x05, 7]);
        let mut allowance = LogAllowance::default();
        for _ in 0..10_000 {
            allowance.count(&state, &last, None, now);
        }
        let over = allowance.check(&state, &entry, bob.public(), None, 300, now);
        assert!(over.is_err());
    }

    #[test]
    fn the_first_refusal_of_a_spell_names_who_spent_most() {
        let now = 100 * DAY;
        let (bob, log, state) = busy(now);
        let last = log.last().unwrap();
        let entry = CommunityEntry::decode(last.body.as_slice()).unwrap();
        let mut allowance = LogAllowance::default();
        for _ in 0..10_000 {
            allowance.count(&state, last, None, now);
        }
        let mut refused = || {
            allowance
                .check(&state, &entry, bob.public(), None, 300, now)
                .unwrap_err()
        };
        let over = refused();
        assert_eq!((over.who, over.tell), (Whose::Members, true));
        assert_eq!(over.most, [bob.public()]);
        assert!(!refused().tell);
    }
}
