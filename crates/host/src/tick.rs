//! The run each minute, and the units of systemd that start it and the long
//! work. In this order: a change that is open is ended; what is to run is
//! started, and what isn't is stopped; what nothing needs any more is cleared
//! away; what the owner's buttons or the time ask for is started, each in a
//! unit of its own, so that this one always ends soon.

use crate::{
    backup, change, copies,
    fault::{Done, Kind},
    install, log,
    machine::{Access, Machine, beside},
    output::Exit,
    release, restore, run, sets,
    settings::Settings,
    state::{Store, Tries, Wanted, What, locks},
    switch,
    told::{self, Seen},
    uninstall, update,
};

/// At most so often a backup is made for the button in the app.
const BUTTON: i64 = 3_600;
/// What is well for so long isn't ill any more.
const WELL: i64 = 600;
/// The name of the whole server among [`State::tries`](crate::state::State).
const ALL: &str = "server";

pub fn tick(machine: &Machine) -> Exit {
    let mut seen = Seen::default();
    let ran = run(machine, &mut seen);
    // Whatever went wrong: that is what its owner has to hear.
    told::tell(machine, &seen);
    match ran {
        Ok(()) => Exit::Done,
        Err(fault) => {
            // Docker may be away for hours, and `doctor` says so.
            if !fault.is(Kind::Away) {
                log::note(machine, &fault.what);
            }
            Exit::HalfDone
        }
    }
}

fn run(machine: &Machine, seen: &mut Seen) -> Done {
    let what = "the run each minute";
    let Some(lock) = locks::try_take(machine, locks::Which::Changes, what)? else {
        seen.under_way = true;
        return Ok(());
    };
    let mut store = match Store::open(machine, &lock) {
        // Nothing is installed here.
        Err(fault) if fault.is(Kind::Gone) => return Ok(()),
        store => store?,
    };
    let _hold = machine.stop.hold();
    if store.state().change.is_some() {
        if !switch::is_time_again(store.state(), machine) {
            return Ok(());
        }
        let what = store.state().change.as_ref().map(|change| change.what);
        let stays = switch::settle(machine, &mut store)?;
        // Of an update the version is told that didn't start.
        seen.undone = !stays && what != Some(What::Update);
    }
    if store.state().wanted == Wanted::Gone {
        return uninstall::go_on(machine, store, lock);
    }
    if store.state().current.is_none() {
        install::unmake(machine, &mut store)?;
        return release::clear(machine, &lock);
    }
    let settings = backup::settings_now(machine, store.state())?;
    let stands = if store.state().wanted == Wanted::Running {
        keep_running(machine, &mut store, &settings)
    } else {
        keep_stopped(machine, &store, &settings)
    };
    let cleared = clear(machine, &lock, &mut store);
    let started = start_work(machine, &mut store, &settings);
    stands.and(cleared).and(started)
}

fn keep_stopped(machine: &Machine, store: &Store, settings: &Settings) -> Done {
    // A backup of a stopped server that was cut off ends by itself what it woke.
    if store.state().backup.woke {
        return Ok(());
    }
    if store.state().wanted == Wanted::Moved {
        return run::stand_closed(machine, settings);
    }
    if run::any_runs(&machine.docker.parts()?) {
        run::stop(machine, true)?;
    }
    Ok(())
}

fn keep_running(machine: &Machine, store: &mut Store, settings: &Settings) -> Done {
    let now = machine.clock.now();
    let parts = machine.docker.parts()?;
    let is_time = |store: &Store, name: &str| {
        let tries = store.state().tries.get(name);
        tries.is_none_or(|tries| tries.is_time_again(now))
    };
    let tried = |store: &mut Store, name: &str| {
        store.write(|s| {
            let tries = Tries::after(s.tries.get(name).copied(), now);
            s.tries.insert(name.to_string(), tries);
        })
    };
    if !run::all_run(&parts, settings) {
        if is_time(store, ALL) {
            tried(store, ALL)?;
            let set = store.state().current.expect("its settings were read");
            sets::ensure_images(machine, store.state(), set)?;
            let project = sets::project(machine, &machine.places.current())?;
            run::up_and_go(machine, &project, settings)?;
        }
        return Ok(());
    }
    let mut due = Vec::new();
    for part in parts.iter().filter(|part| run::is_stuck(part, now)) {
        if is_time(store, &part.service) {
            tried(store, &part.service)?;
            due.push(part.service.as_str());
        }
    }
    if !due.is_empty() {
        for service in run::mend(machine, &parts, |part| due.contains(&part.service.as_str()))? {
            log::note(
                machine,
                &format!("{service} didn't answer for minutes, and was started again"),
            );
        }
    }
    let well = |name: &String| {
        let for_long = |part: &crate::machine::Part| {
            part.is_well() && part.started.is_none_or(|at| now.since(at) >= WELL)
        };
        match run::part(&parts, name) {
            Some(part) => for_long(part),
            None => parts.iter().all(for_long),
        }
    };
    if store.state().tries.keys().any(well) {
        store.write(|s| s.tries.retain(|name, _| !well(name)))?;
    }
    Ok(())
}

