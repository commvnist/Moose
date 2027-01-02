//! The border to the world. Everything the program does to the machine, and
//! all it learns of it, goes through these traits; the real ones are in
//! `real`, and the ones tests run on in `made_up`.
//!
//! A trait says what is wanted ("rename these databases"), not which program
//! does it, so the made-up machine needs to know no other program's language.
//! Each call is one step: it is done or it isn't, and the machine may stop
//! between any two. What takes several (a file that is whole or not there) is
//! put together here, out of single steps: [`Machine::put`] and the like.
//!
//! While the program was asked to stop, whatever takes long ends with
//! [`Kind::Stopped`](crate::fault::Kind::Stopped), unless [`Stop::hold`] is in
//! force. Files never do.

#[cfg(test)]
pub mod made_up;
#[cfg(target_os = "linux")]
pub mod real;
mod stop;

pub use stop::{Holding, Stop};

use crate::{
    fault::{Done, Fault, Kind},
    pipe::{Out, Sink},
    places::Places,
    time::Moment,
};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use zeroize::Zeroizing;

/// Text that is wiped from memory once it isn't needed.
pub type Secret = Zeroizing<String>;

pub struct Machine {
    pub places: Places,
    pub stop: Stop,
    pub files: Box<dyn Files>,
    pub docker: Box<dyn Docker>,
    pub databases: Box<dyn Databases>,
    pub programs: Box<dyn Programs>,
    pub net: Box<dyn Net>,
    pub units: Box<dyn Units>,
    pub clock: Box<dyn Clock>,
    pub terminal: Box<dyn Terminal>,
}

// ---- Files ----

/// Who may do what with a file or folder, from the moment it exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    /// Of a file. A folder can also be entered by whoever may read it.
    pub mode: u32,
    /// User and group, where that isn't root.
    pub owner: Option<(u32, u32)>,
}

impl Access {
    /// For root alone: 600, and 700 for a folder.
    pub const SECRET: Access = Access {
        mode: 0o600,
        owner: None,
    };
    /// Everybody may read it: 644 and 755.
    pub const OPEN: Access = Access {
        mode: 0o644,
        owner: None,
    };
    /// A program: 755.
    pub const PROGRAM: Access = Access {
        mode: 0o755,
        owner: None,
    };

    pub const fn owned_by(self, user: u32, group: u32) -> Access {
        Access {
            mode: self.mode,
            owner: Some((user, group)),
        }
    }
    pub const fn of_folder(self) -> u32 {
        self.mode | (self.mode & 0o444) >> 2
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    File,
    Folder,
    Link,
    /// A pipe, a device and so on.
    Other,
}

/// What is at a path, without following a link there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub form: Form,
    pub bytes: u64,
    /// The lowest twelve bits.
    pub mode: u32,
    pub user: u32,
    pub changed: Moment,
    /// How many names the file has.
    pub names: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    pub free: u64,
    pub whole: u64,
}

