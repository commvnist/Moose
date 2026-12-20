//! How fast one person, and everyone together, may grow a space's log.
//!
//! A log is never pruned: every member's app and this server read and check
//! all of it, and past 64 MiB or 100,000 entries it can't be copied or moved
//! (moves.rs). So each person has an allowance of entries and bytes per
//! space, and those who manage nothing also share one for the space, since
//! new identities cost nothing to make where an invite or an open community
//! admits them.
//!
//! What is spent is read back from the log itself when a space is loaded, so
//! a restart refills nothing, and entries other processes store are counted
//! as they arrive.

use comvoip_core::community::{Community, Effect};
use comvoip_core::keys::PublicKey;
use comvoip_core::permissions::Permissions;
use comvoip_proto::Message;
use comvoip_proto::v1::{self as pb, CommunityEntry, Signed, community_entry::Change};

use crate::budget::{ALL, Allowance, Budget};

const HOUR: f64 = 3600.0;
const KIB: f64 = 1024.0;

/// What a member who manages nothing may write. Their app writes an entry
/// for an invite, a new nickname, joining, leaving and each change to their
/// devices, of 250 to 1,500 bytes: 200 is inviting 100 people twice over.
/// Once spent, one entry comes back every 216 seconds, within the five
/// minutes the app may go on offering the same one.
const MEMBER: Allowance = Allowance {
    count: 200.0,
    bytes: 128.0 * KIB,
    seconds: 12.0 * HOUR,
};

/// What one who manages the space may write: 500 channels with full topics
/// (about 1.3 MiB), their permissions for several roles, and the roles or
/// invites of a thousand people, all in one sitting.
const MANAGER: Allowance = Allowance {
    count: 5_000.0,
    bytes: 4096.0 * KIB,
    seconds: 12.0 * HOUR,
};

/// What those who manage nothing may write together: as many entries as a
/// community has members at most, so thousands may join or rename
/// themselves within the hour, while filling a log takes a week or more of
/// which the owner is told.
const TOGETHER: Allowance = Allowance {
    count: 10_000.0,
    bytes: 8192.0 * KIB,
    seconds: 24.0 * HOUR,
};

/// As [`ALL`], for moves and changes of keys signed by a recovery key:
/// whoever holds someone's stolen identity key can't keep them from it by
/// spending their allowance.
const RECOVERING: f64 = 2.0;

/// An entry refused for now.
#[derive(Debug, PartialEq, Eq)]
pub struct Over {
    /// Seconds until it fits, if nothing else is written meanwhile.
    pub wait: u64,
    /// Whose allowance is spent; `None`: the one shared.
    pub who: Option<PublicKey>,
    /// Whether this spell of refusals is to be logged: its first.
    pub tell: bool,
}

/// How an entry counts.
struct Counted {
    /// Who wrote it: a new key's holder, for the move to it.
    person: PublicKey,
    of: &'static Allowance,
    together: bool,
    bytes: usize,
    limit: f64,
}

