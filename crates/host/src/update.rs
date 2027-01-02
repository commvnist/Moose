//! `update`, typed by somebody, and the same at night by itself.

use crate::{
    backup::{self, Depth},
    change::{self, Told},
    fault::{Done, Fault, Kind},
    log,
    machine::{Machine, Secret},
    output::{Exit, Stands, Talk, Trouble},
    release::{self, Release, Releases, Source, Wait},
    run,
    sets::{self, Files, New},
    settings::{self, Settings},
    state::{self, SetNumber, State, Store, Version, What, locks},
    switch::{self, Plan},
    tick,
    time::Moment,
};

/// How many nights in a row a call may put a new version off.
const NIGHTS: u32 = 3;
/// The button in the app that asks for the next version.
const UPDATE: &str = "update";

/// Where this server's versions come from.
fn releases(machine: &Machine) -> Done<Releases<'_>> {
    let settings = backup::settings_now(machine, &state::read(machine)?)?;
    Ok(Releases::new(machine, Source::of(&settings)?))
}

/// `typed` is given to the new version's program, which goes on with it.
pub fn command(machine: &Machine, typed: &[String], newest: bool) -> Exit {
    let talk = Talk::new(machine);
    let run = || -> Told {
        let releases = releases(machine)?;
        update(machine, &talk, &releases, typed, newest)
    };
    change::exit(&talk, run())
}

pub fn update(
    machine: &Machine,
    talk: &Talk,
    releases: &Releases,
    typed: &[String],
    newest: bool,
) -> Told {
    // The program of the new release goes on where the one before it ended.
    if let Some((lock, release)) = releases.taken_over()? {
        let mut store = change::known(machine, talk, &lock)?;
        return install(machine, talk, &lock, &mut store, releases, Some(&release)).map(drop);
    }
    let lock = change::lock(machine, talk, "an update")?;
    let mut store = change::known(machine, talk, &lock)?;
    let (settings, _) = change::ready(machine, store.state())?;
    if let Source::Built(_) = Source::of(&settings)? {
        install(machine, talk, &lock, &mut store, releases, None)?;
        // Of use where the program that they built anew runs this.
        return Ok(releases.put_own()?);
    }
    talk.say("Looking for a new version");
    let release = releases.newest(Some(store.state()), newest)?;
    let set = store.state().current.expect("its settings were read");
    if sets::image(machine, set)? == release::image_name(release.version()) {
        if store.state().held.is_some() {
            store.write(|s| s.held = None)?;
        }
        talk.say(&format!(
            "This server runs {}, and there is no newer version",
            release.version()
        ));
        return Ok(());
    }
    let lock = releases.hand_over(&release, typed, lock)?;
    install(machine, talk, &lock, &mut store, releases, Some(&release)).map(drop)
}

/// From what is fetched and checked to a server that runs it. None: what its
/// owner built.
fn install<'m>(
    machine: &'m Machine,
    talk: &Talk,
    lock: &locks::Lock,
    store: &mut Store<'m>,
    releases: &Releases,
    release: Option<&Release>,
) -> Told<Version> {
    let made = prepare(machine, talk, store, releases, release);
    let (to, version, was, is) = change::prepared(machine, store, made)?;
    let plan = Plan {
        what: What::Update,
        to,
        databases: Some(switch::copied()),
        env: Some((was, is)),
        answered: false,
    };
    if let Some(release) = release {
        store.write(|s| release::taken(s, release))?;
    }
    talk.say(&format!(
        "Changing over to {version}, which takes the server away for a moment"
    ));
    change::told(switch::change(machine, lock, store, &plan)).map_err(|trouble| {
        let wrong = format!("Moose {version}: {}", trouble.wrong);
        Trouble { wrong, ..trouble }
    })?;
    talk.say(&format!("Moose {version} runs now"));
    // The next update puts them in place where this one can't.
    if let Err(fault) = tick::put_units(machine) {
        log::note(machine, &fault.what);
    }
    change::say_https(machine, talk, store.state());
    Ok(version)
}

