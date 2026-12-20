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
//!   getting rid of a thief, nor do many such moves hold up the rest.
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

use comvoip_core::community::{Community, EVERYONE, Effect, Member, Subject};
use comvoip_core::identity::verify_document;
use comvoip_core::keys::PublicKey;
use comvoip_core::permissions::Permissions;
use comvoip_proto::Message;
use comvoip_proto::v1::{self as pb, CommunityEntry, Signed, community_entry::Change};

use crate::budget::{ALL, Allowance, Budget, Spent};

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

/// What either may write together against a thief ([`Counted::limit`] past
/// [`ALL`]), beside [`TOGETHER`].
static RECOVERING_TOGETHER: Allowance = Allowance {
    count: 1_000.0,
    bytes: 1024.0 * KIB,
    seconds: 24.0 * HOUR,
};

/// As [`ALL`], for removing a device the log lists: a stolen one can't keep
/// itself from being removed by spending its owner's allowance.
const REMOVING: f64 = 1.5;
/// As [`ALL`], for what a recovery key signed: whoever holds someone's
/// stolen identity key can't keep them from it by spending all of the above.
const RECOVERING: f64 = 2.0;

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
    /// Whether this spell of refusals is to be logged: its first.
    pub tell: bool,
}

/// What those who manage nothing share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Shared {
    newcomers: bool,
    recovering: bool,
}

impl Shared {
    fn allowance(self) -> &'static Allowance {
        if self.recovering {
            &RECOVERING_TOGETHER
        } else {
            &TOGETHER
        }
    }
}

/// How an entry counts.
struct Counted {
    /// Who wrote it: for a move to a new key, who held the one it replaces.
    person: PublicKey,
    /// Their key in the member list, if they are in it. It differs when a
    /// thief moved them to a key and they dispute it, as the holder of the
    /// one before: then what the thief spent isn't theirs.
    member: Option<PublicKey>,
    /// As one who manages the space, or the channel the entry is for. What
    /// someone spent of one allowance they don't owe of the other, so one
    /// who was just given a role can use it.
    manages: bool,
    bytes: usize,
    limit: f64,
}

impl Counted {
    fn new(state: &Community, entry: &CommunityEntry, signer: PublicKey, bytes: usize) -> Self {
        let change = entry.change.as_ref();
        // A statement that names someone else's key is refused when the
        // entry is applied, and counts for nothing then.
        let person = match change {
            Some(Change::RotateIdentity(r)) if !state.is_member(&signer) => {
                replaced(r).unwrap_or(signer)
            }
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
            bytes,
            limit: match change {
                Some(Change::RotateIdentity(_) | Change::ChangeRecovery(_)) => RECOVERING,
                Some(Change::UpdateIdentity(u)) if removes_a_device(state, &person, u) => REMOVING,
                _ => ALL,
            },
        }
    }

    fn allowance(&self) -> &'static Allowance {
        if self.manages { &MANAGER } else { &MEMBER }
    }
}

