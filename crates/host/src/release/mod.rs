//! Releases: who signed one, getting its files, which one a server takes and
//! when, and how this program renews itself.
//!
//! Whoever gets a false release taken owns the server. So:
//!
//! - **Nothing is used before it is checked.** A [`Release`] exists only once
//!   the signature over its SHA256SUMS is good ([`signature`]), and what those
//!   sums are read from is what was checked. Each other file is compared with
//!   its sum before it is unpacked, loaded, run or given to anybody.
//! - **The state says which one is too old, or held back**, never the page:
//!   an old release is signed too, and could bring back what a newer one mended.
//! - **Each names all before it** ([`history`]), and the state remembers what was
//!   seen. One that hides another is refused, whoever signed it.
//! - Where it comes from doesn't count. The connection protects nothing here.
//!
//! An update, as the command will have it:
//!
//! ```text
//! let releases = Releases::new(machine, Source::of(&settings)?);
//! // The program of the new release goes on where the one before it ended.
//! let (lock, release) = match releases.taken_over()? {
//!     Some(both) => both,
//!     None => {
//!         let lock = ...;  // and the state
//!         let release = releases.newest(Some(state), newest)?;
//!         (releases.hand_over(&release, typed, lock)?, release)
//!     }
//! };
//! releases.renew_age(&release)?;
//! let image = releases.image(&release)?;
//! let compose = releases.bytes(&release, "compose.yaml")?;
//! // ... a new set; taken(state, &release), and the change.
//! // Well: updated(state, version); if not: failed(...)
//! ```
//!
//! The run each minute calls [`clear`] and [`Releases::drop_images`] while it
//! has the lock: what a command that was cut off left goes then.

pub mod history;
pub mod notice;
pub mod signature;

mod image;
#[cfg(test)]
pub mod made_up;
mod program;
mod shown;
#[cfg(test)]
mod tests;
mod waiting;
#[cfg(test)]
mod walk_tests;

pub use history::taken;
pub use image::image_name;
pub use program::{clear, own_version};
pub use shown::{command, doubts, warnings};
pub use waiting::{Next, Wait, auto_update, failed, offers, updated};

use crate::{
    fault::{Done, Fault, Kind},
    machine::{Access, Machine, Secret},
    pipe::{Out, Sink, Sum, Tally, too_big},
    state::{State, Version},
};
use std::{
    collections::BTreeMap,
    fmt,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

/// Where Moose's releases are.
pub const RELEASES: &str = "https://github.com/commvnist/Moose/releases";
/// The setting that names another place.
pub const SETTING: &str = "MOOSE_SOURCE";
/// The sums of all the files of a release, which are signed.
pub const SUMS: &str = "SHA256SUMS";
/// What a release says of itself.
pub const NOTICE: &str = "RELEASE";
/// The image a server runs that its owner builds.
pub const BUILT_IMAGE: &str = "moose";

/// Of SHA256SUMS, RELEASE, and a file whose size RELEASE doesn't name.
const SMALL: u64 = 1_000_000;
/// Of a file that is held in memory.
const IN_MEMORY: u64 = 256 << 20;
/// How often a download that breaks off goes on, each time with some of it.
const TRIES: u32 = 30;

// ---- Where releases come from ----

/// What the setting [`SETTING`] names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Moose's own page.
    Ours,
    /// Another page with the files of one release. They are checked all the same.
    Page(String),
    /// A folder with them, for a machine that can't download. Checked too.
    Folder(PathBuf),
    /// The folder `deploy` of a source its owner builds from, which nobody
    /// signed. Its image is [`BUILT_IMAGE`].
    Built(PathBuf),
}

