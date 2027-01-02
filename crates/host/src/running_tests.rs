//! Every command that changes a running server, broken at every step in every
//! way: afterwards the old server runs or the new one, whole, with a database
//! its program can read and the owner's settings as they were or as they asked.

use crate::{
    backup::{
        self, VOLUME,
        tests::{KEY, known, opener},
    },
    change,
    fault::Fault,
    key,
    machine::{
        Access, Machine,
        made_up::{
            End, MadeUp, Page, Way, World,
            docker::{Answers, Container, volume_folder},
        },
    },
    output::{Exit, Talk},
    places::Places,
    private,
    release::{
        Releases, Source, image_name,
        made_up::{MadeUpRelease, image_says},
    },
    run,
    sets::{self, Files, New},
    settings,
    state::{SetNumber, State, Step, Store, Version, Wanted, locks},
    tick, update,
    walk::{Case, Walk, Walked},
    words::Private,
};
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

const OLD: Version = Version(1, 0, 0);
const NEW: Version = Version(1, 1, 0);
const DOOR: &str = "00112233445566778899aabbccddeeff";
const PASSWORD: &str = "0123456789abcdef-password";
const MARKS_KEY: &str = "0123456789abcdef-marks-key";
const MESSAGES: &str = "what ann wrote to ben";
/// For what would be another program than the version that the database is of.
const SPOILED: &str = "spoiled";

const COMPOSE: &str = "services:
  postgres:
    image: postgres:18
    volume: ${MOOSE_DATABASE_VOLUME:-moose_postgres}
    password: ${POSTGRES_PASSWORD:?it}
  livekit:
    image: livekit:1
    secret: ${LIVEKIT_API_SECRET:?it}
    sum: ${MOOSE_LIVEKIT_SUM:-}
  moosed:
    image: ${MOOSE_IMAGE:?it}
    bots: ${MOOSE_BOTS:-false}
    marks: ${MOOSE_MARKS_KEY:-}
    private: ${MOOSE_PRIVATE:-false} ${MOOSE_DOOR:?it} ${MOOSE_DOOR_BEFORE:-}
  closed:
    image: ${MOOSE_IMAGE:?it}
    profiles: [closed]
  caddy:
    image: caddy:2
    private: ${MOOSE_PRIVATE:-false} ${MOOSE_DOOR:?it} ${MOOSE_DOOR_BEFORE:-}
    sum: ${MOOSE_CADDYFILE_SUM:-}

volumes:
  postgres:
    name: ${MOOSE_DATABASE_VOLUME:-moose_postgres}
  media:
    name: moose_media
  caddy_data:
    name: moose_caddy_data
";

fn env() -> String {
    format!(
        "# My server\nMOOSE_DOMAIN=chat.example.org\nPOSTGRES_PASSWORD={PASSWORD}\nLIVEKIT_API_SECRET=calls\n\
         MOOSE_PUBLIC_IP=203.0.113.5\nMOOSE_MARKS_KEY={MARKS_KEY}\nMOOSE_DOOR={DOOR}\n"
    )
}

/// Has the server run with another key for the marks, or with none.
fn set_marks_key(world: &MadeUp, key: Option<&str>) {
    let places = Places::default();
    world.with(|w| {
        let set = places.set(known(w).current.unwrap()).join(".env");
        for path in [places.env(), set] {
            let text = w.disk.text(&path).unwrap();
            let line = key.map_or(String::new(), |key| format!("MOOSE_MARKS_KEY={key}\n"));
            let text = text.replace(&format!("MOOSE_MARKS_KEY={MARKS_KEY}\n"), &line);
            w.disk.set_with(&path, text.as_bytes(), Access::SECRET);
        }
    });
    let env = world.with(|w| owner(w));
    let up = |machine: &Machine| {
        let project = sets::project(machine, &places.current()).unwrap();
        run::up(machine, &project, &settings_of(&env)).unwrap();
    };
    world.run(up).ended();
    world.with(|w| w.disk.keep_all());
}

fn release(version: Version) -> MadeUpRelease {
    let mut release = MadeUpRelease::new(version);
    for (name, text) in [
        ("compose.yaml", format!("# {version}\n{COMPOSE}")),
        ("Caddyfile", format!("caddy of {version}")),
        ("livekit.yaml", format!("livekit of {version}")),
    ] {
        release.files.insert(name.into(), text.into_bytes());
    }
    release
}

