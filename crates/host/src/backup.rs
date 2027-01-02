//! Backups: what one is, making one, and reading one.
//!
//! ```text
//! backups/20270101T140312Z/
//!   database.age   the database as pg_dump packs it, encrypted
//!   settings.age   the settings and the facts of the state, as JSON, encrypted
//!   files.list     size, SHA-256 and name of each of members' files
//!   manifest       what it is of, and the sums of those three
//!   seal           HMAC-SHA-256 over the manifest
//! backups/files/   members' files, each once for all backups
//! ```
//!
//! One that is being made or cleared away is called `<name>.part`, and never
//! counts. It gets its name once all of it was read back and is on the disk.
//! Nothing of it ever is on the disk unencrypted. Members' files are encrypted
//! by the apps before they send them.
//!
//! Which is the newest is told by the number in its manifest, and how long ago
//! one was made by time the machine itself saw go by ([`Manifest::run`]). So a
//! clock that is wrong, or was, changes neither.

use crate::{
    fault::{Done, Fault, Kind},
    keep,
    key::{self, Keeper, Opener, Seal},
    log,
    machine::{Access, Form, Look, Machine, Secret, Uptime, beside, settings_in},
    output::{Exit, Talk, Trouble},
    pipe::{Bucket, Nowhere, Out, Sink, Sum, Tally},
    state::{Failure, State, Store, Version, Wanted, Word, locks},
    time::Moment,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    time::Duration,
};

/// Tables whose rows stay out of every backup: who wrote, sent, read or published
/// how much lately, and which tokens were spent. Nobody needs them back, and a backup
/// stays for long. This is the one list of them.
pub const LEFT_OUT: [&str; 7] = [
    "allowances",
    "free_tokens",
    "places_given",
    "read_passes",
    "sent_sums",
    "slow_turns",
    "spent_tokens",
];
/// The server's database.
pub const DATABASE: &str = "moose";
/// The volume with members' files.
pub const VOLUME: &str = "moose_media";

const DATABASE_FILE: &str = "database.age";
const SETTINGS_FILE: &str = "settings.age";
const LIST: &str = "files.list";
const MANIFEST: &str = "manifest";
const SEAL: &str = "seal";
/// The ending of what is no backup, or not yet, or no longer.
pub const PART: &str = ".part";
/// What this program writes. It reads no higher one.
const FORM: u32 = 1;
/// Stays free, for the database.
const SPARE: u64 = 1 << 30;
const HOUR: i64 = 3_600;
const DAY: i64 = 24 * HOUR;
/// A longer time between two backups, over a start of the machine, may as well
/// be a clock that jumped, and counts for none.
const LONGEST_GAP: i64 = 26 * HOUR;
/// A list has some hundred bytes for a file.
const LONGEST_LIST: u64 = 512 << 20;
const MOST_SETTINGS: usize = 1 << 20;

// ---- What a backup is ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// The id of the key that opens it.
    pub key: String,
    /// Higher than that of every backup before it.
    pub number: u64,
    /// By the clock, which may have been wrong.
    pub made: Moment,
    pub uptime: Uptime,
    /// Seconds from the first backup of all until this one, as far as the
    /// machine saw them go by.
    pub run: u64,
    pub version: Version,
    pub image: String,
    pub database: Sum,
    pub settings: Sum,
    pub files: Sum,
}