/// Whether `who` owns the space or holds a role that manages it. What
/// @everyone holds makes no one a manager here: new identities hold it too.
fn manages(state: &Community, who: &PublicKey) -> bool {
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
fn replaced(r: &pb::RotateIdentity) -> Option<PublicKey> {
    let statement = pb::RotationStatement::decode(r.statement.as_ref()?.body.as_slice()).ok()?;
    PublicKey::from_bytes(&statement.old_identity_key).ok()
}

/// What each person spent of their allowances in one space, and those who
/// manage nothing of theirs together.
#[derive(Debug, Default)]
pub struct LogAllowance {
    /// By person, as a manager or not.
    each: Budget<(PublicKey, bool)>,
    shared: Budget<Shared>,
    /// When this server stored the joins of the last day or so.
    joined: HashMap<PublicKey, u64>,
    /// Joins held when those older were last dropped.
    swept: usize,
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
        let counted = Counted::new(state, entry, signer, bytes);
        if let Some(shared) = self.shared(&counted, now) {
            let of = shared.allowance();
            let spent = self.shared.of(shared, of, now);
            if let Some(wait) = spent.wait(of, bytes, ALL, now) {
                return Err(Over {
                    wait,
                    who: if shared.newcomers {
                        Whose::Newcomers
                    } else {
                        Whose::Members
                    },
                    tell: spent.first_refusal(),
                });
            }
        }
        let Some(wait) = self.person_waits(&counted, now) else {
            return Ok(());
        };
        if let Some(voucher) = voucher.filter(|v| state.is_member(v))
            && self
                .person_waits(&Counted::new(state, entry, voucher, bytes), now)
                .is_none()
        {
            return Ok(());
        }
        Err(Over {
            wait,
            who: Whose::Person(counted.person),
            // Anyone may name a key their own is to replace: the owner is
            // told of a person only by what that person signed.
            tell: counted.person == signer && self.person(&counted, now).first_refusal(),
        })
    }

    /// What `counted` shares with others who manage nothing.
    fn shared(&self, counted: &Counted, now: u64) -> Option<Shared> {
        (!counted.manages).then(|| Shared {
            newcomers: counted.member.is_none_or(|member| {
                let joined = self.joined.get(&member);
                joined.is_some_and(|at| now.saturating_sub(*at) < NEWCOMER_SECONDS)
            }),
            recovering: counted.limit > ALL,
        })
    }

    fn person(&mut self, counted: &Counted, now: u64) -> &mut Spent {
        let key = (counted.person, counted.manages);
        self.each.of(key, counted.allowance(), now)
    }

    fn person_waits(&mut self, counted: &Counted, now: u64) -> Option<u64> {
        let (of, limit) = (counted.allowance(), counted.limit);
        self.person(counted, now)
            .wait(of, counted.bytes, limit, now)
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
        let Ok(entry) = CommunityEntry::decode(signed.body.as_slice()) else {
            return;
        };
        let Ok(signer) = PublicKey::from_bytes(&entry.author) else {
            return;
        };
        let mut counted = Counted::new(state, &entry, signer, bytes);
        if let Some(shared) = self.shared(&counted, now) {
            let of = shared.allowance();
            self.shared.of(shared, of, now).spend(of, bytes, ALL, now);
        }
        if self.person_waits(&counted, now).is_some()
            && let Some(voucher) = voucher
        {
            counted = Counted::new(state, &entry, voucher, bytes);
        }
        let (of, limit) = (counted.allowance(), counted.limit);
        self.person(&counted, now).spend(of, bytes, limit, now);
    }

    /// Counts an entry read from the log at `now`, that this server stored
    /// at `stored_at` on top of `state`.
    pub fn count_stored(&mut self, state: &Community, signed: &Signed, stored_at: u64, now: u64) {
        // All it spent is back by now.
        if now.saturating_sub(stored_at) >= TOGETHER.seconds as u64 {
            return;
        }
        self.count(state, signed, None, stored_at.min(now));
    }

    /// Takes in what an entry stored at `now` did.
    pub fn follow(&mut self, effect: &Effect, now: u64) {
        match effect {
            Effect::MemberJoined(who) => {
                if self.joined.len() > 2 * self.swept + 64 {
                    let newcomer = |at: &u64| now.saturating_sub(*at) < NEWCOMER_SECONDS;
                    self.joined.retain(|_, at| newcomer(at));
                    self.swept = self.joined.len();
                }
                self.joined.insert(*who, now);
            }
            // A person who moved to a new key spent what they did under the
            // old one, and is as new.
            Effect::IdentityRotated { old, new } => {
                for manages in [false, true] {
                    self.each.rename(&(*old, manages), (*new, manages));
                }
                if let Some(at) = self.joined.remove(old) {
                    self.joined.insert(*new, at);
                }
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
    use comvoip_core::address::Address;
    use comvoip_core::community::{invite_code_hash, sign_entry};
    use comvoip_core::identity::{DocumentContent, RecoveryKey, sign_document};
    use comvoip_core::keys::SigningKey;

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
            let domain = comvoip_core::address::Host::parse("new.example").unwrap();
            let hub = comvoip_core::community::Hub { domain, space: 1 };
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
}
