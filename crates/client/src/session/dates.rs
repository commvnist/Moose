//! How requests relayed through this device's home are dated, and when a
//! date is refused for being too far from the clock nobody sets. Owned by the
//! session module so the lowest module doesn't reach up into `messages`.

/// How often one request goes again for its date: once where the clock was set
/// while it was under way, and once by the other clock.
const DATE_TRIES: u8 = 2;
/// How far apart two dates are for a server to take only one of them, in s.
const FAR_SECONDS: u64 = 60;

/// The date of a request signed for the server a home passes it on to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Dated {
    pub at: u64,
    by_steady: bool,
    offset: Option<i64>,
    /// How often the request was refused for its date before.
    pub tries: u8,
}

/// By what those requests are dated: this device's clock, and once a server
/// refused one for that, the last date of that clock a server took and what
/// the clock nobody sets has counted since. Never by what a server says the
/// time is: one that lies could have requests signed for days to come.
#[derive(Default)]
pub(crate) struct RequestDates {
    /// How far this device's clock is from the one nobody sets, in ms.
    offset: Option<i64>,
    /// A date taken, and what the clock nobody sets said then, both in ms.
    taken: Option<(i64, i64)>,
    by_steady: bool,
    /// The other of the two was refused, and nothing taken since.
    refused: bool,
}

impl RequestDates {
    pub(crate) fn runs(&mut self, now_ms: u64, steady_ms: u64) {
        self.offset = Some(now_ms.cast_signed().wrapping_sub(steady_ms.cast_signed()));
    }

    fn date(&self, by_steady: bool, now_ms: u64) -> Option<u64> {
        if !by_steady {
            return Some(now_ms / 1_000);
        }
        let ((at, then), offset) = (self.taken?, self.offset?);
        let since = { now_ms.cast_signed() }.wrapping_sub(offset);
        let since = since.wrapping_sub(then).max(0);
        u64::try_from(at.saturating_add(since) / 1_000).ok()
    }

    /// The date of a request signed now.
    pub(crate) fn next(&mut self, now_ms: u64, tries: u8) -> Dated {
        let own = now_ms / 1_000;
        let steady = self.date(true, now_ms).filter(|_| self.by_steady);
        let steady = steady.filter(|at| at.abs_diff(own) > FAR_SECONDS);
        self.by_steady = steady.is_some();
        Dated {
            at: steady.unwrap_or(own),
            by_steady: self.by_steady,
            offset: self.offset,
            tries,
        }
    }

    pub(crate) fn was_taken(&mut self, dated: Dated) {
        self.refused = false;
        // Where the clock was set meanwhile, it isn't known which of the two
        // the date was by.
        if let (false, Some(offset)) = (dated.by_steady, dated.offset)
            && self.offset.is_some_and(|now| now.abs_diff(offset) < 1_000)
        {
            let at = dated.at.cast_signed().saturating_mul(1_000);
            self.taken = Some((at, at.wrapping_sub(offset)));
        }
    }

    /// A server refused a request for its date: whether it goes once more
    /// with another.
    pub(crate) fn was_refused(&mut self, dated: Dated, now_ms: u64) -> bool {
        if dated.tries >= DATE_TRIES {
            return false;
        }
        let far = |at: Option<u64>| at.is_some_and(|at| at.abs_diff(dated.at) > FAR_SECONDS);
        let set = { self.offset.zip(dated.offset) }
            .is_some_and(|(now, then)| now.abs_diff(then) > FAR_SECONDS * 1_000);
        if set && far(self.date(dated.by_steady, now_ms)) {
            // The clock was set since; that the answer took long is no such
            // thing.
            return true;
        }
        if self.by_steady == dated.by_steady {
            if self.refused {
                (self.refused, self.by_steady) = (false, false);
                return false;
            }
            (self.refused, self.by_steady) = (true, !dated.by_steady);
        }
        far(self.date(self.by_steady, now_ms))
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Each answer takes longer than two dates may be apart: the clock that
    /// went on meanwhile wasn't set.
    #[test]
    fn a_server_slow_to_refuse_a_date_is_asked_three_times_at_most() {
        for set in [0, 7_200_000] {
            let mut dates = RequestDates::default();
            let (mut now, mut steady) = (1_750_000_000_000, 5_000);
            dates.runs(now, steady);
            let first = dates.next(now, 0);
            dates.was_taken(first);
            let mut tries = 0;
            loop {
                let dated = dates.next(now, tries);
                (now, steady) = (now + 90_000 + set, steady + 90_000);
                dates.runs(now, steady);
                if !dates.was_refused(dated, now) {
                    break;
                }
                tries += 1;
                assert!(tries <= DATE_TRIES, "{set}");
            }
        }
    }
}