impl Source {
    /// Out of the owner's settings. Only the words `built:` before a folder say
    /// that it isn't signed: no folder is taken for that because of what is, or
    /// isn't, in it.
    pub fn of(settings: &BTreeMap<String, Secret>) -> Done<Source> {
        let named = settings.get(SETTING).map_or("", |value| value.as_str());
        let plain = !named.contains(|c: char| c.is_whitespace() || c.is_control());
        if named.is_empty() {
            return Ok(Source::Ours);
        }
        if let Some(folder) = named.strip_prefix("built:")
            && folder.starts_with('/')
        {
            return Ok(Source::Built(folder.into()));
        }
        if named.starts_with('/') {
            return Ok(Source::Folder(named.into()));
        }
        let address = ["https://", "http://"]
            .iter()
            .find_map(|start| named.strip_prefix(start));
        // An address may hold a password before an @, and this one is shown.
        if address.is_some_and(|rest| plain && !rest.is_empty() && !rest.contains(['@', '?', '#']))
        {
            return Ok(Source::Page(named.trim_end_matches('/').to_string()));
        }
        Err(Fault::failed(format!(
            "{SETTING} names where a release is: an address that begins with https://, or a folder that begins with /. \
             For a server you build yourself it is built: and the folder deploy of its source"
        )))
    }
}

/// Which release is meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    Newest,
    Version(Version),
}

/// Where the files of one release are.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Page(String),
    Folder(PathBuf),
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Place::Page(address) => f.write_str(address),
            Place::Folder(folder) => folder.display().fmt(f),
        }
    }
}

// ---- One release ----

/// A release whose signature is good. There is no other way to make one.
#[derive(Clone, Debug)]
pub struct Release {
    notice: notice::Notice,
    sums: BTreeMap<String, String>,
    /// Of its SHA256SUMS.
    sha256: String,
    /// All releases up to this one. None: it is older than the list of them.
    history: Option<history::History>,
    place: Place,
    /// SHA256SUMS, its signatures, RELEASE and RELEASES, as they were checked:
    /// for the program of this release, which checks them again.
    papers: Vec<(&'static str, Vec<u8>)>,
}

impl Release {
    pub fn version(&self) -> Version {
        self.notice.version
    }
    /// The day it was released, as it says itself.
    pub fn date(&self) -> Option<&str> {
        self.notice.date.as_deref()
    }
    pub fn is_urgent(&self) -> bool {
        self.notice.urgent
    }
    /// The lowest version a server may go back to from it.
    pub fn back_to(&self) -> Option<Version> {
        self.notice.back_to
    }
    /// The SHA-256 of its SHA256SUMS: another under the same version is
    /// another release.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    fn sum(&self, name: &str) -> Done<&str> {
        self.sums.get(name).map(String::as_str).ok_or_else(|| {
            Fault::failed(format!(
                "The release {} has no {name}, so it can't be installed this way. If a newer one is on its way, try again later",
                self.version()
            ))
        })
    }
    fn size(&self, name: &str) -> u64 {
        self.notice.sizes.get(name).copied().unwrap_or(SMALL)
    }
}

/// Not what was signed: changed or damaged on the way, or at its place.
fn not_signed(name: &str, place: &Place) -> Fault {
    Fault::damaged(format!(
        "{name} from {place} isn't the file that was signed, so it wasn't used. It was damaged or changed on the way: try again. \
         If it stays so, someone may have changed it there: SECURITY.md in the repository says how to report it"
    ))
}

/// Whether a fault says that the release there is a false one. All others say
/// nothing of it.
fn is_false(fault: &Fault) -> bool {
    matches!(fault.kind, Kind::Refused | Kind::Damaged)
}

/// Counts what goes by, and lets no more by than `most`.
struct Limited<'a> {
    to: Sink<'a>,
    bytes: u64,
    most: u64,
}

impl Write for Limited<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() as u64 > self.most - self.bytes {
            return Err(too_big(self.most).into());
        }
        let took = self.to.write(data)?;
        self.bytes += took as u64;
        Ok(took)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

// ---- Getting them ----

pub struct Releases<'m> {
    machine: &'m Machine,
    source: Source,
    /// The version of the program that runs.
    own: Version,
    trust: Done<signature::Trust>,
}

