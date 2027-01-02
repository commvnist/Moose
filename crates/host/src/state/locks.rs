//! One program at a time changes the server, and one at a time copies its
//! backups elsewhere. The system frees a lock when its program ends, however it
//! does, so none is ever left behind.

use crate::{
    fault::{Done, Fault, Kind},
    machine::{Held, Machine},
};
use std::{path::PathBuf, time::Duration};

/// How long a person's command waits for its turn.
pub const PATIENCE: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    /// Everything that changes the server or writes the state.
    Changes,
    /// Copying backups to another machine, which only reads here.
    Copies,
}

impl Which {
    fn path(self, machine: &Machine) -> PathBuf {
        match self {
            Which::Changes => machine.places.lock(),
            Which::Copies => machine.places.copy_lock(),
        }
    }
}

/// Held until it is dropped.
pub struct Lock(Box<dyn Held>);

impl Lock {
    /// To hand it to the program that takes over
    /// ([`Programs::become_program`](crate::machine::Programs::become_program)).
    pub fn into_held(self) -> Box<dyn Held> {
        self.0
    }
}

/// None while another program has it. `what` says what it is for, to whoever
/// waits: "an update", "a backup".
pub fn try_take(machine: &Machine, which: Which, what: &str) -> Done<Option<Lock>> {
    let Some(held) = machine.files.lock(&which.path(machine))? else {
        return Ok(None);
    };
    // Only for people: a full disk is no reason not to go on.
    let _ = held.note(what);
    Ok(Some(Lock(held)))
}

/// Waits for it for so long. `waiting` is called once if it has to, with what
/// the other program does.
pub fn take(
    machine: &Machine,
    which: Which,
    what: &str,
    patience: Duration,
    waiting: &mut dyn FnMut(&str),
) -> Done<Lock> {
    let mut left = patience.as_secs();
    let mut said = false;
    loop {
        if let Some(lock) = try_take(machine, which, what)? {
            return Ok(lock);
        }
        if !said {
            said = true;
            waiting(&who(machine, which));
        }
        if left == 0 {
            return Err(Fault::new(
                Kind::Slow,
                format!("Another command is still at work: {}", who(machine, which)),
            ));
        }
        left -= 1;
        machine.clock.sleep(Duration::from_secs(1))?;
    }
}

/// The lock on changes, or a fault at once.
pub fn take_now(machine: &Machine, what: &str) -> Done<Lock> {
    take(machine, Which::Changes, what, Duration::ZERO, &mut |_| {})
}

/// The lock on changes that the program before this one handed over.
pub fn handed(machine: &Machine) -> Done<Option<Lock>> {
    Ok(machine
        .files
        .handed_lock(&Which::Changes.path(machine))?
        .map(Lock))
}

fn who(machine: &Machine, which: Which) -> String {
    match machine.read_text(&which.path(machine), 200) {
        Ok(Some(text)) if !text.trim().is_empty() => text.trim().to_string(),
        _ => "another moose command".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::made_up::MadeUp;

    #[test]
    fn a_second_command_waits_and_says_for_what() {
        let world = MadeUp::new();
        let machine = world.machine();
        let first = take_now(&machine, "an update").unwrap();
        assert!(
            try_take(&machine, Which::Copies, "copying")
                .unwrap()
                .is_some()
        );
        let mut heard = Vec::new();
        let fault = take(&machine, Which::Changes, "a backup", PATIENCE, &mut |who| {
            heard.push(who.to_string())
        });
        assert!(fault.is_err_and(|f| f.is(Kind::Slow) && f.what.contains("an update")));
        assert_eq!(heard, ["an update"]);
        drop(first);
        drop(take_now(&machine, "a backup").unwrap());
        // One that ends while the other waits.
        world.with(|w| w.lock_for(machine.places.lock(), 30));
        let before = machine.clock.now();
        take(&machine, Which::Changes, "a backup", PATIENCE, &mut |_| {}).unwrap();
        assert_eq!(machine.clock.now().since(before), 30);
    }
}
