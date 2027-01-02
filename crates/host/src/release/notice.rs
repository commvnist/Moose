//! What a release says of itself: the sums of its files (SHA256SUMS, which is
//! signed) and its version, date and sizes (RELEASE, which is in those sums).

use super::signature::Why;
use crate::{state::Version, time::Moment};
use std::collections::BTreeMap;

/// A file of a release has a plain name, so none reaches into another folder
/// or is taken for an option.
fn is_name(name: &str) -> bool {
    name.len() <= 100
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// The SHA-256 of each file, by its name. One line that isn't as it should be
/// spoils all of it.
pub fn sums(text: &[u8]) -> Result<BTreeMap<String, String>, Why> {
    let text = std::str::from_utf8(text).map_err(|_| "its SHA256SUMS isn't text")?;
    let mut sums = BTreeMap::new();
    let lines = text
        .strip_suffix('\n')
        .ok_or("its SHA256SUMS is cut short")?;
    for line in lines.split('\n') {
        let (sum, name) = line
            .split_once("  ")
            .filter(|(sum, name)| {
                sum.len() == 64
                    && sum.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                    && is_name(name)
            })
            .ok_or("its SHA256SUMS has a line that is none")?;
        if sums.insert(name.to_string(), sum.to_string()).is_some() {
            return Err("its SHA256SUMS names a file twice");
        }
    }
    Ok(sums)
}

/// What RELEASE says. Words it doesn't know are left to newer programs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub version: Version,
    /// The day it was released, as it says itself: 2027-01-02
    pub date: Option<String>,
    /// It mends something that can't wait.
    pub urgent: bool,
    /// The lowest version a server may go back to from this one.
    pub back_to: Option<Version>,
    /// In bytes, by the file's name.
    pub sizes: BTreeMap<String, u64>,
}

pub fn notice(text: &[u8]) -> Result<Notice, Why> {
    let text = std::str::from_utf8(text).map_err(|_| "its RELEASE isn't text")?;
    let mut lines = text.lines();
    let version = lines
        .next()
        .and_then(|line| line.strip_prefix("Moose v")?.parse().ok())
        .ok_or("its RELEASE doesn't say which version it is")?;
    let mut notice = Notice {
        version,
        date: None,
        urgent: false,
        back_to: None,
        sizes: BTreeMap::new(),
    };
    for line in lines {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "urgent" => notice.urgent = rest == "yes",
            "date" => {
                let is_day = Moment::from_iso(&format!("{rest}T00:00:00Z")).is_some();
                notice.date = is_day.then(|| rest.to_string());
            }
            "back-to" => {
                let version = rest.parse().ok().filter(|back| *back <= version);
                notice.back_to = Some(version.ok_or("its RELEASE has a back-to that is none")?);
            }
            "size" => {
                let (bytes, name) = rest
                    .split_once(' ')
                    .filter(|(bytes, name)| {
                        bytes.bytes().all(|b| b.is_ascii_digit()) && is_name(name)
                    })
                    .and_then(|(bytes, name)| Some((bytes.parse().ok()?, name)))
                    .ok_or("its RELEASE has a size that is none")?;
                if notice.sizes.insert(name.to_string(), bytes).is_some() {
                    return Err("its RELEASE names a size twice");
                }
            }
            _ => {}
        }
    }
    Ok(notice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_are_read_line_by_line_or_not_at_all() {
        let kept = sums(include_bytes!("kept/SHA256SUMS")).unwrap();
        assert_eq!(
            kept["RELEASE"],
            crate::pipe::Sum::of(include_bytes!("kept/RELEASE")).sha256
        );
        let sum = "a".repeat(64);
        assert!(sums(format!("{sum}  a\n{sum}  b.c-d_e\n").as_bytes()).is_ok());
        for wrong in [
            String::new(),
            "\n".into(),
            format!("{sum}  a"),
            format!("{sum}  a\n\n"),
            format!("{sum}  a\r\n"),
            format!("{sum} *a\n"),
            format!("{sum} a\n"),
            format!("{sum}   a\n"),
            format!("\\{sum}  a\n"),
            format!("{}  a\n", "A".repeat(64)),
            format!("{}  a\n", "a".repeat(63)),
            format!("{sum}  ../a\n"),
            format!("{sum}  /a\n"),
            format!("{sum}  .a\n"),
            format!("{sum}  -a\n"),
            format!("{sum}  a b\n"),
            format!("{sum}  \n"),
            format!("{sum}  a\n{}  a\n", "b".repeat(64)),
            format!("{sum}  {}\n", "a".repeat(101)),
        ] {
            assert!(sums(wrong.as_bytes()).is_err(), "{wrong:?}");
        }
        assert!(sums(&[0xff]).is_err());
    }

    #[test]
    fn a_release_says_its_version_and_the_rest_is_looked_at() {
        let kept = notice(include_bytes!("kept/RELEASE")).unwrap();
        assert_eq!(kept.version, Version(0, 20, 0));
        assert_eq!(kept.date.as_deref(), Some("2027-01-02"));
        assert_eq!(kept.back_to, Some(Version(0, 19, 0)));
        assert!(kept.urgent && kept.sizes["compose.yaml"] == 9);
        let plain = notice(b"Moose v1.2.3\nnew words\n").unwrap();
        assert!(!plain.urgent && plain.date.is_none() && plain.sizes.is_empty());
        // Other words don't make one urgent, and a date is one or none.
        for line in ["urgent", "urgent no", "urgent yes ", "Urgent yes"] {
            assert!(
                !notice(format!("Moose v1.2.3\n{line}\n").as_bytes())
                    .unwrap()
                    .urgent
            );
        }
        let dated = notice(b"Moose v1.2.3\ndate 2027-02-30\n").unwrap();
        assert_eq!(dated.date, None);
        for wrong in [
            "",
            "Moose 1.2.3",
            "Moose v1.2",
            "Moose v1.2.3 ",
            " Moose v1.2.3",
            "commit x\nMoose v1.2.3",
            "Moose v1.2.3\nsize x a",
            "Moose v1.2.3\nsize +5 a",
            "Moose v1.2.3\nsize  a",
            "Moose v1.2.3\nsize 99999999999999999999999 a",
            "Moose v1.2.3\nsize 5 ../a",
            "Moose v1.2.3\nsize 5 a\nsize 6 a",
            "Moose v1.2.3\nback-to 1.2.4",
            "Moose v1.2.3\nback-to all",
        ] {
            assert!(notice(wrong.as_bytes()).is_err(), "{wrong:?}");
        }
    }
}