impl Counted {
    fn new(state: &Community, entry: &CommunityEntry, signer: PublicKey, bytes: usize) -> Self {
        let change = entry.change.as_ref();
        let manages = manages(state, &signer);
        // Given for one channel as well as by a role.
        let moderating = match change {
            Some(Change::DeleteMessage(d)) => state
                .channel_permissions(&signer, d.channel, entry.created_at)
                .contains(Permissions::MANAGE_MESSAGES),
            _ => false,
        };
        Counted {
            person: match change {
                Some(Change::RotateIdentity(r)) if !state.is_member(&signer) => {
                    replaced(r).unwrap_or(signer)
                }
                _ => signer,
            },
            of: if manages || moderating {
                &MANAGER
            } else {
                &MEMBER
            },
            together: !manages,
            bytes,
            limit: match change {
                Some(Change::RotateIdentity(_) | Change::ChangeRecovery(_)) => RECOVERING,
                _ => ALL,
            },
        }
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

/// The key a move to a new one replaces, as its statement says.
fn replaced(r: &pb::RotateIdentity) -> Option<PublicKey> {
    let statement = pb::RotationStatement::decode(r.statement.as_ref()?.body.as_slice()).ok()?;
    PublicKey::from_bytes(&statement.old_identity_key).ok()
}

/// What each person spent of their allowance in one space, and those who
/// manage nothing of theirs together.
#[derive(Debug, Default)]
pub struct LogAllowance {
    spent: Budget<PublicKey>,
    /// Entries stored before then count for nothing by now.
    counts_from: u64,
}

impl LogAllowance {
    /// Nothing spent yet, for a log about to be read back at `now`.
    pub fn new(now: u64) -> Self {
        Self {
            counts_from: now.saturating_sub(TOGETHER.seconds as u64),
            ..Self::default()
        }
    }

    /// Whether `entry` by `signer`, `bytes` long, fits at `now`, on top of
    /// `state`; counts nothing. An entry another member vouches for
    /// (`voucher`) that its signer has no room for fits in theirs: a log
    /// restored from a backup is given back by whoever still holds it, and
    /// two accounts together gain nothing by it. Leaving always fits: it
    /// takes a join, which counted.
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
        let together = &mut self.spent.total;
        if counted.together
            && let Some(wait) = together.wait(&TOGETHER, bytes, counted.limit, now)
        {
            return Err(Over {
                wait,
                who: None,
                tell: together.first_refusal(),
            });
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
        let spent = self.spent.of(counted.person, counted.of, now);
        Err(Over {
            wait,
            who: Some(counted.person),
            tell: spent.first_refusal(),
        })
    }

    fn person_waits(&mut self, counted: &Counted, now: u64) -> Option<u64> {
        let spent = self.spent.of(counted.person, counted.of, now);
        spent.wait(counted.of, counted.bytes, counted.limit, now)
    }

    /// Counts an entry stored on top of `state`, as [`LogAllowance::check`]
    /// judged it.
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
        if counted.together {
            let together = &mut self.spent.total;
            together.spend(&TOGETHER, bytes, counted.limit, now);
        }
        if self.person_waits(&counted, now).is_some()
            && let Some(voucher) = voucher
        {
            counted = Counted::new(state, &entry, voucher, bytes);
        }
        let spent = self.spent.of(counted.person, counted.of, now);
        spent.spend(counted.of, bytes, counted.limit, now);
    }

    /// Counts an entry read back from the log, stored at `stored_at` on top
    /// of `state`.
    pub fn count_stored(&mut self, state: &Community, signed: &Signed, stored_at: u64) {
        if stored_at <= self.counts_from {
            return;
        }
        // A copy stored its whole log at once: each entry counts from when
        // it was made, if that is earlier.
        let made_at = CommunityEntry::decode(signed.body.as_slice()).map_or(0, |e| e.created_at);
        self.count(state, signed, None, stored_at.min(made_at));
    }

    /// Takes in what a counted entry did: a person who moved to a new key
    /// spent what they did under the old one.
    pub fn follow(&mut self, effect: &Effect) {
        if let Effect::IdentityRotated { old, new } = effect {
            self.spent.rename(old, *new);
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
    /// with every entry stored at `stored`.
    fn waits(made: u64, stored: u64, now: u64) -> Option<u64> {
        let (bob, log, state) = busy(made);
        let mut allowance = LogAllowance::new(now);
        let (mut replayed, _) = Community::found(&log[0]).unwrap();
        for entry in &log[1..] {
            allowance.count_stored(&replayed, entry, stored);
            allowance.follow(&replayed.apply(entry).unwrap().effect);
        }
        let entry = CommunityEntry::decode(log.last().unwrap().body.as_slice()).unwrap();
        let bytes = log.last().unwrap().encoded_len();
        let over = allowance.check(&state, &entry, bob.public(), None, bytes, now);
        over.err().map(|over| over.wait)
    }

    #[test]
    fn a_log_copied_here_counts_its_entries_from_when_they_were_made() {
        let now = 100 * DAY;
        // Years of entries a move just stored hold no one up, and it
        // refills nothing spent at the old server just before.
        assert_eq!(waits(now - 30 * DAY, now, now), None);
        assert_eq!(waits(now, now, now), Some(216));
        // However much more than it allows a log holds already, the wait
        // is no longer.
        assert_eq!(waits(now - 216, now - 216, now), None);
    }
}
