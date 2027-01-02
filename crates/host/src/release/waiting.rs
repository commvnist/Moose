//! Which version installs itself at night, and when.
//!
//! A version waits before that, so that a fault others meet first, or a release
//! that shouldn't be, can still be taken back. The wait is time this machine
//! itself saw go by since it first saw exactly these signed sums: neither the
//! date a release gives nor its number shortens it.

use super::{Release, Releases, Source, Which, history, is_false, shown};
use crate::{
    fault::{Done, Fault, Kind},
    log,
    machine::{Machine, Secret, Uptime, settings_in},
    output::{Exit, Talk, Trouble},
    state::{MOST_SEEN, Seen, State, Store, Version, locks},
    time::Moment,
};
use std::{cmp::Reverse, collections::BTreeMap};

const DAY: u64 = 86_400;
/// So long one waits that is marked urgent, and one the owner asked for.
const URGENT: u64 = DAY;
const ASKED: u64 = DAY / 2;
/// The setting for all others, in days from 1 to 30.
const DAYS: &str = "MOOSE_UPDATE_DAYS";

/// How long versions wait here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wait {
    pub days: u64,
    /// The owner asked for the next one tonight.
    pub asked: bool,
}

impl Wait {
    pub fn of(settings: &BTreeMap<String, Secret>, asked: bool) -> Wait {
        let days = settings
            .get(DAYS)
            .filter(|days| days.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|days| days.parse().ok())
            .filter(|days| (1..=30).contains(days));
        Wait {
            days: days.unwrap_or(3),
            asked,
        }
    }
    fn seconds(&self, urgent: bool) -> u64 {
        let wait = if urgent { URGENT } else { self.days * DAY };
        if self.asked { wait.min(ASKED) } else { wait }
    }
}

/// A version that waits, and what it still lacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Next {
    pub version: Version,
    pub sha256: String,
    pub urgent: bool,
    /// Seconds, 0 if it waited long enough.
    pub lacks: u64,
}

/// A look at both clocks.
struct Glance {
    clock: Moment,
    uptime: Uptime,
}

impl Glance {
    fn now(machine: &Machine) -> Done<Glance> {
        Ok(Glance {
            clock: machine.clock.now(),
            uptime: machine.clock.uptime()?,
        })
    }
    /// The seconds since a version was last looked at. While the machine runs
    /// on, its clock may be set to anything, and doesn't count. Over a start it
    /// is all there is, so it counts for a day at most.
    fn since(&self, seen: &Seen) -> u64 {
        if self.uptime.boot == seen.uptime.boot {
            self.uptime.seconds.saturating_sub(seen.uptime.seconds)
        } else {
            let gone = self.clock.since(seen.clock);
            u64::try_from(gone).unwrap_or(0).min(DAY)
        }
    }
    fn seen(&self, release: &Release) -> Seen {
        Seen {
            version: release.version(),
            sha256: release.sha256().to_string(),
            urgent: release.is_urgent(),
            waited: 0,
            clock: self.clock,
            uptime: self.uptime.clone(),
        }
    }
}

/// What the page has for a version.
enum Offer {
    /// What it had before.
    Same,
    Other(Box<Release>),
    /// The page says that it isn't there, or has a false one.
    None,
    NoAnswer,
}

/// What can install itself next, the newest first: newer than all that ran
/// here, and than the last that didn't start.
pub fn offers(machine: &Machine, state: &State, wait: &Wait) -> Done<Vec<Next>> {
    let now = Glance::now(machine)?;
    let Some(ran) = state.newest_ran else {
        return Ok(Vec::new());
    };
    let above = ran.max(state.update_failed.unwrap_or(ran));
    let mut offers: Vec<Next> = state
        .seen
        .iter()
        .filter(|seen| seen.version > above)
        .map(|seen| Next {
            version: seen.version,
            sha256: seen.sha256.clone(),
            urgent: seen.urgent,
            lacks: wait
                .seconds(seen.urgent)
                .saturating_sub(seen.waited.saturating_add(now.since(seen))),
        })
        .collect();
    offers.sort_by_key(|next| Reverse(next.version));
    Ok(offers)
}

