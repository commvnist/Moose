//! Putting a backup back: `restore`, and what `import` and `rollback
//! --with-data` share with it.
//!
//! All of it is made ready beside the server while that runs: the backup's
//! database under another name, and members' files that aren't here any more,
//! which no one sees until a database names them. Only then is its owner asked.
//! The server stops, what there is now is backed up, and the one way of
//! [`switch`] brings the other database in, or goes back. So whatever is cut
//! off, the old server is there as it was. It goes only once the restored one
//! is well, and from then on that last backup is the way back.
//!
//! What is left over is cleared by [`tidy`], here or in the run each minute:
//! [`State::restoring`](crate::state::State) says that there may be something.
//!
//! Where the database of now can't be read, nothing of it can be backed up. Then
//! its owner is asked once more, and the restored one goes into a volume of its
//! own. The damaged one stays where it is, and the settings of the set say which
//! counts: so going back is the same as with any setting. Nothing of it is ever
//! deleted here.
//!
//! On a machine without a server [`install`] makes one, and [`into_new`] loads
//! the backup before it starts.
//!
//! Files that members deleted since the backup stay deleted. The server says
//! which those are (`moosed after-restore`).

use crate::{
    backup::{self, Backup, DATABASE, Depth, Listed, VOLUME},
    change::{self, Told},
    fault::{Done, Fault, Kind},
    install,
    key::{self, Opener},
    log,
    machine::{Access, Form, Machine, Secret, settings_in},
    output::{Exit, Stands, Talk, Trouble},
    pipe::{Nowhere, Tally},
    run,
    sets::{self, Files, New},
    settings::{self, Settings},
    state::{self, SetNumber, State, Store, Swap, Version, Wanted, What, locks::Lock},
    switch::{self, Plan},
    time::Moment,
    update,
    words::{Source, Which},
};
use std::{
    cell::RefCell,
    collections::HashSet,
    path::{Path, PathBuf},
    time::Duration,
};

/// What the backup's database is called until it takes the server's name.
pub const BESIDE: &str = "moose_restore";
/// A file of a member's on its way into the volume. The server and backups pass
/// over such a name.
const HALF: &str = ".restore.part";
/// Stays free.
const SPARE: u64 = 1 << 30;
/// So many files are asked about at a time.
const BATCH: usize = 5_000;
const MISSING: &str = "Files that aren't with the backup any more, or are damaged";
/// What the server says of a restored database: a line for each file deleted.
const MOST_SAID: usize = 64 << 20;

// ---- Finding one and opening it ----

/// A backup that was opened with its key.
pub struct Given {
    pub backup: Backup,
    pub opener: Opener,
    /// The owner's `.env` of then, without the lines that the program adds.
    pub env: Secret,
    /// What was true of the server then.
    pub facts: State,
}

/// Where the backup is that was asked for. The latest is the newest that is
/// whole.
pub fn find(machine: &Machine, which: &Which) -> Done<PathBuf> {
    let places = &machine.places;
    let none = || {
        Fault::new(
            Kind::Gone,
            format!("There is no backup in {}", places.backups().display()),
        )
    };
    match which {
        Which::Folder(folder) => Ok(folder.clone()),
        Which::Named(name) => {
            let names = backup::names(machine)?;
            if names.contains(name) {
                return Ok(places.backup(name));
            }
            let last = names.last().ok_or_else(none)?;
            Err(Fault::new(
                Kind::Gone,
                format!(
                    "There is no backup {name} in {}. The newest is {last}",
                    places.backups().display()
                ),
            ))
        }
        Which::Latest => {
            let whole = match key::read(machine) {
                Ok(keeper) => backup::all(machine, &keeper)?.whole.pop(),
                // Whoever has the key can open one all the same.
                Err(fault) if matches!(fault.kind, Kind::Gone | Kind::Damaged) => None,
                Err(fault) => return Err(fault),
            };
            match whole {
                Some(backup) => Ok(backup.folder),
                None => {
                    let names = backup::names(machine)?;
                    Ok(places.backup(names.last().ok_or_else(none)?))
                }
            }
        }
    }
}

