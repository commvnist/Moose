//! That the made-up machine loses, keeps and refuses what a real one would.

use super::{docker::Dockers, *};
use crate::machine::{Health, Project, Up, beside};

fn path(text: &str) -> &Path {
    Path::new(text)
}

fn cut(names: Names, act: impl FnOnce(&Machine)) -> MadeUp {
    let world = MadeUp::new();
    world.with(|w| w.disk.set(path("/opt/moose/a"), b"old"));
    act(&world.machine());
    world.with(|w| w.cut_power(names));
    world
}

fn text(world: &MadeUp, at: &str) -> Option<String> {
    world.with(|w| w.disk.text(path(at)))
}

#[test]
fn lost_power_takes_what_was_not_flushed() {
    let a = path("/opt/moose/a");
    let new = beside(a);
    // Written and renamed, and nothing flushed: the old file, or half the new one.
    let careless = |machine: &Machine| {
        let mut out = machine.files.create(&new, Access::SECRET).unwrap();
        out.write_all(b"new!").unwrap();
        machine.files.rename(&new, a).unwrap();
    };
    assert_eq!(
        text(&cut(Names::Lost, careless), "/opt/moose/a").unwrap(),
        "old"
    );
    assert_eq!(
        text(&cut(Names::Kept, careless), "/opt/moose/a").unwrap(),
        "ne"
    );
    // The file flushed and its folder not: the old one, or the new one.
    let half = |machine: &Machine| {
        machine.write_new(&new, b"new!", Access::SECRET).unwrap();
        machine.files.rename(&new, a).unwrap();
    };
    assert_eq!(
        text(&cut(Names::Lost, half), "/opt/moose/a").unwrap(),
        "old"
    );
    assert_eq!(
        text(&cut(Names::Kept, half), "/opt/moose/a").unwrap(),
        "new!"
    );
    for names in [Names::Lost, Names::Kept] {
        let world = cut(names, |machine| {
            machine.put(a, b"new!", Access::SECRET).unwrap()
        });
        assert_eq!(text(&world, "/opt/moose/a").unwrap(), "new!");
        // Over the old bytes, in place: half of it got there.
        let world = cut(names, |machine| {
            machine.files.overwrite(a, 0, b"NEW").unwrap()
        });
        assert_eq!(text(&world, "/opt/moose/a").unwrap(), "Nld");
        // A deletion that wasn't flushed.
        let world = cut(names, |machine| machine.files.remove(a).unwrap());
        assert_eq!(text(&world, "/opt/moose/a").is_some(), names == Names::Lost);
    }
}

/// At each step and in each way a file is the old one or the new one, whole.
#[test]
fn what_is_put_is_whole_or_as_before() {
    let a = path("/opt/moose/a");
    let put = |machine: &Machine| machine.put(a, b"new", Access::SECRET);
    let steps = MadeUp::new().count(put).1;
    for way in Way::ALL {
        for step in 1..=steps {
            let world = MadeUp::new();
            world.with(|w| w.disk.set(a, b"old"));
            world.break_at(step, way);
            let done = matches!(world.run(put), End::Ended(Ok(())));
            let now = text(&world, "/opt/moose/a").unwrap();
            assert!(
                now == "new" || (!done && now == "old"),
                "{way:?} at {step}: {now}"
            );
            world.with(|w| w.disk.full = false);
            world.run(put).ended().unwrap();
            assert_eq!(text(&world, "/opt/moose/a").unwrap(), "new");
            assert!(!world.with(|w| w.disk.is_there(&beside(a))));
        }
    }
}

#[test]
fn a_full_disk_takes_no_more_but_what_is_there_can_change() {
    let world = MadeUp::new();
    let machine = world.machine();
    machine
        .put(path("/opt/moose/a"), b"old", Access::SECRET)
        .unwrap();
    world.with(|w| w.disk.full = true);
    assert!(
        machine
            .put(path("/opt/moose/b"), b"new", Access::SECRET)
            .unwrap_err()
            .is(Kind::Full)
    );
    assert!(
        machine
            .files
            .make_folder(path("/opt/moose/c"), Access::OPEN)
            .unwrap_err()
            .is(Kind::Full)
    );
    machine
        .files
        .overwrite(path("/opt/moose/a"), 0, b"new")
        .unwrap();
    machine
        .put_link(path("sets/1"), path("/opt/moose/current"))
        .unwrap();
    assert!(
        !machine
            .files
            .look(path("/opt/moose/b.new"))
            .is_ok_and(|look| look.is_some())
    );
    assert_eq!(text(&world, "/opt/moose/a").unwrap(), "new");
}

