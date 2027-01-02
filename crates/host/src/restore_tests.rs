//! Going back to a backup or a version, and going on elsewhere, broken at every
//! step in every way: the old server is there as it was until the other one is
//! well, and never are two open, or none that can be opened again.

use super::*;
use crate::{
    backup::{DATABASE, tests::names_in},
    export,
    machine::made_up::opened,
    restore, rollback,
    words::{self, Which},
};
use std::{collections::BTreeMap, path::PathBuf};

/// What was there when the backup was made, and since. `aa11` is in both;
/// members deleted `bb22` since; `cc33` was lost; `ee55` came after.
pub const THEN: &str = "what ben wrote first, with aa11 bb22 cc33";
pub const NOW: &str = "what ann wrote since, with aa11 ee55";
/// A database is readied once it is loaded, and again with the server stopped.
const READY: &str = " ready ready";
/// One that nothing was deleted from since, once.
pub const READY_ONCE: &str = " ready";

pub fn key_file() -> PathBuf {
    "/root/key".into()
}

fn volume(name: &str) -> PathBuf {
    volume_folder(VOLUME).join(name)
}

pub fn in_volume(w: &World) -> Vec<String> {
    w.disk.list(&volume_folder(VOLUME)).unwrap()
}

/// As `moosed after-restore` answers, among lines of its log.
pub fn after_restore(
    args: &[&str],
    _: &[u8],
    databases: &mut BTreeMap<String, Vec<u8>>,
) -> Option<crate::fault::Done<String>> {
    let (beside, made) = match args {
        // Nobody named another address.
        ["where-to"] => return Some(Ok("a line of its log\n".into())),
        ["after-restore", beside, made] | ["after-restore", beside, made, "renamed"] => {
            (beside, made)
        }
        _ => return None,
    };
    assert!(made.parse::<i64>().is_ok());
    databases.get_mut(*beside)?.extend_from_slice(b" ready");
    Some(Ok(
        "a line of its log\nmessages 3\naccounts 1\nchanges 2\ndevices 0\nfile bb22\n".into(),
    ))
}

fn holds_text(w: &mut World, version: Version, text: &str) {
    let data = format!("{version}|{text}");
    w.docker
        .databases
        .insert(DATABASE.into(), data.into_bytes());
}

/// The key of the marks in the database of NOW: another than that of the
/// backup, as after an import.
pub const KEY_NOW: &str = "fedcba9876543210-marks-key";

fn env_now() -> String {
    env().replace(MARKS_KEY, KEY_NOW)
}

/// A server with a backup of THEN, that went on to NOW.
pub static WITH_BACKUP: LazyLock<MadeUp> = LazyLock::new(|| {
    let world = server(|w| {
        w.secrets.extend([THEN, NOW, KEY_NOW].map(String::from));
        w.docker.works.push(Arc::new(after_restore));
        w.disk.set_with(&key_file(), KEY.as_bytes(), Access::SECRET);
        for name in ["bb22", "cc33"] {
            w.disk
                .set(&volume(name), format!("sealed {name}").as_bytes());
        }
        holds_text(w, OLD, THEN);
    });
    assert_eq!(world.run(backup::command).ended(), Exit::Done);
    world.with(|w| {
        for name in ["bb22", "cc33"] {
            w.disk.remove(&volume(name), false).unwrap();
        }
        w.disk.set(&volume("ee55"), b"sealed ee55");
        holds_text(w, OLD, NOW);
        w.pass(Duration::from_secs(3_600));
    });
    set_marks_key(&world, Some(KEY_NOW));
    world
});

pub fn with_backup(make: impl FnOnce(&mut World)) -> MadeUp {
    let world = WITH_BACKUP.another();
    world.with(|w| {
        w.terminal.types.push_back("yes".into());
        make(w);
    });
    world
}

pub fn from_file() -> Option<words::Source> {
    Some(words::Source::File(key_file()))
}

