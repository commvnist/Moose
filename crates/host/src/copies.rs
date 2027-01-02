//! Copies of the backups on another machine of the owner's, by rsync over SSH.
//!
//! The key for it is of no other use: whatever is asked for with it, the other
//! machine does one thing, which is to add files to one folder that aren't there
//! yet. So whoever takes over this server can't read, change or delete what was
//! copied before. What lies there is laid out as it is here.
//!
//! ```text
//! copies/       key, key.pub, known and to: the machine in use
//! copies.new/   the same for one that no copy has reached yet
//! ```
//!
//! What works stays in use until a copy got to the new one. `to` is written
//! last, so a folder without it is half made or half deleted; `on` says that
//! the new one takes the place of the other.
//!
//! Copying has a lock of its own, as it may take days on a slow line. Whoever
//! has it may wait for the lock on changes, and never the other way round.

use crate::{
    backup::{self, is_over},
    fault::{Done, Fault, Kind},
    key, log,
    machine::{Access, Machine, Other, Secret},
    output::{Exit, Talk, Trouble},
    state::{self, Failure, State, Store, Word, locks},
    time::Moment,
    words,
};
use std::{collections::BTreeMap, path::Path, time::Duration};

const TO: &str = "to";
const ON: &str = "on";
/// How long a copy the timer started waits for a change to end.
const LONG: Duration = Duration::from_secs(3_600);

/// A folder on another machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub who: String,
    pub folder: String,
    pub port: u16,
}

impl Place {
    /// None for what can't go into the commands that copy. Nothing else is taken
    /// for a machine, wherever it comes from: typed, or read from a file.
    pub fn of(who: &str, folder: &str, port: u16) -> Option<Place> {
        let plain = |text: &str, more: &str| {
            !text.is_empty()
                && !text.starts_with('-')
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || more.contains(c))
        };
        let (user, machine) = who.split_once('@')?;
        let folder = folder.strip_suffix('/').unwrap_or(folder);
        let parts = folder.strip_prefix('/').unwrap_or(folder);
        // A folder that starts with a dot may be one that holds settings.
        let fine = plain(user, "._-")
            && plain(machine, ".-")
            && port > 0
            && parts
                .split('/')
                .all(|part| plain(part, "._-") && !part.starts_with('.'));
        fine.then(|| Place {
            who: who.to_string(),
            folder: folder.to_string(),
            port,
        })
    }
    fn machine(&self) -> &str {
        self.who.split_once('@').map_or("", |(_, machine)| machine)
    }
    fn user(&self) -> &str {
        self.who.split_once('@').map_or("", |(user, _)| user)
    }
    fn words(&self) -> String {
        format!("{}:{}", self.who, self.folder)
    }
    fn text(&self) -> String {
        format!(
            "who {}\nport {}\nfolder {}\n",
            self.who, self.port, self.folder
        )
    }
    fn parse(text: &str) -> Option<Place> {
        let mut lines = text.strip_suffix('\n')?.split('\n');
        let mut next = |name: &str| lines.next()?.strip_prefix(name);
        let (who, port, folder) = (next("who ")?, next("port ")?, next("folder ")?);
        Place::of(who, folder, port.parse().ok()?)
    }
}

/// Where backups are copied to; None if nowhere.
pub fn place(machine: &Machine) -> Done<Option<Place>> {
    place_in(machine, &machine.places.copies())
}

fn place_in(machine: &Machine, folder: &Path) -> Done<Option<Place>> {
    let path = folder.join(TO);
    let Some(text) = machine.read_text(&path, 1_000)? else {
        return Ok(None);
    };
    Place::parse(&text).map(Some).ok_or_else(|| {
        Fault::damaged(format!(
            "{} doesn't name a machine and a folder there as it should. To set it up again: sudo moose backup-copy",
            path.display()
        ))
    })
}

/// Every how many hours.
pub fn every(settings: &BTreeMap<String, Secret>) -> u64 {
    backup::number(settings, "MOOSE_COPY_EVERY", (1, 168), 1)
}

/// Whether the run each minute is to start copying: there is a backup that
/// hasn't got there, and `MOOSE_COPY_EVERY` hours are over. `place` is asked
/// beside it.
pub fn is_due(state: &State, settings: &BTreeMap<String, Secret>, now: Moment) -> bool {
    state.backup.last.is_some()
        && state.backup.last != state.backup.copied_last
        && is_over(state.backup.copy_tried, every(settings) * 3_600, now)
}