const COMPOSE: &str = "name: moose
services:
  postgres:
    image: postgres:18
  moosed:
    image: ${MOOSE_IMAGE:?no image}
    environment:
      MOOSE_BOTS: ${MOOSE_BOTS:-false}
networks:
  database:
";

/// A server whose set 1 runs.
fn server() -> (MadeUp, Project) {
    let world = MadeUp::new();
    let places = world.machine_places();
    world.with(|w| {
        w.disk.set(
            &places.set(crate::state::SetNumber(1)).join("compose.yaml"),
            COMPOSE.as_bytes(),
        );
        w.disk.set(&places.env(), b"MOOSE_IMAGE=moose:1\n");
        w.docker.add_image("id-pg", "postgres:18");
        w.docker.add_image("id-1", "moose:1");
        w.docker
            .databases
            .insert("moose".into(), b"messages".to_vec());
    });
    let machine = world.machine();
    machine
        .put_link(
            &places.link_to(crate::state::SetNumber(1)),
            &places.current(),
        )
        .unwrap();
    let project = Project {
        folder: places.home.clone(),
        env: places.env(),
        files: vec![places.current().join("compose.yaml")],
    };
    machine
        .docker
        .up(
            &project,
            &Up {
                wait: Some(Duration::from_secs(60)),
                ..Up::default()
            },
        )
        .unwrap();
    (world, project)
}

#[test]
fn docker_makes_anew_what_changed_and_nothing_else() {
    let (world, project) = server();
    let machine = world.machine();
    let ids = || {
        machine
            .docker
            .parts()
            .unwrap()
            .into_iter()
            .map(|part| (part.service, part.id))
            .collect::<BTreeMap<_, _>>()
    };
    let before = ids();
    world.with(|w| {
        assert!(
            w.docker.all_well()
                && w.docker.of_service("moosed").unwrap().from == path("/opt/moose/sets/1")
        )
    });
    machine.docker.up(&project, &Up::default()).unwrap();
    assert_eq!(ids(), before);
    world.with(|w| {
        w.disk.set(
            path("/opt/moose/.env"),
            b"MOOSE_IMAGE=moose:1\nMOOSE_BOTS=true\n",
        )
    });
    let plan = machine.docker.plan(&project).unwrap();
    let parts = machine.docker.parts().unwrap();
    let changed: Vec<_> = plan
        .iter()
        .filter(|p| !parts.iter().any(|part| part.hash == p.hash))
        .map(|p| &p.service)
        .collect();
    assert_eq!(changed, ["moosed"]);
    world.with(|w| w.docker.healthy = Arc::new(|c| !c.settings.contains_key("MOOSE_BOTS")));
    let fault = machine
        .docker
        .up(
            &project,
            &Up {
                wait: Some(Duration::from_secs(60)),
                ..Up::default()
            },
        )
        .unwrap_err();
    assert!(fault.is(Kind::Slow), "{fault}");
    assert_eq!(ids()["postgres"], before["postgres"]);
    assert_ne!(ids()["moosed"], before["moosed"]);
    assert_eq!(
        machine.parts_of("moosed").unwrap()[0].health,
        Some(Health::Ill)
    );
}

#[test]
fn an_image_that_was_not_flushed_is_broken_by_lost_power() {
    for flushed in [false, true] {
        let (world, project) = server();
        let machine = world.machine();
        world.with(|w| {
            w.disk.set(
                path("/opt/moose/image"),
                &Dockers::image_file("id-2", "moose:2"),
            );
            w.disk
                .set(path("/opt/moose/.env"), b"MOOSE_IMAGE=moose:2\n");
        });
        machine.docker.load(path("/opt/moose/image")).unwrap();
        if flushed {
            machine
                .files
                .flush_disk(&machine.docker.about().unwrap().folder)
                .unwrap();
        }
        world.with(|w| w.cut_power(Names::Lost));
        assert_eq!(machine.docker.up(&project, &Up::default()).is_ok(), flushed);
    }
}

