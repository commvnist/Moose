//! Each step that changes something, broken in every way: the program that
//! hands over, the one that takes over and gets the files and the image, a
//! look at the page, and `auto-update`.

use super::{
    made_up::{MadeUpRelease, image_says},
    *,
};
use crate::{
    log,
    machine::made_up::{End, MadeUp, World},
    output::Exit,
    places::Places,
    state::{Store, Wanted, locks, newest_of},
    walk::{Case, Walk, Walked},
};

const OLD: Version = Version(1, 0, 0);
const NEW: Version = Version(1, 1, 0);

fn known(w: &World) -> State {
    let places = Places::default()
        .states()
        .map(|path| w.disk.get(&path).unwrap_or_default());
    newest_of(&places).expect("one place is whole")
}

/// A server of 1.0.0 that is its program too, and 1.1.0 on the page.
fn server() -> MadeUp {
    let world = MadeUp::new();
    let places = Places::default();
    world.with(|w| {
        MadeUpRelease::new(NEW).publish_newest(w);
        image_says(w, NEW);
        w.docker.add_image("id-1.0.0", &image_name(OLD));
        w.disk.set(&places.program(), b"moose-host 1.0.0");
        w.disk.set(&places.age(), b"age of 1.0.0");
        w.disk.set(&places.age_keygen(), b"age-keygen of 1.0.0");
    });
    world
        .run(|machine| {
            let lock = locks::take_now(machine, "an install").unwrap();
            let state = State {
                wanted: Wanted::Running,
                newest_ran: Some(OLD),
                ..State::default()
            };
            Store::make(machine, &lock, state).unwrap();
        })
        .ended();
    world
}

fn of(machine: &Machine, own: Version) -> Releases<'_> {
    Releases {
        own,
        ..Releases::new(machine, Source::Ours)
    }
}

