//! Who owns an account once one of its devices is in a thief's hands: every
//! order of events up to a size, tried out over a small copy of the rules for
//! the account's steps.
//!
//! A person has the device P1 and may get P2. T was theirs and is the
//! thief's, who may add T2. A friend's app watches. Two kinds of server: an
//! honest one that may be put back to an older state once, and one in the
//! thief's hands, which shows anybody any row of steps ever signed, keeps
//! steps to itself and gives the thief all it stores. There the password may
//! be weak: with the account code that goes with it, the thief finds it.
//! Time is one step: seven days pass.
//!
//! What the search can't show: faults in the cryptography, in an app or in
//! timing. Left out, as each only takes something away from what is searched:
//! a person who loses all devices (signing in anew is there without it), and
//! a new device's name or kind.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

use rules::{Account, Rules, Step, Way};

#[path = "ways_model/real.rs"]
mod real;

/// The place of a step in the search's [`Tree`]: it stands for the whole row
/// of steps that ends there.
type Node = u32;
const NONE: Node = Node::MAX;

const P1: u8 = 0;
const P2: u8 = 1;
const T: u8 = 2;
const T2: u8 = 3;
/// A device nobody has seen, for asking whether the person gets back in.
const FRESH: u8 = 4;
const PERSON: u8 = 1 << P1 | 1 << P2;
const THIEF: u8 = 1 << T | 1 << T2;
const DEVICES: [&str; 5] = ["P1", "P2", "T", "T2", "a fresh device"];

/// The rules themselves, with a device as a bit and a key as the step that
/// brought it.
mod rules {
    use super::Node;

    /// Each rule, and whether it holds.
    #[derive(Clone, Copy, Debug)]
    pub struct Rules {
        /// A device is added only with its own consent.
        pub consent: bool,
        /// Removing another device needs a way's signature as well.
        pub second: bool,
        /// Removing another device brings a new password and new secrets.
        pub renewal: bool,
        /// Of two rows that part, one may take the other's place.
        pub exception: bool,
        /// ... wherever after the parting its renewal stands, not only first.
        pub anywhere: bool,
        /// ... and only a renewal decides, not any step a way has signed.
        pub renewal_decides: bool,
        /// A renewal brings a new account code.
        pub new_code: bool,
        /// A recovery key that the password brought counts after seven days.
        pub seven_days: bool,
        /// Nobody takes a step dated ahead of their clock.
        pub clock: bool,
        /// A recovery key stops waiting when the device that brought it goes.
        pub leaving_ends_wait: bool,
        /// A way can end the wait and take nobody off.
        pub stop: bool,
        /// A device that was let in waits for the row that lets it in.
        pub head: bool,
        /// A way's proof counts at one place in one row of steps.
        pub proof_place: bool,
        /// At each renewal the person takes off what isn't theirs.
        pub look: bool,
        /// Giving the community away needs a way's signature.
        pub grave: bool,
    }

