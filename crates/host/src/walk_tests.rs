//! The walk over a small change made up for it: from one set of files to
//! another, with the steps that all changes have in common. And over the same
//! change with a flaw each, which the walk has to find.

use super::*;
use crate::{
    fault::{Done, Fault},
    log,
    machine::{Access, Project, Up, made_up::docker::Container},
    output::{Talk, Trouble},
    places::Places,
    state::{self, Change, SetNumber, State, Step, Store, Tries, Version, Wanted, What, locks},
};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
enum Flaw {
    None,
    /// The new set isn't flushed before the journal names it.
    Unflushed,
    /// `current` shows the new set before the journal says so.
    TooSoon,
    /// The half-made set of a change that never began stays.
    Leftovers,
    /// It ends at Ctrl-C in the middle, and says that all is as before.
    Impatient,
    /// The settings can be read by everybody.
    Open,
    /// A fault with a secret goes into the log.
    Talkative,
}

const SECRET: &str = "0123456789abcdef-secret";
const COMPOSE: &str = "services:
  postgres:
    image: postgres:18
  moosed:
    image: ${MOOSE_IMAGE}
";

fn env(version: u32) -> String {
    format!("MOOSE_IMAGE=moose:{version}\nPOSTGRES_PASSWORD={SECRET}\n")
}

fn project(places: &Places) -> Project {
    let current = places.current();
    Project {
        folder: places.home.clone(),
        env: current.join(".env"),
        files: vec![current.join("compose.yaml")],
    }
}

/// A server that runs set 1, of version 0.1.0.
fn server(healthy: impl Fn(&Container) -> bool + Send + Sync + 'static) -> MadeUp {
    let world = MadeUp::new();
    let places = world.machine_places();
    world.with(|w| {
        w.secrets.insert(SECRET.into());
        let set = places.set(SetNumber(1));
        w.disk.set(&set.join("compose.yaml"), COMPOSE.as_bytes());
        w.disk.set(&set.join(".env"), env(1).as_bytes());
        w.docker.add_image("id-pg", "postgres:18");
        w.docker.add_image("id-1", "moose:1");
        w.docker.add_image("id-2", "moose:2");
        w.docker.healthy = Arc::new(healthy);
    });
    world
        .run(|machine| {
            let lock = locks::take_now(machine, "an install").unwrap();
            machine
                .put_link(&places.link_to(SetNumber(1)), &places.current())
                .unwrap();
            machine
                .docker
                .up(&project(&places), &Up::default())
                .unwrap();
            let one = Some(SetNumber(1));
            let state = State {
                wanted: Wanted::Running,
                current: one,
                good: one,
                newest_ran: Some(Version(0, 1, 0)),
                ..State::default()
            };
            Store::make(machine, &lock, state).unwrap();
        })
        .ended();
    world
}

fn prepare(machine: &Machine, to: SetNumber, flaw: Flaw) -> Done {
    let set = machine.places.set(to);
    machine.files.make_folder(&set, Access::SECRET)?;
    let access = if flaw == Flaw::Open {
        Access::OPEN
    } else {
        Access::SECRET
    };
    for (name, text) in [("compose.yaml", COMPOSE.to_string()), (".env", env(2))] {
        if flaw == Flaw::Unflushed {
            machine
                .files
                .append(&set.join(name), text.as_bytes(), access)?;
        } else {
            machine.write_new(&set.join(name), text.as_bytes(), access)?;
        }
    }
    machine.files.flush(&set)?;
    machine.files.flush(&machine.places.sets())
}

/// Removes the sets that neither the state nor the journal names.
fn clear(machine: &Machine, state: &State) -> Done {
    let change = state.change.as_ref();
    let named = [
        state.current,
        state.good,
        state.before,
        change.and_then(|c| c.from),
        change.map(|c| c.to),
    ];
    let named: Vec<String> = named
        .into_iter()
        .flatten()
        .map(|set| set.to_string())
        .collect();
    for set in machine
        .files
        .list(&machine.places.sets())?
        .iter()
        .filter(|set| !named.contains(set))
    {
        machine.files.remove_all(&machine.places.sets().join(set))?;
    }
    Ok(())
}

fn start(machine: &Machine, set: SetNumber) -> Done {
    machine.put_link(&machine.places.link_to(set), &machine.places.current())?;
    machine.docker.up(
        &project(&machine.places),
        &Up {
            wait: Some(Duration::from_secs(60)),
            ..Up::default()
        },
    )
}

fn step(store: &mut Store, step: Step) -> Done {
    store.write(|s| {
        if let Some(change) = &mut s.change {
            change.step = step;
        }
    })
}

