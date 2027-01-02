//! The owner's settings: what `.env` may hold, whether it can work, and how one
//! value is changed without touching the rest.
//!
//! The file is its owner's. What they change by hand counts from the next
//! `moose start`, as what `moose set` changes does at once: either way it is
//! checked, becomes a new set and has to get well ([`crate::switch`]). What
//! can't work is refused with what to put right, and the file stays as they left
//! it. No message repeats a value, as any may be secret.
//!
//! A set has a copy of its own, with some lines more that only the program
//! writes ([`for_set`]): the image, and the sums of the files that containers
//! are started with.

use crate::{
    fault::{Done, Fault},
    machine::{Machine, Secret, settings_in},
    release,
};
use std::collections::{BTreeMap, BTreeSet};

pub type Settings = BTreeMap<String, Secret>;

/// Of the file.
const MOST: u64 = 256 << 10;
/// Above the lines that the program adds in a set.
const MADE: &str = "# What follows is written by moose-host, in its own copies of this file alone.";

pub const DOMAIN: &str = "MOOSE_DOMAIN";
pub const TLS: &str = "MOOSE_TLS";
pub const PRIVATE: &str = "MOOSE_PRIVATE";
pub const DOOR: &str = "MOOSE_DOOR";
pub const DOOR_BEFORE: &str = "MOOSE_DOOR_BEFORE";
pub const CALLS_ON_443: &str = "MOOSE_CALLS_ON_443";
pub const IMAGE: &str = "MOOSE_IMAGE";
pub const UPDATE_TIME: &str = "MOOSE_UPDATE_TIME";
pub const NOTICE_URL: &str = "MOOSE_NOTICE_URL";
pub const PUBLIC_IP: &str = "MOOSE_PUBLIC_IP";
pub const MEMORY: &str = "MOOSE_MEMORY_MB";
pub const MEDIA_MAX: &str = "MOOSE_MEDIA_MAX_GB";
/// The volume that PostgreSQL keeps its databases in, where that isn't the first.
pub const DATABASE_VOLUME: &str = "MOOSE_DATABASE_VOLUME";
/// The one it has without.
pub const FIRST_VOLUME: &str = "moose_postgres";
pub const PASSWORD: &str = "POSTGRES_PASSWORD";
/// The key of the marks in the database, which goes wherever that goes.
pub const MARKS_KEY: &str = "MOOSE_MARKS_KEY";
pub const CALLS_SECRET: &str = "LIVEKIT_API_SECRET";
pub const COMPOSE_FILE: &str = "COMPOSE_FILE";
/// The sums of files a container reads as it starts. compose.yaml has each in a
/// label of its container, so that it is made anew when the file is another.
const CADDYFILE_SUM: &str = "MOOSE_CADDYFILE_SUM";
const LIVEKIT_SUM: &str = "MOOSE_LIVEKIT_SUM";

/// What a value has to be. An empty one counts as not set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    /// true or false
    Switch,
    /// yes or no, where compose.yaml takes any word for yes.
    YesNo,
    Number(u64, u64),
    /// Hours, or off.
    Hours,
    Time,
    Words(&'static [&'static str]),
    Address,
    Ip,
    Source,
}

