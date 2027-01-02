//! The words of a command, read into what they mean. Nothing is done here.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    /// Where it is to be had, and where the key for backups comes from.
    Install {
        domain: String,
        key_file: Option<Source>,
        without_dns_check: bool,
        settings: Vec<(String, String)>,
    },
    Update {
        newest: bool,
    },
    AutoUpdate {
        on: bool,
    },
    /// What was seen of the list of all releases.
    Releases {
        forget: bool,
    },
    /// With the data of a backup, or with today's.
    Rollback {
        with_data: Option<Which>,
    },
    Backup,
    BackupKey(Key),
    BackupCopy(Copy),
    /// Where no server is installed yet, with these settings.
    Restore {
        from: Which,
        key_file: Option<Source>,
        settings: Vec<(String, String)>,
    },
    Export {
        to: Source,
        here: Here,
    },
    Import {
        from: Source,
        key_file: Option<Source>,
        /// Where the server goes on under another name.
        new_address: Option<String>,
        settings: Vec<(String, String)>,
    },
    /// None: lists the settings. One without a value is asked for.
    Set(Option<(String, Option<String>)>),
    Private(Private),
    Start {
        though_moved: bool,
    },
    Stop,
    Doctor,
    Logs {
        of: Option<String>,
        follow: bool,
    },
    Accounts(Accounts),
    Notice,
    Uninstall {
        delete_data: bool,
    },
    /// The run each minute.
    Tick,
    Work(Work),
}