pub fn restore_it(machine: &Machine) -> Exit {
    restore::command(machine, &[], &Which::Latest, from_file().as_ref(), &[])
}

fn left(w: &World) -> Vec<String> {
    let mut left = leftovers(w);
    // A database that never gets well again can't be cleared up.
    let damaged = w.docker.damaged.contains(&w.docker.in_use);
    if known(w).restoring.is_some() && !damaged {
        left.push("what a restore left".into());
    }
    left
}

fn walk(
    what: &str,
    server: &dyn Fn() -> MadeUp,
    command: &dyn Fn(&Machine) -> Exit,
    holds: &dyn Fn(&World, &Case) -> Result<(), String>,
    go: &dyn Fn(&Walk) -> Walked,
) -> Walked {
    let walk = Walk {
        name: what,
        world: server,
        command,
        tick: &tick::tick,
        open: &|w| known(w).change.is_some(),
        left: &left,
        holds,
    };
    go(&walk).all_held()
}

/// The server as it was, or the backup's, and nothing in between.
fn restore_holds(w: &World, case: &Case, ill: bool) -> Result<(), String> {
    let back = w.docker.databases[DATABASE].starts_with(format!("{OLD}|{THEN}").as_bytes());
    let (text, files) = if back {
        (format!("{THEN}{READY}"), ["aa11", "cc33"])
    } else {
        (NOW.to_string(), ["aa11", "ee55"])
    };
    whole_with(w, &text)?;
    if in_volume(w) != files {
        return Err(format!("members' files are {:?}", in_volume(w)));
    }
    for name in files {
        if w.disk.get(&volume(name)) != Some(format!("sealed {name}").into_bytes()) {
            return Err(format!("{name} isn't whole"));
        }
    }
    if owner(w) != if back { env() } else { env_now() } {
        return Err(".env changed, or has the key of the other database".into());
    }
    if back && (ill || names_in(w).len() < 2) || names_in(w).is_empty() {
        return Err("there is no way back, or it never gets well".into());
    }
    if w.disk.look(&Places::default().import()).is_some() {
        return Err("what was unpacked is still there".into());
    }
    says(case, back)
}

#[test]
fn a_restore_holds_wherever_it_breaks() {
    let walked = walk(
        "restore",
        &|| with_backup(|_| ()),
        &restore_it,
        &|w, case| restore_holds(w, case, false),
        &|walk| walk.walk(),
    );
    assert!(walked.steps > 150, "{walked:?}");
}

#[test]
fn a_restored_server_that_never_gets_well_goes_back() {
    let world = with_backup(|_| ());
    world.with(|w| {
        w.web = Arc::new(|w, url| {
            let back = w.docker.databases.get(DATABASE);
            let back = back.is_some_and(|data| data.ends_with(READY.as_bytes()));
            web(w, url).filter(|_| !back)
        });
    });
    walk(
        "restore, ill",
        &|| world.another(),
        &restore_it,
        &|w, case| restore_holds(w, case, true),
        &|walk| walk.walk_in(&[Way::StopAfter, Way::Fail]),
    );
}

#[test]
fn a_restore_bears_being_broken_twice() {
    walk(
        "restore, broken twice",
        &|| with_backup(|_| ()),
        &restore_it,
        &|w, case| restore_holds(w, case, false),
        &|walk| walk.walk_twice(Way::StopAfter, Way::CutPower),
    );
}

fn refused(world: &MadeUp, command: &dyn Fn(&Machine) -> Exit, said: &str) {
    assert_eq!(
        world.run(|machine| command(machine)).ended(),
        Exit::NotDone,
        "{said}: {:?}",
        world.with(|w| w.terminal.said.clone())
    );
    world.with(|w| {
        assert!(
            w.terminal.said.iter().any(|line| line.contains(said)),
            "{said}: {:?}",
            w.terminal.said
        );
        let case = Case {
            broken: None,
            exit: Some(Exit::NotDone),
        };
        restore_holds(w, &case, true).unwrap();
        assert_eq!(left(w), [""; 0], "{said}");
    });
}