/// Opens the backup in a folder: its seal, its sums and its settings are right
/// after this. The key comes from `key_file`, or is asked for.
pub fn open(
    machine: &Machine,
    talk: &Talk,
    folder: &Path,
    key_file: Option<&Source>,
) -> Done<Given> {
    let asked = RefCell::new(None);
    let look = backup::look_at(machine, folder, &|id| {
        *asked.borrow_mut() = Some(id.to_string());
        None
    })?;
    let why = look.err().unwrap_or_default();
    let id = asked.take().ok_or_else(|| {
        Fault::damaged(format!("{} isn't a whole backup: {why}", folder.display()))
    })?;
    let opener = match key_file {
        Some(from) => Some(key::given(machine, from)?)
            .filter(|opener| opener.id == id)
            .ok_or_else(|| {
                Fault::new(
                    Kind::Refused,
                    format!("That isn't the key of this backup, which has the id {id}"),
                )
            })?,
        None => key::ask(
            machine,
            talk,
            "The key that opens this backup:",
            &format!("That isn't the key with the id {id}."),
            &|opener| opener.id == id,
        )?,
    };
    open_with(machine, folder, opener)
}

pub fn open_with(machine: &Machine, folder: &Path, opener: Opener) -> Done<Given> {
    let wrong =
        |why: String| Fault::damaged(format!("{} isn't a whole backup: {why}", folder.display()));
    let backup = backup::look_at(machine, folder, &|id| opener.seal_of(id))?.map_err(wrong)?;
    backup::of_backup(backup::check(machine, &backup))?.map_err(wrong)?;
    let (env, facts) = backup::settings(machine, &backup, &opener)?;
    Ok(Given {
        backup,
        opener,
        env: Secret::new(settings::owners(&env).to_string()),
        facts,
    })
}

// ---- The command ----

pub fn command(
    machine: &Machine,
    typed: &[String],
    which: &Which,
    key_file: Option<&Source>,
    settings: &[(String, String)],
) -> Exit {
    let talk = Talk::new(machine);
    match install::is_nothing(machine) {
        Ok(true) => {
            let asked = install::Asked {
                from: Some(install::From::Backup(which)),
                key_file,
                settings,
                ..Default::default()
            };
            return install::command(machine, typed, &asked);
        }
        // Both places of the state may be damaged, and that is mended here.
        Err(fault) if !fault.is(Kind::Damaged) => return talk.trouble(&fault.into()),
        _ if !settings.is_empty() => {
            return talk.trouble(&Trouble::as_before(install::ONLY_NEW));
        }
        _ => {}
    }
    change::exit(&talk, restore(machine, &talk, which, key_file))
}

fn restore(machine: &Machine, talk: &Talk, which: &Which, key_file: Option<&Source>) -> Told {
    let damaged = match state::read(machine) {
        Err(fault) if fault.is(Kind::Damaged) => true,
        read => read.map(|_| false)?,
    };
    // Nobody waits for the lock while somebody looks for a key.
    let given = open(machine, talk, &find(machine, which)?, key_file)?;
    let lock = change::lock(machine, talk, "a restore")?;
    if damaged {
        remember(machine, &lock, &given)?;
    }
    let mut store = change::known(machine, talk, &lock)?;
    put_back(machine, talk, &lock, &mut store, &given, None)
}

/// Where both places of the state are damaged, the backup says what it was. Of
/// the set that runs, the link `current` does.
fn remember(machine: &Machine, lock: &Lock, given: &Given) -> Done {
    if !matches!(state::read(machine), Err(fault) if fault.is(Kind::Damaged)) {
        return Ok(());
    }
    let link = machine.files.read_link(&machine.places.current())?;
    let set = link
        .file_name()
        .and_then(|name| name.to_str()?.parse().ok());
    let set = SetNumber(set.ok_or_else(|| Fault::damaged("current names no set"))?);
    same_domain(&settings_in(&sets::env(machine, set)?), given)?;
    let version = sets::version(machine, set)?;
    let mut state = given.facts.facts();
    if let Some(before) = state.before
        && (before == set || machine.files.look(&machine.places.set(before))?.is_none())
    {
        state.before = None;
    }
    state.wanted = Wanted::Running;
    (state.current, state.good) = (Some(set), Some(set));
    state.newest_ran = state.newest_ran.max(Some(version));
    state.highest = state.highest.max(set.0);
    log::note(machine, "The state was made anew from a backup");
    Store::make(machine, lock, state).map(drop)
}