impl Manifest {
    fn sums(&self) -> [(&'static str, &Sum); 3] {
        [
            (DATABASE_FILE, &self.database),
            (SETTINGS_FILE, &self.settings),
            (LIST, &self.files),
        ]
    }

    fn text(&self) -> String {
        let mut text = format!(
            "moose-backup {FORM}\nkey {}\nnumber {}\nmade {}\nboot {}\nup {}\nrun {}\nversion {}\nimage {}\n",
            self.key,
            self.number,
            self.made.iso(),
            self.uptime.boot,
            self.uptime.seconds,
            self.run,
            self.version,
            self.image,
        );
        for (name, sum) in self.sums() {
            text += &format!("sum {} {} {name}\n", sum.sha256, sum.bytes);
        }
        text
    }

    fn parse(text: &str) -> Option<Manifest> {
        let mut lines = text.strip_suffix('\n')?.split('\n');
        let mut next = |name: &str| lines.next()?.strip_prefix(name)?.strip_prefix(' ');
        (next("moose-backup")? == "1").then_some(())?;
        let manifest = Manifest {
            key: next("key")?.to_string(),
            number: next("number")?.parse().ok()?,
            made: Moment::from_iso(next("made")?)?,
            uptime: Uptime {
                boot: next("boot")?.to_string(),
                seconds: next("up")?.parse().ok()?,
            },
            run: next("run")?.parse().ok()?,
            version: next("version")?.parse().ok()?,
            image: next("image")?.to_string(),
            database: sum_in(next("sum")?, DATABASE_FILE)?,
            settings: sum_in(next("sum")?, SETTINGS_FILE)?,
            files: sum_in(next("sum")?, LIST)?,
        };
        lines.next().is_none().then_some(manifest)
    }

    /// Seconds from this backup until `now`: by the machine's own count while it
    /// wasn't started anew, and else by the clock, if that is to be believed.
    fn until(&self, now: Moment, uptime: &Uptime) -> u64 {
        if uptime.boot == self.uptime.boot {
            return uptime.seconds.saturating_sub(self.uptime.seconds);
        }
        let gone = now.since(self.made);
        if (0..=LONGEST_GAP).contains(&gone) {
            gone as u64
        } else {
            0
        }
    }
}

/// `<sha256> <bytes> <name>`
fn sum_in(text: &str, name: &str) -> Option<Sum> {
    let (sum, named) = one_file(text)?;
    (named == name).then_some(sum)
}

fn one_file(line: &str) -> Option<(Sum, &str)> {
    let mut words = line.splitn(3, ' ');
    let (sha256, bytes, name) = (words.next()?, words.next()?, words.next()?);
    let sum = Sum {
        bytes: bytes.parse().ok()?,
        sha256: sha256.to_string(),
    };
    (sha256.len() == 64 && is_plain(name)).then_some((sum, name))
}

/// Members' files are named by letters and digits. Nothing else in their folder
/// is one, or belongs into a backup: uploads under way, and the server's notes.
pub fn is_plain(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with(PART)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// A whole one: its seal is right, and all it consists of is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub name: String,
    pub folder: PathBuf,
    pub manifest: Manifest,
}

impl Backup {
    /// Without members' files, which it shares with others.
    pub fn bytes(&self) -> u64 {
        self.manifest.sums().iter().map(|(_, sum)| sum.bytes).sum()
    }
    /// Where its members' files are, here and in a copy.
    pub fn pool(&self) -> PathBuf {
        self.folder.with_file_name("files")
    }
    /// The one line at the end of making it.
    pub fn words(&self) -> String {
        format!(
            "Backed up and read back: {} ({} MB, and members' files)",
            self.folder.display(),
            self.bytes().div_ceil(1_000_000)
        )
    }
}

/// What is in `backups/`.
#[derive(Debug, Default)]
pub struct All {
    /// Oldest first.
    pub whole: Vec<Backup>,
    /// Those that don't count, and why: changed, cut short, for a key that
    /// isn't known here. Nothing touches them.
    pub others: Vec<(String, String)>,
    /// One couldn't be looked at, so nothing is cleared away.
    pub unsure: bool,
    /// One that is being restored, which stays until that is done.
    pub restoring: Option<String>,
}

/// Looks at each backup, without reading databases.
pub fn all(machine: &Machine, keeper: &Keeper) -> Done<All> {
    let mut all = All::default();
    for name in names(machine)? {
        let folder = machine.places.backup(&name);
        match look_at(machine, &folder, &|id| keeper.seal_of(id)) {
            Ok(Ok(backup)) => all.whole.push(backup),
            Ok(Err(why)) => all.others.push((name, why)),
            Err(fault) => {
                all.unsure = true;
                all.others.push((name, fault.what));
            }
        }
    }
    all.whole
        .sort_by(|a, b| (a.manifest.number, &a.name).cmp(&(b.manifest.number, &b.name)));
    Ok(all)
}

fn list(machine: &Machine, folder: &Path) -> Done<Vec<String>> {
    match machine.files.list(folder) {
        Err(fault) if fault.is(Kind::Gone) => Ok(Vec::new()),
        listed => listed,
    }
}

/// The folders that are named as a backup is.
pub fn names(machine: &Machine) -> Done<Vec<String>> {
    let mut names = list(machine, &machine.places.backups())?;
    names.retain(|name| Moment::from_stamp(name).is_some());
    Ok(names)
}

/// What is wrong with a backup itself goes inside; a disk or a program that
/// fails stays a fault.
pub fn of_backup<T>(done: Done<T>) -> Done<Result<T, String>> {
    match done {
        Ok(it) => Ok(Ok(it)),
        Err(fault) if matches!(fault.kind, Kind::Gone | Kind::TooBig | Kind::Damaged) => {
            Ok(Err(fault.what))
        }
        Err(fault) => Err(fault),
    }
}

/// The backup in a folder, here or wherever a copy lies. The inner error says
/// why it is none. `seal` gives what belongs to the key of that id.
pub fn look_at<'s>(
    machine: &Machine,
    folder: &Path,
    seal: &dyn Fn(&str) -> Option<&'s Seal>,
) -> Done<Result<Backup, String>> {
    let read = || {
        let wrong = |why: &str| Fault::damaged(why);
        let text = |name: &str| machine.read_text(&folder.join(name), 10_000);
        let manifest = text(MANIFEST)?.ok_or_else(|| wrong("It has no manifest"))?;
        let sealed = text(SEAL)?.ok_or_else(|| wrong("It has no seal"))?;
        let mut lines = manifest.lines();
        let form = lines.next().and_then(|l| l.strip_prefix("moose-backup "));
        let key = lines.next().and_then(|l| l.strip_prefix("key "));
        let (Some(form), Some(key)) = (form, key) else {
            return Err(wrong("Its manifest isn't one"));
        };
        let seal = seal(key).ok_or_else(|| wrong(&format!("It is for another key, {key}")))?;
        if !seal.is_over(manifest.as_bytes(), sealed.trim_end()) {
            return Err(wrong("It was changed after it was made: its seal is wrong"));
        }
        if form.parse().is_ok_and(|form: u32| form > FORM) {
            return Err(wrong("A newer moose-host made it"));
        }
        let manifest = Manifest::parse(&manifest).ok_or_else(|| wrong("Its manifest isn't one"))?;
        let there = machine.files.list(folder)?;
        for (name, _) in manifest.sums() {
            if !there.iter().any(|one| one == name) {
                return Err(wrong(&format!("It has no {name}")));
            }
        }
        Ok(Backup {
            name: folder
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            folder: folder.to_path_buf(),
            manifest,
        })
    };
    of_backup(read())
}