/// Files and folders. New names, and names that went, are on the disk only
/// after [`flush`](Files::flush) of the folder they are in; what a file holds,
/// after `flush` of the file or [`Out::finish`].
pub trait Files: Send + Sync {
    /// None if nothing is there.
    fn look(&self, path: &Path) -> Done<Option<Look>>;
    /// The names in a folder, in order. A name that isn't UTF-8 is a fault.
    fn list(&self, folder: &Path) -> Done<Vec<String>>;
    /// A whole file of at most `most` bytes. At the end of the path it follows
    /// no link and opens no pipe.
    fn read(&self, path: &Path, most: u64) -> Done<Vec<u8>>;
    /// The same for a file of any length, into `out`. Gives its length.
    fn pour(&self, path: &Path, out: Sink) -> Done<u64>;
    /// A new file. It is there at once, with that access.
    fn create(&self, path: &Path, access: Access) -> Done<Box<dyn Out>>;
    /// Goes on at the end of a file that is there.
    fn go_on(&self, path: &Path) -> Done<Box<dyn Out>>;
    /// Adds a few lines, and makes the file if it isn't there. Not flushed.
    fn append(&self, path: &Path, data: &[u8], access: Access) -> Done;
    /// Writes over a part of a file in its place, so that it takes no more
    /// room, and never makes it longer. Not flushed.
    fn overwrite(&self, path: &Path, at: u64, data: &[u8]) -> Done;
    /// Has the disk hold what a file holds, or the names in a folder.
    fn flush(&self, path: &Path) -> Done;
    /// The same for the whole file system `path` is on.
    fn flush_disk(&self, path: &Path) -> Done;
    /// Takes the place of a file that is there. On one file system only.
    fn rename(&self, from: &Path, to: &Path) -> Done;
    /// A link at `at` that holds `target`.
    fn link(&self, target: &Path, at: &Path) -> Done;
    fn read_link(&self, path: &Path) -> Done<PathBuf>;
    /// One more name for the same file.
    fn same_file(&self, from: &Path, to: &Path) -> Done;
    /// Not those above it.
    fn make_folder(&self, path: &Path, access: Access) -> Done;
    /// A file, a link or an empty folder. Nothing there is fine.
    fn remove(&self, path: &Path) -> Done;
    /// A folder with all that is in it, following no link. Nothing there is fine.
    fn remove_all(&self, folder: &Path) -> Done;
    fn room(&self, path: &Path) -> Done<Room>;
    /// The lock on this file, which is made if need be; None while another
    /// program has it. The system frees it when this program ends, however it does.
    fn lock(&self, path: &Path) -> Done<Option<Box<dyn Held>>>;
    /// The lock that [`Programs::become_program`] handed to this program, if it did.
    fn handed_lock(&self, path: &Path) -> Done<Option<Box<dyn Held>>>;
}

/// A lock, until it is dropped.
pub trait Held: Send {
    /// Writes into the lock's file what it is held for.
    fn note(&self, what: &str) -> Done;
    /// Its number in this program, to hand it to the one that takes over.
    fn number(&self) -> i32;
}

// ---- Docker ----

/// The label of everything that belongs to the server.
pub const PROJECT: &str = "moose";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct About {
    /// Of Docker itself: 28.1.1
    pub version: String,
    /// Of Compose, or None where it isn't installed.
    pub compose: Option<String>,
    /// Where Docker keeps images and volumes.
    pub folder: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Starting,
    Well,
    Ill,
}

/// One container of the server, running or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub id: String,
    /// Its name in compose.yaml: postgres, moosed, caddy ...
    pub service: String,
    pub image_id: String,
    /// The image's name as the settings had it.
    pub image: String,
    pub running: bool,
    /// It ended, and Docker is about to start it again by itself.
    pub returns: bool,
    /// None for a container without a check of its own.
    pub health: Option<Health>,
    /// How many checks in a row failed.
    pub failing: u32,
    pub started: Option<Moment>,
    pub restarts: u32,
    pub ended_with: i32,
    /// Of the settings it was made from, to compare with [`Planned::hash`].
    pub hash: String,
}

impl Part {
    /// It runs, or will in a moment unless it is stopped.
    pub fn is_kept_up(&self) -> bool {
        self.running || self.returns
    }
    /// It runs, and nothing says that it is ill or still starting.
    pub fn is_well(&self) -> bool {
        self.running && matches!(self.health, None | Some(Health::Well))
    }
}

/// What compose.yaml and the settings together ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub service: String,
    pub image: String,
    pub hash: String,
}

/// The files that describe the server's containers.
#[derive(Clone, Debug)]
pub struct Project {
    /// What paths in the files begin at; the same for every set, so that
    /// nothing is made anew for a path that changed.
    pub folder: PathBuf,
    /// The settings. Never given as anything but a path.
    pub env: PathBuf,
    /// compose.yaml, and the owner's own files after it.
    pub files: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub struct Up<'a> {
    /// None named: all.
    pub services: &'a [&'a str],
    /// Until each is well, for so long at most.
    pub wait: Option<Duration>,
    /// Leaves alone what the named ones depend on.
    pub alone: bool,
    /// Makes them anew though nothing changed.
    pub anew: bool,
    /// Makes them and doesn't start them.
    pub only_make: bool,
    /// Removes containers of services that the files no longer have.
    pub tidy: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub id: String,
    /// `name:tag`, all it has.
    pub names: Vec<String>,
    pub bytes: u64,
}