// ---- The one way to put one back ----

/// Another version than the one that runs, for the backup to run with.
pub struct Target {
    pub files: Files,
    pub image: String,
    pub version: Version,
    pub back_to: Option<Version>,
}

/// Puts a backup in the place of what is here. Without a `target` the server
/// stays the version it is. Needs a set that is current and its database, which
/// may hold nothing yet; the settings stay those that are here, but for the key
/// that belongs to the backup's database.
pub fn put_back<'m>(
    machine: &'m Machine,
    talk: &Talk,
    lock: &Lock,
    store: &mut Store<'m>,
    given: &Given,
    target: Option<Target>,
) -> Told {
    let mut stopped = false;
    let made = basis(machine, store.state(), given, target).and_then(|basis| {
        match prepare(machine, talk, store, given, &basis, &mut stopped) {
            Err(fault) => match damage(machine, &basis, &fault)? {
                Some(why) => {
                    log::note(machine, &fault.what);
                    put_aside(machine, talk, store, given, &basis, &why, &mut stopped)
                }
                None => Err(fault),
            },
            made => made,
        }
    });
    let made = made.and_then(|made| machine.stop.check().map(|()| made));
    let (plan, kept) = match made {
        Ok(made) => made,
        Err(fault) => return Err(undo(machine, store, stopped, fault)),
    };
    let old_volume = plan.env.as_ref().and_then(|(was, is)| {
        let volume = |env: &str| settings::volume(&settings_in(env)).to_string();
        Some(volume(was)).filter(|old| *old != volume(is))
    });
    talk.say("Starting the server with the backup");
    let told = change::told(switch::change(machine, lock, store, &plan));
    clear(machine, store);
    told?;
    talk.say(&format!(
        "Your server is back to {}. People's apps give changes to communities and groups back by themselves.",
        given.backup.manifest.made.words()
    ));
    if let Some(volume) = old_volume {
        talk.say(&format!(
            "The damaged database is still there, in Docker's volume {volume}, for somebody who can get more out of it. Once nobody needs it: sudo docker volume rm {volume}"
        ));
    }
    if let Some(kept) = kept {
        talk.say(&format!("To take this back: sudo moose restore {kept}"));
    }
    if let Some(held) = &store.state().held {
        talk.say(&format!(
            "It stays on this version, and not on {}, until: sudo moose update --newest",
            held.from
        ));
    }
    change::say_https(machine, talk, store.state());
    Ok(())
}

/// Before anything changed: starts the server again if it was stopped for this.
pub fn undo(machine: &Machine, store: &mut Store, stopped: bool, fault: Fault) -> Trouble {
    let _hold = machine.stop.hold();
    let started = match (stopped, &store.state().new_volume) {
        (false, _) => Ok(()),
        (true, None) => change::start_current(machine, store.state()),
        // Its database is damaged, so nobody waits until it is well.
        (true, Some(_)) => start_again(machine, store.state()),
    };
    clear(machine, store);
    if let Err(why) = sets::clear(machine, store.state()) {
        log::note(machine, &why.what);
    }
    match started {
        Ok(()) if fault.is(Kind::Stopped) => Trouble::as_before("It was broken off"),
        Ok(()) => fault.into(),
        Err(why) => {
            log::note(machine, &why.what);
            Trouble::new(
                format!(
                    "{}. The server as it was doesn't start yet: {}",
                    fault.what, why.what
                ),
                Stands::HalfDone,
            )
            .to_do("To see why: sudo moose doctor")
        }
    }
}

fn start_again(machine: &Machine, state: &State) -> Done {
    let project = sets::project(machine, &machine.places.current())?;
    run::up_and_go(machine, &project, &backup::settings_now(machine, state)?)
}

fn clear(machine: &Machine, store: &mut Store) {
    let _hold = machine.stop.hold();
    if let Err(fault) = tidy(machine, store) {
        log::note(machine, &fault.what);
    }
}

