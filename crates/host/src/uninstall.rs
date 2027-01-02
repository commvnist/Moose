//! `uninstall`: the server stops and no longer starts with the machine; its data
//! stays. With `--delete-data` all of it goes for good, and once that is written
//! down nothing takes it back: what is cut off, the run each minute ends.

use crate::{
    backup,
    change::{self, Told},
    copies,
    fault::{Done, Fault, Kind},
    install, log,
    machine::{Form, Machine, PROJECT, beside},
    output::{Exit, Stands, Talk, Trouble},
    run, sets, settings,
    state::{self, Store, Wanted, locks},
    switch, tick,
};

const AGAIN: &str = "Type the same again to finish";

pub fn command(machine: &Machine, delete_data: bool) -> Exit {
    let talk = Talk::new(machine);
    change::exit(&talk, uninstall(machine, &talk, delete_data))
}

fn uninstall(machine: &Machine, talk: &Talk, delete_data: bool) -> Told {
    let state = state::read(machine)?;
    if state.good.is_some() && state.wanted != Wanted::Gone {
        let settings = backup::settings_now(machine, &state)?;
        confirm(
            machine,
            talk,
            settings::get(&settings, settings::DOMAIN),
            delete_data,
        )?;
    }
    let lock = change::lock(machine, talk, "an uninstall")?;
    let mut store = Store::open(machine, &lock)?;
    machine.stop.check()?;
    // Going on is the only way on from here, and another Ctrl-C doesn't help.
    let _hold = machine.stop.hold();
    let halted = |fault: Fault| Trouble::new(fault.what, Stands::HalfDone).to_do(AGAIN);
    if store.state().good.is_none() && store.state().wanted != Wanted::Gone {
        // An install that was cut off has nothing that anybody could miss.
        install::unmake(machine, &mut store).map_err(halted)?;
        store.write(|s| s.wanted = Wanted::Gone)?;
    }
    if delete_data || store.state().wanted == Wanted::Gone {
        // In both places: neither may say any more that it is to run.
        let noted = store.write(|s| s.wanted = Wanted::Gone);
        if let Err(fault) = noted {
            // Whether it got there is read again, not guessed.
            store = Store::open(machine, &lock).map_err(halted)?;
            if store.state().wanted != Wanted::Gone {
                return Err(fault.into());
            }
        }
        store.write(|s| s.wanted = Wanted::Gone).map_err(halted)?;
        talk.say("Deleting the server");
        delete(machine, &mut store).map_err(halted)?;
        leave(machine, lock).map_err(halted)?;
        talk.say("Everything of the server is deleted from this machine.");
        return Ok(());
    }
    stop(machine, talk, &mut store).map_err(halted)?;
    talk.say(&format!(
        "The server is stopped, and doesn't start with this machine any more. Its data is still here: {} and Docker's volumes.\n\
         To start it again: sudo {program} start\n\
         To delete all of it for good: sudo {program} uninstall --delete-data",
        machine.places.home.display(),
        program = machine.places.program().display()
    ));
    Ok(())
}

fn confirm(machine: &Machine, talk: &Talk, domain: &str, delete_data: bool) -> Done {
    if delete_data {
        talk.say(&format!(
            "This deletes the server {domain} for good: every account, message and file, its settings, and its backups in {}. Nothing brings that back.",
            machine.places.backups().display()
        ));
        if copies::place(machine).ok().flatten().is_some() {
            talk.say("The copies of its backups on the other machine stay, and no more are made.");
        }
    } else {
        talk.say(&format!(
            "This stops the server {domain}, and nobody reaches it any more. Its data stays."
        ));
    }
    let typed = machine
        .terminal
        .ask(&format!("To go on, type {domain}:"))?
        .ok_or_else(|| Fault::failed("This needs an answer typed at a terminal"))?;
    if typed.trim() == domain {
        Ok(())
    } else {
        Err(Fault::failed(format!("That isn't {domain}")))
    }
}

fn stop(machine: &Machine, talk: &Talk, store: &mut Store) -> Done {
    store.write(|s| {
        if s.wanted == Wanted::Running {
            s.wanted = Wanted::Stopped;
        }
    })?;
    talk.say("Stopping the server");
    if store.state().change.is_some() {
        switch::settle(machine, store)?;
    }
    run::stop(machine, true)?;
    machine.docker.down()?;
    unhook(machine)
}

/// The units, and the command that people type.
pub fn unhook(machine: &Machine) -> Done {
    tick::remove_units(machine)?;
    let command = machine.places.command();
    let look = machine.files.look(&command)?;
    if look.is_some_and(|look| look.form == Form::Link)
        && machine.files.read_link(&command)? == machine.places.program()
    {
        machine.files.remove(&command)?;
    }
    machine.files.remove(&beside(&command))
}

/// All but this program and what it knows, which says until the end that the
/// rest is to go. Can be done again.
pub fn delete(machine: &Machine, store: &mut Store) -> Done {
    let (docker, files, places) = (&machine.docker, &machine.files, &machine.places);
    docker.down()?;
    let volumes = docker.volumes()?;
    for volume in volumes.iter().filter(|name| sets::is_our_volume(name)) {
        docker.remove_volume(volume)?;
    }
    // The images of other makers, as far as the files still say which.
    let others = sets::project(machine, &places.current())
        .and_then(|project| docker.plan(&project))
        .unwrap_or_default();
    for planned in others {
        if let Err(fault) = docker.remove_image(&planned.image)
            && matches!(fault.kind, Kind::Away | Kind::Stopped)
        {
            return Err(fault);
        }
    }
    for name in files.list(&places.home)? {
        let path = places.home.join(&name);
        if [places.host(), places.bin(), places.sets()].contains(&path) {
            continue;
        }
        match files.look(&path)? {
            Some(look) if look.form == Form::Folder => files.remove_all(&path)?,
            _ => files.remove(&path)?,
        }
    }
    files.flush(&places.home)?;
    store.write(|s| {
        *s = state::State {
            wanted: Wanted::Gone,
            ..Default::default()
        }
    })?;
    if files.look(&places.sets())?.is_none() {
        return Ok(());
    }
    sets::clear(machine, store.state())?;
    files.remove_all(&places.sets())
}

/// The last of it: this program, and what it knows.
pub fn leave(machine: &Machine, lock: locks::Lock) -> Done {
    unhook(machine)?;
    let (files, places) = (&machine.files, &machine.places);
    files.remove_all(&places.bin())?;
    files.remove_all(&places.host())?;
    drop(lock);
    // Whatever else somebody put there is theirs.
    if files.list(&places.home)?.is_empty() {
        files.remove(&places.home)?;
    }
    Ok(())
}

/// For the run each minute, with what its owner asked to delete.
pub fn go_on(machine: &Machine, mut store: Store, lock: locks::Lock) -> Done {
    log::note(machine, &format!("Going on with deleting {PROJECT}"));
    delete(machine, &mut store)?;
    leave(machine, lock)
}
