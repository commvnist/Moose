//! The program's own log: what it did and what others said to it, for whoever
//! looks for a fault. It is never a reason to fail, and names no secret.

use crate::{
    machine::{Access, Machine},
    output::clean,
};

/// Past this the log becomes `log.before`, and a new one begins.
const MOST: u64 = 1 << 20;
/// Of one entry.
const LONGEST: usize = 4_000;

/// Writes `text` with the time before each of its lines.
pub fn note(machine: &Machine, text: &str) {
    let now = machine.clock.now().iso();
    let text = clean(text);
    let mut lines = String::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        if lines.len() + line.len() > LONGEST {
            lines += &format!("{now} (and more)\n");
            break;
        }
        lines += &format!("{now} {line}\n");
    }
    let (log, before) = (machine.places.log(), machine.places.log_before());
    if matches!(machine.files.look(&log), Ok(Some(look)) if look.bytes > MOST) {
        let _ = machine.files.rename(&log, &before);
    }
    let _ = machine.files.append(&log, lines.as_bytes(), Access::SECRET);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::made_up::MadeUp;

    #[test]
    fn a_log_has_times_no_control_characters_and_an_end() {
        let world = MadeUp::new();
        let machine = world.machine();
        note(&machine, "one\n\n\x1b[31mtwo\x07");
        let log = machine.files.read(&machine.places.log(), MOST).unwrap();
        let log = String::from_utf8(log).unwrap();
        let now = machine.clock.now().iso();
        assert_eq!(log, format!("{now} one\n{now} two\n"));
        note(&machine, &"a long line\n".repeat(1_000));
        assert!(
            machine
                .files
                .look(&machine.places.log())
                .unwrap()
                .unwrap()
                .bytes
                < 20_000
        );
        for _ in 0..2_000 {
            note(&machine, &"x".repeat(900));
        }
        assert!(
            machine
                .files
                .look(&machine.places.log_before())
                .unwrap()
                .is_some()
        );
        assert!(
            machine
                .files
                .look(&machine.places.log())
                .unwrap()
                .unwrap()
                .bytes
                < MOST + 2_000
        );
    }
}
