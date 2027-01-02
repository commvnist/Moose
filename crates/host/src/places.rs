//! Where everything lies. Nothing else in the program writes such a path.

use crate::state::SetNumber;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Places {
    /// /opt/moose
    pub home: PathBuf,
}

impl Default for Places {
    fn default() -> Places {
        Places {
            home: PathBuf::from("/opt/moose"),
        }
    }
}

impl Places {
    fn at(&self, name: &str) -> PathBuf {
        self.home.join(name)
    }
    /// The owner's settings, with the server's secrets.
    pub fn env(&self) -> PathBuf {
        self.at(".env")
    }
    /// The settings a change that failed was tried with.
    pub fn env_failed(&self) -> PathBuf {
        self.at(".env.failed")
    }
    pub fn bin(&self) -> PathBuf {
        self.at("bin")
    }
    pub fn program(&self) -> PathBuf {
        self.at("bin/moose-host")
    }
    pub fn age(&self) -> PathBuf {
        self.at("bin/age")
    }
    pub fn age_keygen(&self) -> PathBuf {
        self.at("bin/age-keygen")
    }
    /// The files, settings and image that run together, each set in a folder of
    /// its own that never changes.
    pub fn sets(&self) -> PathBuf {
        self.at("sets")
    }
    pub fn set(&self, number: SetNumber) -> PathBuf {
        self.sets().join(number.to_string())
    }
    /// A link to the set that runs.
    pub fn current(&self) -> PathBuf {
        self.at("current")
    }
    /// What the link `current` holds for a set.
    pub fn link_to(&self, number: SetNumber) -> PathBuf {
        Path::new("sets").join(number.to_string())
    }
    /// What strangers see of a private server: nothing.
    pub fn page(&self) -> PathBuf {
        self.at("page")
    }
    /// What says where this server went, for the part that answers in its place.
    pub fn moved(&self) -> PathBuf {
        self.at("moved")
    }
    pub fn where_to(&self) -> PathBuf {
        self.at("moved/where-to")
    }
    /// Where systemd looks for units.
    pub fn units(&self) -> PathBuf {
        PathBuf::from("/etc/systemd/system")
    }
    /// Names the image that is being fetched. Once it is surely whole, this goes.
    pub fn fetching(&self) -> PathBuf {
        self.host().join("fetching")
    }
    /// The command people type, a link to the program.
    pub fn command(&self) -> PathBuf {
        PathBuf::from("/usr/local/bin/moose")
    }
    /// What this program keeps for itself.
    pub fn host(&self) -> PathBuf {
        self.at("host")
    }
    pub fn states(&self) -> [PathBuf; 2] {
        [self.at("host/state.a"), self.at("host/state.b")]
    }
    /// What is being fetched of a release.
    pub fn next(&self) -> PathBuf {
        self.at("host/next")
    }
    pub fn lock(&self) -> PathBuf {
        self.at("host/lock")
    }
    pub fn copy_lock(&self) -> PathBuf {
        self.at("host/copy.lock")
    }
    pub fn log(&self) -> PathBuf {
        self.at("host/log")
    }
    pub fn log_before(&self) -> PathBuf {
        self.at("host/log.before")
    }
    /// What the server reads, for its owner's app.
    pub fn told(&self) -> PathBuf {
        self.at("state")
    }
    /// Where the server leaves a byte when its owner presses a button.
    pub fn asked(&self) -> PathBuf {
        self.at("asked")
    }
    pub fn backups(&self) -> PathBuf {
        self.at("backups")
    }
    pub fn backup(&self, name: &str) -> PathBuf {
        self.backups().join(name)
    }
    /// Members' files, each once for all backups.
    pub fn pool(&self) -> PathBuf {
        self.at("backups/files")
    }
    /// Where what `export` wrote is unpacked, until it is restored.
    pub fn import(&self) -> PathBuf {
        self.at("import")
    }
    /// The public half of the key for backups, and what seals them.
    pub fn backup_key(&self) -> PathBuf {
        self.at("host/backup-key")
    }
    /// The names of the backups that are being copied elsewhere just now.
    pub fn copying(&self) -> PathBuf {
        self.at("host/copying")
    }
    /// The key to the machine that backups are copied to, and which it is.
    pub fn copies(&self) -> PathBuf {
        self.at("copies")
    }
    /// The same for a machine that no copy has reached yet.
    pub fn copies_new(&self) -> PathBuf {
        self.at("copies.new")
    }
}