// ---- Reading one ----

/// Reads all of it, without opening it: `Damaged` unless each sum agrees.
pub fn check(machine: &Machine, backup: &Backup) -> Done {
    for (name, sum) in backup.manifest.sums() {
        check_one(machine, &backup.folder.join(name), sum)?;
    }
    Ok(())
}

fn check_one(machine: &Machine, path: &Path, sum: &Sum) -> Done {
    let tally = Tally::default();
    let poured = machine
        .files
        .pour(path, &mut tally.over(&mut Nowhere))
        .map(|_| tally.sum() == *sum);
    match of_backup(poured)? {
        Ok(true) => Ok(()),
        Ok(false) => Err(not_as_written(path)),
        Err(why) => Err(Fault::damaged(why)),
    }
}

fn not_as_written(path: &Path) -> Fault {
    Fault::damaged(format!("{} isn't what was written there", path.display()))
}

/// Reads and opens all of it, keeping nothing.
pub fn opens(machine: &Machine, backup: &Backup, opener: &Opener) -> Done {
    check(machine, backup)?;
    database(machine, backup, opener, Box::new(Nowhere))?;
    settings(machine, backup, opener).map(drop)
}

/// The database it holds, opened into `to`, such as
/// [`Databases::load`](crate::machine::Databases::load).
pub fn database(machine: &Machine, backup: &Backup, opener: &Opener, to: Box<dyn Out>) -> Done {
    open(
        machine,
        &backup.folder.join(DATABASE_FILE),
        &opener.secret,
        &backup.manifest.database,
        to,
    )
}

/// What was true of the server when it was made.
#[derive(Serialize, Deserialize)]
struct Written<'a> {
    settings: std::borrow::Cow<'a, str>,
    facts: State,
}

