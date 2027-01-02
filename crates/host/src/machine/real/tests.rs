//! The real machine as far as it goes without root and without Docker: files,
//! locks and programs in a folder of their own, and what is made of the words
//! of Docker, curl and the like.

use super::{
    ahead_of,
    databases::{copy_sql, plain, rename_sql},
    docker::{compose_args, errand_args, hide, part_of, plan_of, up_args},
    files::{HANDED, RealFiles},
    net::{answer_of, ssh_words, url_line},
    program::{Program, well},
    programs::is_public,
    units::state_of,
    *,
};
use crate::{
    fault::Kind,
    machine::{Access, Errand, Files, Form, Health, Other, Project, Up},
    pipe::{Bucket, Nowhere, Tally},
    state::{SetNumber, State, Store, locks, read},
};
use std::{
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::AtomicU32,
    time::Instant,
};

/// A folder that goes with the test.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "moose-host-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        );
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir(&path).unwrap();
        Folder(path)
    }
    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o7777
}

#[test]
fn a_file_has_its_access_from_the_start_and_is_put_whole() {
    let folder = Folder::new();
    let machine = machine_at(
        Places {
            home: folder.0.clone(),
        },
        Stop::default(),
    );
    let secret = folder.at("secret");
    let out = machine.files.create(&secret, Access::SECRET).unwrap();
    assert_eq!(mode(&secret), 0o600);
    drop(out);
    machine.put(&secret, b"one", Access::SECRET).unwrap();
    machine.put(&secret, b"two", Access::SECRET).unwrap();
    assert_eq!(machine.files.read(&secret, 3).unwrap(), b"two");
    assert!(machine.files.read(&secret, 2).unwrap_err().is(Kind::TooBig));
    assert_eq!(
        (mode(&secret), machine.files.list(&folder.0).unwrap()),
        (0o600, vec!["secret".to_string()])
    );
    machine.put(&folder.at("open"), b"x", Access::OPEN).unwrap();
    assert_eq!(mode(&folder.at("open")), 0o644);
    machine
        .ensure_folder(&folder.at("sets"), Access::SECRET)
        .unwrap();
    machine
        .ensure_folder(&folder.at("sets"), Access::SECRET)
        .unwrap();
    assert_eq!(mode(&folder.at("sets")), 0o700);
    machine
        .ensure_folder(&folder.at("told"), Access::OPEN)
        .unwrap();
    assert_eq!(mode(&folder.at("told")), 0o755);
    assert!(
        machine
            .ensure_folder(&folder.at("open"), Access::OPEN)
            .unwrap_err()
            .is(Kind::There)
    );
    for _ in 0..2 {
        machine
            .put_link(Path::new("sets/1"), &folder.at("current"))
            .unwrap();
    }
    assert_eq!(
        machine.files.read_link(&folder.at("current")).unwrap(),
        Path::new("sets/1")
    );
    let room = machine.files.room(&folder.0).unwrap();
    assert!(room.whole >= room.free && room.whole > 0);
    machine.files.flush_disk(&folder.0).unwrap();
}

