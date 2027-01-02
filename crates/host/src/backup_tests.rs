//! Making a backup on a made-up server, broken at every step; a year of hours
//! with a clock that jumps; and what a changed copy is taken for.

use super::*;
use crate::{
    machine::{
        Project, Up,
        made_up::{
            MadeUp, Way, World,
            docker::{dump_of, volume_folder},
            opened,
        },
    },
    places::Places,
    state::{self, Change, SetNumber, Step, What},
    walk::{Case, Walk},
};
use std::collections::BTreeSet;

pub const KEY: &str = "AGE-SECRET-KEY-PQ-1OWNER";
const PASSWORD: &str = "0123456789abcdef-password";
const MESSAGES: &str = "what ann wrote to ben";
const COMPOSE: &str = "services:
  postgres:
    image: postgres:18
  moosed:
    image: ${MOOSE_IMAGE}
";

fn volume(name: &str) -> PathBuf {
    volume_folder(VOLUME).join(name)
}

pub fn opener(machine: &Machine) -> Opener {
    Opener::of(machine, KEY).unwrap()
}

/// A server that runs, with a key for backups and none made yet. Nothing that
/// is secret of it may be anywhere others read.
pub fn server() -> MadeUp {
    let world = MadeUp::new();
    let places = world.machine_places();
    world.with(|w| {
        w.secrets
            .extend([KEY, PASSWORD, MESSAGES].map(String::from));
        let set = places.set(SetNumber(1));
        for (name, text) in [
            ("compose.yaml", COMPOSE.to_string()),
            (
                ".env",
                format!("MOOSE_IMAGE=moose:1\nPOSTGRES_PASSWORD={PASSWORD}\n"),
            ),
            ("image", "moose:1\n".into()),
            ("version", "0.19.0\n".into()),
        ] {
            w.disk.set(&set.join(name), text.as_bytes());
        }
        w.docker.add_image("id-pg", "postgres:18");
        w.docker.add_image("id-1", "moose:1");
        w.docker
            .databases
            .insert(DATABASE.into(), MESSAGES.as_bytes().to_vec());
        w.docker.volumes.insert(VOLUME.into());
        for name in ["aa11", "bb22", "cc33.part", ".parts-since"] {
            w.disk
                .set(&volume(name), format!("sealed {name}").as_bytes());
        }
    });
    world
        .run(|machine| {
            let lock = locks::take_now(machine, "an install").unwrap();
            let one = SetNumber(1);
            machine
                .put_link(&places.link_to(one), &places.current())
                .unwrap();
            let project = Project {
                folder: places.home.clone(),
                env: places.current().join(".env"),
                files: vec![places.current().join("compose.yaml")],
            };
            machine.docker.up(&project, &Up::default()).unwrap();
            let state = State {
                wanted: Wanted::Running,
                current: Some(one),
                good: Some(one),
                newest_ran: Some(Version(0, 19, 0)),
                ..State::default()
            };
            Store::make(machine, &lock, state).unwrap();
            key::set(machine, &opener(machine)).unwrap();
        })
        .ended();
    world.with(|w| {
        let kept = w.disk.text(&places.backup_key()).unwrap();
        let seal = kept.lines().find(|line| line.starts_with("seal ")).unwrap();
        w.secrets.insert(seal[14..].to_string());
    });
    world
}

/// The same with two backups, of which the next one clears the older away, and
/// a file with it that only that one names.
pub fn server_with_two() -> MadeUp {
    let world = server();
    world.with(|w| w.disk.set(&volume("old0"), b"sealed old0"));
    assert_eq!(world.run(work).ended(), Exit::Done);
    world.with(|w| {
        w.disk.remove(&volume("old0"), false).unwrap();
        w.disk.set(&volume("dd44"), b"sealed dd44");
        w.pass(Duration::from_secs(3_600));
    });
    assert_eq!(world.run(work).ended(), Exit::Done);
    world.with(|w| {
        w.disk.set(&volume("ee55"), b"sealed ee55");
        w.pass(Duration::from_secs(47 * 3_600));
    });
    world
}

/// The state as the next command would read it, without a step.
pub fn known(w: &World) -> State {
    let places = Places::default().states();
    state::newest_of(&places.map(|path| w.disk.get(&path).unwrap_or_default()))
        .expect("one place is whole")
}