/// A moosed brings the database up to its version as it starts. One that finds
/// it newer than itself is what must never be.
fn migrate(container: &Container, databases: &mut std::collections::BTreeMap<String, Vec<u8>>) {
    let Some(version) = container.part.image.strip_prefix("moose-release:") else {
        return;
    };
    let text = databases
        .get("moose")
        .map(|data| String::from_utf8_lossy(data).into_owned());
    let Some((of, rest)) = text.as_deref().and_then(|text| text.split_once('|')) else {
        databases.insert(SPOILED.into(), b"it started without one".to_vec());
        return;
    };
    let number = |text: &str| text.parse::<Version>().unwrap();
    if number(of) > number(version) {
        databases.insert(SPOILED.into(), format!("{version} on {of}").into_bytes());
    }
    let data = format!("{}|{rest}", number(of).max(number(version)));
    databases.insert("moose".into(), data.into_bytes());
}

/// What the program itself asks the database, which names members' files.
fn postgres(
    args: &[&str],
    sql: &[u8],
    databases: &mut std::collections::BTreeMap<String, Vec<u8>>,
) -> Option<crate::fault::Done<String>> {
    let ["sql", name] = args else { return None };
    let sql = String::from_utf8_lossy(sql);
    let data = String::from_utf8_lossy(&databases[*name]).into_owned();
    if sql.contains("database_seen") {
        return Some(Ok(String::new()));
    }
    if sql.contains("to_regclass('server_settings') IS NULL") {
        return Some(Ok(if data.is_empty() { "t\n" } else { "f\n" }.into()));
    }
    let (_, asked) = sql.split_once("unnest('{")?;
    let (asked, _) = asked.split_once("}'")?;
    let unnamed = asked.split(',').filter(|one| !data.contains(one));
    Some(Ok(unnamed.map(|one| format!("{one}\n")).collect()))
}

/// Caddy answers behind a door it knows, for a server that runs and is well.
fn web(w: &World, url: &str) -> Option<Page> {
    let path = url.strip_prefix("https://chat.example.org/")?;
    let caddy = w.docker.of_service(run::WEB).filter(|c| c.part.running)?;
    let server = w
        .docker
        .of_service(run::SERVER)
        .is_some_and(|c| c.part.is_well());
    let get = |name: &str| caddy.settings.get(name).map_or("", String::as_str);
    let (path, known) = match path.split_once('/') {
        Some((door, path)) if [get(settings::DOOR), get(settings::DOOR_BEFORE)].contains(&door) => {
            (path, true)
        }
        _ => (path, get(settings::PRIVATE) != "true"),
    };
    let code = match (path, known) {
        ("" | "index.html", _) => 200,
        ("healthz", true) if server => 200,
        _ => 404,
    };
    Some(Page {
        code,
        ..Page::default()
    })
}

/// A server of 1.0.0 that runs, with a key for backups, and 1.1.0 on the page.
static SERVER: LazyLock<MadeUp> = LazyLock::new(|| {
    let world = MadeUp::new();
    let places = Places::default();
    world.with(|w| {
        w.secrets
            .extend([KEY, PASSWORD, MARKS_KEY, MESSAGES, DOOR].map(String::from));
        release(OLD).publish(w);
        release(NEW).publish_newest(w);
        image_says(w, NEW);
        for (args, said) in [
            ("check-config", ""),
            ("private-check", "devices: 2\nbots: 0\ninvites: 0\n"),
        ] {
            w.docker.answers.push(Arc::new(move |given, _| {
                (given.last() == Some(&args)).then(|| Ok(said.to_string()))
            }));
        }
        w.docker.works.push(Arc::new(postgres));
        w.docker.starts = Arc::new(migrate);
        w.web = Arc::new(web);
        for (id, name) in [
            ("id-pg", "postgres:18"),
            ("id-lk", "livekit:1"),
            ("id-web", "caddy:2"),
            ("id-1.0.0", "moose-release:1.0.0"),
        ] {
            w.docker.add_image(id, name);
        }
        w.docker
            .databases
            .insert("moose".into(), format!("{OLD}|{MESSAGES}").into_bytes());
        w.docker.volumes.insert(VOLUME.into());
        w.disk
            .set(&volume_folder(VOLUME).join("aa11"), b"sealed aa11");
        w.disk
            .set_with(&places.env(), env().as_bytes(), Access::SECRET);
        // As if this one had taken over already.
        w.disk
            .set(&places.program(), format!("moose-host {NEW}").as_bytes());
    });
    world
        .run(|machine| {
            let lock = locks::take_now(machine, "an install").unwrap();
            let mut state = State {
                wanted: Wanted::Running,
                newest_ran: Some(OLD),
                auto_update: Some(true),
                ..State::default()
            };
            let releases = Releases::new(machine, Source::Ours);
            let old = releases.to_go_back(&state, OLD).unwrap();
            let files = Files::of_release(&releases, &old).unwrap();
            let env = env();
            let new = New {
                files: &files,
                env: &env,
                env_before: &env,
                image: &image_name(OLD),
                version: OLD,
                back_to: None,
            };
            let one = sets::make(machine, &state, &new).unwrap();
            machine
                .put_link(&places.link_to(one), &places.current())
                .unwrap();
            (state.current, state.good, state.highest) = (Some(one), Some(one), one.0);
            state.nights.last = Some(machine.clock.now());
            Store::make(machine, &lock, state).unwrap();
            key::set(machine, &opener(machine)).unwrap();
            let project = sets::project(machine, &places.current()).unwrap();
            run::up(machine, &project, &settings_of(&env)).unwrap();
        })
        .ended();
    world.with(|w| w.disk.keep_all());
    world
});