#[test]
fn files_follow_no_link_wait_for_no_pipe_and_grow_by_no_overwrite() {
    let folder = Folder::new();
    let (file, link) = (folder.at("file"), folder.at("link"));
    RealFiles.append(&file, b"abc", Access::SECRET).unwrap();
    RealFiles.append(&file, b"def", Access::SECRET).unwrap();
    RealFiles.link(&file, &link).unwrap();
    assert!(RealFiles.read(&link, 10).is_err());
    assert!(RealFiles.append(&link, b"x", Access::SECRET).is_err());
    assert!(RealFiles.lock(&link).is_err());
    assert_eq!(RealFiles.look(&link).unwrap().unwrap().form, Form::Link);
    let pipe = folder.at("pipe");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    assert!(RealFiles.read(&pipe, 10).is_err());
    RealFiles.overwrite(&file, 2, b"XYZ").unwrap();
    assert!(
        RealFiles
            .overwrite(&file, 4, b"XYZ")
            .unwrap_err()
            .is(Kind::TooBig)
    );
    RealFiles.flush(&file).unwrap();
    assert_eq!(RealFiles.read(&file, 10).unwrap(), b"abXYZf");
    let mut more = RealFiles.go_on(&file).unwrap();
    more.write_all(b"!").unwrap();
    more.finish().unwrap();
    let bucket = Bucket::new(100);
    assert_eq!(RealFiles.pour(&file, &mut bucket.clone()).unwrap(), 7);
    assert_eq!(&bucket.take()[..], b"abXYZf!");
    RealFiles.same_file(&file, &folder.at("again")).unwrap();
    assert_eq!(RealFiles.look(&file).unwrap().unwrap().names, 2);
    // A whole folder goes, and what a link in it shows stays.
    RealFiles
        .make_folder(&folder.at("all"), Access::SECRET)
        .unwrap();
    RealFiles.link(&folder.0, &folder.at("all/out")).unwrap();
    RealFiles.remove_all(&folder.at("all")).unwrap();
    RealFiles.remove_all(&folder.at("all")).unwrap();
    RealFiles.remove(&link).unwrap();
    RealFiles.remove(&link).unwrap();
    assert!(RealFiles.look(&file).unwrap().is_some());
    assert!(RealFiles.read(&link, 1).unwrap_err().is(Kind::Gone));
}

#[test]
fn the_state_is_kept_in_real_files() {
    let folder = Folder::new();
    std::fs::create_dir(folder.at("host")).unwrap();
    let machine = machine_at(
        Places {
            home: folder.0.clone(),
        },
        Stop::default(),
    );
    assert!(read(&machine).unwrap_err().is(Kind::Gone));
    let lock = locks::take_now(&machine, "a test").unwrap();
    assert!(locks::take_now(&machine, "another").is_err_and(|fault| fault.what.contains("a test")));
    let mut store = Store::make(&machine, &lock, State::default()).unwrap();
    for n in 1..=3 {
        store.write(|s| s.current = Some(SetNumber(n))).unwrap();
        assert_eq!(read(&machine).unwrap(), *store.state());
    }
    for path in machine.places.states() {
        assert_eq!(
            (mode(&path), std::fs::metadata(&path).unwrap().len()),
            (0o600, 64 << 10)
        );
    }
}

/// What the tests below start as a program of its own: it holds a lock until
/// it is killed, or hands it to what it becomes. Started as a test it does
/// nothing.
#[test]
fn another_program() {
    let lock = Path::new("lock");
    if std::env::var_os(HANDED).is_some() {
        let held = RealFiles
            .handed_lock(lock)
            .unwrap()
            .expect("the lock that was handed over");
        assert!(
            RealFiles.handed_lock(lock).unwrap().is_none()
                && RealFiles.lock(lock).unwrap().is_none()
        );
        std::fs::write("took", "").unwrap();
        std::thread::sleep(Duration::from_secs(60));
        drop(held);
    } else if let Some(what) = std::env::var_os("MOOSE_HOST_TEST") {
        let held = RealFiles.lock(lock).unwrap().unwrap();
        std::fs::write("holds", "").unwrap();
        if what == "hand over" {
            let args = ["--exact", "machine::real::tests::another_program"].map(String::from);
            let machine = machine_at(Places::default(), Stop::default());
            panic!(
                "{}",
                machine
                    .programs
                    .become_program(&std::env::current_exe().unwrap(), &args, held)
            );
        }
        std::thread::sleep(Duration::from_secs(60));
    }
}

#[test]
fn a_lock_ends_with_its_program_and_goes_with_the_one_it_becomes() {
    for (what, sign) in [("hold", "holds"), ("hand over", "took")] {
        let folder = Folder::new();
        let mut other = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "machine::real::tests::another_program"])
            .env("MOOSE_HOST_TEST", what)
            .current_dir(&folder.0)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let began = Instant::now();
        while !folder.at(sign).exists() {
            assert!(
                began.elapsed() < Duration::from_secs(30) && other.try_wait().unwrap().is_none(),
                "{what}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            RealFiles.lock(&folder.at("lock")).unwrap().is_none(),
            "{what}"
        );
        other.kill().unwrap();
        other.wait().unwrap();
        assert!(
            RealFiles.lock(&folder.at("lock")).unwrap().is_some(),
            "{what}"
        );
    }
}