impl<'m> Releases<'m> {
    pub fn new(machine: &'m Machine, source: Source) -> Releases<'m> {
        Releases {
            machine,
            source,
            own: own_version(),
            #[cfg(not(test))]
            trust: signature::Trust::built_in(),
            #[cfg(test)]
            trust: Ok(made_up::trust()),
        }
    }

    /// As the program of another version has it.
    #[cfg(test)]
    pub fn of_program(self, own: Version) -> Releases<'m> {
        Releases { own, ..self }
    }

    /// The newest release there is, for a server in this state or, without
    /// one, for a first install. Refuses one that is older than what ran here
    /// or hides another release and, unless the owner says `though_held`, any
    /// after a rollback.
    pub fn newest(&self, state: Option<&State>, though_held: bool) -> Done<Release> {
        if let Some(held) = state.and_then(|state| state.held.as_ref())
            && !though_held
        {
            return Err(Fault::new(
                Kind::Refused,
                format!(
                    "This server stays on its version since the rollback from {} on {}, so no newer one was fetched. \
                     To follow new versions again: sudo moose update --newest",
                    held.from,
                    held.since.words()
                ),
            ));
        }
        let release = self.get(Which::Newest, None)?;
        self.not_older(&release, state)?;
        shown::hides_none(
            &release,
            state.and_then(|state| state.history.known.as_ref()),
        )?;
        Ok(release)
    }

    /// A release that ran here before, to go back to: the one case in which an
    /// older one is taken, and only because its owner asked for it.
    pub fn to_go_back(&self, state: &State, version: Version) -> Done<Release> {
        if state.newest_ran.is_none_or(|newest| version > newest) {
            return Err(Fault::new(
                Kind::Refused,
                format!("{version} never ran here, so there is no going back to it"),
            ));
        }
        self.get(Which::Version(version), state.history.known.as_ref())
    }

    /// Whether its owner builds it.
    pub fn is_built(&self) -> bool {
        matches!(self.source, Source::Built(_))
    }

    /// A file of a server that its owner builds, which nobody signed.
    pub fn built(&self, name: &str) -> Done<Vec<u8>> {
        self.built_of(name, SMALL)
    }

    fn built_of(&self, name: &str, most: u64) -> Done<Vec<u8>> {
        let Source::Built(folder) = &self.source else {
            return Err(Fault::failed("This server runs signed releases"));
        };
        self.machine
            .files
            .read(&folder.join(name), most)
            .map_err(|fault| fault.during(&format!("{name} of your own build")))
    }

    /// A file of a release, whole and as it was signed.
    pub fn bytes(&self, release: &Release, name: &str) -> Done<Vec<u8>> {
        let (sum, most) = (release.sum(name)?, release.size(name));
        if most > IN_MEMORY {
            return Err(too_big(IN_MEMORY).during(name));
        }
        let data = self.read(&release.place, name, most)?;
        if Sum::of(&data).sha256 == sum {
            Ok(data)
        } else {
            Err(not_signed(name, &release.place))
        }
    }

    /// The same into a file where none is, for one that is large. It is on the
    /// disk after, or gone: nobody finds one there that isn't right.
    fn save(&self, release: &Release, name: &str, path: &Path) -> Done {
        let sum = release.sum(name)?;
        let tally = Tally::default();
        let file = self.machine.files.create(path, Access::SECRET)?;
        let fetch = |mut out: Box<dyn Out>| -> Done {
            self.pull(&release.place, name, release.size(name), &mut out)?;
            out.finish()?;
            if tally.sum().sha256 == sum {
                Ok(())
            } else {
                Err(not_signed(name, &release.place))
            }
        };
        let fetched = fetch(tally.before(file));
        if fetched.is_err() {
            let _ = self.machine.files.remove(path);
        }
        fetched
    }

