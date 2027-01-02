//! What the commands that change the server have in common, and those for its
//! settings: `start`, `stop` and `set`.

use crate::{
    backup,
    fault::{Done, Fault, Kind},
    install, log,
    machine::{Access, Machine, Secret, settings_in},
    output::{Exit, Stands, Talk, Trouble},
    run,
    sets::{self, Files, New},
    settings::{self, Settings},
    state::{State, Store, Wanted, What, locks},
    switch::{self, Ended, Plan},
    tick,
};

pub type Told<T = ()> = Result<T, Trouble>;

/// The unit in which the timer's long work runs.
pub fn unit(work: &str) -> String {
    format!("moose-work@{work}.service")
}

impl From<Fault> for Trouble {
    fn from(fault: Fault) -> Trouble {
        let trouble = Trouble::as_before(fault.what);
        match fault.kind {
            Kind::Away => trouble.to_do("To see why: sudo moose doctor"),
            _ => trouble,
        }
    }
}

/// The number to end with, once its trouble was told.
pub fn exit(talk: &Talk, told: Told) -> Exit {
    match told {
        Ok(()) => Exit::Done,
        Err(trouble) => talk.trouble(&trouble),
    }
}

/// The lock, for what somebody typed. A backup that the timer started is broken
/// off for them: it is made again soon.
pub fn lock(machine: &Machine, talk: &Talk, what: &str) -> Done<locks::Lock> {
    if let Some(lock) = locks::try_take(machine, locks::Which::Changes, what)? {
        return Ok(lock);
    }
    let backup = unit("backup");
    if machine.units.state(&backup)?.active {
        talk.say("Breaking off the backup that is being made");
        machine.units.stop(&backup)?;
    }
    locks::take(
        machine,
        locks::Which::Changes,
        what,
        locks::PATIENCE,
        &mut |who| talk.say(&format!("Waiting for {who} to end")),
    )
}

/// What is known of the server, with no change open: one that was cut off is
/// ended first.
pub fn known<'m>(machine: &'m Machine, talk: &Talk, lock: &locks::Lock) -> Told<Store<'m>> {
    let mut store = Store::open(machine, lock)?;
    if store.state().change.is_some() {
        talk.say("Ending a change that was cut off before");
        let _hold = machine.stop.hold();
        if let Err(fault) = switch::settle(machine, &mut store) {
            return Err(Trouble::new(fault.what, Stands::HalfDone));
        }
    }
    machine.stop.check()?;
    Ok(store)
}

/// The owner's `.env`, which is for them alone to read after this, whatever the
/// editor they used made of it.
pub fn env(machine: &Machine) -> Done<Secret> {
    let path = machine.places.env();
    let Some(text) = settings::read(machine)? else {
        return Err(Fault::new(
            Kind::Gone,
            format!(
                "{} is gone, and nothing changes without it. What it was is in {}",
                path.display(),
                machine.places.current().join(".env").display()
            ),
        ));
    };
    let look = machine.files.look(&path)?;
    if look.is_some_and(|look| look.mode & 0o077 != 0) {
        machine.put(&path, text.as_bytes(), Access::SECRET)?;
    }
    Ok(text)
}

/// The settings of the set that runs, and the owner's `.env` with nothing in it
/// that doesn't count yet. Only of a server that is to run.
pub fn ready(machine: &Machine, state: &State) -> Done<(Settings, Secret)> {
    match state.wanted {
        Wanted::Running => {}
        Wanted::Moved => {
            return Err(Fault::failed(
                "This server went on to another machine. Only if it never ran there, first: sudo moose start --not-moved",
            ));
        }
        _ => {
            return Err(Fault::failed(
                "The server is stopped. First: sudo moose start",
            ));
        }
    }
    let (env, runs) = (env(machine)?, set_env(machine, state)?);
    if !settings::is_same(&env, &runs) {
        return Err(Fault::failed(
            ".env was changed by hand, and that doesn't count yet. First: sudo moose start",
        ));
    }
    Ok((settings_in(&runs), env))
}

