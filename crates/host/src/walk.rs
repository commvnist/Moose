//! Breaks a command at every step it takes, in every way, and looks at what
//! must always hold.
//!
//! A command is run once to count its steps. Then, for each step and each
//! [`Way`], on a fresh machine: it is run and broken there; then the run each
//! minute goes on until nothing is open or left over; then `holds` is asked.
//! The walk itself looks that this comes to an end, that nothing was open when
//! the command said "not done", and that no secret is in an argument, in the
//! log, on the screen or in a file that others may read.
//!
//! ```text
//! Walk {
//!     name: "update",
//!     world: &|| server_at("0.19.0"),
//!     command: &|machine| commands::update(machine, false),
//!     tick: &tick::tick,
//!     open: &|w| still_open(w),
//!     left: &|w| leftovers(w),
//!     holds: &|w, case| { ... Ok(()) },
//! }
//! .walk()
//! ```

use crate::{
    machine::{
        Machine,
        made_up::{End, MadeUp, Way, World},
    },
    output::Exit,
};
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

/// Minutes until which a change has to be ended, one way or the other. A next
/// try comes after an hour at most.
const MINUTES: usize = 130;

/// One break, and how the command ended.
#[derive(Clone, Copy, Debug)]
pub struct Case {
    /// None: it ran unbroken.
    pub broken: Option<(usize, Way)>,
    /// None: it was killed, or the power went.
    pub exit: Option<Exit>,
}

pub struct Walk<'a> {
    pub name: &'a str,
    /// The machine before the command, anew for each case.
    pub world: &'a dyn Fn() -> MadeUp,
    pub command: &'a dyn Fn(&Machine) -> Exit,
    /// What the timer runs each minute.
    pub tick: &'a dyn Fn(&Machine) -> Exit,
    /// Whether a change is under way, which the run each minute has to end.
    pub open: &'a dyn Fn(&World) -> bool,
    /// What lies around that neither the state nor the journal names. The run
    /// each minute has to clear it away, though the server is whole meanwhile.
    pub left: &'a dyn Fn(&World) -> Vec<String>,
    /// What must hold once nothing is open. Says what doesn't.
    pub holds: &'a dyn Fn(&World, &Case) -> Result<(), String>,
}

/// What a walk found.
#[derive(Debug)]
pub struct Walked {
    pub steps: usize,
    pub cases: usize,
    /// The case, the step's name, and what didn't hold.
    pub wrong: Vec<String>,
    pub took: Duration,
}

impl Walked {
    /// Fails the test with the first few cases where something didn't hold.
    #[track_caller]
    pub fn all_held(self) -> Walked {
        let more = self.wrong.len().saturating_sub(12);
        let first: String = self
            .wrong
            .iter()
            .take(12)
            .map(|wrong| format!("\n  {wrong}"))
            .collect();
        assert!(
            self.wrong.is_empty(),
            "{} of {} cases:{first}\n  and {more} more",
            self.wrong.len(),
            self.cases
        );
        self
    }
}

/// Takes down the steps when the command ends, however it does.
struct Noted<'a>(&'a MadeUp, &'a RefCell<Vec<String>>);

impl Drop for Noted<'_> {
    fn drop(&mut self) {
        *self.1.borrow_mut() = self.0.steps();
    }
}