#[test]
fn what_is_no_whole_backup_of_this_server_is_never_restored() {
    let broken = |file: &str, by: fn(&mut Vec<u8>)| {
        with_backup(|w| {
            let path = Places::default().backup(&names_in(w)[0]).join(file);
            let mut data = w.disk.get(&path).unwrap();
            by(&mut data);
            w.disk.set(&path, &data);
        })
    };
    let flip = |data: &mut Vec<u8>| {
        let at = data.len() / 2;
        data[at] ^= 1;
    };
    let half = |data: &mut Vec<u8>| data.truncate(data.len() / 2);
    for file in ["database.age", "settings.age", "files.list"] {
        refused(&broken(file, flip), &restore_it, "isn't a whole backup");
        refused(&broken(file, half), &restore_it, "isn't a whole backup");
    }
    refused(
        &broken("manifest", flip),
        &restore_it,
        "isn't a whole backup",
    );
    let other = with_backup(|w| {
        let other = KEY.replace("OWNER", "OTHER");
        w.disk
            .set_with(&key_file(), other.as_bytes(), Access::SECRET);
    });
    refused(&other, &restore_it, "isn't the key of this backup");
    // Three times at the terminal.
    let typed = with_backup(|w| w.terminal.types = ["a", "b", "c"].map(String::from).into());
    let ask = |machine: &Machine| restore::command(machine, &[], &Which::Latest, None, &[]);
    refused(&typed, &ask, "That wasn't the key");
    let no = with_backup(|w| w.terminal.types = ["no".to_string()].into());
    refused(&no, &restore_it, "Not done");
    let elsewhere = with_backup(|w| {
        // A set's .env has more lines than its owner's.
        let places = Places::default();
        let set = places.set(known(w).current.unwrap()).join(".env");
        for path in [places.env(), set] {
            let text = w.disk.text(&path).unwrap();
            let text = text.replace("chat.example.org", "other.example.org");
            w.disk.set_with(&path, text.as_bytes(), Access::SECRET);
        }
    });
    assert_eq!(elsewhere.run(restore_it).ended(), Exit::NotDone);
    elsewhere.with(|w| {
        assert!(
            w.terminal
                .said
                .iter()
                .any(|line| line.contains("is of the server chat.example.org"))
        );
    });
}

#[test]
fn a_restore_can_be_taken_back_and_an_empty_server_takes_one() {
    let world = with_backup(|w| w.terminal.types.push_back("yes".into()));
    assert_eq!(world.run(restore_it).ended(), Exit::Done);
    let last = world.with(|w| known(w).backup.last.unwrap());
    world.with(|w| w.pass(Duration::from_secs(600)));
    let back = |machine: &Machine| {
        restore::command(
            machine,
            &[],
            &Which::Named(last.clone()),
            from_file().as_ref(),
            &[],
        )
    };
    assert_eq!(world.run(|machine| back(machine)).ended(), Exit::Done);
    world.with(|w| {
        whole_with(w, &format!("{NOW}{READY}")).unwrap();
        assert_eq!(owner(w), env_now());
        assert_eq!(in_volume(w), ["aa11", "ee55"]);
    });

    let empty = with_backup(|w| {
        w.docker.databases.insert(DATABASE.into(), Vec::new());
    });
    assert_eq!(empty.run(restore_it).ended(), Exit::Done);
    empty.with(|w| {
        whole_with(w, &format!("{THEN}{READY}")).unwrap();
        assert_eq!(names_in(w).len(), 1);
    });
}

// ---- rollback ----

/// The newest server starts on what a newer one made of the database, as a
/// version that `back-to` allows does.
fn bears_newer(container: &Container, databases: &mut BTreeMap<String, Vec<u8>>) {
    if let Some(version) = container.part.image.strip_prefix("moose-release:")
        && let Some(data) = databases.get_mut(DATABASE)
    {
        let text = String::from_utf8_lossy(data).into_owned();
        let (_, rest) = text.split_once('|').unwrap();
        *data = format!("{version}|{rest}").into_bytes();
    }
}

