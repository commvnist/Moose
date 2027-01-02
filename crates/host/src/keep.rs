//! Which backups stay, and clearing away the others.
//!
//! Kept are those of the last 24 hours, the newest of each of the last 7 days
//! and of some weeks that have one, and the newest of another version than the
//! newest one's, for going back to. Databases in backups take a quarter of the
//! disk at most, and what members deleted a quarter of what their files may;
//! both give way while less than a tenth of the disk is free. Never does the
//! newest go, and never the one of the other version.
//!
//! Nothing here looks at the clock. Hours, days and weeks are counted in time
//! the machine saw go by between backups, from the first of them on.

use crate::{
    backup::{self, All, Backup, PART},
    copies::{self, Reading},
    fault::{Done, Fault, Kind},
    log,
    machine::{Machine, Secret},
    state::Version,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const DAY: u64 = 86_400;
const DAYS: usize = 7;

/// So many weeks one backup of each week stays.
pub fn weeks(settings: &BTreeMap<String, Secret>) -> u64 {
    backup::number(settings, "MOOSE_BACKUP_WEEKS", (1, 104), 4)
}

/// Why a backup stays. Those further down go first where room is short.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stays {
    /// The newest, or the newest of the other version.
    Always,
    Week,
    Day,
    Hour,
    No,
}

/// What it takes to choose: of each backup, oldest first.
#[derive(Clone, Copy, Debug)]
pub struct One {
    /// See [`Manifest::run`](crate::backup::Manifest::run).
    pub run: u64,
    pub version: Version,
}

pub fn choose(all: &[One], most_weeks: usize) -> Vec<Stays> {
    let mut stays = vec![Stays::No; all.len()];
    let Some(newest) = all.last() else {
        return stays;
    };
    let (mut days, mut weeks) = (BTreeSet::new(), BTreeSet::new());
    let mut other = false;
    for (one, stays) in all.iter().zip(&mut stays).rev() {
        let (day, week) = (one.run / DAY, one.run / (7 * DAY));
        if newest.run.saturating_sub(one.run) <= DAY {
            *stays = Stays::Hour;
        }
        if days.len() < DAYS && days.insert(day) {
            *stays = Stays::Day;
        }
        if weeks.len() < most_weeks && weeks.insert(week) {
            *stays = Stays::Week;
        }
        if !other && one.version != newest.version {
            (other, *stays) = (true, Stays::Always);
        }
    }
    if let Some(last) = stays.last_mut() {
        *last = Stays::Always;
    }
    stays
}

/// In which order those that may go do so where room is short: of the hours
/// every second from the oldest on, and again of what is left; then the days
/// so, then the weeks.
pub fn in_order(stays: &[Stays]) -> Vec<usize> {
    let mut order = Vec::new();
    for class in [Stays::Hour, Stays::Day, Stays::Week] {
        let mut left: Vec<usize> = (0..stays.len()).filter(|at| stays[*at] == class).collect();
        while !left.is_empty() {
            let (go, stay): (Vec<_>, Vec<_>) = left
                .iter()
                .enumerate()
                .partition(|(place, _)| place.is_multiple_of(2));
            order.extend(go.into_iter().map(|(_, at)| *at));
            left = stay.into_iter().map(|(_, at)| *at).collect();
        }
    }
    order
}

/// Clears away what `all` has too many of. `read` names the backup that was
/// read back in this very run. Without one the newest is read first: none goes
/// for the sake of one that turns out to be damaged. `wants` is how much is to
/// be free, where that is more than a tenth of the disk.
pub fn clear(
    machine: &Machine,
    settings: &BTreeMap<String, Secret>,
    all: All,
    read: Option<&str>,
    wants: u64,
) -> Done {
    if all.unsure {
        return Err(Fault::failed(
            "A backup couldn't be looked at, so none is cleared away",
        ));
    }
    let mut whole = all.whole;
    while let Some(newest) = whole.last() {
        if read == Some(newest.name.as_str()) {
            break;
        }
        match backup::check(machine, newest) {
            Ok(()) => break,
            Err(fault) if fault.is(Kind::Damaged) => {
                log::note(
                    machine,
                    &format!("The backup {} is damaged: {}", newest.name, fault.what),
                );
                whole.pop();
            }
            Err(fault) => return Err(fault),
        }
    }
    // What is copied elsewhere just now stays until that is done.
    let reading = copies::reading(machine)?.and(all.restoring);
    let weeks = weeks(settings) as usize;
    let of = |whole: &[Backup]| {
        let all: Vec<One> = whole
            .iter()
            .map(|backup| One {
                run: backup.manifest.run,
                version: backup.manifest.version,
            })
            .collect();
        choose(&all, weeks)
    };
    let go: Vec<String> = whole
        .iter()
        .zip(of(&whole))
        .filter(|(backup, stays)| *stays == Stays::No && !reading.has(&backup.name))
        .map(|(backup, _)| backup.name.clone())
        .collect();
    remove(machine, &mut whole, &go)?;

    let room = || machine.files.room(&machine.places.backups());
    let least = (room()?.whole / 10).max(wants);
    let most = backup::number(settings, "MOOSE_MEDIA_MAX_GB", (0, 1 << 30), 20);
    let may = most.saturating_mul(1_000_000_000) / 4;
    let lacks = least.saturating_sub(room()?.free);
    bound_files(machine, &whole, &of(&whole), &reading, may, lacks)?;

    let stays = of(&whole);
    let may = room()?.whole / 4;
    for name in in_order(&stays)
        .into_iter()
        .map(|at| whole[at].name.clone())
        .collect::<Vec<_>>()
    {
        let taken: u64 = whole.iter().map(Backup::bytes).sum();
        if taken <= may && room()?.free >= least {
            break;
        }
        if !reading.has(&name) {
            remove(machine, &mut whole, &[name])?;
        }
    }
    Ok(())
}