fn set_env(machine: &Machine, state: &State) -> Done<Secret> {
    let set = state
        .current
        .ok_or_else(|| Fault::new(Kind::Gone, "No server runs here yet"))?;
    sets::env(machine, set)
}

/// Before a change is begun: what was prepared goes again after a fault.
pub fn prepared<T>(machine: &Machine, store: &Store, made: Done<T>) -> Done<T> {
    let made = made.and_then(|made| machine.stop.check().map(|()| made));
    if made.is_err() {
        let _hold = machine.stop.hold();
        if let Err(fault) = sets::clear(machine, store.state()) {
            log::note(machine, &fault.what);
        }
    }
    made
}

/// Asks the new server itself whether it can work with its settings.
pub fn try_settings(machine: &Machine, set: crate::state::SetNumber) -> Done {
    let project = sets::project(machine, &machine.places.set(set))?;
    machine
        .docker
        .run_service(&project, run::SERVER, &["check-config"], 10_000)
        .map(drop)
        .map_err(|fault| {
            let settings = sets::env(machine, set).map(|env| settings_in(&env));
            Fault {
                what: settings::hide(&fault.what, &settings.unwrap_or_default()),
                ..fault
            }
        })
}

/// How a change ended, as whoever asked for it is told.
pub fn told(ended: Ended) -> Told {
    match ended {
        Ended::New => Ok(()),
        Ended::Back(fault) if fault.is(Kind::Stopped) => {
            Err(Trouble::as_before("It was broken off, and went back"))
        }
        Ended::Back(fault) => Err(Trouble::as_before(format!(
            "It didn't work, and went back: {}",
            fault.what
        ))),
        Ended::Open(fault) => Err(Trouble::new(fault.what, Stands::HalfDone)),
    }
}

// ---- Settings ----

/// Has the server run with another `.env`. `was` is how it was read, `is` what
/// it is to be; the same where its owner changed it by hand. Starts one that is
/// stopped, once it is known that it can work. `links`: this changes the links
/// of a private server on purpose.
pub fn change_settings<'m>(
    machine: &'m Machine,
    talk: &Talk,
    lock: &locks::Lock,
    store: &mut Store<'m>,
    (was, is): (Secret, Secret),
    links: bool,
) -> Told {
    let made = prepare(machine, talk, store.state(), &was, &is, links);
    let to = prepared(machine, store, made)?;
    if store.state().wanted != Wanted::Running {
        to_run(store)?;
    }
    let plan = Plan {
        what: What::Settings,
        to,
        databases: None,
        env: Some((was, is)),
        answered: false,
    };
    talk.say("Changing the settings, which takes the server away for some seconds");
    told(switch::change(machine, lock, store, &plan)).map_err(|trouble| {
        let failed = machine.places.env_failed();
        let tried = plan.env.as_ref().map_or("", |(_, is)| is.as_str());
        match machine.read_text(&failed, 1 << 20) {
            Ok(Some(text)) if settings::is_same(&text, tried) => {
                trouble.to_do(format!("What was tried is in {}", failed.display()))
            }
            _ => trouble,
        }
    })
}

fn prepare(
    machine: &Machine,
    talk: &Talk,
    state: &State,
    was: &str,
    is: &str,
    links: bool,
) -> Done<crate::state::SetNumber> {
    let set = state
        .current
        .ok_or_else(|| Fault::new(Kind::Gone, "No server runs here yet"))?;
    let runs = sets::env(machine, set)?;
    let files = Files::of_set(machine, set)?;
    check(machine, talk, &files, is, &settings_in(&runs), links)?;
    let new = New {
        files: &files,
        env: is,
        env_before: if settings::is_same(was, is) {
            settings::owners(&runs)
        } else {
            was
        },
        image: &sets::image(machine, set)?,
        version: sets::version(machine, set)?,
        back_to: sets::back_to(machine, set)?,
    };
    // Its image may have gone from Docker, and the new set needs the same.
    sets::ensure_images(machine, state, set)?;
    let to = sets::make(machine, state, &new)?;
    sets::ensure_images(machine, state, to)?;
    try_settings(machine, to)?;
    Ok(to)
}