// ---- What is being read ----

/// The backups that are being copied just now. Until it is dropped no others
/// are begun with, if none were.
pub struct Reading {
    names: Vec<String>,
    _nobody: Option<locks::Lock>,
}

impl Reading {
    /// One more, which is being read here.
    pub fn and(mut self, name: Option<String>) -> Reading {
        self.names.extend(name);
        self
    }
    pub fn has(&self, name: &str) -> bool {
        self.names.iter().any(|one| one == name)
    }
}

/// Whoever asks has the lock on changes, under which the names are written.
pub fn reading(machine: &Machine) -> Done<Reading> {
    let nobody = locks::try_take(machine, locks::Which::Copies, "clearing old backups away")?;
    let names = match nobody {
        Some(_) => None,
        None => machine.read_text(&machine.places.copying(), 1 << 20)?,
    };
    Ok(Reading {
        names: names.map_or_else(Vec::new, |text| text.lines().map(str::to_string).collect()),
        _nobody: nobody,
    })
}

/// Ends what a copy or a set-up that broke off left, unless one is under way.
pub fn tidy(machine: &Machine) -> Done {
    match locks::try_take(machine, locks::Which::Copies, "tidying up")? {
        Some(_lock) => settle(machine),
        None => Ok(()),
    }
}

/// The same for whoever has the lock on copies.
fn settle(machine: &Machine) -> Done {
    let files = &machine.files;
    let (now, new) = (machine.places.copies(), machine.places.copies_new());
    if files.look(&machine.places.copying())?.is_some() {
        files.remove(&machine.places.copying())?;
    }
    if files.look(&new)?.is_some() {
        if files.look(&new.join(TO))?.is_none() {
            files.remove_all(&new)?;
        } else if files.look(&new.join(ON))?.is_some() {
            return replace(machine);
        }
    }
    if files.look(&now)?.is_some() && files.look(&now.join(TO))?.is_none() {
        files.remove_all(&now)?;
        files.flush(&machine.places.home)?;
    }
    Ok(())
}

/// The new machine takes the place of the one before.
fn adopt(machine: &Machine) -> Done {
    // It says all it has to by being there.
    machine.write_new(&machine.places.copies_new().join(ON), b"", Access::SECRET)?;
    machine.files.flush(&machine.places.copies_new())?;
    replace(machine)
}

fn replace(machine: &Machine) -> Done {
    machine.files.remove_all(&machine.places.copies())?;
    machine.put_in_place(&machine.places.copies_new(), &machine.places.copies())
}

// ---- Copying ----

/// Sends what isn't there yet, members' files first: so that a backup that is
/// there has them too. Gives the newest one's name.
fn send(machine: &Machine, at: &Path, talk: &Talk, patience: Duration) -> Done<String> {
    let place = place_in(machine, at)?.ok_or_else(nowhere)?;
    let (names, unsure) = {
        let _changes = locks::take(
            machine,
            locks::Which::Changes,
            "looking for backups to copy",
            patience,
            &mut |who| talk.say(&format!("Waiting for {who}")),
        )?;
        let all = backup::all(machine, &key::read(machine)?)?;
        let names: Vec<String> = all.whole.into_iter().map(|backup| backup.name).collect();
        // Only read by who has that lock too, so nobody sees half of it.
        machine.write_new(
            &machine.places.copying(),
            names.join("\n").as_bytes(),
            Access::SECRET,
        )?;
        (names, all.unsure)
    };
    let skipped =
        || Fault::failed("A backup here couldn't be looked at and isn't copied. The others are");
    let newest = names.last().cloned().ok_or_else(|| {
        if unsure {
            return skipped();
        }
        Fault::new(
            Kind::Gone,
            "There is no backup to copy yet. To make one: sudo moose backup",
        )
    })?;
    talk.say(&format!("Copying to {}", place.words()));
    let to = Other {
        who: place.who.clone(),
        port: place.port,
        key: at.join("key"),
        known: at.join("known"),
    };
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let from = machine.places.backups();
    machine
        .net
        .copy(&from, &["files"], &to)
        .and_then(|()| machine.net.copy(&from, &names, &to))
        .map_err(|fault| told(fault, &place))?;
    if unsure { Err(skipped()) } else { Ok(newest) }
}

