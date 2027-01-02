//! age, tar, chance, and this program itself.

use super::{
    files::{HANDED, keep_open},
    program::{self, Ending, Program, well},
};
use crate::{
    fault::{Done, Fault, Kind},
    machine::{BackupKey, Held, Programs, Secret, Stop},
    pipe::{Out, Sink},
    places::Places,
};
use std::{
    io::{Write, pipe},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    time::Duration,
};

const SOON: Duration = Duration::from_secs(30);

pub struct RealPrograms {
    pub places: Places,
    pub stop: Stop,
}

/// What age says when it can't open something.
fn judge_opening(name: &str, ending: &Ending) -> Done {
    if ending.status.success() {
        return Ok(());
    }
    let said = &ending.said;
    if said.contains("no identity matched")
        || said.contains("malformed secret key")
        || said.contains("unknown identity")
    {
        return Err(Fault::new(Kind::Refused, "The key doesn't open it"));
    }
    well(name, ending).map_err(|fault| {
        if fault.is(Kind::Full) {
            fault
        } else {
            Fault {
                kind: Kind::Damaged,
                ..fault
            }
        }
    })
}

/// A tar that can't be read isn't whole, unless it is the disk that is full.
fn judge_tar(name: &str, ending: &Ending) -> Done {
    well(name, ending).map_err(|fault| {
        if fault.is(Kind::Full) {
            fault
        } else {
            Fault {
                kind: Kind::Damaged,
                ..fault
            }
        }
    })
}

pub(super) fn is_public(key: &str) -> bool {
    key.starts_with("age1")
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

impl Programs for RealPrograms {
    fn random(&self, into: &mut [u8]) -> Done {
        getrandom::getrandom(into)
            .map_err(|e| Fault::failed(format!("The system gives no random numbers: {e}")))
    }
    fn new_key(&self) -> Done<BackupKey> {
        let said = Program::new(self.places.age_keygen(), [] as [&str; 0])
            .limit(SOON)
            .text(&self.stop, 100_000)
            .map(Secret::new)?;
        let secret = said
            .lines()
            .find(|line| line.starts_with("AGE-SECRET-KEY-PQ-1"));
        let secret = Secret::new(
            secret
                .ok_or_else(|| Fault::failed("age made no key"))?
                .to_string(),
        );
        Ok(BackupKey {
            public: self.public_half(&secret)?,
            secret,
        })
    }
    fn public_half(&self, secret: &Secret) -> Done<String> {
        let program = Program::new(self.places.age_keygen(), ["-y"])
            .input(format!("{}\n", **secret).as_bytes());
        let (ending, data) = program.limit(SOON).read(&self.stop, 100_000)?;
        let public = String::from_utf8_lossy(&data).trim().to_string();
        // What age says of a wrong key may repeat it.
        if !ending.status.success() || !is_public(&public) {
            return Err(Fault::new(
                Kind::Refused,
                "That isn't a key that opens backups",
            ));
        }
        Ok(public)
    }
    fn encrypt(&self, public: &[&str], to: Box<dyn Out>) -> Done<Box<dyn Out>> {
        if public.is_empty() || !public.iter().all(|key| is_public(key)) {
            return Err(Fault::failed("There is no key to encrypt with"));
        }
        let args = public.iter().flat_map(|key| ["-r", *key]);
        Program::new(self.places.age(), args).taking(&self.stop, Some(to), well)
    }
    fn decrypt(&self, secret: &Secret, to: Box<dyn Out>) -> Done<Box<dyn Out>> {
        // What is encrypted comes by stdin, so the key comes by a pipe of its
        // own: never by a file, and never by an argument.
        let (read, mut write) = pipe()?;
        // A pipe takes 65,536 bytes at once, and a key has some hundred.
        if secret.len() > 10_000 {
            return Err(Fault::new(
                Kind::Refused,
                "That isn't a key that opens backups",
            ));
        }
        write.write_all(format!("{}\n", **secret).as_bytes())?;
        drop(write);
        rustix::io::fcntl_setfd(&read, rustix::io::FdFlags::empty())
            .map_err(std::io::Error::from)?;
        let key = format!("/dev/fd/{}", read.as_raw_fd());
        let opening = Program::new(self.places.age(), ["-d", "-i", &key]).taking(
            &self.stop,
            Some(to),
            judge_opening,
        );
        drop(read);
        opening
    }
    fn pack(&self, folder: &Path, names: &[&str], out: Sink) -> Done {
        let program = Program::new(
            "tar",
            [
                "--create",
                "--format=posix",
                "--numeric-owner",
                "--file=-",
                "--directory",
            ],
        );
        let program = program.args([folder.as_os_str()]).args(["--"]).args(names);
        well("tar", &program.pour(&self.stop, out)?)
    }
    fn unpack(&self, folder: &Path) -> Done<Box<dyn Out>> {
        let safe = [
            "--extract",
            "--file=-",
            "--no-same-owner",
            "--no-same-permissions",
            "--keep-old-files",
            "--directory",
        ];
        Program::new("tar", safe)
            .args([folder.as_os_str()])
            .taking(&self.stop, None, judge_tar)
    }
    fn take_out(&self, folder: &Path, names: &[&str]) -> Done<Box<dyn Out>> {
        let safe = [
            "--extract",
            "--gzip",
            "--file=-",
            "--no-same-owner",
            "--no-same-permissions",
            "--keep-old-files",
            "--directory",
        ];
        Program::new("tar", safe)
            .args([folder.as_os_str()])
            .args(["--"])
            .args(names)
            .taking(&self.stop, None, judge_tar)
    }
    fn starts(&self, program: &Path) -> Done {
        Program::new(program, ["--version"])
            .limit(SOON)
            .text(&self.stop, 1_000)
            .map(drop)
    }
    fn version_of(&self, program: &Path) -> Done<String> {
        let said = Program::new(program, ["version"])
            .limit(SOON)
            .text(&self.stop, 1_000)?;
        let version = said.trim().strip_prefix("moose-host ").map(str::to_string);
        version.ok_or_else(|| Fault::failed(format!("{} isn't moose-host", program.display())))
    }
    fn own(&self) -> Done<PathBuf> {
        Ok(std::env::current_exe()?)
    }
    fn become_program(&self, program: &Path, args: &[String], lock: Box<dyn Held>) -> Fault {
        if let Err(fault) = keep_open(lock.as_ref()) {
            return fault;
        }
        let fault = program::become_program(program, args, &[(HANDED, lock.number().to_string())]);
        drop(lock);
        fault
    }
}
