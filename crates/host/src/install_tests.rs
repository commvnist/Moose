//! A server from nothing, and back to nothing, broken at every step in every
//! way: afterwards there is a whole new server with a key that somebody has, or
//! nothing but what the same command goes on from.

use super::{
    restore_tests::{
        EXPORTED, KEY_NOW, NOW, READY_ONCE, THEN, WITH_BACKUP, after_restore, from_file, in_volume,
        key_file,
    },
    *,
};
use crate::{
    install::{self, Asked, From},
    machine::made_up::PASTE,
    uninstall,
    words::{self, Which},
};
use std::path::Path;

const DOMAIN: &str = "chat.example.org";
const ADDRESS: &str = "203.0.113.5";
const LINK: &str = "https://chat.example.org/claim#abcdefghijklmnop";

/// What the probe answers while it is there, and then Caddy.
fn from_outside(w: &World, url: &str) -> Option<Page> {
    let to = url.strip_prefix("http://")?;
    let (host, _) = to.split_once('/')?;
    let token = w.docker.errands.get("moose-probe")?.rsplit(' ').next()?;
    [DOMAIN, "203.0.113.5:7881"].contains(&host).then(|| Page {
        code: 200,
        body: token.as_bytes().to_vec(),
        ..Page::default()
    })
}

/// A machine with Docker and nothing else, and 1.1.0 on the page.
fn machine(make: impl FnOnce(&mut World)) -> MadeUp {
    let world = MadeUp::new();
    world.with(|w| {
        // After what comes from elsewhere was made.
        w.pass(Duration::from_secs(86_400));
        w.secrets.extend([KEY, LINK].map(String::from));
        release(OLD).publish(w);
        release(NEW).publish_newest(w);
        image_says(w, NEW);
        w.docker.answers.push(Arc::new(|given, _| {
            (given.last() == Some(&"check-config")).then(|| Ok(String::new()))
        }));
        w.docker.works.push(Arc::new(postgres));
        w.docker.works.push(Arc::new(after_restore));
        w.docker.works.push(Arc::new(|args, _, _| {
            args.contains(&"claim-link")
                .then(|| Ok(format!("{LINK}\n")))
        }));
        w.docker.starts = Arc::new(first);
        w.web = Arc::new(|w, url| from_outside(w, url).or_else(|| web(w, url)));
        for name in ["postgres:18", "livekit:1", "caddy:2"] {
            w.docker.registry.insert(name.into(), format!("id-{name}"));
        }
        w.names.insert(DOMAIN.into(), ADDRESS.into());
        w.address = Some(ADDRESS.into());
        w.disk.set_folder(Path::new("/root"));
        w.disk.set_with(&key_file(), KEY.as_bytes(), Access::SECRET);
        // The program of the release, as install.sh fetched it.
        w.disk.set(
            &Places::default().program(),
            format!("moose-host {NEW}").as_bytes(),
        );
        make(w);
        w.disk.keep_all();
    });
    world
}

/// As [`migrate`], for a server that may also make a database of its own.
fn first(container: &Container, databases: &mut std::collections::BTreeMap<String, Vec<u8>>) {
    if container.part.image.starts_with("moose-release:")
        && let Some(data) = databases.get_mut("moose")
        && data.is_empty()
    {
        *data = format!("{OLD}|").into_bytes();
    }
    migrate(container, databases);
}

fn install_as(machine: &Machine, asked: &Asked) -> Exit {
    let talk = Talk::new(machine);
    let typed = ["install".to_string(), DOMAIN.to_string()];
    change::exit(
        &talk,
        install::install(machine, &talk, &releases(machine), &typed, asked),
    )
}

fn install_it(machine: &Machine) -> Exit {
    let key = from_file();
    let asked = Asked {
        domain: Some(DOMAIN),
        key_file: key.as_ref(),
        ..Asked::default()
    };
    install_as(machine, &asked)
}

fn import_it(machine: &Machine) -> Exit {
    let key = from_file();
    let asked = Asked {
        from: Some(From::Export(&words::Source::Dash)),
        key_file: key.as_ref(),
        ..Asked::default()
    };
    install_as(machine, &asked)
}

