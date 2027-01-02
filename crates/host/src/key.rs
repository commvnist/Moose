//! The key that opens backups. It is made here, shown once and not kept: the
//! server has its public half, with which it encrypts and can't open.
//!
//! What seals a backup comes from the secret half too ([`Seal`]). It is worked
//! out while that is at hand, and kept for root alone. Anybody who knows the
//! public half can make a backup that opens; only who has the key, or this
//! server, can make one whose seal is right. So a backup that was changed or
//! slipped in where the copies are is seen.

use crate::{
    backup,
    fault::{Done, Fault, Kind},
    machine::{Access, Machine, Secret},
    output::{Exit, Talk, Trouble},
    pipe::{Bucket, Sum, hex},
    state::{self, Store, locks},
    time::Moment,
    words::{self, Source},
};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

const PURPOSE: &[u8] = b"moose backup seal 1";
/// Of a key that is typed or comes from a script.
const LONGEST: usize = 10_000;

/// Makes and checks the seal over a backup's manifest. It is a secret.
#[derive(Clone)]
pub struct Seal(Zeroizing<[u8; 32]>);

impl Seal {
    fn of(secret: &Secret) -> Seal {
        let mut key = Zeroizing::new([0; 32]);
        Hkdf::<Sha256>::new(None, secret.as_bytes())
            .expand(PURPOSE, &mut *key)
            .expect("32 bytes are not too many");
        Seal(key)
    }
    fn mac(&self, data: &[u8]) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&*self.0).expect("a key of any length");
        mac.update(data);
        mac
    }
    /// The seal over `data`, in hex.
    pub fn over(&self, data: &[u8]) -> String {
        hex(&self.mac(data).finalize().into_bytes())
    }
    pub fn is_over(&self, data: &[u8], seal: &str) -> bool {
        unhex(seal).is_some_and(|seal| self.mac(data).verify_slice(&seal).is_ok())
    }
}

fn unhex(text: &str) -> Option<Zeroizing<Vec<u8>>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()
        .map(Zeroizing::new)
}

/// Eight letters by which people and backups name a key.
fn id_of(public: &str) -> String {
    Sum::of(public.as_bytes()).sha256[..8].to_string()
}

/// A whole key, for as long as somebody typed it in.
pub struct Opener {
    pub secret: Secret,
    pub public: String,
    pub id: String,
    pub seal: Seal,
}

impl Opener {
    /// Of a key as it was typed, or of a file with one in it. `Refused` if it
    /// holds none.
    pub fn of(machine: &Machine, typed: &str) -> Done<Opener> {
        let typed = typed.lines().map(str::trim).find(|line| {
            line.get(..15)
                .is_some_and(|start| start.eq_ignore_ascii_case("AGE-SECRET-KEY-"))
        });
        // In small letters it is the same key, and has to give the same seal.
        let secret = typed
            .map(|key| Secret::new(key.to_ascii_uppercase()))
            .ok_or_else(|| Fault::new(Kind::Refused, "That isn't a key that opens backups"))?;
        let public = machine.programs.public_half(&secret)?;
        Ok(Opener {
            id: id_of(&public),
            seal: Seal::of(&secret),
            public,
            secret,
        })
    }
    /// The seal of the backups this key opens.
    pub fn seal_of(&self, id: &str) -> Option<&Seal> {
        (id == self.id).then_some(&self.seal)
    }
}

/// What this server keeps of its key.
pub struct Keeper {
    pub public: String,
    pub id: String,
    /// When it was set here.
    pub made: Moment,
    pub seal: Seal,
    /// The seals of the keys before it, for the backups that are theirs.
    older: Vec<(String, Seal)>,
}

impl Keeper {
    pub fn seal_of(&self, id: &str) -> Option<&Seal> {
        if id == self.id {
            return Some(&self.seal);
        }
        self.older
            .iter()
            .find(|(older, _)| older == id)
            .map(|(_, seal)| seal)
    }
    /// For people: "of 1 Jan 2027 at 14:03 UTC, id 4f21a0c3"
    pub fn words(&self) -> String {
        format!("of {}, id {}", self.made.words(), self.id)
    }

