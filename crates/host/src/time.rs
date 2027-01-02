//! Points in time, by the machine's clock, in whole seconds and UTC.

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Seconds since 1970.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Moment(pub i64);

const DAY: i64 = 86_400;
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

impl Moment {
    /// Seconds from `earlier` until this; less than 0 if it is the later one.
    pub fn since(self, earlier: Moment) -> i64 {
        self.0.saturating_sub(earlier.0)
    }
    pub fn plus(self, more: Duration) -> Moment {
        Moment(
            self.0
                .saturating_add(i64::try_from(more.as_secs()).unwrap_or(i64::MAX)),
        )
    }
    /// Year, month, day, hour, minute and second.
    pub fn parts(self) -> (i64, u32, u32, u32, u32, u32) {
        let (day, second) = (self.0.div_euclid(DAY), self.0.rem_euclid(DAY));
        // Years that begin in March, in rounds of 400 years.
        let day = day + 719_468;
        let (round, of_round) = (day.div_euclid(146_097), day.rem_euclid(146_097));
        let year = (of_round - of_round / 1_460 + of_round / 36_524 - of_round / 146_096) / 365;
        let of_year = of_round - (365 * year + year / 4 - year / 100);
        let month = (5 * of_year + 2) / 153;
        let date = (of_year - (153 * month + 2) / 5 + 1) as u32;
        let month = if month < 10 { month + 3 } else { month - 9 } as u32;
        let year = year + round * 400 + i64::from(month <= 2);
        (
            year,
            month,
            date,
            (second / 3_600) as u32,
            (second / 60 % 60) as u32,
            (second % 60) as u32,
        )
    }
    /// None for a date there isn't.
    pub fn of(
        year: i64,
        month: u32,
        date: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> Option<Moment> {
        if !(1..=9_999).contains(&year)
            || !(1..=12).contains(&month)
            || hour > 23
            || minute > 59
            || second > 60
        {
            return None;
        }
        let years = if month <= 2 { year - 1 } else { year };
        let (round, of_round) = (years.div_euclid(400), years.rem_euclid(400));
        let from_march = i64::from(if month > 2 { month - 3 } else { month + 9 });
        let of_year = (153 * from_march + 2) / 5 + i64::from(date) - 1;
        let day =
            round * 146_097 + of_round * 365 + of_round / 4 - of_round / 100 + of_year - 719_468;
        let moment = Moment(day * DAY + i64::from(hour * 3_600 + minute * 60 + second));
        let whole = Moment(day * DAY).parts();
        ((whole.0, whole.1, whole.2) == (year, month, date)).then_some(moment)
    }
    /// 20270101T140312Z, as backups are named.
    pub fn stamp(self) -> String {
        let (year, month, date, hour, minute, second) = self.parts();
        format!("{year:04}{month:02}{date:02}T{hour:02}{minute:02}{second:02}Z")
    }
    pub fn from_stamp(text: &str) -> Option<Moment> {
        let bytes = text.as_bytes();
        if bytes.len() != 16 || bytes[8] != b'T' || bytes[15] != b'Z' {
            return None;
        }
        Moment::from_numbers(text, [(0, 4), (4, 6), (6, 8), (9, 11), (11, 13), (13, 15)])
    }
    /// 2027-01-01T14:03:12Z
    pub fn iso(self) -> String {
        let (year, month, date, hour, minute, second) = self.parts();
        format!("{year:04}-{month:02}-{date:02}T{hour:02}:{minute:02}:{second:02}Z")
    }
    /// The same, also with parts of a second, as Docker writes it.
    pub fn from_iso(text: &str) -> Option<Moment> {
        let bytes = text.as_bytes();
        if bytes.len() < 20 || bytes.last() != Some(&b'Z') || !text.is_ascii() {
            return None;
        }
        let marks = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
        if marks.iter().any(|(at, mark)| bytes[*at] != *mark) || !matches!(bytes[19], b'Z' | b'.') {
            return None;
        }
        Moment::from_numbers(
            text,
            [(0, 4), (5, 7), (8, 10), (11, 13), (14, 16), (17, 19)],
        )
    }
    /// "Mar  1 12:00:00 2027 GMT", as a certificate has it.
    pub fn from_certificate(text: &str) -> Option<Moment> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let [month, date, time, year, "GMT"] = words[..] else {
            return None;
        };
        let month = MONTHS.iter().position(|name| *name == month)? as u32 + 1;
        let mut time = time.splitn(3, ':').map(number);
        Moment::of(
            number(year)?.into(),
            month,
            number(date)?,
            time.next()??,
            time.next()??,
            time.next()??,
        )
    }
    /// "Fri, 01 Jan 2027 14:03:12 GMT", as web servers have it.
    pub fn from_http(text: &str) -> Option<Moment> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let [_, date, month, year, time, "GMT"] = words[..] else {
            return None;
        };
        Moment::from_certificate(&format!("{month} {date} {time} {year} GMT"))
    }
    /// For people: 1 Jan 2027 at 14:03 UTC
    pub fn words(self) -> String {
        let (year, month, date, hour, minute, _) = self.parts();
        format!(
            "{date} {} {year} at {hour:02}:{minute:02} UTC",
            MONTHS[month as usize - 1]
        )
    }

    fn from_numbers(text: &str, at: [(usize, usize); 6]) -> Option<Moment> {
        let mut read = [0; 6];
        for (into, (from, to)) in read.iter_mut().zip(at) {
            *into = number(text.get(from..to)?)?;
        }
        Moment::of(read[0].into(), read[1], read[2], read[3], read[4], read[5])
    }
}

/// Digits alone: `parse` would take a sign too.
fn number(text: &str) -> Option<u32> {
    if text.bytes().all(|b| b.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_come_back_as_they_went() {
        for (moment, iso) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (1_798_812_192, "2027-01-01T14:03:12Z"),
            (4_107_542_399, "2100-02-28T23:59:59Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
        ] {
            assert_eq!(Moment(moment).iso(), iso);
            assert_eq!(Moment::from_iso(iso), Some(Moment(moment)));
            assert_eq!(
                Moment::from_stamp(&Moment(moment).stamp()),
                Some(Moment(moment))
            );
        }
        // Every day of some 400 years, and a second in it.
        for day in 0..150_000 {
            let moment = Moment(day * DAY + day % DAY);
            assert_eq!(Moment::from_stamp(&moment.stamp()), Some(moment));
        }
        assert_eq!(Moment(1_798_812_192).words(), "1 Jan 2027 at 14:03 UTC");
        assert_eq!(
            Moment::from_iso("2027-01-01T14:03:12.123456789Z"),
            Some(Moment(1_798_812_192))
        );
        assert_eq!(
            Moment::from_certificate("Jan  1 14:03:12 2027 GMT"),
            Some(Moment(1_798_812_192))
        );
        assert_eq!(
            Moment::from_http("Fri, 01 Jan 2027 14:03:12 GMT"),
            Some(Moment(1_798_812_192))
        );
    }

    #[test]
    fn what_is_no_date_is_none() {
        for text in [
            "",
            "20270230T000000Z",
            "20271301T000000Z",
            "2027010aT000000Z",
            "20270101T240000Z",
            "+0270101T000000Z",
            "20270101T000000Z ",
        ] {
            assert_eq!(Moment::from_stamp(text), None, "{text}");
        }
        for text in [
            "2027-01-01T14:03:12",
            "2027-01-01T14:03:12+01:00",
            "2027-01-01 14:03:12Z",
            "2027-01-0\u{e9}T14:03:12Z",
        ] {
            assert_eq!(Moment::from_iso(text), None, "{text}");
        }
    }
}