fn nowhere() -> Fault {
    Fault::new(
        Kind::Gone,
        "No other machine is named yet. To name one: sudo moose backup-copy <user>@<machine>:<folder>",
    )
}

fn told(fault: Fault, place: &Place) -> Fault {
    let what = match fault.kind {
        Kind::Refused => format!(
            "{} doesn't let this server in, or is another machine than when this was set up. To set it up again: sudo moose backup-copy {}{}",
            place.who,
            place.words(),
            if place.port == 22 {
                String::new()
            } else {
                format!(" --port {}", place.port)
            }
        ),
        Kind::Full => format!("The disk of {} is full", place.who),
        Kind::Away => format!("{} doesn't answer: {}", place.who, fault.what),
        _ => return fault,
    };
    Fault::new(fault.kind, what)
}

/// Copies to the machine in use, or to the new one, which is in use once it
/// worked. Called with the lock on copies.
fn copy(machine: &Machine, new: bool, talk: &Talk, patience: Duration) -> Done<Place> {
    let at = if new {
        machine.places.copies_new()
    } else {
        machine.places.copies()
    };
    let began = machine.clock.now();
    let sent = send(machine, &at, talk, patience);
    let _hold = machine.stop.hold();
    let _ = machine.files.remove(&machine.places.copying());
    let done = sent.and_then(|newest| {
        if new {
            adopt(machine)?;
        }
        Ok(newest)
    });
    // One that is only being set up is told to who sits there, and to nobody else.
    if !new || done.is_ok() {
        note(machine, began, &done)?;
    }
    done?;
    place(machine)?.ok_or_else(nowhere)
}

fn note(machine: &Machine, began: Moment, done: &Done<String>) -> Done {
    let changes = locks::take(
        machine,
        locks::Which::Changes,
        "noting a copy",
        locks::PATIENCE,
        &mut |_| {},
    )?;
    Store::open(machine, &changes)?.write(|s| {
        let backup = &mut s.backup;
        match done {
            Ok(newest) => {
                (backup.copied, backup.copied_last) = (Some(began), Some(newest.clone()));
                (backup.copy_failed, backup.copy_tried) = (None, Some(began));
            }
            // Broken off for somebody: it is due as it was.
            Err(fault) if fault.is(Kind::Stopped) => {}
            Err(fault) => {
                let since = backup.copy_failed.take().map_or(began, |f| f.since);
                let why = fault.what.clone();
                let word = match fault.kind {
                    Kind::Full => Word::DiskFull,
                    Kind::Away => Word::Unreachable,
                    Kind::Refused => Word::Refused,
                    _ => Word::Other,
                };
                backup.copy_failed = Some(Failure { since, why, word });
                backup.copy_tried = Some(began);
            }
        }
    })
}

// ---- Setting it up ----

/// What to paste on the other machine, all of it one line. It makes the folder
/// and lets the key in for one thing alone. Not into the home folder, nor one
/// that is in it: there the key could add files that run at the next sign-in.
/// The last line of the file with the keys may have no end.
fn line_there(place: &Place, public: &str, kind: &str) -> String {
    let folder = &place.folder;
    let secret = public.split(' ').nth(1).unwrap_or_default();
    format!(
        "mkdir -p ~/.ssh {folder}/files && if case \"$(cd && pwd -P)/\" in \"$(cd {folder} && pwd -P)\"/*) true ;; *) false ;; esac; \
         then echo 'Not into the home folder: choose a folder of its own.'; \
         else chmod 700 ~/.ssh {folder} && {{ grep -qsF '{secret}' ~/.ssh/authorized_keys || {{ echo; \
         echo 'restrict,command=\"umask 077; exec rsync --server -tOre.LsfxC --ignore-existing . {folder}/\" {public} moose-backups'; }} \
         >> ~/.ssh/authorized_keys; }} && chmod 600 ~/.ssh/authorized_keys && command -v rsync && \
         ssh-keygen -lf /etc/ssh/ssh_host_{kind}_key.pub; fi"
    )
}

/// What `known` says of a machine, without its name: the kind and the key.
fn shows(known: &str) -> Vec<&str> {
    known.split_whitespace().skip(1).take(2).collect()
}

