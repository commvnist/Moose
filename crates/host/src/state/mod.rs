//! What is known of the server, and the journal of a change under way. Both
//! are one record, so one write changes both.
//!
//! [`Store`] keeps it; whoever writes it has the [`locks::Lock`] on changes.
//! Fields may be added with `#[serde(default)]`. None changes its meaning: a
//! newer program reads what an older one wrote.

pub mod locks;
mod store;

#[cfg(test)]
pub use store::newest_of;
pub use store::{Store, read};

use crate::{machine::Uptime, release::history::Remembered, time::Moment};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, str::FromStr};

/// How many releases that wait are remembered.
pub const MOST_SEEN: usize = 20;
/// The longest text the state takes from anywhere.
pub const LONGEST: usize = 2_000;

/// Which set: 1, 2, 3 and so on, none of them twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SetNumber(pub u32);

impl fmt::Display for SetNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// 0.19.0. In order: 0.9.0 is before 0.10.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version(pub u32, pub u32, pub u32);

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

impl FromStr for Version {
    type Err = String;
    fn from_str(text: &str) -> Result<Version, String> {
        let wrong = || "a version is three numbers with dots between".to_string();
        let mut numbers = text.split('.').map(|part| {
            let plain =
                part.bytes().all(|b| b.is_ascii_digit()) && (part == "0" || !part.starts_with('0'));
            if plain {
                part.parse().map_err(|_| wrong())
            } else {
                Err(wrong())
            }
        });
        let mut next = || numbers.next().unwrap_or_else(|| Err(wrong()));
        let version = Version(next()?, next()?, next()?);
        if numbers.next().is_some() {
            Err(wrong())
        } else {
            Ok(version)
        }
    }
}

impl TryFrom<String> for Version {
    type Error = String;
    fn try_from(text: String) -> Result<Version, String> {
        text.parse()
    }
}

impl From<Version> for String {
    fn from(version: Version) -> String {
        version.to_string()
    }
}

/// What the owner wants of the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Wanted {
    Running,
    #[default]
    Stopped,
    /// It went to another machine, and nothing starts it here.
    Moved,
    /// Its owner has all of it deleted.
    Gone,
}

/// A release that waits before it installs itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub version: Version,
    /// Of its SHA256SUMS: another under the same version is another release.
    pub sha256: String,
    pub urgent: bool,
    /// Seconds it has waited, by time this machine itself saw.
    pub waited: u64,
    /// When that was last added up.
    pub clock: Moment,
    pub uptime: Uptime,
}

/// Since when the server is kept from newer versions, after a rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hold {
    pub since: Moment,
    /// The version that was left.
    pub from: Version,
}

/// What was learned when the releases' page was last asked, for the owner.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// The newest there was, the day it was released, and when that was seen.
    pub newest: Option<Version>,
    pub date: Option<String>,
    pub asked: Option<Moment>,
    /// Since when it doesn't answer for all that wait.
    pub no_answer: Option<Moment>,
    /// Since when there is a newer one than ran here, where versions install
    /// themselves and none did.
    pub behind: Option<Moment>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Backups {
    /// The name of the last one that went well, and how long it took.
    pub last: Option<String>,
    pub seconds: u64,
    /// When one was last begun, whether it went well or not.
    pub tried: Option<Moment>,
    pub failed: Option<Failure>,
    /// The highest number a backup was given.
    pub number: u64,
    /// When PostgreSQL last read one through.
    pub read_through: Option<Moment>,
    /// The last one was made of a stopped server. Whoever starts it takes this
    /// back in the same write.
    pub at_rest: bool,
    /// The database was started for a backup alone, and has to stop again.
    pub woke: bool,
    pub copied: Option<Moment>,
    pub copy_failed: Option<Failure>,
    /// When copying was last begun, and the newest backup that got there.
    pub copy_tried: Option<Moment>,
    pub copied_last: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    /// The first time in a row.
    pub since: Moment,
    pub why: String,
    #[serde(default)]
    pub word: Word,
}

/// Why something failed, in one of a few words that the owner's app knows:
/// `why` may name a machine or a path, and stays here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Word {
    DiskFull,
    KeyDamaged,
    Database,
    Docker,
    Unreachable,
    Refused,
    #[default]
    Other,
}

/// How often something was tried, to try it ever more rarely.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tries {
    pub count: u32,
    pub last: Moment,
}

impl Tries {
    /// One more, now.
    pub fn after(before: Option<Tries>, now: Moment) -> Tries {
        Tries {
            count: before.map_or(0, |t| t.count).saturating_add(1),
            last: now,
        }
    }
    /// After 1 minute, 2, 4 and so on up to 64. A last try in the time to come
    /// is of a clock that was wrong, and counts for nothing.
    pub fn is_time_again(&self, now: Moment) -> bool {
        let gone = now.since(self.last);
        gone < 0 || gone >= 60 << self.count.saturating_sub(1).min(6)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum What {
    Install,
    Update,
    /// To the version before.
    Rollback,
    /// Settings that `set` or `private` changed, or the owner by hand.
    Settings,
    /// A backup takes the place of what is here.
    Restore,
}

/// How far a change is. Each says what is about to be done, and is written
/// before it is; each can be done twice without harm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    /// All is prepared, and the old set still runs.
    Begun,
    /// Only where the database changes: the server stops.
    Stopped,
    /// Only where the database changes: the databases change names.
    Swapped,
    /// `current` shows the new set.
    Placed,
    /// The containers are made anew, and have to get well.
    Started,
    /// It is well inside, and people are let in.
    Opened,
    /// It is well. From here on a change is finished, before here it is undone.
    Stays,
}

/// The journal: the change under way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub what: What,
    /// None at the first install: back is to nothing.
    pub from: Option<SetNumber>,
    pub to: SetNumber,
    pub step: Step,
    pub began: Moment,
    /// Where the server goes on with another database: for a restore, and for
    /// another version, which goes on with a copy. Which of these there are is
    /// asked of PostgreSQL.
    #[serde(default)]
    pub databases: Option<Swap>,
    /// The server answered over HTTPS before, and has to again.
    #[serde(default)]
    pub https: bool,
    /// How often it was tried to end it.
    #[serde(default)]
    pub tries: Option<Tries>,
}

