//! Where a conversation's hub belongs, by its members' measured round
//! trips and the candidate servers' load (record 0005, item 5).
//!
//! Every member device measures its round trip to the hub and to each
//! candidate server at most hourly while active, and shares the result
//! inside the conversation's encrypted group, so no server learns who can
//! reach which server. Each device keeps what it receives for 7 days and
//! runs the same rules over it:
//!
//! - A server's score at a time is the activity-weighted 75th percentile
//!   of the round trips of the devices measured then: each device's latest
//!   measurement at or before that time, within the 7 days kept.
//! - A candidate contends when its score has been at least 30% and 40 ms
//!   below the hub's, over the same devices, at every hour of the last 24,
//!   and the conversation last moved 7 days ago or more.
//! - The hub moves to the contender scoring lowest now whose load card is
//!   fresh and not full; a card missing, older than 5 minutes or more than
//!   5 minutes ahead counts as full.
//! - One device signs the move: among those that measured in the last 2
//!   hours, the one the hour of the day picks, so the members' devices
//!   don't race each other to it and a device that went away hands the
//!   turn on within the hour.
//!
//! Every function is pure: the caller passes the time, in Unix seconds.

use std::collections::{BTreeMap, BTreeSet};

use moose_crypto::keys::PublicKey;
use moose_identity::address::Host;

/// How often a device measures, at most.
pub const MEASURE_EVERY: u64 = 3600;
/// How long a measurement is kept and counts.
pub const KEPT: u64 = 7 * 24 * 3600;
/// How long a candidate must have been better before the hub moves.
pub const HELD_FOR: u64 = 24 * 3600;
/// How long after a move the hub stays put (as the old hub also enforces).
pub const MOVE_EVERY: u64 = 7 * 24 * 3600;
/// A candidate must score at most this share of the hub's score...
const BETTER_PERCENT: u64 = 70;
/// ...and at least this many milliseconds less.
const BETTER_MS: u32 = 40;
/// How far a load card's time may be from now before it counts as full.
pub const CARD_FRESH: u64 = 300;
/// A server with less spare CPU than this, in percent, is full.
pub const FULL_BELOW_CPU_SPARE: u32 = 10;
/// A device that measured this recently is active, and may sign a move.
pub const ACTIVE_WITHIN: u64 = 2 * 3600;
/// The most a measurement's activity weight counts for: one per hour
/// measured in the 7 days kept.
pub const MAX_WEIGHT: u32 = (KEPT / MEASURE_EVERY) as u32;

/// One device's round trips at one time, as it shared them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Measurement {
    pub device: PublicKey,
    /// When it measured, Unix seconds by its clock.
    pub at: u64,
    /// Milliseconds to each server it reached; a server it couldn't reach
    /// is absent.
    pub round_trips: BTreeMap<Host, u32>,
    /// How active the device has been: the hours it measured in the last
    /// 7 days, 1 to [`MAX_WEIGHT`] (clamped here).
    pub weight: u32,
}

/// A server's load card, as read and verified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Load {
    /// When the server measured it, Unix seconds by its clock.
    pub at: u64,
    /// Percent of its CPU left over, 0 to 100.
    pub cpu_spare_pct: u32,
}

impl Load {
    /// Whether the card says the server can take more, read at `now`.
    pub fn has_room(&self, now: u64) -> bool {
        now.abs_diff(self.at) <= CARD_FRESH && self.cpu_spare_pct >= FULL_BELOW_CPU_SPARE
    }
}

/// What placement weighs for one conversation.
pub struct Placement<'a> {
    /// The server hosting it now.
    pub hub: &'a Host,
    /// The servers it may move to; the hub, if listed, is passed over.
    pub candidates: &'a [Host],
    pub measurements: &'a [Measurement],
    /// When it last moved (its move entry's time), if ever.
    pub last_moved_at: Option<u64>,
}