/// What is known before anything is done.
struct Basis {
    /// The set that runs, its settings, and the owner's `.env`.
    set: SetNumber,
    ran: Settings,
    env: Secret,
    /// The same with the key that belongs to the backup's database.
    env_for_it: Secret,
    made: Option<Moment>,
    target: Target,
}

fn basis(machine: &Machine, state: &State, given: &Given, target: Option<Target>) -> Done<Basis> {
    let (ran, env) = change::ready(machine, state)?;
    let set = state.current.expect("its settings were read");
    same_domain(&ran, given)?;
    let made = made(machine, given)?;
    let target = match target {
        Some(target) => target,
        None => Target {
            files: Files::of_set(machine, set)?,
            image: sets::image(machine, set)?,
            version: sets::version(machine, set)?,
            back_to: sets::back_to(machine, set)?,
        },
    };
    let (of, runs) = (given.backup.manifest.version, target.version);
    if of > runs {
        return Err(Fault::new(
            Kind::Refused,
            format!(
                "The backup is of Moose {of}, and {runs} can't read it. First: sudo moose update"
            ),
        ));
    }
    let theirs = settings_in(&given.env);
    let env_for_it = match settings::get(&theirs, settings::MARKS_KEY) {
        "" => env.clone(),
        key => settings::with(&env, &[(settings::MARKS_KEY, Some(key))]),
    };
    Ok(Basis {
        set,
        ran,
        env,
        env_for_it,
        made,
        target,
    })
}

impl Basis {
    /// The set that the backup is to run with, and these settings.
    fn new_set(&self, machine: &Machine, talk: &Talk, state: &State, env: &str) -> Done<SetNumber> {
        let new = New {
            files: &self.target.files,
            env,
            env_before: &self.env,
            image: &self.target.image,
            version: self.target.version,
            back_to: self.target.back_to,
        };
        let mut ran = self.ran.clone();
        // This changes these on purpose.
        let new_ones = settings_in(env);
        for name in [settings::DATABASE_VOLUME, settings::MARKS_KEY] {
            let value = settings::get(&new_ones, name).to_string();
            ran.insert(name.into(), Secret::new(value));
        }
        update::set_of(machine, talk, state, &new, &ran)
    }
}

/// Loads the backup's database under a name of its own.
fn load_beside(machine: &Machine, given: &Given) -> Done {
    machine.databases.remove(BESIDE)?;
    machine.databases.create(BESIDE)?;
    let load = machine.databases.load(BESIDE)?;
    backup::database(machine, &given.backup, &given.opener, load)
}

/// All until the change itself. Gives the name of the backup of what was here.
fn prepare(
    machine: &Machine,
    talk: &Talk,
    store: &mut Store,
    given: &Given,
    basis: &Basis,
    stopped: &mut bool,
) -> Done<(Plan, Option<String>)> {
    let Basis {
        set,
        ran,
        env,
        env_for_it,
        made,
        ..
    } = basis;
    let made = *made;
    sets::ensure_images(machine, store.state(), *set)?;
    run::up_database(machine, &sets::project(machine, &machine.places.current())?)?;
    has_room(machine, given)?;
    let to = basis.new_set(machine, talk, store.state(), env_for_it)?;

    talk.say("Loading the backup beside what the server has now, which goes on running");
    store.write(|s| s.restoring = Some(given.backup.name.clone()))?;
    load_beside(machine, given)?;
    let lost = make_ready(machine, to, made, false)?;
    let files = add_files(machine, given, &lost.files)?;

    say_what_goes(talk, given, &lost, &files);
    change::agree(machine, "Put the backup back?")?;
    machine.stop.check()?;

    let answered = run::https(machine, ran)? != run::Https::No;
    let kept = if is_empty(machine)? {
        None
    } else {
        talk.say("Stopping the server, and backing up what there is now");
        *stopped = true;
        run::stop(machine, false)?;
        let kept = backup::take(machine, store, Depth::Through)
            .map_err(|fault| fault.during("What there is now has to be backed up first"))?;
        Some(kept.name)
    };
    // Once more, as people went on writing until the server stopped.
    let deleted = make_ready(machine, to, made, false)?.files;
    drop_deleted(machine, &deleted)?;
    let plan = Plan {
        what: What::Restore,
        to,
        databases: Some(Swap {
            beside: BESIDE.into(),
            before: switch::copied().before,
        }),
        env: Some((env.clone(), env_for_it.clone())),
        answered,
    };
    Ok((plan, kept))
}