fn restore_it(machine: &Machine) -> Exit {
    let key = from_file();
    let asked = Asked {
        from: Some(From::Backup(&Which::Latest)),
        key_file: key.as_ref(),
        ..Asked::default()
    };
    install_as(machine, &asked)
}

fn has_timer(w: &World) -> bool {
    w.disk
        .look(&Places::default().units().join(tick::TIMER))
        .is_some()
}

fn try_known(w: &World) -> State {
    let places = Places::default().states();
    crate::state::newest_of(&places.map(|path| w.disk.get(&path).unwrap_or_default()))
        .unwrap_or_default()
}

/// As long as the run each minute has something to end.
fn is_open(w: &World) -> bool {
    let state = try_known(w);
    has_timer(w) && (state.change.is_some() || state.installing || state.wanted == Wanted::Gone)
}

fn left(w: &World) -> Vec<String> {
    let state = try_known(w);
    if state.current.is_none() {
        return Vec::new();
    }
    let mut left = leftovers(w);
    if state.restoring.is_some() {
        left.push("what a restore left".into());
    }
    left
}

/// Nothing that somebody else could take for a server, or that would stop the
/// next install. What was cut off before the run each minute was there may lie
/// until then.
fn is_nothing(w: &World) -> Result<(), String> {
    let data = w
        .docker
        .volumes
        .iter()
        .find(|name| name.as_str() != "moose_caddy_data");
    if let Some(volume) = data {
        return Err(format!("{volume} is left"));
    }
    if !w.docker.containers.is_empty() || !w.docker.errands.is_empty() {
        return Err("containers are left".into());
    }
    if !has_timer(w) && try_known(w).installing {
        return Ok(());
    }
    for path in [Places::default().env(), Places::default().current()] {
        if w.disk.look(&path).is_some() || w.disk.read_link(&path).is_ok() {
            return Err(format!("{} is left", path.display()));
        }
    }
    Ok(())
}

/// A whole server of 1.1.0 with `messages`, and a key for its backups.
fn is_installed(w: &World, messages: &str) -> Result<(), String> {
    let (places, state) = (Places::default(), known(w));
    let set = state.current.ok_or("no set is current")?;
    if state.good != Some(set) || state.wanted != Wanted::Running || state.installing {
        return Err(format!("the state doesn't fit: {state:?}"));
    }
    if !w.docker.all_well() || w.docker.containers.len() != 4 {
        return Err("the server doesn't run".into());
    }
    let data = String::from_utf8_lossy(&w.docker.databases["moose"]).into_owned();
    if data != format!("{NEW}|{messages}") || w.docker.databases.len() != 1 {
        return Err(format!("the databases are {:?}", w.docker.databases));
    }
    for (path, mode) in [(places.env(), 0o600), (places.backup_key(), 0o600)] {
        if w.disk
            .look(&path)
            .is_none_or(|look| look.mode & 0o777 != mode)
        {
            return Err(format!(
                "{} isn't there, or others may read it",
                path.display()
            ));
        }
    }
    if !has_timer(w) || w.disk.read_link(&places.command()).ok() != Some(places.program()) {
        return Err("nothing looks after it".into());
    }
    Ok(())
}

fn holds(w: &World, case: &Case, messages: &str) -> Result<(), String> {
    let is_there = try_known(w).good.is_some();
    if is_there {
        is_installed(w, messages)?;
    } else {
        is_nothing(w)?;
    }
    if case.broken.is_none() && !is_there {
        return Err(format!("nothing came of it: {:?}", w.terminal.said));
    }
    says(case, is_there)
}

fn walk(
    what: &str,
    world: &dyn Fn() -> MadeUp,
    command: &dyn Fn(&Machine) -> Exit,
    holds: &dyn Fn(&World, &Case) -> Result<(), String>,
    go: &dyn Fn(&Walk) -> Walked,
) -> Walked {
    let walk = Walk {
        name: what,
        world,
        command,
        // Until an install put it there, nothing runs each minute.
        tick: &|machine| {
            let timer = machine.places.units().join(tick::TIMER);
            if machine.files.look(&timer).unwrap().is_some() {
                tick::tick(machine)
            } else {
                Exit::Done
            }
        },
        open: &is_open,
        left: &left,
        holds,
    };
    go(&walk).all_held()
}

