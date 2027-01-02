//! The made-up clock, terminal, systemd, network, other machine, and age, tar
//! and the like.

use super::{BecameAnother, MadeUp, secret_free};
use crate::{
    fault::{Done, Fault, Kind},
    machine::{
        Access, Answer, Ask, BackupKey, Certificate, Clock, Held, Net, Other, Programs, Secret,
        Terminal, UnitState, Units, Uptime,
    },
    pipe::{Out, Sink, too_big},
    time::Moment,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{self, Write},
    panic::resume_unwind,
    path::{Path, PathBuf},
    time::Duration,
};

// ---- The clock ----

impl Clock for MadeUp {
    fn now(&self) -> Moment {
        self.with(|w| w.now)
    }
    fn uptime(&self) -> Done<Uptime> {
        self.with(|w| {
            Ok(Uptime {
                boot: format!("boot-{}", w.boots),
                seconds: w.up,
            })
        })
    }
    fn ahead(&self) -> Done<i64> {
        Ok(0)
    }
    fn sleep(&self, how_long: Duration) -> Done {
        self.long("sleep", |w| {
            w.pass(how_long);
            Ok(())
        })
    }
}

// ---- The terminal ----

/// In [`Keyboard::types`]: what the terminal showed last, pasted back.
pub const PASTE: &str = "(what was shown last)";

#[derive(Clone, Default)]
pub struct Keyboard {
    /// What a person types, in order. None at all: there is no terminal.
    /// [`PASTE`] stands for the secret that was shown last.
    pub types: VecDeque<String>,
    /// What comes by stdin.
    pub stdin: Vec<u8>,
    /// Every line said, to either side, and every question.
    pub said: Vec<String>,
    /// Secrets a person was shown on purpose.
    pub shown: Vec<String>,
    /// Data that went to stdout.
    pub out: Vec<u8>,
}

impl MadeUp {
    fn heard(&self, text: &str) {
        self.with(|w| {
            secret_free(w, text, "the screen");
            w.terminal.said.extend(text.lines().map(str::to_string));
        });
    }
}

impl Terminal for MadeUp {
    fn say(&self, text: &str, _aside: bool) {
        self.heard(text);
    }
    fn show(&self, secret: &Secret) {
        self.with(|w| w.terminal.shown.push(secret.to_string()));
    }
    fn is_there(&self) -> bool {
        self.with(|w| !w.terminal.types.is_empty())
    }
    fn ask(&self, question: &str) -> Done<Option<String>> {
        self.heard(question);
        self.long("ask", |w| {
            let typed = w.terminal.types.pop_front();
            Ok(match typed {
                Some(word) if word == PASTE => w.terminal.shown.last().cloned(),
                typed => typed,
            })
        })
    }
    fn ask_secret(&self, question: &str) -> Done<Option<Secret>> {
        Ok(Terminal::ask(self, question)?.map(Secret::new))
    }
    fn input(&self, out: Sink) -> Done<u64> {
        let data = self.long("stdin", |w| Ok(std::mem::take(&mut w.terminal.stdin)))?;
        out.write_all(&data)?;
        Ok(data.len() as u64)
    }
    fn is_screen(&self) -> bool {
        false
    }
    fn output(&self) -> Box<dyn Out> {
        Box::new(Stdout(self.clone()))
    }
}

struct Stdout(MadeUp);