    fn text(&self) -> Secret {
        let mut text = Zeroizing::new(String::with_capacity(8_000 + 100 * self.older.len()));
        *text += &format!("made {}\npublic {}\n", self.made.iso(), self.public);
        for (id, seal) in [(&self.id, &self.seal)]
            .into_iter()
            .chain(self.older.iter().map(|(id, seal)| (id, seal)))
        {
            let seal = Zeroizing::new(hex(&*seal.0));
            for part in ["seal ", id, " ", &seal, "\n"] {
                text.push_str(part);
            }
        }
        let sum = Sum::of(text.as_bytes()).sha256;
        *text += &format!("sum {sum}\n");
        text
    }

    fn parse(text: &str) -> Option<Keeper> {
        let (body, sum) = text.strip_suffix('\n')?.rsplit_once("\nsum ")?;
        if Sum::of(format!("{body}\n").as_bytes()).sha256 != sum {
            return None;
        }
        let mut lines = body.lines();
        let made = Moment::from_iso(lines.next()?.strip_prefix("made ")?)?;
        let public = lines.next()?.strip_prefix("public ")?.to_string();
        let mut seals = lines.map(|line| {
            let (id, seal) = line.strip_prefix("seal ")?.split_once(' ')?;
            let seal: [u8; 32] = unhex(seal)?[..].try_into().ok()?;
            Some((id.to_string(), Seal(Zeroizing::new(seal))))
        });
        let (id, seal) = seals.next()??;
        Some(Keeper {
            id: (id == id_of(&public)).then_some(id)?,
            public,
            made,
            seal,
            older: seals.collect::<Option<_>>()?,
        })
    }
}

/// `Gone` if no key was set, `Damaged` if what is kept of it isn't whole.
/// Either way no backup is made: never a readable one.
pub fn read(machine: &Machine) -> Done<Keeper> {
    let path = machine.places.backup_key();
    let text = machine.read_text(&path, 1 << 20)?.ok_or_else(|| {
        Fault::new(
            Kind::Gone,
            "There is no key for backups, so none can be made. To make one: sudo moose backup-key",
        )
    })?;
    Keeper::parse(&text).ok_or_else(|| {
        Fault::damaged(format!(
            "{} is damaged, so no backup can be made. To make a new key: sudo moose backup-key new",
            path.display()
        ))
    })
}

/// From here on backups are for this key. What seals those before it stays.
/// Whoever calls it has the lock on changes.
pub fn set(machine: &Machine, opener: &Opener) -> Done<Keeper> {
    let before = match read(machine) {
        Ok(before) if before.id == opener.id => return Ok(before),
        Ok(before) => Some(before),
        Err(fault) if matches!(fault.kind, Kind::Gone | Kind::Damaged) => None,
        Err(fault) => return Err(fault),
    };
    let mut older = Vec::new();
    if let Some(before) = before {
        older = before.older;
        older.retain(|(id, _)| *id != opener.id);
        older.insert(0, (before.id, before.seal));
    }
    let keeper = Keeper {
        public: opener.public.clone(),
        id: opener.id.clone(),
        made: machine.clock.now(),
        seal: opener.seal.clone(),
        older,
    };
    let path = machine.places.backup_key();
    machine.put(&path, keeper.text().as_bytes(), Access::SECRET)?;
    Ok(keeper)
}

/// A key from a file, or from stdin.
pub fn given(machine: &Machine, from: &Source) -> Done<Opener> {
    let text = match from {
        Source::File(path) => Zeroizing::new(machine.files.read(path, LONGEST as u64)?),
        Source::Dash => {
            let bucket = Bucket::new(LONGEST);
            machine.terminal.input(&mut bucket.clone())?;
            bucket.take()
        }
    };
    Opener::of(
        machine,
        std::str::from_utf8(&text).map_err(|_| Fault::failed("That isn't text"))?,
    )
}

