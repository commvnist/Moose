//! The list of all releases, which each of them brings as `RELEASES`, and what
//! a server remembers of it. So a release made for one victim alone shows:
//! either the next one doesn't go on from it, or nobody else has it.
//!
//! ```text
//! Moose releases, oldest first: ...                                  the line 0
//! 1 1.2.0 2027-01-20 <SHA-256 of its SHA256SUMS> <SHA-256 of the line before>
//! ```
//!
//! A release can't hold the sum of itself, so its own line isn't in the list it
//! brings, but follows from it: [`read`] puts it at the end. Its RELEASE says
//! `log <number> <SHA-256>` of the last line in the list, and so whoever signs a
//! release signs all before it. A line counts with the line feed at its end.
//!
//! The desktop app (`desktop/src/releaseHistory.js`) and the Android app
//! (`ReleaseHistory.java`) read the same and take the same. All three are tested
//! with `kept/reader-cases.tsv`.

use super::{Release, signature::Why};
use crate::{
    pipe::Sum,
    state::{State, Version},
    time::Moment,
};
use serde::{Deserialize, Serialize};

/// The list among a release's files.
pub const LIST: &str = "RELEASES";
/// Its first line.
pub const BEGIN: &str = "Moose releases, oldest first: number, version, date, SHA-256 of its SHA256SUMS, SHA-256 of the line before\n";
/// So many of the newest lines are remembered. A release that was taken back
/// leaves one before it as the newest, and that one is no stranger.
pub const REMEMBERED: usize = 20;
/// Of the list, in bytes.
const LONGEST: usize = 1_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    version: Version,
    sums: String,
}

/// A release and all before it. Its own line is the last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct History {
    lines: Vec<Line>,
    /// Of every line, the line 0 too.
    hashes: Vec<String>,
}

/// The newest line that was seen, and the sums of some before it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    pub number: u32,
    /// The last is of the line `number`, the one before it of the line before.
    pub hashes: Vec<String>,
}

/// Where a release's list and what is known part.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fork {
    /// The number of the line that differs.
    pub number: u32,
    pub here: String,
    pub there: String,
}

/// A release, by what names it for good.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Named {
    pub version: Version,
    /// Of its SHA256SUMS, if that is known.
    pub sha256: Option<String>,
}

/// A release that was refused, as it hides another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hides {
    pub version: Version,
    pub fork: Fork,
}

/// What the state keeps of all this.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remembered {
    pub known: Option<Known>,
    /// The release that a change brings, and the one that runs.
    pub taken: Option<Named>,
    pub runs: Option<Named>,
    /// Since when the one that runs isn't among the releases the page shows,
    /// and whether its owner was told.
    pub missing: Option<Moment>,
    pub missing_told: bool,
    /// What the page offers now, if it hides another.
    pub hides: Option<Hides>,
}