    pub const ALL: Rules = Rules {
        consent: true,
        second: true,
        renewal: true,
        exception: true,
        anywhere: true,
        renewal_decides: true,
        new_code: true,
        seven_days: true,
        clock: true,
        leaving_ends_wait: true,
        stop: true,
        head: true,
        proof_place: true,
        look: true,
        grave: true,
    };

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum Way {
        None,
        Password,
        Recovery,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct Step {
        pub signer: u8,
        pub way: Way,
        pub add: u8,
        pub remove: u8,
        /// A new password and new secrets.
        pub renew: bool,
        /// A new recovery key.
        pub recovery: bool,
        pub stop: bool,
        /// Dated after the seven days.
        pub late: bool,
        /// The password key isn't new but the one this step had brought.
        pub copy: Node,
    }

    /// A recovery key that waits: the step that brought it, by which device,
    /// and whether that was after the seven days already.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Waiting {
        pub key: Node,
        pub by: u8,
        pub late: bool,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Account {
        pub listed: u8,
        pub used: u8,
        pub late: bool,
        pub password: Node,
        pub recovery: Node,
        pub waiting: Option<Waiting>,
    }

    impl Account {
        /// The recovery key that counts for what is signed early or late.
        pub fn recovery_at(&self, late: bool) -> Node {
            match self.waiting {
                Some(w) if late && !w.late => w.key,
                _ => self.recovery,
            }
        }
    }

    /// The account after `s`, which brings its keys as `me`.
    pub fn apply(rules: &Rules, before: &Account, s: &Step, me: Node) -> Option<Account> {
        let mut a = *before;
        if a.late && !s.late {
            return None;
        }
        a.late = s.late;
        if a.recovery_at(s.late) != a.recovery {
            a.recovery = a.recovery_at(s.late);
            a.waiting = None;
        }
        let signer = 1 << s.signer;
        let adds_itself = s.add == signer && s.way != Way::None;
        if a.listed & signer == 0 && !adds_itself {
            return None;
        }
        if s.add & a.used != 0 || s.remove & !a.listed != 0 {
            return None;
        }
        if s.remove == signer {
            if s.add != 0 || s.renew || s.recovery || s.stop {
                return None;
            }
        } else {
            let others = s.remove != 0;
            if s.remove & signer != 0 {
                return None;
            }
            let needs_way = others && rules.second || s.recovery || s.stop || s.renew && !others;
            if needs_way && s.way == Way::None {
                return None;
            }
            if (others && rules.renewal || s.recovery || s.stop) && !s.renew {
                return None;
            }
            if !others && !s.renew && s.add == 0 {
                return None;
            }
        }
        a.listed = (a.listed | s.add) & !s.remove;
        a.used |= s.add;
        if s.stop {
            if !rules.stop || a.waiting.is_none() {
                return None;
            }
            a.waiting = None;
        }
        if let Some(w) = a.waiting
            && rules.leaving_ends_wait
            && s.remove >> w.by & 1 == 1
        {
            a.waiting = None;
        }
        if s.renew {
            a.password = if s.copy == super::NONE { me } else { s.copy };
        }
        if s.recovery {
            if s.way == Way::Recovery || !rules.seven_days {
                a.recovery = me;
                a.waiting = None;
            } else if a.waiting.is_some() {
                return None;
            } else {
                a.waiting = Some(Waiting {
                    key: me,
                    by: s.signer,
                    late: s.late,
                });
            }
        }
        Some(a)
    }

    /// Whether a step decides between two rows that part.
    pub fn decides(rules: &Rules, s: &Step) -> bool {
        match rules.renewal_decides && rules.renewal {
            true => s.renew,
            false => s.way != Way::None,
        }
    }

    /// Whether who holds one row takes another that parts from it. `held` and
    /// `offered` count the steps after the parting that decide.
    pub fn other_wins(rules: &Rules, held: u32, offered: u32, offered_first: bool) -> bool {
        rules.exception && held == 0 && offered > 0 && (rules.anywhere || offered_first)
    }
}

/// Whoever keeps the accounts that the steps make: the small rules here, or
/// the real ones.
trait Keeper {
    fn begin() -> Self;
    /// The account after `step` on `parent`, kept as `me` where the step
    /// counts.
    fn step(&mut self, rules: &Rules, parent: Node, step: &Step, me: Node) -> Option<Account>;
    /// Whether who holds the row `held` takes `offered`, by the small rules
    /// `expected`.
    fn takes(&mut self, held: &[Node], offered: &[Node], expected: bool) -> bool;
}

const FIRST: Account = Account {
    listed: 1 << P1 | 1 << T,
    used: 1 << P1 | 1 << T,
    late: false,
    password: 0,
    recovery: 0,
    waiting: None,
};

struct Small(Vec<Account>);

impl Keeper for Small {
    fn begin() -> Self {
        Self(vec![FIRST])
    }

    fn step(&mut self, rules: &Rules, parent: Node, step: &Step, me: Node) -> Option<Account> {
        let account = rules::apply(rules, &self.0[parent as usize], step, me)?;
        self.0.push(account);
        Some(account)
    }

    fn takes(&mut self, _: &[Node], _: &[Node], expected: bool) -> bool {
        expected
    }
}

/// What a search is about.
#[derive(Clone, Copy, Debug)]
struct Run {
    rules: Rules,
    /// The server is the thief's.
    root: bool,
    /// The password can be found by who has the server and the code.
    weak: bool,
    /// The person has the recovery key of the beginning.
    has_recovery: bool,
    /// A friend's app watches as well. It does nothing that P1 doesn't do too,
    /// so a search without it is smaller and finds nearly the same.
    friend: bool,
    /// The longest row of steps after the first one; with root, how many
    /// steps there are in all rows together.
    steps: usize,
    /// Ends at a state the rules allow and nobody likes: two rows that were
    /// both renewed after they parted, and no longer join.
    seek_parted: bool,
}

const HONEST: Run = Run {
    rules: rules::ALL,
    root: false,
    weak: false,
    has_recovery: true,
    friend: true,
    steps: 4,
    seek_parted: false,
};

/// A step that was signed, and what follows from it for everybody.
struct Signed {
    parent: Node,
    depth: u32,
    step: Step,
    account: Account,
    /// How many steps of the row decide between two rows.
    deciding: u32,
    /// The person renewed the account in this row, and no thief was left.
    cleaned: bool,
    /// The thief opens the vault key, and knows the account code, as of here.
    vault: bool,
    code: bool,
    /// What may never be, and is.
    wrong: Option<&'static str>,
}

struct Tree<K> {
    run: Run,
    keeper: K,
    signed: Vec<Signed>,
    /// By the step before: none where the rules refuse the step.
    known: HashMap<(Node, Step), Option<Node>>,
    /// Which of two rows is kept, where they part.
    taken: HashMap<(Node, Node), bool>,
}

impl<K: Keeper> Tree<K> {
    fn new(run: Run) -> Self {
        let step = Step {
            signer: P1,
            way: Way::None,
            add: FIRST.listed,
            remove: 0,
            renew: true,
            recovery: true,
            stop: false,
            late: false,
            copy: NONE,
        };
        let first = Signed {
            parent: NONE,
            depth: 0,
            step,
            account: FIRST,
            deciding: 0,
            cleaned: false,
            vault: true,
            code: true,
            wrong: None,
        };
        let mut tree = Self {
            run,
            keeper: K::begin(),
            signed: vec![first],
            known: HashMap::new(),
            taken: HashMap::new(),
        };
        tree.signed[0].wrong = tree.owner(0);
        tree
    }

