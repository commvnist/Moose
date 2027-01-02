//! systemd, by systemctl.

use super::program::Program;
use crate::{
    fault::Done,
    machine::{Stop, UnitState, Units},
};
use std::{path::Path, time::Duration};

const SOON: Duration = Duration::from_secs(60);
/// A backup that is asked to end clears up first.
const ENDING: Duration = Duration::from_secs(300);

pub struct RealUnits {
    pub stop: Stop,
}

impl RealUnits {
    fn tell(&self, args: &[&str], limit: Duration) -> Done {
        Program::new("systemctl", args)
            .limit(limit)
            .text(&self.stop, 1 << 20)
            .map(drop)
    }
}

/// Out of `systemctl show`.
pub(super) fn state_of(said: &str) -> UnitState {
    let has = |line: &str| said.lines().any(|one| one == line);
    UnitState {
        enabled: has("UnitFileState=enabled"),
        active: has("ActiveState=active")
            || has("ActiveState=activating")
            || has("ActiveState=reloading"),
        failed: has("ActiveState=failed"),
    }
}

impl Units for RealUnits {
    fn are_there(&self) -> bool {
        Path::new("/run/systemd/system").is_dir()
    }
    fn reload(&self) -> Done {
        self.tell(&["daemon-reload"], SOON)
    }
    fn state(&self, unit: &str) -> Done<UnitState> {
        let args = ["show", "--property=UnitFileState,ActiveState", "--", unit];
        Ok(state_of(
            &Program::new("systemctl", args)
                .limit(SOON)
                .text(&self.stop, 10_000)?,
        ))
    }
    fn enable(&self, unit: &str) -> Done {
        self.tell(&["enable", "--now", "--quiet", "--", unit], SOON)
    }
    fn disable(&self, unit: &str) -> Done {
        self.tell(&["disable", "--now", "--quiet", "--", unit], ENDING)
    }
    fn start(&self, unit: &str) -> Done {
        self.tell(&["start", "--no-block", "--", unit], SOON)
    }
    fn stop(&self, unit: &str) -> Done {
        self.tell(&["stop", "--", unit], ENDING)
    }
}
