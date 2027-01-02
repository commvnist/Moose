//! `logs`: what the parts of the server wrote, without what identifies people.
//!
//! The parts write little of that themselves, but what they pass on from a
//! library or a database may hold some. What an owner sees here ends up in
//! public places where they ask for help, so it goes through [`hidden`] line by
//! line, whoever wrote it.

use crate::{
    backup,
    fault::{Done, Fault, Kind},
    machine::{Machine, Part},
    output::{Exit, Talk, Trouble, clean},
    pipe::Out,
    run,
    settings::{self, Settings},
    state,
    time::Moment,
};
use core::net::{IpAddr, SocketAddr};
use std::{
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

/// So many seconds back it goes.
const SINCE: i64 = 48 * 3_600;
/// Of a line. What is longer is cut.
const LONGEST: usize = 8_000;
/// What stands in the place of what is hidden.
const HIDDEN: &str = "(hidden)";
/// What they are called by, and the part each is.
const NAMES: [(&str, &str); 9] = [
    ("server", run::SERVER),
    ("calls", run::CALLS),
    ("database", run::DATABASE),
    ("https", run::WEB),
    (run::SERVER, run::SERVER),
    (run::CALLS, run::CALLS),
    (run::DATABASE, run::DATABASE),
    (run::WEB, run::WEB),
    (run::FRONT, run::FRONT),
];

pub fn command(machine: &Machine, of: Option<&str>, follow: bool) -> Exit {
    let talk = Talk::new(machine);
    let of = of.unwrap_or("server");
    let Some((_, service)) = NAMES.iter().find(|(name, _)| *name == of) else {
        talk.wrong("logs takes one of these: server, calls, database, https");
        return Exit::WrongUse;
    };
    match show(machine, service, follow) {
        // Ctrl-C is how somebody ends what goes on.
        Err(fault) if follow && fault.is(Kind::Stopped) => Exit::Done,
        Err(fault) => talk.trouble(&Trouble::from(fault)),
        Ok(()) => Exit::Done,
    }
}

fn show(machine: &Machine, service: &str, follow: bool) -> Done {
    let settings = backup::settings_now(machine, &state::read(machine)?)?;
    let parts = machine.docker.parts()?;
    let part = run::part(&parts, service).ok_or_else(|| {
        Fault::new(
            Kind::Gone,
            format!(
                "{service} isn't there, so it wrote nothing. To start the server: sudo moose start"
            ),
        )
    })?;
    let mut lines = Hiding::new(&settings, machine.terminal.output());
    let since = Moment(machine.clock.now().0 - SINCE);
    machine
        .docker
        .logs(&part.id, Some(since), None, follow, &mut lines)?;
    lines.finish()
}

/// How many errors a part wrote in the last day.
pub fn errors(machine: &Machine, part: &Part, settings: &Settings) -> Done<usize> {
    let errors = Errors::default();
    let mut lines = Hiding::new(settings, Box::new(errors.clone()));
    let since = Moment(machine.clock.now().0 - SINCE / 2);
    machine
        .docker
        .logs(&part.id, Some(since), None, false, &mut lines)?;
    lines.finish()?;
    Ok(errors.0.load(Ordering::SeqCst))
}

/// Counts the lines that are errors. It gets one at a time, as [`Hiding`] writes.
#[derive(Clone, Default)]
struct Errors(Arc<AtomicUsize>);

impl Write for Errors {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        if line.windows(7).any(|word| word == b" ERROR ") {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        Ok(line.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Out for Errors {
    fn finish(self: Box<Self>) -> Done {
        Ok(())
    }
}

/// Passes each line on once it is whole, without what is hidden.
struct Hiding<'a> {
    settings: &'a Settings,
    to: Box<dyn Out>,
    line: Vec<u8>,
    /// More came of this line than is shown.
    cut: bool,
}

impl<'a> Hiding<'a> {
    fn new(settings: &'a Settings, to: Box<dyn Out>) -> Hiding<'a> {
        Hiding {
            settings,
            to,
            line: Vec::new(),
            cut: false,
        }
    }
    fn end_line(&mut self) -> io::Result<()> {
        let text = clean(&String::from_utf8_lossy(&self.line));
        let text = if self.cut {
            // What was cut through may be half of something to hide.
            let end = text.rfind(char::is_whitespace).unwrap_or(0);
            format!("{} (and more)", hidden(&text[..end], self.settings))
        } else {
            hidden(&text, self.settings)
        };
        self.line.clear();
        self.cut = false;
        self.to.write_all(format!("{text}\n").as_bytes())
    }
    fn finish(mut self) -> Done {
        if !self.line.is_empty() {
            self.end_line()?;
        }
        self.to.finish()
    }
}

impl Write for Hiding<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        for piece in data.split_inclusive(|byte| *byte == b'\n') {
            let (text, ends) = match piece.strip_suffix(b"\n") {
                Some(text) => (text, true),
                None => (piece, false),
            };
            let room = LONGEST - self.line.len();
            self.cut |= text.len() > room;
            self.line.extend_from_slice(&text[..text.len().min(room)]);
            if ends {
                self.end_line()?;
            }
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

// ---- What is hidden ----

/// Fields whose value names a person, their device or where they are, or opens
/// something.
const FIELDS: [&str; 32] = [
    "account",
    "addr",
    "address",
    "authorization",
    "client_ip",
    "cookie",
    "device",
    "door",
    "email",
    "headers",
    "identity",
    "ip",
    "key",
    "link",
    "member",
    "name",
    "nickname",
    "participant",
    "participantid",
    "participantidentity",
    "password",
    "query",
    "remote_addr",
    "remote_ip",
    "remoteaddr",
    "secret",
    "token",
    "uri",
    "url",
    "user",
    "username",
    "who",
];

/// A line without the server's secrets, network addresses, people's names and
/// addresses, keys, and the values a database repeats in its errors.
pub fn hidden(line: &str, settings: &Settings) -> String {
    let line = settings::hide(line, settings);
    // The second line of an error of PostgreSQL has the row that was wrong.
    for mark in ["DETAIL:", "parameters:", "Parameters:"] {
        if let Some(at) = line.find(mark) {
            return format!("{} {HIDDEN}", words(&line[..at + mark.len()]));
        }
    }
    words(&line)
}

fn is_between(c: char) -> bool {
    c.is_whitespace() || "\"'`,;()[]{}<>=|\\".contains(c)
}

fn words(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    // The word before this place, as long as only a quote or a space before `=` followed.
    let mut field = "";
    while let Some(c) = rest.chars().next() {
        if c == '=' || (c == ':' && out.ends_with('"')) {
            out.push(c);
            rest = &rest[1..];
            if FIELDS.contains(&field.to_ascii_lowercase().as_str()) {
                let value = rest.trim_start_matches(' ');
                out.push_str(&rest[..rest.len() - value.len()]);
                let end = end_of_value(value);
                if end > 0 {
                    out.push_str(HIDDEN);
                }
                rest = &value[end..];
            }
            field = "";
        } else if is_between(c) {
            let goes_on = c == '"' || rest.trim_start().starts_with('=');
            if !goes_on {
                field = "";
            }
            out.push(c);
            rest = &rest[c.len_utf8()..];
        } else {
            let end = rest.find(is_between).unwrap_or(rest.len());
            field = &rest[..end];
            out.push_str(&word(field));
            rest = &rest[end..];
        }
    }
    out
}

/// Where the value at the start of this ends: in quotes, in brackets to the last
/// of them, or up to the next space or comma.
fn end_of_value(text: &str) -> usize {
    match text.chars().next() {
        Some('"') => {
            let mut escaped = false;
            for (at, c) in text.char_indices().skip(1) {
                match c {
                    _ if escaped => escaped = false,
                    '\\' => escaped = true,
                    '"' => return at + 1,
                    _ => {}
                }
            }
            text.len()
        }
        Some('{' | '[' | '(') => text.rfind(['}', ']', ')']).map_or(text.len(), |at| at + 1),
        _ => text
            .find(|c: char| c.is_whitespace() || ",;)}]".contains(c))
            .unwrap_or(text.len()),
    }
}

fn word(text: &str) -> String {
    let bare = text.trim_end_matches(['.', ':', '-', '?', '!']);
    let end = &text[bare.len()..];
    if let Some((before, rest)) = bare.split_once("://") {
        let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        let path = if path.len() > 1 { "/(hidden)" } else { path };
        return format!("{before}://{}{path}{end}", word(host));
    }
    if is_address(bare) || is_person(bare) || is_key(bare) {
        return format!("{HIDDEN}{end}");
    }
    // A path, a time, or an address with something before it.
    for c in ['/', ':'] {
        if bare.contains(c) {
            let parts: Vec<String> = bare.split(c).map(word).collect();
            return format!("{}{end}", parts.join(&c.to_string()));
        }
    }
    text.to_string()
}

/// Of a network, but not of this machine to itself.
fn is_address(text: &str) -> bool {
    let bare = text
        .split_once('/')
        .filter(|(_, bits)| bits.parse::<u8>().is_ok())
        .map_or(text, |(address, _)| address);
    let address = bare
        .parse::<IpAddr>()
        .or_else(|_| text.parse::<SocketAddr>().map(|at| at.ip()));
    address.is_ok_and(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

/// ann@example.org, and not the sum of an image.
fn is_person(text: &str) -> bool {
    text.split_once('@').is_some_and(|(name, place)| {
        !name.is_empty() && !place.is_empty() && !place.starts_with("sha256:")
    })
}

/// Keys, hashes, tokens and doors.
fn is_key(text: &str) -> bool {
    let has = |is: fn(&u8) -> bool| text.as_bytes().iter().any(is);
    let hex = text.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    let mixed = text
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_+".contains(&b))
        && has(u8::is_ascii_lowercase)
        && has(u8::is_ascii_uppercase);
    has(u8::is_ascii_digit) && ((hex && text.len() >= 16) || (mixed && text.len() >= 20))
}

#[cfg(test)]
#[path = "logs_tests.rs"]
mod tests;