/// For the write in which a version got well: it is the newest that ran, and
/// nothing holds the server back any more.
pub fn updated(state: &mut State, version: Version) {
    history::runs(state, version);
    state.newest_ran = state.newest_ran.max(Some(version));
    (state.held, state.update_failed, state.look.behind) = (None, None, None);
    state.seen.retain(|seen| seen.version > version);
}

/// For one that didn't: no night tries it again, nor one before it.
pub fn failed(state: &mut State, version: Version) {
    state.update_failed = state.update_failed.max(Some(version));
    state.history.taken = None;
}

impl Releases<'_> {
    fn offered(&self, which: Which, sha256: Option<&str>) -> Done<Offer> {
        let look = || -> Done<Offer> {
            if let Some(known) = sha256 {
                let sums = self.read(&self.place(which)?, super::SUMS, super::SMALL)?;
                if crate::pipe::Sum::of(&sums).sha256 == known {
                    return Ok(Offer::Same);
                }
            }
            Ok(Offer::Other(Box::new(self.get(which, None)?)))
        };
        match look() {
            Err(fault) if fault.is(Kind::Stopped) => Err(fault),
            Err(fault) => {
                log::note(self.machine, &fault.what);
                Ok(if fault.is(Kind::Gone) || is_false(&fault) {
                    Offer::None
                } else {
                    Offer::NoAnswer
                })
            }
            offer => offer,
        }
    }

    /// Each night: learns which version is the newest, and asks for each one
    /// that waits. One that isn't there as it was is let go, and starts anew if
    /// it comes back. One that hides another is none that waits. True if there
    /// was an answer for all of them.
    pub fn look(&self, store: &mut Store) -> Done<bool> {
        if matches!(self.source, Source::Built(_) | Source::Folder(_)) {
            store.write(|s| {
                s.seen.clear();
                s.look = Default::default();
                s.history.hides = None;
            })?;
            return Ok(true);
        }
        let now = Glance::now(self.machine)?;
        let newest = self.offered(Which::Newest, None)?;
        let mut blind = matches!(newest, Offer::NoAnswer);
        let (mut seen, mut others) = (Vec::new(), Vec::new());
        for mut one in store.state().seen.clone() {
            // Without an answer it isn't known whether the page still has it, so
            // that time doesn't count, for this one and those not asked for.
            let offer = if blind {
                Offer::NoAnswer
            } else {
                self.offered(Which::Version(one.version), Some(&one.sha256))?
            };
            match offer {
                Offer::Same => one.waited = one.waited.saturating_add(now.since(&one)),
                Offer::NoAnswer => blind = true,
                Offer::None => continue,
                Offer::Other(release) => {
                    others.push(release);
                    continue;
                }
            }
            (one.clock, one.uptime) = (now.clock, now.uptime.clone());
            seen.push(one);
        }
        let newest = match newest {
            Offer::Other(release) => Some(release),
            _ => {
                blind = true;
                None
            }
        };
        others.extend(newest.clone());
        let mut known = store.state().history.known.clone();
        let (mut hidden, mut hides) = (false, None);
        for (at, release) in others.iter().enumerate() {
            match shown::hides(release, known.as_ref()) {
                Ok(None) => {
                    let history = release.history.as_ref();
                    known = history.map(|history| history.seen_after(known.as_ref()));
                    if !seen.iter().any(|old: &Seen| old.sha256 == release.sha256()) {
                        seen.push(now.seen(release));
                    }
                    continue;
                }
                Ok(found) => hides = found,
                Err(fault) => log::note(self.machine, &fault.what),
            }
            hidden |= newest.is_some() && at + 1 == others.len();
        }
        // Where more wait than are remembered, those that waited longest stay.
        // Else with a release each day none would ever have waited long enough.
        seen.sort_by_key(|one| Reverse((one.urgent, one.waited, one.version)));
        store.write(|s| {
            seen.retain(|one| s.newest_ran.is_none_or(|ran| one.version > ran));
            seen.truncate(MOST_SEEN);
            s.seen = seen;
            // A time to come is of a clock that was wrong.
            let since = |before: Option<Moment>| {
                Some(
                    before
                        .filter(|then| *then <= now.clock)
                        .unwrap_or(now.clock),
                )
            };
            let look = &mut s.look;
            look.no_answer = if blind { since(look.no_answer) } else { None };
            if let Some(release) = newest.as_ref().filter(|_| !hidden) {
                look.newest = Some(release.version());
                look.date = release.date().map(str::to_string);
                look.asked = Some(now.clock);
            }
            let is_behind = s.auto_update == Some(true)
                && s.held.is_none()
                && look
                    .newest
                    .is_some_and(|newest| Some(newest) > s.newest_ran);
            look.behind = if is_behind { since(look.behind) } else { None };
            s.history.known = known;
            shown::looked(s, now.clock, newest.as_deref(), hides);
        })?;
        Ok(!blind)
    }

    /// The release that installs itself tonight, if it is still offered as it
    /// was when it began to wait. None if there is none.
    pub fn waited(&self, state: &State, wait: &Wait) -> Done<Option<Release>> {
        let may = state.auto_update == Some(true) || wait.asked;
        let by_itself = matches!(self.source, Source::Ours | Source::Page(_));
        if !may || !by_itself || state.held.is_some() {
            return Ok(None);
        }
        let offers = offers(self.machine, state, wait)?;
        let Some(next) = offers.into_iter().find(|next| next.lacks == 0) else {
            return Ok(None);
        };
        let not_as_it_was = || {
            log::note(
                self.machine,
                &format!(
                    "{} isn't offered any more as it was, so it isn't installed",
                    next.version
                ),
            );
            Ok(None)
        };
        let release = match self.get(Which::Version(next.version), None) {
            Err(fault) if fault.is(Kind::Gone) || is_false(&fault) => {
                log::note(self.machine, &fault.what);
                return not_as_it_was();
            }
            release => release?,
        };
        if release.sha256() != next.sha256 {
            return not_as_it_was();
        }
        self.not_older(&release, Some(state))?;
        // That it hides none was seen as it began to wait. By now it may be from
        // before all that is remembered.
        Ok(Some(release))
    }
}