/// One that its owner may change: its name, what it has to be, what it is when
/// not set, and what it does.
type Known = (&'static str, Form, &'static str, &'static str);

const ANY: u64 = 1_000_000;

#[rustfmt::skip]
const KNOWN: [Known; 19] = [
    ("MOOSE_OPEN_SIGNUP", Form::Switch, "false", "Whether anyone may make an account here without an invite"),
    ("MOOSE_BOTS", Form::Switch, "false", "Whether admins may add bots"),
    ("MOOSE_MAX_FILE_MB", Form::Number(1, ANY), "100", "The largest file a member may attach, in MB"),
    (MEDIA_MAX, Form::Number(1, ANY), "20", "All members' files together, in GB"),
    ("MOOSE_MAX_LIBRARY_FILE_MB", Form::Number(1, ANY), "2000", "The largest file in a library, in MB"),
    ("MOOSE_MAX_RELEASE_FILES", Form::Number(1, 1_000), "100", "How many files one release in a library may have, up to 1000"),
    ("MOOSE_NETWORK_BANS", Form::Switch, "false", "Whether a ban also holds the network last connected from; keeps members' addresses for 30 days"),
    (MEMORY, Form::Number(256, ANY), "1024", "The most memory each part of the server may take, in MB"),
    ("MOOSE_BACKUP_EVERY", Form::Hours, "1", "Every how many hours it is backed up, 1 to 24, or off"),
    ("MOOSE_BACKUP_WEEKS", Form::Number(1, 104), "4", "How many weeks back one backup of each week is kept, 1 to 104"),
    ("MOOSE_COPY_EVERY", Form::Number(1, 168), "1", "Every how many hours backups are copied to the other machine, where there is one"),
    (UPDATE_TIME, Form::Time, "03:30", "When new versions are installed at night, by this machine's clock"),
    ("MOOSE_UPDATE_DAYS", Form::Number(1, 30), "3", "How many days a new version waits before it is installed at night, 1 to 30"),
    (NOTICE_URL, Form::Address, "", "An https address of yours that is told when something is wrong with the server"),
    (PUBLIC_IP, Form::Ip, "", "The address apps send calls to: this machine's public one"),
    (CALLS_ON_443, Form::YesNo, "no", "Whether calls also work on networks that allow only web pages (yes or no)"),
    ("MOOSE_GROUP_MODE", Form::Words(&["shared", "per-channel"]), "shared", "How channels are encrypted: shared, or per-channel if sharing must be off"),
    (release::SETTING, Form::Source, "", "Where new versions come from, if not from Moose's own page"),
    (TLS, Form::Words(&["public", "internal"]), "public", "Who vouches for the server's certificate: public, or internal to try it out without an address of its own"),
];

/// Those that the program sets, or that are there from the install on.
const OTHERS: [&str; 6] = [
    DOMAIN,
    PRIVATE,
    DOOR,
    DOOR_BEFORE,
    DATABASE_VOLUME,
    MARKS_KEY,
];

/// Without these nothing starts.
const NEEDED: [&str; 5] = [DOMAIN, PASSWORD, CALLS_SECRET, DOOR, PUBLIC_IP];

pub fn get<'s>(settings: &'s Settings, name: &str) -> &'s str {
    settings.get(name).map_or("", |value| value.as_str())
}

pub fn is_private(settings: &Settings) -> bool {
    get(settings, PRIVATE) == "true"
}

/// Whether port 443 is shared with calls.
pub fn shares(settings: &Settings) -> bool {
    get(settings, CALLS_ON_443) == "true"
}

/// The volume with the databases.
pub fn volume(settings: &Settings) -> &str {
    match get(settings, DATABASE_VOLUME) {
        "" => FIRST_VOLUME,
        volume => volume,
    }
}

/// The link that lets people into a private server.
pub fn link(settings: &Settings) -> Secret {
    Secret::new(format!(
        "https://{}/{}/",
        get(settings, DOMAIN),
        get(settings, DOOR)
    ))
}

/// When new versions are installed, in seconds since midnight.
pub fn update_time(settings: &Settings) -> i64 {
    time(get(settings, UPDATE_TIME)).unwrap_or(3 * 3_600 + 30 * 60)
}

fn time(text: &str) -> Option<i64> {
    let (hour, minute) = text.split_once(':')?;
    let part = |text: &str, most: i64| {
        let plain = text.len() == 2 && text.bytes().all(|b| b.is_ascii_digit());
        text.parse().ok().filter(|n: &i64| plain && *n <= most)
    };
    Some(part(hour, 23)? * 3_600 + part(minute, 59)? * 60)
}

fn is_door(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What can't be in a value: Docker would read it as something else than what
/// is written.
fn is_odd(c: char) -> bool {
    !(c.is_ascii_alphanumeric() || "_.,:/#@+=%?&~-".contains(c))
}

// ---- The file ----

/// What its owner wrote, out of a set's copy or the file itself.
pub fn owners(text: &str) -> &str {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if line.trim_end() == MADE {
            return &text[..at];
        }
        at += line.len();
    }
    text
}

/// Whether the owner's part of two says the same.
pub fn is_same(one: &str, other: &str) -> bool {
    owners(one).trim_end() == owners(other).trim_end()
}

/// The owner's file as it lies there. None if it is gone.
pub fn read(machine: &Machine) -> Done<Option<Secret>> {
    let text = machine.read_text(&machine.places.env(), MOST)?;
    Ok(text.map(|text| Secret::new(owners(&text).to_string())))
}

