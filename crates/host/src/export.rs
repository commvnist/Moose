//! Going on with the server on another machine: `export` writes all of it as
//! one encrypted stream, and `import` puts that in the place of a server that
//! is installed there, or installs one with it ([`install`]).
//!
//! Two servers that are open with the same people would damage conversations for
//! good. So an export first stops this one, and lets go of what makes the
//! stream whole only once it is written down that this server moved. Until
//! then nobody can import it: age opens what came so far, piece by piece, and
//! [`unpack`] refuses a stream without its end. So this server starts again by
//! itself; from then on it starts only by `start --not-moved`.
//!
//! What is in the stream is a backup, made for it and read back, with the
//! members' files that it names: a tar, encrypted for the key that opens this
//! server's backups.

use crate::{
    backup::{self, Backup, Depth, PART},
    change::{self, Told},
    fault::{Done, Fault, Kind},
    install, keep,
    key::{self, Opener},
    log,
    machine::{Access, Machine},
    output::{Exit, Stands, Talk, Trouble},
    pipe::Out,
    restore::{self, Given},
    run, sets,
    settings::{self, Settings},
    state::{Store, Wanted},
    words::{Here, Source},
};
use std::path::{Path, PathBuf};

const NOT_MOVED: &str = "sudo moose start --not-moved";
/// What a file is called until the server is closed.
const HALF: &str = ".half-export";
/// What the server says of where it goes holds its owners' accounts.
const MOST_WHERE: usize = 8 << 20;
/// Stays free where the file goes.
const SPARE: u64 = 1 << 30;

// ---- export ----

pub fn command(machine: &Machine, to: &Source, here: Here) -> Exit {
    let talk = match to {
        Source::Dash => Talk::aside(machine),
        Source::File(_) => Talk::new(machine),
    };
    change::exit(&talk, export(machine, &talk, to, here))
}

/// All of it is written, and nobody can open it or find it yet.
enum Written {
    /// Lacks its end, without which no import takes it.
    Stream(Box<dyn Out>),
    /// Whole, under another name.
    File { half: PathBuf, path: PathBuf },
}

fn half_of(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(HALF);
    path.with_file_name(name)
}

fn export(machine: &Machine, talk: &Talk, to: &Source, here: Here) -> Told {
    match to {
        Source::Dash if machine.terminal.is_screen() => {
            return Err(
                Trouble::as_before("That would write all of it on the screen")
                    .to_do("Into a file: sudo moose export moose.age"),
            );
        }
        Source::File(path) if machine.files.look(path)?.is_some() => {
            return Err(Trouble::as_before(format!(
                "{} is there already, and nothing is written over it",
                path.display()
            )));
        }
        _ => {}
    }
    // Over ssh, in a pipe, nobody can be asked.
    if here == Here::Ask && !machine.terminal.is_there() {
        return Err(Trouble::as_before(
            "This closes the server here, and nobody is at a terminal to say yes",
        )
        .to_do("To close it without being asked: sudo moose export --close -"));
    }
    let lock = change::lock(machine, talk, "an export")?;
    let mut store = change::known(machine, talk, &lock)?;
    let (ran, _) = change::ready(machine, store.state())?;
    let domain = settings::get(&ran, settings::DOMAIN).to_string();
    if here == Here::Ask {
        change::agree(
            machine,
            &format!(
                "This closes {domain} on this machine, and it stays closed. It goes on where you import it. Close it?"
            ),
        )?;
    }
    let keep_running = here == Here::KeepRunning;
    let mut stopped = false;
    let written = write(machine, talk, &mut store, to, keep_running, &mut stopped);
    let written = written.and_then(|written| machine.stop.check().map(|()| written));
    sweep(machine);
    let written = match written {
        Ok(written) => written,
        Err(fault) => return Err(open_again(machine, &mut store, to, stopped, fault)),
    };
    if !keep_running && let Err(fault) = store.write(|s| s.wanted = Wanted::Moved) {
        drop(written);
        return Err(open_again(machine, &mut store, to, true, fault));
    }
    if let Err(fault) = let_go(machine, written) {
        if keep_running || matches!(to, Source::File(_)) {
            return Err(open_again(machine, &mut store, to, stopped, fault));
        }
        // The end of it may have got there all the same.
        close(machine, &ran);
        return Err(Trouble::new(
            format!(
                "{domain} is closed here, and it isn't sure that all of it arrived: {}",
                fault.what
            ),
            Stands::Stopped,
        )
        .to_do(format!(
            "If the import says that it is done, all is well. Only if it isn't: {NOT_MOVED}"
        )));
    }
    if keep_running {
        talk.say(&format!(
            "Written: a copy of {domain} to try out, which goes on running here. Never let people use both"
        ));
        return Ok(());
    }
    close(machine, &ran);
    let says = run::says_where(machine).unwrap_or(false);
    talk.say(&format!(
        "{domain} is closed here. On the other machine: sudo moose import {}{}",
        match to {
            Source::Dash => "-".into(),
            Source::File(path) => path.file_name().unwrap_or_default().to_string_lossy(),
        },
        if says { " --new-address <domain>" } else { "" }
    ));
    if says {
        talk.say("All that answers here from now on is what sends people's apps to the new address. Let this machine run until everybody is there.");
    }
    talk.say(&format!("Only if it never ran there: {NOT_MOVED}"));
    Ok(())
}