/// A container beside the server, for one task.
#[derive(Clone, Debug, Default)]
pub struct Errand<'a> {
    pub image: &'a str,
    pub args: &'a [&'a str],
    /// In place of the image's own program.
    pub program: Option<&'a str>,
    /// Without one it has no network.
    pub network: Option<&'a str>,
    /// As Docker writes them: 80:80, 7882:7882/udp
    pub ports: &'a [&'a str],
    /// Settings, where it needs some: a file, as they may be secret.
    pub env: Option<&'a Path>,
}

/// No image is ever fetched unasked: what isn't there is a fault, and
/// [`load`](Docker::load) or [`pull`](Docker::pull) gets it.
pub trait Docker: Send + Sync {
    /// [`Kind::Away`](crate::fault::Kind::Away) if Docker doesn't answer, as
    /// from every other call.
    fn about(&self) -> Done<About>;
    /// All the server's containers, without those for one task.
    fn parts(&self) -> Done<Vec<Part>>;
    fn plan(&self, project: &Project) -> Done<Vec<Planned>>;
    /// Makes and starts containers; those that changed, anew. What doesn't get
    /// well in time is a fault of the kind `Slow` or `Failed`.
    fn up(&self, project: &Project, how: &Up) -> Done;
    /// Removes all the server's containers and networks, those for one task
    /// too, and no data. Needs none of its files.
    fn down(&self) -> Done;
    fn start(&self, ids: &[&str]) -> Done;
    /// Asks them to end, and ends them after `patience`.
    fn stop(&self, ids: &[&str], patience: Duration) -> Done;
    fn restart(&self, id: &str, patience: Duration) -> Done;
    fn remove(&self, ids: &[&str]) -> Done;
    /// Runs a program in a container with `input`, and gives what it printed,
    /// `most` bytes at most. Neither `args` nor the fault may hold a secret.
    fn exec(&self, id: &str, args: &[&str], input: &[u8], most: usize) -> Done<String>;
    /// One setting a container was made with.
    fn setting(&self, id: &str, name: &str) -> Done<Option<Secret>>;
    /// What a container wrote since then, or its last lines, or both bounds.
    fn logs(
        &self,
        id: &str,
        since: Option<Moment>,
        last: Option<u32>,
        follow: bool,
        out: Sink,
    ) -> Done;
    /// A service of the project once, by itself, to its end: `moosed check-config`.
    fn run_service(
        &self,
        project: &Project,
        service: &str,
        args: &[&str],
        most: usize,
    ) -> Done<String>;
    /// A container beside the server, to its end; gives what it printed.
    fn run(&self, errand: &Errand, most: usize) -> Done<String>;
    /// The same, left running under a name. One of that name is removed before.
    fn run_on(&self, name: &str, errand: &Errand) -> Done;
    /// Removes containers by name; those not there are fine.
    fn remove_named(&self, name: &str) -> Done;
    fn images(&self) -> Done<Vec<Image>>;
    /// None if Docker has none of that name or id.
    fn image(&self, name: &str) -> Done<Option<Image>>;
    /// The images in a file. They are on the disk only after
    /// [`Files::flush_disk`] of [`About::folder`].
    fn load(&self, file: &Path) -> Done;
    fn pull(&self, name: &str) -> Done;
    /// One more name for an image; an image that had it loses it.
    fn name_image(&self, from: &str, name: &str) -> Done;
    /// Takes a name away, and the image with its last one. Not there is fine.
    fn remove_image(&self, name: &str) -> Done;
    /// The folder of a volume, None if there is none.
    fn volume(&self, name: &str) -> Done<Option<PathBuf>>;
    /// The names of all volumes with the label of the server's project, which another
    /// project of that name has too: see [`is_our_volume`](crate::sets::is_our_volume).
    fn volumes(&self) -> Done<Vec<String>>;
    /// Not there is fine.
    fn remove_volume(&self, name: &str) -> Done;
}

// ---- The databases ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Database {
    pub name: String,
    pub bytes: u64,
    /// False for one that was being deleted when the power went.
    pub whole: bool,
}