/// The same text with other values, each in the line that had one, or that
/// shows it as a comment, or else at the end. None takes the setting out.
pub fn with(text: &str, changes: &[(&str, Option<&str>)]) -> Secret {
    let name_of = |line: &str| {
        line.split_once('=')
            .map(|(name, _)| name.trim().to_string())
    };
    let set: BTreeSet<String> = text.lines().filter_map(name_of).collect();
    let mut left: BTreeMap<&str, Option<&str>> = changes.iter().copied().collect();
    // Its whole room at once: a text that grows leaves copies of secrets behind.
    let more: usize = changes
        .iter()
        .map(|(name, value)| name.len() + value.map_or(0, str::len) + 2)
        .sum();
    let mut out = Secret::new(String::with_capacity(text.len() + more + 1));
    let mut add = |parts: &[&str]| parts.iter().for_each(|part| out.push_str(part));
    for line in owners(text).lines() {
        let name = name_of(line).unwrap_or_default();
        let shown = name.strip_prefix('#').unwrap_or(&name);
        let change = changes.iter().find(|(named, _)| *named == shown);
        // A comment gives its line to the value only where no line has one.
        let stays = |(named, value): &(&str, Option<&str>)| {
            name.starts_with('#') && (set.contains(*named) || value.is_none())
        };
        match change {
            Some(change) if !stays(change) => {
                if let Some(Some(value)) = left.remove(change.0) {
                    add(&[change.0, "=", value, "\n"]);
                }
            }
            _ => add(&[line, "\n"]),
        }
    }
    for (name, value) in left {
        if let Some(value) = value {
            add(&[name, "=", value, "\n"]);
        }
    }
    out
}

/// The same text with a key for the marks in the database, where it has none yet.
pub fn with_marks_key(machine: &Machine, text: &str) -> Done<Secret> {
    if !get(&settings_in(text), MARKS_KEY).is_empty() {
        return Ok(Secret::new(text.to_string()));
    }
    let key = machine.new_secret(32)?;
    Ok(with(text, &[(MARKS_KEY, Some(&key))]))
}

/// The copy a set has: what its owner wrote, and what the program adds. Of a
/// name that is there twice the last counts.
pub fn for_set(owner: &str, image: &str, caddyfile: &str, livekit: &str) -> Secret {
    let calls = match get(&settings_in(owner), CALLS_ON_443) {
        "yes" | "true" => "true",
        _ => "",
    };
    let end = if owner.ends_with('\n') { "" } else { "\n" };
    Secret::new(format!(
        "{owner}{end}{MADE}\n{IMAGE}={image}\n{CALLS_ON_443}={calls}\n{CADDYFILE_SUM}={caddyfile}\n{LIVEKIT_SUM}={livekit}\n"
    ))
}

/// The owner's own files for Compose, which go along with the server's:
/// `COMPOSE_FILE=compose.yaml:mine.yaml`.
pub fn own_files(settings: &Settings) -> Vec<String> {
    get(settings, COMPOSE_FILE)
        .split(':')
        .filter(|name| !["", "compose.yaml", "./compose.yaml"].contains(name))
        .map(str::to_string)
        .collect()
}

// ---- Whether it can work ----