/// A server that was updated from 1.0.0 to 1.1.0, and then written to.
fn updated(back_to: Option<&str>) -> MadeUp {
    let world = server(|w| {
        w.secrets.insert(NOW.into());
        w.docker.works.push(Arc::new(after_restore));
        if let Some(line) = back_to {
            release(NEW).saying(line).publish_newest(w);
        }
    });
    assert_eq!(world.run(update_it).ended(), Exit::Done);
    world.with(|w| {
        holds_text(w, NEW, NOW);
        w.disk.set(&volume("ee55"), b"sealed ee55");
        w.pass(Duration::from_secs(3_600));
        w.disk.keep_all();
    });
    world
}

fn rollback_holds(w: &World, case: &Case, text: &str) -> Result<(), String> {
    let old = !w.docker.of_service(run::SERVER).is_some_and(is_new);
    let state = whole_with(w, if old { text } else { NOW })?;
    if owner(w) != env() || state.newest_ran != Some(NEW) {
        return Err(format!("the state doesn't fit: {state:?}"));
    }
    if state.held.is_some_and(|held| held.from == NEW) != old {
        return Err("a night may undo it, or it is held for nothing".into());
    }
    if old && state.before.is_none() {
        return Err("the version it came from is gone".into());
    }
    says(case, old)
}

#[test]
fn a_rollback_holds_wherever_it_breaks_and_no_night_undoes_it() {
    let world = updated(Some("back-to 1.0.0"));
    world.with(|w| w.docker.starts = Arc::new(bears_newer));
    let back = |machine: &Machine| rollback::command(machine, None);
    walk(
        "rollback",
        &|| world.another(),
        &back,
        &|w, case| rollback_holds(w, case, NOW),
        &|walk| walk.walk(),
    );
    let world = world.another();
    assert_eq!(world.run(back).ended(), Exit::Done);
    world.with(|w| w.pass(Duration::from_secs(86_400)));
    world.run(night).ended();
    world.with(|w| {
        let case = Case {
            broken: None,
            exit: Some(Exit::Done),
        };
        rollback_holds(w, &case, NOW).unwrap();
    });
}

#[test]
fn a_rollback_to_what_cannot_read_the_database_goes_with_its_backup_alone() {
    let world = updated(Some("back-to 1.1.0"));
    let refused = world.another();
    assert_eq!(
        refused
            .run(|machine| rollback::command(machine, None))
            .ended(),
        Exit::NotDone
    );
    refused.with(|w| {
        whole_with(w, NOW).unwrap();
        assert!(
            w.terminal
                .said
                .iter()
                .any(|line| line.contains("rollback --with-data"))
        );
    });
    walk(
        "rollback --with-data",
        &|| {
            let world = world.another();
            world.with(|w| w.terminal.types = [KEY, "yes"].map(String::from).into());
            world
        },
        &|machine| rollback::command(machine, Some(&Which::Latest)),
        &|w, case| rollback_holds(w, case, &format!("{MESSAGES}{READY}")),
        &|walk| walk.walk(),
    );
}

// ---- export and import ----

fn target() -> PathBuf {
    "/root/moose.age".into()
}

fn opens(data: &[u8]) -> bool {
    opened(KEY, data).is_ok()
}

