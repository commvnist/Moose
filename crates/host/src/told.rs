//! What the server reads of its machine, for its owner's app: one small file of
//! `name: value` lines that the run each minute writes (`crates/server`,
//! `operations/host.rs`, reads it; [`EXAMPLE`] is what both are tested with).
//!
//! It holds times, versions, numbers and words of a closed list, and nothing
//! else: no name, no address, no path, no words of another program. It is for
//! everybody on the machine to read.
//!
//! A line is there only for what its owner has to hear or may look at. What is
//! over by itself soon isn't told: a try that failed once, when the next one is
//! due in an hour.
//!
//! What went before is read out of the file itself: since when something is so,
//! and when the certificate was last looked at. Losing it loses nothing else.

use crate::{
    backup, copies,
    fault::Kind,
    keep, log,
    machine::{Access, Machine},
    release::{self, Source, Wait},
    run::{self, Https},
    sets,
    settings::{self, Settings},
    state::{self, Failure, State, Wanted, What, Word},
    time::Moment,
    update,
};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

/// The file's length, always: so what it holds can be written over in its place
/// when the disk is full, which is when it matters most. The server reads no more.
const LENGTH: usize = 4096;
/// Changed or not, it is written anew after so long: the server takes one that
/// is older than an hour for a machine that nobody looks after.
const AGAIN: i64 = 600;
const HOUR: i64 = 3_600;
const DAY: i64 = 24 * HOUR;

/// What the run each minute saw that no file says.
#[derive(Debug, Default)]
pub struct Seen {
    /// Another command is at work, so a change that is open isn't stuck.
    pub under_way: bool,
    /// It took back a change that was cut off.
    pub undone: bool,
}

pub fn place(machine: &Machine) -> PathBuf {
    machine.places.told().join("state")
}

/// Writes it, if there is something new. It fails for nobody: what is wrong here
/// only goes into the log.
pub fn tell(machine: &Machine, seen: &Seen) {
    // Without a state or a set there is no server, or nothing that could be said
    // of it.
    let Ok(state) = state::read(machine) else {
        return;
    };
    if state.current.is_none() {
        return;
    }
    let now = machine.clock.now();
    let old = Old::read(machine);
    let lines = Lines::of(machine, &state, seen, &old, now);
    if lines.0 == old.0 && old.is_fresh(now) {
        return;
    }
    if let Err(fault) = put(machine, &lines.text(now)) {
        log::note(
            machine,
            &fault.during("What the app is told of this machine").what,
        );
    }
}

fn put(machine: &Machine, text: &str) -> crate::fault::Done {
    let mut data = text.as_bytes().to_vec();
    data.resize(LENGTH, b'\n');
    let path = place(machine);
    match machine.put(&path, &data, Access::OPEN) {
        Err(fault) if fault.is(Kind::Full) => {
            machine.files.overwrite(&path, 0, &data)?;
            machine.files.flush(&path)
        }
        done => done,
    }
}

const FORMAT: &str = "format: 2";
const WRITTEN: &str = "written";
const LOOKED: &str = "looked";
const NO_HTTPS: &str = "no-https";
const CERTIFICATE: &str = "certificate-ends";

/// The file as it was, without its first line and when it was written.
#[derive(Default)]
struct Old(BTreeMap<String, String>, Option<Moment>);

impl Old {
    fn read(machine: &Machine) -> Old {
        match machine.read_text(&place(machine), LENGTH as u64) {
            Ok(Some(text)) => Old::parse(&text),
            _ => Old::default(),
        }
    }
    fn parse(text: &str) -> Old {
        let mut lines = text.lines();
        if lines.next() != Some(FORMAT) {
            return Old::default();
        }
        let mut all: BTreeMap<String, String> = lines
            .filter_map(|line| line.split_once(": "))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        let written = all.remove(WRITTEN).and_then(|at| Moment::from_iso(&at));
        Old(all, written)
    }
    fn is_fresh(&self, now: Moment) -> bool {
        self.1
            .is_some_and(|written| (0..AGAIN).contains(&now.since(written)))
    }
    fn time(&self, name: &str) -> Option<Moment> {
        self.0.get(name).and_then(|at| Moment::from_iso(at))
    }
    /// Since when this is so: for a line `<time> <what>`, the time it had for the
    /// same thing. A time to come is of a clock that was wrong.
    fn since(&self, name: &str, what: &str, now: Moment) -> Moment {
        let before = self.0.get(name).and_then(|value| {
            let (at, of) = value.split_once(' ')?;
            Moment::from_iso(at).filter(|at| of == what && *at <= now)
        });
        before.unwrap_or(now)
    }
}