/// `auto-update on|off`
pub fn auto_update(machine: &Machine, on: bool) -> Exit {
    let talk = Talk::new(machine);
    let run = || -> Done<(u64, bool)> {
        let lock = locks::take(
            machine,
            locks::Which::Changes,
            "auto-update",
            locks::PATIENCE,
            &mut |who| talk.say(&format!("Waiting for {who} to end")),
        )?;
        let mut store = Store::open(machine, &lock)?;
        let text = machine.read_text(&machine.places.env(), 1 << 20)?;
        let settings = settings_in(text.as_ref().map_or("", |text| text.as_str()));
        if on && !matches!(Source::of(&settings)?, Source::Ours | Source::Page(_)) {
            return Err(Fault::new(
                Kind::Refused,
                format!(
                    "{} names a folder, so there is no page to look at for new versions",
                    super::SETTING
                ),
            ));
        }
        store.write(|s| {
            s.auto_update = Some(on);
            if !on {
                s.look.behind = None;
            }
        })?;
        Ok((
            Wait::of(&settings, false).days,
            store.state().held.is_some(),
        ))
    };
    match run() {
        Err(fault) => talk.trouble(&Trouble::as_before(fault.what)),
        Ok(_) if !on => {
            talk.say("New versions are installed only when you type: sudo moose update");
            Exit::Done
        }
        Ok((days, held)) => {
            let (s, urgent) = if days == 1 {
                ("", "")
            } else {
                ("s", ", urgent ones after 1")
            };
            talk.say(&format!(
                "New versions are installed at night, {days} day{s} after this server first saw them{urgent}.\n\
                 Each is checked and backed up first, as by sudo moose update. One that doesn't start is taken back and not tried again."
            ));
            if held {
                talk.say("Since the rollback the server stays on its version, also at night, until: sudo moose update --newest");
            }
            Exit::Done
        }
    }
}