/// Makes `copies.new` ready. Asked for the same place again it keeps the key,
/// so that a line that was pasted there goes on counting.
fn prepare(machine: &Machine, place: &Place, talk: &Talk) -> Done {
    let (now, new) = (machine.places.copies(), machine.places.copies_new());
    talk.say(&format!("Asking {} for its key", place.machine()));
    let known = machine.net.host_key(place.machine(), place.port)?;
    let fingerprint = machine.net.fingerprint(&known)?;
    let (mut login, mut changed) = (None, false);
    for folder in [&now, &new] {
        let Ok(Some(before)) = place_in(machine, folder) else {
            continue;
        };
        if (&before.who, &before.folder) == (&place.who, &place.folder) {
            let read = |name: &str| machine.read_text(&folder.join(name), 100_000);
            login = read("key")?.zip(read("key.pub")?);
        }
        if (before.machine(), before.port) == (place.machine(), place.port) {
            let before = machine.read_text(&folder.join("known"), 100_000)?;
            changed |= before.is_some_and(|before| shows(&before) != shows(&known));
        }
    }
    machine.files.remove_all(&new)?;
    machine.files.make_folder(&new, Access::SECRET)?;
    let (key, public) = (new.join("key"), new.join("key.pub"));
    match &login {
        Some((secret, open)) => {
            machine.write_new(&key, secret.as_bytes(), Access::SECRET)?;
            machine.write_new(&public, open.as_bytes(), Access::SECRET)?;
        }
        None => {
            machine.net.new_login(&key)?;
            machine.files.flush(&key)?;
            machine.files.flush(&public)?;
        }
    }
    machine.write_new(
        &new.join("known"),
        format!("{}\n", known.trim_end()).as_bytes(),
        Access::SECRET,
    )?;
    let open = machine
        .read_text(&public, 100_000)?
        .ok_or_else(|| Fault::failed("The key for the other machine isn't there"))?;
    machine.files.flush(&new)?;
    machine.write_new(&new.join(TO), place.text().as_bytes(), Access::SECRET)?;
    machine.files.flush(&new)?;
    machine.files.flush(&machine.places.home)?;

    if changed {
        talk.wrong(&format!(
            "{} doesn't show the key it had before. Unless you set it up anew or changed its SSH, \
             something else may answer under its name.",
            place.machine()
        ));
    }
    let open: Vec<&str> = open.split_whitespace().take(2).collect();
    let kind = match *shows(&known).first().unwrap_or(&"") {
        kind if kind.starts_with("ecdsa") => "ecdsa",
        "ssh-rsa" => "rsa",
        _ => "ed25519",
    };
    talk.say(&format!(
        "1. Sign in on {} as {}, and paste this there, all of it as one line:\n\n{}\n\n\
         \x20  It makes the folder and lets this server add backups to it. With the key for\n\
         \x20  that, nobody can read, change or delete anything there, or do anything else.\n\n\
         2. It ends by showing that machine's fingerprint. It has to be this one, or\n\
         \x20  something else answers under its name:\n\n   {fingerprint}\n",
        place.machine(),
        place.user(),
        line_there(place, &open.join(" "), kind),
    ));
    Ok(())
}

fn say_copied(talk: &Talk, place: &Place) {
    talk.say(&format!(
        "The backups are at {}, and each new one is added.",
        place.words()
    ));
    talk.say("Nothing is deleted there, neither by this server nor by itself.");
}

// ---- The commands ----

/// `backup-copy`, in all its forms.
pub fn command(machine: &Machine, what: &words::Copy) -> Exit {
    let talk = Talk::new(machine);
    let done = state::read(machine).and_then(|_| {
        let _lock = locks::take(
            machine,
            locks::Which::Copies,
            "copies to another machine being set up or made",
            locks::PATIENCE,
            &mut |who| talk.say(&format!("Waiting for {who}")),
        )?;
        settle(machine)?;
        match what {
            words::Copy::Show => show(machine, &talk),
            words::Copy::Now => {
                let new = place_in(machine, &machine.places.copies_new())?.is_some();
                if !new && place(machine)?.is_none() {
                    return Err(nowhere());
                }
                let place = copy(machine, new, &talk, locks::PATIENCE)?;
                say_copied(&talk, &place);
                Ok(())
            }
            words::Copy::Off => off(machine, &talk),
            words::Copy::To { who, folder, port } => {
                let place = Place::of(who, folder, *port).ok_or_else(|| {
                    Fault::failed(format!(
                        "{who}:{folder} doesn't name a machine and a folder there. No part of the folder may start with a dot or a dash"
                    ))
                })?;
                set_up(machine, &place, &talk)
            }
        }
    });
    match done {
        Ok(()) => Exit::Done,
        Err(fault) => talk.trouble(&Trouble::as_before(fault.what)),
    }
}

