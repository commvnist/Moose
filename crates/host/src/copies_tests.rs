//! Copying to a made-up machine, and setting that up, broken at every step.

use super::*;
use crate::{
    backup::tests::{all_whole, known, leftovers, names_in, opener, server_with_two, tick},
    machine::made_up::{MadeUp, World},
    places::Places,
    walk::{Case, Walk},
};

fn to(folder: &str) -> words::Copy {
    words::Copy::To {
        who: "me@nas".into(),
        folder: folder.into(),
        port: 22,
    }
}

/// Set up at `one`, and nothing copied since the last backup.
fn copied() -> MadeUp {
    let world = server_with_two();
    world.with(|w| w.terminal.types = [String::new()].into());
    let set_up = world.run(|machine| command(machine, &to("one"))).ended();
    assert_eq!(
        set_up,
        Exit::Done,
        "{:?}",
        world.with(|w| w.terminal.said.clone())
    );
    world.with(|w| w.there.files.clear());
    world
}

/// Each backup that is there is the one that is here, with its files.
fn there_is_whole(w: &World) -> Result<(), String> {
    for name in names_in(w) {
        let mut files = vec![];
        for file in w.disk.below(&Places::default().backup(&name)) {
            files.push(format!("{name}/{}", file.file_name().unwrap().display()));
        }
        let list = w
            .disk
            .text(&Places::default().backup(&name).join("files.list"));
        let list = list.unwrap_or_default();
        files.extend(
            list.lines()
                .filter_map(|line| Some(format!("files/{}", line.rsplit_once(' ')?.1))),
        );
        for file in files {
            let here = w.disk.get(&Places::default().backups().join(&file));
            if w.there.files.get(&file) != here.as_ref() {
                return Err(format!("{file} isn't there"));
            }
        }
    }
    Ok(())
}

fn walk(name: &str, world: &dyn Fn() -> MadeUp, run: &dyn Fn(&Machine) -> Exit, place: &str) {
    let first = world();
    let seal = opener(&first.machine()).seal;
    let (before, was) = first.with(|w| {
        let to = w.disk.text(&Places::default().copies().join(TO));
        (names_in(w), to)
    });
    let holds = |w: &World, case: &Case| {
        all_whole(w, &seal, before.last().map(String::as_str))?;
        if names_in(w) != before {
            return Err("the backups here changed".into());
        }
        // Each is the machine of before or the new one, whole.
        let now = w.disk.text(&Places::default().copies().join(TO));
        let new = now.as_ref().is_some_and(|text| text.contains(place));
        if now != was && !new {
            return Err(format!("it copies to {now:?}"));
        }
        if now.is_some() {
            for name in ["key", "key.pub", "known"] {
                if !w.disk.is_there(&Places::default().copies().join(name)) {
                    return Err(format!("{name} isn't there"));
                }
            }
        }
        if case.exit == Some(Exit::Done) {
            there_is_whole(w)?;
            let backup = known(w).backup;
            if !new || backup.copied_last != backup.last || backup.copy_failed.is_some() {
                return Err(format!("it said done: {backup:?}"));
            }
        }
        if w.there.files.keys().any(|file| file.contains(".part")) {
            return Err("half a backup was copied".into());
        }
        Ok(())
    };
    Walk {
        name,
        world: &|| first.another(),
        command: run,
        tick: &tick,
        open: &|_| false,
        left: &leftovers,
        holds: &holds,
    }
    .walk()
    .all_held();
}

#[test]
fn copying_holds_wherever_it_breaks() {
    walk("copies", &copied, &work, "folder one");
}

#[test]
fn another_machine_takes_over_only_once_a_copy_got_there() {
    let world = || {
        let world = copied();
        world.with(|w| w.terminal.types = [String::new()].into());
        world
    };
    let run = |machine: &Machine| command(machine, &to("two"));
    walk("copies, set up anew", &world, &run, "folder two");
}