/// The databases of such a change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Swap {
    /// What the backup is loaded into, or the copy goes to.
    pub beside: String,
    /// What the server's own is called once the other took its name.
    pub before: String,
}

/// What the run each minute started by itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Nights {
    /// When it last looked for a new version at night.
    pub last: Option<Moment>,
    /// Nights in a row on which a call put the new version off.
    pub put_off: u32,
    /// It waits for a call to end, tonight.
    pub waits: bool,
    /// When a backup was last made because its owner pressed the button.
    pub button: Option<Moment>,
    /// Since when a new version isn't installed at night though it may be:
    /// what it needs first went wrong, before the version itself was tried.
    pub stuck: Option<Moment>,
    /// When there was none to install, though the owner had pressed the button.
    pub asked_nothing: Option<Moment>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub wanted: Wanted,
    /// The set `current` shows, outside of a change.
    pub current: Option<SetNumber>,
    /// The last that got well, and the last of the version before it.
    pub good: Option<SetNumber>,
    pub before: Option<SetNumber>,
    /// The newest version that ever got well here. An older one isn't taken
    /// from the releases' page.
    pub newest_ran: Option<Version>,
    pub held: Option<Hold>,
    /// The highest number a change gave to a set.
    pub highest: u32,
    /// None: its owner wasn't asked yet.
    pub auto_update: Option<bool>,
    pub seen: Vec<Seen>,
    pub look: Look,
    /// The newest version that was tried and didn't get well.
    pub update_failed: Option<Version>,
    /// What was seen of the list that the releases bring.
    pub history: Remembered,
    pub backup: Backups,
    pub nights: Nights,
    /// The SHA-256 of a private server's next link, which works already and isn't
    /// the one it gives out yet.
    pub next_link: Option<String>,
    /// Restarts of parts that are stuck, by service.
    pub tries: BTreeMap<String, Tries>,
    /// What the next person at the keyboard is told, once.
    pub say: Option<String>,
    pub change: Option<Change>,
    /// A restore may have left something: a database beside the server's own,
    /// members' files that this one doesn't name, an unpacked export. Names the
    /// backup, which isn't cleared away meanwhile.
    pub restoring: Option<String>,
    /// A new volume for the databases that a restore fills in the place of a
    /// damaged one. Until the set that runs has it, it holds nothing of worth.
    pub new_volume: Option<String>,
    /// A first install is under way or was cut off: whatever there is of a
    /// server here is this install's, and may go.
    pub installing: bool,
}

impl State {
    /// What goes into a backup: what is true of the server, without what is only
    /// of this machine and this hour.
    pub fn facts(&self) -> State {
        State {
            change: None,
            tries: BTreeMap::new(),
            say: None,
            look: Look::default(),
            restoring: None,
            new_volume: None,
            ..self.clone()
        }
    }

    /// What can grow is cut, so that it always fits into its place.
    fn bound(&mut self) {
        if self.seen.len() > MOST_SEEN {
            self.seen
                .sort_by_key(|seen| std::cmp::Reverse(seen.version));
            self.seen.truncate(MOST_SEEN);
        }
        let failures = [&mut self.backup.failed, &mut self.backup.copy_failed];
        for text in failures
            .into_iter()
            .flatten()
            .map(|failure| &mut failure.why)
            .chain(&mut self.say)
        {
            if text.len() > LONGEST {
                let end = (0..=LONGEST)
                    .rev()
                    .find(|at| text.is_char_boundary(*at))
                    .unwrap_or(0);
                text.truncate(end);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_in_order_and_strict() {
        let version = |text: &str| text.parse::<Version>();
        assert!(version("0.9.10").unwrap() < version("0.10.0").unwrap());
        assert_eq!(version("0.19.0").unwrap().to_string(), "0.19.0");
        for wrong in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.03",
            "1.2.+3",
            "v1.2.3",
            "1.2.-3",
            "1..3",
            "1.2.3 ",
            "1.2.99999999999",
        ] {
            assert!(version(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_next_try_waits_twice_as_long_up_to_an_hour() {
        let mut tries = None;
        for minutes in [1, 2, 4, 8, 16, 32, 64, 64, 64] {
            let now = Tries::after(tries, Moment(1_000));
            assert!(
                !now.is_time_again(Moment(1_000 + minutes * 60 - 1)),
                "{minutes}"
            );
            assert!(now.is_time_again(Moment(1_000 + minutes * 60)), "{minutes}");
            assert!(now.is_time_again(Moment(999)));
            tries = Some(now);
        }
    }
}