#[test]
fn a_program_gets_only_its_own_environment_and_gives_what_it_says() {
    let stop = Stop::default();
    let said = Program::new("env", [] as [&str; 0])
        .text(&stop, 10_000)
        .unwrap();
    assert!(
        said.contains("LC_ALL=C") && !said.contains("CARGO"),
        "{said}"
    );
    assert_eq!(
        Program::new("cat", [] as [&str; 0])
            .input(b"in and out")
            .text(&stop, 100)
            .unwrap(),
        "in and out"
    );
    assert!(
        Program::new("cat", [] as [&str; 0])
            .input(&[b'x'; 101])
            .text(&stop, 100)
            .unwrap_err()
            .is(Kind::TooBig)
    );
    let fault = Program::new("ls", ["/nothing/there"])
        .text(&stop, 100)
        .unwrap_err();
    assert!(
        fault.is(Kind::Failed) && fault.what.contains("/nothing/there"),
        "{fault}"
    );
    assert!(
        Program::new("no-such-program", [""])
            .text(&stop, 100)
            .unwrap_err()
            .is(Kind::Gone)
    );
    // Both of what it says, where both are wanted.
    let mut both = Bucket::new(1_000);
    let ending = Program::new("ls", ["/", "/nothing/there"])
        .all_to_stdout()
        .pour(&stop, &mut both)
        .unwrap();
    let said = String::from_utf8_lossy(&both.take()).into_owned();
    assert!(!ending.status.success() && ending.said.is_empty());
    assert!(
        said.contains("tmp") && said.contains("/nothing/there"),
        "{said}"
    );
    // It is no shell: this is one word.
    assert_eq!(
        Program::new("echo", ["$HOME; `id`"])
            .text(&stop, 100)
            .unwrap(),
        "$HOME; `id`\n"
    );
}

#[test]
fn a_program_ends_at_its_limit_and_when_asked_to_stop() {
    let stop = Stop::default();
    let began = Instant::now();
    let sleeps = || Program::new("sleep", ["60"]);
    assert!(
        sleeps()
            .limit(Duration::from_millis(50))
            .text(&stop, 100)
            .unwrap_err()
            .is(Kind::Slow)
    );
    let asks = stop.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        asks.ask();
    });
    assert!(sleeps().text(&stop, 100).unwrap_err().is(Kind::Stopped));
    thread.join().unwrap();
    assert!(sleeps().text(&stop, 100).unwrap_err().is(Kind::Stopped));
    let held = stop.hold();
    assert_eq!(
        Program::new("echo", ["on"]).text(&stop, 100).unwrap(),
        "on\n"
    );
    drop(held);
    assert!(began.elapsed() < Duration::from_secs(8));
}

#[test]
fn data_goes_through_programs_to_the_end_of_the_last() {
    let (folder, stop) = (Folder::new(), Stop::default());
    let data: Vec<u8> = (0..3_000_000_u32).map(|n| (n % 251) as u8).collect();
    let (before, after) = (Tally::default(), Tally::default());
    let file = RealFiles.create(&folder.at("out"), Access::SECRET).unwrap();
    let last = Program::new("cat", [] as [&str; 0])
        .taking(&stop, Some(after.before(file)), well)
        .unwrap();
    let mut first = before.before(
        Program::new("cat", [] as [&str; 0])
            .taking(&stop, Some(last), well)
            .unwrap(),
    );
    first.write_all(&data).unwrap();
    first.finish().unwrap();
    assert_eq!((before.sum(), before.sum().bytes), (after.sum(), 3_000_000));
    assert_eq!(std::fs::read(folder.at("out")).unwrap(), data);
    // One that ends before all came, one that ends ill, and one that is dropped.
    let mut early = Program::new("true", [] as [&str; 0])
        .taking(&stop, None, well)
        .unwrap();
    early.write_all(&data).unwrap();
    assert!(early.finish().is_err());
    assert!(
        Program::new("false", [] as [&str; 0])
            .taking(&stop, None, well)
            .unwrap()
            .finish()
            .is_err()
    );
    let full = Bucket::new(10);
    let mut out = Program::new("cat", [] as [&str; 0])
        .taking(&stop, Some(full.out()), well)
        .unwrap();
    let _ = out.write_all(&data);
    assert!(out.finish().unwrap_err().is(Kind::TooBig));
    drop(
        Program::new("cat", [] as [&str; 0])
            .taking(&stop, Some(Box::new(Nowhere)), well)
            .unwrap(),
    );
}