pub fn names_in(w: &World) -> Vec<String> {
    let all = w.disk.list(&Places::default().backups()).unwrap();
    all.into_iter()
        .filter(|name| Moment::from_stamp(name).is_some())
        .collect()
}

/// Looks at a backup without the program's own way of doing it. Gives its
/// number and members' files.
fn whole(w: &World, name: &str, seal: &Seal) -> Result<(Manifest, BTreeSet<String>), String> {
    let places = Places::default();
    let folder = places.backup(name);
    let read = |file: &str| {
        w.disk
            .get(&folder.join(file))
            .ok_or(format!("{name} has no {file}"))
    };
    let manifest = String::from_utf8(read("manifest")?).map_err(|_| "no text")?;
    let sealed = String::from_utf8(read("seal")?).map_err(|_| "no text")?;
    if !seal.is_over(manifest.as_bytes(), sealed.trim()) {
        return Err(format!("the seal of {name} is wrong"));
    }
    let manifest = Manifest::parse(&manifest).ok_or(format!("the manifest of {name} is wrong"))?;
    for (file, sum) in manifest.sums() {
        if Sum::of(&read(file)?) != *sum {
            return Err(format!("{file} of {name} isn't what the manifest says"));
        }
    }
    let open = |file: &str| opened(KEY, &read(file)?).map_err(|fault| fault.what);
    if open("database.age")? != dump_of(MESSAGES.as_bytes()) {
        return Err(format!("{name} holds another database"));
    }
    let settings = String::from_utf8(open("settings.age")?).map_err(|_| "no text")?;
    if !settings.contains(PASSWORD) || !settings.contains("\"facts\":{\"wanted\"") {
        return Err(format!("{name} holds other settings"));
    }
    let mut files = BTreeSet::new();
    for line in String::from_utf8(read("files.list")?)
        .map_err(|_| "no text")?
        .lines()
    {
        let (sum, file) = one_file(line).ok_or("a wrong line in the list")?;
        let data = w.disk.get(&places.pool().join(file));
        if data.is_none_or(|data| Sum::of(&data) != sum) {
            return Err(format!("{file}, which {name} names, isn't in the pool"));
        }
        files.insert(file.to_string());
    }
    Ok((manifest, files))
}

/// Each backup is whole, as is the one from before, and nothing ever was on the
/// disk that somebody could read.
pub fn all_whole(
    w: &World,
    seal: &Seal,
    before: Option<&str>,
) -> Result<Vec<(String, Manifest)>, String> {
    let mut all = Vec::new();
    for name in names_in(w) {
        all.push((name.clone(), whole(w, &name, seal)?.0));
    }
    if let Some(before) = before
        && !all.iter().any(|(name, _)| name == before)
    {
        return Err(format!("the backup from before, {before}, is gone"));
    }
    for hidden in [MESSAGES, "\"facts\"", KEY] {
        if w.disk.ever_held(hidden) {
            return Err("something secret was on the disk in clear".into());
        }
    }
    all.sort_by_key(|(_, manifest)| manifest.number);
    Ok(all)
}

/// On a disk that is full older ones give way, once there is a newer one.
fn gives_way(w: &World, broken: Option<(usize, Way)>, before: &str) -> bool {
    matches!(broken, Some((_, Way::FullDisk)))
        && known(w).backup.last.is_some_and(|last| last != before)
}

pub fn leftovers(w: &World) -> Vec<String> {
    let places = Places::default();
    let mut named = BTreeSet::new();
    for name in names_in(w) {
        let list = w.disk.text(&places.backup(&name).join("files.list"));
        let list = list.unwrap_or_default();
        named.extend(
            list.lines()
                .filter_map(|l| Some(one_file(l)?.1.to_string())),
        );
    }
    let mut left: Vec<String> = w
        .disk
        .below(&places.home)
        .iter()
        .map(|path| path.display().to_string())
        .filter(|path| {
            path.ends_with(PART)
                || (path.ends_with(".new") && *path != places.copies_new().display().to_string())
        })
        .collect();
    let pool = w.disk.list(&places.pool()).unwrap_or_default();
    left.extend(pool.into_iter().filter(|name| !named.contains(name)));
    if w.disk.is_there(&places.copying()) {
        left.push("host/copying".into());
    }
    for folder in [places.copies(), places.copies_new()] {
        if w.disk.is_there(&folder) && !w.disk.is_there(&folder.join("to")) {
            left.push(folder.display().to_string());
        }
    }
    if known(w).backup.woke {
        left.push("a database that was started for a backup".into());
    }
    left
}