/// The run each minute does what fails here.
fn close(machine: &Machine, settings: &Settings) {
    let _hold = machine.stop.hold();
    if let Err(fault) = run::stop(machine, true).and_then(|()| run::stand_closed(machine, settings))
    {
        log::note(machine, &fault.what);
    }
}

/// Keeps what this server is to say from then on, if its owner named another
/// address. It is signed, and nothing in it is secret.
fn keep_where_to(machine: &Machine) -> Done {
    let project = sets::project(machine, &machine.places.current())?;
    let said = machine
        .docker
        .run_service(&project, run::SERVER, &["where-to"], MOST_WHERE)
        .map_err(|fault| fault.during("Where the server goes couldn't be read"))?;
    let (folder, path) = (machine.places.moved(), machine.places.where_to());
    match said.lines().find_map(|line| line.strip_prefix("moved ")) {
        Some(moved) => {
            machine.ensure_folder(&folder, Access::OPEN)?;
            machine.put(&path, moved.trim().as_bytes(), Access::OPEN)
        }
        None => machine.files.remove_all(&folder),
    }
}

fn sweep(machine: &Machine) {
    let _hold = machine.stop.hold();
    if let Err(fault) = keep::sweep(machine, &[]) {
        log::note(machine, &fault.what);
    }
}

fn write(
    machine: &Machine,
    talk: &Talk,
    store: &mut Store,
    to: &Source,
    keep_running: bool,
    stopped: &mut bool,
) -> Done<Written> {
    // Before anything is stopped.
    let keeper = key::read(machine)?;
    if let Source::File(path) = to {
        machine.files.remove(&half_of(path))?;
    }
    if keep_running {
        talk.say("Backing up first");
    } else {
        talk.say("Stopping the server, and backing it up");
        *stopped = true;
        run::stop(machine, false)?;
    }
    let made = backup::take(machine, store, Depth::Through)?;
    if !keep_running {
        keep_where_to(machine)?;
    }
    let (folder, bytes) = gather(machine, &made)?;
    talk.say(&format!("Writing it out, {} MB", bytes.div_ceil(1_000_000)));
    let out = match to {
        Source::Dash => machine.terminal.output(),
        Source::File(path) => {
            let half = half_of(path);
            let free = machine.files.room(beside(path))?.free;
            if free < bytes.saturating_add(SPARE) {
                return Err(Fault::new(
                    Kind::Full,
                    format!(
                        "The disk is nearly full: this takes {} MB and has to leave 1 GB free, and {} MB are",
                        bytes.div_ceil(1_000_000),
                        free / 1_000_000
                    ),
                ));
            }
            machine.files.create(&half, Access::SECRET)?
        }
    };
    let mut out = machine.programs.encrypt(&[&keeper.public], out)?;
    let names = [made.name.as_str(), "files"];
    let packed = machine.programs.pack(&folder, &names, &mut out);
    match to {
        Source::Dash => match packed {
            Ok(()) => Ok(Written::Stream(out)),
            // Broken off, so that what arrived never opens.
            Err(fault) => Err(fault),
        },
        Source::File(path) => {
            backup::ended(packed, out)?;
            Ok(Written::File {
                half: half_of(path),
                path: path.clone(),
            })
        }
    }
}