    fn at(&self, n: Node) -> &Signed {
        &self.signed[n as usize]
    }

    fn thief_made(&self, n: Node) -> bool {
        n != 0 && 1 << self.at(n).step.signer & THIEF != 0
    }

    /// Whether the thief has the way that counts at `n`.
    fn thief_has(&self, n: Node, way: Way, late: bool) -> bool {
        let account = &self.at(n).account;
        match way {
            Way::None => false,
            Way::Password => {
                let key = account.password;
                self.thief_made(key) || self.run.root && self.run.weak && self.at(key).code
            }
            Way::Recovery => self.thief_made(account.recovery_at(late)),
        }
    }

    fn person_has(&self, n: Node, way: Way, late: bool) -> bool {
        let account = &self.at(n).account;
        match way {
            Way::None => false,
            Way::Password => !self.thief_made(account.password),
            Way::Recovery => match account.recovery_at(late) {
                0 => self.run.has_recovery,
                key => !self.thief_made(key),
            },
        }
    }

    /// Whether the thief can give the person's community away.
    fn owner(&self, n: Node) -> Option<&'static str> {
        let signed = self.at(n);
        let listed = signed.account.listed & THIEF != 0;
        let late = signed.account.late;
        let way = !self.run.rules.grave
            || self.thief_has(n, Way::Password, late)
            || self.thief_has(n, Way::Recovery, late);
        (listed && way && !(self.run.root && self.run.weak)).then_some("6: the thief owns")
    }

    /// The row after `step` on `parent`, if the rules allow it.
    fn sign(&mut self, parent: Node, step: Step) -> Option<Node> {
        if let Some(known) = self.known.get(&(parent, step)) {
            return *known;
        }
        let me = self.signed.len() as Node;
        let made = self.keeper.step(&self.run.rules, parent, &step, me);
        self.known.insert((parent, step), made.map(|_| me));
        let account = made?;
        let by_thief = 1 << step.signer & THIEF != 0;
        let before = self.at(parent);
        let left = account.listed & THIEF != 0;
        let thiefs = |key| key == me && by_thief || key != me && self.thief_made(key);
        let waiting = account.waiting.is_some_and(|w| thiefs(w.key));
        // Who can open what the step seals, or has it from before.
        let vault = if step.renew {
            by_thief || left || thiefs(account.recovery) || self.run.root && waiting
        } else {
            before.vault || left
        };
        let code = match step.renew && self.run.rules.new_code {
            true => vault,
            false => before.code || vault,
        };
        let clean = !by_thief
            && (step.renew || step.remove & THIEF != 0)
            && !(left || thiefs(account.recovery));
        let found = self.run.root && self.run.weak && code;
        let robbed = by_thief && step.remove & PERSON != 0 && {
            let way = self.thief_has(parent, Way::Password, step.late);
            !way && !self.thief_has(parent, Way::Recovery, step.late)
        };
        let wrong = if clean && vault {
            Some("3: the thief opens what was made without them")
        } else if clean && step.renew && found {
            Some("5: the thief has a password made without them")
        } else if robbed {
            Some("9: the thief took off a device of the person's")
        } else {
            None
        };
        self.signed.push(Signed {
            parent,
            depth: before.depth + 1,
            step,
            account,
            deciding: before.deciding + u32::from(rules::decides(&self.run.rules, &step)),
            cleaned: before.cleaned || clean,
            vault,
            code,
            wrong,
        });
        if wrong.is_none() {
            self.signed[me as usize].wrong = self.owner(me).or_else(|| self.shut_out(me));
        }
        Some(me)
    }