#[test]
fn an_install_is_whole_or_nothing_wherever_it_breaks() {
    let walked = walk(
        "install",
        &|| machine(|_| ()),
        &install_it,
        &|w, case| holds(w, case, ""),
        &|walk| walk.walk(),
    );
    assert!(walked.steps > 100, "{walked:?}");
}

#[test]
fn an_install_that_was_broken_goes_through_when_it_is_typed_again() {
    for way in [Way::StopAfter, Way::CutPower, Way::Fail] {
        let steps = machine(|_| ()).count(install_it).1;
        for step in 1..=steps {
            let world = machine(|_| ());
            world.break_at(step, way);
            world.run(install_it);
            if world.with(|w| try_known(w).good.is_none()) {
                let exit = world.run(install_it).ended();
                assert_eq!(
                    exit,
                    Exit::Done,
                    "{way:?} at {step}: {:?}",
                    world.with(|w| w.terminal.said.clone())
                );
            }
            world.run(tick::tick).ended();
            world
                .with(|w| is_installed(w, "").unwrap_or_else(|e| panic!("{way:?} at {step}: {e}")));
        }
    }
}

#[test]
fn a_first_server_that_never_gets_well_leaves_nothing() {
    walk(
        "install, ill",
        &|| machine(|w| w.docker.healthy = Arc::new(|c| c.part.service != run::SERVER)),
        &install_it,
        &|w, case| {
            is_nothing(w)?;
            assert!(case.exit != Some(Exit::Done));
            says(case, false)
        },
        &|walk| walk.walk_in(&[Way::StopAfter, Way::Fail]),
    );
}

fn said(world: &MadeUp, text: &str) {
    assert!(
        says_to(world, text),
        "{text}: {:?}",
        world.with(|w| w.terminal.said.clone())
    );
}

#[test]
fn an_install_shows_the_key_and_the_link_and_asks_about_the_nights() {
    let world = machine(|w| w.terminal.types = [PASTE, "yes"].map(String::from).into());
    let typed = |machine: &Machine| {
        let asked = Asked {
            domain: Some(DOMAIN),
            settings: &[("MOOSE_BOTS".into(), "true".into())],
            ..Asked::default()
        };
        install_as(machine, &asked)
    };
    assert_eq!(world.run(typed).ended(), Exit::Done);
    world.with(|w| {
        is_installed(w, "").unwrap();
        assert_eq!(w.terminal.shown.len(), 2, "the key and the link");
        assert_eq!(w.terminal.shown[1], LINK);
        assert_eq!(known(w).auto_update, Some(true));
        let env = settings_of(&owner(w));
        assert_eq!(settings::get(&env, "MOOSE_BOTS"), "true");
        assert_eq!(settings::get(&env, settings::DOMAIN), DOMAIN);
        assert_eq!(settings::get(&env, settings::PUBLIC_IP), ADDRESS);
        assert_eq!(settings::get(&env, settings::MARKS_KEY).len(), 64);
    });
    // Once more, it shows another link and changes nothing.
    let before = world.with(|w| known(w));
    let again = |machine: &Machine, domain: &str| {
        let asked = Asked {
            domain: Some(domain),
            ..Asked::default()
        };
        install::command(machine, &[], &asked)
    };
    assert_eq!(world.run(|m| again(m, DOMAIN)).ended(), Exit::Done);
    assert_eq!(world.with(|w| w.terminal.shown.len()), 3);
    assert_eq!(
        world.run(|m| again(m, "other.example.org")).ended(),
        Exit::NotDone
    );
    said(&world, "installed on this machine already");
    assert_eq!(world.with(|w| known(w)), before);
}