impl Walk<'_> {
    /// Every step in every way.
    pub fn walk(&self) -> Walked {
        self.walk_in(&Way::ALL)
    }

    pub fn walk_in(&self, ways: &[Way]) -> Walked {
        let began = Instant::now();
        let names = self.steps();
        let mut wrong = Vec::new();
        self.check(None, None, "", &mut wrong);
        for way in ways {
            for (at, name) in names.iter().enumerate() {
                self.check(Some((at + 1, *way)), None, name, &mut wrong);
            }
        }
        self.walked(names.len(), 1 + ways.len() * names.len(), wrong, began)
    }

    /// Breaks the command at each step, and then the first run after it at each
    /// of its steps too: what goes on or back has to bear the same. In one way,
    /// as this is steps times steps.
    pub fn walk_twice(&self, first: Way, second: Way) -> Walked {
        let began = Instant::now();
        let names = self.steps();
        let (mut wrong, mut cases) = (Vec::new(), 0);
        for (at, name) in names.iter().enumerate() {
            let broken = Some((at + 1, first));
            let world = (self.world)();
            self.run(&world, broken);
            let then = world.count(|machine| (self.tick)(machine)).1;
            for again in 1..=then {
                self.check(broken, Some((again, second)), name, &mut wrong);
                cases += 1;
            }
        }
        self.walked(names.len(), cases, wrong, began)
    }

    fn walked(&self, steps: usize, cases: usize, wrong: Vec<String>, began: Instant) -> Walked {
        let walked = Walked {
            steps,
            cases,
            wrong,
            took: began.elapsed(),
        };
        println!(
            "walk {}: {steps} steps, {cases} cases, {} wrong, {:?}",
            self.name,
            walked.wrong.len(),
            walked.took
        );
        walked
    }

    /// The names of the steps of the unbroken command.
    fn steps(&self) -> Vec<String> {
        let world = (self.world)();
        let names = RefCell::new(Vec::new());
        world.break_at(0, Way::Fail);
        // Also where the command ends by becoming another program.
        let _ = world.run(|machine| {
            let _at_the_end = Noted(&world, &names);
            (self.command)(machine);
        });
        names.into_inner()
    }

    fn run(&self, world: &MadeUp, broken: Option<(usize, Way)>) -> Option<Exit> {
        match broken {
            Some((step, way)) => world.break_at(step, way),
            None => world.break_at(0, Way::Fail),
        }
        match world.run(|machine| (self.command)(machine)) {
            End::Ended(exit) => Some(exit),
            End::Died | End::Became { .. } => None,
        }
    }

    fn check(
        &self,
        broken: Option<(usize, Way)>,
        again: Option<(usize, Way)>,
        name: &str,
        wrong: &mut Vec<String>,
    ) {
        let world = (self.world)();
        let case = Case {
            broken,
            exit: self.run(&world, broken),
        };
        let lied = case.exit == Some(Exit::NotDone) && world.with(|w| (self.open)(w));
        let mut minutes = 0;
        loop {
            if let (0, Some((step, way))) = (minutes, again) {
                world.break_at(step, way);
            }
            world.run(|machine| (self.tick)(machine));
            minutes += 1;
            if (minutes > 1 || again.is_none())
                && !world.with(|w| (self.open)(w) || !(self.left)(w).is_empty())
            {
                break;
            }
            if minutes == MINUTES {
                break;
            }
            world.with(|w| w.pass(Duration::from_secs(60)));
        }
        let held = world.with(|w| {
            if lied {
                return Err("it said not done, and something was still open".to_string());
            }
            if (self.open)(w) {
                return Err(format!("something is still open after {MINUTES} minutes"));
            }
            if let Some(left) = (self.left)(w).first() {
                return Err(format!("{left} is still left over after {MINUTES} minutes"));
            }
            no_leak(w)?;
            (self.holds)(w, &case)
        });
        if let Err(what) = held {
            let way = broken.map_or("unbroken".to_string(), |(step, way)| {
                format!("{way:?} at step {step} ({name})")
            });
            let again = again.map_or(String::new(), |(step, way)| {
                format!(", then {way:?} at step {step} of the next run")
            });
            wrong.push(format!("{way}{again}, ended {:?}: {what}", case.exit));
        }
    }
}

/// No secret is where somebody else may read it.
pub fn no_leak(world: &World) -> Result<(), String> {
    if let Some(leak) = world.leaks.first() {
        return Err(leak.clone());
    }
    if world.secrets.is_empty() {
        return Ok(());
    }
    for path in world.disk.below(std::path::Path::new("/")) {
        let open = world
            .disk
            .look(&path)
            .is_some_and(|look| look.mode & 0o077 != 0);
        let Some(text) = world
            .disk
            .text(&path)
            .filter(|_| open && world.disk.read_link(&path).is_err())
        else {
            continue;
        };
        if world
            .secrets
            .iter()
            .any(|secret| text.contains(secret.as_str()))
        {
            return Err(format!("others may read a secret in {}", path.display()));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "walk_tests.rs"]
mod tests;
