//! This program and age, out of a release. The program never goes back: a
//! rollback brings back the server, not what keeps it.

use super::{Release, Releases, Which, not_signed};
use crate::{
    fault::{Done, Fault, Kind},
    log,
    machine::{Access, Machine, beside},
    pipe::{Nowhere, Tally},
    state::{
        Version,
        locks::{self, Lock},
    },
};
use std::{io::Write, path::Path};

/// This program among a release's files.
pub const PROGRAM: &str = "moose-host-linux-amd64";
/// The one that holds age and age-keygen.
pub const AGE: &str = "moose-age.tar.gz";
/// Of each of the two.
const LONGEST_AGE: u64 = 64 << 20;

/// The version of the program that runs.
pub fn own_version() -> Version {
    env!("CARGO_PKG_VERSION")
        .parse()
        .expect("the version in Cargo.toml is one")
}

/// Removes what a command that was cut off left of a release: its papers, a
/// half image, a program that didn't take over, half an age. Whoever calls it
/// has the lock, as the one that fetches does.
pub fn clear(machine: &Machine, _changes: &Lock) -> Done {
    remove_halves(machine)
}

fn remove_halves(machine: &Machine) -> Done {
    let (files, places) = (&machine.files, &machine.places);
    files.remove_all(&places.next())?;
    for program in [places.program(), places.age(), places.age_keygen()] {
        files.remove(&beside(&program))?;
    }
    Ok(())
}

/// The same after something went wrong, also by Ctrl-C. What it can't remove,
/// the run each minute does.
fn clear_up(machine: &Machine) {
    let _hold = machine.stop.hold();
    let _ = remove_halves(machine);
}

fn sum_of(machine: &Machine, path: &Path) -> Done<String> {
    let tally = Tally::default();
    machine.files.pour(path, &mut tally.over(&mut Nowhere))?;
    Ok(tally.sum().sha256)
}