fn settings_of(env: &str) -> settings::Settings {
    crate::machine::settings_in(env)
}

pub fn server(make: impl FnOnce(&mut World)) -> MadeUp {
    let world = SERVER.another();
    world.with(make);
    world
}

// ---- For the tests of other modules ----

/// This server, where a program in a container answers so if `word` is among
/// what it is asked.
pub fn with_answer(word: &'static str, answer: Result<&str, Fault>) -> MadeUp {
    let answer = answer.map(str::to_string);
    server(|w| {
        let answers: Answers =
            Arc::new(move |args, _| args.contains(&word).then(|| answer.clone()));
        w.docker.answers.insert(0, answers);
    })
}

/// Whether a line that somebody was told holds this.
pub fn says_to(world: &MadeUp, text: &str) -> bool {
    world.with(|w| w.terminal.said.iter().any(|said| said.contains(text)))
}

/// A setting of the set that runs and of the owner's `.env`, without a change.
pub fn set_by_hand(world: &MadeUp, name: &str, value: &str) {
    world.with(|w| {
        let places = Places::default();
        let set = places.set(known(w).current.unwrap()).join(".env");
        for path in [places.env(), set] {
            let text = w.disk.text(&path).unwrap();
            let text = format!("{name}={value}\n{text}");
            w.disk.set_with(&path, text.as_bytes(), Access::SECRET);
        }
    });
}

pub fn in_state(world: &MadeUp, change: impl FnOnce(&mut State)) {
    let machine = world.machine();
    let lock = locks::take_now(&machine, "a test").unwrap();
    Store::open(&machine, &lock).unwrap().write(change).unwrap();
}

fn owner(w: &World) -> String {
    w.disk.text(&Places::default().env()).unwrap_or_default()
}

fn leftovers(w: &World) -> Vec<String> {
    let places = Places::default();
    let state = known(w);
    let sets: Vec<SetNumber> = [state.current, state.good, state.before]
        .into_iter()
        .flatten()
        .collect();
    let in_sets = w.disk.list(&places.sets()).unwrap();
    let halves = w
        .disk
        .below(&places.home)
        .into_iter()
        .map(|path| path.display().to_string());
    let images = w
        .docker
        .images
        .values()
        .flat_map(|image| image.names.iter().cloned());
    let named = |name: &String| {
        let set = name.strip_prefix("moose-set:");
        let version = name.strip_prefix("moose-release:");
        set.is_none_or(|set| sets.iter().any(|one| one.to_string() == set))
            && version.is_none_or(|version| {
                sets.iter().any(|set| {
                    w.disk
                        .text(&places.set(*set).join("version"))
                        .is_some_and(|of| of.trim() == version)
                })
            })
    };
    in_sets
        .into_iter()
        .filter(|name| !sets.iter().any(|set| set.to_string() == *name))
        .map(|name| format!("set {name}"))
        .chain(halves.filter(|path| {
            path.ends_with(".new") || path.ends_with(".part") || path.contains("/host/next")
        }))
        .chain(images.filter(|name| !named(name)))
        .collect()
}

/// What holds after every change, whatever it was.
fn is_whole(w: &World) -> Result<State, String> {
    whole_with(w, MESSAGES)
}

