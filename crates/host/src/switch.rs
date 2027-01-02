//! The one way in which a running server changes: from one set to another, with
//! a journal. Wherever it is cut off, [`settle`] ends it, and then either the
//! old set runs or the new one, whole.
//!
//! | Step | What is done | Cut off here |
//! |---|---|---|
//! | `begun` | The journal says which set comes | back |
//! | `stopped` | *The server stops; its database is copied* | back |
//! | `swapped` | *The copy takes the database's name* | back |
//! | `placed` | `current` shows the new set, `.env` what it was made of | back |
//! | `started` | Its containers start | back |
//! | `opened` | *It is well, and people are let in* | on, or back if it isn't well |
//! | `stays` | One write: it is the good one | on |
//!
//! *Only with another version, and for a restore, which has loaded its database
//! instead of copying one.* A new version may change the database as it
//! starts, and the old one can't read that. So the new one starts on a copy,
//! while nobody is let in: going back finds the database as the old one left it.
//! Once people were let in, what they wrote is in the new one, and it is left
//! only if it doesn't run.
//!
//! Going back needs no room and no download. Where Docker is away it can't be
//! done: the journal stays open, and the run each minute tries again.

use crate::{
    backup::DATABASE,
    fault::{Done, Fault, Kind},
    install, log,
    machine::{Access, Machine, Secret, settings_in},
    release,
    run::{self, Https},
    sets, settings,
    state::{Change, Hold, SetNumber, State, Step, Store, Swap, Tries, Wanted, What, locks::Lock},
};

/// How long HTTPS may take to come back, in seconds.
pub const HTTPS: u64 = 120;
/// Stays free beside a copy of the database.
const SPARE: u64 = 1 << 30;
/// See there.
const COPIED: &str = include_str!("copied.sql");

/// A change that is prepared: its set is made and its images are there.
pub struct Plan {
    pub what: What,
    pub to: SetNumber,
    /// With another version, and for a restore.
    pub databases: Option<Swap>,
    /// `.env` as it was read for this set, and as it is to be.
    pub env: Option<(Secret, Secret)>,
    /// It answered over HTTPS before whoever made this plan stopped it.
    pub answered: bool,
}

/// Whether the new set goes on with a copy of the database. A restore brings
/// its own.
fn copies(what: What) -> bool {
    matches!(what, What::Update | What::Rollback)
}

/// How a change ended.
#[derive(Debug)]
pub enum Ended {
    New,
    /// The old set is back, and why.
    Back(Fault),
    /// Neither yet.
    Open(Fault),
}

/// The databases of a change to another version.
pub fn copied() -> Swap {
    Swap {
        beside: "moose_copy".into(),
        before: "moose_before".into(),
    }
}

/// Whether a copy of the database has room.
pub fn has_room(machine: &Machine) -> Done {
    let databases = machine.databases.list()?;
    let database = databases.iter().find(|database| database.name == DATABASE);
    let needs = database.map_or(0, |database| database.bytes);
    let free = machine.files.room(&machine.docker.about()?.folder)?.free;
    if free >= needs.saturating_add(SPARE) {
        return Ok(());
    }
    Err(Fault::new(
        Kind::Full,
        format!(
            "The disk is nearly full: a change of version copies the database first, which takes {} MB and has to leave 1 GB free, and {} MB are",
            needs.div_ceil(1_000_000),
            free / 1_000_000
        ),
    ))
}

// ---- Forward ----