impl Releases<'_> {
    /// Has the program of this release go on in place of this one, with the
    /// lock and the words that were typed. It checks the release itself again
    /// ([`taken_over`](Self::taken_over)). Gives the lock back if this is that
    /// program already; comes back with a fault if the new one can't start, and
    /// then the one before is still in its place.
    pub fn hand_over(&self, release: &Release, typed: &[String], lock: Lock) -> Done<Lock> {
        let machine = self.machine;
        if release.version() < self.own {
            return Err(Fault::new(
                Kind::Refused,
                format!(
                    "moose-host is of {}, and doesn't go back to {}",
                    self.own,
                    release.version()
                ),
            ));
        }
        if release.version() == self.own {
            match sum_of(machine, &machine.places.program()) {
                Ok(sum) if sum == release.sum(PROGRAM)? => return Ok(lock),
                Err(fault) if !fault.is(Kind::Gone) => return Err(fault),
                _ => {}
            }
        }
        let new = beside(&machine.places.program());
        if let Err(fault) = self.put_beside(release, &new) {
            clear_up(machine);
            return Err(fault);
        }
        log::note(
            machine,
            &format!("moose-host {} goes on as {}", self.own, release.version()),
        );
        let fault = machine
            .programs
            .become_program(&new, typed, lock.into_held());
        clear_up(machine);
        Err(fault.during("The new version's moose-host couldn't take over"))
    }

    /// The new program beside this one, whole and tried, and the papers it
    /// checks again.
    fn put_beside(&self, release: &Release, new: &Path) -> Done {
        let (files, next) = (&self.machine.files, self.machine.places.next());
        clear_up(self.machine);
        files.make_folder(&next, Access::SECRET)?;
        for (name, data) in &release.papers {
            self.machine
                .write_new(&next.join(name), data, Access::SECRET)?;
        }
        let program = self.bytes(release, PROGRAM)?;
        self.machine.write_new(new, &program, Access::PROGRAM)?;
        let said = self
            .machine
            .programs
            .version_of(new)
            .map_err(|fault| match fault.kind {
                Kind::Stopped => fault,
                _ => fault.during("The new version's moose-host doesn't start here"),
            })?;
        if said != release.version().to_string() {
            return Err(Fault::damaged(format!(
                "The release's moose-host should be {}, and says it is {said}",
                release.version()
            )));
        }
        self.machine.stop.check()
    }

    /// For a program that the one before it started: takes the lock and the
    /// release over, and puts itself in its place. None if nobody handed it
    /// anything. It trusts the files it finds no more than those of a page.
    pub fn taken_over(&self) -> Done<Option<(Lock, Release)>> {
        let machine = self.machine;
        let Some(lock) = locks::handed(machine)? else {
            return Ok(None);
        };
        let _hold = machine.stop.hold();
        match self.take_place() {
            Ok(release) => Ok(Some((lock, release))),
            Err(fault) => {
                clear_up(machine);
                Err(fault)
            }
        }
    }

    fn take_place(&self) -> Done<Release> {
        let machine = self.machine;
        let next = machine.places.next();
        let place = self.place(Which::Version(self.own))?;
        let release = self.checked(place, None, |place, name| {
            match machine.files.read(&next.join(name), super::SMALL) {
                // The program before this one didn't know that it is needed.
                Err(fault) if fault.is(Kind::Gone) => self.read(place, name, super::SMALL),
                read => read,
            }
        })?;
        if release.version() != self.own {
            return Err(Fault::new(
                Kind::Refused,
                format!(
                    "moose-host {} was to install {}, which has a program of its own",
                    self.own,
                    release.version()
                ),
            ));
        }
        let (program, new) = (machine.places.program(), beside(&machine.places.program()));
        if sum_of(machine, &new)? != release.sum(PROGRAM)? {
            return Err(not_signed(PROGRAM, &release.place));
        }
        machine.put_in_place(&new, &program)?;
        machine.files.remove_all(&next)?;
        Ok(release)
    }

    /// Puts the release's age in place of the one that is there, if it starts
    /// here. Each of its two programs is whole at any time, and either works
    /// with the other of the version before.
    pub fn renew_age(&self, release: &Release) -> Done {
        self.put_age(&|| self.bytes(release, AGE))
    }

    /// The same for a server that its owner builds, from the file beside its
    /// compose.yaml.
    pub fn built_age(&self) -> Done {
        self.put_age(&|| {
            self.built_of(AGE, LONGEST_AGE).map_err(|fault| {
                let how = "docker build --target age-file -o deploy -f deploy/Dockerfile .";
                match fault.kind {
                    Kind::Gone => Fault {
                        what: format!("{}. It comes from: {how}", fault.what),
                        ..fault
                    },
                    _ => fault,
                }
            })
        })
    }

    /// Puts the program that runs in its place, as it is: its owner built it.
    pub fn put_own(&self) -> Done {
        let machine = self.machine;
        let (own, place) = (machine.programs.own()?, machine.places.program());
        if own == place {
            return Ok(());
        }
        let new = beside(&place);
        machine.files.remove(&new)?;
        let put = || -> Done {
            let mut out = machine.files.create(&new, Access::PROGRAM)?;
            machine.files.pour(&own, &mut out)?;
            out.finish()?;
            machine.put_in_place(&new, &place)
        };
        let put = put();
        if put.is_err() {
            clear_up(machine);
        }
        put
    }

    fn put_age(&self, packed: &dyn Fn() -> Done<Vec<u8>>) -> Done {
        let (files, next) = (&self.machine.files, self.machine.places.next());
        let run = || -> Done {
            let packed = packed()?;
            files.remove_all(&next)?;
            files.make_folder(&next, Access::SECRET)?;
            let mut out = self
                .machine
                .programs
                .take_out(&next, &["age", "age-keygen"])?;
            out.write_all(&packed)?;
            out.finish()?;
            let places = [self.machine.places.age(), self.machine.places.age_keygen()];
            let mut programs = Vec::new();
            for (name, place) in ["age", "age-keygen"].into_iter().zip(places) {
                // Follows no link, should there be one in its stead.
                let data = files.read(&next.join(name), LONGEST_AGE)?;
                self.machine
                    .programs
                    .starts(&next.join(name))
                    .map_err(|fault| match fault.kind {
                        Kind::Stopped => fault,
                        _ => fault.during("age, which encrypts backups, doesn't start here"),
                    })?;
                programs.push((place, data));
            }
            for (place, data) in programs {
                self.machine.put(&place, &data, Access::PROGRAM)?;
            }
            Ok(())
        };
        let renewed = run();
        clear_up(self.machine);
        renewed
    }
}