    /// With an honest server the recovery key alone must always be enough to
    /// have the account back.
    fn shut_out(&self, n: Node) -> Option<&'static str> {
        if self.run.root || !self.run.has_recovery {
            return None;
        }
        let account = &self.at(n).account;
        let back = Step {
            signer: FRESH,
            way: Way::Recovery,
            add: 1 << FRESH,
            remove: account.listed,
            renew: true,
            recovery: false,
            stop: false,
            late: account.late,
            copy: NONE,
        };
        let has = self.person_has(n, Way::Recovery, account.late);
        let after = rules::apply(&self.run.rules, account, &back, NONE - 1);
        let back = has && after.is_some_and(|a| a.listed == 1 << FRESH);
        (!back).then_some("8: the recovery key doesn't bring the account back")
    }

    /// The row's step that stands at `depth`.
    fn up(&self, mut n: Node, depth: u32) -> Node {
        while self.at(n).depth > depth {
            n = self.at(n).parent;
        }
        n
    }

    /// The last step that both rows have.
    fn parting(&self, one: Node, other: Node) -> Node {
        let mut depth = self.at(one).depth.min(self.at(other).depth);
        while self.up(one, depth) != self.up(other, depth) {
            depth -= 1;
        }
        self.up(one, depth)
    }

    fn both_renewed(&self, one: Node, other: Node) -> bool {
        let common = self.at(self.parting(one, other)).deciding;
        self.at(one).deciding > common && self.at(other).deciding > common
    }

    fn holds(&self, row: Node, step: Node) -> bool {
        self.at(row).depth >= self.at(step).depth && self.up(row, self.at(step).depth) == step
    }

    fn row(&self, mut n: Node) -> Vec<Node> {
        let mut row = vec![n];
        while n != 0 {
            n = self.at(n).parent;
            row.push(n);
        }
        row.reverse();
        row
    }

    /// Whether who holds `held` takes `offered` in its place.
    fn takes(&mut self, held: Node, offered: Node) -> bool {
        if held == offered {
            return false;
        }
        if let Some(taken) = self.taken.get(&(held, offered)) {
            return *taken;
        }
        let taken = if self.holds(offered, held) {
            true
        } else if self.holds(held, offered) {
            false
        } else {
            let last = self.at(self.parting(held, offered));
            let common = last.deciding;
            let first = &self.at(self.up(offered, last.depth + 1)).step;
            rules::other_wins(
                &self.run.rules,
                self.at(held).deciding - common,
                self.at(offered).deciding - common,
                rules::decides(&self.run.rules, first),
            )
        };
        let (h, o) = (self.row(held), self.row(offered));
        let taken = self.keeper.takes(&h, &o, taken);
        self.taken.insert((held, offered), taken);
        taken
    }
}

/// Everything that can differ from one moment to the next.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct World([u32; 10]);

/// How many steps a server in the thief's hands collects at most.
const MADE: usize = 5;
/// The row each of them holds. P2 may hold none yet, and P1 none any more.
const AT_P1: usize = MADE;
const AT_P2: usize = MADE + 1;
const AT_FRIEND: usize = MADE + 2;
const AT_SERVER: usize = MADE + 3;
const FLAGS: usize = MADE + 4;
const LATE: u32 = 1;
const RESTORED: u32 = 2;
/// P2 was let in by the step it names, and hasn't seen a row yet.
const P2_WAITS: u32 = 4;
/// Shifted by who it is: they know that the person took the thief off.
const KNOWS: u32 = 8;

impl World {
    fn is(&self, flag: u32) -> bool {
        self.0[FLAGS] & flag != 0
    }

    fn with(mut self, flag: u32) -> Self {
        self.0[FLAGS] |= flag;
        self
    }

    fn holding(mut self, who: usize, row: Node) -> Self {
        self.0[who] = row;
        self
    }

    fn knows(&self, who: usize) -> bool {
        self.is(KNOWS << (who - AT_P1))
    }

    /// The steps there are, after the first.
    fn made(&self) -> &[Node] {
        let end = self.0[..MADE].iter().position(|n| *n == NONE);
        &self.0[..end.unwrap_or(MADE)]
    }

    /// With one more step there, if there may be one more.
    fn making(mut self, n: Node, most: usize) -> Option<Self> {
        if self.made().contains(&n) {
            return Some(self);
        }
        let count = self.made().len();
        if count == most.min(MADE) {
            return None;
        }
        self.0[count] = n;
        self.0[..=count].sort_unstable();
        Some(self)
    }
}

/// Fast for the few words of a [`World`]; nobody chooses them to collide.
#[derive(Default)]
struct Mix(u64);

impl Hasher for Mix {
    fn write(&mut self, bytes: &[u8]) {
        for word in bytes.chunks(8) {
            let mut eight = [0; 8];
            eight[..word.len()].copy_from_slice(word);
            self.write_u64(u64::from_le_bytes(eight));
        }
    }

    fn write_usize(&mut self, _: usize) {}

    fn write_u64(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }
}

/// What happened: in words, by whom, and the row it was about.
type Act = (&'static str, usize, Node);

struct Next {
    world: World,
    act: Act,
    wrong: Option<&'static str>,
}

struct Search<K> {
    tree: Tree<K>,
    run: Run,
    next: Vec<Next>,
}

struct Outcome {
    states: usize,
    rows: usize,
    seconds: f32,
    /// More states were left when `most` was reached.
    cut: bool,
    /// What went wrong, and the way there.
    found: Option<String>,
}

fn search<K: Keeper>(run: Run, most: usize) -> Outcome {
    let began = std::time::Instant::now();
    let mut s = Search {
        tree: Tree::<K>::new(run),
        run,
        next: vec![],
    };
    let mut first = World([NONE; 10]);
    first.0[FLAGS] = 0;
    let first = first.holding(AT_P1, 0).holding(AT_SERVER, 0);
    let first = first.holding(AT_FRIEND, if run.friend { 0 } else { NONE });
    let mut seen: HashSet<World, BuildHasherDefault<Mix>> = HashSet::default();
    seen.insert(first);
    let mut all: Vec<(World, usize, Act)> = vec![(first, 0, ("Begin", 0, 0))];
    let mut found = s.tree.at(0).wrong.map(|w| format!("{w}, from the start"));
    let mut at = 0;
    'search: while found.is_none() && at < all.len() && all.len() < most {
        let world = all[at].0;
        s.expand(&world);
        for Next { world, act, wrong } in std::mem::take(&mut s.next) {
            let wrong = wrong.or(match act.2 {
                NONE => None,
                row => s.tree.at(row).wrong,
            });
            if let Some(wrong) = wrong {
                found = Some(s.tell(wrong, &all, at, act));
                break 'search;
            }
            if seen.insert(world) {
                all.push((world, at, act));
            }
        }
        at += 1;
    }
    Outcome {
        states: all.len(),
        rows: s.tree.signed.len(),
        seconds: began.elapsed().as_secs_f32(),
        cut: found.is_none() && at < all.len(),
        found,
    }
}