/// Looks at what an owner wrote, against the settings that ran last. Gives back
/// what is no mistake for sure and worth a word. `files` are those Compose reads.
pub fn check(owner: &str, ran: Option<&Settings>, files: &[String]) -> Done<Vec<String>> {
    let refuse = |why: String| Err(Fault::failed(why));
    for (at, line) in owner.lines().enumerate() {
        let line = line.trim();
        let plain = |name: &str| {
            let mut bytes = name.bytes();
            bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        };
        let is_setting = line
            .split_once('=')
            .is_some_and(|(name, _)| plain(name.trim_end()));
        if !is_setting && !line.is_empty() && !line.starts_with('#') {
            return refuse(format!(
                "Line {} of .env is neither NAME=value nor a comment, which begins with #",
                at + 1
            ));
        }
    }
    let settings = settings_in(owner);
    for (name, value) in &settings {
        let ours = name.starts_with("MOOSE_") || NEEDED.contains(&name.as_str());
        if ours && value.contains(is_odd) {
            return refuse(format!(
                "The value of {name} has a space, a quote or another character that can't be in one. A comment needs a line of its own"
            ));
        }
    }
    if settings.contains_key(IMAGE) {
        return refuse(format!(
            "{IMAGE} isn't for .env: take the line out. To run a build of your own: sudo moose set {}=built:/the/folder/deploy",
            release::SETTING
        ));
    }
    for name in NEEDED {
        if get(&settings, name).is_empty() {
            return refuse(format!(
                "{name} is missing in .env, and nothing runs without it: put its line back"
            ));
        }
    }
    if let Some(ran) = ran {
        let changed = |name: &str| get(ran, name) != get(&settings, name);
        if changed(DOMAIN) {
            let domain = get(ran, DOMAIN);
            return refuse(format!(
                "This server is {domain}, and its name can't change: members' accounts and invite links carry it. Put {DOMAIN}={domain} back in .env"
            ));
        }
        if changed(PASSWORD) {
            return refuse(format!(
                "{PASSWORD} in .env isn't the one the database was made with, so nothing could open it. Put back what it was"
            ));
        }
        if !get(ran, MARKS_KEY).is_empty() && changed(MARKS_KEY) {
            return refuse(format!(
                "{MARKS_KEY} in .env isn't the one that belongs to the database, and the server doesn't start with another. Put back what it was"
            ));
        }
        if changed(DATABASE_VOLUME) {
            return refuse(format!(
                "{DATABASE_VOLUME} in .env says where the database lies, and a change by hand would start the server with an empty one. Put back what it was"
            ));
        }
        if changed(DOOR) || changed(DOOR_BEFORE) {
            return refuse(format!(
                "{DOOR} and {DOOR_BEFORE} hold this server's links, and a change by hand can shut everybody out. Put back what they were. For another link: sudo moose private new-link"
            ));
        }
    }
    for known in &KNOWN {
        check_value(known, get(&settings, known.0))?;
    }
    check_private(&settings)?;
    Ok(unknown(&settings, files))
}

/// One could open the server to anyone if it isn't what the Caddyfile takes it
/// for.
fn check_private(settings: &Settings) -> Done {
    for name in [DOOR, DOOR_BEFORE] {
        let door = get(settings, name);
        if !is_door(door) && !(name == DOOR_BEFORE && door.is_empty()) {
            return Err(Fault::failed(format!(
                "{name} in .env isn't 32 characters of 0-9 and a-f. It is in this server's links, so put back what it was"
            )));
        }
    }
    match get(settings, PRIVATE) {
        "" | "true" | "false" => Ok(()),
        _ => Err(Fault::failed(format!(
            "{PRIVATE} in .env is neither true nor false"
        ))),
    }
}

fn check_value((name, form, ..): &Known, value: &str) -> Done {
    if value.is_empty() {
        return Ok(());
    }
    let (right, has_to_be) = match *form {
        Form::Switch => (["true", "false"].contains(&value), "true or false".into()),
        Form::YesNo => (
            ["yes", "no", "true", "false"].contains(&value),
            "yes or no".into(),
        ),
        Form::Number(least, most) => (
            is_number(value, least, most),
            if most == ANY {
                format!("a whole number, {least} at least")
            } else {
                format!("a whole number from {least} to {most}")
            },
        ),
        Form::Hours => (
            value == "off" || is_number(value, 1, 24),
            "a number of hours from 1 to 24, or off".into(),
        ),
        Form::Time => (time(value).is_some(), "a time of day like 03:30".into()),
        Form::Words(words) => (words.contains(&value), words.join(" or ")),
        Form::Address => (
            value
                .strip_prefix("https://")
                .is_some_and(|rest| !rest.is_empty()),
            "an address that begins with https://".into(),
        ),
        Form::Ip => (
            value.parse::<core::net::IpAddr>().is_ok(),
            "an address of numbers, like 203.0.113.5".into(),
        ),
        Form::Source => {
            let named = BTreeMap::from([(name.to_string(), Secret::new(value.into()))]);
            return release::Source::of(&named).map(drop);
        }
    };
    if right {
        Ok(())
    } else {
        Err(Fault::failed(format!("{name} has to be {has_to_be}")))
    }
}

fn is_number(value: &str, least: u64, most: u64) -> bool {
    value.bytes().all(|b| b.is_ascii_digit())
        && !(value.len() > 1 && value.starts_with('0'))
        && value
            .parse()
            .is_ok_and(|n: u64| (least..=most).contains(&n))
}