    /// An old release is signed too: whoever offers one could bring back what a
    /// newer one mended, and the database may be past it. The program isn't put
    /// back either.
    fn not_older(&self, release: &Release, state: Option<&State>) -> Done {
        let version = release.version();
        let refuse = |than: String| {
            Err(Fault::new(
                Kind::Refused,
                format!(
                    "The release offered is {version}, which is older than {than}, so it wasn't used. \
                     Look at {RELEASES}: if it shows a newer one, try again later; if not, something is wrong there, \
                     and SECURITY.md in the repository says how to report it"
                ),
            ))
        };
        if let Some(state) = state {
            let Some(ran) = state.newest_ran else {
                return Err(Fault::new(
                    Kind::Refused,
                    format!(
                        "Which version ran here last isn't known, so neither is whether {version} is newer"
                    ),
                ));
            };
            if version < ran {
                return refuse(format!("{ran}, which has run here"));
            }
        }
        if version < self.own {
            return refuse(format!("this program, of {}", self.own));
        }
        Ok(())
    }

    fn place(&self, which: Which) -> Done<Place> {
        Ok(match (&self.source, which) {
            (Source::Ours, Which::Newest) => Place::Page(format!("{RELEASES}/latest/download")),
            (Source::Ours, Which::Version(version)) => {
                Place::Page(format!("{RELEASES}/download/v{version}"))
            }
            (Source::Page(address), _) => Place::Page(address.clone()),
            (Source::Folder(folder), _) => Place::Folder(folder.clone()),
            (Source::Built(_), _) => {
                return Err(Fault::failed(format!(
                    "This server runs a build of its owner's, as {SETTING} says, and no signed release. \
                     To go over to the signed ones: sudo moose set {SETTING}="
                )));
            }
        })
    }

    fn get(&self, which: Which, known: Option<&history::Known>) -> Done<Release> {
        let place = self.place(which)?;
        let release = self.checked(place, known, |place, name| self.read(place, name, SMALL))?;
        if let Which::Version(version) = which
            && release.version() != version
        {
            return Err(Fault::new(
                Kind::Refused,
                format!(
                    "The release at {} is {}, not {version}, so it wasn't used",
                    release.place,
                    release.version()
                ),
            ));
        }
        Ok(release)
    }

    /// Reads what a release says of itself, and takes nothing of it that isn't
    /// signed. `paper` gets one of its files. Of a release that is `known` one
    /// signature is enough, as those of the newer ones vouch for it too: so a
    /// server can go back to one from before a second key was needed.
    fn checked(
        &self,
        place: Place,
        known: Option<&history::Known>,
        mut paper: impl FnMut(&Place, &'static str) -> Done<Vec<u8>>,
    ) -> Done<Release> {
        let trust = self.trust.clone()?;
        let (keys, needed) = (&trust.keys, trust.needed);
        let sums = paper(&place, SUMS)?;
        let mut signatures = Vec::new();
        for name in trust.files() {
            match paper(&place, name) {
                Err(fault) if fault.is(Kind::Gone) && known.is_some() && !signatures.is_empty() => {
                }
                file => signatures.push((*name, file?)),
            }
        }
        let files: Vec<Vec<u8>> = signatures.iter().map(|(_, file)| file.clone()).collect();
        let refused = |why: signature::Why| {
            Fault::new(
                Kind::Refused,
                format!(
                    "The release at {place} isn't signed with a key this server trusts, so none of it was used: its signature was looked at, and {why}. \
                     Someone may have changed it, or the release key was replaced. Don't get past this with another install script or key from that page or its repository: \
                     they may have been changed too. Ask people you know who run a server, or the maintainers elsewhere. \
                     More: \"If a release is refused\" in docs/releases.md"
                ),
            )
        };
        let by_enough = signature::check(&sums, &files, keys, needed);
        // With too few it has to be a known one, which is looked at below.
        let least = if known.is_some() { 1 } else { needed };
        signature::check(&sums, &files, keys, least).map_err(&refused)?;
        let wrong = |why| Fault::damaged(format!("The release at {place} can't be used: {why}"));
        let files = notice::sums(&sums).map_err(wrong)?;
        let mut signed = |name: &'static str| -> Done<Vec<u8>> {
            let data = paper(&place, name)?;
            if files.get(name) == Some(&Sum::of(&data).sha256) {
                Ok(data)
            } else {
                Err(not_signed(name, &place))
            }
        };
        let said = signed(NOTICE)?;
        let notice = notice::notice(&said).map_err(wrong)?;
        let sha256 = Sum::of(&sums).sha256;
        let list = match files.contains_key(history::LIST) {
            true => Some(signed(history::LIST)?),
            false => None,
        };
        let history = list
            .as_ref()
            .map(|list| history::read(&said, list, &sha256))
            .transpose()
            .map_err(wrong)?;
        let is_known = || {
            let (Some(known), Some(history)) = (known, &history) else {
                return false;
            };
            known.has(history)
        };
        if let Err(why) = by_enough
            && !is_known()
        {
            return Err(refused(why));
        }
        let papers = [(SUMS, sums)]
            .into_iter()
            .chain(signatures)
            .chain([(NOTICE, said)])
            .chain(list.map(|list| (history::LIST, list)))
            .collect();
        // No longer by the name "latest", which may come to mean another.
        let place = self.place(Which::Version(notice.version))?;
        Ok(Release {
            notice,
            sums: files,
            sha256,
            history,
            place,
            papers,
        })
    }