/// Makes a key, shows it, and has it pasted back: a key that nobody saved would
/// make backups that nobody opens. It is in use only after [`set`].
pub fn make(machine: &Machine, talk: &Talk) -> Done<Opener> {
    if !machine.terminal.is_there() {
        return Err(Fault::failed(
            "This shows a key and asks for it back, so it needs a terminal",
        ));
    }
    let new = machine.programs.new_key()?;
    talk.say(
        "This is the key that opens your backups. It is shown once, and this machine\n\
         doesn't keep it:\n",
    );
    machine.terminal.show(&new.secret);
    talk.say(
        "\nSave it in your password manager or write it down, and not only on this\n\
         machine. Whoever loses it can't open the backups, and nobody can help with that.\n",
    );
    ask(
        machine,
        talk,
        "Once it is saved, paste it here:",
        "That isn't the key that was shown.",
        &|opener| opener.secret.eq_ignore_ascii_case(&new.secret),
    )
}

/// Asks for a key until `fits` is content, three times at most.
pub fn ask(
    machine: &Machine,
    talk: &Talk,
    question: &str,
    wrong: &str,
    fits: &dyn Fn(&Opener) -> bool,
) -> Done<Opener> {
    for _ in 0..3 {
        let Some(typed) = machine.terminal.ask_secret(question)? else {
            return Err(Fault::failed("No key was given"));
        };
        match Opener::of(machine, &typed) {
            Ok(opener) if fits(&opener) => return Ok(opener),
            Err(fault) if !fault.is(Kind::Refused) => return Err(fault),
            _ => talk.wrong(wrong),
        }
    }
    Err(Fault::new(Kind::Refused, "That wasn't the key"))
}

/// `backup-key`, `backup-key check` and `backup-key new`.
pub fn command(machine: &Machine, what: &words::Key) -> Exit {
    let talk = Talk::new(machine);
    let done = state::read(machine).and_then(|_| match what {
        words::Key::Check => check(machine, &talk),
        words::Key::New => renew(machine, &talk),
        words::Key::Show => match read(machine) {
            Ok(keeper) => {
                talk.say(&format!("Backups are for the key {}.", keeper.words()));
                talk.say("To see whether you have it: sudo moose backup-key check");
                talk.say("If somebody else may have it: sudo moose backup-key new");
                Ok(())
            }
            Err(fault) if fault.is(Kind::Gone) => renew(machine, &talk),
            Err(fault) => Err(fault),
        },
    });
    match done {
        Ok(()) => Exit::Done,
        Err(fault) => talk.trouble(&Trouble::as_before(fault.what)),
    }
}

fn check(machine: &Machine, talk: &Talk) -> Done {
    let keeper = read(machine)?;
    let newest = backup::all(machine, &keeper)?.whole.pop();
    let Some(newest) = newest else {
        return Err(Fault::new(
            Kind::Gone,
            "There is no backup yet to try a key on. To make one: sudo moose backup",
        ));
    };
    let opener = ask(
        machine,
        talk,
        "The key that opens your backups:",
        &format!("That isn't the key with the id {}.", newest.manifest.key),
        &|opener| opener.id == newest.manifest.key,
    )?;
    talk.say("Opening the newest backup with it");
    backup::opens(machine, &newest, &opener)?;
    talk.say(&format!(
        "That key opens the newest backup, of {}.",
        newest.manifest.made.words()
    ));
    Ok(())
}