/// A misspelt name does nothing, and nothing else would say so.
fn unknown(settings: &Settings, files: &[String]) -> Vec<String> {
    let names: Vec<&str> = KNOWN.iter().map(|known| known.0).chain(OTHERS).collect();
    let is_in_a_file = |name: &str| {
        files
            .iter()
            .flat_map(|text| text.split("${").skip(1))
            .any(|rest| {
                rest.strip_prefix(name)
                    .is_some_and(|rest| rest.starts_with([':', '}', '-', '?', '+']))
            })
    };
    let plain = |name: &str| name.replace('_', "").to_ascii_uppercase();
    settings
        .keys()
        .filter(|name| name.to_ascii_uppercase().starts_with("MOOSE"))
        .filter(|name| !names.contains(&name.as_str()) && !is_in_a_file(name))
        .map(|name| {
            let meant = names.iter().find(|known| plain(known) == plain(name));
            let meant = meant.map_or(String::new(), |known| format!(" Did you mean {known}?"));
            format!("{name} in .env isn't a setting, so it does nothing.{meant}")
        })
        .collect()
}

// ---- What `set` may change ----

/// The setting somebody means, with or without `MOOSE_` before it, if it may be
/// changed and the value can be right.
pub fn changeable(name: &str, value: &str) -> Result<&'static str, String> {
    let full = if name.starts_with("MOOSE_") || NEEDED.contains(&name) {
        name.to_string()
    } else {
        format!("MOOSE_{name}")
    };
    if [PRIVATE, DOOR, DOOR_BEFORE].contains(&full.as_str()) {
        return Err(
            "Private mode has its own command, which says first who would be shut out: sudo moose private"
                .into(),
        );
    }
    if full == "MOOSE_BACKUP_TIME" {
        return Err(format!(
            "Backups are made all day long: MOOSE_BACKUP_EVERY says every how many hours, and {UPDATE_TIME} when new versions are installed at night"
        ));
    }
    let known = KNOWN.iter().find(|known| known.0 == full).ok_or_else(|| {
        format!("There is no setting {full} that can be changed. For the list: sudo moose set")
    })?;
    if value.contains(is_odd) {
        return Err(format!(
            "The value of {full} has a character that can't be in one"
        ));
    }
    check_value(known, value).map_err(|fault| fault.what)?;
    Ok(known.0)
}

/// The list `set` shows by itself.
pub fn list(settings: &Settings) -> String {
    let mut text = format!(
        "Settings of {}. Change one with: sudo moose set NAME=value",
        get(settings, DOMAIN)
    );
    for (name, form, unset, what) in &KNOWN {
        let now = match (get(settings, name), form) {
            ("", _) => format!("{unset}   (not set)"),
            // Whoever knows that address can write to it.
            (_, Form::Address) => "(set)".into(),
            ("true", Form::YesNo) => "yes".into(),
            (now, _) => now.to_string(),
        };
        text += &format!("\n\n  {name}={now}\n      {what}");
    }
    text
}