/// A whole backup's way: database, sum, age, file, and back again.
#[test]
fn what_is_dumped_and_encrypted_opens_and_loads_again() {
    let (world, _) = server();
    let machine = world.machine();
    let (key, probe) = (
        machine.programs.new_key().unwrap(),
        machine.programs.new_key().unwrap(),
    );
    let (plain, packed) = (crate::pipe::Tally::default(), crate::pipe::Tally::default());
    let file = path("/opt/moose/backups/database.age");
    let out = packed.before(machine.files.create(file, Access::SECRET).unwrap());
    let mut out = machine
        .programs
        .encrypt(&[&key.public, &probe.public], out)
        .unwrap();
    machine
        .databases
        .dump("moose", &["free_tokens"], &mut plain.over(&mut out))
        .unwrap();
    out.finish().unwrap();
    assert_eq!(
        packed.sum(),
        crate::pipe::Sum::of(&machine.files.read(file, 10_000).unwrap())
    );
    let again = crate::pipe::Tally::default();
    let mut open = machine
        .programs
        .decrypt(
            &probe.secret,
            again.before(machine.databases.read_through().unwrap()),
        )
        .unwrap();
    machine.files.pour(file, &mut open).unwrap();
    open.finish().unwrap();
    assert_eq!(again.sum(), plain.sum());
    machine.databases.create("moose_restore").unwrap();
    let mut open = machine
        .programs
        .decrypt(
            &key.secret,
            machine.databases.load("moose_restore").unwrap(),
        )
        .unwrap();
    machine.files.pour(file, &mut open).unwrap();
    open.finish().unwrap();
    let server = machine.parts_of("moosed").unwrap();
    machine
        .docker
        .stop(&[&server[0].id], Duration::from_secs(1))
        .unwrap();
    machine
        .databases
        .rename(&[("moose", "moose_before"), ("moose_restore", "moose")])
        .unwrap();
    world.with(|w| assert_eq!(w.docker.databases["moose"], b"messages"));
    // Another key, and a file cut short.
    let other = machine.programs.new_key().unwrap();
    let mut open = machine
        .programs
        .decrypt(&other.secret, Box::new(crate::pipe::Nowhere))
        .unwrap();
    machine.files.pour(file, &mut open).unwrap();
    assert!(open.finish().unwrap_err().is(Kind::Refused));
    let mut open = machine
        .programs
        .decrypt(&key.secret, Box::new(crate::pipe::Nowhere))
        .unwrap();
    open.write_all(&machine.files.read(file, 10_000).unwrap()[..40])
        .unwrap();
    assert!(open.finish().unwrap_err().is(Kind::Damaged));
    world.with(|w| assert_eq!(w.leaks, Vec::<String>::new()));
}

#[test]
fn a_tar_comes_out_as_it_went_in() {
    let world = MadeUp::new();
    let machine = world.machine();
    world.with(|w| {
        w.disk.set(path("/opt/moose/backups/one/manifest"), b"m\n");
        w.disk.set(path("/opt/moose/backups/files/ab"), b"");
        w.disk.set_folder(path("/opt/moose/in"));
    });
    let tar = crate::pipe::Bucket::new(10_000);
    machine
        .programs
        .pack(
            path("/opt/moose/backups"),
            &["one", "files"],
            &mut tar.clone(),
        )
        .unwrap();
    let tar = tar.take();
    let mut into = machine.programs.unpack(path("/opt/moose/in")).unwrap();
    into.write_all(&tar).unwrap();
    into.finish().unwrap();
    assert_eq!(text(&world, "/opt/moose/in/one/manifest").unwrap(), "m\n");
    assert_eq!(text(&world, "/opt/moose/in/files/ab").unwrap(), "");
    let mut into = machine.programs.unpack(path("/opt/moose/in")).unwrap();
    into.write_all(&tar[..tar.len() - 3]).unwrap();
    assert!(into.finish().unwrap_err().is(Kind::Damaged));
}

#[test]
fn a_program_hands_its_lock_to_the_one_it_becomes() {
    let world = MadeUp::new();
    let lock = world.machine_places().lock();
    world.with(|w| {
        w.disk
            .set(path("/opt/moose/bin/new"), b"moose-host 0.20.0\n")
    });
    let end = world.run(|machine| {
        let held = machine.files.lock(&lock).unwrap().unwrap();
        machine
            .programs
            .become_program(path("/opt/moose/bin/new"), &["update".into()], held)
    });
    assert!(matches!(end, End::Became { ref args, .. } if args == &["update"]));
    world.run(|machine| {
        let held = machine.files.handed_lock(&lock).unwrap();
        assert!(held.is_some() && machine.files.lock(&lock).unwrap().is_none());
        drop(held);
        assert!(
            machine.files.lock(&lock).unwrap().is_some()
                && machine.files.handed_lock(&lock).unwrap().is_none()
        );
    });
}

#[test]
fn a_secret_where_others_read_is_a_leak() {
    let world = MadeUp::new();
    let machine = world.machine();
    let secret = machine.new_secret(16).unwrap();
    assert_eq!(secret.len(), 32);
    machine.terminal.show(&secret);
    assert!(world.with(|w| w.leaks.is_empty()));
    machine.terminal.say(&format!("It is {}", *secret), false);
    crate::log::note(&machine, &secret);
    world.with(|w| {
        assert_eq!(w.leaks.len(), 2);
        assert!(w.leaks.iter().all(|leak| !leak.contains(secret.as_str())));
    });
}