/// The same with what is to be in the database.
fn whole_with(w: &World, messages: &str) -> Result<State, String> {
    let (places, state) = (Places::default(), known(w));
    let set = state.current.ok_or("no set is current")?;
    if w.disk.real(&places.current()) != places.set(set) || state.good != Some(set) {
        return Err(format!("the set that is current isn't clear: {state:?}"));
    }
    let text = |name: &str| w.disk.text(&places.set(set).join(name)).unwrap_or_default();
    for name in [
        "compose.yaml",
        "Caddyfile",
        "livekit.yaml",
        "version",
        "image",
        ".env",
    ] {
        if text(name).is_empty() {
            return Err(format!("{name} of set {set} isn't whole"));
        }
    }
    let databases: Vec<&String> = w.docker.databases.keys().collect();
    if databases != ["moose"] {
        return Err(format!("the databases are {databases:?}"));
    }
    let data = String::from_utf8_lossy(&w.docker.databases["moose"]).into_owned();
    let version = text("version");
    if data != format!("{}|{messages}", version.trim()) {
        return Err(format!(
            "the database of {} isn't that of {version}",
            data.split('|').next().unwrap_or_default()
        ));
    }
    let env = owner(w);
    if !env.contains(PASSWORD) || !env.contains("# My server") {
        return Err("the owner's .env isn't whole".into());
    }
    for path in [places.env(), places.env_failed()] {
        if w.disk.look(&path).is_some_and(|look| look.mode != 0o600) {
            return Err(format!("others may read {}", path.display()));
        }
    }
    if state.wanted == Wanted::Running {
        if !w.docker.all_well() || w.docker.containers.len() != 4 {
            return Err("the server doesn't run".into());
        }
        let server = w.docker.of_service(run::SERVER).unwrap();
        // Where the database lies is of no matter to this one.
        let but_volume = |mut settings: std::collections::BTreeMap<String, String>| {
            settings.remove(settings::DATABASE_VOLUME);
            settings
        };
        if server.part.image != text("image").trim()
            || but_volume(server.settings.clone()) != but_volume(plain(&text(".env")))
        {
            return Err(format!("another server than that of set {set} runs"));
        }
    } else if w.docker.containers.iter().any(|c| c.part.running) {
        return Err("a stopped server runs".into());
    }
    Ok(state)
}

fn plain(env: &str) -> std::collections::BTreeMap<String, String> {
    settings_of(env)
        .into_iter()
        .map(|(name, value)| (name, value.to_string()))
        .collect()
}

fn made(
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
        left: &leftovers,
        holds,
    };
    go(&walk).all_held()
}

fn says(case: &Case, new: bool) -> Result<(), String> {
    match case.exit {
        Some(Exit::Done) if !new => Err("it said done, and the old one runs".into()),
        Some(Exit::NotDone) if new => Err("it said not done, and the new one runs".into()),
        Some(Exit::Done | Exit::NotDone | Exit::HalfDone) => Ok(()),
        None if case.broken.is_some() => Ok(()),
        _ => Err("it ended wrongly by itself".into()),
    }
}

#[path = "install_tests.rs"]
mod install_tests;
#[path = "restore_tests.rs"]
mod restore_tests;

const BOTS: &str = "MOOSE_BOTS=true\n";

/// A moosed with bots never gets well.
fn no_bots(c: &Container) -> bool {
    !(c.part.service == run::SERVER
        && c.settings
            .get("MOOSE_BOTS")
            .is_some_and(|bots| bots == "true"))
}

fn set_bots(machine: &Machine) -> Exit {
    change::set(machine, Some(&("BOTS".into(), Some("true".into()))))
}

/// The set that runs, its `.env` and the owner's are of one mind, or the owner's
/// says what they wrote.
fn bots_hold(w: &World, case: &Case, ill: bool) -> Result<(), String> {
    is_whole(w)?;
    let runs = w
        .docker
        .of_service(run::SERVER)
        .is_some_and(|c| c.settings.contains_key("MOOSE_BOTS"));
    if ill && runs {
        return Err("what never gets well stayed".into());
    }
    if owner(w) != env() + if runs { BOTS } else { "" } {
        return Err(format!("bots run: {runs}, and .env is another"));
    }
    says(case, runs)
}

#[test]
fn a_setting_holds_wherever_its_change_breaks() {
    let walked = made(
        "set",
        &|| server(|_| ()),
        &set_bots,
        &|w, case| bots_hold(w, case, false),
        &|walk| walk.walk(),
    );
    assert!(walked.steps > 60, "{walked:?}");
}