/// Either this server is open and nobody has a stream that opens, or it is
/// closed and can be opened again.
fn export_holds(w: &World, case: &Case, to_file: bool) -> Result<(), String> {
    let state = whole_with(w, NOW)?;
    let file = w.disk.get(&target());
    let data = if to_file {
        file.clone().unwrap_or_default()
    } else {
        w.terminal.out.clone()
    };
    let moved = state.wanted == Wanted::Moved;
    if !moved && (state.wanted != Wanted::Running || opens(&data)) {
        return Err("it is open, and so may be the other one".into());
    }
    if case.exit == Some(Exit::Done) && !(moved && opens(&data)) {
        return Err("it said done, and nothing came of it".into());
    }
    let half = w
        .disk
        .get(&target().with_file_name("moose.age.half-export"));
    if case.exit == Some(Exit::NotDone) && half.is_some() && !moved {
        return Err("half a file is left".into());
    }
    if in_volume(w) != ["aa11", "ee55"] {
        return Err(format!("members' files are {:?}", in_volume(w)));
    }
    Ok(())
}

fn export_it(machine: &Machine, to_file: bool) -> Exit {
    let to = if to_file {
        words::Source::File(target())
    } else {
        words::Source::Dash
    };
    export::command(machine, &to, words::Here::Ask)
}

#[test]
fn an_export_never_leaves_two_open_wherever_it_breaks() {
    for to_file in [false, true] {
        walk(
            "export",
            &|| with_backup(|_| ()),
            &|machine| export_it(machine, to_file),
            &|w, case| export_holds(w, case, to_file),
            &|walk| walk.walk(),
        );
    }
}

#[test]
fn a_closed_server_stays_so_until_its_owner_says_that_it_never_moved() {
    let world = with_backup(|w| w.terminal.types.push_back("yes".into()));
    assert_eq!(
        world.run(|machine| export_it(machine, false)).ended(),
        Exit::Done
    );
    for _ in 0..3 {
        world.with(|w| w.pass(Duration::from_secs(3_600)));
        world.run(tick::tick).ended();
    }
    let start = |though| move |machine: &Machine| change::start(machine, though);
    assert_eq!(world.run(start(false)).ended(), Exit::NotDone);
    assert_eq!(world.run(restore_it).ended(), Exit::NotDone);
    world.with(|w| assert_eq!(whole_with(w, NOW).unwrap().wanted, Wanted::Moved));
    assert_eq!(world.run(start(true)).ended(), Exit::Done);
    world.with(|w| assert_eq!(whole_with(w, NOW).unwrap().wanted, Wanted::Running));

    // A copy to try out closes nothing, and asks nothing.
    let world = with_backup(|w| w.terminal.types.clear());
    let copy = |machine: &Machine| {
        export::command(machine, &words::Source::Dash, words::Here::KeepRunning)
    };
    assert_eq!(world.run(copy).ended(), Exit::Done);
    world.with(|w| {
        assert_eq!(whole_with(w, NOW).unwrap().wanted, Wanted::Running);
        assert!(opens(&w.terminal.out));
    });

    // In a pipe over ssh nobody can be asked, so it has to be said.
    let piped =
        |here| move |machine: &Machine| export::command(machine, &words::Source::Dash, here);
    assert_eq!(world.run(piped(words::Here::Ask)).ended(), Exit::NotDone);
    world.with(|w| assert_eq!(whole_with(w, NOW).unwrap().wanted, Wanted::Running));
    assert_eq!(world.run(piped(words::Here::Close)).ended(), Exit::Done);
    world.with(|w| assert_eq!(whole_with(w, NOW).unwrap().wanted, Wanted::Moved));
}

/// The parts that run, by name.
fn running(w: &World) -> Vec<&str> {
    let parts = w.docker.containers.iter().map(|c| &c.part);
    let mut names: Vec<&str> = parts
        .filter(|part| part.running)
        .map(|part| part.service.as_str())
        .collect();
    names.sort_unstable();
    names
}