    /// A file as it is there, unchecked, of `most` bytes at most.
    fn read(&self, place: &Place, name: &str, most: u64) -> Done<Vec<u8>> {
        let mut data = Vec::new();
        self.pull(place, name, most, &mut data)?;
        Ok(data)
    }

    /// Where the network breaks off, what came stays and the rest is asked for,
    /// as long as each try brings some.
    fn pull(&self, place: &Place, name: &str, most: u64, to: Sink) -> Done {
        let mut to = Limited { to, bytes: 0, most };
        let pulled = match place {
            Place::Folder(folder) => self
                .machine
                .files
                .pour(&folder.join(name), &mut to)
                .map(drop),
            Place::Page(address) => self.download(&format!("{address}/{name}"), &mut to),
        };
        pulled.map_err(|fault| match fault.kind {
            // The signed one isn't longer.
            Kind::TooBig => not_signed(name, place),
            Kind::Stopped => fault,
            // A page's certificate says nothing of the release, but that
            // nobody was reached.
            Kind::Refused | Kind::Damaged => Fault {
                kind: Kind::Away,
                ..fault
            }
            .during(&format!("Couldn't get {name} from {place}")),
            _ => fault.during(&format!("Couldn't get {name} from {place}")),
        })
    }

    fn download(&self, address: &str, to: &mut Limited) -> Done {
        // Other commands wait meanwhile, so it ends: after 10 minutes, and 20
        // seconds more for each MB. That is a line of 400 kbit/s.
        let clock = &self.machine.clock;
        let limit = 600 + to.most / 50_000;
        let began = clock.uptime()?.seconds;
        let mut tries = 0;
        loop {
            let gone = clock.uptime()?.seconds.saturating_sub(began);
            let left = Duration::from_secs(limit.saturating_sub(gone));
            if left.is_zero() {
                return Err(Fault::new(
                    Kind::Slow,
                    format!("it took longer than {} minutes", limit / 60),
                ));
            }
            let had = to.bytes;
            match self
                .machine
                .net
                .fetch(address, had, to.most - had, left, to)
            {
                Err(fault) if fault.is(Kind::Cut) && to.bytes > had => {
                    // All of it came, and only the end wasn't heard.
                    if to.bytes == to.most {
                        return Ok(());
                    }
                    tries += 1;
                    if tries == TRIES {
                        return Err(fault);
                    }
                    clock.sleep(Duration::from_secs(2))?;
                }
                fetched => return fetched,
            }
        }
    }
}