/// The settings (a whole `.env`), and the facts of the state.
pub fn settings(machine: &Machine, backup: &Backup, opener: &Opener) -> Done<(Secret, State)> {
    let bucket = Bucket::new(MOST_SETTINGS);
    open(
        machine,
        &backup.folder.join(SETTINGS_FILE),
        &opener.secret,
        &backup.manifest.settings,
        bucket.out(),
    )?;
    let written: Written = serde_json::from_slice(&bucket.take())
        .map_err(|_| Fault::damaged("The settings in the backup aren't whole"))?;
    Ok((Secret::new(written.settings.into_owned()), written.facts))
}

/// One of members' files, as a backup names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub sum: Sum,
}

/// Members' files that a backup names, in order. Each is in [`Backup::pool`],
/// unless its members deleted it and it went to save room.
pub fn files(machine: &Machine, folder: &Path) -> Done<Vec<Listed>> {
    let text = machine.read_text(&folder.join(LIST), LONGEST_LIST)?;
    let text = text.ok_or_else(|| Fault::new(Kind::Gone, "It has no list of files"))?;
    let listed = |line: &str| {
        one_file(line).map(|(sum, name)| Listed {
            name: name.to_string(),
            sum,
        })
    };
    Ok(text.lines().filter_map(listed).collect())
}

/// Ends `out` after what was pushed into it, and gives the cause where the one
/// of the two ended for the other's sake.
pub fn ended<T>(pushed: Done<T>, out: Box<dyn Out>) -> Done<T> {
    match pushed {
        Ok(it) => out.finish().map(|()| it),
        Err(fault) if fault.is(Kind::Failed) => Err(out.finish().err().unwrap_or(fault)),
        Err(fault) => Err(fault),
    }
}

fn open(machine: &Machine, path: &Path, secret: &Secret, sum: &Sum, to: Box<dyn Out>) -> Done {
    let tally = Tally::default();
    let mut opening = tally.before(machine.programs.decrypt(secret, to)?);
    ended(machine.files.pour(path, &mut opening), opening)?;
    if tally.sum() == *sum {
        Ok(())
    } else {
        Err(not_as_written(path))
    }
}

// ---- Making one ----

/// How well a new one is looked at. In each case all of it is read back,
/// opened with a key made for this one time, and compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// As the hour wants it; once a day `Through` all the same.
    Usual,
    /// PostgreSQL reads the database through too. Before every change.
    Through,
}

/// The set that runs, as far as a backup holds it.
struct Ran {
    settings: Secret,
    version: Version,
    image: String,
}

/// The settings of the set that runs.
pub fn settings_now(machine: &Machine, state: &State) -> Done<BTreeMap<String, Secret>> {
    of_set(machine, state, ".env").map(|text| settings_in(&text))
}

fn of_set(machine: &Machine, state: &State, name: &str) -> Done<Secret> {
    let set = state
        .current
        .ok_or_else(|| Fault::new(Kind::Gone, "No server runs here yet"))?;
    let path = machine.places.set(set).join(name);
    machine
        .read_text(&path, MOST_SETTINGS as u64 / 4)?
        .ok_or_else(|| Fault::damaged(format!("{} isn't there", path.display())))
}

fn ran(machine: &Machine, state: &State) -> Done<Ran> {
    let image = of_set(machine, state, "image")?.trim().to_string();
    if image.is_empty() || image.contains(char::is_whitespace) {
        return Err(Fault::damaged("The set that runs names no image"));
    }
    Ok(Ran {
        settings: of_set(machine, state, ".env")?,
        version: of_set(machine, state, "version")?
            .trim()
            .parse()
            .map_err(Fault::damaged)?,
        image,
    })
}