fn beside(path: &Path) -> &Path {
    path.parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// A folder with this backup and the files it names, and no others: more names
/// for what is there. As a `.part` it goes with the next [`keep::sweep`].
fn gather(machine: &Machine, made: &Backup) -> Done<(PathBuf, u64)> {
    let folder = machine.places.backup(&format!("{}{PART}", made.name));
    let (own, pool) = (folder.join(&made.name), folder.join("files"));
    for folder in [&folder, &own, &pool] {
        machine.files.make_folder(folder, Access::SECRET)?;
    }
    for name in machine.files.list(&made.folder)? {
        machine
            .files
            .same_file(&made.folder.join(&name), &own.join(&name))?;
    }
    let mut bytes = made.bytes();
    for file in backup::files(machine, &made.folder)? {
        machine.stop.check()?;
        machine
            .files
            .same_file(&made.pool().join(&file.name), &pool.join(&file.name))?;
        bytes = bytes.saturating_add(file.sum.bytes);
    }
    Ok((folder, bytes))
}

/// From here on it can be opened.
fn let_go(machine: &Machine, written: Written) -> Done {
    match written {
        Written::Stream(out) => out.finish(),
        Written::File { half, path } => {
            machine.files.rename(&half, &path)?;
            machine.files.flush(beside(&path))
        }
    }
}

/// Not done: takes back what was written and opens the server again. It stays
/// closed where a file that opens may be left.
fn open_again(
    machine: &Machine,
    store: &mut Store,
    to: &Source,
    stopped: bool,
    fault: Fault,
) -> Trouble {
    let _hold = machine.stop.hold();
    let gone = match to {
        Source::Dash => Ok(()),
        Source::File(path) => machine
            .files
            .remove(&half_of(path))
            .and_then(|()| machine.files.remove(path))
            .and_then(|()| machine.files.flush(beside(path))),
    };
    if !stopped {
        return fault.into();
    }
    if let Err(why) = gone.and_then(|()| store.write(|s| s.wanted = Wanted::Running)) {
        log::note(machine, &why.what);
        return Trouble::new(
            format!("{}. What was written can't be taken back", fault.what),
            Stands::HalfDone,
        )
        .to_do(format!(
            "If the server stays closed, and never ran elsewhere: {NOT_MOVED}"
        ));
    }
    restore::undo(machine, store, true, fault)
}

// ---- import ----

pub fn import(
    machine: &Machine,
    typed: &[String],
    from: &Source,
    key_file: Option<&Source>,
    new_address: Option<&str>,
    settings: &[(String, String)],
) -> Exit {
    let talk = Talk::new(machine);
    match install::is_nothing(machine) {
        Ok(true) => {
            let asked = install::Asked {
                domain: new_address,
                from: Some(install::From::Export(from)),
                key_file,
                settings,
                ..Default::default()
            };
            return install::command(machine, typed, &asked);
        }
        Ok(false) if new_address.is_some() => {
            return talk.trouble(&Trouble::as_before(
                "A server moves to another address only onto a machine where none is installed yet",
            ));
        }
        Ok(false) if settings.is_empty() => {}
        Ok(false) => return talk.trouble(&Trouble::as_before(install::ONLY_NEW)),
        Err(fault) => return talk.trouble(&fault.into()),
    }
    let told = take_in(machine, &talk, from, key_file).map_err(|trouble| {
        if trouble.server == Stands::AsBefore && trouble.to_do.is_none() {
            trouble.to_do(format!(
                "If it is to go on where it was, there: {NOT_MOVED}"
            ))
        } else {
            trouble
        }
    });
    change::exit(&talk, told)
}

fn take_in(machine: &Machine, talk: &Talk, from: &Source, key_file: Option<&Source>) -> Told {
    let opener = opener(machine, talk, from, key_file)?;
    let lock = change::lock(machine, talk, "an import")?;
    let mut store = change::known(machine, talk, &lock)?;
    change::ready(machine, store.state())?;
    store.write(|s| s.restoring = Some(String::new()))?;
    talk.say("Reading what was exported");
    match unpack(machine, from, opener) {
        Ok(given) => restore::put_back(machine, talk, &lock, &mut store, &given, None),
        Err(fault) => Err(restore::undo(machine, &mut store, false, fault)),
    }
}

/// The key, before anything is read: what comes by stdin comes once.
pub fn opener(
    machine: &Machine,
    talk: &Talk,
    from: &Source,
    key_file: Option<&Source>,
) -> Done<Opener> {
    match key_file {
        Some(Source::Dash) if *from == Source::Dash => Err(Fault::failed(
            "The key and the server can't both come by stdin",
        )),
        Some(file) => key::given(machine, file),
        None => key::ask(
            machine,
            talk,
            "The key that opens the backups of that server:",
            "That isn't such a key.",
            &|_| true,
        ),
    }
}

/// Unpacks an export into [`Places::import`](crate::places::Places::import),
/// and opens the backup in it. One that is cut short or changed is a fault.
/// Whoever calls it clears that folder away.
pub fn unpack(machine: &Machine, from: &Source, opener: Opener) -> Done<Given> {
    let folder = machine.places.import();
    machine.files.remove_all(&folder)?;
    machine.files.make_folder(&folder, Access::SECRET)?;
    let into = machine.programs.unpack(&folder)?;
    let mut out = machine.programs.decrypt(&opener.secret, into)?;
    let read = match from {
        Source::Dash => machine.terminal.input(&mut out),
        Source::File(path) => machine.files.pour(path, &mut out),
    };
    backup::ended(read, out).map_err(|fault| match fault.kind {
        Kind::Refused => Fault::new(Kind::Refused, "That isn't the key that opens this export"),
        Kind::Damaged => Fault::damaged("That isn't a whole export: it was cut short or changed"),
        _ => fault.during("The export can't be read"),
    })?;
    let name = machine
        .files
        .list(&folder)?
        .into_iter()
        .find(|name| crate::time::Moment::from_stamp(name).is_some())
        .ok_or_else(|| Fault::damaged("That isn't an export of a server"))?;
    restore::open_with(machine, &folder.join(name), opener)
}
