//! The state's two places on the disk, written in turn. Each is a file of
//! [`BYTES`], which has all its room from the first day on: a write goes over
//! what is there, so a full disk stops none. It goes over the older of the two,
//! so lost power costs at most the write under way, and the newest whole one
//! counts.
//!
//! ```text
//! SHA-256 of all that follows, in hex \n
//! the form \n  the number of the write \n  the length of the JSON \n
//! the JSON, and spaces to the end
//! ```

use super::{State, locks::Lock};
use crate::{
    fault::{Done, Fault, Kind},
    machine::{Access, Machine},
    pipe::Sum,
};
use std::time::Duration;

/// Of each of the two files.
pub const BYTES: usize = 64 << 10;
/// What this program writes. It reads no higher one.
const FORM: u32 = 1;
const SUM: usize = 64;

/// One place as it was read.
enum Place {
    Whole {
        number: u64,
        state: Box<State>,
    },
    Missing,
    Damaged,
    /// Written by a newer program.
    Newer,
}

fn written(number: u64, state: &State) -> Done<Vec<u8>> {
    let json = serde_json::to_string(state)
        .map_err(|e| Fault::failed(format!("The state can't be written: {e}")))?;
    let mut text = format!("\n{FORM}\n{number}\n{}\n{json}", json.len());
    if text.len() > BYTES - SUM {
        return Err(Fault::new(
            Kind::TooBig,
            "The state got too long for its place",
        ));
    }
    text.push_str(&" ".repeat(BYTES - SUM - text.len()));
    Ok([Sum::of(text.as_bytes()).sha256.as_bytes(), text.as_bytes()].concat())
}

fn whole(data: &[u8]) -> Place {
    let read = || {
        let (sum, rest) = data.split_at_checked(SUM).filter(|_| data.len() == BYTES)?;
        if Sum::of(rest).sha256.as_bytes() != sum {
            return None;
        }
        let mut lines = std::str::from_utf8(rest)
            .ok()?
            .strip_prefix('\n')?
            .splitn(4, '\n');
        let form: u32 = lines.next()?.parse().ok()?;
        if form > FORM {
            return Some(Place::Newer);
        }
        let number = lines.next()?.parse().ok()?;
        let length: usize = lines.next()?.parse().ok()?;
        let state = serde_json::from_str(lines.next()?.get(..length)?).ok()?;
        Some(Place::Whole { number, state })
    };
    read().unwrap_or(Place::Damaged)
}

fn look(machine: &Machine, which: usize) -> Done<Place> {
    match machine
        .files
        .read(&machine.places.states()[which], BYTES as u64)
    {
        Ok(data) => Ok(whole(&data)),
        Err(fault) if fault.is(Kind::Gone) => Ok(Place::Missing),
        Err(fault) if fault.is(Kind::TooBig) => Ok(Place::Damaged),
        Err(fault) => Err(fault),
    }
}

/// The newest whole state, its number and its place.
fn newest(machine: &Machine) -> Done<(State, u64, usize)> {
    match (look(machine, 0)?, look(machine, 1)?) {
        (Place::Newer, _) | (_, Place::Newer) => Err(Fault::failed(
            "A newer moose-host than this one keeps this server, so this one leaves it alone",
        )),
        (Place::Whole { number: a, state }, Place::Whole { number: b, .. }) if a >= b => {
            Ok((*state, a, 0))
        }
        (_, Place::Whole { number, state }) => Ok((*state, number, 1)),
        (Place::Whole { number, state }, _) => Ok((*state, number, 0)),
        (Place::Missing, Place::Missing) => {
            Err(Fault::new(Kind::Gone, "No server is installed here"))
        }
        _ => Err(Fault::damaged(format!(
            "Both files in which moose-host keeps what it knows of this server are damaged ({} and {}), and it doesn't guess. \
             A backup holds the same: sudo moose restore",
            machine.places.states()[0].display(),
            machine.places.states()[1].display()
        ))),
    }
}

/// What the two places hold, as whoever reads them next would take it.
#[cfg(test)]
pub fn newest_of(places: &[Vec<u8>; 2]) -> Option<State> {
    let states = places.iter().filter_map(|data| match whole(data) {
        Place::Whole { number, state } => Some((number, *state)),
        _ => None,
    });
    states
        .max_by_key(|(number, _)| *number)
        .map(|(_, state)| state)
}

/// The state for somebody who only looks, and needs no lock. `Gone` if no
/// server is installed here, `Damaged` if neither place is whole.
pub fn read(machine: &Machine) -> Done<State> {
    // Two writes at just the wrong moments look like two damaged places.
    for _ in 0..3 {
        match newest(machine) {
            Err(fault) if fault.is(Kind::Damaged) => {
                machine.clock.sleep(Duration::from_millis(50))?
            }
            read => return read.map(|(state, ..)| state),
        }
    }
    newest(machine).map(|(state, ..)| state)
}

