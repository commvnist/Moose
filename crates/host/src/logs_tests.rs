//! What `logs` shows, and what it hides.

use super::*;
use crate::{
    machine::{Secret, made_up::MadeUp},
    running_tests::{says_to, with_answer},
};

fn shown(line: &str) -> String {
    let settings = Settings::from([("MOOSE_DOOR".into(), Secret::new("abcdef".into()))]);
    hidden(line, &settings)
}

#[test]
fn who_somebody_is_and_where_is_hidden_and_the_rest_stays() {
    for (line, said) in [
        (
            "2027-01-01T14:03:12.123456Z  WARN moose_server::push: a push service didn't answer space=12 error=timed out",
            "2027-01-01T14:03:12.123456Z  WARN moose_server::push: a push service didn't answer space=12 error=timed out",
        ),
        (
            "refused from 203.0.113.9:443, and [2001:db8::7]:5000.",
            "refused from (hidden), and [(hidden)]:5000.",
        ),
        ("listening on 127.0.0.1:8080", "listening on 127.0.0.1:8080"),
        (
            "read tcp:10.1.2.3:55->8.8.8.8:53",
            "read tcp:(hidden):55->(hidden)",
        ),
        (
            "sent to ann@example.org, by https://chat.example.org/invite/x#y",
            "sent to (hidden), by https://chat.example.org/(hidden)",
        ),
        (
            "fills its log member=1a2b3c4d space=4",
            "fills its log member=(hidden) space=4",
        ),
        (
            r#"{"level":"error","participant":"Ann \"A\" B","remote_ip": "x","room":7}"#,
            r#"{"level":"error","participant":(hidden),"remote_ip": (hidden),"room":7}"#,
        ),
        (
            "token 00112233445566778899aabbccddeeff and mZ3kQ9xLr2TtBv8sWq1Yc",
            "token (hidden) and (hidden)",
        ),
        ("GET /abcdef/healthz", "GET /***/healthz"),
        (
            "ERROR:  duplicate key value violates unique constraint \"home_accounts_pkey\"",
            "ERROR:  duplicate key value violates unique constraint \"home_accounts_pkey\"",
        ),
        (
            "DETAIL:  Key (name)=(ann) already exists.",
            "DETAIL: (hidden)",
        ),
        ("name = \"Ann B\" é=漢", "name = (hidden) é=漢"),
    ] {
        assert_eq!(shown(line), said);
    }
}

fn run(world: &MadeUp, of: Option<&str>, follow: bool) -> (Exit, String) {
    let exit = world.run(|machine| command(machine, of, follow)).ended();
    let out = world.with(|w| String::from_utf8_lossy(&w.terminal.out).into_owned());
    (exit, out)
}

#[test]
fn logs_come_line_by_line_and_a_long_one_is_cut() {
    let long = format!(
        "\x1b[31mred\x1b[0m\nlong {} ann@example.org\nlast",
        "x ".repeat(5_000)
    );
    let world = with_answer("logs", Ok(&long));
    let (exit, out) = run(&world, None, false);
    assert_eq!(exit, Exit::Done);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!((lines.len(), lines[0], lines[2]), (3, "red", "last"));
    assert!(lines[1].len() < LONGEST + 20 && lines[1].ends_with("(and more)"));
    assert_eq!(run(&world, Some("https"), true).0, Exit::Done);
    assert_eq!(run(&world, Some("messages"), false).0, Exit::WrongUse);
    assert!(says_to(&world, "server, calls, database, https"));
    assert_eq!(run(&world, Some("front"), false).0, Exit::NotDone);
}