impl Placement<'_> {
    /// The candidates that have held the margin over the hub at every hour
    /// of the last 24, by name; none within a week of the last move.
    pub fn contenders(&self, now: u64) -> Vec<Host> {
        if self
            .last_moved_at
            .is_some_and(|at| now < at.saturating_add(MOVE_EVERY))
        {
            return vec![];
        }
        let points: Vec<_> = (0..=HELD_FOR / 3600)
            .filter_map(|hour| now.checked_sub(hour * 3600))
            .map(|t| (t, latest_at(self.measurements, t)))
            .collect();
        if points.len() as u64 <= HELD_FOR / 3600 {
            return vec![];
        }
        let candidates: BTreeSet<&Host> =
            self.candidates.iter().filter(|c| *c != self.hub).collect();
        candidates
            .into_iter()
            .filter(|c| {
                points.iter().all(|(_, latest)| {
                    scores(latest, self.hub, c).is_some_and(|(hub, c)| better(c, hub))
                })
            })
            .cloned()
            .collect()
    }

    /// The server the hub should move to now, if any: the contender with
    /// the lowest score now whose card in `loads` has room.
    pub fn choose(&self, loads: &BTreeMap<Host, Load>, now: u64) -> Option<Host> {
        let latest = latest_at(self.measurements, now);
        self.contenders(now)
            .into_iter()
            .filter(|c| loads.get(c).is_some_and(|l| l.has_room(now)))
            .filter_map(|c| scores(&latest, self.hub, &c).map(|(_, score)| (score, c)))
            .min()
            .map(|(_, c)| c)
    }
}

/// Whether candidate score `c` beats hub score `hub` by the margin: at
/// least 30% and 40 ms lower.
fn better(c: u32, hub: u32) -> bool {
    u64::from(c) * 100 <= u64::from(hub) * BETTER_PERCENT && hub.saturating_sub(c) >= BETTER_MS
}

/// Each device's latest measurement at or before `t` and within the 7 days
/// before it.
fn latest_at(measurements: &[Measurement], t: u64) -> Vec<&Measurement> {
    let mut latest: BTreeMap<&PublicKey, &Measurement> = BTreeMap::new();
    for m in measurements {
        if m.at > t || t - m.at >= KEPT {
            continue;
        }
        let newer = latest.get(&m.device).is_none_or(|kept| m.at > kept.at);
        if newer {
            latest.insert(&m.device, m);
        }
    }
    latest.into_values().collect()
}

/// The hub's and `candidate`'s scores over the devices in `latest` that
/// reached both; `None` if none did.
fn scores(latest: &[&Measurement], hub: &Host, candidate: &Host) -> Option<(u32, u32)> {
    let mut at_hub = Vec::new();
    let mut at_candidate = Vec::new();
    for m in latest {
        if let (Some(&h), Some(&c)) = (m.round_trips.get(hub), m.round_trips.get(candidate)) {
            let weight = m.weight.clamp(1, MAX_WEIGHT);
            at_hub.push((h, weight));
            at_candidate.push((c, weight));
        }
    }
    Some((percentile_75(at_hub)?, percentile_75(at_candidate)?))
}

/// The weighted 75th percentile of `(value, weight)`: the smallest value
/// at or below which three quarters of the weight lies.
fn percentile_75(mut values: Vec<(u32, u32)>) -> Option<u32> {
    values.sort_unstable();
    let total: u64 = values.iter().map(|&(_, w)| u64::from(w)).sum();
    let mut below = 0u64;
    for (value, weight) in values {
        below += u64::from(weight);
        if below * 4 >= total * 3 {
            return Some(value);
        }
    }
    None
}

/// The device whose turn it is to sign a placement move at `now`: among the
/// devices that measured in the last 2 hours, ordered by key, the one the
/// hour picks. `None` while none has.
pub fn signer(measurements: &[Measurement], now: u64) -> Option<PublicKey> {
    let active: Vec<&PublicKey> = measurements
        .iter()
        .filter(|m| m.at <= now && now - m.at < ACTIVE_WITHIN)
        .map(|m| &m.device)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let turn = (now / 3600) % u64::try_from(active.len()).ok().filter(|&n| n > 0)?;
    active.get(usize::try_from(turn).ok()?).map(|&&k| k)
}

#[cfg(test)]
mod tests;