fn is_sum(word: &str) -> bool {
    word.len() == 64 && word.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// As it is written in the list: none of its numbers has more than six digits.
fn version(word: &str) -> Option<Version> {
    let version: Version = word.parse().ok()?;
    let most = version.0.max(version.1).max(version.2);
    (most < 1_000_000).then_some(version)
}

/// 2027-01-20, by its form alone.
fn is_day(word: &str) -> bool {
    word.len() == 10
        && word.bytes().enumerate().all(|(at, b)| match at {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
}

/// The list alone, every line of it, and that each goes on from the one before.
pub fn lines(list: &[u8]) -> Result<History, Why> {
    let broken = "its list of releases has a line that is none";
    if list.len() > LONGEST {
        return Err("its list of releases is too long");
    }
    let text = std::str::from_utf8(list).map_err(|_| "its list of releases isn't text")?;
    let rest = text
        .strip_prefix(BEGIN)
        .ok_or("its list of releases doesn't begin as one")?;
    let mut history = History {
        lines: Vec::new(),
        hashes: vec![Sum::of(BEGIN.as_bytes()).sha256],
    };
    for line in rest.split_inclusive('\n') {
        let words: Vec<&str> = line
            .strip_suffix('\n')
            .ok_or("its list of releases is cut short")?
            .split(' ')
            .collect();
        let [number, named, day, sums, before] = words[..] else {
            return Err(broken);
        };
        let version = version(named).filter(|_| is_day(day) && is_sum(sums));
        let version = version.ok_or(broken)?;
        if number != (history.number() + 1).to_string() || before != history.last() {
            return Err("its list of releases has a line that doesn't go on from the one before");
        }
        history.push(line, version, sums);
    }
    Ok(history)
}

/// What a release brings of its history: its RELEASE, the list beside it, and
/// the SHA-256 of its SHA256SUMS. Both files are as they were signed.
pub fn read(notice: &[u8], list: &[u8], sums: &str) -> Result<History, Why> {
    let notice = String::from_utf8_lossy(notice);
    let mut said = notice.split('\n');
    let version = said
        .next()
        .and_then(|line| version(line.strip_prefix("Moose v")?))
        .ok_or("its RELEASE doesn't say which version it is")?;
    let said: Vec<&str> = said.collect();
    let only = |word: &str| {
        let mut found = said.iter().filter_map(|line| line.strip_prefix(word));
        found.next().filter(|_| found.next().is_none())
    };
    let day = only("date ")
        .filter(|day| is_day(day))
        .ok_or("its RELEASE has no date")?;
    let mut history = lines(list)?;
    let ends = format!("{} {}", history.number(), history.last());
    if only("log ") != Some(ends.as_str()) {
        return Err("its RELEASE names another list of releases than the one beside it");
    }
    let own = format!(
        "{} {version} {day} {sums} {}\n",
        history.number() + 1,
        history.last()
    );
    history.push(&own, version, sums);
    Ok(history)
}

impl History {
    fn push(&mut self, line: &str, version: Version, sums: &str) {
        self.hashes.push(Sum::of(line.as_bytes()).sha256);
        self.lines.push(Line {
            version,
            sums: sums.to_string(),
        });
    }
    /// Of the last line.
    pub fn number(&self) -> u32 {
        self.lines.len() as u32
    }
    /// The SHA-256 of the last line.
    pub fn last(&self) -> &str {
        self.hashes.last().map_or("", String::as_str)
    }

    /// Whether all that is known is in it, or it is itself among what is known.
    /// A list that was cut short has another line where the cut is, and so is no
    /// release that was seen.
    pub fn goes_on_from(&self, known: &Known) -> Result<(), Fork> {
        let number = self.number().min(known.number);
        let there = self.hashes.get(number as usize);
        match (known.hash(number), there) {
            (Some(here), Some(there)) if here == there => Ok(()),
            (Some(here), Some(there)) => Err(Fork {
                number,
                here: here.to_string(),
                there: there.clone(),
            }),
            // From before all that is remembered.
            _ => Err(Fork {
                number: known.number,
                here: known.hashes.last().cloned().unwrap_or_default(),
                there: self.last().to_string(),
            }),
        }
    }

    /// What is known once this was seen, which goes on from what was.
    pub fn seen_after(&self, known: Option<&Known>) -> Known {
        if let Some(known) = known
            && known.number >= self.number()
        {
            return known.clone();
        }
        let from = self.hashes.len().saturating_sub(REMEMBERED);
        Known {
            number: self.number(),
            hashes: self.hashes[from..].to_vec(),
        }
    }

    /// Whether a release is this one or one before it. One that is older than
    /// the list itself can't be told, and counts as one.
    pub fn has(&self, version: Version, sums: Option<&str>) -> bool {
        self.lines.first().is_some_and(|one| version < one.version)
            || self
                .lines
                .iter()
                .any(|one| one.version == version && sums.is_none_or(|sums| one.sums == sums))
    }
}

impl Known {
    fn hash(&self, number: u32) -> Option<&str> {
        let back = self.number.checked_sub(number)? as usize;
        let at = self.hashes.len().checked_sub(back + 1)?;
        self.hashes.get(at).map(String::as_str)
    }
    /// Whether it is a line that was seen, which its signatures vouch for.
    pub fn has(&self, history: &History) -> bool {
        self.hash(history.number()) == Some(history.last())
    }
}

/// For the write before a change to this release begins: from then on it is
/// known, and is the one that [`updated`](super::updated) finds.
pub fn taken(state: &mut State, release: &Release) {
    let past = &mut state.history;
    if let Some(history) = &release.history {
        past.known = Some(history.seen_after(past.known.as_ref()));
    }
    past.taken = Some(Named {
        version: release.version(),
        sha256: Some(release.sha256().to_string()),
    });
}

/// For [`updated`](super::updated): a version got well.
pub(super) fn runs(state: &mut State, version: Version) {
    let past = &mut state.history;
    let taken = past.taken.take().filter(|taken| taken.version == version);
    let waited = || {
        let seen = state.seen.iter().find(|seen| seen.version == version)?;
        Some(Named {
            version,
            sha256: Some(seen.sha256.clone()),
        })
    };
    // Settings that changed bring the same version once more.
    let same = past.runs.take().filter(|runs| runs.version == version);
    past.runs = taken.or_else(waited).or(same).or(Some(Named {
        version,
        sha256: None,
    }));
    (past.missing, past.missing_told) = (None, false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::signature::{self, Keys};

    /// Of `kept/reader-cases.tsv`, which `scripts/reader-cases.mjs` writes and
    /// explains: the words of each case of this kind.
    fn cases(kind: &str) -> Vec<Vec<String>> {
        let unescaped = |word: &str| {
            word.replace("\\n", "\n")
                .replace("\\r", "\r")
                .replace("\\t", "\t")
        };
        let found: Vec<Vec<String>> = include_str!("kept/reader-cases.tsv")
            .lines()
            .map(|line| line.split('\t').map(unescaped).collect::<Vec<_>>())
            .filter(|words| words[0] == kind)
            .collect();
        assert!(!found.is_empty(), "no case of {kind}");
        found
    }

    fn known(words: &str) -> Option<Known> {
        let (number, hashes) = words.split_once(' ')?;
        Some(Known {
            number: number.parse().unwrap(),
            hashes: hashes.split(' ').map(str::to_string).collect(),
        })
    }

    #[test]
    fn reader_cases_log_goes_on_or_is_refused() {
        for case in cases("log") {
            let [_, name, notice, list, sums, before, expected] = &case[..] else {
                panic!("{case:?}")
            };
            let before = known(before);
            let said = match read(notice.as_bytes(), list.as_bytes(), sums) {
                Err(_) => "refused".to_string(),
                Ok(history) => match before.as_ref().map(|known| history.goes_on_from(known)) {
                    Some(Err(fork)) => {
                        format!("hides {} {} {}", fork.number, fork.here, fork.there)
                    }
                    _ => {
                        let after = history.seen_after(before.as_ref());
                        format!("taken {} {}", after.number, after.hashes.join(" "))
                    }
                },
            };
            assert_eq!(&said, expected, "{name}");
        }
    }

    #[test]
    fn reader_cases_a_release_is_among_them_or_not() {
        for case in cases("has") {
            let [_, name, notice, list, sums, version, its, expected] = &case[..] else {
                panic!("{case:?}")
            };
            let history = read(notice.as_bytes(), list.as_bytes(), sums).unwrap();
            let its = Some(its.as_str()).filter(|its| *its != "-");
            let has = history.has(version.parse().unwrap(), its);
            assert_eq!(has, expected == "yes", "{name}");
        }
    }

    #[test]
    fn reader_cases_signatures_are_enough_or_not() {
        for case in cases("signed") {
            let [_, name, signers, message, first, second, expected] = &case[..] else {
                panic!("{case:?}")
            };
            let files: Vec<Vec<u8>> = [first, second]
                .into_iter()
                .filter(|file| *file != "-")
                .map(|file| file.clone().into_bytes())
                .collect();
            let good = signature::needed(signers).is_ok_and(|needed| {
                let keys = Keys::read(signers).unwrap();
                signature::check(message.as_bytes(), &files, &keys, needed).is_ok()
            });
            assert_eq!(good, expected == "yes", "{name}");
        }
    }

    #[test]
    fn reader_cases_sums_are_read_or_not() {
        for case in cases("sums") {
            let [_, name, text, expected] = &case[..] else {
                panic!("{case:?}")
            };
            let read = super::super::notice::sums(text.as_bytes()).is_ok();
            assert_eq!(read, expected == "yes", "{name}");
        }
    }

    #[test]
    fn what_is_known_is_never_read_past_its_ends() {
        for (number, hashes) in [(0, 0), (5, 0), (0, 3), (1, 1), (u32::MAX, 1)] {
            let known = Known {
                number,
                hashes: vec!["x".into(); hashes],
            };
            let history = lines(BEGIN.as_bytes()).unwrap();
            assert!(history.goes_on_from(&known).is_err());
            assert!(!known.has(&history));
        }
    }
}