// ---- Where the database of now can't be read ----

/// Why it can't, if that may be what broke a restore off. A full disk or a
/// Docker that doesn't answer isn't damage: what there is may be whole.
fn damage(machine: &Machine, basis: &Basis, broke: &Fault) -> Done<Option<String>> {
    let other = |fault: &Fault| {
        matches!(
            fault.kind,
            Kind::Stopped | Kind::Full | Kind::Refused | Kind::Away
        )
    };
    if matches!(broke.kind, Kind::Stopped | Kind::Full | Kind::Refused) {
        return Ok(None);
    }
    let about = match machine.docker.about() {
        Err(fault) if fault.is(Kind::Away) => return Ok(None),
        about => about?,
    };
    if machine.files.room(&about.folder)?.free < SPARE {
        return Ok(None);
    }
    let ill = machine.parts_of(run::DATABASE)?;
    if ill.is_empty() {
        return Ok(None);
    }
    // One that was cut off puts itself right within a minute.
    let mut answers = machine.databases.answers()?;
    for _ in 0..30 {
        if answers {
            break;
        }
        machine.clock.sleep(Duration::from_secs(2))?;
        answers = machine.databases.answers()?;
    }
    if !answers {
        let why = run::why_not(machine, &basis.ran).unwrap_or(broke.what.clone());
        return Ok(Some(settings::hide(&why, &basis.ran)));
    }
    // It may start and lack a part all the same.
    match machine.databases.dump(DATABASE, &[], &mut Nowhere) {
        Err(fault) if !other(&fault) => Ok(Some(settings::hide(&fault.what, &basis.ran))),
        Err(fault) if fault.is(Kind::Stopped) => Err(fault),
        _ => Ok(None),
    }
}

/// The same as [`prepare`] with a new volume for the databases. What there is
/// now stays in the old one, unread.
fn put_aside(
    machine: &Machine,
    talk: &Talk,
    store: &mut Store,
    given: &Given,
    basis: &Basis,
    why: &str,
    stopped: &mut bool,
) -> Done<(Plan, Option<String>)> {
    talk.wrong(&format!(
        "\nThe database of this server is damaged: {why}\n\
         So what there is now can't be backed up first. What was written since the backup of {} is lost, but for what people's devices still hold. \
         The damaged database is put aside, and not deleted.",
        given.backup.manifest.made.words()
    ));
    change::agree(machine, "Put the backup back all the same?")?;
    has_room_for(machine, given, 0)?;
    let volume = format!("{}_{}", settings::FIRST_VOLUME, machine.clock.now().stamp());
    let env = settings::with(
        &basis.env_for_it,
        &[(settings::DATABASE_VOLUME, Some(&volume))],
    );
    // Before anything could make it.
    store.write(|s| {
        s.restoring = Some(given.backup.name.clone());
        s.new_volume = Some(volume);
    })?;
    sets::ensure_images(machine, store.state(), basis.set)?;
    let to = basis.new_set(machine, talk, store.state(), &env)?;
    let answered = run::https(machine, &basis.ran)? != run::Https::No;
    talk.say("Stopping the server");
    *stopped = true;
    run::stop(machine, true)?;
    fill(machine, talk, given, to, basis.made, false)?;
    let plan = Plan {
        what: What::Restore,
        to,
        databases: None,
        env: Some((basis.env.clone(), env)),
        answered,
    };
    Ok((plan, None))
}

/// For a first install: has the backup's messages in the new database, and its
/// members' files in their place, before the server starts.
pub fn into_new(
    machine: &Machine,
    talk: &Talk,
    given: &Given,
    to: SetNumber,
    renamed: bool,
) -> Done {
    let made = made(machine, given)?;
    has_room_for(machine, given, 0)?;
    fill(machine, talk, given, to, made, renamed)
}