/// The part of the run each minute that belongs to backups.
pub fn tick(machine: &Machine) -> Exit {
    let run = || -> Done {
        let lock = locks::take_now(machine, "the run each minute")?;
        tidy(machine, &mut Store::open(machine, &lock)?)
    };
    match run() {
        Ok(()) => Exit::Done,
        Err(_) => Exit::HalfDone,
    }
}

fn running(w: &World) -> Vec<(String, bool)> {
    let parts = w.docker.containers.iter();
    parts
        .map(|c| (c.part.service.clone(), c.part.running))
        .collect()
}

fn stop_server(world: &MadeUp) {
    world
        .run(|machine| {
            let parts = machine.docker.parts().unwrap();
            let ids: Vec<&str> = parts.iter().map(|part| part.id.as_str()).collect();
            machine.docker.stop(&ids, Duration::ZERO).unwrap();
            let lock = locks::take_now(machine, "stop").unwrap();
            let mut store = Store::open(machine, &lock).unwrap();
            store.write(|s| s.wanted = Wanted::Stopped).unwrap();
        })
        .ended();
}

fn walk_over(name: &str, stopped: bool, twice: bool) {
    let make = || {
        let world = server_with_two();
        if stopped {
            stop_server(&world);
        }
        world
    };
    let world = make();
    let make = || world.another();
    let seal = opener(&world.machine()).seal;
    let (before, runs) = world.with(|w| (names_in(w).pop().unwrap(), running(w)));
    let holds = |w: &World, case: &Case| {
        let gives = gives_way(w, case.broken, &before);
        let all = all_whole(w, &seal, (!gives).then_some(before.as_str()))?;
        let state = known(w);
        let made = all.last().is_some_and(|(name, _)| *name != before);
        match case.exit {
            Some(Exit::Done)
                if !made || state.backup.last != Some(all.last().unwrap().0.clone()) =>
            {
                return Err("it said done, and there is no new backup".into());
            }
            Some(Exit::Done) if state.backup.failed.is_some() => {
                return Err("it said done, and the state says that it failed".into());
            }
            _ => {}
        }
        if case.broken.is_none() && (all.len() != 2 || state.backup.at_rest != stopped) {
            return Err(format!("unbroken it leaves {} backups", all.len()));
        }
        if running(w) != runs {
            return Err(format!("what runs changed: {:?}", running(w)));
        }
        Ok(())
    };
    let walk = Walk {
        name,
        world: &make,
        command: &command,
        tick: &tick,
        open: &|w| known(w).change.is_some(),
        left: &leftovers,
        holds: &holds,
    };
    if twice {
        walk.walk_twice(Way::StopAfter, Way::CutPower).all_held();
    } else {
        let walked = walk.walk().all_held();
        assert!(walked.steps > 80, "{walked:?}");
    }
}

#[test]
fn a_backup_holds_wherever_it_breaks() {
    walk_over("backup", false, false);
}

#[test]
fn a_backup_of_a_stopped_server_leaves_it_stopped() {
    walk_over("backup of a stopped server", true, false);
}

#[test]
fn clearing_up_after_a_backup_bears_being_broken_too() {
    walk_over("backup, twice", false, true);
}

/// Without the run each minute in between.
#[test]
fn the_next_backup_goes_well_wherever_the_last_one_broke() {
    let start = server_with_two();
    let steps = start.another().count(command).1;
    let seal = opener(&MadeUp::new().machine()).seal;
    for way in Way::ALL {
        for step in 1..=steps {
            let world = start.another();
            let before = world.with(|w| names_in(w).pop().unwrap());
            world.break_at(step, way);
            world.run(command);
            let gives = world.with(|w| {
                w.disk.full = false;
                gives_way(w, Some((step, way)), &before)
            });
            assert_eq!(
                world.run(command).ended(),
                Exit::Done,
                "{way:?} at {step}: {:?}",
                world.with(|w| w.terminal.said.clone())
            );
            world.with(|w| {
                let all = all_whole(w, &seal, (!gives).then_some(before.as_str())).unwrap();
                assert!(
                    all.len() >= 2 && leftovers(w).is_empty(),
                    "{way:?} at {step}"
                );
                let (_, files) = whole(w, &all.last().unwrap().0, &seal).unwrap();
                assert_eq!(
                    files.into_iter().collect::<Vec<_>>(),
                    ["aa11", "bb22", "dd44", "ee55"]
                );
            });
        }
    }
}