fn check(
    machine: &Machine,
    talk: &Talk,
    files: &Files,
    is: &str,
    ran: &Settings,
    links: bool,
) -> Done {
    let new = settings_in(is);
    let mut ran = ran.clone();
    if links {
        for name in [settings::DOOR, settings::DOOR_BEFORE] {
            ran.insert(name.into(), Secret::new(settings::get(&new, name).into()));
        }
    }
    let texts = files.read_by_compose(machine, &new)?;
    for odd in settings::check(is, Some(&ran), &texts)? {
        talk.wrong(&odd);
    }
    Ok(())
}

/// `set`, `set NAME=value`, and `set MOOSE_NOTICE_URL`, which asks for it.
pub fn set(machine: &Machine, change: Option<&(String, Option<String>)>) -> Exit {
    let talk = Talk::new(machine);
    let Some((name, value)) = change else {
        let list = crate::state::read(machine).and_then(|state| set_env(machine, &state));
        return exit(
            &talk,
            list.map(|env| talk.say(&settings::list(&settings_in(&env))))
                .map_err(Trouble::from),
        );
    };
    let value = match value {
        Some(value) => Ok(Secret::new(value.clone())),
        None => ask_for(machine, name),
    };
    let asked = value.and_then(|value| match settings::changeable(name, &value) {
        Ok(name) => Ok((name, value)),
        Err(why) => Err(Fault::failed(why)),
    });
    let (name, value) = match asked {
        Ok(asked) => asked,
        Err(fault) => return talk.trouble(&Trouble::as_before(fault.what)),
    };
    if name == settings::NOTICE_URL
        && change.is_some_and(|(_, typed)| typed.as_deref().is_some_and(|typed| !typed.is_empty()))
    {
        return talk.trouble(&Trouble::as_before(format!(
            "Whoever knows that address can read what is sent there, and others on this machine can see what is typed here. Use: sudo moose set {name}, which asks for it"
        )));
    }
    exit(&talk, set_one(machine, &talk, name, &value))
}

fn ask_for(machine: &Machine, name: &str) -> Done<Secret> {
    let typed = machine.terminal.ask_secret(&format!("{name}:"))?;
    typed
        .map(|typed| Secret::new(typed.trim().to_string()))
        .filter(|typed| !typed.is_empty())
        .ok_or_else(|| Fault::failed("This needs an answer typed at a terminal"))
}

fn set_one(machine: &Machine, talk: &Talk, name: &'static str, value: &str) -> Told {
    let lock = lock(machine, talk, "a change of settings")?;
    let mut store = known(machine, talk, &lock)?;
    let was = env(machine)?;
    let is = settings::with(
        &was,
        &[(name, Some(value).filter(|value| !value.is_empty()))],
    );
    let runs = set_env(machine, store.state())?;
    if store.state().wanted != Wanted::Running {
        // Nothing runs that could show whether it works, so only the file changes.
        let set = store.state().current.expect("its .env was read");
        let files = Files::of_set(machine, set)?;
        check(machine, talk, &files, &is, &settings_in(&runs), false)?;
        machine.put(&machine.places.env(), is.as_bytes(), Access::SECRET)?;
        talk.say(&format!(
            "{name} is changed, and counts from the next: sudo moose start"
        ));
        return Ok(());
    }
    if settings::is_same(&was, &is) && settings::is_same(&is, &runs) {
        talk.say(&format!("{name} is so already"));
        return Ok(());
    }
    if !settings::is_same(&was, &runs) {
        talk.say("What was changed in .env by hand counts from now on too");
    }
    change_settings(machine, talk, &lock, &mut store, (was, is), false)?;
    talk.say(&format!("{name} is changed, and the server runs with it"));
    Ok(())
}

// ---- start and stop ----

pub fn start(machine: &Machine, though_moved: bool) -> Exit {
    let talk = Talk::new(machine);
    exit(&talk, start_it(machine, &talk, though_moved))
}