/// Loads the backup into the volume of this set, which has nothing in it yet.
fn fill(
    machine: &Machine,
    talk: &Talk,
    given: &Given,
    to: SetNumber,
    made: Option<Moment>,
    renamed: bool,
) -> Done {
    run::up_database(machine, &sets::project(machine, &machine.places.set(to))?)?;
    talk.say("Loading the backup");
    load_beside(machine, given)?;
    make_ready(machine, to, made, renamed)?;
    let files = add_files(machine, given, &HashSet::new())?;
    if files.missing > 0 {
        talk.say(&format!("{MISSING}: {}", files.missing));
    }
    machine.stop.check()?;
    let before = switch::copied().before;
    let databases = &machine.databases;
    databases.rename(&[(DATABASE, &before), (BESIDE, DATABASE)])?;
    databases.remove(&before)
}

/// A server's addresses are in all that people signed, so its backup is of no
/// use to another.
fn same_domain(ran: &Settings, given: &Given) -> Done {
    let theirs = settings_in(&given.env);
    let (here, there) = (
        settings::get(ran, settings::DOMAIN),
        settings::get(&theirs, settings::DOMAIN),
    );
    if here == there {
        return Ok(());
    }
    Err(Fault::new(
        Kind::Refused,
        format!("The backup is of the server {there}, and this one is {here}"),
    ))
}

/// When the backup was made, if that is to be believed. How far the server's
/// numbers go on depends on it, and on the clock here.
fn made(machine: &Machine, given: &Given) -> Done<Option<Moment>> {
    let (made, now) = (given.backup.manifest.made, machine.clock.now());
    if now.since(made) >= 0 {
        return Ok(Some(made));
    }
    change::agree(
        machine,
        &format!(
            "This machine's clock says {}, and the backup is from {}, which is still to come. With a wrong clock here people could miss messages later: then put it right first. Is it right?",
            now.words(),
            made.words()
        ),
    )?;
    Ok(None)
}

/// A dump is packed: loaded it is a few times its size.
fn has_room(machine: &Machine, given: &Given) -> Done {
    let databases = machine.databases.list()?;
    let now = databases.iter().find(|database| database.name == DATABASE);
    has_room_for(machine, given, now.map_or(0, |database| database.bytes))
}

fn has_room_for(machine: &Machine, given: &Given, now: u64) -> Done {
    let needs = (given.backup.manifest.database.bytes)
        .saturating_mul(5)
        .max(now);
    let free = machine.files.room(&machine.docker.about()?.folder)?.free;
    if free >= needs.saturating_add(SPARE) {
        return Ok(());
    }
    Err(Fault::new(
        Kind::Full,
        format!(
            "The disk is nearly full: loading the backup takes about {} MB and has to leave 1 GB free, and {} MB are",
            needs.div_ceil(1_000_000),
            free / 1_000_000
        ),
    ))
}

/// Whether no server ran on this database yet.
fn is_empty(machine: &Machine) -> Done<bool> {
    let sql = "SELECT to_regclass('server_settings') IS NULL;";
    Ok(machine.databases.ask(DATABASE, sql)?.trim() == "t")
}

// ---- What the server knows of it ----

/// What is here now and not in the backup.
#[derive(Debug, Default, PartialEq, Eq)]
struct Lost {
    messages: u64,
    accounts: u64,
    changes: u64,
    devices: u64,
    /// Files that members deleted since.
    files: HashSet<String>,
}

/// Other lines than these are of the server's log.
fn lost(said: &str) -> Option<Lost> {
    let number = |name: &str| {
        said.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(' ')?.parse().ok())
    };
    let files = said.lines().filter_map(|line| line.strip_prefix("file "));
    Some(Lost {
        messages: number("messages")?,
        accounts: number("accounts")?,
        changes: number("changes")?,
        devices: number("devices")?,
        files: files.map(str::to_string).collect(),
    })
}

/// Has the server that will run ready the database beside. Can be done again.
/// `renamed`: under the name in this set's settings from then on.
fn make_ready(
    machine: &Machine,
    set: SetNumber,
    made: Option<Moment>,
    renamed: bool,
) -> Done<Lost> {
    let project = sets::project(machine, &machine.places.set(set))?;
    let made = made.map(|made| made.0.to_string());
    let args: Vec<&str> = ["after-restore", BESIDE]
        .into_iter()
        .chain(made.as_deref())
        .chain(renamed.then_some("renamed"))
        .collect();
    let said = machine
        .docker
        .run_service(&project, run::SERVER, &args, MOST_SAID)
        .map_err(|fault| fault.during("The backup's database couldn't be made ready"))?;
    lost(&said).ok_or_else(|| Fault::damaged("The server's answer isn't what it should be"))
}