impl<K: Keeper> Search<K> {
    fn tell(&self, wrong: &str, all: &[(World, usize, Act)], mut at: usize, last: Act) -> String {
        let mut acts = vec![last];
        while at != 0 {
            acts.push(all[at].2);
            at = all[at].1;
        }
        acts.reverse();
        let mut told = String::from(wrong);
        for (what, who, row) in acts {
            let who = match who {
                AT_P1 => "P1",
                AT_P2 => "P2",
                AT_FRIEND => "friend",
                AT_SERVER => "server",
                _ => "thief",
            };
            told += &format!(" | {who} {what}");
            if row != NONE {
                told += &format!(" [{}]", self.words(row));
            }
        }
        told
    }

    fn words(&self, row: Node) -> String {
        let devices = |set: u8| {
            let named = (0..5).filter(|d| set >> d & 1 == 1);
            named
                .map(|d| DEVICES[d as usize])
                .collect::<Vec<_>>()
                .join("+")
        };
        let mut words = vec!["first".to_owned()];
        for n in self.tree.row(row).into_iter().skip(1) {
            let s = &self.tree.at(n).step;
            let mut said = DEVICES[usize::from(s.signer)].to_owned();
            for (holds, text) in [
                (s.way == Way::Password, "&password".to_owned()),
                (s.way == Way::Recovery, "&recovery".to_owned()),
                (s.add != 0, format!(" adds {}", devices(s.add))),
                (s.remove != 0, format!(" removes {}", devices(s.remove))),
                (s.renew, " renews".to_owned()),
                (s.copy != NONE, " with a copied password".to_owned()),
                (s.recovery, " new recovery".to_owned()),
                (s.stop, " stops".to_owned()),
                (s.late, " late".to_owned()),
            ] {
                if holds {
                    said += &text;
                }
            }
            words.push(said);
        }
        words.join("; ")
    }

    fn note(&mut self, world: World, what: &'static str, who: usize, row: Node) {
        self.next.push(Next {
            world,
            act: (what, who, row),
            wrong: None,
        });
    }

    /// `who` holds `row` from now on.
    fn view(&mut self, world: World, what: &'static str, who: usize, row: Node) -> World {
        let signed = self.tree.at(row);
        let mut world = world.holding(who, row);
        if signed.cleaned {
            world = world.with(KNOWS << (who - AT_P1));
        }
        let account = &signed.account;
        let key = account.recovery;
        let brought = self.tree.at(key).step;
        let early = key != 0 && brought.way == Way::Password && (brought.late || !world.is(LATE));
        let wrong = if world.knows(who) && account.listed & THIEF != 0 {
            Some("1, 2: who knows of the removal follows the thief")
        } else if early {
            Some("7: a recovery key counts before its seven days")
        } else {
            None
        };
        self.next.push(Next {
            world,
            act: (what, who, row),
            wrong,
        });
        world
    }

    /// Whether the row is dated ahead of everybody's clock.
    fn ahead(&self, world: &World, row: Node) -> bool {
        self.run.rules.clock && self.tree.at(row).account.late && !world.is(LATE)
    }

    fn expand(&mut self, w: &World) {
        if !w.is(LATE) {
            self.note(w.with(LATE), "sees seven days pass", AT_FRIEND, NONE);
        }
        if self.run.root {
            self.expand_root(w);
        } else {
            self.expand_honest(w);
        }
    }

    fn expand_root(&mut self, w: &World) {
        let rows: Vec<Node> = [0].into_iter().chain(w.made().iter().copied()).collect();
        for who in [AT_P1, AT_P2, AT_FRIEND] {
            let held = w.0[who];
            if held == NONE {
                continue;
            }
            for &row in &rows {
                if self.ahead(w, row) {
                    continue;
                }
                if who == AT_P2 && w.is(P2_WAITS) {
                    self.first_row(w, held, row);
                } else if self.tree.takes(held, row) {
                    self.view(*w, "is shown", who, row);
                }
            }
        }
        let most = self.run.steps;
        for who in [AT_P1, AT_P2] {
            for (step, what) in self.by_person(w, who) {
                let Some(row) = self.tree.sign(w.0[who], step) else {
                    continue;
                };
                let Some(made) = w.making(row, most) else {
                    continue;
                };
                self.signed_by_person(made, what, who, row, &step);
                if step.remove != 1 << (who - AT_P1) && step.add & 1 << P2 == 0 {
                    // The server says that it didn't take the step.
                    self.note(made, "signs in vain", who, row);
                }
            }
        }
        if w.0[AT_P2] == NONE {
            for &row in &rows {
                for step in self.by_new_device(w, row) {
                    let Some(made) = self.tree.sign(row, step).and_then(|n| {
                        let world = w.making(n, most)?;
                        Some((world, n))
                    }) else {
                        continue;
                    };
                    self.signs_in(made.0, row, made.1);
                }
            }
        }
        for &row in &rows {
            for step in self.by_thief(w, row) {
                if let Some(n) = self.tree.sign(row, step)
                    && let Some(world) = w.making(n, most)
                {
                    self.thief_signed(w, world, n, &step);
                }
            }
        }
    }

