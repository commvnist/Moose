//! How fast one person, and many together, may grow a space's log.
//!
//! A log is never pruned: every member's app and this server read and check
//! all of it. So each person has an allowance of entries and bytes per space.
//! New identities cost nothing to make where an invite or an open
//! community admits them, so those who manage nothing also share one, and
//! whoever holds it spent holds up the others it is shared with. Who shares
//! one is drawn so that this reaches as few as it can:
//!
//! - Who joined here within the last day shares with the others who did,
//!   joins included: a flood of new identities holds up newcomers only.
//! - Everyone else shares another. Holding it up takes identities made a
//!   day ahead; it bounds those together, however many there are.
//! - Steps that renew an account share smaller ones of their own, so
//!   spending the rest doesn't hold up taking a device off, nor do many
//!   renewals hold up the rest. Who renewed nothing in the last 30 days has
//!   another to do so from, which takes over a hundred accounts to spend.
//! - Who manages the space, or moderates the channel an entry is for, shares
//!   none, so nothing others write keeps them from ending it.
//!
//! What is spent is read back from the log when a space is loaded, so a
//! restart refills nothing, and entries read back later are counted as they
//! are taken in. Both go by when this server stored an entry, never by the
//! time written in it, which its author and a second account that vouches
//! for it may set back.
//! Entries members give back to a server restored from a backup count as
//! written when they are given back, joins too.

use std::collections::HashMap;

use moose_crypto::keys::PublicKey;
use moose_identity::chain::Offer;
use moose_log::community::{Community, EVERYONE, Effect, Subject, decode_entry};
use moose_log::permissions::Permissions;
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

/// What each person may write to renew their account, beside the rest: so
/// whoever holds one of their devices can't keep them from it by spending the
/// rest, as a renewal is approved by the password or the recovery key. It
/// takes tens of accounts to spend [`RENEWING_TOGETHER`].
static AGAINST_THIEF: Allowance = Allowance {
    count: 10.0,
    bytes: 24.0 * KIB,
    seconds: 12.0 * HOUR,
};

/// What either may write together of that, beside [`TOGETHER`].
static RENEWING_TOGETHER: Allowance = Allowance {
    count: 1_000.0,
    bytes: 1024.0 * KIB,
    seconds: 24.0 * HOUR,
};

/// What either may write together, beside all of these, as the first renewal
/// of someone's account in [`FIRST_AGAIN_SECONDS`], of [`FIRST_BYTES`] at
/// most. Spending it takes over 100 accounts that renewed nothing in that
/// time, and as many new ones each day to keep it spent. With it, room for 22 MiB and
/// 26,000 entries comes back a day for all who manage nothing, however many
/// they are, beside one leave for each join.
static FIRST_TOGETHER: Allowance = Allowance {
    count: 2_000.0,
    bytes: 2048.0 * KIB,
    seconds: 24.0 * HOUR,
};
/// Room for a renewal with what a thief put before it that day.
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
    /// Renewing an account: its password or recovery key approved it.
    Renewal,
}

