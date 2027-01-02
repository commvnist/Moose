//! A machine in memory for tests, with a disk, Docker, a database, systemd, a
//! releases' page, another machine and a clock. Every call is a numbered step
//! at which a test can break it in one of the [`Way`]s:
//!
//! ```text
//! let world = MadeUp::new();
//! world.break_at(7, Way::CutPower);
//! let end = world.run(|machine| command(machine));
//! world.run(|machine| tick(machine));
//! world.with(|w| assert!(w.docker.all_well()));
//! ```
//!
//! [`crate::walk`] does that for every step of a command. What a test makes up
//! itself goes in by [`MadeUp::with`], which is no step.

mod disk;
pub mod docker;
mod rest;
mod tests;

pub use disk::{Disk, Names};
pub use rest::{Keyboard, PASTE, Page, There, encrypted, opened};

use crate::{
    fault::{Done, Fault, Kind},
    machine::{Access, Files, Held, Look, Machine, Room, Stop, UnitState},
    pipe::{Out, Sink, too_big},
    places::Places,
    time::Moment,
};
use docker::Dockers;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

/// How a step breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// The program is killed before the step.
    StopBefore,
    /// The step is done, and the program is killed before it hears of it.
    StopAfter,
    /// The step isn't done, and the program is told so.
    Fail,
    /// The step is done, and the program is told that it isn't.
    FailAfter,
    /// From this step on the disk is full, until the test makes room.
    FullDisk,
    /// The power goes right after the step. What wasn't flushed is lost: data
    /// and names.
    CutPower,
    /// The same, but names got to the disk before the data.
    CutPowerNamesKept,
    /// Somebody presses Ctrl-C while the step runs.
    CtrlC,
}

impl Way {
    pub const ALL: [Way; 8] = [
        Way::StopBefore,
        Way::StopAfter,
        Way::Fail,
        Way::FailAfter,
        Way::FullDisk,
        Way::CutPower,
        Way::CutPowerNamesKept,
        Way::CtrlC,
    ];
}

/// How a program ended.
#[derive(Debug)]
pub enum End<T> {
    Ended(T),
    /// Killed, or the power went.
    Died,
    /// It went on as another program, which has its lock:
    /// [`Files::handed_lock`] gives it to the next [`MadeUp::run`].
    Became {
        program: PathBuf,
        args: Vec<String>,
    },
}

impl<T> End<T> {
    /// What it gave, where nothing was to break.
    #[track_caller]
    pub fn ended(self) -> T {
        match self {
            End::Ended(it) => it,
            End::Died => panic!("the program died"),
            End::Became { program, .. } => panic!("the program became {}", program.display()),
        }
    }
}

/// What a dying program throws. It runs no panic hook, so nothing is printed.
struct Died;
struct BecameAnother(PathBuf, Vec<String>);

/// What answers over HTTP besides the pages, by URL.
pub type Web = Arc<dyn Fn(&World, &str) -> Option<Page> + Send + Sync>;

#[derive(Clone)]
pub struct World {
    pub disk: Disk,
    pub docker: Dockers,
    /// What systemd knows, by unit.
    pub units: BTreeMap<String, UnitState>,
    /// Units that were started, in order.
    pub started: Vec<String>,
    /// What answers over HTTP, by URL.
    pub pages: BTreeMap<String, Page>,
    pub web: Web,
    /// The address a name leads to, and the machine's own.
    pub names: BTreeMap<String, String>,
    pub address: Option<String>,
    pub there: There,
    pub terminal: Keyboard,
    pub now: Moment,
    /// Seconds since the machine started, and how often it did.
    pub up: u64,
    pub boots: u32,
    /// Texts that must never be in an argument, in the log, on the screen or in
    /// a file that others may read. Keys and random secrets made here are added.
    pub secrets: BTreeSet<String>,
    /// Where one was all the same.
    pub leaks: Vec<String>,
    pub stop: Stop,
    /// Files whose lock is held, each until then (None: until it is given back).
    locks: BTreeMap<PathBuf, Option<Moment>>,
    handed: Option<PathBuf>,
    made: u64,
    /// The steps since the last `run` or `break_at`, by name.
    steps: Vec<String>,
    breaks: Option<(usize, Way)>,
    dead: bool,
}