/// Makes a backup, and clears away those whose time is over. After a fault
/// those before are as they were. Not while a change is open: what runs then
/// may be neither the old nor the new.
pub fn take(machine: &Machine, store: &mut Store, depth: Depth) -> Done<Backup> {
    if store.state().change.is_some() {
        return Err(Fault::failed(
            "A change of the server isn't finished, so no backup is made now",
        ));
    }
    let before = store.state().backup.clone();
    let (now, began) = (machine.clock.now(), machine.clock.uptime()?.seconds);
    let through = depth == Depth::Through
        || before
            .read_through
            .is_none_or(|last| !(0..DAY).contains(&now.since(last)));
    let made = store
        .write(|s| s.backup.tried = Some(now))
        .and_then(|()| make(machine, store, through));
    // What is left is quick, and leaves no half of anything.
    let _hold = machine.stop.hold();
    let rested = rest(machine, store);
    match made {
        Ok((made, mut all)) => {
            let seconds = machine.clock.uptime()?.seconds.saturating_sub(began);
            store.write(|s| {
                let at_rest = s.wanted != Wanted::Running;
                let backup = &mut s.backup;
                (backup.last, backup.seconds) = (Some(made.name.clone()), seconds);
                (backup.number, backup.at_rest) = (made.manifest.number, at_rest);
                backup.failed = None;
                if through {
                    backup.read_through = Some(now);
                }
            })?;
            all.whole.push(made.clone());
            let cleared = rested.and_then(|()| {
                let settings = settings_now(machine, store.state())?;
                keep::clear(machine, &settings, all, Some(&made.name), 0)
            });
            // It is a good backup all the same, and the next one tries again.
            if let Err(fault) = cleared {
                log::note(machine, &fault.during("After the backup, clearing up").what);
            }
            Ok(made)
        }
        Err(fault) => {
            let _ = keep::sweep(machine, &[]);
            let why = fault.what.clone();
            let word = word_of(machine, &fault);
            let _ = store.write(|s| {
                let backup = &mut s.backup;
                if fault.is(Kind::Stopped) {
                    // Broken off for somebody: it is due as it was.
                    backup.tried = before.tried;
                } else {
                    let since = before.failed.map_or(now, |failure| failure.since);
                    backup.failed = Some(Failure { since, why, word });
                }
            });
            Err(fault)
        }
    }
}

fn word_of(machine: &Machine, fault: &Fault) -> Word {
    match fault.kind {
        Kind::Full => Word::DiskFull,
        Kind::Away if machine.docker.about().is_err() => Word::Docker,
        Kind::Away => Word::Database,
        _ if key::read(machine).is_err() => Word::KeyDamaged,
        _ => Word::Other,
    }
}

fn make(machine: &Machine, store: &mut Store, through: bool) -> Done<(Backup, All)> {
    let keeper = key::read(machine)?;
    let ran = ran(machine, store.state())?;
    machine.ensure_folder(&machine.places.backups(), Access::SECRET)?;
    keep::sweep(machine, &[])?;
    wake(machine, store)?;
    let restoring = &store.state().restoring;
    let look = || {
        all(machine, &keeper).map(|all| All {
            restoring: restoring.clone(),
            ..all
        })
    };
    let mut all = look()?;
    let databases = machine.databases.list()?;
    let database = databases.iter().find(|database| database.name == DATABASE);
    let need = database
        .ok_or_else(|| Fault::new(Kind::Gone, "The server has no database"))?
        .bytes;
    if machine.files.room(&machine.places.backups())?.free < need.saturating_add(SPARE) {
        let settings = settings_now(machine, store.state())?;
        let wants = need.saturating_add(SPARE);
        keep::clear(machine, &settings, all, None, wants)?;
        all = look()?;
        has_room(machine, need)?;
    }
    let (now, uptime) = (machine.clock.now(), machine.clock.uptime()?);
    let name = free_name(machine, now)?;
    let part = machine.places.backup(&format!("{name}{PART}"));
    machine.files.make_folder(&part, Access::SECRET)?;
    // On the disk before anything goes into the pool: whoever finds a `.part`
    // looks there for what no backup names.
    machine.files.flush(&machine.places.backups())?;

    // Opens this one backup, so that it can be read back, and is then forgotten.
    let probe = machine.programs.new_key()?;
    let keys = [keeper.public.as_str(), probe.public.as_str()];
    let path = part.join(DATABASE_FILE);
    let (plain, database) = write(machine, &path, &keys, &mut |out| {
        machine.databases.dump(DATABASE, &LEFT_OUT, out)
    })?;
    let to: Box<dyn Out> = if through {
        machine.databases.read_through()?
    } else {
        Box::new(Nowhere)
    };
    read_back(machine, &path, &probe.secret, &plain, &database, to)?;

    let written = Secret::new(
        serde_json::to_string(&Written {
            settings: ran.settings.as_str().into(),
            facts: store.state().facts(),
        })
        .map_err(|e| Fault::failed(format!("The settings can't be written: {e}")))?,
    );
    let path = part.join(SETTINGS_FILE);
    let (plain, settings) = write(machine, &path, &keys, &mut |out| {
        Ok(out.write_all(written.as_bytes())?)
    })?;
    read_back(
        machine,
        &path,
        &probe.secret,
        &plain,
        &settings,
        Box::new(Nowhere),
    )?;

    // After the database: so each file it names and that is still there is in.
    let list = gather(machine, &part, all.whole.last())?;
    machine.write_new(&part.join(LIST), list.as_bytes(), Access::SECRET)?;
    let newest = all.whole.last().map(|backup| &backup.manifest);
    let highest = newest.map_or(0, |newest| newest.number);
    let manifest = Manifest {
        key: keeper.id.clone(),
        number: highest.max(store.state().backup.number) + 1,
        made: now,
        run: newest.map_or(0, |newest| {
            newest.run.saturating_add(newest.until(now, &uptime))
        }),
        uptime,
        version: ran.version,
        image: ran.image,
        database,
        settings,
        files: Sum::of(list.as_bytes()),
    };
    let text = manifest.text();
    machine.write_new(&part.join(MANIFEST), text.as_bytes(), Access::SECRET)?;
    let seal = keeper.seal.over(text.as_bytes());
    machine.write_new(
        &part.join(SEAL),
        format!("{seal}\n").as_bytes(),
        Access::SECRET,
    )?;
    machine.files.flush(&part)?;

    // As whoever needs it will read it.
    let read = look_at(machine, &part, &|id| keeper.seal_of(id))?.map_err(Fault::damaged)?;
    if read.manifest != manifest {
        return Err(not_as_written(&part.join(MANIFEST)));
    }
    check_one(machine, &part.join(LIST), &manifest.files)?;
    machine.stop.check()?;
    let folder = machine.places.backup(&name);
    machine.put_in_place(&part, &folder)?;
    Ok((
        Backup {
            name,
            folder,
            manifest,
        },
        all,
    ))
}