#[test]
fn without_a_whole_key_no_backup_is_made_and_it_is_said() {
    for text in [None, Some("made")] {
        let world = server();
        let key = world.machine_places().backup_key();
        world.with(|w| match text {
            Some(text) => w.disk.set(&key, text.as_bytes()),
            None => w.disk.remove(&key, false).unwrap(),
        });
        assert_eq!(world.run(command).ended(), Exit::NotDone);
        world.with(|w| {
            assert!(names_in(w).is_empty() && leftovers(w).is_empty());
            let failed = known(w).backup.failed.unwrap();
            assert!(failed.why.contains("moose backup-key"), "{}", failed.why);
        });
    }
}

#[test]
fn none_is_made_while_a_change_is_open_or_the_disk_is_too_full() {
    let world = server();
    let change = |change: Option<Change>| {
        move |machine: &Machine| {
            let lock = locks::take_now(machine, "a test").unwrap();
            let mut store = Store::open(machine, &lock).unwrap();
            store.write(|s| s.change = change).unwrap();
        }
    };
    let open = Change {
        what: What::Update,
        from: None,
        to: SetNumber(2),
        step: Step::Begun,
        began: Moment(1),
        databases: None,
        https: false,
        tries: None,
    };
    world.run(change(Some(open))).ended();
    assert_eq!(world.run(work).ended(), Exit::NotDone);
    world.run(change(None)).ended();
    world.with(|w| w.disk.size = 1 << 30);
    assert_eq!(world.run(work).ended(), Exit::NotDone);
    world.with(|w| {
        let why = known(w).backup.failed.unwrap().why;
        assert!(why.contains("nearly full"), "{why}");
        assert!(names_in(w).is_empty());
        w.disk.size = 100 << 30;
    });
    assert_eq!(world.run(work).ended(), Exit::Done);
    world.with(|w| assert_eq!(known(w).backup.failed, None));
}

/// On another disk members' files are copied, and a file that a backup which
/// broke off left in the pool counts for nothing.
#[test]
fn members_files_are_copied_where_they_cannot_be_linked() {
    let world = server();
    world.with(|w| w.disk.set(&Places::default().pool().join("aa11"), b"half"));
    let steps = world
        .run(|machine| {
            work(machine);
            world.steps()
        })
        .ended();
    let link = steps
        .iter()
        .position(|step| step.starts_with("name ") && step.contains("aa11"))
        .unwrap();
    let world = server();
    world.with(|w| w.disk.set(&Places::default().pool().join("aa11"), b"half"));
    world.break_at(link + 1, Way::Fail);
    assert_eq!(world.run(work).ended(), Exit::Done);
    let seal = opener(&world.machine()).seal;
    world.with(|w| {
        let name = names_in(w).pop().unwrap();
        assert_eq!(whole(w, &name, &seal).unwrap().1.len(), 2);
        let look = |name: &str| w.disk.look(&Places::default().pool().join(name)).unwrap();
        assert_eq!((look("aa11").names, look("bb22").names), (1, 2));
    });
}

// ---- Changed copies ----

