//! What the app is told, of a server with everything wrong, of one that is well,
//! and of one whose disk is full.

use super::*;
use crate::{
    machine::{
        Certificate, Health,
        made_up::{MadeUp, World},
    },
    places::Places,
    release::history::{Fork, Hides, Named},
    running_tests::{in_state, server, set_by_hand},
    state::{Change, Seen as Waits, SetNumber, Step, Version},
    tick,
};

fn at(text: &str) -> Moment {
    Moment::from_iso(text).unwrap()
}

fn file() -> PathBuf {
    Places::default().told().join("state")
}

fn told(w: &World) -> String {
    let text = w.disk.text(&file()).unwrap_or_default();
    assert!(text.is_empty() || text.len() == LENGTH);
    text.trim_end().to_string()
}

fn ill(w: &mut World, service: &str) {
    let part = w
        .docker
        .containers
        .iter_mut()
        .find(|c| c.part.service == service);
    part.unwrap().part.health = Some(Health::Ill);
}

fn tell_now(world: &MadeUp) -> String {
    world.run(|machine| tell(machine, &Seen::default())).ended();
    world.with(|w| told(w))
}

fn has(text: &str, line: &str) -> bool {
    text.lines().any(|one| one == line)
}

#[test]
fn a_server_with_everything_wrong_is_told_as_the_example_has_it() {
    let world = server(|w| {
        (w.now, w.up) = (at("2027-01-02T12:00:00Z"), 400_000);
        ill(w, run::WEB);
        let to = "who keeper@nas.example\nport 22\nfolder moose\n";
        w.disk
            .set(&Places::default().copies().join("to"), to.as_bytes());
        // What the minutes before left.
        let mut before =
            "format: 2\nwritten: 2027-01-02T11:59:00Z\nill: 2027-01-02T09:00:00Z https\n\
             update-failed: 2027-01-01T03:35:00Z 1.1.0\nundone: 2026-12-31T08:00:00Z\n\
             looked: 2027-01-02T11:30:00Z\ncertificate-ends: 2027-01-20T04:00:00Z\n"
                .as_bytes()
                .to_vec();
        before.resize(LENGTH, b'\n');
        w.disk.set(&file(), &before);
    });
    set_by_hand(&world, "MOOSE_BACKUP_WEEKS", "8");
    set_by_hand(&world, "MOOSE_COPY_EVERY", "6");
    let uptime = world.machine().clock.uptime().unwrap();
    in_state(&world, |s| {
        let failure = |since: &str, word| {
            Some(Failure {
                since: at(since),
                why: "keeper@nas.example doesn't answer".into(),
                word,
            })
        };
        s.backup.last = Some("20270101T230000Z".into());
        s.backup.seconds = 1_500;
        s.backup.failed = failure("2027-01-02T00:00:00Z", Word::DiskFull);
        s.backup.copied = Some(at("2026-12-31T23:00:00Z"));
        s.backup.copy_failed = failure("2027-01-01T00:00:00Z", Word::Unreachable);
        s.nights.put_off = 2;
        s.nights.stuck = Some(at("2026-12-31T03:30:00Z"));
        s.nights.asked_nothing = Some(at("2026-12-30T03:30:00Z"));
        s.update_failed = Some(Version(1, 1, 0));
        s.look.newest = Some(Version(1, 2, 0));
        s.look.behind = Some(at("2026-12-20T03:30:00Z"));
        s.look.no_answer = Some(at("2026-12-29T03:30:00Z"));
        s.seen = vec![Waits {
            version: Version(1, 2, 0),
            sha256: "a".repeat(64),
            urgent: false,
            waited: 2 * 86_400,
            clock: at("2027-01-02T12:00:00Z"),
            uptime,
        }];
        s.history.hides = Some(Hides {
            version: Version(1, 3, 0),
            fork: Fork {
                number: 3,
                here: "a".repeat(64),
                there: "b".repeat(64),
            },
        });
        s.history.runs = Some(Named {
            version: Version(1, 0, 0),
            sha256: None,
        });
        s.history.missing = Some(at("2026-12-20T03:30:00Z"));
    });
    world.with(|w| {
        let room = w.disk.room();
        w.disk.size = (room.whole - room.free) * 1_000 / 935;
    });
    assert_eq!(tell_now(&world), EXAMPLE.trim_end());
}