    fn expand_honest(&mut self, w: &World) {
        let server = w.0[AT_SERVER];
        for who in [AT_P1, AT_P2, AT_FRIEND] {
            let held = w.0[who];
            if held == NONE {
                continue;
            }
            if who == AT_P2 && w.is(P2_WAITS) {
                self.first_row(w, held, server);
                continue;
            }
            if held == server {
                continue;
            }
            // Each gives the other what it lacks.
            let after = match self.tree.takes(server, held) {
                true => held,
                false => server,
            };
            let world = w.holding(AT_SERVER, after);
            let world = match self.tree.takes(held, after) {
                true => self.view(world, "connects and is given", who, after),
                false => {
                    self.note(world, "connects and gives", who, held);
                    world
                }
            };
            let thief = self.tree.at(after).account.listed & THIEF != 0;
            let last = self.next.last_mut().expect("just noted");
            if world.knows(who) && thief {
                last.wrong = Some("4: the server lets the thief in after who knew came back");
            }
            if self.run.seek_parted && self.tree.both_renewed(after, world.0[who]) {
                last.wrong = Some("two rows stay apart");
            }
        }
        let most = self.run.steps as u32;
        if !w.is(RESTORED) {
            for depth in 0..self.tree.at(server).depth {
                let older = self.tree.up(server, depth);
                let world = w.holding(AT_SERVER, older).with(RESTORED);
                self.note(world, "is put back to", AT_SERVER, older);
            }
        }
        if self.tree.at(server).depth == most {
            return;
        }
        for who in [AT_P1, AT_P2] {
            if w.0[who] != server || who == AT_P2 && w.is(P2_WAITS) {
                continue;
            }
            for (step, what) in self.by_person(w, who) {
                if let Some(row) = self.tree.sign(server, step) {
                    let world = w.holding(AT_SERVER, row);
                    self.signed_by_person(world, what, who, row, &step);
                }
            }
        }
        if w.0[AT_P2] == NONE {
            for step in self.by_new_device(w, server) {
                if let Some(row) = self.tree.sign(server, step) {
                    self.signs_in(w.holding(AT_SERVER, row), server, row);
                }
            }
        }
        for step in self.by_thief(w, server) {
            if let Some(row) = self.tree.sign(server, step) {
                self.thief_signed(w, w.holding(AT_SERVER, row), row, &step);
            }
        }
    }

    /// P2, which the last step of `told` let in, is shown its first row.
    fn first_row(&mut self, w: &World, told: Node, row: Node) {
        let signed = self.tree.at(row);
        if signed.account.listed & 1 << P2 == 0
            || self.run.rules.head && !self.tree.holds(row, told)
        {
            return;
        }
        let mut world = *w;
        world.0[FLAGS] &= !P2_WAITS;
        if self.tree.at(told).cleaned {
            world = world.with(KNOWS << (AT_P2 - AT_P1));
        }
        self.view(world, "was let in and is shown", AT_P2, row);
    }

    /// What the person may do on a device they have.
    fn by_person(&self, w: &World, who: usize) -> Vec<(Step, &'static str)> {
        let row = w.0[who];
        let device = (who - AT_P1) as u8;
        if row == NONE || who == AT_P2 && w.is(P2_WAITS) {
            return vec![];
        }
        let account = self.tree.at(row).account;
        if account.listed & 1 << device == 0 {
            return vec![];
        }
        let late = w.is(LATE);
        let step = Step {
            signer: device,
            way: Way::None,
            add: 0,
            remove: 0,
            renew: false,
            recovery: false,
            stop: false,
            late,
            copy: NONE,
        };
        let mut steps = vec![];
        if w.0[AT_P2] == NONE {
            let add = 1 << P2;
            steps.push((Step { add, ..step }, "lets P2 in"));
        }
        if who == AT_P1 {
            let remove = 1 << P1;
            steps.push((Step { remove, ..step }, "signs out"));
        }
        for way in [Way::Password, Way::Recovery] {
            if !self.tree.person_has(row, way, late) {
                continue;
            }
            let theirs = account.listed & THIEF;
            let mut removed = vec![theirs];
            if theirs != 0 && !self.run.rules.look {
                removed.push(0);
            }
            for remove in removed {
                for recovery in [false, true] {
                    if recovery && way == Way::Password && self.run.has_recovery {
                        continue;
                    }
                    for stop in [false, true] {
                        if stop && account.waiting.is_none() {
                            continue;
                        }
                        let step = Step {
                            way,
                            remove,
                            recovery,
                            stop,
                            // Without the rule a removal is only that.
                            renew: self.run.rules.renewal || remove == 0 || recovery || stop,
                            ..step
                        };
                        steps.push((step, "renews"));
                    }
                }
            }
        }
        steps
    }

