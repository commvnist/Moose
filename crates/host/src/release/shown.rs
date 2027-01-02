//! What a server makes of the releases' own list ([`super::history`]), and what
//! its owner is told of it.

use super::{
    Release,
    history::{Hides, Known, Named},
};
use crate::{
    fault::{Done, Fault, Kind},
    machine::Machine,
    output::{Exit, Talk, Trouble},
    state::{self, State, Store, Version, locks},
    time::Moment,
};

/// So long a release that runs may be missing among those the page shows: one
/// that was taken back is missing there until the next one is out.
const PATIENCE: i64 = 7 * 86_400;

const TO_DO: &str = "Ask people you know who run a server, or the maintainers elsewhere than on that page. \
                     More: \"If a release is refused\" in docs/releases.md";

/// What a release hides of what is known here. A fault if it has no list, which
/// every release has by now.
pub(super) fn hides(release: &Release, known: Option<&Known>) -> Done<Option<Hides>> {
    let Some(history) = &release.history else {
        return Err(Fault::new(
            Kind::Refused,
            format!(
                "The release {} doesn't say which ones came before it, so it wasn't used. {TO_DO}",
                release.version()
            ),
        ));
    };
    let fork = known.and_then(|known| history.goes_on_from(known).err());
    Ok(fork.map(|fork| Hides {
        version: release.version(),
        fork,
    }))
}

/// Refuses one that does.
pub(super) fn hides_none(release: &Release, known: Option<&Known>) -> Done {
    match hides(release, known)? {
        None => Ok(()),
        Some(hides) => Err(Fault::new(Kind::Refused, hides.words())),
    }
}

impl Hides {
    fn words(&self) -> String {
        let (version, fork) = (self.version, &self.fork);
        format!(
            "The release {version} hides another. Don't install it. Each release names all before it, and this one doesn't go on from what this server saw: \
             number {} is {} here and {} there. One of the two is false. {TO_DO}",
            fork.number, fork.here, fork.there
        )
    }
}

impl Named {
    fn is_missing(&self) -> String {
        format!(
            "{}, which runs here, isn't among the releases that everybody gets. Either it was taken back, and then a newer one mends this, \
             or it was made for this server alone. {TO_DO}",
            self.version
        )
    }
}

/// The release that runs, if the page has been without it for long.
fn missing(state: &State, now: Moment) -> Option<&Named> {
    let past = &state.history;
    past.runs.as_ref().filter(|_| {
        past.missing
            .is_some_and(|since| now.since(since) >= PATIENCE)
    })
}

/// What the owner is to know of the releases, for `doctor`.
pub fn warnings(state: &State, now: Moment) -> Vec<String> {
    state
        .history
        .hides
        .iter()
        .map(Hides::words)
        .chain(missing(state, now).map(Named::is_missing))
        .collect()
}

/// The releases that [`warnings`] speaks of, for the owner's app.
pub struct Doubts {
    pub hides: Option<Version>,
    pub missing: Option<Version>,
}

pub fn doubts(state: &State, now: Moment) -> Doubts {
    Doubts {
        hides: state.history.hides.as_ref().map(|hides| hides.version),
        missing: missing(state, now).map(|runs| runs.version),
    }
}

/// After a look at the page: `shown` is the newest release there, if it gave
/// one that is signed, `hides` what one of those it has hides. The owner is told
/// of each thing once; [`warnings`] goes on saying it.
pub(super) fn looked(
    state: &mut State,
    now: Moment,
    shown: Option<&Release>,
    hides: Option<Hides>,
) {
    let past = &mut state.history;
    let mut news = Vec::new();
    if let Some(history) = shown.and_then(|release| release.history.as_ref()) {
        let is_there = past
            .runs
            .as_ref()
            .is_none_or(|runs| history.has(runs.version, runs.sha256.as_deref()));
        if is_there {
            (past.missing, past.missing_told) = (None, false);
        } else {
            // A time to come is of a clock that was wrong.
            let since = past.missing.filter(|since| *since <= now).unwrap_or(now);
            past.missing = Some(since);
            if now.since(since) >= PATIENCE && !past.missing_told {
                past.missing_told = true;
                news.extend(past.runs.as_ref().map(Named::is_missing));
            }
        }
    }
    if hides.is_some() || shown.is_some() {
        if past.hides != hides {
            news.extend(hides.as_ref().map(Hides::words));
        }
        past.hides = hides;
    }
    if !news.is_empty() {
        state.say = Some(
            state
                .say
                .take()
                .into_iter()
                .chain(news)
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
}

/// `releases [forget]`
pub fn command(machine: &Machine, forget: bool) -> Exit {
    let talk = Talk::new(machine);
    let told = if forget {
        forgotten(machine, &talk)
    } else {
        state::read(machine).map(|state| show(&state, machine.clock.now()))
    };
    match told {
        Ok(text) => {
            talk.say(&text);
            Exit::Done
        }
        Err(fault) => talk.trouble(&Trouble::as_before(fault.what)),
    }
}

fn show(state: &State, now: Moment) -> String {
    let known = match &state.history.known {
        None => "This server hasn't seen the list of releases yet.".to_string(),
        Some(known) => format!(
            "The newest release this server saw is number {}. The SHA-256 of its line in RELEASES:\n{}\n\
             On every other server that saw it, it is the same.",
            known.number,
            known.hashes.last().map_or("", String::as_str)
        ),
    };
    [known]
        .into_iter()
        .chain(warnings(state, now))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The way out for an owner who found out which of the two was false, if it is
/// what this server saw first.
fn forgotten(machine: &Machine, talk: &Talk) -> Done<String> {
    let lock = locks::take(
        machine,
        locks::Which::Changes,
        "releases",
        locks::PATIENCE,
        &mut |who| talk.say(&format!("Waiting for {who} to end")),
    )?;
    Store::open(machine, &lock)?.write(|s| {
        s.history.known = None;
        s.history.hides = None;
        s.seen.clear();
    })?;
    Ok("This server no longer goes by the releases it saw. The next one it sees is where it begins anew.".into())
}