#[test]
fn a_setting_that_cannot_work_goes_back_wherever_it_breaks() {
    let ill = || server(|w| w.docker.healthy = Arc::new(no_bots));
    made(
        "set, ill",
        &ill,
        &set_bots,
        &|w, case| bots_hold(w, case, true),
        &|walk| walk.walk(),
    );
    let world = ill();
    assert_eq!(world.run(set_bots).ended(), Exit::NotDone);
    world.with(|w| {
        assert_eq!(
            w.disk.text(&Places::default().env_failed()),
            Some(env() + BOTS)
        );
        assert!(
            w.terminal
                .said
                .iter()
                .any(|said| said.contains(".env.failed")),
            "{:?}",
            w.terminal.said
        );
    });
}

#[test]
fn going_back_bears_being_broken_too() {
    let ill = || server(|w| w.docker.healthy = Arc::new(no_bots));
    made(
        "set, broken twice",
        &ill,
        &set_bots,
        &|w, case| bots_hold(w, case, true),
        &|walk| walk.walk_twice(Way::StopAfter, Way::CutPower),
    );
}

#[test]
fn what_was_changed_by_hand_counts_from_a_start_or_stays_as_it_was_tried() {
    for ill in [false, true] {
        let by_hand = || {
            server(|w| {
                if ill {
                    w.docker.healthy = Arc::new(no_bots);
                }
                w.disk.set_with(
                    &Places::default().env(),
                    (env() + BOTS).as_bytes(),
                    Access::SECRET,
                );
                w.disk.keep_all();
            })
        };
        made(
            "start, changed by hand",
            &by_hand,
            &|machine| change::start(machine, false),
            &|w, case| {
                is_whole(w)?;
                let runs = w
                    .docker
                    .of_service(run::SERVER)
                    .is_some_and(|c| c.settings.contains_key("MOOSE_BOTS"));
                let failed = w.disk.text(&Places::default().env_failed());
                let is_there = owner(w) == env() + BOTS || failed == Some(env() + BOTS);
                if !is_there {
                    return Err("what the owner wrote is lost".into());
                }
                if runs && owner(w) != env() + BOTS {
                    return Err("it runs with what .env doesn't say".into());
                }
                says(case, runs)
            },
            &|walk| walk.walk(),
        );
    }
}

#[test]
fn start_and_stop_end_as_they_were_asked() {
    let stop = made(
        "stop",
        &|| server(|_| ()),
        &change::stop,
        &|w, case| {
            let wanted = is_whole(w)?.wanted;
            match case.exit {
                Some(Exit::Done | Exit::HalfDone) if wanted != Wanted::Stopped => {
                    Err("it isn't to be stopped".into())
                }
                _ => Ok(()),
            }
        },
        &|walk| walk.walk(),
    );
    assert!(stop.steps > 10);
    let stopped = server(|_| ());
    assert_eq!(stopped.run(change::stop).ended(), Exit::Done);
    made(
        "start",
        &|| stopped.another(),
        &|machine| change::start(machine, false),
        &|w, case| {
            let wanted = is_whole(w)?.wanted;
            match case.exit {
                Some(Exit::Done | Exit::HalfDone) if wanted != Wanted::Running => {
                    Err("it isn't to run".into())
                }
                _ => Ok(()),
            }
        },
        &|walk| walk.walk(),
    );
}