fn say_what_goes(talk: &Talk, given: &Given, lost: &Lost, files: &Added) {
    let made = given.backup.manifest.made.words();
    talk.say(&format!(
        "\nWhat goes from the server, as it is newer than the backup of {made}:\n\
         \x20 messages: {}\n  accounts: {}\n  changes to communities and groups: {}\n\
         What people received stays on their devices.",
        lost.messages, lost.accounts, lost.changes
    ));
    if lost.accounts > 0 {
        talk.say(
            "Tell the people of those accounts first not to clear the app's data: it will be all there is of them.",
        );
    }
    if lost.devices > 0 {
        talk.say(&format!(
            "Devices that can't be opened any more, as their PIN or remote wipe was set since: {}",
            lost.devices
        ));
    }
    if files.deleted > 0 {
        talk.say(&format!(
            "Files that members deleted since, which stay deleted: {}",
            files.deleted
        ));
    }
    if files.missing > 0 {
        talk.say(&format!("{MISSING}: {}", files.missing));
    }
    talk.say("");
}

// ---- Members' files ----

/// What became of the files that the backup names and that aren't here.
#[derive(Debug, Default, PartialEq, Eq)]
struct Added {
    added: usize,
    deleted: usize,
    missing: usize,
}

fn volume(machine: &Machine) -> Done<PathBuf> {
    let folder = machine.docker.volume(VOLUME)?;
    folder.ok_or_else(|| Fault::new(Kind::Gone, "Members' files have no place on this machine"))
}

/// Puts those back that are missing here. None that is here is touched.
fn add_files(machine: &Machine, given: &Given, deleted: &HashSet<String>) -> Done<Added> {
    let volume = volume(machine)?;
    let there: HashSet<String> = machine.files.list(&volume)?.into_iter().collect();
    let pool = given.backup.pool();
    let is_pool = machine
        .files
        .look(&pool)?
        .is_some_and(|look| look.form == Form::Folder);
    let mut all = Added::default();
    for file in backup::files(machine, &given.backup.folder)? {
        machine.stop.check()?;
        if there.contains(&file.name) {
            continue;
        }
        if deleted.contains(&file.name) {
            all.deleted += 1;
        } else if is_pool && add(machine, &pool, &volume, &file)? {
            all.added += 1;
        } else {
            all.missing += 1;
        }
    }
    if all.added > 0 {
        machine.files.flush(&volume)?;
    }
    Ok(all)
}

/// False if the pool has none that is as the backup says.
fn add(machine: &Machine, pool: &Path, volume: &Path, file: &Listed) -> Done<bool> {
    let (from, to) = (pool.join(&file.name), volume.join(&file.name));
    let look = machine.files.look(&from)?;
    let Some(look) = look.filter(|look| look.form == Form::File && look.bytes == file.sum.bytes)
    else {
        return Ok(false);
    };
    let tally = Tally::default();
    let read = machine
        .files
        .pour(&from, &mut tally.over(&mut Nowhere))
        .map(drop);
    if backup::of_backup(read)?.is_err() || tally.sum() != file.sum {
        return Ok(false);
    }
    // The server's own, which takes no room, unless it is from elsewhere.
    if look.user == run::SERVER_USER {
        match machine.files.same_file(&from, &to) {
            Ok(()) => return Ok(true),
            Err(fault) if fault.is(Kind::Failed) => {}
            Err(fault) => return Err(fault),
        }
    }
    if machine.files.room(volume)?.free < file.sum.bytes.saturating_add(SPARE) {
        return Err(Fault::new(
            Kind::Full,
            "The disk is nearly full: members' files have to leave 1 GB free",
        ));
    }
    let half = volume.join(HALF);
    machine.files.remove(&half)?;
    let access = Access::SECRET.owned_by(run::SERVER_USER, run::SERVER_USER);
    let tally = Tally::default();
    let mut out = tally.before(machine.files.create(&half, access)?);
    backup::ended(machine.files.pour(&from, &mut out), out)?;
    if tally.sum() != file.sum {
        return Ok(false);
    }
    machine.files.rename(&half, &to)?;
    Ok(true)
}