/// From `begun` to `stays`. Ctrl-C breaks off nothing here, and is looked at
/// where it can be followed: then the change goes back.
fn go_on(machine: &Machine, store: &mut Store, to: SetNumber, flaw: Flaw) -> Done {
    let asked = || {
        if machine.stop.is_asked() {
            Err(Fault::stopped())
        } else {
            Ok(())
        }
    };
    if flaw == Flaw::TooSoon {
        machine.put_link(&machine.places.link_to(to), &machine.places.current())?;
    }
    store.write(|s| {
        let from = s.current;
        let began = machine.clock.now();
        s.change = Some(Change {
            what: What::Update,
            from,
            to,
            step: Step::Begun,
            began,
            databases: None,
            https: false,
            tries: None,
        });
    })?;
    asked()?;
    step(store, Step::Placed)?;
    machine.put_link(&machine.places.link_to(to), &machine.places.current())?;
    asked()?;
    step(store, Step::Started)?;
    start(machine, to)?;
    asked()?;
    store.write(|s| {
        (s.before, s.good, s.current) = (s.good, Some(to), Some(to));
        s.newest_ran = Some(Version(0, 2, 0));
        s.change.as_mut().expect("the change under way").step = Step::Stays;
    })
}

/// Ends an open change: forward once it stays, or else back. True if the new
/// set is the one that runs.
fn settle(machine: &Machine, store: &mut Store) -> Done<bool> {
    let Some(change) = store.state().change.clone() else {
        return Ok(false);
    };
    let stays = change.step == Step::Stays;
    if !stays {
        let now = machine.clock.now();
        store.write(|s| {
            s.change.as_mut().expect("it is open").tries = Some(Tries::after(change.tries, now))
        })?;
        start(machine, change.from.expect("a set from before"))?;
    }
    store.write(|s| s.change = None)?;
    Ok(stays)
}

fn change(machine: &Machine, flaw: Flaw) -> Exit {
    let talk = Talk::new(machine);
    let trouble = |fault: Fault| talk.trouble(&Trouble::as_before(fault.what));
    let lock = match locks::take_now(machine, "an update") {
        Ok(lock) => lock,
        Err(fault) => return trouble(fault),
    };
    let mut store = match Store::open(machine, &lock) {
        Ok(store) => store,
        Err(fault) => return trouble(fault),
    };
    let to = SetNumber(2);
    if let Err(fault) = prepare(machine, to, flaw).and_then(|()| machine.stop.check()) {
        let _hold = machine.stop.hold();
        if flaw != Flaw::Leftovers {
            let _ = clear(machine, store.state());
        }
        return trouble(fault);
    }
    if flaw == Flaw::Talkative {
        log::note(machine, &env(2));
    }
    let _hold = if flaw == Flaw::Impatient {
        None
    } else {
        Some(machine.stop.hold())
    };
    if let Err(fault) = go_on(machine, &mut store, to, flaw) {
        log::note(machine, &fault.what);
        if flaw == Flaw::Impatient {
            return trouble(fault);
        }
        // Whether the last write got there is read again, not guessed.
        let settled = Store::open(machine, &lock).and_then(|mut store| {
            let stays = settle(machine, &mut store)?;
            let _ = clear(machine, store.state());
            Ok(stays)
        });
        return match settled {
            Ok(true) => Exit::Done,
            Ok(false) => trouble(fault),
            Err(_) => Exit::HalfDone,
        };
    }
    // From here on it is done. What isn't cleared up, the next run clears.
    let _ = settle(machine, &mut store).and_then(|_| clear(machine, store.state()));
    Exit::Done
}

fn tick(machine: &Machine, flaw: Flaw) -> Exit {
    let run = || -> Done {
        let Some(lock) = locks::try_take(machine, locks::Which::Changes, "the run each minute")?
        else {
            return Ok(());
        };
        let _hold = machine.stop.hold();
        let mut store = Store::open(machine, &lock)?;
        let tries = store
            .state()
            .change
            .as_ref()
            .and_then(|change| change.tries);
        if tries.is_some_and(|tries| !tries.is_time_again(machine.clock.now())) {
            return Ok(());
        }
        settle(machine, &mut store)?;
        if flaw != Flaw::Leftovers {
            clear(machine, store.state())?;
        }
        Ok(())
    };
    match run() {
        Ok(()) => Exit::Done,
        Err(fault) => {
            log::note(machine, &fault.what);
            Exit::HalfDone
        }
    }
}