#[test]
fn of_a_server_that_is_well_nothing_is_told_but_how_it_is_set() {
    let world = server(|_| ());
    let text = tell_now(&world);
    let names: Vec<&str> = text
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(name, _)| name)
        .collect();
    let fine = [
        "format",
        "written",
        "backup-every",
        "backup-weeks",
        "disk-used-percent",
        "looked",
        "runs",
        "update-at",
        "update-days",
        "updates",
        "wanted",
    ];
    assert_eq!(names, fine);
    // Each minute, and the disk is left alone while nothing changes.
    let pass = |seconds| world.with(|w| w.pass(Duration::from_secs(seconds)));
    pass(599);
    assert_eq!(tell_now(&world), text);
    pass(1);
    assert_ne!(tell_now(&world), text);
}

#[test]
fn a_full_disk_is_told_all_the_same() {
    let world = server(|_| ());
    tell_now(&world);
    world.with(|w| w.disk.full = true);
    world.with(|w| w.docker.away = true);
    let text = tell_now(&world);
    assert!(
        text.lines().any(|line| line.ends_with("Z docker")),
        "{text}"
    );
}

#[test]
fn a_certificate_that_is_late_is_told_until_it_was_renewed() {
    let world = server(|_| ());
    let now = world.with(|w| w.now);
    let shown = |days: u64| {
        let whole = Duration::from_secs(90 * 86_400);
        let until = now.plus(Duration::from_secs(days * 86_400));
        let from = Moment(until.0 - whole.as_secs() as i64);
        world.with(|w| w.there.certificate = Some(Certificate { from, until }));
        world.with(|w| w.pass(Duration::from_secs(60)));
        until
    };
    shown(60);
    assert!(!tell_now(&world).contains(CERTIFICATE));
    world.with(|w| w.pass(Duration::from_secs(3_600)));
    let until = shown(20);
    let line = format!("{CERTIFICATE}: {}", until.iso());
    assert!(has(&tell_now(&world), &line));
    // No answer isn't a new certificate.
    world.with(|w| w.there.certificate = None);
    assert!(has(&tell_now(&world), &line));
    shown(90);
    assert!(!tell_now(&world).contains(CERTIFICATE));
}

#[test]
fn a_failure_is_told_once_waiting_did_not_mend_it() {
    let world = server(|_| ());
    let since = world.with(|w| w.now);
    let fails = |word| {
        in_state(&world, |s| {
            s.backup.failed = Some(Failure {
                since,
                why: String::new(),
                word,
            })
        });
        tell_now(&world).contains("backup-failed")
    };
    assert!(!fails(Word::Database));
    assert!(fails(Word::DiskFull));
    // Whoever pressed the button hears of it at once.
    in_state(&world, |s| s.nights.button = Some(since));
    assert!(fails(Word::Database));
    in_state(&world, |s| s.nights.button = None);
    assert!(!fails(Word::Database));
    world.with(|w| w.pass(Duration::from_secs(7_200)));
    assert!(fails(Word::Database));
}

#[test]
fn a_change_is_told_while_nobody_works_on_it() {
    let world = server(|_| ());
    let began = world.with(|w| w.now);
    in_state(&world, |s| {
        s.change = Some(Change {
            what: What::Restore,
            from: None,
            to: SetNumber(1),
            step: Step::Started,
            began,
            databases: None,
            https: false,
            tries: None,
        })
    });
    let line = format!("change: {} restore", began.iso());
    assert!(has(&tell_now(&world), &line));
    let seen = || Seen {
        under_way: true,
        undone: false,
    };
    world.run(|machine| tell(machine, &seen())).ended();
    assert!(!world.with(|w| told(w)).contains("change"));
}

#[test]
fn the_app_gets_what_it_asked_for_by_a_byte_and_no_more() {
    let world = server(|_| ());
    let press = |name: &str, with: &[u8]| {
        world.with(|w| {
            w.started.clear();
            w.disk.set(&Places::default().asked().join(name), with);
        });
        world.run(tick::tick).ended();
        world.with(|w| {
            let left = w.disk.get(&Places::default().asked().join(name));
            (
                w.started.contains(&format!("moose-work@{name}.service")),
                left.unwrap(),
            )
        })
    };
    in_state(&world, |s| s.backup.tried = Some(Moment(1_798_812_192)));
    assert_eq!(press("backup", b"restore /etc"), (false, Vec::new()));
    assert_eq!(press("backup", b"\n"), (true, Vec::new()));
    // Once an hour, and until then it waits.
    assert_eq!(press("backup", b"1"), (false, b"1".to_vec()));
    assert_eq!(press("update", &[b'1'; 9_000]), (false, Vec::new()));
}