#[test]
fn a_backup_that_was_changed_is_seen() {
    let world = server_with_two();
    let machine = world.machine();
    let opener = opener(&machine);
    let names = world.with(|w| names_in(w));
    let places = machine.places.clone();
    let folder = places.backup(&names[1]);
    let judge = || match look_at(&machine, &folder, &|id| opener.seal_of(id)).unwrap() {
        Ok(backup) => opens(&machine, &backup, &opener),
        Err(why) => Err(Fault::damaged(why)),
    };
    judge().unwrap();
    for file in [MANIFEST, SEAL, LIST, DATABASE_FILE, SETTINGS_FILE] {
        let path = folder.join(file);
        let good = machine.files.read(&path, 100_000).unwrap();
        for at in (0..good.len()).step_by(7) {
            let mut data = good.clone();
            data[at] ^= 1;
            world.with(|w| w.disk.set(&path, &data));
            assert!(judge().unwrap_err().is(Kind::Damaged), "{file}, byte {at}");
        }
        world.with(|w| w.disk.set(&path, &good[..good.len() - 2]));
        assert!(judge().unwrap_err().is(Kind::Damaged), "{file}, cut");
        // That of the other backup, which is as good by itself.
        let other = machine
            .files
            .read(&places.backup(&names[0]).join(file), 100_000);
        let other = other.unwrap();
        if other != good {
            world.with(|w| w.disk.set(&path, &other));
            assert!(judge().is_err(), "{file} of another backup");
        }
        machine.files.remove(&path).unwrap();
        assert!(judge().unwrap_err().is(Kind::Damaged), "no {file}");
        world.with(|w| w.disk.set(&path, &good));
    }
    judge().unwrap();

    // Whoever knows the public key alone makes one that opens, and no seal.
    let theirs = Opener::of(&machine, "AGE-SECRET-KEY-PQ-1THEIRS").unwrap();
    let text = machine.files.read(&folder.join(MANIFEST), 10_000).unwrap();
    world.with(|w| {
        w.disk
            .set(&folder.join(SEAL), theirs.seal.over(&text).as_bytes())
    });
    assert!(judge().unwrap_err().what.contains("seal"));
    let for_theirs = look_at(&machine, &folder, &|id| theirs.seal_of(id)).unwrap();
    assert!(for_theirs.unwrap_err().contains("another key"));
    // It neither counts nor is touched.
    let keeper = key::read(&machine).unwrap();
    let all = all(&machine, &keeper).unwrap();
    assert_eq!((all.whole.len(), all.others.len()), (1, 1));
}

#[test]
fn a_form_to_come_is_left_alone_and_an_odd_manifest_is_none() {
    let world = server();
    let machine = world.machine();
    let opener = opener(&machine);
    assert_eq!(world.run(work).ended(), Exit::Done);
    let machine = world.machine();
    let folder = machine
        .places
        .backup(&world.with(|w| names_in(w).remove(0)));
    let text = world.with(|w| w.disk.text(&folder.join(MANIFEST)).unwrap());
    for (from, to, why) in [
        ("moose-backup 1", "moose-backup 2", "newer moose-host"),
        ("number ", "number x", "isn't one"),
        ("sum ", "sun ", "isn't one"),
    ] {
        let changed = text.replacen(from, to, 1);
        world.with(|w| {
            w.disk.set(&folder.join(MANIFEST), changed.as_bytes());
            let seal = opener.seal.over(changed.as_bytes());
            w.disk.set(&folder.join(SEAL), seal.as_bytes());
        });
        let said = look_at(&machine, &folder, &|id| opener.seal_of(id)).unwrap();
        assert!(said.unwrap_err().contains(why), "{to}");
    }
}

// ---- Which stay ----

/// Every hour of a year, with a server that changes version, a clock that is
/// put forward and back, starts of the machine, and members who send and delete.
#[test]
fn a_year_of_hours_keeps_what_it_promises_whatever_the_clock_says() {
    let world = server();
    let places = world.machine_places();
    // When each was really made, in hours.
    let mut made: BTreeMap<String, usize> = BTreeMap::new();
    let mut off: i64 = 0;
    let mut most = 0;
    for hour in 0..365 * 24 {
        world.with(|w| {
            w.pass(Duration::from_secs(3_600));
            let jump: i64 = match hour {
                700 => 400 * DAY,
                730 => -400 * DAY,
                2_000 => -90 * DAY,
                2_010 => 90 * DAY,
                4_000 => 9 * HOUR,
                4_001 => -9 * HOUR,
                _ => 0,
            };
            off += jump;
            w.now = Moment(w.now.0 + jump);
            // Months with a battery that is empty: each start begins in 2001.
            if hour % 900 == 899 {
                w.cut_power(crate::machine::made_up::Names::Lost);
                if hour > 5_000 {
                    w.now = Moment(1_000_000_000);
                }
            }
            if hour % 200 == 50 {
                let (new, old) = (hour / 200, hour / 200 - usize::from(hour > 1_000) * 5);
                w.disk.set(&volume(&format!("f{new}")), b"sealed");
                if old != new {
                    w.disk.remove(&volume(&format!("f{old}")), false).unwrap();
                }
            }
            if hour == 6_000 {
                let set = places.set(SetNumber(1));
                w.disk.set(&set.join("version"), b"0.20.0");
            }
        });
        let before = world.with(|w| known(w).backup.last);
        assert_eq!(world.run(work).ended(), Exit::Done, "hour {hour}");
        world.with(|w| {
            let names = names_in(w);
            let last = known(w).backup.last.unwrap();
            assert!(names.contains(&last) && !made.contains_key(&last));
            assert!(before.is_none_or(|before| names.contains(&before)));
            made.insert(last, hour);
            made.retain(|name, _| names.contains(name));
            assert_eq!(made.len(), names.len());
            most = most.max(names.len());
            let ages: BTreeSet<usize> = made.values().map(|then| hour - then).collect();
            // A start of the machine with a wrong clock hides an hour.
            for wanted in 0..24.min(hour) {
                assert!(
                    ages.contains(&wanted),
                    "hour {hour}: none {wanted} hours old"
                );
            }
            for (upto, step) in [(6 * 24, 25), (3 * 168, 8 * 24)] {
                for from in (0..upto.min(hour).saturating_sub(step)).step_by(step) {
                    assert!(
                        ages.range(from..=from + step).next().is_some(),
                        "hour {hour}: none from {from} to {} hours old: {ages:?}",
                        from + step
                    );
                }
            }
            // That of the version before, for as long as there is one.
            assert!(
                hour < 6_000 || ages.contains(&(hour - 5_999)),
                "hour {hour}"
            );
        });
    }
    assert!((30..=37).contains(&most), "{most}");
    world.with(|w| {
        let left = leftovers(w);
        assert!(left.is_empty(), "{left:?}");
    });
}