#[test]
fn a_tar_keeps_to_its_folder_and_the_clock_goes_on() {
    let folder = Folder::new();
    let machine = machine_at(Places::default(), Stop::default());
    for name in ["from", "from/one", "into"] {
        std::fs::create_dir(folder.at(name)).unwrap();
    }
    std::fs::write(folder.at("from/one/file"), "text").unwrap();
    let tar = Bucket::new(1 << 20);
    machine
        .programs
        .pack(&folder.at("from"), &["one"], &mut tar.clone())
        .unwrap();
    let tar = tar.take();
    let unpack = |data: &[u8]| {
        let mut out = machine.programs.unpack(&folder.at("into")).unwrap();
        out.write_all(data).unwrap();
        out.finish()
    };
    unpack(&tar).unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.at("into/one/file")).unwrap(),
        "text"
    );
    assert!(unpack(&tar[..700]).unwrap_err().is(Kind::Damaged));
    let (mut one, mut two) = ([0; 32], [0; 32]);
    machine.programs.random(&mut one).unwrap();
    machine.programs.random(&mut two).unwrap();
    assert_ne!(one, two);
    let (now, up) = (machine.clock.now(), machine.clock.uptime().unwrap());
    machine.clock.sleep(Duration::from_millis(5)).unwrap();
    assert!(now.since(Moment(1_790_000_000)) > 0 && machine.clock.now() >= now);
    assert!(machine.clock.uptime().unwrap().boot == up.boot && up.seconds > 0);
}

#[test]
fn docker_is_asked_by_a_list_of_words_and_understood() {
    let project = Project {
        folder: "/opt/moose".into(),
        env: "/opt/moose/current/.env".into(),
        files: vec![
            "/opt/moose/current/compose.yaml".into(),
            "/root/my own.yaml".into(),
        ],
    };
    assert_eq!(
        compose_args(&project),
        [
            "compose",
            "-p",
            "moose",
            "--project-directory",
            "/opt/moose",
            "--env-file",
            "/opt/moose/current/.env",
            "-f",
            "/opt/moose/current/compose.yaml",
            "-f",
            "/root/my own.yaml",
        ]
    );
    let up = Up {
        services: &["caddy"],
        wait: Some(Duration::from_secs(60)),
        alone: true,
        ..Up::default()
    };
    assert_eq!(
        up_args(&up),
        [
            "up",
            "--pull",
            "never",
            "-d",
            "--wait",
            "--wait-timeout",
            "60",
            "--no-deps",
            "caddy"
        ]
    );
    let errand = Errand {
        image: "moose:1",
        args: &["version"],
        ..Errand::default()
    };
    assert_eq!(
        errand_args(&errand),
        ["--pull", "never", "--network", "none", "moose:1", "version"]
    );
    let part = part_of(
        &serde_json::from_str(
            r#"{"Id":"abc","Image":"sha256:1","RestartCount":2,"State":{"Status":"running","ExitCode":0,
            "StartedAt":"2027-01-01T14:03:12.5Z","Health":{"Status":"unhealthy","FailingStreak":4}},
            "Config":{"Image":"moose:1","Labels":{"com.docker.compose.service":"moosed","com.docker.compose.config-hash":"ff"}}}"#,
        )
        .unwrap(),
    );
    assert_eq!(
        (
            part.service.as_str(),
            part.hash.as_str(),
            part.health,
            part.failing
        ),
        ("moosed", "ff", Some(Health::Ill), 4)
    );
    assert_eq!(
        (part.started, part.restarts, part.is_well()),
        (Some(Moment(1_798_812_192)), 2, false)
    );
    let between = part_of(&serde_json::json!({"State": {"Status": "restarting", "Running": true}}));
    assert_eq!((between.running, between.is_kept_up()), (false, true));
    let plan = plan_of(
        r#"{"services":{"caddy":{"image":"caddy:2"},"moosed":{"image":"moose:1"}}}"#,
        "moosed ff\ncaddy ee\n",
    )
    .unwrap();
    assert_eq!(
        (plan[0].hash.as_str(), plan[1].image.as_str()),
        ("ee", "moose:1")
    );
    let said = hide(
        "line 2: unexpected \"=\" in \"PASS=se=cret99\"",
        "MOOSE_DOMAIN=x\nPASS=se=cret99\n",
    );
    assert!(!said.contains("cret99"), "{said}");
    assert!(!hide("bad value cret'99 x", "PASS=\"cret'99 x\"\n").contains("99"));
}