impl World {
    /// Time goes by.
    pub fn pass(&mut self, how_long: Duration) {
        self.now = self.now.plus(how_long);
        self.up += how_long.as_secs();
        let now = self.now;
        self.locks
            .retain(|_, until| until.is_none_or(|until| until > now));
    }
    /// The lock on `path` is another program's for so many seconds.
    pub fn lock_for(&mut self, path: PathBuf, seconds: u64) {
        let until = self.now.plus(Duration::from_secs(seconds));
        self.locks.insert(path, Some(until));
    }
    /// The power goes and comes back.
    pub fn cut_power(&mut self, names: Names) {
        self.disk.cut_power(names);
        self.locks.clear();
        self.handed = None;
        self.now = self.now.plus(Duration::from_secs(30));
        (self.up, self.boots) = (30, self.boots + 1);
        self.docker.cut_power(self.now);
        for unit in self.units.values_mut() {
            unit.active = unit.enabled;
        }
    }
    fn docker_answers(&self) -> Done {
        if self.docker.away {
            Err(Fault::new(Kind::Away, "Docker doesn't answer"))
        } else {
            Ok(())
        }
    }
    /// A number that no other call gets.
    fn next(&mut self) -> u64 {
        self.made += 1;
        self.made
    }
}

/// Notes a leak if `text` holds a secret.
fn secret_free(world: &mut World, text: &str, place: &str) {
    if let Some(secret) = world
        .secrets
        .iter()
        .find(|secret| text.contains(secret.as_str()))
    {
        let leak = format!(
            "{place} holds a secret: {}",
            text.replace(secret.as_str(), "(the secret)")
        );
        world.leaks.push(leak);
    }
}

/// Copies of it are the same machine.
#[derive(Clone)]
pub struct MadeUp(Arc<Mutex<World>>);

impl Default for MadeUp {
    fn default() -> MadeUp {
        MadeUp::new()
    }
}

impl MadeUp {
    /// A machine with Docker and systemd, and the folders the program lives in.
    /// No server is installed.
    pub fn new() -> MadeUp {
        let mut disk = Disk::default();
        let places = Places::default();
        for folder in [
            places.host(),
            places.bin(),
            places.sets(),
            places.backups(),
            docker::FOLDER.into(),
            "/etc/systemd/system".into(),
            "/usr/local/bin".into(),
        ] {
            disk.set_folder(&folder);
        }
        MadeUp(Arc::new(Mutex::new(World {
            disk,
            docker: Dockers::new(),
            units: BTreeMap::new(),
            started: Vec::new(),
            pages: BTreeMap::new(),
            web: Arc::new(|_, _| None),
            names: BTreeMap::new(),
            address: None,
            there: There::default(),
            terminal: Keyboard::default(),
            now: Moment(1_798_812_192),
            up: 5_000,
            boots: 1,
            secrets: BTreeSet::new(),
            leaks: Vec::new(),
            stop: Stop::default(),
            locks: BTreeMap::new(),
            handed: None,
            made: 0,
            steps: Vec::new(),
            breaks: None,
            dead: false,
        })))
    }

    /// Another machine, just as this one is now: for a test that needs many that
    /// took long to get there.
    pub fn another(&self) -> MadeUp {
        let world = World {
            stop: Stop::default(),
            ..self.with(|w| w.clone())
        };
        MadeUp(Arc::new(Mutex::new(world)))
    }

    pub fn machine(&self) -> Machine {
        Machine {
            places: self.machine_places(),
            stop: self.with(|w| w.stop.clone()),
            files: Box::new(self.clone()),
            docker: Box::new(self.clone()),
            databases: Box::new(self.clone()),
            programs: Box::new(self.clone()),
            net: Box::new(self.clone()),
            units: Box::new(self.clone()),
            clock: Box::new(self.clone()),
            terminal: Box::new(self.clone()),
        }
    }
    pub fn machine_places(&self) -> Places {
        Places::default()
    }

    /// Looks at the machine or changes it, which is no step.
    pub fn with<T>(&self, act: impl FnOnce(&mut World) -> T) -> T {
        act(&mut self.world())
    }

    fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next steps are numbered from 1, and number `step` breaks. Once.
    pub fn break_at(&self, step: usize, way: Way) {
        self.with(|w| (w.steps, w.breaks) = (Vec::new(), Some((step, way))));
    }

    /// Runs `program` to its end or its death. Its locks are free after, and
    /// the next program was asked nothing yet.
    pub fn run<T>(&self, program: impl FnOnce(&Machine) -> T) -> End<T> {
        self.with(|w| (w.dead, w.stop) = (false, Stop::default()));
        let machine = self.machine();
        let end = catch_unwind(AssertUnwindSafe(|| program(&machine)));
        self.with(|w| {
            (w.dead, w.breaks, w.steps) = (false, None, Vec::new());
            w.locks.retain(|_, until| until.is_some());
        });
        match end {
            Ok(it) => End::Ended(it),
            Err(thrown) => match thrown.downcast::<BecameAnother>() {
                Ok(became) => End::Became {
                    program: became.0,
                    args: became.1,
                },
                Err(thrown) if thrown.is::<Died>() => End::Died,
                Err(thrown) => resume_unwind(thrown),
            },
        }
    }