/// Puts a backup there that claims to be of a size.
fn claim(world: &MadeUp, number: u64, megabytes: u64, version: Version, files: &[(&str, u64)]) {
    let machine = world.machine();
    let keeper = key::read(&machine).unwrap();
    let list: String = files
        .iter()
        .map(|(name, bytes)| format!("{} {bytes} {name}\n", "0".repeat(64)))
        .collect();
    let made = Moment(1_798_812_192 + number as i64 * HOUR);
    let sum = |bytes| Sum {
        bytes,
        sha256: "0".repeat(64),
    };
    let manifest = Manifest {
        key: keeper.id.clone(),
        number,
        made,
        uptime: machine.clock.uptime().unwrap(),
        run: number * HOUR as u64,
        version,
        image: "moose:1".into(),
        database: sum(megabytes * 1_000_000),
        settings: sum(0),
        files: Sum::of(list.as_bytes()),
    };
    world.with(|w| {
        let folder = machine.places.backup(&made.stamp());
        let text = manifest.text();
        let seal = keeper.seal.over(text.as_bytes());
        for (name, data) in [
            (MANIFEST, text.as_str()),
            (SEAL, &seal),
            (LIST, &list),
            (DATABASE_FILE, ""),
            (SETTINGS_FILE, ""),
        ] {
            w.disk.set(&folder.join(name), data.as_bytes());
        }
        for (name, _) in files {
            w.disk.set(&machine.places.pool().join(name), b"sealed");
        }
    });
}

fn clear(world: &MadeUp) -> Vec<u64> {
    let machine = world.machine();
    let keeper = key::read(&machine).unwrap();
    let now = all(&machine, &keeper).unwrap();
    let newest = now.whole.last().unwrap().name.clone();
    keep::clear(&machine, &BTreeMap::new(), now, Some(&newest), 0).unwrap();
    let left = all(&machine, &keeper).unwrap().whole;
    left.iter().map(|backup| backup.manifest.number).collect()
}

#[test]
fn room_bounds_what_stays_and_never_takes_the_last() {
    let (old, new) = (Version(0, 19, 0), Version(0, 20, 0));
    let world = server();
    claim(&world, 1, 1_100, old, &[]);
    for number in 2..=40 {
        claim(&world, number, 1_100, new, &[]);
    }
    // A quarter of 100 GiB holds 24 of them, and 26 would stay.
    let wanted: Vec<u64> = [1, 17].into_iter().chain(19..=40).collect();
    assert_eq!(clear(&world), wanted);
    world.with(|w| w.disk.full = true);
    assert_eq!(clear(&world), [1, 40]);
    assert_eq!(clear(&world), [1, 40]);
}