/// PostgreSQL in its container. Names are small letters, digits and `_`.
/// [`Kind::Away`](crate::fault::Kind::Away) while it doesn't run.
pub trait Databases: Send + Sync {
    /// Whether it takes connections.
    fn answers(&self) -> Done<bool>;
    fn list(&self) -> Done<Vec<Database>>;
    /// The whole database, packed, without the rows of the tables named.
    fn dump(&self, name: &str, without: &[&str], out: Sink) -> Done;
    /// Takes a dump and reads it through, keeping nothing.
    fn read_through(&self) -> Done<Box<dyn Out>>;
    fn create(&self, name: &str) -> Done;
    /// A new database `to` with all that is in `from`, whose connections it
    /// ends. It is there whole or not at all.
    fn copy(&self, from: &str, to: &str) -> Done;
    /// Takes a dump into an empty database. Any error ends it.
    fn load(&self, name: &str) -> Done<Box<dyn Out>>;
    /// Ends its connections first. Not there is fine.
    fn remove(&self, name: &str) -> Done;
    /// From, to: all of them or none, in this order. Ends the connections to
    /// them first.
    fn rename(&self, pairs: &[(&str, &str)]) -> Done;
    /// Runs SQL in one database and gives its rows, a line each with `|`
    /// between columns. It goes in by stdin.
    fn ask(&self, name: &str, sql: &str) -> Done<String>;
}

// ---- Other programs ----

/// A key for backups: age's post-quantum kind.
pub struct BackupKey {
    /// AGE-SECRET-KEY-PQ-1...
    pub secret: Secret,
    /// age1pq1..., with which anybody can encrypt and nobody can open.
    pub public: String,
}

pub trait Programs: Send + Sync {
    fn random(&self, into: &mut [u8]) -> Done;
    fn new_key(&self) -> Done<BackupKey>;
    /// The public half of a secret one. `Refused` if it is none.
    fn public_half(&self, secret: &Secret) -> Done<String>;
    /// What goes in comes out encrypted into `to`, for each of the public keys.
    fn encrypt(&self, public: &[&str], to: Box<dyn Out>) -> Done<Box<dyn Out>>;
    /// What goes in comes out opened. `Refused` with the wrong key, `Damaged`
    /// if it was cut short or changed, which may show only at `finish`.
    fn decrypt(&self, secret: &Secret, to: Box<dyn Out>) -> Done<Box<dyn Out>>;
    /// These names in `folder`, files and whole folders, as one tar.
    fn pack(&self, folder: &Path, names: &[&str], out: Sink) -> Done;
    /// Takes a tar into a folder that is there. Nothing gets outside of it, and
    /// all of it belongs to root.
    fn unpack(&self, folder: &Path) -> Done<Box<dyn Out>>;
    /// Takes a tar packed with gzip, and these files alone out of it, into a
    /// folder that is there. All the rest in it is left.
    fn take_out(&self, folder: &Path, names: &[&str]) -> Done<Box<dyn Out>>;
    /// Whether a program can start here: it says its version and ends well.
    fn starts(&self, program: &Path) -> Done;
    /// What a `moose-host` elsewhere says when asked for its version: whether
    /// it can start here at all.
    fn version_of(&self, program: &Path) -> Done<String>;
    /// Where this program itself lies.
    fn own(&self) -> Done<PathBuf>;
    /// Ends this program and goes on as `program`, which gets the lock by
    /// [`Files::handed_lock`]. Comes back only with a fault.
    fn become_program(&self, program: &Path, args: &[String], lock: Box<dyn Held>) -> Fault;
}

// ---- The network ----

/// One question over HTTP(S), which follows no redirect.
#[derive(Clone, Debug)]
pub struct Ask<'a> {
    /// It may hold a secret, such as the door of a private server.
    pub url: &'a str,
    /// At most so much of the answer.
    pub most: usize,
    pub limit: Duration,
    /// Takes this address for the name in `url`.
    pub at: Option<&'a str>,
    /// Takes a certificate that nobody vouches for.
    pub any_certificate: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub code: u16,
    /// Names in small letters.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Certificate {
    pub from: Moment,
    pub until: Moment,
}