    /// Runs `program` unbroken, and says how many steps it took.
    pub fn count<T>(&self, program: impl FnOnce(&Machine) -> T) -> (T, usize) {
        let mut steps = 0;
        self.with(|w| (w.steps, w.breaks) = (Vec::new(), None));
        let end = self.run(|machine| {
            let it = program(machine);
            steps = self.with(|w| w.steps.len());
            it
        });
        (end.ended(), steps)
    }

    fn die<T>(&self) -> Done<T> {
        // What is dropped on the way out may call once more, in vain.
        if std::thread::panicking() {
            return Err(Fault::stopped());
        }
        resume_unwind(Box::new(Died))
    }

    /// One step: done, or broken as the test wants.
    fn step<T>(&self, name: impl Into<String>, act: impl FnOnce(&mut World) -> Done<T>) -> Done<T> {
        let mut world = self.world();
        if world.dead {
            drop(world);
            return self.die();
        }
        world.steps.push(name.into());
        let way = world
            .breaks
            .filter(|(step, _)| *step == world.steps.len())
            .map(|(_, way)| way);
        let Some(way) = way else {
            return act(&mut world);
        };
        let broken = || Fault::failed("It was made to fail here");
        let names = match way {
            Way::Fail => return Err(broken()),
            Way::FailAfter => return act(&mut world).and(Err(broken())),
            Way::FullDisk => {
                world.disk.full = true;
                return act(&mut world);
            }
            Way::CtrlC => {
                world.stop.ask();
                return act(&mut world);
            }
            Way::StopBefore => None,
            Way::StopAfter => {
                let _ = act(&mut world);
                None
            }
            Way::CutPower | Way::CutPowerNamesKept => {
                let _ = act(&mut world);
                Some(if way == Way::CutPower {
                    Names::Lost
                } else {
                    Names::Kept
                })
            }
        };
        if let Some(names) = names {
            world.cut_power(names);
        }
        world.dead = true;
        drop(world);
        self.die()
    }

    /// A step that may take long, and so is broken off when the program is
    /// asked to stop.
    fn long<T>(&self, name: impl Into<String>, act: impl FnOnce(&mut World) -> Done<T>) -> Done<T> {
        self.step(name, |w| {
            w.stop.check()?;
            act(w)
        })
    }

    /// The names of the steps of the program that runs.
    pub fn steps(&self) -> Vec<String> {
        self.with(|w| w.steps.clone())
    }
}

// ---- Files ----