fn prepare(
    machine: &Machine,
    talk: &Talk,
    store: &mut Store,
    releases: &Releases,
    release: Option<&Release>,
) -> Done<(SetNumber, Version, Secret, Secret)> {
    let (ran, was) = change::ready(machine, store.state())?;
    let is = settings::with_marks_key(machine, &was)?;
    let (files, image, version, back_to) = match release {
        Some(release) => {
            let version = release.version();
            talk.say(&format!("Getting Moose {version}"));
            releases.renew_age(release)?;
            let image = releases.image(release)?;
            let files = Files::of_release(releases, release)?;
            (files, image, version, release.back_to())
        }
        None => {
            let (image, version) = sets::take_build(machine)?;
            (Files::of_build(releases)?, image, version, None)
        }
    };
    if let Some(newest) = store.state().newest_ran.filter(|newest| *newest > version) {
        return Err(Fault::new(
            Kind::Refused,
            format!(
                "{version} is older than {newest}, which ran here, and couldn't read its database"
            ),
        ));
    }
    switch::has_room(machine)?;
    let new = New {
        files: &files,
        env: &is,
        env_before: &was,
        image: &image,
        version,
        back_to,
    };
    let to = set_of(machine, talk, store.state(), &new, &ran)?;
    talk.say("Backing up first");
    backup::take(machine, store, Depth::Through)?;
    Ok((to, version, was, is))
}

/// A set of another version, which can work with the settings as they are.
/// `ran` are those of the set that runs.
pub fn set_of(
    machine: &Machine,
    talk: &Talk,
    state: &State,
    new: &New,
    ran: &Settings,
) -> Done<SetNumber> {
    let texts = new.files.read_by_compose(machine, ran)?;
    // A version may bring settings, and let others go.
    for odd in settings::check(new.env, Some(ran), &texts)? {
        talk.wrong(&odd);
    }
    let to = sets::make(machine, state, new)?;
    sets::ensure_images(machine, state, to)?;
    change::try_settings(machine, to)?;
    Ok(to)
}

// ---- At night ----

/// When in the night before `now` it is time, by the machine's own clock.
fn last_time(machine: &Machine, settings: &Settings) -> Done<Moment> {
    const DAY: i64 = 86_400;
    let now = machine.clock.now();
    let local = now.0 + machine.clock.ahead()?;
    let gone = (local - settings::update_time(settings)).rem_euclid(DAY);
    Ok(Moment(now.0 - gone))
}

/// The first time at or after `from` at which new versions are installed.
pub fn next_time(machine: &Machine, settings: &Settings, from: Moment) -> Done<Moment> {
    let local = from.0 + machine.clock.ahead()?;
    let wait = (settings::update_time(settings) - local).rem_euclid(86_400);
    Ok(Moment(from.0 + wait))
}

/// Whether the run each minute is to start the night's work: once a night, or
/// as soon as the machine runs again, and each minute for three hours while a
/// new version waits for a call to end.
pub fn is_due(machine: &Machine, state: &State, settings: &Settings) -> Done<bool> {
    let Some(last) = state.nights.last else {
        return Ok(false);
    };
    let gone = machine.clock.now().since(last);
    Ok(
        last < last_time(machine, settings)?
            || gone < 0
            || (state.nights.waits && gone < 3 * 3_600),
    )
}

/// `work update`, started by the timer.
pub fn work(machine: &Machine, typed: &[String]) -> Exit {
    let talk = Talk::new(machine);
    let run = || -> Told {
        let releases = releases(machine)?;
        night(machine, &talk, &releases, typed)
    };
    change::exit(&talk, run())
}

