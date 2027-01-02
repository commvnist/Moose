//! `doctor`: how the server is doing, and what to do about what isn't well.
//!
//! It changes nothing and needs no lock, so it works while anything else is at
//! work or stuck. Owners show what it says to those who help them: it holds no
//! secret, and no name or address of a person or of another machine. Words of
//! other programs come through [`logs::hidden`].

use crate::{
    backup, copies,
    fault::{Done, Kind},
    key, logs,
    machine::{Ask, Machine, Part},
    output::{Exit, Talk, Trouble},
    release, run,
    run::Https,
    sets::Files,
    settings::{self, Settings},
    state::{self, State, Store, Wanted, What, locks},
    tick,
    time::Moment,
    told,
};
use std::{path::Path, time::Duration};

/// Of the disk in percent: worth a word, and wrong.
const DISK_FILLS: u64 = 80;
const DISK_FULL: u64 = 90;
/// Less memory than this, in kB, and Linux soon ends a part of the server.
const MEMORY: u64 = 150_000;
/// A clock may be wrong by so many seconds: the question itself takes some.
const CLOCK: i64 = 30;
const DAY: i64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Well,
    /// Nothing is broken, and its owner may want to know.
    Look,
    Wrong,
}

/// What is found, a line for each thing, as it is found: some take seconds.
struct Findings<'a> {
    talk: Talk<'a>,
    settings: &'a Settings,
    wrong: usize,
}

impl Findings<'_> {
    fn say(&mut self, mark: Mark, text: &str, to_do: &str) {
        let sign = match mark {
            Mark::Well => "✓",
            Mark::Look => "!",
            Mark::Wrong => "✗",
        };
        self.wrong += usize::from(mark == Mark::Wrong);
        let mut said = format!("{sign} {text}");
        if !to_do.is_empty() {
            said += &format!("\n    {to_do}");
        }
        self.talk.say(&said);
    }
    fn well(&mut self, text: &str) {
        self.say(Mark::Well, text, "");
    }
    fn look(&mut self, text: &str, to_do: &str) {
        self.say(Mark::Look, text, to_do);
    }
    fn wrong(&mut self, text: &str, to_do: &str) {
        self.say(Mark::Wrong, text, to_do);
    }
    /// Words of another program, or with the name of another machine.
    fn hide(&self, text: &str) -> String {
        logs::hidden(text, self.settings)
    }
}

pub fn command(machine: &Machine) -> Exit {
    let talk = Talk::new(machine);
    let read = state::read(machine);
    let nothing = || {
        talk.trouble(
            &Trouble::as_before("No server is installed here")
                .to_do("To install one: sudo moose install chat.example.org"),
        )
    };
    let state = match read {
        Ok(state) if state.current.is_none() => return nothing(),
        Ok(state) => state,
        Err(fault) if fault.is(Kind::Gone) => return nothing(),
        Err(fault) => return talk.trouble(&Trouble::from(fault)),
    };
    let settings = match backup::settings_now(machine, &state) {
        Ok(settings) => settings,
        Err(fault) => return talk.trouble(&Trouble::from(fault)),
    };
    tell_once(machine, &talk, &state);
    let mut found = Findings {
        talk,
        settings: &settings,
        wrong: 0,
    };
    match look(machine, &state, &settings, &mut found) {
        Err(fault) => found.talk.trouble(&Trouble::from(fault)),
        Ok(()) if found.wrong == 0 => {
            found.talk.say("\nNothing needs mending.");
            Exit::Done
        }
        Ok(()) => {
            let things = if found.wrong == 1 {
                "One thing needs".to_string()
            } else {
                format!("{} things need", found.wrong)
            };
            found.talk.say(&format!("\n{things} mending: see ✗ above."));
            Exit::NotDone
        }
    }
}

/// What happened by itself since somebody last sat here. Where another command
/// is at work it is said again next time.
fn tell_once(machine: &Machine, talk: &Talk, state: &State) {
    let Some(say) = &state.say else { return };
    talk.say(&format!("Since you were last here: {say}\n"));
    let lock = locks::try_take(machine, locks::Which::Changes, "doctor");
    if let Ok(Some(lock)) = lock
        && let Ok(mut store) = Store::open(machine, &lock)
        && store.state().say.as_ref() == Some(say)
    {
        // It is said again next time if this fails.
        let _ = store.write(|s| s.say = None);
    }
}