/// The machine that backups are copied to, and the key that lets this one in.
#[derive(Clone, Debug)]
pub struct Other {
    /// user@machine
    pub who: String,
    pub port: u16,
    /// The private key; its public half is beside it, with `.pub`.
    pub key: PathBuf,
    /// The one line that says which machine it is.
    pub known: PathBuf,
}

pub trait Net: Send + Sync {
    /// Any answer is fine, also 500. `Away` without one, `Refused` for a
    /// certificate that isn't good.
    fn ask(&self, ask: &Ask) -> Done<Answer>;
    /// A file from byte `from` on, `most` bytes of it at most, following
    /// redirects. `Gone` if the page says it isn't there; `Cut` if it broke off
    /// and another call may go on behind what came.
    fn fetch(&self, url: &str, from: u64, most: u64, limit: Duration, out: Sink) -> Done;
    /// The certificate `domain` shows, good or not.
    fn certificate(&self, domain: &str) -> Done<Certificate>;
    /// The addresses a name leads to, as this machine finds them. None is no fault.
    fn addresses(&self, name: &str) -> Done<Vec<String>>;
    /// The address this machine itself has on its way out, if it has one.
    fn own_address(&self) -> Done<Option<String>>;
    /// The line by which `machine` is known from now on, as it says itself.
    fn host_key(&self, machine: &str, port: u16) -> Done<String>;
    /// What a person compares: SHA256:...
    fn fingerprint(&self, host_key: &str) -> Done<String>;
    /// A new key at `path`, and its public half beside it.
    fn new_login(&self, path: &Path) -> Done;
    /// Sends the folders `only` names in `folder`, as far as what is in them
    /// isn't there by name yet. Nothing there is changed or deleted.
    /// Which folder it goes to is written there, beside the key. `Away`,
    /// `Refused` and `Full` are the other machine's.
    fn copy(&self, folder: &Path, only: &[&str], to: &Other) -> Done;
}

// ---- systemd ----

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnitState {
    /// It starts with the machine.
    pub enabled: bool,
    /// It runs, or a timer waits.
    pub active: bool,
    pub failed: bool,
}

/// The files of units are written with [`Files`].
pub trait Units: Send + Sync {
    /// Whether systemd runs this machine.
    fn are_there(&self) -> bool;
    /// Has systemd read the units' files again.
    fn reload(&self) -> Done;
    fn state(&self, unit: &str) -> Done<UnitState>;
    /// From the next start of the machine on, and now.
    fn enable(&self, unit: &str) -> Done;
    fn disable(&self, unit: &str) -> Done;
    /// Doesn't wait for it to end. One that runs already is fine.
    fn start(&self, unit: &str) -> Done;
    /// Asks it to end, and waits until it has.
    fn stop(&self, unit: &str) -> Done;
}

// ---- The clock ----

/// A point in time that no one can set: which start of the machine, and how
/// long after it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Uptime {
    pub boot: String,
    pub seconds: u64,
}

pub trait Clock: Send + Sync {
    /// By the clock, which may be wrong and may jump.
    fn now(&self) -> Moment;
    fn uptime(&self) -> Done<Uptime>;
    /// How many seconds the machine's own time of day is ahead of UTC.
    fn ahead(&self) -> Done<i64>;
    /// Ends early, with `Stopped`, when the program is asked to stop.
    fn sleep(&self, how_long: Duration) -> Done;
}

// ---- Whoever typed the command ----

pub trait Terminal: Send + Sync {
    /// A line to stdout, or to stderr (`aside`). Nobody there to read it is fine.
    fn say(&self, text: &str, aside: bool);
    /// Shows a secret to whoever typed the command, such as a new backup key:
    /// the one way for it onto the screen.
    fn show(&self, secret: &Secret);
    /// Whether somebody can be asked.
    fn is_there(&self) -> bool;
    /// Asks at the terminal itself, never at stdin, and waits 5 minutes at
    /// most. None if there is no terminal or no answer.
    fn ask(&self, question: &str) -> Done<Option<String>>;
    /// The same, without showing what is typed.
    fn ask_secret(&self, question: &str) -> Done<Option<Secret>>;
    /// All of stdin: a key from a script, or what `import -` takes.
    fn input(&self, out: Sink) -> Done<u64>;
    /// Whether stdout is a screen, which is no place for data.
    fn is_screen(&self) -> bool;
    /// Stdout for data, as `export -` needs it.
    fn output(&self) -> Box<dyn Out>;
}