/// What the run each minute does of this.
fn tick(machine: &Machine) -> Exit {
    let run = || -> Done {
        let lock = locks::take_now(machine, "the run each minute")?;
        clear(machine, &lock)?;
        let store = Store::open(machine, &lock)?;
        // What a set is of. Here it is what last ran.
        of(machine, OLD).drop_images(&[store.state().newest_ran.unwrap_or(OLD)])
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
    let halves = w.disk.below(&places.home).into_iter().filter(|path| {
        path.starts_with(places.next()) || path.extension().is_some_and(|end| end == "new")
    });
    let images = w.docker.images.values().flat_map(|image| &image.names);
    let ran = known(w).newest_ran.map(image_name);
    halves
        .map(|path| path.display().to_string())
        .chain(images.filter(|name| Some(*name) != ran.as_ref()).cloned())
        .collect()
}

/// Every program there is whole, and of one version or the other.
fn programs_are_whole(w: &World) -> Result<Version, String> {
    let places = Places::default();
    for (path, name) in [(places.age(), "age"), (places.age_keygen(), "age-keygen")] {
        let text = w.disk.text(&path).unwrap_or_default();
        if ![OLD, NEW].iter().any(|v| text == format!("{name} of {v}")) {
            return Err(format!("{name} isn't whole: {text:?}"));
        }
    }
    let text = w.disk.text(&places.program()).unwrap_or_default();
    [OLD, NEW]
        .into_iter()
        .find(|version| text == format!("moose-host {version}"))
        .ok_or_else(|| format!("moose-host isn't whole: {text:?}"))
}

fn walk(
    name: &str,
    world: &dyn Fn() -> MadeUp,
    command: &dyn Fn(&Machine) -> Exit,
    holds: &dyn Fn(&World, &Case) -> Result<(), String>,
) -> Walked {
    Walk {
        name,
        world,
        command,
        tick: &tick,
        open: &|w| known(w).change.is_some(),
        left: &leftovers,
        holds,
    }
    .walk()
    .all_held()
}

/// The program of 1.0.0 up to where the next one goes on.
fn hands_over(machine: &Machine) -> Exit {
    let run = || -> Done {
        let lock = locks::take_now(machine, "an update")?;
        let releases = of(machine, OLD);
        let state = Store::open(machine, &lock)?.state().clone();
        let release = releases.newest(Some(&state), false)?;
        releases
            .hand_over(&release, &["update".into()], lock)
            .map(drop)
    };
    match run() {
        Ok(()) => Exit::Done,
        Err(_) => Exit::NotDone,
    }
}

#[test]
fn handing_over_to_the_next_program_holds_wherever_it_breaks() {
    let walked = walk("hand over", &server, &hands_over, &|w, case| {
        // Until the next one has taken over, this one is in its place.
        if programs_are_whole(w)? != OLD {
            return Err("the program is the new one already".into());
        }
        match case.exit {
            Some(Exit::Done) => Err("it went on itself, as the old one".into()),
            Some(_) if case.broken.is_none() => Err("it failed by itself".into()),
            _ => Ok(()),
        }
    });
    assert!(walked.steps > 15, "{walked:?}");
}

/// The program of 1.1.0, from there on to where the change would begin.
fn takes_over(machine: &Machine) -> Exit {
    let run = || -> Done {
        let releases = of(machine, NEW);
        let Some((lock, release)) = releases.taken_over()? else {
            return Err(Fault::failed("Nobody handed it anything"));
        };
        releases.renew_age(&release)?;
        releases.image(&release)?;
        releases.bytes(&release, "compose.yaml")?;
        Store::open(machine, &lock)?.write(|s| updated(s, release.version()))
    };
    match run() {
        Ok(()) => Exit::Done,
        Err(fault) => {
            log::note(machine, &fault.what);
            Exit::NotDone
        }
    }
}

#[test]
fn taking_over_holds_wherever_it_breaks() {
    let handed = || {
        let world = server();
        let end = world.run(hands_over);
        assert!(matches!(end, End::Became { .. }), "{end:?}");
        world
    };
    let walked = walk("take over", &handed, &takes_over, &|w, case| {
        let program = programs_are_whole(w)?;
        let ran = known(w).newest_ran;
        let image = w.docker.images.get("id-1.1.0");
        if ran == Some(NEW) {
            if program != NEW {
                return Err("1.1.0 runs, and its keeper is of 1.0.0".into());
            }
            if !image.is_some_and(|image| image.whole && image.kept) {
                return Err("1.1.0 runs, and its image isn't whole on the disk".into());
            }
            if w.disk.text(&Places::default().age()).as_deref() != Some("age of 1.1.0") {
                return Err("1.1.0 runs, and its age is the old one".into());
            }
        }
        match case.exit {
            Some(Exit::Done) if ran != Some(NEW) => Err("it said done".into()),
            exit if case.broken.is_none() && exit != Some(Exit::Done) => {
                Err("it failed by itself".into())
            }
            _ => Ok(()),
        }
    });
    assert!(walked.steps > 30, "{walked:?}");
}

#[test]
fn a_look_at_the_page_is_written_whole_or_not_at_all() {
    let look = |machine: &Machine| {
        let run = || -> Done {
            let lock = locks::take_now(machine, "a look")?;
            let mut store = Store::open(machine, &lock)?;
            of(machine, OLD).look(&mut store).map(drop)
        };
        match run() {
            Ok(()) => Exit::Done,
            Err(_) => Exit::NotDone,
        }
    };
    walk("look", &server, &look, &|w, case| {
        programs_are_whole(w)?;
        let state = known(w);
        let seen = state.seen.iter().any(|seen| seen.version == NEW);
        if seen != (state.look.newest == Some(NEW)) {
            return Err(format!("half of it is noted: {state:?}"));
        }
        if state.newest_ran != Some(OLD) {
            return Err("it forgot what ran".into());
        }
        if case.broken.is_none() && !seen {
            return Err("it saw nothing".into());
        }
        Ok(())
    });
}

#[test]
fn turning_updates_on_holds_wherever_it_breaks() {
    let on = |machine: &Machine| auto_update(machine, true);
    walk("auto-update", &server, &on, &|w, case| {
        let is_on = known(w).auto_update;
        match case.exit {
            Some(Exit::Done) if is_on != Some(true) => Err("it said done and it isn't".into()),
            _ if known(w).newest_ran != Some(OLD) => Err("it forgot what ran".into()),
            _ => Ok(()),
        }
    });
}