    fn signed_by_person(
        &mut self,
        world: World,
        what: &'static str,
        who: usize,
        row: Node,
        step: &Step,
    ) {
        let device = (who - AT_P1) as u8;
        if step.remove == 1 << device {
            self.note(world.holding(who, NONE), what, who, row);
            return;
        }
        let mut world = world;
        if step.add & 1 << P2 != 0 {
            world = world.holding(AT_P2, row).with(P2_WAITS);
        }
        self.view(world, what, who, row);
    }

    /// How the person signs in on P2 with a way, where `row` is what the
    /// server shows. They try every password they had, as an old one still
    /// opens a server that was put back.
    fn by_new_device(&self, w: &World, row: Node) -> Vec<Step> {
        if self.ahead(w, row) {
            return vec![];
        }
        let late = w.is(LATE);
        let account = self.tree.at(row).account;
        let step = Step {
            signer: P2,
            way: Way::Password,
            add: 1 << P2,
            remove: 0,
            renew: false,
            recovery: false,
            stop: false,
            late,
            copy: NONE,
        };
        let mut steps = vec![];
        if self.tree.person_has(row, Way::Password, late) {
            steps.push(step);
        }
        if self.tree.person_has(row, Way::Recovery, late) {
            steps.push(Step {
                way: Way::Recovery,
                remove: account.listed & THIEF,
                renew: true,
                ..step
            });
        }
        steps
    }

    /// P2 signed itself in on `shown`.
    fn signs_in(&mut self, world: World, shown: Node, row: Node) {
        // A password made when the thief was off says that they are.
        let password = self.tree.at(shown).account.password;
        let by_password = self.tree.at(row).step.way == Way::Password;
        let told = by_password && self.tree.at(password).cleaned;
        let world = match told {
            true => world.with(KNOWS << (AT_P2 - AT_P1)),
            false => world,
        };
        self.view(world, "signs in", AT_P2, row);
    }

    /// Every step the thief can sign on `row`.
    fn by_thief(&self, w: &World, row: Node) -> Vec<Step> {
        let account = self.tree.at(row).account;
        let rules = &self.run.rules;
        let mut steps = vec![];
        let dates: &[bool] = match (w.is(LATE), rules.clock) {
            (true, _) => &[true],
            (false, true) => &[false],
            (false, false) => &[false, true],
        };
        for &late in dates {
            let ways: Vec<Way> = [Way::Password, Way::Recovery]
                .into_iter()
                .filter(|way| self.tree.thief_has(row, *way, late))
                .collect();
            for signer in [T, T2] {
                let step = Step {
                    signer,
                    way: Way::None,
                    add: 0,
                    remove: 0,
                    renew: false,
                    recovery: false,
                    stop: false,
                    late,
                    copy: NONE,
                };
                let listed = account.listed >> signer & 1 == 1;
                let fresh = account.used >> signer & 1 == 0;
                if listed {
                    for add in [1 << T2, 1 << P2] {
                        if account.used & add == 0 {
                            steps.push(Step { add, ..step });
                        }
                    }
                    let remove = 1 << signer;
                    steps.push(Step { remove, ..step });
                    if !rules.second && account.listed & PERSON != 0 {
                        steps.push(Step {
                            remove: account.listed & PERSON,
                            renew: true,
                            ..step
                        });
                    }
                }
                if !listed && !fresh {
                    continue;
                }
                let add = if listed { 0 } else { 1 << signer };
                for &way in &ways {
                    let step = Step { way, add, ..step };
                    if !listed {
                        steps.push(step);
                    }
                    for (remove, recovery) in [
                        (0, false),
                        (0, true),
                        (account.listed & PERSON, false),
                        (account.listed & PERSON, true),
                    ] {
                        let step = Step {
                            remove,
                            recovery,
                            renew: true,
                            ..step
                        };
                        steps.push(step);
                        if rules.proof_place {
                            continue;
                        }
                        // The public half and its proof stand in another row.
                        for &other in w.made() {
                            let seen = self.tree.at(other);
                            if seen.step.renew
                                && seen.step.copy == NONE
                                && !self.tree.thief_made(other)
                            {
                                steps.push(Step {
                                    copy: other,
                                    ..step
                                });
                            }
                        }
                    }
                }
            }
        }
        steps
    }

    fn thief_signed(&mut self, before: &World, world: World, row: Node, step: &Step) {
        // P2 consents when it asks to be let in, and the consent is seen.
        let unasked = step.add & 1 << P2 != 0 && before.0[AT_P2] == NONE;
        if unasked && self.run.rules.consent {
            return;
        }
        self.next.push(Next {
            world,
            act: ("signs", 0, row),
            wrong: unasked.then_some("10: a device is listed that never asked for it"),
        });
    }
}