impl Purpose {
    /// What each person may write for it.
    fn allowance(self) -> &'static Allowance {
        match self {
            Purpose::Rest { manages: false } => &MEMBER,
            Purpose::Rest { manages: true } => &MANAGER,
            Purpose::Renewal => &AGAINST_THIEF,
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
            Part::AgainstThief => &RENEWING_TOGETHER,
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
    /// For a renewal, whose account it is, whoever brings it.
    person: PublicKey,
    member: bool,
    manages: bool,
    purpose: Purpose,
}

impl Counted {
    fn new(state: &Community, entry: &CommunityEntry, signer: PublicKey) -> Self {
        let change = entry.change.as_ref();
        let renewed = match change {
            Some(Change::Account(account)) => renews(state, account),
            _ => None,
        };
        let person = renewed.unwrap_or(signer);
        let manages = manages(state, &person)
            || matches!(change, Some(Change::DeleteMessage(d))
                if moderates(state, &person, d.channel, entry.created_at));
        Counted {
            person,
            member: state.is_member(&person),
            manages,
            purpose: match renewed {
                Some(_) => Purpose::Renewal,
                None => Purpose::Rest { manages },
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

/// Whose account `given` renews: a member's, by steps that go with what the
/// log holds of it. Steps that don't are refused, and count for nothing then.
fn renews(state: &Community, given: &pb::Account) -> Option<PublicKey> {
    let account = PublicKey::from_bytes(&given.account).ok()?;
    let held = state.members.get(&account)?.account.known()?;
    let (Ok(Offer::Newer(after)) | Ok(Offer::Replaces(after))) = held.offer(&given.steps) else {
        return None;
    };
    (after.secrets() != held.secrets()).then_some(account)
}

/// What each person spent of their allowances in one space, and those who
/// manage nothing of theirs together.
#[derive(Debug, Default)]
pub struct LogAllowance {
    each: Budget<(PublicKey, Purpose)>,
    shared: Budget<Shared>,
    /// When this server stored the joins of the last day or so.
    joined: Lately,
    /// When it stored the last renewal of each person's account, of the last
    /// month or so.
    renewed: Lately,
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
            // Anyone may bring another's steps: the owner is told of a person
            // only by what that person signed.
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
        let newcomers =
            !counted.member || self.joined.since(&counted.person, now, NEWCOMER_SECONDS);
        let way = |purpose, part| Way {
            person: counted.person,
            purpose,
            shared: (!counted.manages).then_some(Shared { newcomers, part }),
        };
        let first = bytes <= FIRST_BYTES
            && !self
                .renewed
                .since(&counted.person, now, FIRST_AGAIN_SECONDS);
        let rest = Purpose::Rest {
            manages: counted.manages,
        };
        let (one, other) = match counted.purpose {
            Purpose::Rest { .. } => (None, way(rest, Part::Rest)),
            Purpose::Renewal => (
                first.then(|| way(Purpose::Renewal, Part::First)),
                way(Purpose::Renewal, Part::AgainstThief),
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
                Purpose::Renewal => Part::AgainstThief,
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
    /// [`LogAllowance::check`] judged it, with the names that came with it. [`LogAllowance::follow`] takes in
    /// what it did.
    pub fn count(
        &mut self,
        state: &Community,
        signed: &Signed,
        bytes: usize,
        voucher: Option<PublicKey>,
        now: u64,
    ) {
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
        self.note_renewal(&counted, now);
    }

    /// Counts an entry read from the log at `now`, that this server stored
    /// at `stored_at` on top of `state`.
    pub fn count_stored(&mut self, state: &Community, signed: &Signed, stored_at: u64, now: u64) {
        let ago = now.saturating_sub(stored_at);
        // All it spent is back by now.
        if ago < TOGETHER.seconds as u64 {
            let bytes = signed.encoded_len();
            self.count(state, signed, bytes, None, stored_at.min(now));
        } else if ago < FIRST_AGAIN_SECONDS
            && let Some(entry) = decode_entry(&signed.body)
            && let Ok(signer) = PublicKey::from_bytes(&entry.author)
        {
            self.note_renewal(&Counted::new(state, &entry, signer), stored_at);
        }
    }

    fn note_renewal(&mut self, counted: &Counted, now: u64) {
        if counted.purpose == Purpose::Renewal {
            self.renewed.note(counted.person, now, FIRST_AGAIN_SECONDS);
        }
    }

    /// Takes in what an entry stored at `now` did.
    pub fn follow(&mut self, effect: &Effect, now: u64) {
        if let Effect::MemberJoined(who) = effect {
            self.joined.note(*who, now, NEWCOMER_SECONDS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_identity::testing::Person;
    use moose_log::community::{self, invite_code_hash};

    const DAY: u64 = 24 * 3600;

    /// A log of Alice's that Bob joined and renamed himself in 300 times,
    /// at `made`.
    fn busy(made: u64) -> (Person, Vec<Signed>, Community) {
        let (alice, bob) = (Person::at(made), Person::at(made));
        let found = Change::Found(pb::Found {
            name: "Friends".into(),
            steps: alice.state.signed(),
            ..Default::default()
        });
        let found = community::sign_entry(alice.signer(), 0, None, made, found);
        let (mut state, _) = Community::found(&found).unwrap();
        let mut log = vec![found];
        let mut add = |by: &Person, change| {
            let (at, previous) = (state.head_sequence + 1, state.head_hash);
            let entry = community::sign_entry(by.signer(), at, Some(previous), made, change);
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
            steps: bob.state.signed(),
            ..Default::default()
        };
        add(&bob, Change::Join(join));
        for n in 0..300 {
            let nickname = pb::SetNickname {
                member: bob.id().to_vec(),
                nickname: format!("n{n}"),
                ..Default::default()
            };
            add(&bob, Change::SetNickname(nickname));
        }
        (bob, log, state)
    }

    /// How long Bob waits at `now` for one more entry, his log read back
    /// with every entry stored at `stored`.
    fn waits(made: u64, stored: u64, now: u64) -> Option<u64> {
        let (bob, log, state) = busy(made);
        let mut allowance = LogAllowance::default();
        let (mut replayed, _) = Community::found(&log[0]).unwrap();
        for entry in &log[1..] {
            allowance.count_stored(&replayed, entry, stored, now);
            allowance.follow(&replayed.apply(entry).unwrap().effect, stored);
        }
        let entry = CommunityEntry::decode(log.last().unwrap().body.as_slice()).unwrap();
        let bytes = log.last().unwrap().encoded_len();
        let over = allowance.check(&state, &entry, bob.id(), None, bytes, now);
        over.err().map(|over| over.wait)
    }

    #[test]
    fn a_log_read_back_counts_its_entries_from_when_they_were_stored_here() {
        let now = 100 * DAY;
        assert_eq!(waits(now, now, now), Some(216));
        // However much more than it allows a log holds already, the wait
        // is no longer.
        assert_eq!(waits(now - 216, now - 216, now), None);
        // Dating one back by a vouch gains nothing.
        assert_eq!(waits(now - 30 * DAY, now, now), Some(216));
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
            allowance.count(&state, &last, last.encoded_len(), None, now);
        }
        let over = allowance.check(&state, &entry, bob.id(), None, 300, now);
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
            allowance.count(&state, last, last.encoded_len(), None, now);
        }
        let mut refused = || {
            allowance
                .check(&state, &entry, bob.id(), None, 300, now)
                .unwrap_err()
        };
        let over = refused();
        assert_eq!((over.who, over.tell), (Whose::Members, true));
        assert_eq!(over.most, [bob.id()]);
        assert!(!refused().tell);
    }
}