#[test]
fn files_that_members_deleted_give_way_past_their_bound() {
    let version = Version(0, 20, 0);
    let world = server();
    let gb = 1_000_000_000;
    claim(&world, 1, 1, version, &[("a", 3 * gb), ("live", 9 * gb)]);
    claim(&world, 2, 1, version, &[("b", 2 * gb), ("live", 9 * gb)]);
    claim(&world, 3, 1, version, &[("c", gb), ("live", 9 * gb)]);
    claim(&world, 4, 1, version, &[("live", 9 * gb)]);
    let pool = || world.with(|w| w.disk.list(&Places::default().pool()).unwrap());
    // A quarter of 20 GB: what was deleted first goes.
    assert_eq!(clear(&world), [1, 2, 3, 4]);
    assert_eq!(pool(), ["b", "c", "live"]);
    world.with(|w| w.disk.full = true);
    assert_eq!(clear(&world), [4]);
    assert_eq!(pool(), ["live"]);
}

#[test]
fn none_goes_for_the_sake_of_a_damaged_one() {
    let world = server_with_two();
    let (first, last) = world.with(|w| {
        let names = names_in(w);
        (names[0].clone(), names[1].clone())
    });
    let machine = world.machine();
    world.with(|w| {
        let path = Places::default().backup(&last).join(DATABASE_FILE);
        w.disk.set(&path, b"rotten");
        w.disk.full = true;
    });
    let keeper = key::read(&machine).unwrap();
    let now = all(&machine, &keeper).unwrap();
    assert_eq!(now.whole.len(), 2);
    keep::clear(&machine, &BTreeMap::new(), now, None, 0).unwrap();
    assert_eq!(world.with(|w| names_in(w)), [first, last]);
}

/// Rot in a list costs neither later backups nor a file that is still there.
#[test]
fn a_damaged_list_stops_no_later_backup() {
    for rot in [&b"\xff\xfe"[..], b"nothing of a list"] {
        let world = server_with_two();
        let seal = opener(&world.machine()).seal;
        world.with(|w| {
            for name in names_in(w) {
                let list = Places::default().backup(&name).join(LIST);
                w.disk.set(&list, rot);
            }
        });
        assert_eq!(world.run(work).ended(), Exit::Done);
        world.with(|w| {
            let last = known(w).backup.last.unwrap();
            assert_eq!(whole(w, &last, &seal).unwrap().1.len(), 4);
        });
    }
}

#[test]
fn what_is_being_copied_stays_until_that_is_done() {
    let world = server_with_two();
    let places = world.machine_places();
    let names = world.with(|w| names_in(w));
    world.with(|w| {
        w.disk.set(&places.copying(), names.join("\n").as_bytes());
        w.lock_for(places.copy_lock(), 1_000_000);
    });
    assert_eq!(world.run(work).ended(), Exit::Done);
    world.with(|w| assert_eq!(names_in(w).len(), 3));
    world.with(|w| w.pass(Duration::from_secs(1_000_001)));
    assert_eq!(world.run(work).ended(), Exit::Done);
    world.with(|w| assert!(!names_in(w).contains(&names[0])));
}

// ---- When ----

#[test]
fn a_backup_is_due_by_the_hour_and_by_how_long_the_last_one_took() {
    let settings = |text: &str| settings_in(text);
    let mut state = State {
        wanted: Wanted::Running,
        ..State::default()
    };
    let now = Moment(1_000_000);
    let hour = Duration::from_secs(3_600);
    assert!(is_due(&state, &settings(""), now));
    assert!(!is_due(&state, &settings("MOOSE_BACKUP_EVERY=off"), now));
    state.backup.tried = Some(now);
    assert!(!is_due(&state, &settings(""), now));
    assert!(is_due(&state, &settings(""), now.plus(hour)));
    assert!(is_due(
        &state,
        &settings("MOOSE_BACKUP_EVERY=99"),
        now.plus(hour)
    ));
    assert!(!is_due(
        &state,
        &settings("MOOSE_BACKUP_EVERY=2"),
        now.plus(hour)
    ));
    // A clock that was put back.
    assert!(is_due(&state, &settings(""), Moment(5)));
    state.backup.seconds = 12 * 60;
    assert!(!is_due(&state, &settings(""), now.plus(hour)));
    assert!(is_due(&state, &settings(""), now.plus(hour * 2)));
    state.wanted = Wanted::Stopped;
    assert!(is_due(&state, &settings(""), now.plus(hour * 2)));
    state.backup.at_rest = true;
    assert!(!is_due(&state, &settings(""), now.plus(hour * 2)));
    state.wanted = Wanted::Moved;
    state.backup.at_rest = false;
    assert!(!is_due(&state, &settings(""), now.plus(hour * 2)));
}