#[test]
fn a_time_zone_is_read_in_seconds() {
    for (said, seconds) in [("+0000\n", 0), ("+0530", 19_800), ("-0330", -12_600)] {
        assert_eq!(ahead_of(said), Some(seconds), "{said}");
    }
    for wrong in ["", "UTC", "+5", "+05:30", "é530"] {
        assert_eq!(ahead_of(wrong), None, "{wrong}");
    }
}

#[test]
fn names_that_mean_more_go_nowhere() {
    assert!(plain("moose_before").is_ok());
    for name in ["", "a b", "a;b", "A", "a'b", "-d", "a\"b"] {
        assert!(plain(name).is_err(), "{name}");
    }
    let sql = rename_sql(&[("moose", "moose_before"), ("moose_restore", "moose")]).unwrap();
    assert!(sql.ends_with("BEGIN;\nALTER DATABASE moose RENAME TO moose_before;\nALTER DATABASE moose_restore RENAME TO moose;\nCOMMIT;\n"));
    let sql = copy_sql("moose", "moose_copy").unwrap();
    assert!(sql.ends_with(";\nCREATE DATABASE moose_copy TEMPLATE moose STRATEGY FILE_COPY;\n"));
    assert!(copy_sql("moose", "a;b").is_err());
    assert!(is_public("age1pq1abc") && !is_public("-i/etc/shadow") && !is_public("age1 x"));
    assert_eq!(
        url_line("https://x/\"a\\").unwrap(),
        b"url = \"https://x/\\\"a\\\\\"\n"
    );
    assert!(
        url_line("https://x\noutput = /etc/passwd").is_err()
            && url_line("file:///etc/shadow").is_err()
    );
    let other = Other {
        who: "me@nas".into(),
        port: 22,
        key: "/opt/moose/copies/key".into(),
        known: "/opt/moose/copies/known".into(),
    };
    assert!(
        ssh_words(&other)
            .unwrap()
            .contains("-i /opt/moose/copies/key -p 22 ")
    );
    assert!(
        ssh_words(&Other {
            key: "/a b/key".into(),
            ..other
        })
        .is_err()
    );
}

#[test]
fn heads_and_states_are_read() {
    let answer = answer_of(
        b"HTTP/1.1 100 Continue\r\n\r\nHTTP/2 503 \r\nDate: now\r\nX: a:b\r\n\r\nbody\r\n\r\n",
    )
    .unwrap();
    assert_eq!(
        (answer.code, answer.header("date"), answer.header("x")),
        (503, Some("now"), Some("a:b"))
    );
    assert_eq!(answer.body, b"body\r\n\r\n");
    for wrong in [
        b"".as_slice(),
        b"SSH-2.0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\n",
        b"HTTP/1.1 x\r\n\r\n",
    ] {
        assert!(answer_of(wrong).is_err());
    }
    let state = state_of("UnitFileState=enabled\nActiveState=activating\n");
    assert!(state.enabled && state.active && !state.failed);
}