fn has_room(machine: &Machine, need: u64) -> Done {
    let free = machine.files.room(&machine.places.backups())?.free;
    if free >= need.saturating_add(SPARE) {
        return Ok(());
    }
    Err(Fault::new(
        Kind::Full,
        format!(
            "The disk is nearly full: a backup needs up to {} MB and has to leave 1 GB free, and {} MB are",
            need.div_ceil(1_000_000),
            free / 1_000_000
        ),
    ))
}

/// The time as a name. Where a clock that was put back gives one that is taken,
/// the next second that isn't: nothing is ever written over.
fn free_name(machine: &Machine, now: Moment) -> Done<String> {
    let taken = list(machine, &machine.places.backups())?;
    let mut at = now;
    loop {
        let name = at.stamp();
        if !taken.iter().any(|one| one.trim_end_matches(PART) == name) {
            return Ok(name);
        }
        at = at.plus(Duration::from_secs(1));
    }
}

/// Encrypts what `push` gives into a new file. The sums before and after.
fn write(
    machine: &Machine,
    path: &Path,
    keys: &[&str],
    push: &mut dyn FnMut(Sink) -> Done,
) -> Done<(Sum, Sum)> {
    let (plain, packed) = (Tally::default(), Tally::default());
    let file = machine.files.create(path, Access::SECRET)?;
    let mut out = plain.before(machine.programs.encrypt(keys, packed.before(file))?);
    ended(push(&mut out), out)?;
    Ok((plain.sum(), packed.sum()))
}

fn read_back(
    machine: &Machine,
    path: &Path,
    probe: &Secret,
    plain: &Sum,
    packed: &Sum,
    to: Box<dyn Out>,
) -> Done {
    let tally = Tally::default();
    open(machine, path, probe, packed, tally.before(to))
        .map_err(|fault| fault.during("The backup can't be read back"))?;
    if tally.sum() == *plain {
        Ok(())
    } else {
        Err(not_as_written(path))
    }
}