impl Write for Stdout {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0
            .step("write to stdout", |w| {
                w.terminal.out.extend_from_slice(data);
                Ok(data.len())
            })
            .map_err(io::Error::from)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Out for Stdout {
    fn finish(self: Box<Self>) -> Done {
        self.0.step("end of stdout", |_| Ok(()))
    }
}

// ---- systemd ----

impl MadeUp {
    fn unit(&self, doing: &str, unit: &str, act: impl FnOnce(&mut UnitState)) -> Done {
        self.long(format!("{doing} {unit}"), |w| {
            act(w.units.entry(unit.to_string()).or_default());
            Ok(())
        })
    }
}

impl Units for MadeUp {
    fn are_there(&self) -> bool {
        true
    }
    fn reload(&self) -> Done {
        self.long("systemd reload", |_| Ok(()))
    }
    fn state(&self, unit: &str) -> Done<UnitState> {
        self.long(format!("state of {unit}"), |w| {
            Ok(w.units.get(unit).copied().unwrap_or_default())
        })
    }
    fn enable(&self, unit: &str) -> Done {
        self.unit("enable", unit, |u| (u.enabled, u.active) = (true, true))
    }
    fn disable(&self, unit: &str) -> Done {
        self.unit("disable", unit, |u| (u.enabled, u.active) = (false, false))
    }
    fn start(&self, unit: &str) -> Done {
        self.long(format!("start {unit}"), |w| {
            w.started.push(unit.to_string());
            w.units.entry(unit.to_string()).or_default().active = true;
            Ok(())
        })
    }
    fn stop(&self, unit: &str) -> Done {
        self.unit("stop", unit, |u| u.active = false)
    }
}

// ---- The network ----

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub code: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The connection breaks after so many bytes, each time.
    pub breaks_after: Option<usize>,
}

impl Page {
    pub fn of(body: &[u8]) -> Page {
        Page {
            code: 200,
            body: body.to_vec(),
            ..Page::default()
        }
    }
}

/// The machine that backups are copied to.
#[derive(Clone, Default)]
pub struct There {
    pub away: bool,
    pub refuses: bool,
    pub full: bool,
    /// What lies there, by its path below the folder.
    pub files: BTreeMap<String, Vec<u8>>,
    pub certificate: Option<Certificate>,
}

fn no_answer() -> Fault {
    Fault::new(Kind::Away, "Nobody answers there")
}

impl Net for MadeUp {
    fn ask(&self, ask: &Ask) -> Done<Answer> {
        self.long("ask a page", |w| {
            let page = w.pages.get(ask.url).cloned();
            let page = page.or_else(|| (w.web.clone())(w, ask.url));
            let page = page.ok_or_else(no_answer)?;
            if page.body.len() > ask.most {
                return Err(too_big(ask.most as u64));
            }
            Ok(Answer {
                code: page.code,
                headers: page.headers,
                body: page.body,
            })
        })
    }
    fn fetch(&self, url: &str, from: u64, most: u64, _limit: Duration, out: Sink) -> Done {
        let page = self.long(format!("fetch {url}"), |w| {
            w.pages.get(url).cloned().ok_or_else(no_answer)
        })?;
        match page.code {
            200 => {}
            404 => return Err(Fault::new(Kind::Gone, "It isn't there")),
            code => return Err(Fault::failed(format!("It answered {code}"))),
        }
        let rest = page.body.get(from as usize..).unwrap_or_default();
        let part = &rest[..page.breaks_after.unwrap_or(usize::MAX).min(rest.len())];
        if part.len() as u64 > most {
            return Err(too_big(most));
        }
        out.write_all(part)?;
        if part.len() < rest.len() {
            Err(Fault::new(Kind::Cut, "The connection broke off"))
        } else {
            Ok(())
        }
    }
    fn certificate(&self, _domain: &str) -> Done<Certificate> {
        self.long("look at the certificate", |w| {
            w.there.certificate.ok_or_else(no_answer)
        })
    }
    fn addresses(&self, name: &str) -> Done<Vec<String>> {
        self.long(format!("look up {name}"), |w| {
            Ok(w.names.get(name).cloned().into_iter().collect())
        })
    }
    fn own_address(&self) -> Done<Option<String>> {
        self.long("own address", |w| Ok(w.address.clone()))
    }
    fn host_key(&self, machine: &str, port: u16) -> Done<String> {
        self.long(format!("host key of {machine}"), |w| {
            if w.there.away {
                Err(no_answer())
            } else {
                Ok(format!("[{machine}]:{port} ssh-ed25519 AAAA"))
            }
        })
    }
    fn fingerprint(&self, host_key: &str) -> Done<String> {
        Ok(format!(
            "SHA256:{}",
            crate::pipe::Sum::of(host_key.as_bytes()).sha256
        ))
    }
    fn new_login(&self, path: &Path) -> Done {
        self.long("make a login", |w| {
            let secret = format!("PRIVATE-KEY-{}", w.next());
            w.secrets.insert(secret.clone());
            let mut public = path.as_os_str().to_os_string();
            public.push(".pub");
            w.disk.set(path, secret.as_bytes());
            w.disk.set_with(
                Path::new(&public),
                b"ssh-ed25519 AAAA moose-backups",
                Access::OPEN,
            );
            Ok(())
        })
    }
    fn copy(&self, folder: &Path, only: &[&str], _to: &Other) -> Done {
        self.long(format!("copy {} elsewhere", folder.display()), |w| {
            if w.there.away {
                return Err(no_answer());
            }
            if w.there.refuses {
                return Err(Fault::new(
                    Kind::Refused,
                    "That machine doesn't let this one in",
                ));
            }
            for path in w.disk.below(folder) {
                let name = path
                    .strip_prefix(folder)
                    .expect("it is below")
                    .to_str()
                    .expect("a plain name")
                    .to_string();
                let sent = only.iter().any(|top| name.starts_with(&format!("{top}/")));
                let Some(data) = w
                    .disk
                    .get(&path)
                    .filter(|_| sent && !w.there.files.contains_key(&name))
                else {
                    continue;
                };
                if w.there.full {
                    return Err(Fault::new(Kind::Full, "The disk of that machine is full"));
                }
                w.there.files.insert(name, data);
            }
            Ok(())
        })
    }
}