fn leftovers(w: &World) -> Vec<String> {
    let places = Places::default();
    let state = known(w);
    let named = [state.good, state.before].map(|set| set.map(|set| places.set(set)));
    let sets = w
        .disk
        .below(&places.sets())
        .into_iter()
        .filter(|path| path.parent() == Some(&places.sets()));
    let sets = sets.filter(|path| !named.contains(&Some(path.clone())));
    let halves = w
        .disk
        .below(&places.home)
        .into_iter()
        .filter(|path| path.extension().is_some_and(|end| end == "new"));
    sets.chain(halves)
        .map(|path| path.display().to_string())
        .collect()
}

/// The state as the next command would read it, without a step.
fn known(w: &World) -> State {
    let places = Places::default()
        .states()
        .map(|path| w.disk.get(&path).unwrap_or_default());
    state::newest_of(&places).expect("one place is whole")
}

fn walk(flaw: Flaw, ill: bool) -> Walk<'static> {
    let name: &'static str =
        Box::leak(format!("small change, flaw {}, ill {ill}", flaw as u8).into_boxed_str());
    Walk {
        name,
        world: Box::leak(Box::new(move || {
            server(move |c| !(ill && c.part.image == "moose:2"))
        })),
        command: Box::leak(Box::new(move |machine: &Machine| change(machine, flaw))),
        tick: Box::leak(Box::new(move |machine: &Machine| tick(machine, flaw))),
        open: &|w| known(w).change.is_some(),
        left: &leftovers,
        holds: Box::leak(Box::new(move |w: &World, case: &Case| holds(w, case, ill))),
    }
}

fn holds(w: &World, case: &Case, ill: bool) -> Result<(), String> {
    let places = Places::default();
    let state = known(w);
    let set = state.current.ok_or("no set is current")?;
    let new = set == SetNumber(2);
    if new && ill {
        return Err("the set that doesn't get well stayed".into());
    }
    if w.disk.real(&places.current()) != places.set(set) {
        return Err(format!(
            "current shows {}, and the state says {set}",
            w.disk.real(&places.current()).display()
        ));
    }
    if state.good != Some(set) || state.newest_ran != Some(Version(0, if new { 2 } else { 1 }, 0)) {
        return Err(format!("the state doesn't fit together: {state:?}"));
    }
    if !w.docker.all_well() {
        return Err("the server doesn't run".into());
    }
    let image = format!("moose:{set}");
    match w.docker.of_service("moosed") {
        Some(container) if container.part.image == image => {}
        _ => {
            return Err(format!(
                "set {set} is current, and its server isn't the one that runs"
            ));
        }
    }
    for name in ["compose.yaml", ".env"] {
        let whole = if name == ".env" {
            env(set.0)
        } else {
            COMPOSE.to_string()
        };
        if w.disk.text(&places.current().join(name)) != Some(whole) {
            return Err(format!("{name} of set {set} isn't whole"));
        }
    }
    match case.exit {
        Some(Exit::Done) if !new => Err("it said done, and the old set runs".into()),
        Some(Exit::NotDone) if new => Err("it said not done, and the new set runs".into()),
        None if case.broken.is_none() => Err("it died by itself".into()),
        _ => Ok(()),
    }
}

#[test]
fn a_small_change_holds_wherever_it_breaks() {
    let walked = walk(Flaw::None, false).walk().all_held();
    assert!(walked.steps > 30, "{walked:?}");
    // A version that never gets well goes back from everywhere.
    walk(Flaw::None, true).walk().all_held();
}

#[test]
fn going_back_bears_being_broken_too() {
    walk(Flaw::None, false)
        .walk_twice(Way::StopAfter, Way::StopAfter)
        .all_held();
    walk(Flaw::None, false)
        .walk_twice(Way::Fail, Way::CutPower)
        .all_held();
}

/// A walk that finds nothing says something only if it finds these.
#[test]
fn a_walk_finds_each_flaw() {
    for (flaw, way, what) in [
        (Flaw::Unflushed, Way::CutPower, "isn't whole"),
        (Flaw::TooSoon, Way::StopAfter, "current shows"),
        (Flaw::Leftovers, Way::StopAfter, "still left over"),
        (Flaw::Impatient, Way::CtrlC, "said not done"),
        (Flaw::Open, Way::StopAfter, "others may read"),
        (Flaw::Talkative, Way::StopAfter, "the log holds a secret"),
    ] {
        let walked = walk(flaw, false).walk_in(&[way]);
        assert!(
            walked.wrong.iter().any(|wrong| wrong.contains(what)),
            "{what}: {:?}",
            walked.wrong.first()
        );
        assert!(walked.wrong.iter().all(|wrong| !wrong.contains(SECRET)));
    }
}