/// Has the pool hold each of members' files, and lists them.
///
/// What the last backup names is there, and was read then. Anything else that
/// lies there may be what a backup that broke off left, and is put there anew.
fn gather(machine: &Machine, part: &Path, last: Option<&Backup>) -> Done<String> {
    let from = machine
        .docker
        .volume(VOLUME)?
        .ok_or_else(|| Fault::new(Kind::Gone, "Members' files aren't on this machine"))?;
    let pool = machine.places.pool();
    machine.ensure_folder(&pool, Access::SECRET)?;
    let mut known: HashMap<String, Sum> = HashMap::new();
    if let Some(last) = last {
        // Where its list is damaged, each file is read and put there anew.
        let list = check_one(machine, &last.folder.join(LIST), &last.manifest.files)
            .and_then(|()| files(machine, &last.folder));
        let listed = of_backup(list)?.unwrap_or_default();
        known.extend(listed.into_iter().map(|file| (file.name, file.sum)));
    }
    let is_file = |look: &Option<Look>| look.as_ref().is_some_and(|look| look.form == Form::File);
    let (mut lines, mut new) = (String::new(), false);
    for name in machine
        .files
        .list(&from)?
        .iter()
        .filter(|name| is_plain(name))
    {
        machine.stop.check()?;
        let (source, place) = (from.join(name), pool.join(name));
        let look = machine.files.look(&source)?;
        let Some(look) = look.filter(|look| look.form == Form::File) else {
            continue;
        };
        let there = known.get(name).filter(|sum| sum.bytes == look.bytes);
        let there = match there {
            Some(sum) => {
                let held = machine.files.look(&place)?;
                (is_file(&held) && held.is_some_and(|held| held.bytes == sum.bytes)).then_some(sum)
            }
            None => None,
        };
        let sum = match there {
            Some(sum) => sum.clone(),
            None => match bring(machine, &source, look.bytes, &part.join("file"), &place) {
                Ok(sum) => sum,
                // Its members deleted it just now, which is what they wanted.
                Err(fault) if fault.is(Kind::Gone) => {
                    machine.files.remove(&part.join("file"))?;
                    continue;
                }
                Err(fault) => return Err(fault.during("Backing up members' files")),
            },
        };
        new |= there.is_none();
        lines += &format!("{} {} {name}\n", sum.sha256, sum.bytes);
    }
    if new {
        machine.files.flush(&pool)?;
    }
    Ok(lines)
}

/// Puts one file into the pool: as one more name for it, which takes no room
/// until its members delete it, or as a copy where the disk is another.
fn bring(machine: &Machine, source: &Path, bytes: u64, beside: &Path, place: &Path) -> Done<Sum> {
    machine.files.remove(beside)?;
    let mut copied = None;
    match machine.files.same_file(source, beside) {
        Ok(()) => machine.files.flush(beside)?,
        Err(fault) if fault.is(Kind::Failed) => {
            has_room(machine, bytes)?;
            machine.files.remove(beside)?;
            let tally = Tally::default();
            let mut out = tally.before(machine.files.create(beside, Access::SECRET)?);
            ended(machine.files.pour(source, &mut out), out)?;
            copied = Some(tally.sum());
        }
        Err(fault) => return Err(fault),
    }
    let tally = Tally::default();
    machine.files.pour(beside, &mut tally.over(&mut Nowhere))?;
    let sum = tally.sum();
    if copied.is_some_and(|copied| copied != sum) {
        return Err(not_as_written(beside));
    }
    machine.files.rename(beside, place)?;
    // Where both were the same file already, the system leaves both names.
    machine.files.remove(beside)?;
    Ok(sum)
}

/// Starts the database where the server is stopped, and notes that first.
fn wake(machine: &Machine, store: &mut Store) -> Done {
    if machine.databases.answers()? {
        return Ok(());
    }
    let away = || Fault::new(Kind::Away, "The database doesn't run");
    let parts = machine.parts_of("postgres")?;
    if parts.is_empty() {
        return Err(away());
    }
    if store.state().wanted != Wanted::Running {
        store.write(|s| s.backup.woke = true)?;
    }
    let ids: Vec<&str> = parts.iter().map(|part| part.id.as_str()).collect();
    machine.docker.start(&ids)?;
    for _ in 0..60 {
        if machine.databases.answers()? {
            return Ok(());
        }
        machine.clock.sleep(Duration::from_secs(1))?;
    }
    Err(away())
}