/// `text` without the values that are secret, for what other programs say.
pub fn hide(text: &str, settings: &Settings) -> String {
    let secret = [
        PASSWORD,
        CALLS_SECRET,
        MARKS_KEY,
        DOOR,
        DOOR_BEFORE,
        NOTICE_URL,
    ];
    secret
        .iter()
        .map(|name| get(settings, name))
        .filter(|value| !value.is_empty())
        .fold(text.to_string(), |text, value| text.replace(value, "***"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOOR_IS: &str = "0123456789abcdef0123456789abcdef";

    fn env(more: &str) -> String {
        format!(
            "MOOSE_DOMAIN=chat.example.org\nPOSTGRES_PASSWORD=pw\nLIVEKIT_API_SECRET=ls\nMOOSE_PUBLIC_IP=203.0.113.5\n\
             MOOSE_MARKS_KEY=mk\nMOOSE_DOOR={DOOR_IS}\n{more}"
        )
    }

    #[test]
    fn a_value_changes_in_its_line_and_the_rest_stays() {
        let text = "# mine\nA=1\n\n# What B does\n#B=2\nC=3\nA=4";
        let changed = |changes: &[(&str, Option<&str>)]| with(text, changes).to_string();
        assert_eq!(
            changed(&[("A", Some("5"))]),
            "# mine\nA=5\n\n# What B does\n#B=2\nC=3\n"
        );
        assert_eq!(
            changed(&[("B", Some("7")), ("D", Some("8"))]),
            "# mine\nA=1\n\n# What B does\nB=7\nC=3\nA=4\nD=8\n"
        );
        assert_eq!(
            changed(&[("C", None), ("B", None), ("E", None)]),
            "# mine\nA=1\n\n# What B does\n#B=2\nA=4\n"
        );
    }

    #[test]
    fn a_set_has_the_owners_text_as_it_was() {
        for owner in [
            "A=1\nMOOSE_CALLS_ON_443=no",
            "A=1\nMOOSE_CALLS_ON_443=yes\n",
        ] {
            let text = for_set(owner, "moose-release:1.0.0", "aa", "bb");
            assert!(is_same(owner, &text));
            assert_eq!(owners(&text).trim_end(), owner.trim_end());
            let settings = settings_in(&text);
            assert_eq!(get(&settings, IMAGE), "moose-release:1.0.0");
            assert_eq!(shares(&settings), owner.contains("yes"));
        }
    }

    #[test]
    fn what_cannot_work_is_refused_without_its_value() {
        let ran = settings_in(&env(""));
        for (more, said) in [
            ("MOOSE_BOTS=SECRET", "true or false"),
            ("MOOSE_BOTS=true # SECRET", "comment needs a line"),
            ("MOOSE_MAX_FILE_MB=${SECRET}", "can't be in one"),
            ("MOOSE_BACKUP_WEEKS=0", "from 1 to 104"),
            ("MOOSE_BACKUP_EVERY=25", "or off"),
            ("MOOSE_UPDATE_TIME=3:30", "03:30"),
            ("MOOSE_NOTICE_URL=http://SECRET", "https://"),
            ("MOOSE_PUBLIC_IP=SECRET", "numbers"),
            ("MOOSE_IMAGE=SECRET", "take the line out"),
            ("MOOSE_SOURCE=SECRET", "MOOSE_SOURCE names"),
            ("MOOSE_PRIVATE=yes", "neither true nor false"),
            ("MOOSE_DOOR_BEFORE=SECRET", "Put back"),
            (
                "MOOSE_DOOR=ffffffffffffffffffffffffffffffff",
                "private new-link",
            ),
            ("MOOSE_DOMAIN=other.example.org", "can't change"),
            ("POSTGRES_PASSWORD=SECRET", "Put back"),
            ("MOOSE_MARKS_KEY=SECRET", "Put back"),
            ("MOOSE_MARKS_KEY=", "Put back"),
            ("MOOSE_PUBLIC_IP=", "missing"),
            ("export A=SECRET", "Line 7"),
            ("SECRET", "Line 7"),
        ] {
            let fault = check(&env(more), Some(&ran), &[]).unwrap_err();
            assert!(fault.what.contains(said), "{more}: {fault}");
            assert!(!fault.what.contains("SECRET"), "{fault}");
        }
        let fine = "MOOSE_BOTS='true'\nMOOSE_CALLS_ON_443=no\nmine=a b $c\nMOOSE_GROUP_MODE=\nMOOSE_BACKUP_EVERY=off\n";
        assert!(check(&env(fine), Some(&ran), &[]).unwrap().is_empty());
    }

    #[test]
    fn a_misspelt_name_is_pointed_out() {
        let more = "MOOSE_OPENSIGNUP=true\nMOOSE_OWN=1\nMOOSE_BACKUP_TIME=03:30\n";
        let said = check(&env(more), None, &["x: ${MOOSE_OWN:-2}".into()]).unwrap();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[1].contains("Did you mean MOOSE_OPEN_SIGNUP?"));
    }

    #[test]
    fn set_takes_only_what_an_owner_may_change() {
        assert_eq!(changeable("BOTS", "true"), Ok("MOOSE_BOTS"));
        assert_eq!(changeable("MOOSE_BOTS", ""), Ok("MOOSE_BOTS"));
        for (name, said) in [
            ("MOOSE_DOOR", "moose private"),
            ("PRIVATE", "moose private"),
            ("MOOSE_DOMAIN", "no setting"),
            ("POSTGRES_PASSWORD", "no setting"),
            ("MOOSE_MARKS_KEY", "no setting"),
            ("MOOSE_IMAGE", "no setting"),
            ("MOOSE_BACKUP_TIME", "MOOSE_BACKUP_EVERY"),
        ] {
            assert!(
                changeable(name, "true").unwrap_err().contains(said),
                "{name}"
            );
        }
        assert!(!changeable("BOTS", "a\"b").unwrap_err().contains("a\"b"));
        let settings = settings_in(&env("MOOSE_NOTICE_URL=https://SECRET\nMOOSE_BOTS=true\n"));
        let said = list(&settings);
        assert!(said.contains("MOOSE_BOTS=true") && said.contains("MOOSE_NOTICE_URL=(set)"));
        assert!(!said.contains("SECRET") && !said.contains(DOOR_IS));
    }
}