/// Nothing is made where no key was confirmed, or something is in the way.
#[test]
fn an_install_that_cannot_be_says_why_and_touches_nothing() {
    let refused = |make: &dyn Fn(&mut World), text: &str| {
        let world = machine(|w| make(w));
        let before = world.with(|w| {
            (
                w.docker.volumes.clone(),
                w.disk.below(Path::new("/var/lib/docker")),
            )
        });
        assert_eq!(world.run(install_it).ended(), Exit::NotDone, "{text}");
        said(&world, text);
        world.with(|w| {
            assert!(w.docker.containers.is_empty(), "{text}");
            assert!(try_known(w).good.is_none());
            let caddy = "moose_caddy_data".to_string();
            let mut now = w.docker.volumes.clone();
            if !before.0.contains(&caddy) {
                now.remove(&caddy);
            }
            assert_eq!(now, before.0, "{text}");
        });
    };
    for volume in [
        "moose_postgres",
        "moose_postgres_20260102T030405Z",
        "moose_media",
    ] {
        refused(
            &|w| {
                w.docker.volumes.insert(volume.into());
                w.disk
                    .set(&volume_folder(volume).join("theirs"), b"of somebody");
            },
            "data of another server",
        );
    }
    refused(
        &|w| {
            w.disk.set(
                Path::new("/opt/moose/.env"),
                b"MOOSE_DOMAIN=old.example.org\n",
            )
        },
        "This is an older installation. Remove it first",
    );
    refused(
        &|w| {
            w.disk.set(
                &Places::default()
                    .backup("20260102T030405Z")
                    .join("manifest"),
                b"one",
            );
        },
        "There are backups of a server",
    );
    refused(&|w| w.names.clear(), "leads nowhere yet");
    refused(
        &|w| {
            w.names.insert(DOMAIN.into(), "198.51.100.7".into());
            w.web = Arc::new(|_, _| None);
        },
        "leads to 198.51.100.7, and this machine is 203.0.113.5",
    );
    refused(
        &|w| w.disk.set_with(&key_file(), b"no key", Access::SECRET),
        "key",
    );
}

#[test]
fn a_key_that_is_not_pasted_back_makes_no_server() {
    let world = machine(|w| w.terminal.types = ["a", "b", "c"].map(String::from).into());
    let typed = |machine: &Machine| {
        let asked = Asked {
            domain: Some(DOMAIN),
            ..Asked::default()
        };
        install_as(machine, &asked)
    };
    assert_eq!(world.run(typed).ended(), Exit::NotDone);
    world.with(|w| {
        is_nothing(w).unwrap();
        assert!(w.disk.look(&Places::default().backup_key()).is_none());
    });
}

/// The program that install.sh fetched has nothing of it on the machine yet.
#[test]
fn the_program_of_the_release_puts_itself_in_its_place() {
    let world = machine(|w| {
        w.disk.remove(&Places::default().program(), false).unwrap();
    });
    let End::Became { args, .. } = world.run(install_it) else {
        panic!("nothing took over");
    };
    assert_eq!(args, ["install", DOMAIN]);
    assert_eq!(world.run(install_it).ended(), Exit::Done);
    world.with(|w| is_installed(w, "").unwrap());
}

// ---- With the messages of another ----

#[test]
fn an_import_on_an_empty_machine_holds_wherever_it_breaks() {
    let world = || {
        machine(|w| {
            w.secrets.insert(NOW.into());
            w.terminal.stdin = EXPORTED.clone();
            // The name still leads to the machine it comes from.
            w.names.insert(DOMAIN.into(), "198.51.100.7".into());
            w.web = Arc::new(web);
        })
    };
    walk(
        "import, empty machine",
        &world,
        &import_it,
        &|w, case| {
            holds(w, case, &format!("{NOW}{READY_ONCE}"))?;
            has_marks_key(w, KEY_NOW)?;
            if known_good(w) && in_volume(w) != ["aa11", "ee55"] {
                return Err(format!("members' files are {:?}", in_volume(w)));
            }
            Ok(())
        },
        &|walk| walk.walk(),
    );
    let world = world();
    assert_eq!(world.run(import_it).ended(), Exit::Done);
    said(&world, "Point its DNS record at 203.0.113.5");
    world.with(|w| {
        let env = settings_of(&owner(w));
        assert_eq!(settings::get(&env, settings::PASSWORD), PASSWORD);
        assert!(w.terminal.shown.is_empty(), "nobody sets it up again");
    });
}

