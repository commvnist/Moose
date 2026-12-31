use super::*;
use moose_crypto::keys::SigningKey;

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
/// Some time well past the epoch.
const NOW: u64 = 1_800_000_000;

fn host(name: &str) -> Host {
    Host::parse(name).unwrap()
}

fn device() -> PublicKey {
    SigningKey::generate().public()
}

/// `device`'s measurement at `at`: `round_trips` by server name.
fn measured(device: PublicKey, at: u64, round_trips: &[(&str, u32)], weight: u32) -> Measurement {
    Measurement {
        device,
        at,
        round_trips: round_trips.iter().map(|&(h, ms)| (host(h), ms)).collect(),
        weight,
    }
}

/// `device` measuring every hour from `hours` hours before `NOW` to `NOW`,
/// with `round_trips` at each.
fn hourly(device: PublicKey, hours: u64, round_trips: &[(&str, u32)]) -> Vec<Measurement> {
    (0..=hours)
        .map(|h| measured(device, NOW - h * HOUR, round_trips, 1))
        .collect()
}

fn room() -> Load {
    Load {
        at: NOW - 30,
        cpu_spare_pct: 80,
    }
}

fn loads(cards: &[(&str, Load)]) -> BTreeMap<Host, Load> {
    cards.iter().map(|&(h, l)| (host(h), l)).collect()
}

fn choose(
    measurements: &[Measurement],
    candidates: &[&str],
    last_moved_at: Option<u64>,
    cards: &[(&str, Load)],
    now: u64,
) -> Option<String> {
    let hub = host("a.example");
    let candidates: Vec<Host> = candidates.iter().map(|c| host(c)).collect();
    Placement {
        hub: &hub,
        candidates: &candidates,
        measurements,
        last_moved_at,
    }
    .choose(&loads(cards), now)
    .map(|h| h.to_string())
}

#[test]
fn the_hub_moves_to_a_server_better_by_the_margin_for_a_whole_day() {
    // Two members' devices, each measuring hourly for a day.
    let mut all = hourly(device(), 24, &[("a.example", 150), ("b.example", 20)]);
    all.extend(hourly(
        device(),
        24,
        &[("a.example", 160), ("b.example", 30)],
    ));
    assert_eq!(
        choose(&all, &["b.example"], None, &[("b.example", room())], NOW).as_deref(),
        Some("b.example")
    );
}

#[test]
fn a_server_must_be_both_30_percent_and_40_ms_better() {
    for (hub, candidate, moves) in [
        // Exactly 30% and 60 ms better.
        (200, 140, true),
        // Exactly 40 ms and 40% better.
        (100, 60, true),
        // 35% but only 35 ms better.
        (100, 65, false),
        // 50 ms but only 25% better.
        (200, 150, false),
    ] {
        let all = hourly(
            device(),
            24,
            &[("a.example", hub), ("b.example", candidate)],
        );
        assert_eq!(
            choose(&all, &["b.example"], None, &[("b.example", room())], NOW).is_some(),
            moves,
            "hub {hub} ms, candidate {candidate} ms"
        );
    }
}

#[test]
fn a_server_better_for_less_than_a_day_waits() {
    let near = [("a.example", 150), ("b.example", 20)];
    let d = device();
    // Measured for 23 hours only.
    let all = hourly(d, 23, &near);
    assert_eq!(
        choose(&all, &["b.example"], None, &[("b.example", room())], NOW),
        None
    );
    // A day of measurements, but 12 hours ago the candidate was no better.
    let mut all = hourly(d, 24, &near);
    all[12].round_trips.insert(host("b.example"), 150);
    assert_eq!(
        choose(&all, &["b.example"], None, &[("b.example", room())], NOW),
        None
    );
    // With that hour as it should be, it moves.
    all[12].round_trips.insert(host("b.example"), 20);
    assert!(choose(&all, &["b.example"], None, &[("b.example", room())], NOW).is_some());
}