struct Lines(BTreeMap<String, String>);

impl Lines {
    fn add(&mut self, name: &str, value: impl ToString) {
        self.0.insert(name.to_string(), value.to_string());
    }
    fn yes(&mut self, name: &str, is: bool) {
        if is {
            self.add(name, "yes");
        }
    }
    fn time(&mut self, name: &str, at: Option<Moment>) {
        if let Some(at) = at {
            self.add(name, at.iso());
        }
    }
    fn text(&self, now: Moment) -> String {
        let mut text = format!("{FORMAT}\n{WRITTEN}: {}\n", now.iso());
        for (name, value) in &self.0 {
            text += &format!("{name}: {value}\n");
        }
        text
    }

    /// What can't be read now has no line; the next minute is soon.
    fn of(machine: &Machine, state: &State, seen: &Seen, old: &Old, now: Moment) -> Lines {
        let mut lines = Lines(BTreeMap::new());
        let settings = backup::settings_now(machine, state).unwrap_or_default();
        lines.add(
            "wanted",
            match state.wanted {
                Wanted::Running => "running",
                Wanted::Stopped | Wanted::Gone => "stopped",
                Wanted::Moved => "moved",
            },
        );
        let runs = state
            .current
            .and_then(|set| sets::version(machine, set).ok());
        if let Some(version) = runs {
            lines.add("runs", version);
        }
        if let Some(change) = state.change.as_ref().filter(|_| !seen.under_way) {
            lines.add(
                "change",
                format!("{} {}", change.began.iso(), change_word(change.what)),
            );
        }
        let undone = old.time("undone").filter(|at| now.since(*at) < 7 * DAY);
        lines.time("undone", if seen.undone { Some(now) } else { undone });
        lines.parts(machine, state, &settings, old, now);
        lines.disk(machine);
        lines.backups(machine, state, &settings, now);
        lines.copies(machine, state, &settings, old, now);
        lines.versions(machine, state, &settings, old, now);
        lines
    }

    fn parts(
        &mut self,
        machine: &Machine,
        state: &State,
        settings: &Settings,
        old: &Old,
        now: Moment,
    ) {
        if state.wanted != Wanted::Running || state.change.is_some() {
            return;
        }
        let ill = match machine.docker.parts() {
            Ok(parts) => run::needed(settings)
                .into_iter()
                .find(|service| {
                    !run::part(&parts, service).is_some_and(crate::machine::Part::is_well)
                })
                .map(part_word),
            Err(fault) => fault.is(Kind::Away).then_some("docker"),
        };
        if let Some(ill) = ill {
            self.add("ill", format!("{} {ill}", old.since("ill", ill, now).iso()));
        }
        // What is outside of Docker is looked at each hour, and each minute while
        // it isn't as it should be, so that the word of it goes soon.
        let looked = old.time(LOOKED);
        let (ends, no_https) = (old.time(CERTIFICATE), old.time(NO_HTTPS));
        let rests = looked.is_some_and(|at| (0..HOUR).contains(&now.since(at)));
        if ill.is_some() || (rests && ends.is_none() && no_https.is_none()) {
            self.time(LOOKED, looked);
            self.time(CERTIFICATE, ends);
            self.time(NO_HTTPS, no_https);
            return;
        }
        self.time(LOOKED, if rests { looked } else { Some(now) });
        match run::https(machine, settings) {
            Ok(Https::No) => self.time(NO_HTTPS, no_https.filter(|at| *at <= now).or(Some(now))),
            Ok(_) => {}
            Err(_) => self.time(NO_HTTPS, no_https),
        }
        if settings::get(settings, settings::TLS) != "internal" {
            let domain = settings::get(settings, settings::DOMAIN);
            let ends = match machine.net.certificate(domain) {
                Ok(shown) => is_late(&shown, now).then_some(shown.until),
                Err(_) => ends,
            };
            self.time(CERTIFICATE, ends);
        }
    }

