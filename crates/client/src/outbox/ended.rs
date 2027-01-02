//! The number by which the server ends the send tokens of before
//! (`TokensEnded`), where somebody lost the right to send and the log doesn't
//! say so. All of a server's members are to hold the same one: a server that
//! gives one of them another could tell their texts by it, and one that
//! raises it all the time has apps fetch tokens just as they send. Every
//! message names the number its sender was told, and this compares.

use std::collections::VecDeque;

/// How long the number may take to reach everybody, seconds.
const REACHES_ALL_SECONDS: u64 = 5 * 60;
/// How often it may rise, and in how many seconds: that of the community's
/// tokens, and that of passes for lines ([`crate::line`]). What rose while this
/// device was away counts once.
const HOURLY: (usize, u64) = (6, 60 * 60);
const DAILY: (usize, u64) = (24, 24 * 60 * 60);
/// The most rises remembered.
const KEPT: usize = 32;

/// What this device was told of the number, and heard others name.
#[derive(Debug)]
pub(crate) struct Ended {
    /// Each number told, oldest first, and when by the server's clock.
    told: VecDeque<(u64, u64)>,
    /// A later one somebody named, and since when it is known.
    ahead: Option<(u64, u64)>,
    /// How often it may rise in how long.
    most: (usize, u64),
}

impl Default for Ended {
    fn default() -> Self {
        Self {
            told: VecDeque::new(),
            ahead: None,
            most: HOURLY,
        }
    }
}

/// Whether the server treats members as it should.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Judged {
    Fair,
    /// It may be telling them apart.
    Unfair,
}

impl Ended {
    /// For the number that ends passes for lines.
    pub(crate) fn daily() -> Self {
        Self {
            most: DAILY,
            ..Self::default()
        }
    }

    /// The newest this device was told, 0 before any.
    pub(crate) fn number(&self) -> u64 {
        self.told.back().map_or(0, |&(number, _)| number)
    }

    /// The server says `number` at `now`, its own time.
    pub(crate) fn told(&mut self, number: u64, now: u64) -> Judged {
        let before = self.number();
        if number == before || number == 0 {
            return Judged::Fair;
        }
        // An answer made before it rose may come after the word that it did.
        let newest = self.told.back().map_or(0, |&(_, at)| at);
        if number < before && now <= newest.saturating_add(REACHES_ALL_SECONDS) {
            return Judged::Fair;
        }
        let first = self.told.is_empty();
        if self.told.len() == KEPT {
            self.told.pop_front();
        }
        self.told.push_back((number, now));
        self.ahead = self.ahead.filter(|(ahead, _)| *ahead > number);
        // The first says what it was all along.
        let lately = self.told.iter().skip(1);
        let lately = lately.filter(|(_, at)| at.saturating_add(self.most.1) > now);
        if !first && (number < before || lately.count() > self.most.0) {
            Judged::Unfair
        } else {
            Judged::Fair
        }
    }

    /// Another member's message, stored at `stored`, names `number`; it is
    /// `now`, both by the server's clock.
    pub(crate) fn heard(&mut self, number: u64, stored: u64, now: u64) -> Judged {
        let mine = self.number();
        if mine == 0 || number == 0 || number == mine {
            return Judged::Fair;
        }
        let since = if number > mine {
            self.ahead.get_or_insert((number, now)).1
        } else {
            // Named long after this device was told of a later one.
            let later = self.told.iter().find(|(told, _)| *told > number);
            return match later {
                Some((_, at)) if stored > at.saturating_add(REACHES_ALL_SECONDS) => Judged::Unfair,
                _ => Judged::Fair,
            };
        };
        if now > since.saturating_add(REACHES_ALL_SECONDS) {
            Judged::Unfair
        } else {
            Judged::Fair
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_000_000;

    fn told(numbers: &[(u64, u64)]) -> Ended {
        let mut ended = Ended::default();
        for &(number, at) in numbers {
            assert_eq!(ended.told(number, at), Judged::Fair, "{number}");
        }
        ended
    }

    #[test]
    fn six_rises_in_an_hour_are_fair_and_a_seventh_is_not() {
        let mut ended = told(&[(3, T)]);
        for n in 1..=6 {
            assert_eq!(ended.told(3 + n, T + n * 60), Judged::Fair, "{n}");
        }
        assert_eq!(ended.told(10, T + 1_000), Judged::Unfair);

        let mut slower = told(&[(3, T)]);
        for n in 1..=40 {
            assert_eq!(slower.told(3 + n, T + n * 600), Judged::Fair, "{n}");
        }
    }

    #[test]
    fn passes_may_end_twenty_four_times_in_a_day_and_not_once_more() {
        let mut ended = Ended::daily();
        for n in 0..=24 {
            assert_eq!(ended.told(3 + n, T + n * 3_000), Judged::Fair, "{n}");
        }
        assert_eq!(ended.told(28, T + 80_000), Judged::Unfair);
        assert_eq!(ended.told(29, T + 200_000), Judged::Fair);
    }

    #[test]
    fn what_rose_while_away_counts_once_and_none_goes_back() {
        let mut ended = told(&[(3, T), (90, T + 10)]);
        assert_eq!(ended.told(90, T + 20), Judged::Fair);
        assert_eq!(ended.told(89, T + 30), Judged::Fair, "a late answer");
        assert_eq!(ended.number(), 90);
        assert_eq!(ended.told(89, T + 311), Judged::Unfair);
    }

    #[test]
    fn a_number_this_device_isnt_told_of_is_fair_for_five_minutes() {
        let mut ended = told(&[(3, T)]);
        assert_eq!(ended.heard(4, T + 10, T + 10), Judged::Fair);
        assert_eq!(ended.heard(4, T + 310, T + 310), Judged::Fair);
        assert_eq!(ended.heard(4, T + 311, T + 311), Judged::Unfair);

        let mut ended = told(&[(3, T)]);
        assert_eq!(ended.heard(4, T + 10, T + 10), Judged::Fair);
        assert_eq!(ended.told(4, T + 200), Judged::Fair);
        assert_eq!(ended.heard(4, T + 900, T + 900), Judged::Fair);
        assert_eq!(ended.heard(5, T + 900, T + 900), Judged::Fair);
    }

    #[test]
    fn an_earlier_number_is_fair_in_messages_of_then() {
        let mut ended = told(&[(3, T), (4, T + 1_000), (5, T + 2_000)]);
        for (number, stored, judged) in [
            (1, T - 90_000, Judged::Fair),
            (3, T + 1_300, Judged::Fair),
            (3, T + 1_301, Judged::Unfair),
            (4, T + 2_300, Judged::Fair),
            (4, T + 2_301, Judged::Unfair),
            (0, T + 9_000, Judged::Fair),
        ] {
            let now = T + 9_000;
            assert_eq!(ended.heard(number, stored, now), judged, "{number}");
        }
    }

    #[test]
    fn nothing_is_judged_before_the_server_said_any() {
        assert_eq!(Ended::default().heard(7, T, T + 9_000), Judged::Fair);
    }
}