/// Takes their names away first, on the disk too: so none is ever found with a
/// part of it gone.
fn remove(machine: &Machine, whole: &mut Vec<Backup>, go: &[String]) -> Done {
    if go.is_empty() {
        return Ok(());
    }
    for name in go {
        let part = machine.places.backup(&format!("{name}{PART}"));
        machine.files.rename(&machine.places.backup(name), &part)?;
    }
    whole.retain(|backup| !go.contains(&backup.name));
    sweep(machine, whole)
}

/// Removes every `.part`, and before the last of them goes, the members' files
/// that no backup names. Both come from a backup that is being made or cleared
/// away, so whoever calls it has the lock on changes. `whole` saves reading
/// again what is known of them.
pub fn sweep(machine: &Machine, whole: &[Backup]) -> Done {
    let all = match machine.files.list(&machine.places.backups()) {
        Err(fault) if fault.is(Kind::Gone) => return Ok(()),
        all => all?,
    };
    let parts: Vec<&String> = all.iter().filter(|name| name.ends_with(PART)).collect();
    if parts.is_empty() {
        return Ok(());
    }
    // Else one could have its old name again after the power was cut, and lack
    // what goes from the pool now.
    machine.files.flush(&machine.places.backups())?;
    let pool = machine.places.pool();
    let mut unnamed: BTreeSet<String> = match machine.files.list(&pool) {
        Err(fault) if fault.is(Kind::Gone) => BTreeSet::new(),
        names => names?.into_iter().collect(),
    };
    // Also what a backup names that doesn't count: its files are no one's to
    // delete. Many lists are the same, and are read once.
    let known: HashMap<&str, &str> = whole
        .iter()
        .map(|b| (b.name.as_str(), b.manifest.files.sha256.as_str()))
        .collect();
    let mut read = HashSet::new();
    for name in backup::names(machine)? {
        if unnamed.is_empty() {
            break;
        }
        if known
            .get(name.as_str())
            .is_some_and(|sum| !read.insert(*sum))
        {
            continue;
        }
        let listed = backup::files(machine, &machine.places.backup(&name));
        match backup::of_backup(listed)? {
            Ok(files) => files.iter().for_each(|file| {
                unnamed.remove(&file.name);
            }),
            // Nobody knows what it names, so every file stays.
            Err(_) => unnamed.clear(),
        }
    }
    for name in &unnamed {
        machine.files.remove(&pool.join(name))?;
    }
    if !unnamed.is_empty() {
        machine.files.flush(&pool)?;
    }
    for name in parts {
        machine.files.remove_all(&machine.places.backup(name))?;
    }
    Ok(())
}

/// Members' files that the newest backup doesn't name any more were deleted.
/// Older backups hold them, up to a bound: past it those go that were deleted
/// first. A backup then lacks them, as if its members had deleted them before.
fn bound_files(
    machine: &Machine,
    whole: &[Backup],
    stays: &[Stays],
    reading: &Reading,
    may: u64,
    lacks: u64,
) -> Done {
    let Some(newest) = whole.last() else {
        return Ok(());
    };
    let sum = |backup: &Backup| backup.manifest.files.sha256.clone();
    if whole.iter().all(|backup| sum(backup) == sum(newest)) {
        return Ok(());
    }
    let (mut live, mut old) = (HashSet::new(), HashMap::new());
    // The last of those with the same list speaks for all of them.
    let mut done = HashSet::new();
    for (at, backup) in whole.iter().enumerate().rev() {
        let fixed = stays[at] == Stays::Always || reading.has(&backup.name);
        if !done.insert((fixed, sum(backup))) {
            continue;
        }
        // Of one whose list is damaged nobody knows what it names.
        let listed = backup::of_backup(backup::files(machine, &backup.folder))?;
        for file in listed.unwrap_or_default() {
            if fixed {
                live.insert(file.name);
            } else {
                old.entry(file.name).or_insert((at, file.sum.bytes));
            }
        }
    }
    let pool = machine.places.pool();
    let there: HashSet<String> = machine.files.list(&pool)?.into_iter().collect();
    let mut old: Vec<(usize, String, u64)> = old
        .into_iter()
        .filter(|(name, _)| there.contains(name) && !live.contains(name))
        .map(|(name, (last, bytes))| (last, name, bytes))
        .collect();
    old.sort_unstable();
    let mut taken: u64 = old.iter().map(|(.., bytes)| bytes).sum();
    let (mut lacks, mut gone) = (lacks, 0);
    for (_, name, bytes) in &old {
        if taken <= may && lacks == 0 {
            break;
        }
        machine.files.remove(&pool.join(name))?;
        (taken, lacks) = (taken - bytes, lacks.saturating_sub(*bytes));
        gone += 1;
    }
    if gone > 0 {
        machine.files.flush(&pool)?;
        log::note(
            machine,
            &format!("To save room, {gone} files that members had deleted went from older backups"),
        );
    }
    Ok(())
}