// ---- Put together out of single steps ----

/// A name for what is being written beside `path`.
pub fn beside(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    path.with_file_name(name)
}

fn folder_of(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("/"))
}

impl Machine {
    /// Writes a small file that is whole or as it was before, whatever happens:
    /// written beside, on the disk, renamed, the name on the disk.
    pub fn put(&self, path: &Path, data: &[u8], access: Access) -> Done {
        let new = beside(path);
        self.files.remove(&new)?;
        let put = self
            .write_new(&new, data, access)
            .and_then(|()| self.put_in_place(&new, path));
        if put.is_err() {
            let _ = self.files.remove(&new);
        }
        put
    }

    /// A file where none is, on the disk. Its name is so only once its folder
    /// is flushed, which whoever writes several does once.
    pub fn write_new(&self, path: &Path, data: &[u8], access: Access) -> Done {
        let mut out = self.files.create(path, access)?;
        out.write_all(data)?;
        out.finish()
    }

    /// Gives what is at `new`, and on the disk already, the name `path`.
    pub fn put_in_place(&self, new: &Path, path: &Path) -> Done {
        self.files.rename(new, path)?;
        self.files.flush(folder_of(path))
    }

    /// Points the link at `path` at something else, in one step.
    pub fn put_link(&self, target: &Path, path: &Path) -> Done {
        let new = beside(path);
        self.files.remove(&new)?;
        let put = self
            .files
            .link(target, &new)
            .and_then(|()| self.put_in_place(&new, path));
        if put.is_err() {
            let _ = self.files.remove(&new);
        }
        put
    }

    /// A folder that is there after this, also when it was before. The ones
    /// above it have to be.
    pub fn ensure_folder(&self, path: &Path, access: Access) -> Done {
        match self.files.make_folder(path, access) {
            Ok(()) => self.files.flush(folder_of(path)),
            Err(fault) if fault.is(Kind::There) => match self.files.look(path)? {
                Some(look) if look.form == Form::Folder => Ok(()),
                _ => Err(Fault::new(
                    Kind::There,
                    format!("{} is there and isn't a folder", path.display()),
                )),
            },
            Err(fault) => Err(fault),
        }
    }

    /// A text of at most `most` bytes; None if there is no such file.
    pub fn read_text(&self, path: &Path, most: u64) -> Done<Option<Secret>> {
        match self.files.read(path, most) {
            Ok(data) => String::from_utf8(data)
                .map(|text| Some(Secret::new(text)))
                .map_err(|_| Fault::damaged(format!("{} isn't text", path.display()))),
            Err(fault) if fault.is(Kind::Gone) => Ok(None),
            Err(fault) => Err(fault),
        }
    }

    /// What this service's containers are, running or not.
    pub fn parts_of(&self, service: &str) -> Done<Vec<Part>> {
        Ok(self
            .docker
            .parts()?
            .into_iter()
            .filter(|part| part.service == service)
            .collect())
    }

    /// Random letters and digits that hold `bytes` random bytes, for a secret.
    pub fn new_secret(&self, bytes: usize) -> Done<Secret> {
        let mut random = Zeroizing::new(vec![0; bytes]);
        self.programs.random(&mut random)?;
        Ok(Secret::new(crate::pipe::hex(&random)))
    }
}

/// `NAME=value` lines, the last of a name counting, without quotes around a
/// value: as Compose reads a file of settings, as far as the server's has any.
pub fn settings_in(text: &str) -> BTreeMap<String, Secret> {
    let mut settings = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim_start();
        let Some((name, value)) = line.split_once('=').filter(|_| !line.starts_with('#')) else {
            continue;
        };
        let value = value.trim();
        let bare = ['"', '\'']
            .iter()
            .find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q));
        settings.insert(
            name.trim().to_string(),
            Secret::new(bare.unwrap_or(value).to_string()),
        );
    }
    settings
}