/// What commands that were cut off left.
fn clear(machine: &Machine, lock: &locks::Lock, store: &mut Store) -> Done {
    let places = &machine.places;
    let halves = [
        places.env(),
        places.current(),
        places.page().join("index.html"),
        places.asked().join("backup"),
        places.asked().join("update"),
        places.where_to(),
        told::place(machine),
    ];
    for half in halves {
        machine.files.remove(&beside(&half))?;
    }
    run::bound_asked(machine)?;
    release::clear(machine, lock)?;
    let sets = sets::clear(machine, store.state());
    let restored = restore::tidy(machine, store);
    backup::tidy(machine, store).and(restored).and(sets)
}

fn start_work(machine: &Machine, store: &mut Store, settings: &Settings) -> Done {
    let now = machine.clock.now();
    let start = |work: &str| machine.units.start(&change::unit(work));
    if store.state().nights.last.is_none() {
        // The first night is the next one.
        store.write(|s| s.nights.last = Some(now))?;
    }
    if store.state().wanted == Wanted::Running {
        let rested = backup::is_over(store.state().nights.button, BUTTON as u64, now);
        if rested && run::is_asked(machine, "backup")? {
            store.write(|s| s.nights.button = Some(now))?;
            run::forget_button(machine, "backup")?;
            return start("backup");
        }
        // It backs up first itself.
        if update::is_due(machine, store.state(), settings)? {
            return start("update");
        }
    }
    if backup::is_due(store.state(), settings, now) {
        return start("backup");
    }
    // It has a lock of its own, and is no reason for a backup to wait.
    if copies::place(machine)?.is_some() && copies::is_due(store.state(), settings, now) {
        start("copies")?;
    }
    Ok(())
}

// ---- systemd ----

pub const TIMER: &str = "moose-tick.timer";

const UNITS: [(&str, &str); 3] = [
    (
        TIMER,
        "\
[Unit]
Description=Moose: looks after the server each minute

[Timer]
OnBootSec=30
OnCalendar=minutely
AccuracySec=5

[Install]
WantedBy=timers.target
",
    ),
    (
        "moose-tick.service",
        "\
[Unit]
Description=Moose: looks after the server
Wants=docker.service
After=docker.service

[Service]
Type=oneshot
ExecStart=/opt/moose/bin/moose-host tick
TimeoutStartSec=infinity
LogLevelMax=notice
",
    ),
    (
        "moose-work@.service",
        "\
[Unit]
Description=Moose: %i
After=docker.service

[Service]
Type=oneshot
ExecStart=/opt/moose/bin/moose-host work %i
TimeoutStartSec=infinity
TimeoutStopSec=5min
KillMode=mixed
LogLevelMax=notice
Nice=19
IOSchedulingClass=idle
",
    ),
];

/// Puts the units in place as this version has them, and starts the timer.
pub fn put_units(machine: &Machine) -> Done {
    let folder = machine.places.units();
    let mut changed = false;
    for (name, text) in UNITS {
        let path = folder.join(name);
        let there = machine.read_text(&path, 100_000)?;
        if there.is_none_or(|there| there.as_str() != text) {
            machine.put(&path, text.as_bytes(), Access::OPEN)?;
            changed = true;
        }
    }
    if changed {
        machine.units.reload()?;
    }
    let timer = machine.units.state(TIMER)?;
    if changed || !timer.enabled || !timer.active {
        machine.units.enable(TIMER)?;
    }
    Ok(())
}

/// Takes them away, the timer first.
pub fn remove_units(machine: &Machine) -> Done {
    let folder = machine.places.units();
    if machine.files.look(&folder.join(TIMER))?.is_some() {
        machine.units.disable(TIMER)?;
    }
    let mut gone = false;
    for (name, _) in UNITS {
        let path = folder.join(name);
        gone |= machine.files.look(&path)?.is_some();
        machine.files.remove(&path)?;
        machine.files.remove(&beside(&path))?;
    }
    if gone {
        machine.files.flush(&folder)?;
        machine.units.reload()?;
    }
    Ok(())
}