fn start_it(machine: &Machine, talk: &Talk, though_moved: bool) -> Told {
    let lock = lock(machine, talk, "a start")?;
    let mut store = known(machine, talk, &lock)?;
    if store.state().wanted == Wanted::Moved {
        if !though_moved {
            return Err(Trouble::new(
                "This server went on to another machine, and two of it would damage people's conversations",
                Stands::Stopped,
            )
            .to_do("Only if it never ran there: sudo moose start --not-moved"));
        }
        agree(
            machine,
            "If it runs on another machine too, people's conversations are damaged for good. Is it stopped there, and stays so?",
        )
        .map_err(|fault| Trouble::new(fault.what, Stands::Stopped))?;
    }
    if store.state().wanted == Wanted::Gone {
        return Err(Trouble::new(
            "The server is being deleted",
            Stands::HalfDone,
        ));
    }
    let (env, runs) = (env(machine)?, set_env(machine, store.state())?);
    // An uninstall took them away.
    tick::put_units(machine)?;
    install::put_command(machine)?;
    let by_hand = !settings::is_same(&env, &runs);
    if by_hand {
        talk.say("Starting the server with what was changed in .env");
        change_settings(machine, talk, &lock, &mut store, (env.clone(), env), false)?;
    } else {
        talk.say("Starting the server");
        to_run(&mut store)?;
        let started = start_current(machine, store.state());
        started.map_err(|fault| {
            Trouble::new(fault.what, Stands::HalfDone).to_do("To see why: sudo moose doctor")
        })?;
    }
    say_https(machine, talk, store.state());
    Ok(())
}

/// From now on the run each minute has it run.
fn to_run(store: &mut Store) -> Done {
    store.write(|s| {
        s.wanted = Wanted::Running;
        s.backup.at_rest = false;
        // Whoever starts it by hand doesn't wait for the next try.
        s.tries.clear();
    })
}

/// Starts the set that is current, and waits until it is well.
pub fn start_current(machine: &Machine, state: &State) -> Done {
    let set = state.current.expect("its .env was read");
    sets::ensure_images(machine, state, set)?;
    let project = sets::project(machine, &machine.places.current())?;
    let settings = backup::settings_now(machine, state)?;
    run::up(machine, &project, &settings).map_err(|fault| Fault {
        what: match run::why_not(machine, &settings) {
            Some(why) => format!("{}. Its log says: {why}", fault.what),
            None => fault.what,
        },
        ..fault
    })
}

/// Says that it runs, and whether people can reach it. What can't be found out
/// takes nothing back.
pub fn say_https(machine: &Machine, talk: &Talk, state: &State) {
    let found = backup::settings_now(machine, state).and_then(|settings| {
        let found = run::wait_https(machine, &settings, switch::HTTPS)?;
        Ok(run::https_words(found, &settings))
    });
    match found {
        Ok(words) => talk.say(&format!("The server runs. {words}")),
        Err(fault) => {
            log::note(machine, &fault.what);
            talk.say("The server runs");
        }
    }
}

/// Asks somebody at the terminal, and goes on only with a yes.
pub fn agree(machine: &Machine, question: &str) -> Done {
    match machine.terminal.ask(&format!("{question} Type yes:"))? {
        Some(typed) if typed.trim() == "yes" => Ok(()),
        Some(_) => Err(Fault::new(Kind::Refused, "Not done")),
        None => Err(Fault::new(
            Kind::Refused,
            "This needs an answer typed at a terminal",
        )),
    }
}

pub fn stop(machine: &Machine) -> Exit {
    let talk = Talk::new(machine);
    exit(&talk, stop_it(machine, &talk))
}

fn stop_it(machine: &Machine, talk: &Talk) -> Told {
    let lock = lock(machine, talk, "a stop")?;
    let mut store = Store::open(machine, &lock)?;
    let _hold = machine.stop.hold();
    store.write(|s| {
        if s.wanted == Wanted::Running {
            s.wanted = Wanted::Stopped;
        }
    })?;
    talk.say("Stopping the server");
    let settled = match store.state().change {
        Some(_) => switch::settle(machine, &mut store).map(drop),
        None => Ok(()),
    };
    // Also where that one can't be ended now.
    let stopped = run::stop(machine, true);
    settled
        .and(stopped)
        .map_err(|fault| Trouble::new(fault.what, Stands::HalfDone))?;
    talk.say("The server is stopped, and stays so until: sudo moose start");
    Ok(())
}