/// Makes the change, or goes back. Ctrl-C has it go back until people are let
/// in, and changes nothing after.
pub fn change<'m>(machine: &'m Machine, lock: &Lock, store: &mut Store<'m>, plan: &Plan) -> Ended {
    let _hold = machine.stop.hold();
    let begun = forward(machine, store, plan);
    let Err(fault) = begun else {
        if let Err(fault) = finish(machine, store) {
            // It stays all the same, and the run each minute clears it up.
            log::note(machine, &fault.what);
        }
        clear(machine, store);
        return Ended::New;
    };
    log::note(machine, &fault.what);
    // Whether the last write got there is read again, not guessed.
    let settled = Store::open(machine, lock).and_then(|again| {
        *store = again;
        match &store.state().change {
            None => Ok(false),
            Some(_) => end(machine, store, Some(&fault)),
        }
    });
    match settled {
        Ok(stays) => {
            clear(machine, store);
            if stays {
                Ended::New
            } else {
                Ended::Back(fault)
            }
        }
        Err(why) => {
            log::note(machine, &why.what);
            Ended::Open(fault)
        }
    }
}

/// What can't be cleared up now, the run each minute does.
fn clear(machine: &Machine, store: &Store) {
    if store.state().change.is_none()
        && let Err(fault) = sets::clear(machine, store.state())
    {
        log::note(machine, &fault.what);
    }
}

fn step(store: &mut Store, step: Step) -> Done {
    store.write(|s| {
        if let Some(change) = &mut s.change {
            change.step = step;
        }
    })
}

fn forward(machine: &Machine, store: &mut Store, plan: &Plan) -> Done {
    let asked = || {
        if machine.stop.is_asked() {
            Err(Fault::stopped())
        } else {
            Ok(())
        }
    };
    if let Some((was, _)) = &plan.env {
        is_as_read(machine, was)?;
    }
    let from = store.state().current;
    let https = match from {
        Some(_) if plan.answered => true,
        Some(from) => {
            let settings = settings_in(&sets::env(machine, from)?);
            run::https(machine, &settings)? != Https::No
        }
        None => false,
    };
    if let Some(swap) = &plan.databases {
        // No change is open, so nobody needs one that is still called so. Later
        // it would be taken for the one to go back to.
        machine.databases.remove(&swap.before)?;
        if copies(plan.what) {
            machine.databases.remove(&swap.beside)?;
        }
    }
    let began = machine.clock.now();
    store.write(|s| {
        s.highest = s.highest.max(plan.to.0);
        s.change = Some(Change {
            what: plan.what,
            from,
            to: plan.to,
            step: Step::Begun,
            began,
            databases: plan.databases.clone(),
            https,
            tries: None,
        });
    })?;
    asked()?;
    if let Some(swap) = &plan.databases {
        step(store, Step::Stopped)?;
        run::stop(machine, false)?;
        asked()?;
        if copies(plan.what) {
            machine.databases.copy(DATABASE, &swap.beside)?;
            machine.databases.ask(&swap.beside, COPIED)?;
            asked()?;
        }
        step(store, Step::Swapped)?;
        machine
            .databases
            .rename(&[(DATABASE, &swap.before), (&swap.beside, DATABASE)])?;
        asked()?;
    }
    step(store, Step::Placed)?;
    point_to(machine, plan.to)?;
    if let Some((was, is)) = &plan.env {
        put_env(machine, was, is)?;
    }
    asked()?;
    step(store, Step::Started)?;
    let current = machine.places.current();
    let project = sets::project(machine, &current)?;
    let settings = settings_in(&sets::env(machine, plan.to)?);
    if plan.databases.is_some() {
        run::up_inside(machine, &project).map_err(|fault| because(machine, &settings, fault))?;
        asked()?;
        step(store, Step::Opened)?;
    }
    open_up(machine, store, &asked)
}

/// The last part of it: all of the new set gets well, and stays.
fn open_up(machine: &Machine, store: &mut Store, asked: &dyn Fn() -> Done) -> Done {
    let change = open(store)?;
    let project = sets::project(machine, &machine.places.current())?;
    let settings = settings_in(&sets::env(machine, change.to)?);
    run::up(machine, &project, &settings).map_err(|fault| because(machine, &settings, fault))?;
    if change.https && run::wait_https(machine, &settings, HTTPS)? == Https::No {
        return Err(Fault::failed(format!(
            "https://{} worked before, and didn't come back within {} minutes",
            settings::get(&settings, settings::DOMAIN),
            HTTPS / 60
        )));
    }
    if change.step != Step::Opened {
        asked()?;
    }
    stays(machine, store, &change)
}