/// Its owner named another address: what says so stays, and nothing else, until
/// the server runs here again.
#[test]
fn closed_server_says_only_where() {
    let world = with_backup(|w| {
        w.terminal.types.push_back("yes".into());
        w.docker.works.insert(
            0,
            Arc::new(|args, _, _| {
                (args == ["where-to"]).then(|| Ok("a line of its log\nmoved c2lnbmVk\n".into()))
            }),
        );
    });
    let places = Places::default();
    assert_eq!(
        world.run(|machine| export_it(machine, false)).ended(),
        Exit::Done
    );
    let only_that = |w: &World| {
        assert_eq!(known(w).wanted, Wanted::Moved);
        assert_eq!(running(w), [run::WEB, run::CLOSED]);
        assert_eq!(w.disk.text(&places.where_to()).unwrap(), "c2lnbmVk");
    };
    world.with(|w| {
        only_that(w);
        let said = &w.terminal.said;
        assert!(said.iter().any(|line| line.contains("--new-address")));
    });
    // Each minute puts it right: one that ended, and one that isn't to run.
    world.with(|w| {
        for container in &mut w.docker.containers {
            container.part.running = container.part.service == run::CALLS;
        }
        w.pass(Duration::from_secs(3_600));
    });
    world.run(tick::tick).ended();
    world.with(|w| only_that(w));

    let start = |machine: &Machine| change::start(machine, true);
    world.with(|w| w.terminal.types.push_back("yes".into()));
    assert_eq!(world.run(start).ended(), Exit::Done);
    world.with(|w| {
        assert_eq!(whole_with(w, NOW).unwrap().wanted, Wanted::Running);
        assert!(!running(w).contains(&run::CLOSED));
    });
}

/// What the other server sent, and what is here before it.
const HERE: &str = "nothing much, with dd44";

pub static EXPORTED: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let world = with_backup(|_| ());
    world.run(|machine| export_it(machine, false)).ended();
    world.with(|w| w.terminal.out.clone())
});

fn other_machine(stream: &[u8]) -> MadeUp {
    server(|w| {
        w.secrets.extend([NOW, HERE, KEY_NOW].map(String::from));
        w.docker.works.push(Arc::new(after_restore));
        w.disk.set_with(&key_file(), KEY.as_bytes(), Access::SECRET);
        w.disk.remove(&volume("aa11"), false).unwrap();
        w.disk.set(&volume("dd44"), b"sealed dd44");
        holds_text(w, OLD, HERE);
        w.terminal.types.push_back("yes".into());
        w.terminal.stdin = stream.to_vec();
        w.disk.keep_all();
    })
}

fn import_it(machine: &Machine) -> Exit {
    export::import(
        machine,
        &[],
        &words::Source::Dash,
        from_file().as_ref(),
        None,
        &[],
    )
}

fn import_holds(w: &World, case: &Case) -> Result<(), String> {
    let new = !w.docker.databases[DATABASE].ends_with(HERE.as_bytes());
    let (text, files) = if new {
        (format!("{NOW}{READY}"), vec!["aa11", "ee55"])
    } else {
        (HERE.to_string(), vec!["dd44"])
    };
    whole_with(w, &text)?;
    if in_volume(w) != files || w.disk.look(&Places::default().import()).is_some() {
        return Err(format!("members' files are {:?}", in_volume(w)));
    }
    if owner(w) != if new { env_now() } else { env() } {
        return Err("the key isn't that of the database".into());
    }
    says(case, new)
}

#[test]
fn an_import_holds_wherever_it_breaks() {
    walk(
        "import",
        &|| other_machine(&EXPORTED),
        &import_it,
        &import_holds,
        &|walk| walk.walk(),
    );
}

#[test]
fn a_stream_that_is_cut_or_changed_or_for_another_key_is_no_import() {
    let no = |world: MadeUp, said: &str| {
        assert_eq!(world.run(import_it).ended(), Exit::NotDone, "{said}");
        world.with(|w| {
            let case = Case {
                broken: None,
                exit: Some(Exit::NotDone),
            };
            import_holds(w, &case).unwrap();
            assert_eq!(left(w), [""; 0]);
            for said in [said, "start --not-moved"] {
                assert!(
                    w.terminal.said.iter().any(|line| line.contains(said)),
                    "{said}: {:?}",
                    w.terminal.said
                );
            }
        });
    };
    let whole = &EXPORTED;
    for length in [0, 1, whole.len() / 2, whole.len() - 1] {
        no(other_machine(&whole[..length]), "isn't a whole export");
    }
    let world = other_machine(whole);
    world.with(|w| {
        let other = KEY.replace("OWNER", "OTHER");
        w.disk
            .set_with(&key_file(), other.as_bytes(), Access::SECRET);
    });
    no(world, "isn't the key");
}