#[test]
fn a_new_link_never_shuts_out_who_has_one() {
    let private = || {
        server(|w| {
            w.terminal
                .types
                .extend(["yes".to_string(), "yes".to_string()])
        })
    };
    let hidden = private();
    assert_eq!(
        hidden
            .run(|machine| private::command(machine, &Private::On))
            .ended(),
        Exit::Done
    );
    hidden.with(|w| {
        assert_eq!(
            web(w, "https://chat.example.org/healthz").unwrap().code,
            404
        );
        assert_eq!(
            w.terminal.shown,
            [format!("https://chat.example.org/{DOOR}/")]
        );
        assert!(w.started.contains(&"moose-work@backup.service".to_string()));
        w.disk.keep_all();
    });
    made(
        "private new-link",
        &|| hidden.another(),
        &|machine| private::command(machine, &Private::NewLink),
        &|w, case| {
            is_whole(w)?;
            let caddy = &w.docker.of_service(run::WEB).unwrap().settings;
            let doors = [
                &caddy[settings::DOOR],
                caddy
                    .get(settings::DOOR_BEFORE)
                    .unwrap_or(&caddy[settings::DOOR]),
            ];
            if !doors.iter().any(|door| *door == DOOR) {
                return Err("the link people have doesn't work any more".into());
            }
            says(case, doors[0] != DOOR)
        },
        &|walk| walk.walk(),
    );
    // Broken off between its two halves, it goes on with the same link.
    let world = hidden.another();
    assert_eq!(
        world
            .run(|machine| private::command(machine, &Private::NewLink))
            .ended(),
        Exit::Done
    );
    assert_eq!(
        world
            .run(|machine| private::command(machine, &Private::NewLink))
            .ended(),
        Exit::NotDone
    );
    assert_eq!(
        world
            .run(|machine| private::command(machine, &Private::ForgetOld))
            .ended(),
        Exit::Done
    );
    world.with(|w| {
        let caddy = &w.docker.of_service(run::WEB).unwrap().settings;
        assert_ne!(caddy[settings::DOOR], DOOR);
        assert!(!caddy.contains_key(settings::DOOR_BEFORE) && !owner(w).contains(DOOR));
    });
}

fn releases(machine: &Machine) -> Releases<'_> {
    Releases::new(machine, Source::Ours).of_program(NEW)
}

fn update_it(machine: &Machine) -> Exit {
    let talk = Talk::new(machine);
    let told = update::update(
        machine,
        &talk,
        &releases(machine),
        &["update".into()],
        false,
    );
    change::exit(&talk, told)
}

fn is_new(c: &Container) -> bool {
    c.part.image == image_name(NEW)
}

fn update_holds(w: &World, case: &Case, ill: bool) -> Result<(), String> {
    let state = is_whole(w)?;
    let new = w.docker.of_service(run::SERVER).is_some_and(is_new);
    if new && ill {
        return Err("a version that never gets well stayed".into());
    }
    if state.newest_ran != Some(if new { NEW } else { OLD }) || owner(w) != env() {
        return Err(format!("the state doesn't fit: {state:?}"));
    }
    if ill && case.broken.is_none() && state.update_failed != Some(NEW) {
        return Err("it isn't noted as one that failed".into());
    }
    if new && (state.before.is_none() || state.backup.last.is_none()) {
        return Err("there is nothing to go back to".into());
    }
    says(case, new)
}

#[test]
fn an_update_holds_wherever_it_breaks() {
    let walked = made(
        "update",
        &|| server(|_| ()),
        &update_it,
        &|w, case| update_holds(w, case, false),
        &|walk| walk.walk(),
    );
    assert!(walked.steps > 150, "{walked:?}");
}

/// A server from before there was one gets a key for its marks, and keeps it.
#[test]
fn an_update_makes_a_marks_key_where_there_is_none_wherever_it_breaks() {
    let world = server(|_| ());
    set_marks_key(&world, None);
    let before = world.with(|w| owner(w));
    made(
        "update, no marks key",
        &|| world.another(),
        &update_it,
        &|w, case| {
            is_whole(w)?;
            let new = w.docker.of_service(run::SERVER).is_some_and(is_new);
            let now = owner(w);
            let key = now.strip_prefix(&before).unwrap_or("another .env");
            let key = key.strip_prefix("MOOSE_MARKS_KEY=").unwrap_or(key);
            if new != (key.trim_end().len() == 64) || !new && !key.is_empty() {
                return Err("the key isn't that of the version that runs".into());
            }
            says(case, new)
        },
        &|walk| walk.walk(),
    );
}

#[test]
fn a_version_that_never_gets_well_goes_back_wherever_it_breaks() {
    let ill = || server(|w| w.docker.healthy = Arc::new(|c| !is_new(c)));
    made(
        "update, ill",
        &ill,
        &update_it,
        &|w, case| update_holds(w, case, true),
        &|walk| walk.walk(),
    );
}

#[test]
fn a_version_that_runs_and_is_not_reached_goes_back() {
    let world = server(|w| {
        w.web = Arc::new(|w, url| {
            let new = w.docker.of_service(run::SERVER).is_some_and(is_new);
            web(w, url).filter(|_| !new)
        });
    });
    assert_eq!(world.run(update_it).ended(), Exit::NotDone);
    world.with(|w| {
        update_holds(
            w,
            &Case {
                broken: None,
                exit: Some(Exit::NotDone),
            },
            true,
        )
        .unwrap()
    });
}