/// Only being asked to stop ends it before its end.
fn look(machine: &Machine, state: &State, settings: &Settings, found: &mut Findings) -> Done {
    open_change(machine, state, found);
    if runs(machine, state, settings, found) {
        machine.stop.check()?;
        from_outside(machine, settings, found);
    }
    machine.stop.check()?;
    the_machine(machine, found);
    machine.stop.check()?;
    clock(machine, found);
    backups(machine, state, settings, found);
    machine.stop.check()?;
    timer(machine, found);
    env(machine, state, settings, found);
    versions(machine, state, settings, found);
    machine.stop.check()
}

fn open_change(machine: &Machine, state: &State, found: &mut Findings) {
    let Some(change) = &state.change else { return };
    let what = match change.what {
        What::Install => "The install",
        What::Update => "An update",
        What::Rollback => "A rollback",
        What::Settings => "A change of the settings",
        What::Restore => "A restore",
    };
    let began = change.began.words();
    // Whoever has the lock works on it.
    if matches!(
        locks::try_take(machine, locks::Which::Changes, "doctor"),
        Ok(None)
    ) {
        found.look(
            &format!("{what} is under way since {began}"),
            "Look again once it is done",
        );
    } else {
        found.wrong(
            &format!("{what} of {began} is half done"),
            "It goes on by itself within an hour. To have it end now: sudo moose start",
        );
    }
}

// ---- The server ----

/// Whether it makes sense to look from outside.
fn runs(machine: &Machine, state: &State, settings: &Settings, found: &mut Findings) -> bool {
    let about = match machine.docker.about() {
        Ok(about) => about,
        Err(fault) => {
            let why = found.hide(&fault.what);
            found.wrong(
                &format!("Docker doesn't answer, so nothing of the server runs: {why}"),
                "sudo systemctl restart docker",
            );
            return false;
        }
    };
    if about.compose.is_none() {
        found.wrong(
            "Docker has no Compose, without which the server can't be started or changed",
            "Install Docker's package docker-compose-plugin",
        );
    }
    match state.wanted {
        Wanted::Running => {}
        Wanted::Gone => {
            found.wrong(
                "The server is being deleted",
                "To finish: sudo moose uninstall --delete-data",
            );
            return false;
        }
        Wanted::Stopped => {
            found.look("The server is stopped", "To start it: sudo moose start");
            return false;
        }
        Wanted::Moved => {
            match run::says_where(machine) {
                Ok(true) if !machine.docker.parts().is_ok_and(|parts| {
                    run::part(&parts, run::CLOSED).is_some_and(|part| part.is_well())
                }) => found.wrong(
                    "The server went to another address, and what says so here doesn't run",
                    "It is started again each minute. To see why it ends: sudo docker logs moose-closed-1",
                ),
                Ok(true) => found.look(
                    "The server went to another address, and all that runs here is what says so",
                    "Once everybody is there: sudo moose uninstall",
                ),
                _ => found.look(
                    "The server went to another machine, so it stays stopped here",
                    "If it didn't after all: sudo moose start --not-moved",
                ),
            }
            return false;
        }
    }
    let Ok(parts) = machine.docker.parts() else {
        found.wrong(
            "Docker doesn't say which parts of the server run",
            "sudo systemctl restart docker",
        );
        return false;
    };
    parts_run(machine, settings, &parts, found);
    let Some(server) = run::part(&parts, run::SERVER).filter(|part| part.is_well()) else {
        return false;
    };
    says(machine, server, found);
    if let Ok(errors @ 1..) = logs::errors(machine, server, settings) {
        let s = if errors == 1 { "" } else { "s" };
        found.look(
            &format!("The server noted {errors} error{s} in the last 24 hours"),
            "To read them: sudo moose logs | grep ERROR",
        );
    }
    true
}

fn parts_run(machine: &Machine, settings: &Settings, parts: &[Part], found: &mut Findings) {
    let mut ill = Vec::new();
    for service in run::needed(settings) {
        match run::part(parts, service) {
            None => ill.push(format!("{service} isn't there")),
            Some(part) if !part.running => ill.push(format!("{service} doesn't run")),
            Some(part) if !part.is_well() => ill.push(format!("{service} isn't well")),
            Some(part) if part.restarts >= 5 => found.look(
                &format!("{service} was started again {} times", part.restarts),
                &format!("To see why: sudo moose logs {service}"),
            ),
            Some(_) => {}
        }
    }
    if ill.is_empty() {
        found.well("All parts of the server run");
        return;
    }
    let why = run::why_not(machine, settings).map_or(String::new(), |why| {
        format!(". What was said last: {}", found.hide(&why))
    });
    found.wrong(
        &format!("{}{why}", ill.join(", ")),
        "It is started again by itself. If that doesn't help: sudo moose start, and sudo moose logs database|calls|https",
    );
}