// ---- A damaged database ----

/// A server whose database can't be read, with a backup of THEN. `starts`:
/// PostgreSQL does, and only reading all of it shows the damage.
fn damaged(starts: bool) -> MadeUp {
    with_backup(|w| {
        w.terminal.types.push_back("yes".into());
        let volume = w.docker.in_use.clone();
        if starts {
            w.docker.unreadable.insert(volume);
        } else {
            w.docker.damaged.insert(volume);
            for container in &mut w.docker.containers {
                if container.part.service == run::DATABASE {
                    container.part.health = Some(crate::machine::Health::Ill);
                }
            }
        }
        w.disk.keep_all();
    })
}

/// The backup runs in a volume of its own, or the server is as damaged as
/// before. What was in the damaged one is there in either case.
fn aside_holds(w: &World, case: &Case) -> Result<(), String> {
    let old = crate::machine::made_up::docker::DATABASES;
    let back = w.docker.in_use != old;
    let kept = if back {
        w.docker.aside.get(old)
    } else {
        Some(&w.docker.databases)
    };
    let kept = kept.and_then(|databases| databases.get(DATABASE));
    if kept != Some(&format!("{OLD}|{NOW}").into_bytes()) {
        return Err(format!("the damaged database is {kept:?}"));
    }
    let databases: Vec<&String> = w
        .docker
        .volumes
        .iter()
        .filter(|name| name.starts_with(old))
        .collect();
    if databases.len() != 1 + usize::from(back) || !databases.contains(&&old.to_string()) {
        return Err(format!("the volumes are {databases:?}"));
    }
    if back {
        let text = owner(w).replace(&format!("MOOSE_DATABASE_VOLUME={}\n", w.docker.in_use), "");
        whole_with(w, &format!("{THEN}{READY_ONCE}"))?;
        if text != env() {
            return Err(format!("the settings are {text}"));
        }
        // What the damaged one names stays too.
        if in_volume(w) != ["aa11", "bb22", "cc33", "ee55"]
            && in_volume(w) != ["aa11", "cc33", "ee55"]
        {
            return Err(format!("members' files are {:?}", in_volume(w)));
        }
    } else if owner(w) != env_now()
        // What came back already goes once the database says what it names.
        || !["aa11", "ee55"].iter().all(|name| in_volume(w).contains(&name.to_string()))
        || (in_volume(w).len() > 2 && !w.docker.damaged.contains(old))
    {
        return Err(format!("something changed: {:?}", in_volume(w)));
    }
    says(case, back)
}

#[test]
fn a_restore_over_a_damaged_database_puts_it_aside_wherever_it_breaks() {
    for starts in [true, false] {
        walk(
            if starts {
                "restore, unreadable"
            } else {
                "restore, damaged"
            },
            &|| damaged(starts),
            &restore_it,
            &aside_holds,
            &|walk| {
                if starts {
                    walk.walk()
                } else {
                    walk.walk_in(&[Way::StopAfter, Way::CutPower, Way::Fail])
                }
            },
        );
    }
}

#[test]
fn a_damaged_database_stays_in_use_without_its_owners_word() {
    let world = damaged(true);
    world.with(|w| w.terminal.types = ["yes", "no"].map(String::from).into());
    assert_eq!(world.run(restore_it).ended(), Exit::NotDone);
    world.with(|w| {
        let case = Case {
            broken: None,
            exit: Some(Exit::NotDone),
        };
        aside_holds(w, &case).unwrap();
        assert!(w.terminal.said.iter().any(|line| line.contains("is lost")));
    });
}