/// Files that members deleted and that the server hadn't removed yet: the
/// database of the backup takes them for whole.
fn drop_deleted(machine: &Machine, deleted: &HashSet<String>) -> Done {
    let volume = volume(machine)?;
    for name in machine.files.list(&volume)? {
        if deleted.contains(&name) {
            machine.files.remove(&volume.join(name))?;
        }
    }
    Ok(())
}

/// Removes members' files that the server's database doesn't name: those of a
/// restore that wasn't done, or from after the backup once it was. The server
/// names a file in its database before it writes it, and they are listed before
/// it is asked, so what comes meanwhile is none of them.
fn drop_unnamed(machine: &Machine) -> Done {
    let volume = volume(machine)?;
    let is_id = |name: &String| {
        name.len().is_multiple_of(2) && name.bytes().all(|b| b"0123456789abcdef".contains(&b))
    };
    let names: Vec<String> = machine.files.list(&volume)?;
    let names: Vec<String> = names.into_iter().filter(is_id).collect();
    for batch in names.chunks(BATCH) {
        let sql = format!(
            "SELECT one FROM unnest('{{{}}}'::text[]) AS f (one) WHERE NOT EXISTS (SELECT FROM blobs WHERE id = decode(one, 'hex'));",
            batch.join(",")
        );
        for name in machine.databases.ask(DATABASE, &sql)?.lines() {
            if batch.iter().any(|one| one == name) {
                machine.files.remove(&volume.join(name))?;
            }
        }
    }
    machine.files.remove(&volume.join(HALF))?;
    machine.files.flush(&volume)
}

// ---- Clearing up ----

/// Clears away what a restore or an import left, done or not. While a change is
/// open, or the database doesn't run, it waits for the next time.
pub fn tidy(machine: &Machine, store: &mut Store) -> Done {
    let was_aside = tidy_volume(machine, store)?;
    if store.state().restoring.is_none()
        || store.state().change.is_some()
        || !machine.databases.answers()?
    {
        return Ok(());
    }
    machine.databases.remove(BESIDE)?;
    // Those that only a damaged database names stay, as it does.
    if !was_aside && !is_empty(machine)? {
        drop_unnamed(machine)?;
    }
    let import = machine.places.import();
    if machine.files.look(&import)?.is_some() {
        machine.files.remove_all(&import)?;
        machine.files.flush(&machine.places.home)?;
    }
    store.write(|s| (s.restoring, s.new_volume) = (None, None))
}

/// Ends what [`put_aside`] left. The new volume stays if the set that runs has
/// it, and goes if not. True if what is asked of the database now would be asked
/// of a new one, after a damaged one.
fn tidy_volume(machine: &Machine, store: &mut Store) -> Done<bool> {
    let state = store.state();
    let (Some(new), None, Some(set)) = (&state.new_volume, &state.change, state.current) else {
        return Ok(false);
    };
    let new = new.clone();
    let settings = settings_in(&sets::env(machine, set)?);
    if settings::volume(&settings) == new {
        if state.restoring.is_none() {
            store.write(|s| s.new_volume = None)?;
        }
        return Ok(true);
    }
    // Whatever runs on it has to go first: the set that runs has another.
    let project = sets::project(machine, &machine.places.current())?;
    let planned = machine.docker.plan(&project)?;
    let hash = planned.iter().find(|one| one.service == run::DATABASE);
    let hash = hash.map_or("", |one| one.hash.as_str());
    let others: Vec<String> = (machine.parts_of(run::DATABASE)?.into_iter())
        .filter(|part| part.hash != hash)
        .map(|part| part.id)
        .collect();
    machine
        .docker
        .remove(&others.iter().map(String::as_str).collect::<Vec<_>>())?;
    machine.docker.remove_volume(&new)?;
    store.write(|s| s.new_volume = None)?;
    Ok(false)
}