#[test]
fn while_docker_is_away_a_change_waits_and_then_ends() {
    let world = server(|_| ());
    // Docker goes away as the new server starts.
    let names = world.another();
    let mut steps = Vec::new();
    names.run(|machine| {
        update_it(machine);
        steps = names.steps();
    });
    let at = steps
        .iter()
        .position(|name| name.starts_with("docker up postgres livekit moosed"))
        .unwrap();
    world.break_at(at + 1, Way::StopBefore);
    assert!(matches!(world.run(update_it), End::Died));
    world.with(|w| w.docker.away = true);
    for _ in 0..200 {
        world.with(|w| w.pass(Duration::from_secs(60)));
        world.run(tick::tick).ended();
        world.with(|w| assert_eq!(known(w).change.unwrap().step, Step::Started));
    }
    world.with(|w| assert!(known(w).change.unwrap().tries.unwrap().count < 12));
    world.with(|w| w.docker.away = false);
    for _ in 0..65 {
        world.with(|w| w.pass(Duration::from_secs(60)));
        world.run(tick::tick).ended();
    }
    world.with(|w| {
        update_holds(
            w,
            &Case {
                broken: Some((1, Way::StopBefore)),
                exit: None,
            },
            false,
        )
        .unwrap()
    });
}

#[test]
fn images_that_somebody_cleared_away_are_fetched_anew() {
    let world = server(|w| {
        w.docker.containers.clear();
        w.docker.images.clear();
        for (name, id) in [
            ("postgres:18", "id-pg"),
            ("livekit:1", "id-lk"),
            ("caddy:2", "id-web"),
        ] {
            w.docker.registry.insert(name.into(), id.into());
        }
        // The image on the page is the old one's here.
        w.docker.answers.clear();
        image_says(w, OLD);
    });
    world.run(tick::tick).ended();
    world.with(|w| is_whole(w).unwrap());
}

#[test]
fn what_is_stuck_is_started_again_ever_more_rarely() {
    let world = server(|w| {
        let moosed = w
            .docker
            .containers
            .iter_mut()
            .find(|c| c.part.service == run::SERVER)
            .unwrap();
        (moosed.part.health, moosed.part.failing) = (Some(crate::machine::Health::Ill), 9);
    });
    let started = |w: &World| w.docker.of_service(run::SERVER).unwrap().part.started;
    let before = world.with(|w| started(w));
    world.run(tick::tick).ended();
    assert_eq!(
        world.with(|w| started(w)),
        before,
        "it ran for a moment only"
    );
    world.with(|w| w.pass(Duration::from_secs(700)));
    world.run(tick::tick).ended();
    world.with(|w| {
        assert_ne!(started(w), before);
        assert_eq!(known(w).tries[run::SERVER].count, 1);
        w.pass(Duration::from_secs(700));
    });
    world.run(tick::tick).ended();
    world.with(|w| assert!(known(w).tries.is_empty()));
}

fn night(machine: &Machine) -> Exit {
    let talk = Talk::new(machine);
    change::exit(
        &talk,
        update::night(
            machine,
            &talk,
            &releases(machine),
            &["work".into(), "update".into()],
        ),
    )
}

#[test]
fn a_call_puts_a_new_version_off_for_three_nights_at_most() {
    let world = server(|w| {
        w.docker.answers.push(Arc::new(|args, _| {
            (args.last() == Some(&"in-call")).then(|| Ok(String::new()))
        }));
    });
    let version = |world: &MadeUp| world.with(|w| known(w).newest_ran.unwrap());
    let mut nights = 0;
    for hour in 0..24 * 12 {
        world.with(|w| {
            w.started.clear();
            w.pass(Duration::from_secs(3_600));
        });
        world.run(tick::tick).ended();
        if world.with(|w| w.started.contains(&"moose-work@update.service".into())) {
            world.run(night).ended();
        }
        nights = nights.max(world.with(|w| known(w).nights.put_off));
        if version(&world) == NEW {
            assert!(
                hour > 24 * 5,
                "it waited for three days and three nights: {hour}"
            );
            break;
        }
    }
    assert_eq!((version(&world), nights), (NEW, 3));
    world.with(|w| {
        is_whole(w).unwrap();
        assert!(known(w).say.unwrap().contains("installed at night"));
        assert_eq!(known(w).nights.put_off, 0);
    });
}