#[test]
fn a_set_up_waits_for_its_line_and_keeps_its_key() {
    let world = server_with_two();
    let run = |what: &words::Copy| world.run(|machine| command(machine, what)).ended();
    assert_eq!(run(&words::Copy::Now), Exit::NotDone);
    // Nobody is there to press Enter.
    assert_eq!(run(&to("one")), Exit::Done);
    let key = || world.with(|w| w.disk.text(&Places::default().copies_new().join("key")));
    let first = key().unwrap();
    assert!(world.with(|w| {
        let said = w.terminal.said.join("\n");
        said.contains("restrict,command=") && said.contains("SHA256:") && w.leaks.is_empty()
    }));
    assert_eq!(run(&to("one")), Exit::Done);
    assert_eq!(key().unwrap(), first);
    assert_eq!(run(&to("two")), Exit::Done);
    assert_ne!(key().unwrap(), first);
    // It doesn't work yet, which only who sits there is told.
    world.with(|w| w.there.refuses = true);
    assert_eq!(run(&words::Copy::Now), Exit::NotDone);
    world.with(|w| {
        assert_eq!(known(w).backup.copy_failed, None);
        assert!(!w.disk.is_there(&Places::default().copies()));
        w.there.refuses = false;
    });
    assert_eq!(run(&words::Copy::Now), Exit::Done);
    world.with(|w| {
        there_is_whole(w).unwrap();
        assert!(!w.disk.is_there(&Places::default().copies_new()));
    });
    // From then on a failure is noted, and goes with the next that works.
    world.with(|w| w.there.away = true);
    assert_eq!(world.run(work).ended(), Exit::NotDone);
    world.with(|w| {
        assert!(known(w).backup.copy_failed.is_some());
        w.there.away = false;
    });
    assert_eq!(world.run(work).ended(), Exit::Done);
    world.with(|w| assert!(known(w).backup.copy_failed.is_none()));
    assert_eq!(run(&words::Copy::Show), Exit::Done);
    assert_eq!(run(&words::Copy::Off), Exit::Done);
    world.with(|w| {
        assert!(!w.disk.is_there(&Places::default().copies()));
        assert!(known(w).backup.copied.is_none() && !w.there.files.is_empty());
    });
    assert_eq!(world.run(work).ended(), Exit::Done);
}

#[test]
fn a_copy_is_due_after_each_backup_and_no_more_often_than_wanted() {
    let none = BTreeMap::new();
    let mut state = State::default();
    let now = Moment(1_000_000);
    assert!(!is_due(&state, &none, now));
    state.backup.last = Some("b".into());
    assert!(is_due(&state, &none, now));
    state.backup.copied_last = Some("a".into());
    state.backup.copy_tried = Some(now);
    assert!(!is_due(&state, &none, now.plus(Duration::from_secs(3_599))));
    assert!(is_due(&state, &none, now.plus(Duration::from_secs(3_600))));
    let day = crate::machine::settings_in("MOOSE_COPY_EVERY=24");
    assert!(!is_due(&state, &day, now.plus(Duration::from_secs(3_600))));
    state.backup.copied_last = Some("b".into());
    assert!(!is_due(
        &state,
        &none,
        now.plus(Duration::from_secs(99_999))
    ));
}

#[test]
fn only_a_machine_and_a_folder_go_into_commands() {
    let place = Place::of("me@nas.lan", "/srv/moose/", 2222).unwrap();
    assert_eq!(place.folder, "/srv/moose");
    assert_eq!(Place::parse(&place.text()), Some(place));
    for (who, folder) in [
        ("nas", "a"),
        ("me@nas@x", "a"),
        ("-o@nas", "a"),
        ("me@-nas", "a"),
        ("me@nas", ""),
        ("me@nas", "/"),
        ("me@nas", ".ssh"),
        ("me@nas", "a/../b"),
        ("me@nas", "a/-b"),
        ("me@nas", "a b"),
        ("me@nas", "a'b"),
        ("me@nas", "a$(b)"),
        ("me@nas", "a//b"),
    ] {
        assert_eq!(Place::of(who, folder, 22), None, "{who}:{folder}");
    }
    assert!(Place::parse("who me@nas\nport 22\nfolder a;b\n").is_none());
}