    /// Of the fullest disk that this program sees; the server looks at the one
    /// with members' files itself.
    fn disk(&mut self, machine: &Machine) {
        let places = &machine.places;
        let used = [places.home.clone(), places.backups()]
            .iter()
            .filter_map(|path| machine.files.room(path).ok())
            .filter_map(|room| percent_used(&room))
            .max();
        if let Some(used) = used {
            self.add("disk-used-percent", used);
        }
    }

    fn backups(&mut self, machine: &Machine, state: &State, settings: &Settings, now: Moment) {
        let backup = &state.backup;
        let last = last_backup(state);
        self.time("backup", last);
        match backup::every(settings) {
            None => self.add("backup-every", "off"),
            Some(hours) => {
                self.add("backup-every", hours);
                let rests = rests_hours(state, settings);
                if rests > hours {
                    self.add("backup-rests", rests);
                }
            }
        }
        self.add("backup-weeks", keep::weeks(settings));
        if let Some(failed) = &backup.failed {
            let pressed = state.nights.button.is_some_and(|at| at >= failed.since);
            if pressed || counts(failed, now, 2 * HOUR) {
                self.add(
                    "backup-failed",
                    format!("{} {}", failed.since.iso(), word(failed.word)),
                );
            }
        }
        self.yes("backup-late", is_late_backup(machine, state, settings, now));
    }

    fn copies(
        &mut self,
        machine: &Machine,
        state: &State,
        settings: &Settings,
        old: &Old,
        now: Moment,
    ) {
        let name = "copy-failed";
        let backup = &state.backup;
        match copies::place(machine) {
            Ok(None) => {}
            Ok(Some(_)) => {
                self.add("copy-every", copies::every(settings));
                self.time("copied", backup.copied);
                if let Some(failed) = backup
                    .copy_failed
                    .as_ref()
                    .filter(|failed| counts(failed, now, DAY))
                {
                    self.add(
                        name,
                        format!("{} {}", failed.since.iso(), word(failed.word)),
                    );
                }
            }
            Err(_) => {
                let other = word(Word::Other);
                self.add("copy-every", copies::every(settings));
                self.add(
                    name,
                    format!("{} {other}", old.since(name, other, now).iso()),
                );
            }
        }
    }

    fn versions(
        &mut self,
        machine: &Machine,
        state: &State,
        settings: &Settings,
        old: &Old,
        now: Moment,
    ) {
        let on = updates_itself(state, settings);
        let asked = run::is_asked(machine, "update").unwrap_or(false);
        let wait = Wait::of(settings, asked);
        self.add("updates", if on { "on" } else { "off" });
        self.add("update-days", wait.days);
        let time = settings::update_time(settings);
        self.add(
            "update-at",
            format!("{:02}:{:02}", time / 3_600, time / 60 % 60),
        );
        self.yes("held", state.held.is_some());
        self.time("no-look", state.look.no_answer);
        self.time("asked-nothing", state.nights.asked_nothing);
        if let Some(version) = state.update_failed {
            let version = version.to_string();
            let since = old.since("update-failed", &version, now);
            self.add("update-failed", format!("{} {version}", since.iso()));
        }
        if let Some(version) = newer(state, on, wait.days, now) {
            self.add("newer", version);
        }
        let doubts = release::doubts(state, now);
        for (name, version) in [
            ("release-hides", doubts.hides),
            ("release-missing", doubts.missing),
        ] {
            if let Some(version) = version {
                self.add(name, version);
            }
        }
        let offers = release::offers(machine, state, &wait).unwrap_or_default();
        if offers.is_empty() {
            return;
        }
        self.time("update-stuck", state.nights.stuck);
        if state.held.is_some() {
            return;
        }
        // The newest that waited long enough, or else the first that will have.
        let Some(next) = offers.iter().min_by_key(|next| next.lacks) else {
            return;
        };
        self.add("offer", next.version);
        if on || asked {
            let may = now.plus(Duration::from_secs(next.lacks));
            self.time("offer-due", update::next_time(machine, settings, may).ok());
            if state.nights.put_off > 0 {
                self.add("call-nights", state.nights.put_off);
            }
        }
    }
}