#[test]
fn the_new_versions_program_goes_on_with_an_update() {
    let world = server(|w| {
        w.disk.set(
            &Places::default().program(),
            format!("moose-host {OLD}").as_bytes(),
        )
    });
    let old = |machine: &Machine| {
        let talk = Talk::new(machine);
        let releases = Releases::new(machine, Source::Ours).of_program(OLD);
        change::exit(
            &talk,
            update::update(machine, &talk, &releases, &["update".into()], false),
        )
    };
    match world.run(old) {
        End::Became { args, .. } => assert_eq!(args, ["update"]),
        end => panic!("{end:?}"),
    }
    assert_eq!(world.run(update_it).ended(), Exit::Done);
    world.with(|w| {
        update_holds(
            w,
            &Case {
                broken: None,
                exit: Some(Exit::Done),
            },
            false,
        )
        .unwrap()
    });
}

#[test]
fn what_cannot_be_done_now_is_refused_and_changes_nothing() {
    let refused = |world: &MadeUp, command: &dyn Fn(&Machine) -> Exit, said: &str| {
        let before = world.with(|w| (known(w), owner(w)));
        assert_eq!(
            world.run(|machine| command(machine)).ended(),
            Exit::NotDone,
            "{said}"
        );
        world.with(|w| {
            assert!(
                w.terminal.said.iter().any(|line| line.contains(said)),
                "{said}: {:?}",
                w.terminal.said
            );
            assert_eq!((known(w), owner(w)), before);
        });
    };
    let by_hand = server(|w| {
        w.disk.set_with(
            &Places::default().env(),
            (env() + BOTS).as_bytes(),
            Access::SECRET,
        )
    });
    refused(&by_hand, &update_it, "sudo moose start");
    let wrong = server(|w| {
        w.disk.set_with(
            &Places::default().env(),
            env().replace(DOOR, "x").as_bytes(),
            Access::SECRET,
        )
    });
    refused(&wrong, &|machine| change::start(machine, false), "Put back");
    refused(&server(|w| w.disk.full = true), &update_it, "No space left");
    let typed = |machine: &Machine| {
        change::set(
            machine,
            Some(&(settings::NOTICE_URL.into(), Some("https://x".into()))),
        )
    };
    refused(&server(|_| ()), &typed, "asks for it");
    let stopped = server(|_| ());
    stopped.run(change::stop).ended();
    refused(&stopped, &update_it, "sudo moose start");
    assert_eq!(stopped.run(set_bots).ended(), Exit::Done);
    stopped.with(|w| {
        assert_eq!(owner(w), env() + BOTS);
        assert!(!w.docker.containers.iter().any(|c| c.part.running));
    });
    assert!(!backup::is_due(
        &State {
            wanted: Wanted::Moved,
            ..State::default()
        },
        &settings_of(""),
        crate::time::Moment(0)
    ));
}

#[test]
fn a_file_that_an_editor_left_open_is_for_its_owner_alone_after_a_start() {
    let env_path = Places::default().env();
    let world = server(|w| {
        w.disk.remove(&env_path, false).unwrap();
        w.disk
            .set_with(&env_path, (env() + BOTS).as_bytes(), Access::OPEN);
    });
    assert_ne!(world.with(|w| w.disk.look(&env_path).unwrap().mode), 0o600);
    let start = |machine: &Machine| change::start(machine, false);
    assert_eq!(world.run(start).ended(), Exit::Done);
    world.with(|w| {
        is_whole(w).unwrap();
        assert_eq!(owner(w), env() + BOTS);
    });
}

#[test]
fn the_units_are_put_in_place_once() {
    let world = server(|_| ());
    world
        .run(|machine| tick::put_units(machine).unwrap())
        .ended();
    world.with(|w| {
        assert!(w.units["moose-tick.timer"].enabled);
        let service = w
            .disk
            .text(&Places::default().units().join("moose-work@.service"))
            .unwrap();
        assert!(service.contains("moose-host work %i"));
    });
}

/// Docker starts a part that ends again and again, and in between it doesn't
/// run. A stop that passes it over has it come back.
#[test]
fn a_part_that_docker_is_about_to_start_again_is_stopped_too() {
    let world = server(|w| {
        let mut all = w.docker.containers.iter_mut();
        let server = all.find(|c| c.part.service == run::SERVER).unwrap();
        (server.part.running, server.part.returns) = (false, true);
    });
    assert_eq!(world.run(change::stop).ended(), Exit::Done);
    world.with(|w| assert!(!w.docker.containers.iter().any(|c| c.part.is_kept_up())));
}