/// Under another name, which only an empty machine takes.
#[test]
fn an_import_goes_on_at_another_address() {
    const NEW_NAME: &str = "chat.new.example";
    let world = machine(|w| {
        w.secrets.insert(NOW.into());
        w.terminal.stdin = EXPORTED.clone();
    });
    let moving = |machine: &Machine| {
        let key = from_file();
        let asked = Asked {
            domain: Some(NEW_NAME),
            from: Some(From::Export(&words::Source::Dash)),
            key_file: key.as_ref(),
            ..Asked::default()
        };
        install_as(machine, &asked)
    };
    assert_eq!(world.run(moving).ended(), Exit::Done);
    said(&world, "only if its owner signed this address");
    world.with(|w| {
        let env = settings_of(&owner(w));
        assert_eq!(settings::get(&env, settings::DOMAIN), NEW_NAME);
        assert_eq!(settings::get(&env, settings::PASSWORD), PASSWORD);
        let server = w.docker.of_service(run::SERVER).unwrap();
        assert_eq!(server.settings[settings::DOMAIN], NEW_NAME);
    });

    let there = WITH_BACKUP.another();
    let import = |machine: &Machine| {
        let (from, key) = (words::Source::Dash, from_file());
        crate::export::import(machine, &[], &from, key.as_ref(), Some(NEW_NAME), &[])
    };
    assert_eq!(there.run(import).ended(), Exit::NotDone);
    said(&there, "only onto a machine where none is installed");
}

/// Once there is a server, it has the key that came with its database.
fn has_marks_key(w: &World, key: &str) -> Result<(), String> {
    let settings = settings_of(&owner(w));
    if known_good(w) && settings::get(&settings, settings::MARKS_KEY) != key {
        return Err("the key isn't that of the database".into());
    }
    Ok(())
}

fn known_good(w: &World) -> bool {
    try_known(w).good.is_some()
}

#[test]
fn a_stream_without_its_end_installs_nothing() {
    for length in [0, EXPORTED.len() / 2, EXPORTED.len() - 1] {
        let world = machine(|w| {
            w.secrets.insert(NOW.into());
            w.terminal.stdin = EXPORTED[..length].to_vec();
        });
        assert_eq!(world.run(import_it).ended(), Exit::NotDone);
        said(&world, "isn't a whole export");
        world.with(|w| is_nothing(w).unwrap());
    }
}

/// The folder of backups is all that is left of a server.
#[test]
fn a_restore_on_an_empty_machine_holds_wherever_it_breaks() {
    let backups = WITH_BACKUP.with(|w| {
        let folder = Places::default().backups();
        let files = w.disk.below(&folder).into_iter();
        let files = files.filter_map(|path| w.disk.get(&path).map(|data| (path, data)));
        files.collect::<Vec<_>>()
    });
    let world = || {
        machine(|w| {
            w.secrets.insert(THEN.into());
            for (path, data) in &backups {
                w.disk.set(path, data);
            }
        })
    };
    walk(
        "restore, empty machine",
        &world,
        &restore_it,
        &|w, case| {
            holds(w, case, &format!("{THEN}{READY_ONCE}"))?;
            has_marks_key(w, MARKS_KEY)?;
            if known_good(w)
                && in_volume(w) != ["aa11", "bb22", "cc33"]
                && in_volume(w) != ["aa11", "cc33"]
            {
                return Err(format!("members' files are {:?}", in_volume(w)));
            }
            let kept = backups
                .iter()
                .all(|(path, data)| w.disk.get(path).as_ref() == Some(data));
            if !kept {
                return Err("the backup isn't there any more".into());
            }
            Ok(())
        },
        &|walk| walk.walk_in(&[Way::StopAfter, Way::CutPower, Way::Fail]),
    );
}

// ---- Uninstall ----

fn installed(types: &[&str]) -> MadeUp {
    static INSTALLED: LazyLock<MadeUp> = LazyLock::new(|| {
        let world = machine(|_| ());
        assert_eq!(world.run(install_it).ended(), Exit::Done);
        world.with(|w| w.disk.keep_all());
        world
    });
    let world = INSTALLED.another();
    world.with(|w| w.terminal.types = types.iter().map(|one| one.to_string()).collect());
    world
}