#[test]
fn one_broken_off_is_due_as_before_and_one_that_failed_waits() {
    let world = server();
    world.break_at(40, Way::CtrlC);
    assert_eq!(world.run(work).ended(), Exit::NotDone);
    world.with(|w| {
        let backup = known(w).backup;
        assert!(backup.tried.is_none() && backup.failed.is_none());
    });
    world.with(|w| w.docker.away = true);
    let began = world.with(|w| w.now);
    for _ in 0..2 {
        assert_eq!(world.run(work).ended(), Exit::NotDone);
        world.with(|w| w.pass(Duration::from_secs(3_600)));
    }
    world.with(|w| {
        let backup = known(w).backup;
        assert_eq!(backup.failed.unwrap().since, began);
        assert!(backup.tried > Some(began));
    });
}

// ---- The key's commands ----

#[test]
fn a_new_key_holds_wherever_it_breaks() {
    use crate::{machine::made_up::PASTE, words::Key};
    let make = || {
        let world = server_with_two();
        world.with(|w| w.terminal.types = [PASTE.to_string()].into());
        world
    };
    let world = make();
    let make = || world.another();
    let seal = opener(&world.machine()).seal;
    let before = world.with(|w| names_in(w).pop().unwrap());
    let holds = |w: &World, case: &Case| {
        let machine_key = w.disk.text(&Places::default().backup_key()).unwrap();
        if machine_key
            .lines()
            .last()
            .is_none_or(|l| !l.starts_with("sum "))
        {
            return Err("what is kept of the key isn't whole".into());
        }
        if !gives_way(w, case.broken, &before) {
            whole(w, &before, &seal)?;
        }
        if w.terminal.shown.iter().any(|key| w.disk.ever_held(key)) {
            return Err("the key was on the disk".into());
        }
        if case.exit == Some(Exit::Done) {
            let name = known(w).backup.last.ok_or("no backup")?;
            let data = w
                .disk
                .get(&Places::default().backup(&name).join("database.age"));
            opened(&w.terminal.shown[0], &data.ok_or("no database")?).map_err(|f| f.what)?;
        }
        Ok(())
    };
    Walk {
        name: "a new key",
        world: &make,
        command: &|machine| key::command(machine, &Key::New),
        tick: &tick,
        open: &|_| false,
        left: &leftovers,
        holds: &holds,
    }
    .walk()
    .all_held();

    // The new key opens the newest, and the old one no longer does.
    let run = |what: Key, types: &[&str]| {
        world.with(|w| w.terminal.types = types.iter().map(|t| t.to_string()).collect());
        world.run(|machine| key::command(machine, &what)).ended()
    };
    assert_eq!(run(Key::Check, &[KEY]), Exit::Done);
    assert_eq!(run(Key::New, &[PASTE]), Exit::Done);
    let new = world.with(|w| w.terminal.shown.last().unwrap().clone());
    assert_eq!(run(Key::Check, &["no", KEY, &new]), Exit::Done);
    assert_eq!(run(Key::Check, &[KEY, KEY, KEY]), Exit::NotDone);
    assert_eq!(run(Key::Show, &[]), Exit::Done);
    let machine = world.machine();
    let all = all(&machine, &key::read(&machine).unwrap()).unwrap();
    assert!(all.others.is_empty(), "{:?}", all.others);
}

/// What `deploy/install.sh` leaves out is left out here too.
#[test]
fn the_tables_left_out_are_those_of_the_installer() {
    let script = include_str!("../../../deploy/install.sh");
    let named: BTreeSet<&str> = script
        .split("--exclude-table-data=")
        .skip(1)
        .filter_map(|rest| {
            rest.split(|c: char| !c.is_ascii_lowercase() && c != '_')
                .next()
        })
        .filter(|name| !name.is_empty())
        .collect();
    assert!(named.len() >= 5, "{named:?}");
    for name in named {
        assert!(LEFT_OUT.contains(&name), "{name}");
    }
    let world = server();
    let steps = world
        .run(|machine| {
            work(machine);
            world.steps()
        })
        .ended();
    let dump = steps
        .iter()
        .find(|step| step.contains("dump moose"))
        .unwrap();
    assert!(LEFT_OUT.iter().all(|table| dump.contains(table)), "{dump}");
}
