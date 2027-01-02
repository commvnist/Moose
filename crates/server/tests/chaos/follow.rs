//! Whether an app that takes up a server's log in place of its own did so by the
//! owner's word, or else told its person of all that somebody gained there who
//! may not, by what it knew. It
//! is judged here in a way of its own, from both logs and from what the
//! person was told.
//!
//! Somebody is foul there once they hold less by the app's log than at the
//! last entry both have, or were given something by somebody foul, or came
//! in by a way that the app's log had closed. An entry of theirs that gives
//! anybody anything still there at the end has to have been told.

use std::collections::BTreeSet;

use moose_core::community::{Community, Hash, JoinPolicy, entry_hash, open_entry};
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_proto::v1::Signed;
use moose_proto::v1::community_entry::Change;

use super::world::World;

/// What an app's person knew before it took up what the server has.
pub struct Knew {
    log: Vec<Signed>,
    community: Community,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Gain {
    IsIn,
    May,
    Owns,
    HasKeys,
}

impl World {
    /// Looks at what the engines of `device` hold after whatever happened.
    pub fn watch_logs(&mut self, device: usize) {
        for s in 0..self.devices[device].seats.len() {
            let seat = &mut self.devices[device].seats[s];
            let Some(now) = seat.engine.community() else {
                continue;
            };
            let log = seat.engine.log();
            let Some(knew) = &mut seat.knew else {
                let community = now.clone();
                let log = log.to_vec();
                seat.knew = Some(Knew { log, community });
                continue;
            };
            if knew.community.head_hash == now.head_hash {
                continue;
            }
            let last = knew.log.last().map(entry_hash);
            let goes_on = log.get(knew.log.len() - 1).map(entry_hash) == last;
            if goes_on {
                knew.log.extend_from_slice(&log[knew.log.len()..]);
                knew.community = now.clone();
                continue;
            }
            let gained = gained(knew, log, now);
            let (community, log) = (now.clone(), log.to_vec());
            seat.knew = Some(Knew { log, community });
            let told = std::mem::take(&mut seat.agreed);
            let place = seat.place;
            let name = &self.devices[device].name;
            let mut wrong = Vec::new();
            for (gain, who) in &gained {
                let whose = self.people.iter().find(|p| p.keys.contains(who));
                let named = match whose {
                    Some(p) => told.iter().any(|text| text.contains(&p.name)),
                    None => !told.is_empty(),
                };
                // Their own app says "you".
                let own =
                    whose.is_some_and(|p| p.name == self.people[self.devices[device].person].name);
                if !named && !(own && !told.is_empty()) {
                    let whom = whose.map_or("somebody new", |p| p.name.as_str());
                    wrong.push(format!(
                        "{name} follows {place:?} without a word that {whom} there {gain:?} by somebody who may not; told {told:?}"
                    ));
                }
            }
            let how = match told.is_empty() {
                true => "unasked",
                false => "after it was asked",
            };
            self.tell(format!(
                "{} takes up the server's log of {place:?} {how}",
                self.devices[device].name
            ));
            self.wrong.extend(wrong);
        }
    }
}

fn may(c: &Community, who: &PublicKey) -> Permissions {
    match c.is_member(who) {
        true => c.base_permissions(who),
        false => Permissions::NONE,
    }
}

/// What people have by `log`, the server's, whose end is `now`, that came
/// from somebody who may not give it by what was known.
fn gained(knew: &Knew, log: &[Signed], now: &Community) -> BTreeSet<(Gain, PublicKey)> {
    let both = knew.log.iter().zip(log).take_while(|(a, b)| a == b).count();
    if both == 0 {
        return BTreeSet::new();
    }
    let ours = &knew.community;
    let mut c = Community::replay(&log[..both]).unwrap();
    let less = |c: &Community, who: &PublicKey| match ours.key_here(who, c) {
        None => true,
        Some(key) => {
            !may(c, who).minus(may(ours, &key)).is_empty()
                || c.acts_as_owner(who) && !ours.acts_as_owner(&key)
        }
    };
    let mut foul: BTreeSet<PublicKey> = c.members.keys().filter(|m| less(&c, m)).copied().collect();
    let mut foul_ways: BTreeSet<Hash> = BTreeSet::new();
    let mut foul_open = c.join_policy == JoinPolicy::Open && ours.join_policy != JoinPolicy::Open;
    let mut foul_offer = c.offered_to.is_some() && ours.offered_to != c.offered_to;
    let mut gains = BTreeSet::new();
    for signed in &log[both..] {
        let (entry, author) = open_entry(signed).unwrap();
        let before = c.clone();
        c.apply(signed).unwrap();
        // Whoever owns it by what the app knew said that it counts, and knew of
        // that too.
        if let Some(Change::NewBeginning(said)) = &entry.change
            && { said.known.chunks(32) }.any(|hash| *hash == ours.head_hash)
            && ours
                .key_here(&author, &before)
                .is_some_and(|key| ours.may_begin_anew(&key))
        {
            return BTreeSet::new();
        }
        let is_foul = match &entry.change {
            Some(Change::Join(join)) => match join.invite_code.is_empty() {
                true => foul_open,
                false => {
                    let way = moose_core::community::invite_code_hash(&join.invite_code);
                    foul_ways.contains(&way) || ours.invites.get(&way).is_some_and(|i| i.revoked)
                }
            },
            Some(Change::TakeOver(_)) => foul_offer,
            Some(Change::RotateIdentity(change)) => {
                let old = moose_core::community::key_replaced(change);
                let recovery = |c: &Community, who| Some(c.members.get(&who)?.identity.recovery());
                old.is_some_and(|old| {
                    let here = ours.key_here(&old, &before);
                    here.is_some_and(|here| recovery(ours, here) != recovery(&before, old))
                })
            }
            _ => foul.contains(&author),
        };
        if c.offer_changed != before.offer_changed {
            foul_offer = c.offered_to.is_some() && is_foul;
        }
        if c.join_policy != before.join_policy {
            foul_open = c.join_policy == JoinPolicy::Open && is_foul;
        }
        for way in c
            .invites
            .keys()
            .filter(|way| !before.invites.contains_key(*way))
        {
            if is_foul {
                foul_ways.insert(*way);
            }
        }
        for who in c.members.keys() {
            let new = !before.is_member(who);
            let more = !may(&c, who).minus(may(&before, who)).is_empty();
            let owns = c.owner == *who && before.owner != *who;
            if !new && !more && !owns {
                continue;
            }
            if !is_foul {
                foul.remove(who);
                continue;
            }
            foul.insert(*who);
            let rotated = matches!(entry.change, Some(Change::RotateIdentity(_)));
            gains.extend((new && !rotated).then_some((Gain::IsIn, *who)));
            gains.extend((new && rotated).then_some((Gain::HasKeys, *who)));
            gains.extend((more && !new).then_some((Gain::May, *who)));
            gains.extend(owns.then_some((Gain::Owns, *who)));
        }
    }
    gains.retain(|(gain, who)| {
        let here = ours.key_here(who, now);
        now.is_member(who)
            && match gain {
                Gain::IsIn => here.is_none(),
                Gain::HasKeys => here != Some(*who),
                Gain::Owns => now.owner == *who && here != Some(ours.owner),
                Gain::May => {
                    let had = here.map_or(Permissions::NONE, |here| may(ours, &here));
                    !may(now, who).minus(had).is_empty()
                }
            }
    });
    gains
}