/// A backup with the real age and real files; only Docker and the database are
/// made up. age is taken from `MOOSE_TEST_AGE`, or from `target/age`.
#[test]
fn a_backup_opens_with_the_real_age() {
    use crate::{backup, key, machine::made_up::encrypted, state::locks};
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/age");
    let age = std::env::var_os("MOOSE_TEST_AGE").map_or(workspace, PathBuf::from);
    if !age.join("age-keygen").exists() {
        println!("NOT TESTED: there is no age in {}", age.display());
        return;
    }
    let folder = Folder::new();
    for name in ["bin", "host", "sets", "sets/1", "volumes/moose_media/_data"] {
        std::fs::create_dir_all(folder.at(name)).unwrap();
    }
    for name in ["age", "age-keygen"] {
        std::os::unix::fs::symlink(age.join(name), folder.at("bin").join(name)).unwrap();
    }
    for (name, text) in [
        ("sets/1/.env", "POSTGRES_PASSWORD=very-secret-password\n"),
        ("sets/1/image", "moose:1\n"),
        ("sets/1/version", "0.19.0\n"),
        ("volumes/moose_media/_data/aa11", "sealed"),
    ] {
        std::fs::write(folder.at(name), text).unwrap();
    }
    let world = backup::tests::server();
    world.with(|w| w.docker.folder = folder.0.clone());
    let made_up = world.machine();
    let places = Places {
        home: folder.0.clone(),
    };
    let mut machine = machine_at(places, Stop::default());
    (machine.docker, machine.databases) = (made_up.docker, made_up.databases);

    let new = machine.programs.new_key().unwrap();
    let opener = key::Opener::of(&machine, &new.secret).unwrap();
    assert_eq!(opener.public, new.public);
    let small = key::Opener::of(&machine, &new.secret.to_lowercase()).unwrap();
    assert!(small.seal.is_over(b"x", &opener.seal.over(b"x")));
    let lock = locks::take_now(&machine, "a test").unwrap();
    let state = State {
        current: Some(SetNumber(1)),
        ..State::default()
    };
    let mut store = Store::make(&machine, &lock, state).unwrap();
    key::set(&machine, &opener).unwrap();
    let made = backup::take(&machine, &mut store, backup::Depth::Through).unwrap();
    backup::opens(&machine, &made, &opener).unwrap();
    let (settings, _) = backup::settings(&machine, &made, &opener).unwrap();
    assert!(settings.contains("very-secret-password"));
    let bucket = Bucket::new(1_000);
    backup::database(&machine, &made, &opener, bucket.out()).unwrap();
    assert!(bucket.take().starts_with(b"PGDMP"));
    for name in ["database.age", "settings.age"] {
        let data = std::fs::read(made.folder.join(name)).unwrap();
        assert!(data.starts_with(b"age-encryption.org/v1") && mode(&made.folder) == 0o700);
        for hidden in ["very-secret-password", "ann wrote"] {
            assert!(!data.windows(hidden.len()).any(|w| w == hidden.as_bytes()));
        }
    }
    let pooled = std::fs::metadata(made.pool().join("aa11")).unwrap();
    assert_eq!(std::os::unix::fs::MetadataExt::nlink(&pooled), 2);

    let other = machine.programs.new_key().unwrap();
    let other = key::Opener::of(&machine, &other.secret).unwrap();
    let fault = backup::database(&machine, &made, &other, Box::new(Nowhere)).unwrap_err();
    assert!(fault.is(Kind::Refused), "{fault}");
    let path = made.folder.join("database.age");
    let good = std::fs::read(&path).unwrap();
    for data in [
        good[..good.len() - 1].to_vec(),
        encrypted(&["x"], b"y"),
        vec![],
    ] {
        std::fs::write(&path, data).unwrap();
        let fault = backup::database(&machine, &made, &opener, Box::new(Nowhere)).unwrap_err();
        assert!(fault.is(Kind::Damaged), "{fault}");
    }
    for wrong in ["AGE-SECRET-KEY-PQ-1QQQ", "AGE-SECRET-KEY-1QQQ"] {
        let fault = key::Opener::of(&machine, wrong).err().unwrap();
        assert!(
            fault.is(Kind::Refused) && !fault.what.contains("QQQ"),
            "{fault}"
        );
    }
}