pub fn night(machine: &Machine, talk: &Talk, releases: &Releases, typed: &[String]) -> Told {
    if let Some((lock, release)) = releases.taken_over()? {
        let mut store = Store::open(machine, &lock)?;
        return by_itself(machine, talk, &lock, &mut store, releases, &release);
    }
    let Some(lock) = locks::try_take(machine, locks::Which::Changes, "the night's update")? else {
        return Ok(());
    };
    let mut store = Store::open(machine, &lock)?;
    if store.state().change.is_some() {
        return Ok(());
    }
    let settings = backup::settings_now(machine, store.state())?;
    let waits = store.state().nights.waits && !is_new_night(machine, store.state(), &settings)?;
    if !waits {
        let now = machine.clock.now();
        store.write(|s| (s.nights.last, s.nights.waits) = (Some(now), false))?;
        releases.look(&mut store)?;
    } else if is_in_call(machine)? {
        return Ok(());
    }
    let wait = Wait::of(&settings, run::is_asked(machine, UPDATE)?);
    let Some(release) = releases.waited(store.state(), &wait)? else {
        let none = store.state().held.is_some()
            || release::offers(machine, store.state(), &wait)?.is_empty();
        let in_vain = wait.asked && none;
        if in_vain {
            run::forget_button(machine, UPDATE)?;
        }
        let now = machine.clock.now();
        return Ok(store.write(|s| {
            s.nights.waits = false;
            if in_vain {
                s.nights.asked_nothing = Some(now);
            }
        })?);
    };
    if let Err(fault) = change::ready(machine, store.state()) {
        let what = format!("{} wasn't installed: {}", release.version(), fault.what);
        let now = machine.clock.now();
        return Ok(store.write(|s| {
            s.say = Some(what);
            s.nights.stuck = s.nights.stuck.or(Some(now));
        })?);
    }
    if !waits && store.state().nights.put_off < NIGHTS && is_in_call(machine)? {
        log::note(machine, "People are in a call, so the new version waits");
        return Ok(store.write(|s| {
            s.nights.waits = true;
            s.nights.put_off += 1;
        })?);
    }
    let lock = releases.hand_over(&release, typed, lock)?;
    by_itself(machine, talk, &lock, &mut store, releases, &release)
}

fn is_new_night(machine: &Machine, state: &State, settings: &Settings) -> Done<bool> {
    let last = last_time(machine, settings)?;
    Ok(state.nights.last.is_none_or(|before| before < last))
}

fn by_itself<'m>(
    machine: &'m Machine,
    talk: &Talk,
    lock: &locks::Lock,
    store: &mut Store<'m>,
    releases: &Releases,
    release: &Release,
) -> Told {
    let version = release.version();
    let installed = install(machine, talk, lock, store, releases, Some(release));
    let say = match &installed {
        Ok(_) => format!("Moose {version} was installed at night"),
        Err(trouble) => format!(
            "Moose {version} wasn't installed at night: {}",
            trouble.wrong
        ),
    };
    let open = matches!(&installed, Err(trouble) if trouble.server == Stands::HalfDone);
    if !open {
        // The button was for this night.
        let now = machine.clock.now();
        let noted = run::forget_button(machine, UPDATE).and(store.write(|s| {
            s.say = Some(say);
            (s.nights.waits, s.nights.put_off) = (false, 0);
            s.nights.asked_nothing = None;
            let tried = installed.is_ok() || s.update_failed >= Some(version);
            s.nights.stuck = if tried {
                None
            } else {
                s.nights.stuck.or(Some(now))
            };
        }));
        if let Err(fault) = noted {
            log::note(machine, &fault.what);
        }
    }
    installed.map(drop)
}

/// The server says so by how `moosed in-call` ends. One that can't say puts
/// nothing off.
fn is_in_call(machine: &Machine) -> Done<bool> {
    let parts = machine.docker.parts()?;
    let Some(server) = run::part(&parts, run::SERVER).filter(|part| part.running) else {
        return Ok(false);
    };
    match machine
        .docker
        .exec(&server.id, &["moosed", "in-call"], b"", 1_000)
    {
        Ok(_) => Ok(true),
        Err(fault) if matches!(fault.kind, Kind::Stopped | Kind::Away) => Err(fault),
        Err(_) => Ok(false),
    }
}