/// Stops the database again if it was started for a backup alone.
fn rest(machine: &Machine, store: &mut Store) -> Done {
    if !store.state().backup.woke {
        return Ok(());
    }
    if store.state().wanted != Wanted::Running {
        let parts = machine.parts_of("postgres")?;
        let running = parts.iter().filter(|part| part.is_kept_up());
        let ids: Vec<&str> = running.map(|part| part.id.as_str()).collect();
        if !ids.is_empty() {
            machine.docker.stop(&ids, Duration::from_secs(60))?;
        }
    }
    store.write(|s| s.backup.woke = false)
}

// ---- When ----

/// A setting that is a number from `least` to `most`, or else what it is where
/// nobody set it.
pub fn number(
    settings: &BTreeMap<String, Secret>,
    name: &str,
    (least, most): (u64, u64),
    unset: u64,
) -> u64 {
    settings
        .get(name)
        .and_then(|value| value.parse().ok())
        .filter(|number| (least..=most).contains(number))
        .unwrap_or(unset)
}

/// Every how many hours, by `MOOSE_BACKUP_EVERY`; None where it is `off`.
pub fn every(settings: &BTreeMap<String, Secret>) -> Option<u64> {
    let name = "MOOSE_BACKUP_EVERY";
    let off = settings
        .get(name)
        .is_some_and(|value| *value.as_str() == *"off");
    (!off).then(|| number(settings, name, (1, 24), 1))
}

/// Seconds from one backup to the next: so many hours, and ten times as long as
/// the last one took at least.
pub fn rhythm(state: &State, settings: &BTreeMap<String, Secret>) -> Option<u64> {
    every(settings).map(|hours| (hours * HOUR as u64).max(state.backup.seconds.saturating_mul(10)))
}

/// Whether the run each minute is to start one.
pub fn is_due(state: &State, settings: &BTreeMap<String, Secret>, now: Moment) -> bool {
    let Some(rhythm) = rhythm(state, settings) else {
        return false;
    };
    if state.change.is_some()
        || state.wanted == Wanted::Moved
        || (state.wanted == Wanted::Stopped && state.backup.at_rest)
    {
        return false;
    }
    is_over(state.backup.tried, rhythm, now)
}

/// Whether so many seconds went by since then. A time to come is of a clock
/// that was wrong, and counts for nothing.
pub fn is_over(since: Option<Moment>, seconds: u64, now: Moment) -> bool {
    since.is_none_or(|since| {
        let gone = now.since(since);
        gone < 0 || gone as u64 >= seconds
    })
}

/// Ends what a backup or a copy that was broken off left. For the run each
/// minute, which has the lock on changes, with no change open.
pub fn tidy(machine: &Machine, store: &mut Store) -> Done {
    let rested = rest(machine, store);
    let swept = keep::sweep(machine, &[])
        .and_then(|()| machine.files.remove(&beside(&machine.places.backup_key())));
    rested.and(swept).and(crate::copies::tidy(machine))
}

// ---- The commands ----

fn run(machine: &Machine, lock: &locks::Lock, depth: Depth) -> Done<Backup> {
    take(machine, &mut Store::open(machine, lock)?, depth)
}

/// `backup`, typed by somebody.
pub fn command(machine: &Machine) -> Exit {
    let talk = Talk::new(machine);
    let lock = locks::take(
        machine,
        locks::Which::Changes,
        "a backup",
        locks::PATIENCE,
        &mut |who| talk.say(&format!("Waiting for {who}")),
    );
    let made = lock.and_then(|lock| {
        talk.say("Backing up the database and members' files");
        run(machine, &lock, Depth::Through)
    });
    match made {
        Ok(made) => {
            talk.say(&made.words());
            Exit::Done
        }
        Err(fault) => talk.trouble(&Trouble::as_before(fault.what)),
    }
}

/// `work backup`, started by the timer. While something else is at work it
/// does nothing, and the next minute asks again.
pub fn work(machine: &Machine) -> Exit {
    let made = locks::try_take(machine, locks::Which::Changes, "a backup").and_then(|lock| {
        lock.map(|lock| run(machine, &lock, Depth::Usual))
            .transpose()
    });
    match made {
        Ok(_) => Exit::Done,
        Err(fault) => Talk::new(machine).trouble(&Trouble::as_before(fault.what)),
    }
}

#[cfg(test)]
#[path = "backup_tests.rs"]
pub mod tests;