fn stays(machine: &Machine, store: &mut Store, change: &Change) -> Done {
    let version = sets::version(machine, change.to)?;
    let before = match store.state().good {
        Some(good) => Some((good, sets::version(machine, good)?)),
        None => None,
    };
    store.write(|s| {
        if let Some((good, left)) = before.filter(|(_, before)| *before != version) {
            s.before = Some(good);
            // Its owner went back on purpose: no night undoes that.
            if matches!(change.what, What::Rollback | What::Restore) && version < left {
                s.held = Some(Hold {
                    since: change.began,
                    from: left,
                });
            }
        }
        (s.current, s.good) = (Some(change.to), Some(change.to));
        s.installing = false;
        if matches!(change.what, What::Install | What::Update) {
            release::updated(s, version);
        }
        if let Some(change) = &mut s.change {
            change.step = Step::Stays;
        }
    })
}

/// The fault, and the likeliest reason from the log of the part that is ill.
fn because(machine: &Machine, settings: &settings::Settings, fault: Fault) -> Fault {
    let why = run::why_not(machine, settings);
    let what = settings::hide(&fault.what, settings);
    Fault {
        what: why.map_or(what.clone(), |why| format!("{what}. Its log says: {why}")),
        ..fault
    }
}

fn point_to(machine: &Machine, set: SetNumber) -> Done {
    let places = &machine.places;
    let to = places.link_to(set);
    match machine.files.read_link(&places.current()) {
        // It may be so, and not on the disk yet.
        Ok(now) if now == to => machine.files.flush(&places.home),
        _ => machine.put_link(&to, &places.current()),
    }
}

/// Nobody changed the owner's file since.
fn is_as_read(machine: &Machine, was: &str) -> Done {
    match settings::read(machine)? {
        Some(now) if *now == *was => Ok(()),
        _ => Err(Fault::failed(
            ".env was changed by somebody meanwhile, so this was broken off",
        )),
    }
}

/// Puts the owner's file to what the new set has.
fn put_env(machine: &Machine, was: &str, is: &str) -> Done {
    is_as_read(machine, was)?;
    if was != is {
        machine.put(&machine.places.env(), is.as_bytes(), Access::SECRET)?;
    }
    Ok(())
}

// ---- Ending one that was cut off ----

fn open(store: &Store) -> Done<Change> {
    let change = store.state().change.clone();
    change.ok_or_else(|| Fault::failed("No change is open"))
}

/// For a change that somebody finds open. True if the new set stays. After a
/// fault it is still open. Whoever calls it holds back Ctrl-C and has the lock.
pub fn settle(machine: &Machine, store: &mut Store) -> Done<bool> {
    let now = machine.clock.now();
    store.write(|s| {
        if let Some(change) = &mut s.change {
            change.tries = Some(Tries::after(change.tries, now));
        }
    })?;
    end(machine, store, None)
}

/// `broke` is what broke the change off just now, if this is who made it.
fn end(machine: &Machine, store: &mut Store, broke: Option<&Fault>) -> Done<bool> {
    let change = open(store)?;
    if change.step == Step::Opened {
        match go_on(machine, store, &change, broke.is_some()) {
            Err(fault) if matches!(fault.kind, Kind::Away | Kind::Stopped) => return Err(fault),
            Err(fault) => log::note(machine, &fault.what),
            Ok(()) => {}
        }
    }
    if open(store)?.step == Step::Stays {
        finish(machine, store)?;
        return Ok(true);
    }
    go_back(machine, store, broke)?;
    Ok(false)
}

/// People were let in. Whoever waited for it already looks only once more.
fn go_on(machine: &Machine, store: &mut Store, change: &Change, waited: bool) -> Done {
    if !waited {
        return open_up(machine, store, &|| Ok(()));
    }
    let settings = settings_in(&sets::env(machine, change.to)?);
    let well = run::is_well(&machine.docker.parts()?, &settings)
        && (!change.https || run::https(machine, &settings)? != Https::No);
    if well {
        stays(machine, store, change)
    } else {
        Err(Fault::failed("The new one isn't well"))
    }
}