/// The kinds of server and person a rule may matter for.
fn runs(rules: Rules, honest: usize, root: usize) -> Vec<Run> {
    let mut runs = vec![];
    for has_recovery in [true, false] {
        let run = Run {
            rules,
            has_recovery,
            ..HONEST
        };
        runs.push(Run {
            steps: honest,
            ..run
        });
        for weak in [false, true] {
            runs.push(Run {
                root: true,
                weak,
                steps: root,
                ..run
            });
        }
    }
    runs
}

/// What goes wrong in the smallest search where anything does.
fn counterexample(rules: Rules, seek_parted: bool) -> Option<String> {
    (1..=3).find_map(|steps| {
        let mut all = alone(runs(rules, steps, steps));
        all.find_map(|run| search::<Small>(Run { seek_parted, ..run }, 60_000).found)
    })
}

/// Searches all there is.
fn holds<K: Keeper>(runs: impl IntoIterator<Item = Run>, at_least: usize) {
    for run in runs {
        let out = search::<K>(run, usize::MAX);
        let size = format!("{} states, {} rows", out.states, out.rows);
        println!("{size} in {:.1} s: {run:?}", out.seconds);
        assert_eq!(out.found, None, "{run:?}");
        assert!(!out.cut && out.states >= at_least, "only {size}");
    }
}

/// Without the friend.
fn alone(runs: impl IntoIterator<Item = Run>) -> impl Iterator<Item = Run> {
    runs.into_iter().map(|run| Run {
        friend: false,
        ..run
    })
}

fn honest(steps: usize) -> impl Iterator<Item = Run> {
    (runs(rules::ALL, steps, 0).into_iter()).filter(|run| !run.root)
}

fn with_root(steps: usize, weak: bool) -> impl Iterator<Item = Run> {
    let all = runs(rules::ALL, 0, steps).into_iter();
    all.filter(move |run| run.root && run.weak == weak)
}

#[test]
fn ways_model_with_a_server_put_back() {
    holds::<Small>(honest(2).chain(alone(honest(3))), 40_000);
}

#[test]
fn ways_model_with_a_server_of_the_thiefs() {
    holds::<Small>(with_root(3, false), 60_000);
}

fn with_a_weak_password(has_recovery: bool) {
    let all = with_root(2, true).chain(alone(with_root(3, true)));
    let all = all.filter(|run| run.has_recovery == has_recovery);
    holds::<Small>(all, 10_000);
}

#[test]
fn ways_model_with_root_and_a_password_found() {
    with_a_weak_password(true);
}

#[test]
fn ways_model_with_root_a_password_found_and_the_recovery_key_lost() {
    with_a_weak_password(false);
}

/// A minute or two, and some 2 GB.
#[test]
#[ignore = "takes minutes: cargo test --release -p moose-identity --test ways_model -- --ignored"]
fn ways_model_at_length() {
    holds::<Small>(with_root(3, true), 500_000);
    holds::<Small>(honest(3), 1_000_000);
    holds::<Small>(alone(honest(4)), 1_000_000);
}

/// Each rule is there for something: without it the search finds how the
/// thief, or nobody, ends up with what they shouldn't.
#[test]
fn ways_model_each_rule_is_needed() {
    type Off = fn(&mut Rules);
    let all: [(&str, &str, Off); 14] = [
        ("10", "consent", |r| r.consent = false),
        ("9", "second", |r| r.second = false),
        ("3", "renewal", |r| r.renewal = false),
        ("4", "exception", |r| r.exception = false),
        ("4", "anywhere", |r| r.anywhere = false),
        ("4", "renewal_decides", |r| r.renewal_decides = false),
        ("5", "new_code", |r| r.new_code = false),
        ("7", "seven_days", |r| r.seven_days = false),
        ("7", "clock", |r| r.clock = false),
        ("3", "leaving_ends_wait", |r| r.leaving_ends_wait = false),
        ("1, 2", "head", |r| r.head = false),
        ("1, 2", "proof_place", |r| r.proof_place = false),
        ("4", "look", |r| r.look = false),
        ("6", "grave", |r| r.grave = false),
    ];
    for (wrong, name, off) in all {
        let mut rules = rules::ALL;
        off(&mut rules);
        let found = counterexample(rules, false).unwrap_or_default();
        println!("Without {name}: {found}");
        assert!(found.starts_with(&format!("{wrong}: ")), "{name}: {found}");
    }
}

/// Stopping a recovery key that waits is there for a person who changed their
/// mind. Against a thief it isn't needed: the removal of the device that
/// brought the key stops it, and so does another by the old recovery key.
#[test]
fn ways_model_needs_no_stop() {
    let mut rules = rules::ALL;
    rules.stop = false;
    assert_eq!(counterexample(rules, false), None);
}

/// Known and allowed: after a restore two devices may both renew before they
/// hear of each other. Each row is free of the thief, but they don't join.
#[test]
fn ways_model_two_renewals_stay_apart() {
    let found = counterexample(rules::ALL, true).expect("there is such a way");
    println!("{found}");
    assert!(found.starts_with("two rows stay apart"), "{found}");
}
