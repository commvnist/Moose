//! Going back to the version before: with today's messages and settings, or
//! with a backup of it. Either way the server stays on that version until
//! `update --newest`. This program itself never goes back.

use crate::{
    backup::{self, Depth},
    change::{self, Told},
    fault::{Done, Fault, Kind},
    key,
    machine::{Machine, Secret},
    output::{Exit, Talk, Trouble},
    release::{Releases, Source},
    restore::{self, Target},
    sets::{self, Files, New},
    settings::Settings,
    state::{SetNumber, State, Store, Version, What},
    switch::{self, Plan},
    update,
    words::Which,
};

pub fn command(machine: &Machine, with_data: Option<&Which>) -> Exit {
    let talk = Talk::new(machine);
    let told = match with_data {
        None => keeping_data(machine, &talk),
        Some(which) => with_backup(machine, &talk, which),
    };
    change::exit(&talk, told)
}

/// The version that runs, and the set of an older one that ran before it.
fn versions(machine: &Machine, state: &State) -> Done<(Version, Option<(SetNumber, Version)>)> {
    let set = state
        .current
        .ok_or_else(|| Fault::new(Kind::Gone, "No server runs here yet"))?;
    let runs = sets::version(machine, set)?;
    let before = match state.before {
        Some(before) => Some((before, sets::version(machine, before)?)),
        None => None,
    };
    Ok((runs, before.filter(|(_, version)| *version < runs)))
}

// ---- With today's messages ----

fn keeping_data(machine: &Machine, talk: &Talk) -> Told {
    let lock = change::lock(machine, talk, "a rollback")?;
    let mut store = change::known(machine, talk, &lock)?;
    let (runs, before) = versions(machine, store.state())?;
    let (before, version) = before.ok_or_else(|| {
        Trouble::as_before("No version from before this one is left here to go back to")
            .to_do("To go back to a backup of one, with its messages: sudo moose rollback --with-data <backup>")
    })?;
    let set = store.state().current.expect("its version was read");
    if sets::back_to(machine, set)?.is_some_and(|lowest| version < lowest) {
        return Err(Trouble::as_before(format!(
            "Moose {version} can't use what {runs} made of the database"
        ))
        .to_do("To go back to its last backup, without what was written since: sudo moose rollback --with-data"));
    }
    let made = prepare(machine, talk, &mut store, before, version);
    let (to, env) = change::prepared(machine, &store, made)?;
    let plan = Plan {
        what: What::Rollback,
        to,
        databases: Some(switch::copied()),
        env: Some((env.clone(), env)),
        answered: false,
    };
    talk.say(&format!(
        "Going back from {runs} to {version}, which takes the server away for a moment"
    ));
    change::told(switch::change(machine, &lock, &mut store, &plan))?;
    talk.say(&format!(
        "Moose {version} runs again, with messages and settings as they are now. It stays until: sudo moose update --newest"
    ));
    change::say_https(machine, talk, store.state());
    Ok(())
}

fn prepare(
    machine: &Machine,
    talk: &Talk,
    store: &mut Store,
    before: SetNumber,
    version: Version,
) -> Done<(SetNumber, Secret)> {
    let (ran, env) = change::ready(machine, store.state())?;
    switch::has_room(machine)?;
    sets::ensure_images(machine, store.state(), before)?;
    let target = of_set(machine, before, version)?;
    let new = New {
        files: &target.files,
        env: &env,
        env_before: &env,
        image: &target.image,
        version,
        back_to: target.back_to,
    };
    let to = update::set_of(machine, talk, store.state(), &new, &ran)?;
    talk.say("Backing up first");
    backup::take(machine, store, Depth::Through)?;
    Ok((to, env))
}

fn of_set(machine: &Machine, set: SetNumber, version: Version) -> Done<Target> {
    Ok(Target {
        files: Files::of_set(machine, set)?,
        image: sets::image(machine, set)?,
        version,
        back_to: sets::back_to(machine, set)?,
    })
}

// ---- With the messages of a backup ----

fn with_backup(machine: &Machine, talk: &Talk, which: &Which) -> Told {
    let state = crate::state::read(machine)?;
    let (runs, _) = versions(machine, &state)?;
    let folder = match which {
        Which::Latest => last_of_older(machine, runs)?,
        which => restore::find(machine, which)?,
    };
    let given = restore::open(machine, talk, &folder, None)?;
    let version = given.backup.manifest.version;
    let lock = change::lock(machine, talk, "a rollback")?;
    let mut store = change::known(machine, talk, &lock)?;
    let (runs, before) = versions(machine, store.state())?;
    if version >= runs {
        return Err(Trouble::as_before(format!(
            "That backup is of Moose {version}, and {runs} runs here, so there is no version to go back to"
        ))
        .to_do(format!("To put it back: sudo moose restore {}", given.backup.name)));
    }
    let (ran, _) = change::ready(machine, store.state())?;
    let target = match before.filter(|(_, before)| *before == version) {
        Some((set, _)) => {
            sets::ensure_images(machine, store.state(), set)?;
            of_set(machine, set, version)
        }
        None => of_release(machine, talk, store.state(), &ran, version),
    };
    let target = change::prepared(machine, &store, target)?;
    talk.say(&format!(
        "Going back from {runs} to {version}, with the messages and accounts of then"
    ));
    restore::put_back(machine, talk, &lock, &mut store, &given, Some(target))
}

/// The newest whole backup of a version before this one.
fn last_of_older(machine: &Machine, runs: Version) -> Done<std::path::PathBuf> {
    let all = backup::all(machine, &key::read(machine)?)?.whole;
    let last = all
        .into_iter()
        .rev()
        .find(|backup| backup.manifest.version < runs);
    last.map(|backup| backup.folder).ok_or_else(|| {
        Fault::new(
            Kind::Gone,
            format!("There is no backup here of a version before {runs}"),
        )
    })
}

/// One that ran here longer ago comes from where releases are.
fn of_release(
    machine: &Machine,
    talk: &Talk,
    state: &State,
    ran: &Settings,
    version: Version,
) -> Done<Target> {
    talk.say(&format!("Getting Moose {version}"));
    let releases = Releases::new(machine, Source::of(ran)?);
    let release = releases.to_go_back(state, version)?;
    Ok(Target {
        files: Files::of_release(&releases, &release)?,
        image: releases.image(&release)?,
        version,
        back_to: release.back_to(),
    })
}
