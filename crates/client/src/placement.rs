//! The round trips a conversation's member devices share inside its group
//! ([`pb::Measurements`]), as this device keeps them for 7 days to place
//! the hub by ([`comvoip_core::placement`]).

use std::collections::BTreeMap;

use comvoip_core::address::Host;
use comvoip_core::keys::PublicKey;
use comvoip_core::placement::{self, Measurement};
use comvoip_proto::v1 as pb;

/// Servers one measurement may name: a conversation's hub and its
/// candidates are its members' homes and their shared servers.
const MAX_SERVERS: usize = 32;
/// The longest round trip taken, in milliseconds.
const MAX_MS: u32 = 60_000;
/// How far ahead of the hub's clock a measurement's time may be.
const AHEAD: u64 = 300;
/// The most measurements kept: a group conversation's 10 members with a
/// few devices each, hourly for 7 days.
const MAX_KEPT: usize = 10_000;

/// The measurements of the last 7 days, at most one per device per hour.
#[derive(Default)]
pub struct Measured {
    list: Vec<Measurement>,
    /// As received, to save.
    saved: Vec<pb::KeptMeasurements>,
}

impl Measured {
    pub fn list(&self) -> &[Measurement] {
        &self.list
    }

    pub fn saved(&self) -> Vec<pb::KeptMeasurements> {
        self.saved.clone()
    }

    /// Keeps `m`, sent by `device` and stored by the hub at `server_time`
    /// (Unix seconds), if it is well formed, not ahead of the hub's clock,
    /// within the 7 days kept at `now`, and the first of its device's for
    /// its hour; returns whether it was kept.
    pub fn take(
        &mut self,
        device: PublicKey,
        m: &pb::Measurements,
        server_time: u64,
        now: u64,
    ) -> bool {
        if m.at > server_time.saturating_add(AHEAD)
            || m.at.saturating_add(placement::KEPT) <= now
            || m.round_trips.len() > MAX_SERVERS
        {
            return false;
        }
        let mut round_trips = BTreeMap::new();
        for r in &m.round_trips {
            let Ok(host) = Host::parse(&r.domain) else {
                return false;
            };
            if r.ms > MAX_MS {
                return false;
            }
            round_trips.insert(host, r.ms);
        }
        let hour = m.at / placement::MEASURE_EVERY;
        if self
            .list
            .iter()
            .any(|k| k.device == device && k.at / placement::MEASURE_EVERY == hour)
        {
            return false;
        }
        self.list.push(Measurement {
            device,
            at: m.at,
            round_trips,
            weight: m.activity_weight,
        });
        self.saved.push(pb::KeptMeasurements {
            device: device.to_vec(),
            measurements: Some(m.clone()),
        });
        self.expire(now);
        true
    }

    /// Drops what is older than 7 days at `now`, and the oldest past the
    /// most kept.
    fn expire(&mut self, now: u64) {
        let fresh = |at: u64| at.saturating_add(placement::KEPT) > now;
        self.list.retain(|m| fresh(m.at));
        self.saved
            .retain(|s| s.measurements.as_ref().is_some_and(|m| fresh(m.at)));
        if self.list.len() > MAX_KEPT {
            let mut times: Vec<u64> = self.list.iter().map(|m| m.at).collect();
            times.sort_unstable();
            let cut = times[self.list.len() - MAX_KEPT];
            self.list.retain(|m| m.at >= cut);
            self.saved
                .retain(|s| s.measurements.as_ref().is_some_and(|m| m.at >= cut));
        }
    }

    /// Whether `device` is due to measure at `now`: none of its own in the
    /// hour before. One from ahead of `now` (a clock set back) doesn't
    /// count.
    pub fn due(&self, device: &PublicKey, now: u64) -> bool {
        !self
            .list
            .iter()
            .any(|m| m.device == *device && m.at <= now && now - m.at < placement::MEASURE_EVERY)
    }

    /// The weight `device`'s measurement at `now` carries: the hours it
    /// measured in the 7 days before, this one included.
    pub fn weight(&self, device: &PublicKey, now: u64) -> u32 {
        let earlier = self
            .list
            .iter()
            .filter(|m| m.device == *device && m.at <= now && now - m.at < placement::KEPT)
            .count();
        u32::try_from(earlier + 1)
            .unwrap_or(u32::MAX)
            .min(placement::MAX_WEIGHT)
    }

    /// Takes back what [`Measured::saved`] gave, at `now`.
    pub fn restore(saved: Vec<pb::KeptMeasurements>, now: u64) -> Self {
        let mut measured = Self::default();
        for s in saved {
            let (Ok(device), Some(m)) = (PublicKey::from_bytes(&s.device), s.measurements) else {
                continue;
            };
            // Kept as received: the hub's time then is not saved, and a
            // measurement it took was not ahead of it.
            measured.take(device, &m, m.at, now);
        }
        measured
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comvoip_core::keys::SigningKey;

    const NOW: u64 = 1_800_000_000;

    fn measurements(at: u64) -> pb::Measurements {
        pb::Measurements {
            at,
            round_trips: vec![pb::RoundTrip {
                domain: "a.example".into(),
                ms: 40,
            }],
            activity_weight: 1,
        }
    }

    #[test]
    fn a_measurement_counts_once_an_hour_per_device_and_never_from_ahead_of_the_hub() {
        let device = SigningKey::generate().public();
        let mut kept = Measured::default();
        assert!(kept.take(device, &measurements(NOW - 10), NOW, NOW));
        // The same, seen again in history, or another within its hour.
        assert!(!kept.take(device, &measurements(NOW - 10), NOW, NOW));
        assert!(!kept.take(device, &measurements(NOW - 5), NOW, NOW));
        // Dated a day ahead of the hub, to stay the latest.
        assert!(!kept.take(device, &measurements(NOW + 86_400), NOW, NOW));
        assert_eq!(kept.list().len(), 1);
    }
}