/// The new set stays: lets go of the database from before, and ends the change.
fn finish(machine: &Machine, store: &mut Store) -> Done {
    if let Some(swap) = open(store)?.databases {
        // Where the server was stopped since, the run each minute stops it again.
        let current = machine.places.current();
        run::up_database(machine, &sets::project(machine, &current)?)?;
        machine.databases.remove(&swap.before)?;
        machine.databases.remove(&swap.beside)?;
    }
    store.write(|s| s.change = None)
}

/// Back to the set before, in an order in which the old server never finds
/// another's database, and no two run at once.
fn go_back(machine: &Machine, store: &mut Store, broke: Option<&Fault>) -> Done {
    if open(store)?.step == Step::Opened {
        // Whoever finds it half way back goes on back, and doesn't wait for the
        // new one any more: its database may have changed names already.
        step(store, Step::Started)?;
    }
    let change = open(store)?;
    let places = &machine.places;
    let Some(from) = change.from else {
        return install::unmake(machine, store);
    };
    let wanted = store.state().wanted == Wanted::Running;
    let swap = change
        .databases
        .as_ref()
        .filter(|_| change.step >= Step::Stopped);
    if swap.is_some() {
        run::stop(machine, false)?;
    }
    sets::ensure_images(machine, store.state(), from)?;
    point_to(machine, from)?;
    sets::env_back(machine, change.to)?;
    let project = sets::project(machine, &places.current())?;
    let settings = settings_in(&sets::env(machine, from)?);
    if let Some(swap) = swap {
        run::up_database(machine, &project)?;
        names_back(machine, swap, change.step)?;
    }
    if wanted {
        let started = run::up_and_go(machine, &project, &settings);
        let tried = settings_in(&sets::env(machine, change.to)?);
        match started {
            // The one it goes back to is damaged, and may never get well. What
            // is stopped, the run each minute starts again as it should be.
            Err(fault)
                if matches!(fault.kind, Kind::Failed | Kind::Slow)
                    && settings::volume(&settings) != settings::volume(&tried) =>
            {
                log::note(machine, &fault.what);
                run::stop(machine, true)?;
            }
            started => started?,
        }
    } else {
        run::stop(machine, true)?;
    }
    let version = sets::version(machine, change.to).ok();
    let by_itself = broke.is_none_or(|fault| !matches!(fault.kind, Kind::Stopped | Kind::Away));
    let ill = change.step >= Step::Started && by_itself;
    store.write(|s| {
        if let (What::Update, true, Some(version)) = (change.what, ill, version) {
            release::failed(s, version);
        }
        s.change = None;
    })?;
    // It is the old one from here on, well or not.
    if wanted && let Err(fault) = run::up(machine, &project, &settings) {
        log::note(machine, &because(machine, &settings, fault).what);
    }
    Ok(())
}

/// Which names there are says what was done.
fn names_back(machine: &Machine, swap: &Swap, step: Step) -> Done {
    let databases = &machine.databases;
    let names = databases.list()?;
    let has = |name: &str| names.iter().any(|database| database.name == name);
    if step >= Step::Swapped && has(&swap.before) {
        if has(DATABASE) {
            databases.remove(&swap.beside)?;
            databases.rename(&[(DATABASE, &swap.beside), (&swap.before, DATABASE)])?;
        } else {
            databases.rename(&[(&swap.before, DATABASE)])?;
        }
    }
    databases.remove(&swap.beside)
}

/// Whether the change that is open is to be tried again now.
pub fn is_time_again(state: &State, machine: &Machine) -> bool {
    let tries = state.change.as_ref().and_then(|change| change.tries);
    tries.is_none_or(|tries| tries.is_time_again(machine.clock.now()))
}
