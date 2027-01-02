//! What `doctor` finds, and that it gives nothing away.

use super::*;
use crate::{
    fault::Fault,
    machine::{
        Access, Health, UnitState,
        made_up::{MadeUp, Page},
    },
    places::Places,
    running_tests::{in_state, says_to, with_answer},
    state::{Failure, Version, Word},
};

const STATUS: &str = "version: 1.0.0\ndatabase: ok, 3 accounts, 4 messages, 9 MB\nconversations: ok\n\
                      calls: ok\ndisk: 1% used, 9 MB free\nservers: ok\nclock: ok\nindexes: ok\n";

fn well(status: Result<&str, Fault>) -> MadeUp {
    let world = with_answer("status", status);
    world.with(|w| {
        let runs = UnitState {
            enabled: true,
            active: true,
            failed: false,
        };
        w.units.insert(tick::TIMER.into(), runs);
        let page = Page {
            code: 200,
            headers: vec![("date".into(), "Fri, 01 Jan 2027 14:03:12 GMT".into())],
            ..Page::default()
        };
        w.pages.insert(release::RELEASES.into(), page);
        w.now = Moment(1_798_812_192);
    });
    world
}

fn run(world: &MadeUp) -> Exit {
    let exit = world.run(command).ended();
    world.with(|w| assert!(w.leaks.is_empty(), "{:?}", w.leaks));
    exit
}

fn all(world: &MadeUp) -> String {
    world.with(|w| w.terminal.said.join("\n"))
}

#[test]
fn a_server_that_is_well_has_nothing_to_mend_and_is_left_as_it_was() {
    let world = well(Ok(STATUS));
    in_state(&world, |s| {
        s.say = Some("Moose 1.0.0 was installed at night".into())
    });
    assert_eq!(run(&world), Exit::Done, "{}", all(&world));
    assert!(says_to(&world, "was installed at night") && says_to(&world, "Nothing needs mending"));
    assert!(says_to(&world, "3 accounts") && says_to(&world, "The clock is right"));
    world.with(|w| {
        w.terminal.said.clear();
        assert!(w.started.is_empty());
    });
    // Said once.
    assert_eq!(run(&world), Exit::Done);
    assert!(!says_to(&world, "was installed at night"));
}

#[test]
fn what_is_wrong_is_said_with_what_to_type_and_without_names() {
    let status = STATUS.replace("calls: ok", "calls: failed: 10.0.0.7:7880 refused");
    let world = well(Ok(&status));
    let since = world.with(|w| {
        w.units.clear();
        let env = Places::default().env();
        let text = w.disk.get(&env).unwrap();
        w.disk.remove(&env, false).unwrap();
        w.disk.set_with(&env, &text, Access::OPEN);
        let to = "who keeper@nas.example\nport 22\nfolder moose\n";
        w.disk
            .set(&Places::default().copies().join("to"), to.as_bytes());
        w.secrets.insert("keeper@nas".into());
        w.pass(Duration::from_secs(90_000));
        Moment(w.now.0 - 90_000)
    });
    in_state(&world, |s| {
        let failure = |why: &str| {
            Some(Failure {
                since,
                why: why.into(),
                word: Word::Other,
            })
        };
        s.backup.failed = failure("The disk is nearly full");
        s.backup.copy_failed = failure("keeper@nas.example doesn't answer");
        s.update_failed = Some(Version(1, 1, 0));
    });
    world.with(|w| w.leaks.clear());
    assert_eq!(run(&world), Exit::NotDone);
    let said = all(&world);
    for text in [
        "Calls don't work, and messages do: (hidden) refused",
        "sudo moose logs calls",
        "systemctl enable --now moose-tick.timer",
        "sudo chmod 600 /opt/moose/.env",
        "Backups have failed since 1 Jan 2027",
        "other machine since 1 Jan 2027",
        "Moose 1.1.0 didn't start here",
        "The clock is 90000 seconds ahead",
        "7 things need mending",
    ] {
        assert!(said.contains(text), "{text}: {said}");
    }
}

#[test]
fn it_says_what_it_can_while_docker_is_away_or_a_part_is_ill() {
    let world = well(Ok(STATUS));
    world.with(|w| w.docker.away = true);
    assert_eq!(run(&world), Exit::NotDone);
    assert!(says_to(&world, "systemctl restart docker") && says_to(&world, "Backups: none"));

    let world = well(Err(Fault::failed("moosed: no")));
    world.with(|w| {
        let parts = w.docker.containers.iter_mut();
        for c in parts.filter(|c| c.part.service == run::DATABASE) {
            c.part.health = Some(Health::Ill);
        }
    });
    assert_eq!(run(&world), Exit::NotDone);
    assert!(says_to(&world, "postgres isn't well") && says_to(&world, "can't say how it stands"));

    let nothing = MadeUp::new();
    assert_eq!(nothing.run(command).ended(), Exit::NotDone);
    assert!(says_to(&nothing, "No server is installed here"));
}