/// Whether new versions install themselves at night.
pub fn updates_itself(state: &State, settings: &Settings) -> bool {
    let from_a_page = matches!(Source::of(settings), Ok(Source::Ours | Source::Page(_)));
    state.auto_update == Some(true) && from_a_page
}

/// A newer version its owner has to hear of: where versions install themselves,
/// only one that could have for a week. Not the one that was taken back.
pub fn newer(state: &State, by_itself: bool, days: u64, now: Moment) -> Option<state::Version> {
    let newest = state.look.newest?;
    let known = state
        .newest_ran
        .max(state.update_failed)
        .max(state.held.as_ref().map(|held| held.from));
    let waits = by_itself && state.held.is_none();
    let late = state
        .look
        .behind
        .is_some_and(|since| now.since(since) >= (days as i64 + 7) * DAY);
    (Some(newest) > known && (!waits || late)).then_some(newest)
}

/// Whether a failure is told: at once where waiting mends nothing, or once the
/// tries after it had their time.
fn counts(failure: &Failure, now: Moment, patience: i64) -> bool {
    matches!(
        failure.word,
        Word::DiskFull | Word::KeyDamaged | Word::Refused
    ) || !(0..patience).contains(&now.since(failure.since))
}

/// By the name of the last one that went well.
pub fn last_backup(state: &State) -> Option<Moment> {
    state.backup.last.as_deref().and_then(Moment::from_stamp)
}

/// So many hours lie between two backups, which may be more than were asked for.
pub fn rests_hours(state: &State, settings: &Settings) -> u64 {
    backup::rhythm(state, settings).map_or(0, |seconds| seconds.div_ceil(HOUR as u64))
}

/// None was made for longer than two would take, though the machine has run for
/// long enough to make one.
pub fn is_late_backup(machine: &Machine, state: &State, settings: &Settings, now: Moment) -> bool {
    let (Some(last), Some(rhythm)) = (last_backup(state), backup::rhythm(state, settings)) else {
        return false;
    };
    let ran = machine
        .clock
        .uptime()
        .is_ok_and(|up| up.seconds as i64 > 2 * HOUR);
    state.wanted == Wanted::Running && ran && now.since(last) > 2 * rhythm as i64 + 4 * HOUR
}

/// Caddy renews with a third of a certificate's time left.
pub fn is_late(shown: &crate::machine::Certificate, now: Moment) -> bool {
    shown.until.since(now) * 4 < shown.until.since(shown.from)
}

pub fn percent_used(room: &crate::machine::Room) -> Option<u64> {
    let used = room.whole.saturating_sub(room.free);
    (used.saturating_mul(100)).checked_div(room.whole)
}

fn word(word: Word) -> &'static str {
    match word {
        Word::DiskFull => "disk-full",
        Word::KeyDamaged => "key-damaged",
        Word::Database => "database",
        Word::Docker => "docker",
        Word::Unreachable => "unreachable",
        Word::Refused => "refused",
        Word::Other => "other",
    }
}

fn change_word(what: What) -> &'static str {
    match what {
        What::Install => "install",
        What::Update => "update",
        What::Rollback => "rollback",
        What::Settings => "settings",
        What::Restore => "restore",
    }
}

fn part_word(service: &str) -> &'static str {
    match service {
        run::DATABASE => "database",
        run::CALLS => "calls",
        run::SERVER => "server",
        _ => "https",
    }
}

#[cfg(test)]
pub const EXAMPLE: &str = include_str!("told_example.txt");

#[cfg(test)]
#[path = "told_tests.rs"]
mod tests;