/// Out of an archive come the files asked for and nothing else, and none
/// reaches out of the folder, whatever the archive holds.
#[test]
fn only_what_is_asked_for_comes_out_of_an_archive() {
    let folder = Folder::new();
    let machine = machine_at(Places::default(), Stop::default());
    let outside = folder.at("outside");
    std::fs::write(&outside, "before").unwrap();
    let take = |number: usize, archive: &Path| {
        let into = folder.at(&format!("into{number}"));
        std::fs::create_dir(&into).unwrap();
        let data = std::fs::read(archive).unwrap();
        let mut out = machine
            .programs
            .take_out(&into, &["age", "age-keygen"])
            .unwrap();
        out.write_all(&data).unwrap();
        (into, out.finish())
    };
    // From a folder of its own, by tar with names as they are.
    let archive = |number: usize, names: &[&str], extra: &[&str]| {
        let path = folder.at(&format!("{number}.tar.gz"));
        let status = Command::new("tar")
            .args(["--create", "--gzip", "--absolute-names", "--file"])
            .arg(&path)
            .arg("--directory")
            .arg(folder.at("from"))
            .args(extra)
            .args(names)
            .status()
            .unwrap();
        assert!(status.success());
        path
    };
    let from = folder.at("from");
    std::fs::create_dir(&from).unwrap();
    for (name, text) in [
        ("age", "#!/bin/sh\nexit 0\n"),
        ("age-keygen", "two"),
        ("x", "x"),
    ] {
        std::fs::write(from.join(name), text).unwrap();
    }
    std::fs::set_permissions(from.join("age"), PermissionsExt::from_mode(0o4755)).unwrap();

    let whole = archive(1, &["age", "age-keygen", "x", "../outside"], &[]);
    std::fs::write(&outside, "after").unwrap();
    let (into, took) = take(1, &whole);
    took.unwrap();
    assert_eq!(machine.files.list(&into).unwrap(), ["age", "age-keygen"]);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "after");
    assert_eq!(mode(&into.join("age")) & 0o7000, 0);
    machine.programs.starts(&into.join("age")).unwrap();
    assert!(machine.programs.starts(&into.join("age-keygen")).is_err());

    // One of them is missing, or the archive is cut short or none.
    let (_, took) = take(2, &archive(2, &["age", "x"], &[]));
    assert!(took.unwrap_err().is(Kind::Damaged));
    let cut = folder.at("cut");
    let data = std::fs::read(&whole).unwrap();
    std::fs::write(&cut, &data[..data.len() / 2]).unwrap();
    assert!(take(3, &cut).1.unwrap_err().is(Kind::Damaged));
    std::fs::write(&cut, "no archive").unwrap();
    assert!(take(4, &cut).1.unwrap_err().is(Kind::Damaged));

    // The name asked for is a link to the outside: it isn't followed.
    std::fs::remove_file(from.join("age")).unwrap();
    std::os::unix::fs::symlink(&outside, from.join("age")).unwrap();
    let (into, _) = take(5, &archive(5, &["age", "age-keygen"], &[]));
    assert!(machine.files.read(&into.join("age"), 1_000).is_err());
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "after");
    // A link first, and then a file through it.
    let through = archive(
        6,
        &["age", "x"],
        &["--transform=s,^x$,age/evil,", "--no-recursion"],
    );
    let _ = take(6, &through);
    assert!(!folder.at("evil").exists());
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "after");
}
