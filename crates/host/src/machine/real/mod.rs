//! The real machine: a Linux with systemd and Docker. Only what is in here
//! touches it. Every program is started by `program`, and by nothing else.

mod databases;
mod docker;
mod files;
mod net;
mod program;
mod programs;
mod terminal;
#[cfg(test)]
mod tests;
mod units;

use super::{Clock, Machine, Stop, Uptime};
use crate::{
    fault::{Done, Fault},
    output::Exit,
    places::Places,
    time::Moment,
};
use rustix::process::Signal;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// What `main` gives back to the system.
pub type Ended = std::process::ExitCode;

pub fn end(exit: Exit) -> Ended {
    Ended::from(exit as u8)
}

/// The words after the program's name.
pub fn typed() -> Vec<String> {
    std::env::args_os()
        .skip(1)
        .map(|word| word.to_string_lossy().into_owned())
        .collect()
}

/// This machine, with the server in its usual place. From here on what this
/// program and those it starts make is for root alone unless they say
/// otherwise, and Ctrl-C is a flag.
pub fn machine() -> Machine {
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    let stop = Stop::default();
    listen(&stop);
    machine_at(Places::default(), stop)
}

fn machine_at(places: Places, stop: Stop) -> Machine {
    let docker = docker::RealDocker { stop: stop.clone() };
    Machine {
        files: Box::new(files::RealFiles),
        databases: Box::new(databases::RealDatabases {
            docker: docker.clone(),
        }),
        docker: Box::new(docker),
        programs: Box::new(programs::RealPrograms {
            places: places.clone(),
            stop: stop.clone(),
        }),
        net: Box::new(net::RealNet { stop: stop.clone() }),
        units: Box::new(units::RealUnits { stop: stop.clone() }),
        clock: Box::new(RealClock { stop: stop.clone() }),
        terminal: Box::new(terminal::RealTerminal { stop: stop.clone() }),
        places,
        stop,
    }
}

/// Ctrl-C, TERM and a closed terminal set the flag, each time they come, and
/// do nothing else.
fn listen(stop: &Stop) {
    static LISTENS: AtomicBool = AtomicBool::new(false);
    if LISTENS.swap(true, Ordering::SeqCst) {
        return;
    }
    for signal in [Signal::INT, Signal::TERM, Signal::HUP] {
        let stop = stop.clone();
        // SAFETY: the handler may do only what is safe at any point of the
        // program. `ask` stores into an atomic: no memory is taken, no lock.
        #[allow(unsafe_code)]
        let _ = unsafe { signal_hook_registry::register(signal.as_raw(), move || stop.ask()) };
        // Where that fails the signal ends the program, which the journal bears.
    }
}

struct RealClock {
    stop: Stop,
}

/// +0530 in seconds.
fn ahead_of(zone: &str) -> Option<i64> {
    let zone = zone.trim();
    let (sign, digits) = match zone.split_at_checked(1)? {
        ("+", digits) => (1, digits),
        ("-", digits) => (-1, digits),
        _ => return None,
    };
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number: i64 = digits.parse().ok()?;
    Some(sign * (number / 100 * 3_600 + number % 100 * 60))
}

impl Clock for RealClock {
    fn now(&self) -> Moment {
        let seconds = |gone: Duration| i64::try_from(gone.as_secs()).unwrap_or(i64::MAX);
        Moment(match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(since) => seconds(since),
            Err(before) => -seconds(before.duration()),
        })
    }
    fn uptime(&self) -> Done<Uptime> {
        let read =
            |path: &str| std::fs::read_to_string(path).map_err(|e| Fault::from(e).during(path));
        let boot = read("/proc/sys/kernel/random/boot_id")?.trim().to_string();
        let up = read("/proc/uptime")?;
        let seconds = up.split('.').next().and_then(|text| text.parse().ok());
        Ok(Uptime {
            boot,
            seconds: seconds.ok_or_else(|| Fault::damaged("/proc/uptime has no number"))?,
        })
    }
    fn ahead(&self) -> Done<i64> {
        let said = program::Program::new("date", ["+%z"])
            .limit(Duration::from_secs(10))
            .text(&self.stop, 100)?;
        ahead_of(&said).ok_or_else(|| Fault::damaged("date +%z says no time zone"))
    }
    fn sleep(&self, how_long: Duration) -> Done {
        let end = std::time::Instant::now() + how_long;
        loop {
            self.stop.check()?;
            let left = end.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
    }
}
