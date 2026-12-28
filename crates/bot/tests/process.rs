//! What a supervisor sees of the program: whether its process ends.

use std::io::Read as _;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn run_in(dir: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_moose-bot"));
    command
        .args(["run", "--json", "--server", "chat.example"])
        .args(["--gateway", "ws://127.0.0.1:1/", "--state"])
        .arg(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// The code `child` ends with, its standard input held open.
fn ends(child: &mut Child) -> Option<i32> {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(20) {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.kill().unwrap();
    panic!("goes on");
}

#[test]
fn a_bot_that_cannot_start_ends_its_process_though_its_input_is_held_open() {
    let dir = std::env::temp_dir().join(format!("moose-bot-none-{}", std::process::id()));
    let mut child = run_in(&dir).spawn().unwrap();
    let held = child.stdin.take();
    assert_eq!(ends(&mut child), Some(1));
    let mut said = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut said)
        .unwrap();
    assert!(!said.trim().is_empty(), "says why");
    drop(held);
}

#[test]
fn a_bot_whose_output_nobody_reads_ends_its_process() {
    let dir = std::env::temp_dir().join(format!("moose-bot-unread-{}", std::process::id()));
    let made = Command::new(env!("CARGO_BIN_EXE_moose-bot"))
        .args(["init", "--name", "Weather", "--state"])
        .arg(&dir)
        .output()
        .unwrap();
    assert!(made.status.success());
    let mut child = run_in(&dir).spawn().unwrap();
    let held = child.stdin.take();
    // What it says of a server it can't reach is the first it prints.
    drop(child.stdout.take());
    let code = ends(&mut child);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(code, Some(1));
    drop(held);
}