/// A file, or stdin and stdout where a dash stands for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Dash,
    File(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Which {
    Latest,
    /// A backup's name, or a folder: whatever has a slash in it is one.
    Named(String),
    Folder(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Show,
    Check,
    New,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Copy {
    Show,
    To {
        who: String,
        folder: String,
        port: u16,
    },
    Now,
    Off,
}

/// What an export does to the server here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Here {
    /// Closes it, once somebody at the terminal said so.
    Ask,
    Close,
    KeepRunning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Private {
    Show,
    On,
    Off,
    Link,
    NewLink,
    ForgetOld,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Accounts {
    List,
    Suspend(String),
    Resume(String),
    /// `owner`: also one whose account owns a community here.
    Delete {
        name: String,
        owner: bool,
    },
}

/// Long work that the timer starts, in a unit of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Backup,
    Copies,
    Update,
}

pub const HELP: &str = "\
sudo moose <command>

  install <domain> [NAME=value]
                              install a server here, or show the link to set it up again
  doctor                      see how the server is doing, and what to mend
  update                      back up, then update; goes back by itself if it fails
  update --newest             the same, after a rollback
  auto-update on|off          have new versions installed at night by themselves
  releases                    the newest release seen here, to compare with other servers
  releases forget             go by it no longer, once you know that it was false
  rollback                    go back to the version before, with messages as they are
  rollback --with-data [<backup>]
                              the same, with what a backup holds
  backup                      back up now (it also happens by itself)
  backup-key [check|new]      the key that opens backups: try one, or make another
  backup-copy <user>@<machine>:<folder> [--port <n>]
                              copy each backup to another machine too
  backup-copy now|off         copy them now, or no longer
  restore [<backup>|<folder>] put a backup's messages and accounts back; where no server
                              is installed, install one with them
  export <file>|-             close this server and write all of it into one file
                              (--close: without asking, as in a pipe to import)
  import <file>|-             go on here with a server that was exported
                              (--new-address <domain>: under another name, which its owner
                              signed in the app before)
  set [NAME=value]            list or change settings
  private [on|off]            hide the server from anyone without its link
  private link|new-link|forget-old
                              show that link, make another, end the one before
  start, stop                 stop the server until you start it again
  logs [-f] [server|calls|database|https]
                              what it wrote in the last 2 days (-f: and go on)
  accounts                    list the accounts on this server
  accounts suspend|resume|delete <name>
                              shut one out, let it back in, or delete it for good
                              (--owner: also one that owns a community here)
  notice                      send a test to the address that hears of trouble
  uninstall [--delete-data]   stop the server; its data stays, or goes for good
  version                     which version this program is";

/// Reads the words. What is wrong comes back as a line for a person.
pub fn parse(typed: &[String]) -> Result<Command, String> {
    let Some((name, rest)) = typed.split_first() else {
        return Ok(Command::Help);
    };
    let mut words = Words::of(name, rest);
    let command = match name.as_str() {
        "help" | "--help" | "-h" => Command::Help,
        "version" | "--version" => Command::Version,
        "install" => Command::Install {
            key_file: words.value("--key-file")?.map(source),
            without_dns_check: words.flag("--skip-dns-check"),
            settings: words.settings()?,
            domain: words.next().map(domain).ok_or(
                "install needs the server's domain: sudo moose install chat.example.org",
            )??,
        },
        "update" => Command::Update {
            newest: words.flag("--newest"),
        },
        "auto-update" => Command::AutoUpdate {
            on: words.one_of(&[("on", true), ("off", false)])?,
        },
        "releases" => Command::Releases {
            forget: words.one_or(false, &[("forget", true)])?,
        },
        "rollback" => {
            let with_data = words.flag("--with-data");
            let from = words.next();
            if from.is_some() && !with_data {
                return Err("To go back to what a backup holds, what was written since goes: say so with rollback --with-data".into());
            }
            Command::Rollback {
                with_data: with_data.then(|| which(from)),
            }
        }
        "backup" => Command::Backup,
        "backup-key" => Command::BackupKey(
            words.one_or(Key::Show, &[("check", Key::Check), ("new", Key::New)])?,
        ),
        "backup-copy" => Command::BackupCopy(copy(&mut words)?),
        "restore" => Command::Restore {
            key_file: words.value("--key-file")?.map(source),
            settings: words.settings()?,
            from: which(words.next()),
        },
        "export" => Command::Export {
            here: match (words.flag("--close"), words.flag("--keep-running")) {
                (false, false) => Here::Ask,
                (true, false) => Here::Close,
                (false, true) => Here::KeepRunning,
                (true, true) => {
                    return Err("export either closes the server here or keeps it running".into());
                }
            },
            to: words
                .next()
                .map(source)
                .ok_or("export needs a file to write, or - for stdout")?,
        },
        "import" => Command::Import {
            key_file: words.value("--key-file")?.map(source),
            new_address: words.value("--new-address")?.map(domain).transpose()?,
            settings: words.settings()?,
            from: words
                .next()
                .map(source)
                .ok_or("import needs the file that export wrote, or - for stdin")?,
        },
        "set" => Command::Set(words.next().map(setting).transpose()?),
        "private" => Command::Private(words.one_or(
            Private::Show,
            &[
                ("on", Private::On),
                ("off", Private::Off),
                ("link", Private::Link),
                ("new-link", Private::NewLink),
                ("forget-old", Private::ForgetOld),
            ],
        )?),
        "start" => Command::Start {
            though_moved: words.flag("--not-moved"),
        },
        "stop" => Command::Stop,
        "doctor" => Command::Doctor,
        "logs" => Command::Logs {
            follow: words.flag("-f"),
            of: words.next(),
        },
        "accounts" => Command::Accounts(accounts(&mut words)?),
        "notice" => Command::Notice,
        "uninstall" => Command::Uninstall {
            delete_data: words.flag("--delete-data"),
        },
        "tick" => Command::Tick,
        "work" => Command::Work(words.one_of(&[
            ("backup", Work::Backup),
            ("copies", Work::Copies),
            ("update", Work::Update),
        ])?),
        _ => return Err(format!("There is no command {name}")),
    };
    words.end()?;
    Ok(command)
}

fn source(word: String) -> Source {
    if word == "-" {
        Source::Dash
    } else {
        Source::File(word.into())
    }
}

/// A name that a certificate can be for, in small letters.
fn domain(word: String) -> Result<String, String> {
    let word = word.to_ascii_lowercase();
    let is_label = |label: &str| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    let last = word.rsplit('.').next().unwrap_or_default();
    let fine = word.len() <= 253
        && word.contains('.')
        && word.split('.').all(is_label)
        && !last.bytes().all(|b| b.is_ascii_digit());
    if fine {
        Ok(word)
    } else {
        Err("The server's domain is a name like chat.example.org, without https:// and without a port".into())
    }
}

fn which(word: Option<String>) -> Which {
    match word {
        None => Which::Latest,
        Some(word) if word == "latest" => Which::Latest,
        Some(word) if word.contains('/') => Which::Folder(word.into()),
        Some(word) => Which::Named(word),
    }
}

/// The value may be secret, so no error repeats it.
fn setting(word: String) -> Result<(String, Option<String>), String> {
    if word == crate::settings::NOTICE_URL {
        return Ok((word, None));
    }
    let wrong = "A setting is given as NAME=value";
    let (name, value) = word.split_once('=').ok_or(wrong)?;
    let plain = name
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if name.is_empty() || !plain || name.starts_with(|c: char| c.is_ascii_digit()) {
        return Err(format!(
            "{wrong}, and a name has capital letters, digits and _ only"
        ));
    }
    if value.contains(char::is_control) {
        return Err(format!("The value of {name} has to be one line"));
    }
    Ok((name.to_string(), Some(value.to_string())))
}

fn copy(words: &mut Words) -> Result<Copy, String> {
    let port = words.value("--port")?;
    let to = words.next();
    let port = match port {
        None => 22,
        Some(_) if to.as_deref().is_none_or(|to| !to.contains(':')) => {
            return Err("--port goes with <user>@<machine>:<folder>".into());
        }
        Some(port) => port
            .parse()
            .ok()
            .filter(|port| *port > 0)
            .ok_or("A port is a number from 1 to 65535")?,
    };
    match to.as_deref() {
        None => return Ok(Copy::Show),
        Some("now") => return Ok(Copy::Now),
        Some("off") => return Ok(Copy::Off),
        _ => {}
    }
    let to = to.unwrap_or_default();
    let (who, folder) = to
        .split_once(':')
        .ok_or("Name the other machine as <user>@<machine>:<folder>")?;
    let (user, machine) = who
        .split_once('@')
        .ok_or("Name the other machine as <user>@<machine>:<folder>")?;
    // They end up in the words of ssh, and in a line for the other machine.
    let plain = |text: &str, more: &str| {
        !text.is_empty()
            && !text.starts_with('-')
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || more.contains(c))
    };
    if !plain(user, "._-") || !plain(machine, ".-") || !plain(folder, "._-/") {
        return Err("The user, machine and folder have letters, digits and . _ - / only".into());
    }
    Ok(Copy::To {
        who: who.to_string(),
        folder: folder.to_string(),
        port,
    })
}

fn accounts(words: &mut Words) -> Result<Accounts, String> {
    let Some(what) = words.next() else {
        return Ok(Accounts::List);
    };
    let owner = what == "delete" && words.flag("--owner");
    let make = match what.as_str() {
        "suspend" => Accounts::Suspend,
        "resume" => Accounts::Resume,
        "delete" => |name| Accounts::Delete { name, owner: false },
        _ => {
            return Err(format!(
                "accounts doesn't know {what}, only suspend, resume and delete"
            ));
        }
    };
    let name = words
        .next()
        .ok_or(format!("accounts {what} needs the account's name"))?;
    Ok(match make(name) {
        Accounts::Delete { name, .. } => Accounts::Delete { name, owner },
        other => other,
    })
}

/// The words after the command, taken one after another. What is left at the
/// end is a mistake.
struct Words<'a> {
    command: &'a str,
    left: Vec<String>,
}

impl<'a> Words<'a> {
    fn of(command: &'a str, rest: &[String]) -> Words<'a> {
        Words {
            command,
            left: rest.to_vec(),
        }
    }
    fn flag(&mut self, name: &str) -> bool {
        let at = self.left.iter().position(|word| word == name);
        at.map(|at| self.left.remove(at)).is_some()
    }
    /// The word after `name`.
    fn value(&mut self, name: &str) -> Result<Option<String>, String> {
        let Some(at) = self.left.iter().position(|word| word == name) else {
            return Ok(None);
        };
        self.left.remove(at);
        if at < self.left.len() {
            Ok(Some(self.left.remove(at)))
        } else {
            Err(format!("{name} needs a word after it"))
        }
    }
    /// The next word that is no option. A dash alone is one.
    fn next(&mut self) -> Option<String> {
        let at = self
            .left
            .iter()
            .position(|word| word == "-" || !word.starts_with('-'))?;
        Some(self.left.remove(at))
    }
    /// All the words that set something: NAME=value.
    fn settings(&mut self) -> Result<Vec<(String, String)>, String> {
        let is_one = |word: &String| {
            word.split_once('=').is_some_and(|(name, _)| {
                name.starts_with(|c: char| c.is_ascii_uppercase())
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            })
        };
        let (given, left): (Vec<String>, Vec<String>) =
            std::mem::take(&mut self.left).into_iter().partition(is_one);
        self.left = left;
        let mut all = Vec::new();
        for word in given {
            let (name, value) = setting(word)?;
            let value = value.unwrap_or_default();
            if name == crate::settings::NOTICE_URL {
                return Err(format!(
                    "{name} is asked for once the server runs: sudo moose set {name}"
                ));
            }
            let name = crate::settings::changeable(&name, &value)?;
            all.push((name.to_string(), value));
        }
        Ok(all)
    }
    fn one_of<T: Clone>(&mut self, known: &[(&str, T)]) -> Result<T, String> {
        let names: Vec<&str> = known.iter().map(|(name, _)| *name).collect();
        let wrong = || format!("{} takes one of these: {}", self.command, names.join(", "));
        let word = self.left.first().ok_or_else(wrong)?;
        let found = known
            .iter()
            .find(|(name, _)| name == word)
            .ok_or_else(wrong)?
            .1
            .clone();
        self.left.remove(0);
        Ok(found)
    }
    fn one_or<T: Clone>(&mut self, none: T, known: &[(&str, T)]) -> Result<T, String> {
        if self.left.is_empty() {
            Ok(none)
        } else {
            self.one_of(known)
        }
    }
    fn end(self) -> Result<(), String> {
        match self.left.first() {
            None => Ok(()),
            // Only an option is named: another word may be a secret typed too far.
            Some(word) if word.starts_with('-') => Err(format!(
                "{} doesn't know {}",
                self.command,
                word.split('=').next().unwrap_or_default()
            )),
            Some(_) => Err(format!("{} has more words than it takes", self.command)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Command, String> {
        parse(
            &line
                .split(' ')
                .filter(|word| !word.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn words_mean_what_the_help_says() {
        use Command::*;
        let named = |name: &str| Which::Named(name.into());
        for (line, command) in [
            ("", Help),
            ("update", Update { newest: false }),
            ("update --newest", Update { newest: true }),
            ("auto-update off", AutoUpdate { on: false }),
            ("releases", Releases { forget: false }),
            ("releases forget", Releases { forget: true }),
            ("rollback", Rollback { with_data: None }),
            (
                "rollback --with-data",
                Rollback {
                    with_data: Some(Which::Latest),
                },
            ),
            (
                "rollback 20270101T140312Z --with-data",
                Rollback {
                    with_data: Some(named("20270101T140312Z")),
                },
            ),
            ("backup-key", BackupKey(Key::Show)),
            ("backup-copy off", BackupCopy(Copy::Off)),
            (
                "backup-copy me@nas.lan:moose/one --port 2222",
                BackupCopy(Copy::To {
                    who: "me@nas.lan".into(),
                    folder: "moose/one".into(),
                    port: 2222,
                }),
            ),
            (
                "restore",
                Restore {
                    from: Which::Latest,
                    key_file: None,
                    settings: vec![],
                },
            ),
            (
                "restore ./old --key-file -",
                Restore {
                    from: Which::Folder("./old".into()),
                    key_file: Some(Source::Dash),
                    settings: vec![],
                },
            ),
            (
                "export -",
                Export {
                    to: Source::Dash,
                    here: Here::Ask,
                },
            ),
            (
                "export --close -",
                Export {
                    to: Source::Dash,
                    here: Here::Close,
                },
            ),
            (
                "import /tmp/x",
                Import {
                    from: Source::File("/tmp/x".into()),
                    key_file: None,
                    new_address: None,
                    settings: vec![],
                },
            ),
            (
                "import - --new-address Chat.New.org",
                Import {
                    from: Source::Dash,
                    key_file: None,
                    new_address: Some("chat.new.org".into()),
                    settings: vec![],
                },
            ),
            ("set", Set(None)),
            (
                "set MOOSE_BOTS=a=b",
                Set(Some(("MOOSE_BOTS".into(), Some("a=b".into())))),
            ),
            ("private new-link", Private(super::Private::NewLink)),
            ("start --not-moved", Start { though_moved: true }),
            (
                "logs -f calls",
                Logs {
                    of: Some("calls".into()),
                    follow: true,
                },
            ),
            (
                "accounts delete ann",
                Accounts(super::Accounts::Delete {
                    name: "ann".into(),
                    owner: false,
                }),
            ),
            (
                "accounts delete ann --owner",
                Accounts(super::Accounts::Delete {
                    name: "ann".into(),
                    owner: true,
                }),
            ),
            ("work backup", Work(super::Work::Backup)),
        ] {
            assert_eq!(read(line), Ok(command), "{line}");
        }
    }

    #[test]
    fn wrong_words_are_refused_without_repeating_a_secret() {
        for line in [
            "bakcup",
            "update now",
            "update --newst",
            "auto-update",
            "auto-update maybe",
            "rollback 20270101T140312Z",
            "backup-copy nas:folder",
            "backup-copy -oProxyCommand=x@nas:folder",
            "backup-copy me@-nas:folder",
            "backup-copy me@nas:a;b",
            "backup-copy now --port 5",
            "backup-copy me@nas:a --port 70000",
            "backup-copy me@nas:a --port",
            "export",
            "export --close --keep-running -",
            "set moose=1",
            "accounts delete",
            "accounts ban ann",
            "install",
            "install https://chat.example.org",
            "install 203.0.113.7",
            "install chat.example.org MOOSE_DOMAIN=other.example.org",
            "install chat.example.org MOOSE_BOTS=maybe",
            "backup-key nwe",
            "import - --new-address https://chat.new.org",
        ] {
            assert!(read(line).is_err(), "{line}");
        }
        for line in [
            "set SECRET",
            "set secret=SECRET",
            "set A=1 SECRET",
            "set A=1 --x=SECRET",
        ] {
            let said = read(line).unwrap_err();
            assert!(!said.contains("SECRET"), "{said}");
        }
    }

    /// Each command named in the help is one, and the other way round.
    #[test]
    fn the_help_names_every_command() {
        for line in HELP
            .lines()
            .filter(|line| line.starts_with("  ") && !line.starts_with("   "))
        {
            for name in line.trim().split("  ").next().unwrap().split(", ") {
                let name = name.split(' ').next().unwrap();
                let unknown = Err(format!("There is no command {name}"));
                assert_ne!(read(name), unknown);
            }
        }
        for name in [
            "install",
            "export",
            "import",
            "set",
            "private",
            "logs",
            "accounts",
            "notice",
            "uninstall",
            "doctor",
        ] {
            assert!(HELP.contains(&format!("\n  {name}")), "{name}");
        }
    }
}