#[test]
fn an_uninstall_leaves_the_data_and_start_brings_the_server_back() {
    walk(
        "uninstall",
        &|| installed(&[DOMAIN]),
        &|machine| uninstall::command(machine, false),
        &|w, case| {
            let stopped = known(w).wanted != Wanted::Running;
            if stopped {
                if w.docker.containers.iter().any(|c| c.part.running) {
                    return Err("it runs".into());
                }
                if w.docker.databases["moose"] != format!("{NEW}|").into_bytes()
                    || !w.docker.volumes.contains(VOLUME)
                {
                    return Err("its data is gone".into());
                }
            } else {
                is_installed(w, "")?;
            }
            says(case, stopped)
        },
        &|walk| walk.walk(),
    );
    let world = installed(&[DOMAIN]);
    let plain = |machine: &Machine| uninstall::command(machine, false);
    assert_eq!(world.run(plain).ended(), Exit::Done);
    world.with(|w| assert!(!has_timer(w) && w.docker.containers.is_empty()));
    assert_eq!(world.run(|m| change::start(m, false)).ended(), Exit::Done);
    world.with(|w| is_installed(w, "").unwrap());
}

#[test]
fn what_is_to_be_deleted_goes_whole_wherever_it_breaks() {
    walk(
        "uninstall --delete-data",
        &|| installed(&[DOMAIN]),
        &|machine| uninstall::command(machine, true),
        &|w, case| {
            let gone = try_known(w).good.is_none();
            if gone {
                is_nothing(w)?;
                if !w.docker.volumes.is_empty() {
                    return Err(format!("left: {:?}", w.docker.volumes));
                }
                if case.exit == Some(Exit::Done) && w.disk.look(&Places::default().home).is_some() {
                    return Err("its folder is left".into());
                }
            } else {
                is_installed(w, "")?;
            }
            says(case, gone)
        },
        &|walk| walk.walk(),
    );
    let world = installed(&["chat.example.com"]);
    let delete = |machine: &Machine| uninstall::command(machine, true);
    assert_eq!(world.run(delete).ended(), Exit::NotDone);
    world.with(|w| is_installed(w, "").unwrap());
}

/// Somebody may have a project for Compose that is called `moose` too.
#[test]
fn a_volume_that_compose_yaml_does_not_name_is_nobodys_to_delete() {
    let theirs = ["moose_files", "moose_media_old", "moose_postgres_old"];
    let add = |w: &mut World| {
        for volume in theirs {
            w.docker.volumes.insert(volume.into());
        }
    };
    let only_theirs = |world: &MadeUp| {
        world.with(|w| {
            assert!(
                w.docker.volumes.iter().eq(theirs.iter()),
                "{:?}",
                w.docker.volumes
            )
        })
    };
    let world = installed(&[DOMAIN]);
    world.with(add);
    let delete = |machine: &Machine| uninstall::command(machine, true);
    assert_eq!(world.run(delete).ended(), Exit::Done);
    only_theirs(&world);

    // An install that can't get well takes back only its own.
    let world = machine(|w| {
        add(w);
        w.docker.volumes.insert("moose_caddy_data".into());
        w.docker.healthy = Arc::new(|c| c.part.service != run::SERVER);
    });
    assert_eq!(world.run(install_it).ended(), Exit::NotDone);
    world.with(|w| w.docker.volumes.remove("moose_caddy_data"));
    only_theirs(&world);
}

#[test]
fn the_volumes_that_go_are_those_of_compose_yaml() {
    let text = include_str!("../../../deploy/compose.yaml");
    let (_, named) = text.split_once("\nvolumes:\n").unwrap();
    let mut names: Vec<String> = Vec::new();
    for line in named.lines() {
        if let Some(name) = line.strip_prefix("    name: ") {
            assert_eq!(name, "${MOOSE_DATABASE_VOLUME:-moose_postgres}");
        } else if let Some(name) = line.strip_suffix(':').and_then(|l| l.strip_prefix("  ")) {
            names.push(format!("moose_{name}"));
        }
    }
    assert_eq!(names.len(), 4, "{names:?}");
    for name in &names {
        assert!(crate::sets::is_our_volume(name), "{name}");
    }
    assert!(crate::sets::is_our_volume(
        "moose_postgres_20270102T030405Z"
    ));
    assert!(!crate::sets::is_our_volume("moose_postgres_20270102"));
}