fn renew(machine: &Machine, talk: &Talk) -> Done {
    // Nobody waits for the lock while somebody saves a key.
    let opener = make(machine, talk)?;
    let lock = locks::take(
        machine,
        locks::Which::Changes,
        "a new key for backups",
        locks::PATIENCE,
        &mut |who| talk.say(&format!("Waiting for {who}")),
    )?;
    let mut store = Store::open(machine, &lock)?;
    let keeper = set(machine, &opener)?;
    talk.say(&format!("Backups are for the key {} now.", keeper.words()));
    if !keeper.older.is_empty() {
        talk.say("Those made before open with the key of then only.");
    }
    talk.say("Backing up the database and members' files");
    let taken = backup::take(machine, &mut store, backup::Depth::Through)
        .map_err(|fault| fault.during("The new key is set, but the first backup for it failed"))?;
    talk.say(&taken.words());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::made_up::{MadeUp, PASTE};

    #[test]
    fn a_seal_is_of_its_key_and_its_data_alone() {
        let machine = MadeUp::new().machine();
        let opener = Opener::of(&machine, " AGE-SECRET-KEY-PQ-1ABC \n").unwrap();
        let seal = opener.seal.over(b"data");
        assert!(opener.seal.is_over(b"data", &seal) && !opener.seal.is_over(b"date", &seal));
        for wrong in ["", "zz", &seal[1..], &seal[..62], "é"] {
            assert!(!opener.seal.is_over(b"data", wrong), "{wrong}");
        }
        // The same key in small letters, and from a file with more in it.
        let same = Opener::of(&machine, "# made today\nage-secret-key-pq-1abc\n").unwrap();
        assert!(same.seal.is_over(b"data", &seal) && same.id == opener.id);
        let other = Opener::of(&machine, "AGE-SECRET-KEY-PQ-1ABD").unwrap();
        assert!(!other.seal.is_over(b"data", &seal) && other.id != opener.id);
        assert!(Opener::of(&machine, "password").is_err_and(|f| f.is(Kind::Refused)));
        // It is in backups, so how it is made never changes.
        assert_eq!(
            seal,
            "527fb0d8d0e189639aeaeba5f54acf8f29702ca51d7786a644431134fb1d272a"
        );
    }

    #[test]
    fn what_is_kept_of_a_key_is_whole_or_refused() {
        let world = MadeUp::new();
        let machine = world.machine();
        assert!(read(&machine).is_err_and(|f| f.is(Kind::Gone)));
        let keys = ["A", "B", "C", "A"]
            .map(|key| Opener::of(&machine, &format!("AGE-SECRET-KEY-PQ-1{key}")).unwrap());
        for key in &keys {
            set(&machine, key).unwrap();
        }
        let keeper = read(&machine).unwrap();
        assert_eq!(
            (keeper.id.as_str(), keeper.older.len()),
            (keys[0].id.as_str(), 2)
        );
        for key in &keys {
            let seal = keeper.seal_of(&key.id).unwrap();
            assert!(seal.is_over(b"x", &key.seal.over(b"x")));
        }
        assert!(keeper.seal_of("00000000").is_none());
        let path = machine.places.backup_key();
        let whole = machine.files.read(&path, 10_000).unwrap();
        for at in 0..whole.len() {
            let mut data = whole.clone();
            data[at] ^= 1;
            world.with(|w| w.disk.set(&path, &data));
            assert!(
                read(&machine).is_err_and(|f| f.is(Kind::Damaged)),
                "byte {at}"
            );
            world.with(|w| w.disk.set(&path, &whole[..at]));
            assert!(
                read(&machine).is_err_and(|f| f.is(Kind::Damaged)),
                "{at} bytes"
            );
        }
    }

    #[test]
    fn a_key_is_shown_once_and_asked_for() {
        let world = MadeUp::new();
        let machine = world.machine();
        let talk = Talk::new(&machine);
        assert!(make(&machine, &talk).is_err());
        world.with(|w| {
            w.terminal.types = ["nonsense", "AGE-SECRET-KEY-PQ-1OTHER", PASTE]
                .map(String::from)
                .into()
        });
        let opener = make(&machine, &talk).unwrap();
        world.with(|w| {
            assert_eq!(w.terminal.shown.len(), 1);
            assert_eq!(w.terminal.shown[0], *opener.secret);
            assert!(w.terminal.said.join(" ").contains("nobody can help"));
            assert!(!w.disk.ever_held(&opener.secret) && w.leaks.is_empty());
            w.terminal.types = ["a", "b", "c", PASTE].map(String::from).into();
        });
        assert!(make(&machine, &talk).is_err_and(|f| f.is(Kind::Refused)));
        world.with(|w| {
            w.terminal.stdin = b"AGE-SECRET-KEY-PQ-1ABC\n".to_vec();
        });
        assert_eq!(
            *given(&machine, &Source::Dash).unwrap().secret,
            "AGE-SECRET-KEY-PQ-1ABC"
        );
    }
}