/// What the server says of itself: `moosed status`, a line for each part.
fn says(machine: &Machine, server: &Part, found: &mut Findings) {
    let words = ["moosed", "status", "--print"];
    let status = match machine.docker.exec(&server.id, &words, b"", 100_000) {
        Ok(status) => status,
        Err(fault) => {
            let why = found.hide(&fault.what);
            return found.wrong(
                &format!("The server can't say how it stands: {why}"),
                "sudo moose logs",
            );
        }
    };
    for line in status.lines() {
        let Some((name, said)) = line.split_once(": ") else {
            continue;
        };
        let said = found.hide(said);
        match (name, said.strip_prefix("failed: ")) {
            ("version", _) => found.well(&format!("The server is Moose {said}")),
            // This program looks at it itself.
            ("disk", _) => {}
            ("calls", Some(why)) => found.wrong(
                &format!("Calls don't work, and messages do: {why}"),
                "sudo moose logs calls",
            ),
            ("calls", None) if said == "off" => {
                found.wrong("Calls aren't set up", "sudo moose update");
            }
            (_, Some(why)) => found.wrong(
                &format!("The server's {name}: {why}"),
                "sudo moose logs, and sudo moose logs database",
            ),
            ("database" | "conversations" | "calls", None) => {
                found.well(&format!("The server's {name}: {said}"));
            }
            (_, None) if said == "ok" => {}
            ("servers", None) => found.look(
                &format!("Other servers: {said}"),
                "Ask their owners whether they did, in another way than through those servers. To see which: sudo moose logs",
            ),
            (_, None) => found.look(&format!("The server's {name}: {said}"), ""),
        }
    }
}

fn from_outside(machine: &Machine, settings: &Settings, found: &mut Findings) {
    let domain = settings::get(settings, settings::DOMAIN);
    match run::https(machine, settings) {
        Ok(Https::Yes) => found.well(&format!("https://{domain} answers")),
        Ok(Https::Here) => found.look(
            &format!("https://{domain} answers on this machine, and couldn't be reached by its public address from here"),
            "Behind some routers that is always so. Open it on a phone off your Wi-Fi to be sure",
        ),
        Ok(Https::No) => found.wrong(
            &format!("https://{domain} doesn't answer"),
            "Look whether the name leads to this machine and whether ports 80 and 443 are let through to it. Then: sudo moose logs https",
        ),
        Err(_) => {}
    }
    if settings::get(settings, settings::TLS) != "internal"
        && let Ok(shown) = machine.net.certificate(domain)
    {
        let (now, until) = (machine.clock.now(), shown.until.words());
        if shown.until <= now {
            found.wrong(
                &format!("The certificate ended on {until}"),
                "sudo moose logs https says why it wasn't renewed. Port 80 has to be let through too",
            );
        } else if told::is_late(&shown, now) {
            found.wrong(
                &format!("The certificate wasn't renewed, and ends on {until}"),
                "sudo moose logs https says why. Port 80 has to be let through too",
            );
        } else {
            found.well(&format!("The certificate is good until {until}"));
        }
    }
    // Without the link, nobody is to learn that a server is here.
    if settings::is_private(settings) {
        match run::ask(machine, settings, "healthz", None) {
            Ok(answer) if (200..300).contains(&answer.code) => found.wrong(
                "Private mode is on, and the server answers people without its link",
                "sudo moose start, and if it stays so: sudo moose private on",
            ),
            _ => found.well("Private mode is on, and nobody without the link gets an answer"),
        }
    }
}

// ---- The machine ----