// ---- age, tar and this program itself ----

const AGE: &[u8] = b"made-up age\n";
const WHOLE: &[u8] = b"\nwhole";

fn public_of(secret: &str) -> Option<String> {
    Some(format!(
        "age1pq1{}",
        secret.strip_prefix("AGE-SECRET-KEY-PQ-1")?.to_lowercase()
    ))
}

/// What `encrypt` makes of this for the public keys.
pub fn encrypted(public: &[&str], data: &[u8]) -> Vec<u8> {
    let hidden: Vec<u8> = data.iter().map(|byte| byte ^ 0x5a).collect();
    [AGE, public.join(" ").as_bytes(), b"\n", &hidden, WHOLE].concat()
}

/// What is in it for whoever has the key.
pub fn opened(secret: &str, data: &[u8]) -> Done<Vec<u8>> {
    let damaged = || Fault::damaged("It isn't whole, or age didn't make it");
    let rest = data
        .strip_prefix(AGE)
        .and_then(|rest| rest.strip_suffix(WHOLE))
        .ok_or_else(damaged)?;
    let end = rest
        .iter()
        .position(|byte| *byte == b'\n')
        .ok_or_else(damaged)?;
    let public = public_of(secret).ok_or_else(|| Fault::new(Kind::Refused, "That is no key"))?;
    if !String::from_utf8_lossy(&rest[..end])
        .split(' ')
        .any(|one| one == public)
    {
        return Err(Fault::new(
            Kind::Refused,
            "It was encrypted for another key",
        ));
    }
    Ok(rest[end + 1..].iter().map(|byte| byte ^ 0x5a).collect())
}

type Turn = Box<dyn FnOnce(&mut super::World, Vec<u8>) -> Done<Vec<u8>> + Send>;

/// Takes all, and gives on what becomes of it at the end.
struct Through {
    world: MadeUp,
    name: &'static str,
    data: Vec<u8>,
    to: Option<Box<dyn Out>>,
    turn: Turn,
}

