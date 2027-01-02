//! Ctrl-C, a closed terminal and TERM become a flag that is looked at between
//! steps, so a command ends where it can.

use crate::fault::{Done, Fault};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

/// Copies of it are the same flag.
#[derive(Clone, Default)]
pub struct Stop {
    asked: Arc<AtomicBool>,
    held: Arc<AtomicU32>,
}

impl Stop {
    /// Does no more than set the flag, as a signal's handler may do no more.
    pub fn ask(&self) {
        self.asked.store(true, Ordering::SeqCst);
    }
    /// Whether it was asked to stop, held or not.
    pub fn is_asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }
    /// Until the result is dropped, nothing that runs is broken off and `check`
    /// is silent: for going on, or going back, to where the server is whole.
    #[must_use]
    pub fn hold(&self) -> Holding {
        self.held.fetch_add(1, Ordering::SeqCst);
        Holding(self.clone())
    }
    /// Whether what runs is to be broken off now.
    pub fn is_due(&self) -> bool {
        self.is_asked() && self.held.load(Ordering::SeqCst) == 0
    }
    /// A fault of the kind `Stopped` if so: for between two steps.
    pub fn check(&self) -> Done {
        if self.is_due() {
            Err(Fault::stopped())
        } else {
            Ok(())
        }
    }
}

pub struct Holding(Stop);

impl Drop for Holding {
    fn drop(&mut self) {
        self.0.held.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_waits_while_it_is_held() {
        let stop = Stop::default();
        assert!(stop.check().is_ok());
        let (one, two) = (stop.hold(), stop.hold());
        stop.clone().ask();
        drop(one);
        assert!(stop.check().is_ok() && stop.is_asked());
        drop(two);
        assert!(stop.check().is_err());
    }
}