fn show(machine: &Machine, talk: &Talk) -> Done {
    let new = place_in(machine, &machine.places.copies_new())?;
    match place(machine)? {
        Some(place) => {
            talk.say(&format!("Backups are copied to {}.", place.words()));
            let backup = state::read(machine)?.backup;
            if let Some(copied) = backup.copied {
                talk.say(&format!("Last on {}.", copied.words()));
            }
            if let Some(failed) = backup.copy_failed {
                talk.say(&format!(
                    "It fails since {}: {}",
                    failed.since.words(),
                    failed.why
                ));
            }
            talk.say(
                "To copy now: sudo moose backup-copy now. To end it: sudo moose backup-copy off",
            );
        }
        None if new.is_none() => talk.say(&nowhere().what),
        None => {}
    }
    if let Some(new) = new {
        talk.say(&format!(
            "{} is set up, and no copy has reached it yet. To try: sudo moose backup-copy now",
            new.words()
        ));
    }
    Ok(())
}

fn set_up(machine: &Machine, place: &Place, talk: &Talk) -> Done {
    prepare(machine, place, talk)?;
    let later =
        "Once both are done: sudo moose backup-copy now. From then on each backup is copied.";
    let answer = if machine.terminal.is_there() {
        machine
            .terminal
            .ask("Once both are done, press Enter (Ctrl-C to do that later):")?
    } else {
        None
    };
    if answer.is_none() {
        talk.say(later);
        return Ok(());
    }
    let place = copy(machine, true, talk, locks::PATIENCE)
        .map_err(|fault| Fault::new(fault.kind, format!("{}.\n{later}", fault.what)))?;
    say_copied(talk, &place);
    Ok(())
}

fn off(machine: &Machine, talk: &Talk) -> Done {
    let was = place(machine).ok().flatten();
    // Without `to` the rest is a leftover, which the next command clears away.
    for folder in [machine.places.copies_new(), machine.places.copies()] {
        if machine.files.look(&folder)?.is_some() {
            machine.files.remove(&folder.join(TO))?;
            machine.files.flush(&folder)?;
            machine.files.remove_all(&folder)?;
        }
    }
    machine.files.flush(&machine.places.home)?;
    let changes = locks::take(
        machine,
        locks::Which::Changes,
        "ending copies",
        locks::PATIENCE,
        &mut |who| talk.say(&format!("Waiting for {who}")),
    )?;
    Store::open(machine, &changes)?.write(|s| {
        let backup = &mut s.backup;
        (backup.copied, backup.copied_last) = (None, None);
        (backup.copy_tried, backup.copy_failed) = (None, None);
    })?;
    match was {
        Some(place) => {
            talk.say(&format!(
                "Backups are no longer copied. What is at {} stays.",
                place.words()
            ));
            talk.say(
                "There, delete the line that ends in moose-backups from ~/.ssh/authorized_keys.",
            );
        }
        None => talk.say("Backups aren't copied to another machine."),
    }
    Ok(())
}

/// `work copies`, started by the timer. While another copy is under way, or is
/// being set up, it does nothing.
pub fn work(machine: &Machine) -> Exit {
    let talk = Talk::new(machine);
    let copied = || -> Done {
        let Some(_lock) =
            locks::try_take(machine, locks::Which::Copies, "copying backups elsewhere")?
        else {
            return Ok(());
        };
        settle(machine)?;
        // A damaged `to` is told as a copy that failed.
        if matches!(place(machine), Ok(None)) {
            return Ok(());
        }
        copy(machine, false, &talk, LONG).map(drop)
    };
    match copied() {
        Ok(()) => Exit::Done,
        Err(fault) => {
            log::note(machine, &fault.what);
            talk.wrong(&fault.what);
            Exit::NotDone
        }
    }
}

#[cfg(test)]
#[path = "copies_tests.rs"]
mod tests;