/// The state for whoever changes the server.
pub struct Store<'m> {
    machine: &'m Machine,
    state: State,
    number: u64,
    /// Which place holds it. The next write goes to the other.
    at: usize,
    /// After a write that failed: it may be on the disk all the same.
    unsure: bool,
}

impl<'m> Store<'m> {
    /// `Gone` if no server is installed here.
    pub fn open(machine: &'m Machine, _changes: &Lock) -> Done<Store<'m>> {
        let (state, number, at) = newest(machine)?;
        Ok(Store {
            machine,
            state,
            number,
            at,
            unsure: false,
        })
    }

    /// Both places, at the install. Takes the room they need for good.
    pub fn make(machine: &'m Machine, _changes: &Lock, mut state: State) -> Done<Store<'m>> {
        state.bound();
        for (which, path) in machine.places.states().iter().enumerate() {
            machine.put(path, &written(which as u64, &state)?, Access::SECRET)?;
        }
        Ok(Store {
            machine,
            state,
            number: 1,
            at: 1,
            unsure: false,
        })
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// Changes the state, in one write that is on the disk when this returns.
    /// After a fault the state is the one before, or the next `write` finds that
    /// it is the new one: so a step that needs it written isn't to be done.
    pub fn write(&mut self, change: impl FnOnce(&mut State)) -> Done {
        if self.unsure {
            (self.state, self.number, self.at) = newest(self.machine)?;
            self.unsure = false;
        }
        let mut state = self.state.clone();
        change(&mut state);
        state.bound();
        let (number, at) = (self.number + 1, 1 - self.at);
        let data = written(number, &state)?;
        let path = &self.machine.places.states()[at];
        let files = &self.machine.files;
        self.unsure = true;
        match files.overwrite(path, 0, &data) {
            // Its room is gone: whoever deleted it gets a new one made.
            Err(fault) if matches!(fault.kind, Kind::Gone | Kind::TooBig) => {
                self.machine.put(path, &data, Access::SECRET)?
            }
            written => {
                written?;
                files.flush(path)?;
            }
        }
        (self.state, self.number, self.at, self.unsure) = (state, number, at, false);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        machine::made_up::{End, MadeUp, Way},
        state::{Change, Failure, SetNumber, Step, Version, What, locks},
        time::Moment,
    };

    fn numbered(n: u32) -> State {
        State {
            current: Some(SetNumber(n)),
            newest_ran: Some(Version(0, 19, n)),
            ..State::default()
        }
    }

    /// A state written `n` times, its number in `current`.
    fn kept(n: u32) -> MadeUp {
        let world = MadeUp::new();
        let machine = world.machine();
        let lock = locks::take_now(&machine, "a test").unwrap();
        let mut store = Store::make(&machine, &lock, numbered(0)).unwrap();
        for n in 1..=n {
            store.write(|s| *s = numbered(n)).unwrap();
        }
        world
    }

    fn is(world: &MadeUp) -> u32 {
        read(&world.machine()).unwrap().current.unwrap().0
    }

    /// Every byte of what is written, and of the spaces after it some: all are
    /// under the one checksum.
    #[test]
    fn a_place_with_any_byte_broken_gives_way_to_the_other() {
        let world = kept(6);
        let machine = world.machine();
        let places = machine.places.states();
        let both = places
            .each_ref()
            .map(|path| machine.files.read(path, BYTES as u64).unwrap());
        let Place::Whole { number: a, .. } = whole(&both[0]) else {
            panic!()
        };
        let Place::Whole { number: b, .. } = whole(&both[1]) else {
            panic!()
        };
        assert_eq!(a.abs_diff(b), 1);
        let (new, old) = if a > b { (0, 1) } else { (1, 0) };
        let text = both[new].iter().rposition(|byte| *byte != b' ').unwrap();
        for at in (0..text + 50)
            .chain((text..BYTES).step_by(997))
            .chain([BYTES - 1])
        {
            let mut data = both[new].clone();
            data[at] ^= 1;
            assert!(matches!(whole(&data), Place::Damaged), "byte {at}");
        }
        for (broken, left) in [(new, 5), (old, 6)] {
            for at in [0, 63, 64, 66, 70, 200, BYTES - 1] {
                let mut data = both[broken].clone();
                data[at] ^= 1;
                world.with(|w| w.disk.set(&places[broken], &data));
                assert_eq!(is(&world), left, "byte {at} of place {broken}");
            }
            for cut in [0, 10, 100, BYTES - 1, BYTES + 1] {
                let mut data = both[broken].clone();
                data.resize(cut, b' ');
                world.with(|w| w.disk.set(&places[broken], &data));
                assert_eq!(is(&world), left, "{cut} bytes of place {broken}");
            }
            world.with(|w| w.disk.set(&places[broken], &both[broken]));
        }
        world.with(|w| places.iter().for_each(|path| w.disk.set(path, b"nothing")));
        let fault = read(&machine).unwrap_err();
        assert!(
            fault.is(Kind::Damaged) && fault.what.contains("moose restore"),
            "{fault}"
        );
        let lock = locks::take_now(&machine, "a test").unwrap();
        assert!(Store::open(&machine, &lock).is_err());
    }

    #[test]
    fn a_write_goes_on_after_a_place_was_broken_or_deleted() {
        for broken in [0, 1] {
            for gone in [false, true] {
                let world = kept(4);
                let machine = world.machine();
                let path = &machine.places.states()[broken];
                if gone {
                    machine.files.remove(path).unwrap();
                } else {
                    world.with(|w| w.disk.set(path, &[0; BYTES]));
                }
                let lock = locks::take_now(&machine, "a test").unwrap();
                let mut store = Store::open(&machine, &lock).unwrap();
                for n in [7, 8] {
                    store.write(|s| *s = numbered(n)).unwrap();
                    assert_eq!(is(&world), n);
                }
                assert!(machine.places.states().iter().all(|p| matches!(
                    whole(&machine.files.read(p, 1 << 20).unwrap()),
                    Place::Whole { .. }
                )));
            }
        }
    }

    /// At each step of a write and in each way: the state is the one before or
    /// the new one, and what comes next is written.
    #[test]
    fn a_write_that_breaks_leaves_the_old_state_or_the_new_one() {
        let steps = {
            let world = kept(3);
            world.count(|m| write(m, 9)).1
        };
        assert!(steps >= 4, "{steps}");
        for way in Way::ALL {
            for step in 1..=steps {
                let world = kept(3);
                world.break_at(step, way);
                let end = world.run(|m| write(m, 9));
                let now = is(&world);
                match end {
                    End::Ended(Ok(())) => assert_eq!(now, 9, "{way:?} at {step}"),
                    _ => assert!(now == 3 || now == 9, "{way:?} at {step}: {now}"),
                }
                // A full disk stops no write at all.
                assert!(way != Way::FullDisk || now == 9, "at {step}");
                world.run(|m| write(m, 10)).ended().unwrap();
                assert_eq!(is(&world), 10, "{way:?} at {step}");
            }
        }
    }

    fn write(machine: &Machine, n: u32) -> Done {
        let lock = locks::take_now(machine, "a test")?;
        Store::open(machine, &lock)?.write(|s| *s = numbered(n))
    }

    #[test]
    fn a_store_whose_write_failed_looks_again_before_the_next() {
        let world = kept(3);
        let machine = world.machine();
        let lock = locks::take_now(&machine, "a test").unwrap();
        let mut store = Store::open(&machine, &lock).unwrap();
        world.break_at(2, Way::FailAfter);
        store
            .write(|s| s.wanted = crate::state::Wanted::Running)
            .unwrap_err();
        // It is on the disk, though it was called a failure.
        store.write(|s| s.auto_update = Some(true)).unwrap();
        assert_eq!(store.state().wanted, crate::state::Wanted::Running);
        assert_eq!(read(&machine).unwrap(), *store.state());
    }

    #[test]
    fn a_state_with_all_of_it_comes_back_and_always_fits() {
        let world = kept(0);
        let machine = world.machine();
        let lock = locks::take_now(&machine, "a test").unwrap();
        let mut store = Store::open(&machine, &lock).unwrap();
        let uptime = machine.clock.uptime().unwrap();
        store
            .write(|s| {
                s.seen = (0..200)
                    .map(|n| crate::state::Seen {
                        version: Version(1, n, 0),
                        sha256: "a".repeat(64),
                        urgent: n % 2 == 0,
                        waited: 5,
                        clock: Moment(1),
                        uptime: uptime.clone(),
                    })
                    .collect();
                s.say = Some("é".repeat(100_000));
                s.backup.failed = Some(Failure {
                    since: Moment(1),
                    why: "x".repeat(100_000),
                    word: Default::default(),
                });
                s.change = Some(Change {
                    what: What::Update,
                    from: None,
                    to: SetNumber(2),
                    step: Step::Placed,
                    began: Moment(5),
                    databases: None,
                    https: false,
                    tries: None,
                });
            })
            .unwrap();
        let state = read(&machine).unwrap();
        assert_eq!(state, *store.state());
        assert_eq!(state.seen.len(), 20);
        assert!(
            state
                .seen
                .iter()
                .any(|seen| seen.version == Version(1, 199, 0))
        );
        assert!(state.facts().change.is_none() && state.facts().seen == state.seen);
    }

    #[test]
    fn a_state_of_a_newer_program_is_left_alone() {
        let world = kept(3);
        let text = format!("\n{}\n9\n2\n{{}}", FORM + 1);
        let text = format!("{text}{}", " ".repeat(BYTES - SUM - text.len()));
        let data = format!("{}{text}", Sum::of(text.as_bytes()).sha256);
        world.with(|w| {
            w.disk
                .set(&world.machine_places().states()[0], data.as_bytes())
        });
        assert!(
            read(&world.machine())
                .unwrap_err()
                .what
                .contains("newer moose-host")
        );
    }
}