impl Files for MadeUp {
    fn look(&self, path: &Path) -> Done<Option<Look>> {
        self.step(format!("look {}", path.display()), |w| {
            Ok(w.disk.look(path))
        })
    }
    fn list(&self, folder: &Path) -> Done<Vec<String>> {
        self.step(format!("list {}", folder.display()), |w| {
            w.disk.list(folder)
        })
    }
    fn read(&self, path: &Path, most: u64) -> Done<Vec<u8>> {
        self.step(format!("read {}", path.display()), |w| {
            let data = w.disk.read(path)?;
            if data.len() as u64 > most {
                Err(too_big(most))
            } else {
                Ok(data)
            }
        })
    }
    fn pour(&self, path: &Path, out: Sink) -> Done<u64> {
        let data = self.step(format!("pour {}", path.display()), |w| w.disk.read(path))?;
        out.write_all(&data)?;
        Ok(data.len() as u64)
    }
    fn create(&self, path: &Path, access: Access) -> Done<Box<dyn Out>> {
        let file = self.step(format!("create {}", path.display()), |w| {
            let now = w.now;
            w.disk.create(path, access, now)
        })?;
        Ok(Box::new(Written {
            world: self.clone(),
            file,
            path: path.to_path_buf(),
        }))
    }
    fn go_on(&self, path: &Path) -> Done<Box<dyn Out>> {
        let file = self.step(format!("go on with {}", path.display()), |w| {
            w.disk.file(path)
        })?;
        Ok(Box::new(Written {
            world: self.clone(),
            file,
            path: path.to_path_buf(),
        }))
    }
    fn append(&self, path: &Path, data: &[u8], access: Access) -> Done {
        self.step(format!("append to {}", path.display()), |w| {
            let now = w.now;
            if path == Places::default().log() {
                secret_free(w, &String::from_utf8_lossy(data), "the log");
            }
            let file = match w.disk.file(path) {
                Err(fault) if fault.is(Kind::Gone) => w.disk.create(path, access, now)?,
                file => file?,
            };
            w.disk.write(file, data, now)
        })
    }
    fn overwrite(&self, path: &Path, at: u64, data: &[u8]) -> Done {
        self.step(format!("overwrite {}", path.display()), |w| {
            let now = w.now;
            w.disk.overwrite(path, at, data, now)
        })
    }
    fn flush(&self, path: &Path) -> Done {
        self.step(format!("flush {}", path.display()), |w| {
            w.disk.flush_path(path)
        })
    }
    fn flush_disk(&self, path: &Path) -> Done {
        self.step(format!("flush the disk of {}", path.display()), |w| {
            w.disk.keep_all();
            w.docker
                .images
                .values_mut()
                .for_each(|image| image.kept = true);
            Ok(())
        })
    }
    fn rename(&self, from: &Path, to: &Path) -> Done {
        self.step(
            format!("rename {} to {}", from.display(), to.display()),
            |w| w.disk.rename(from, to),
        )
    }
    fn link(&self, target: &Path, at: &Path) -> Done {
        self.step(
            format!("link {} to {}", at.display(), target.display()),
            |w| {
                let now = w.now;
                w.disk.link(target, at, now)
            },
        )
    }
    fn read_link(&self, path: &Path) -> Done<PathBuf> {
        self.step(format!("read the link {}", path.display()), |w| {
            w.disk.read_link(path)
        })
    }
    fn same_file(&self, from: &Path, to: &Path) -> Done {
        self.step(
            format!("name {} {} too", from.display(), to.display()),
            |w| w.disk.same_file(from, to),
        )
    }
    fn make_folder(&self, path: &Path, access: Access) -> Done {
        self.step(format!("make the folder {}", path.display()), |w| {
            let now = w.now;
            w.disk.make_folder(path, access, now)
        })
    }
    fn remove(&self, path: &Path) -> Done {
        self.step(format!("remove {}", path.display()), |w| {
            w.disk.remove(path, false)
        })
    }
    fn remove_all(&self, folder: &Path) -> Done {
        self.step(format!("remove all of {}", folder.display()), |w| {
            w.disk.remove(folder, true)
        })
    }
    fn room(&self, path: &Path) -> Done<Room> {
        self.step(format!("room at {}", path.display()), |w| Ok(w.disk.room()))
    }
    fn lock(&self, path: &Path) -> Done<Option<Box<dyn Held>>> {
        let got = self.step(format!("lock {}", path.display()), |w| {
            if w.locks.contains_key(path) {
                return Ok(false);
            }
            if !w.disk.is_there(path) {
                let now = w.now;
                w.disk.create(path, Access::SECRET, now)?;
            }
            w.locks.insert(path.to_path_buf(), None);
            Ok(true)
        })?;
        Ok(got.then(|| self.held(path)))
    }
    fn handed_lock(&self, path: &Path) -> Done<Option<Box<dyn Held>>> {
        let got = self.step("the lock that was handed over", |w| {
            let Some(handed) = w.handed.take_if(|handed| handed.as_path() == path) else {
                return Ok(false);
            };
            w.locks.insert(handed, None);
            Ok(true)
        })?;
        Ok(got.then(|| self.held(path)))
    }
}

impl MadeUp {
    fn held(&self, path: &Path) -> Box<dyn Held> {
        Box::new(OneLock {
            world: self.clone(),
            path: path.to_path_buf(),
        })
    }
}

struct OneLock {
    world: MadeUp,
    path: PathBuf,
}

impl Held for OneLock {
    fn note(&self, what: &str) -> Done {
        self.world.step("note what the lock is for", |w| {
            let file = w.disk.file(&self.path)?;
            let now = w.now;
            if w.disk.full {
                return Err(Fault::new(Kind::Full, "No space left on the disk"));
            }
            w.disk.rewrite(file, what.as_bytes(), now);
            Ok(())
        })
    }
    fn number(&self) -> i32 {
        3
    }
}

impl Drop for OneLock {
    fn drop(&mut self) {
        self.world.with(|w| w.locks.remove(&self.path));
    }
}

/// A file that is being written.
struct Written {
    world: MadeUp,
    file: usize,
    path: PathBuf,
}

impl Write for Written {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let name = format!("write into {}", self.path.display());
        self.world.step(name, |w| {
            let now = w.now;
            w.disk.write(self.file, data, now)
        })?;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Out for Written {
    fn finish(self: Box<Self>) -> Done {
        self.world
            .step(format!("flush {}", self.path.display()), |w| {
                w.disk.flush(self.file);
                Ok(())
            })
    }
}