#[test]
fn the_hub_moves_at_most_once_a_week() {
    let all = hourly(device(), 24, &[("a.example", 150), ("b.example", 20)]);
    let card = [("b.example", room())];
    assert_eq!(
        choose(&all, &["b.example"], Some(NOW - 7 * DAY + 1), &card, NOW),
        None
    );
    assert!(choose(&all, &["b.example"], Some(NOW - 7 * DAY), &card, NOW).is_some());
}

#[test]
fn a_full_stale_or_missing_load_card_passes_the_server_over() {
    let all = hourly(
        device(),
        24,
        &[("a.example", 150), ("b.example", 20), ("c.example", 60)],
    );
    let candidates = ["b.example", "c.example"];
    let at = |at, cpu_spare_pct| Load { at, cpu_spare_pct };
    for (b, why) in [
        (Some(at(NOW - 30, 9)), "full"),
        (Some(at(NOW - CARD_FRESH - 1, 80)), "stale"),
        (Some(at(NOW + CARD_FRESH + 1, 80)), "from the future"),
        (None, "missing"),
    ] {
        let mut cards = vec![("c.example", room())];
        cards.extend(b.map(|b| ("b.example", b)));
        assert_eq!(
            choose(&all, &candidates, None, &cards, NOW).as_deref(),
            Some("c.example"),
            "b.example's card {why}"
        );
    }
    // With room at both, the nearer is chosen; with room at the edges too.
    let cards = [
        ("b.example", at(NOW - CARD_FRESH, FULL_BELOW_CPU_SPARE)),
        ("c.example", room()),
    ];
    assert_eq!(
        choose(&all, &candidates, None, &cards, NOW).as_deref(),
        Some("b.example")
    );
}

#[test]
fn the_score_is_the_activity_weighted_75th_percentile() {
    // Three devices near b.example that are rarely on, and one far from it
    // that is on every hour: the busy one decides.
    let near = [("a.example", 150), ("b.example", 20)];
    let far = [("a.example", 100), ("b.example", 300)];
    let mut all = Vec::new();
    for _ in 0..3 {
        all.extend(
            hourly(device(), 24, &near)
                .into_iter()
                .map(|m| Measurement { weight: 1, ..m }),
        );
    }
    let busy = device();
    let busy_hours = |weight| {
        hourly(busy, 24, &far)
            .into_iter()
            .map(move |m| Measurement { weight, ..m })
    };
    let card = [("b.example", room())];
    let mut weighted = all.clone();
    weighted.extend(busy_hours(MAX_WEIGHT));
    assert_eq!(choose(&weighted, &["b.example"], None, &card, NOW), None);
    // Weighted alike, three of four are near b.example: at the 75th
    // percentile it is 20 ms against 150.
    all.extend(busy_hours(1));
    assert!(choose(&all, &["b.example"], None, &card, NOW).is_some());
}

#[test]
fn one_active_device_signs_the_move_whatever_order_measurements_came_in() {
    let devices: Vec<PublicKey> = (0..3).map(|_| device()).collect();
    let mut sorted = devices.clone();
    sorted.sort();
    // Each measures hourly; another last measured 2 hours before.
    let mut all: Vec<Measurement> = devices
        .iter()
        .flat_map(|&d| (0..3).map(move |h| measured(d, NOW + h * HOUR, &[], 1)))
        .collect();
    let away = device();
    all.push(measured(away, NOW - ACTIVE_WITHIN, &[], 1));
    let hour = NOW - NOW % HOUR;
    let turns: Vec<PublicKey> = (0..3)
        .map(|h| signer(&all, hour + h * HOUR + 10).unwrap())
        .collect();
    // Every device in turn, by the hour, and never the one away.
    let mut taken = turns.clone();
    taken.sort();
    assert_eq!(taken, sorted);
    all.reverse();
    let again: Vec<PublicKey> = (0..3)
        .map(|h| signer(&all, hour + h * HOUR + 10).unwrap())
        .collect();
    assert_eq!(turns, again);
    assert_eq!(signer(&all[..1], NOW), None, "only the device away");
    assert_eq!(all[0].device, away);
}