fn the_machine(machine: &Machine, found: &mut Findings) {
    let places = &machine.places;
    let mut folders = vec![places.home.clone(), places.backups()];
    folders.extend(machine.docker.about().ok().map(|about| about.folder));
    let fullest = folders
        .iter()
        .filter_map(|folder| machine.files.room(folder).ok())
        .filter_map(|room| told::percent_used(&room).map(|used| (used, room.free / 1_000_000)))
        .max_by_key(|(used, _)| *used);
    if let Some((used, free)) = fullest {
        let text = format!("The disk is {used}% full, with {free} MB free");
        let to_do = "Give it more room, or delete what you don't need beside Moose. Fewer backups: sudo moose set MOOSE_BACKUP_WEEKS=1. Less room for members' files: sudo moose set MOOSE_MEDIA_MAX_GB=<n>";
        match used {
            DISK_FULL.. => found.wrong(&format!("{text}. Once it is full, nobody can send"), to_do),
            DISK_FILLS.. => found.look(&text, to_do),
            _ => found.well(&text),
        }
    }
    let memory = machine
        .read_text(Path::new("/proc/meminfo"), 100_000)
        .ok()
        .flatten();
    let free = memory.as_ref().and_then(|text| {
        let line = text
            .lines()
            .find_map(|line| line.strip_prefix("MemAvailable:"))?;
        line.trim().strip_suffix(" kB")?.parse::<u64>().ok()
    });
    if let Some(free) = free.filter(|free| *free < MEMORY) {
        found.wrong(
            &format!("Only {} MB of memory are left", free / 1_000),
            "Stop what else runs on this machine, or give it more memory",
        );
    }
}

/// Against the time the releases' page has, as it says with every answer.
fn clock(machine: &Machine, found: &mut Findings) {
    let answer = machine.net.ask(&Ask {
        url: release::RELEASES,
        most: 4 << 20,
        limit: Duration::from_secs(10),
        at: None,
        any_certificate: false,
    });
    let theirs = answer
        .ok()
        .and_then(|answer| Moment::from_http(answer.header("date")?));
    let Some(theirs) = theirs else { return };
    let off = machine.clock.now().since(theirs);
    if off.abs() <= CLOCK {
        found.well("The clock is right");
        return;
    }
    let way = if off > 0 { "ahead" } else { "behind" };
    found.wrong(
        &format!("The clock is {} seconds {way}", off.abs()),
        "sudo timedatectl set-ntp true. With a wrong clock sign-ins fail, and messages that disappear go at the wrong time",
    );
}

fn timer(machine: &Machine, found: &mut Findings) {
    let state = if machine.units.are_there() {
        machine.units.state(tick::TIMER).ok()
    } else {
        None
    };
    if state.is_some_and(|state| state.enabled && state.active) {
        found.well("The server is looked after each minute");
    } else {
        found.wrong(
            "Nothing looks after the server each minute, so there are no backups and no updates by themselves",
            &format!("sudo systemctl enable --now {}", tick::TIMER),
        );
    }
}

// ---- Backups ----

fn backups(machine: &Machine, state: &State, settings: &Settings, found: &mut Findings) {
    let keeper = match key::read(machine) {
        Ok(keeper) => keeper,
        // It says what to type.
        Err(fault) => return found.wrong(&fault.what, ""),
    };
    let now = machine.clock.now();
    let last = told::last_backup(state);
    let made = last.map_or("none was made yet".to_string(), |last| {
        format!("the newest is of {}", last.words())
    });
    let late = told::is_late_backup(machine, state, settings, now);
    if let Some(failed) = &state.backup.failed {
        let why = found.hide(&failed.why);
        found.wrong(
            &format!(
                "Backups have failed since {}, and {made}: {why}",
                failed.since.words()
            ),
            "To try again and see: sudo moose backup",
        );
    } else if late {
        found.wrong(
            &format!("No backup was made for too long: {made}"),
            "To make one: sudo moose backup",
        );
    } else {
        let mark = if last.is_some() {
            Mark::Well
        } else {
            Mark::Look
        };
        found.say(mark, &format!("Backups: {made}"), "");
    }
    match backup::every(settings) {
        None => found.look(
            "No backups are made by themselves",
            "To have one made each hour: sudo moose set MOOSE_BACKUP_EVERY=1",
        ),
        Some(hours) => {
            let rests = told::rests_hours(state, settings);
            if rests > hours {
                found.look(
                    &format!("A backup takes {} minutes here, so one is made only every {rests} hours", state.backup.seconds.div_ceil(60)),
                    "So backups take no more than a tenth of the time. To ask for fewer: sudo moose set MOOSE_BACKUP_EVERY=<hours>",
                );
            }
        }
    }
    if let Ok(all) = backup::all(machine, &keeper) {
        let others = all.others.len();
        if others > 0 {
            found.look(
                &format!("{others} of the backups can't be used: they were changed or cut short, or are for another key"),
                "They lie in /opt/moose/backups, and nothing touches them",
            );
        }
        if let Some(name) = state
            .backup
            .last
            .as_ref()
            .filter(|last| !all.unsure && !all.whole.iter().any(|one| one.name == **last))
        {
            found.wrong(
                &format!("The newest backup, {name}, is gone or damaged"),
                "To make another: sudo moose backup",
            );
        }
    }
    copies_elsewhere(machine, state, found);
}