impl Write for Through {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.data.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Out for Through {
    fn finish(self: Box<Self>) -> Done {
        let Through {
            world,
            name,
            data,
            to,
            turn,
        } = *self;
        let turned = world.long(format!("end of {name}"), |w| turn(w, data))?;
        let Some(mut to) = to else { return Ok(()) };
        // In two parts, so that it can break in between.
        let (first, second) = turned.split_at(turned.len() / 2);
        to.write_all(first)?;
        to.write_all(second)?;
        to.finish()
    }
}

impl Programs for MadeUp {
    fn random(&self, into: &mut [u8]) -> Done {
        self.step("random", |w| {
            for part in into.chunks_mut(32) {
                let random = Sha256::digest(format!("random {}", w.next()));
                part.copy_from_slice(&random[..part.len()]);
            }
            // Only what is long enough to be a secret.
            if into.len() >= 8 {
                w.secrets.insert(crate::pipe::hex(into));
            }
            Ok(())
        })
    }
    fn new_key(&self) -> Done<BackupKey> {
        self.long("new key", |w| {
            let secret = format!("AGE-SECRET-KEY-PQ-1MADEUP{:06}", w.next());
            w.secrets.insert(secret.clone());
            Ok(BackupKey {
                public: public_of(&secret).expect("a key"),
                secret: Secret::new(secret),
            })
        })
    }
    fn public_half(&self, secret: &Secret) -> Done<String> {
        self.long("public half", |_| {
            public_of(secret).ok_or_else(|| Fault::new(Kind::Refused, "That is no key"))
        })
    }
    fn encrypt(&self, public: &[&str], to: Box<dyn Out>) -> Done<Box<dyn Out>> {
        self.long("encrypt", |_| Ok(()))?;
        let public: Vec<String> = public.iter().map(|one| one.to_string()).collect();
        let turn = move |_: &mut super::World, data: Vec<u8>| {
            Ok(encrypted(
                &public.iter().map(String::as_str).collect::<Vec<_>>(),
                &data,
            ))
        };
        Ok(Box::new(Through {
            world: self.clone(),
            name: "encrypt",
            data: Vec::new(),
            to: Some(to),
            turn: Box::new(turn),
        }))
    }
    fn decrypt(&self, secret: &Secret, to: Box<dyn Out>) -> Done<Box<dyn Out>> {
        self.long("decrypt", |_| Ok(()))?;
        let secret = secret.clone();
        let turn = move |_: &mut super::World, data: Vec<u8>| opened(&secret, &data);
        Ok(Box::new(Through {
            world: self.clone(),
            name: "decrypt",
            data: Vec::new(),
            to: Some(to),
            turn: Box::new(turn),
        }))
    }
    fn pack(&self, folder: &Path, names: &[&str], out: Sink) -> Done {
        let tar = self.long(format!("pack {}", folder.display()), |w| {
            let mut tar = b"made-up tar\n".to_vec();
            for name in names {
                let top = folder.join(name);
                if !w.disk.is_there(&top) {
                    return Err(Fault::new(Kind::Gone, format!("{name} isn't there")));
                }
                for path in [vec![top.clone()], w.disk.below(&top)].concat() {
                    let name = path
                        .strip_prefix(folder)
                        .expect("it is below")
                        .display()
                        .to_string();
                    let data = w.disk.get(&path);
                    let length = data
                        .as_ref()
                        .map_or("folder".to_string(), |data| data.len().to_string());
                    tar.extend_from_slice(format!("{name}\n{length}\n").as_bytes());
                    tar.extend_from_slice(&data.unwrap_or_default());
                }
            }
            tar.extend_from_slice(b"end\n");
            Ok(tar)
        })?;
        Ok(out.write_all(&tar)?)
    }
    fn unpack(&self, folder: &Path) -> Done<Box<dyn Out>> {
        self.long(format!("unpack into {}", folder.display()), |w| {
            w.disk.list(folder)
        })?;
        let folder = folder.to_path_buf();
        let turn = move |w: &mut super::World, tar: Vec<u8>| {
            unpacked(w, &folder, &tar).map(|()| Vec::new())
        };
        Ok(Box::new(Through {
            world: self.clone(),
            name: "unpack",
            data: Vec::new(),
            to: None,
            turn: Box::new(turn),
        }))
    }
    fn take_out(&self, folder: &Path, names: &[&str]) -> Done<Box<dyn Out>> {
        self.long(format!("take out into {}", folder.display()), |w| {
            w.disk.list(folder)
        })?;
        let folder = folder.to_path_buf();
        let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        let turn = move |w: &mut super::World, tar: Vec<u8>| {
            // All of it, and then away with what nobody asked for.
            unpacked(w, &folder, &tar)?;
            for name in w.disk.list(&folder)? {
                if !names.contains(&name) {
                    w.disk.remove(&folder.join(name), true)?;
                }
            }
            Ok(Vec::new())
        };
        Ok(Box::new(Through {
            world: self.clone(),
            name: "take out",
            data: Vec::new(),
            to: None,
            turn: Box::new(turn),
        }))
    }
    fn starts(&self, program: &Path) -> Done {
        self.long(format!("start {}", program.display()), |w| {
            match w.disk.text(program) {
                Some(text) if !text.is_empty() && !text.contains("broken") => Ok(()),
                _ => Err(Fault::failed("it doesn't start")),
            }
        })
    }
    fn version_of(&self, program: &Path) -> Done<String> {
        self.long(format!("version of {}", program.display()), |w| {
            let text = w.disk.text(program).unwrap_or_default();
            // A made-up program is its own version: "moose-host 0.20.0".
            let version = text.trim().strip_prefix("moose-host ").map(str::to_string);
            version.ok_or_else(|| Fault::failed(format!("{} doesn't start", program.display())))
        })
    }
    fn own(&self) -> Done<PathBuf> {
        Ok("/root/moose-host".into())
    }
    fn become_program(&self, program: &Path, args: &[String], lock: Box<dyn Held>) -> Fault {
        let took = self.step(format!("become {}", program.display()), |w| {
            secret_free(w, &args.join(" "), "an argument");
            if !w.disk.is_there(program) {
                return Err(Fault::new(
                    Kind::Gone,
                    format!("{} isn't there", program.display()),
                ));
            }
            w.handed = Some(crate::places::Places::default().lock());
            w.dead = true;
            Ok(())
        });
        drop(lock);
        match took {
            Ok(()) => resume_unwind(Box::new(BecameAnother(
                program.to_path_buf(),
                args.to_vec(),
            ))),
            Err(fault) => fault,
        }
    }
}

fn unpacked(world: &mut super::World, folder: &Path, tar: &[u8]) -> Done {
    let damaged = || Fault::damaged("The tar isn't whole");
    let mut rest = tar
        .strip_prefix(b"made-up tar\n".as_slice())
        .ok_or_else(damaged)?;
    let now = world.now;
    loop {
        let line = |rest: &mut &[u8]| {
            let end = rest
                .iter()
                .position(|byte| *byte == b'\n')
                .ok_or_else(damaged)?;
            let text = String::from_utf8_lossy(&rest[..end]).into_owned();
            *rest = &rest[end + 1..];
            Ok::<String, Fault>(text)
        };
        let name = line(&mut rest)?;
        if name == "end" && rest.is_empty() {
            return Ok(());
        }
        let length = line(&mut rest)?;
        let path: PathBuf = folder.join(&name);
        if Path::new(&name).is_absolute() || name.split('/').any(|part| part == "..") {
            return Err(Fault::failed("The tar reaches out of its folder"));
        }
        if length == "folder" {
            match world.disk.make_folder(&path, Access::SECRET, now) {
                Err(fault) if !fault.is(Kind::There) => return Err(fault),
                _ => continue,
            }
        }
        let length: usize = length.parse().map_err(|_| damaged())?;
        let data = rest.get(..length).ok_or_else(damaged)?;
        rest = &rest[length..];
        world.disk.remove(&path, false)?;
        let file = world.disk.create(&path, Access::SECRET, now)?;
        world.disk.write(file, data, now)?;
    }
}