fn copies_elsewhere(machine: &Machine, state: &State, found: &mut Findings) {
    let backup = &state.backup;
    match copies::place(machine) {
        Err(fault) => found.wrong(&fault.what, ""),
        Ok(None) => found.look(
            "The backups are on this machine alone. If it is lost, so are they",
            "To copy them to another one: sudo moose backup-copy <user>@<machine>:<folder>",
        ),
        Ok(Some(_)) => {
            let copied = backup.copied.map_or("none got there yet".into(), |at| {
                format!("the last time was {}", at.words())
            });
            match &backup.copy_failed {
                // The other machine may be off for the night.
                Some(failed) => {
                    let why = found.hide(&failed.why);
                    let lasts = machine.clock.now().since(failed.since) >= DAY;
                    found.say(
                        if lasts { Mark::Wrong } else { Mark::Look },
                        &format!(
                            "Backups haven't got to your other machine since {}, and {copied}: {why}",
                            failed.since.words()
                        ),
                        "To try again: sudo moose backup-copy now",
                    );
                }
                None => found.well(&format!(
                    "Backups are copied to your other machine: {copied}"
                )),
            }
        }
    }
}

// ---- Settings and versions ----

fn env(machine: &Machine, state: &State, ran: &Settings, found: &mut Findings) {
    let path = machine.places.env();
    let Ok(Some(text)) = settings::read(machine) else {
        let set = machine.places.current().join(".env");
        return found.wrong(
            &format!(
                "{} is gone or can't be read, and nothing can be changed without it",
                path.display()
            ),
            &format!("What it was: sudo cp {} {}", set.display(), path.display()),
        );
    };
    let look = machine.files.look(&path).ok().flatten();
    if look.is_some_and(|look| look.mode & 0o077 != 0) {
        found.wrong(
            "Others on this machine can read .env, which holds the server's passwords",
            &format!("sudo chmod 600 {}", path.display()),
        );
    }
    let files = state.current.and_then(|set| {
        let files = Files::of_set(machine, set).ok()?;
        files.read_by_compose(machine, ran).ok()
    });
    match settings::check(&text, Some(ran), &files.unwrap_or_default()) {
        Err(fault) => found.wrong(
            &fault.what,
            "The server runs on with what it had. Once it is right: sudo moose start",
        ),
        Ok(odds) => {
            for odd in odds {
                found.look(&odd, "");
            }
            let runs = state
                .current
                .and_then(|set| crate::sets::env(machine, set).ok());
            if runs.is_some_and(|runs| !settings::is_same(&text, &runs)) {
                found.look(
                    ".env was changed by hand, and that doesn't count yet",
                    "To have it count: sudo moose start",
                );
            }
        }
    }
}

fn versions(machine: &Machine, state: &State, settings: &Settings, found: &mut Findings) {
    let now = machine.clock.now();
    for warning in release::warnings(state, now) {
        found.wrong(&warning, "");
    }
    if let Some(held) = &state.held {
        found.look(
            &format!("Since {} the server is kept from newer versions than it runs, as you went back from {}", held.since.words(), held.from),
            "To go on to the newest: sudo moose update --newest",
        );
    }
    if let Some(version) = state.update_failed {
        found.wrong(
            &format!("Moose {version} didn't start here, and the version before runs on"),
            "To try again and see why: sudo moose update",
        );
    }
    let by_itself = told::updates_itself(state, settings);
    let days = release::Wait::of(settings, false).days;
    if let Some(since) = state.nights.stuck.filter(|_| by_itself) {
        found.wrong(
            &format!(
                "Since {} no new version could be installed at night",
                since.words()
            ),
            "To try now and see why: sudo moose update",
        );
    } else if let Some(version) = told::newer(state, by_itself, days, now) {
        let text = if by_itself {
            format!("Moose {version} should have installed itself by now")
        } else {
            format!("Moose {version} is out")
        };
        let mark = if by_itself { Mark::Wrong } else { Mark::Look };
        found.say(mark, &text, "To install it: sudo moose update");
    }
    if let Some(since) = state
        .look
        .no_answer
        .filter(|since| now.since(*since) >= 3 * DAY)
    {
        found.wrong(
            &format!(
                "Since {} it can't be told which versions are out",
                since.words()
            ),
            "To see why: sudo moose update",
        );
    }
}

#[cfg(test)]
#[path = "doctor_tests.rs"]
mod tests;
