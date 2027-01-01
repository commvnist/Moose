//! Replicas: copies of conversations hosted on other servers, kept here
//! for this server's home accounts among their members, so they read
//! its history here when its hub can't be reached, and for the hub's
//! server network (network.rs) when its log names this server among those
//! keeping copies.
//!
//! A member's app asks its home to keep one (`KeepReplica`, space 0); a
//! network peer lists those its log names this server for. This server
//! copies the conversation as a move does (moves.rs), under the same
//! rules (only for a member, only where a member has an account, or only
//! for a network peer hosting it; within the same bounds), from the hub
//! alone: another member's home could alter what it passed on. Once
//! complete it is served read-only (writes are refused `SPACE_MOVED`), and
//! every process follows the replicas whose lease lapsed: each second it
//! asks each hub how far its spaces got (`/v1/peer/heads`) and pulls what
//! moved, from the hub. It follows the conversation to a hub its log names
//! next, lands it if that hub is this server, and deletes the copy once
//! neither reason holds: kept for members, until the log turns copies on
//! homes off (`ReplicaSet`) or no member is at home here any more; kept
//! for the network, until the log stops naming this server or the hub is
//! no longer a network peer (asked hourly, and whenever the log moves;
//! while the hub can't be reached, only whether this server left).
//! Either way it goes once this server stops keeping replicas
//! (`MOOSE_REPLICAS`).
//!
//! A hub that refuses or doesn't answer is tried again with a growing
//! wait, or the one it names where too much was asked of it, up to 5
//! minutes; the copy is kept, since keeping it through its
//! hub's loss is what it is for. Only one whose stored log is damaged goes
//! once the hub, which alone sends it again, gave no answer on 90 days.
//! No day counts while a process still serves the copy from what it read
//! before the damage. Hubs are asked and read each on their own, and the slow ones share a few places apart (`moves::Visit`), so
//! none holds up the copies from the rest.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use moose_identity::address::Host;
use moose_log::community::Community;
use moose_proto::v1::{self as pb, ErrorCode};
use tokio::sync::Semaphore;
use tokio::task::{JoinError, JoinSet};

use crate::community::Failure;
use crate::doors::Give;
use crate::error::{ApiError, ServerError};
use crate::identity::Session;
use crate::moves::{self, Copied, Copying, Lack, Pace, Source, Stage, Visit};
use crate::peer::{self, PullError};
use crate::{App, failover};

/// How often a copy takes in its members' statuses, once they changed, and
/// how often where they are more than `MANY_STATUSES`, since it takes all.
const STATUSES_EVERY: Duration = Duration::from_secs(30);
const MANY_STATUSES_EVERY: Duration = Duration::from_secs(600);
const MANY_STATUSES: usize = 100;
/// How often each process asks the hubs it follows how far they got.
pub const FOLLOW_EVERY: Duration = Duration::from_secs(1);
/// Copies one process reads back at once that it doesn't follow yet,
/// thousands as the server starts, beside following the others.
const READ_BACK_AT_ONCE: usize = 4;
/// Hubs one process asks at once how far they got, and those of copies
/// charged to one account. A name whose server is gone holds its place until
/// it is given up on, and a thread for as long as looking it up takes.
const ASK_AT_ONCE: usize = 128;
const ASK_OF_ONE: usize = 16;
/// Messages stored at a hub this long ago are in its list of ids for
/// good: a write let past its checks commits within it.
const SETTLE: Duration = Duration::from_secs(10);
/// Replicas one process pulls at once from one hub, and from a slow one.
const FROM_ONE: usize = 4;
const FROM_SLOW: usize = 1;
/// Replicas one process pulls at once of those charged to one account (a
/// member's, or a network peer's), by how their hubs answered: so one
/// person's many names for one slow server hold few places. Those of hubs
/// not proven yet and of the slow are counted apart, and share the slow
/// places.
fn of_one(pace: Pace) -> usize {
    if pace == Pace::Quick { 2 } else { 1 }
}

/// How long a hub that answered slowly counts as slow; it is proven quick
/// again by its next visit after.
const SLOW_FOR: Duration = Duration::from_secs(600);
/// Spaces in one question to a hub.
const HEADS_PAGE: usize = 100;
/// The most bytes of its answer, and the only bound on its rows' groups: at
/// two bytes each that is half a million, 17 MB once read.
const HEADS_BYTES: usize = 1 << 20;

impl peer::Page for pb::PeerHeads {
    const ROWS: usize = HEADS_PAGE;
}
/// The longest wait before a hub that failed is asked again.
const MOST_BACKOFF: Duration = Duration::from_secs(300);
/// How soon after it failed a hub may be asked again once something says it
/// is back, so that nobody's word has this server ask it more often than it
/// asks a hub that answers.
const AGAIN: Duration = Duration::from_secs(2);
const PULL_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the files a replica lacks are tried again, at most, while this
/// server has no room for them, which asks nothing of its hub. Those its hub
/// doesn't give are tried again as often as it is counted.
const FETCH_EVERY: Duration = Duration::from_secs(60);
/// A copy whose stored log is damaged can't be opened by a process that hasn't
/// read it yet, until its hub gives the log again. It is deleted once the hub
/// gave no answer on this many days on which nobody was served it, and the
/// server's own log says so on each of the last ones.
const SILENT_DAYS: i32 = 90;
const WARNED_DAYS: i32 = 14;

/// Answers `KeepReplica`: starts the copy on first asking, and says how
/// far it got.
pub async fn ask(
    app: &Arc<App>,
    session: &Session,
    m: &pb::KeepReplica,
) -> Result<pb::ReplicaState, Failure> {
    if !app.config.replicas {
        return Err(ApiError::new(
            ErrorCode::NotPermitted,
            "This server doesn't keep copies of conversations hosted on other servers.",
        )
        .into());
    }
    let asked = moves::start(app, session, &m.from, m.space, &m.root_hash, true, None).await?;
    let state = match asked.stage {
        Stage::Copying => pb::replica_state::State::Copying,
        Stage::Ready => pb::replica_state::State::Ready,
        Stage::Landed => pb::replica_state::State::Hub,
    };
    Ok(pb::ReplicaState {
        state: state as i32,
        space: asked.id,
    })
}

/// The hubs this process waits for before it asks them again, and whether
/// something said since that one is back: a request it signed, or someone's
/// app asking for a copy from it.
#[derive(Default)]
pub struct Waited(std::sync::Mutex<HashMap<Host, bool>>);

impl Waited {
    /// Notes that `hub` may be back.
    pub fn heard_of(&self, hub: &Host) {
        if let Some(back) = self.0.lock().expect("waited lock").get_mut(hub) {
            *back = true;
        }
    }

    /// Waits for `hubs` from now on; those of the ones before that may be
    /// back.
    fn wait_for(&self, hubs: HashSet<Host>) -> HashSet<Host> {
        let waited = hubs.into_iter().map(|hub| (hub, false)).collect();
        let before = std::mem::replace(&mut *self.0.lock().expect("waited lock"), waited);
        let back = before.into_iter().filter(|(_, back)| *back);
        back.map(|(hub, _)| hub).collect()
    }
}

/// Replicas a move named, landing here, which the follower leaves alone, and
/// the tasks that land them, which end with the follower.
#[derive(Clone, Default)]
struct Landing {
    ids: Arc<std::sync::Mutex<HashSet<u64>>>,
    tasks: Arc<std::sync::Mutex<JoinSet<()>>>,
}

/// A replica this process follows.
struct Followed {
    source: Source,
    copied: Copied,
    /// The account it is charged to, or the network peer whose key that is.
    account: Vec<u8>,
    /// When a pass took messages up to an id: ids up to the newest one
    /// older than `SETTLE` are checked against the hub's list.
    marks: VecDeque<(Instant, u64)>,
    /// Every message the hub listed up to this id is held here.
    checked: u64,
    counted_at: Instant,
    /// When the files it lacks are tried again.
    fetch_at: Instant,
    failures: u32,
    failed_at: Instant,
    retry_at: Option<Instant>,
    /// What the hub said of its statuses when they were last taken in, and
    /// when they may be again.
    statuses: Vec<u8>,
    statuses_at: Instant,
    /// How far the hub said it got when last asked, if it said.
    head: Option<pb::PeerHead>,
    /// Whether it waits for its turn to be pulled (`Hub::due`).
    due: bool,
    /// Whether the hub answered when last asked; unknown until first asked.
    reached: Option<bool>,
    /// The same as stored for failover (`spaces.hub_unreachable_since`), read
    /// each round: another process that had this copy may have written it.
    noted: Option<bool>,
    /// Whether nothing at all answered when it was last asked.
    silent: bool,
}

impl Followed {
    /// Whether the hub holds what this copy doesn't, by its heads.
    fn behind(&self, head: &pb::PeerHead) -> bool {
        self.log_behind(head)
            || self.groups_behind(head)
            || self.messages_behind(head)
            || self.statuses_behind(head)
    }

    fn statuses_behind(&self, head: &pb::PeerHead) -> bool {
        head.statuses != self.statuses && self.statuses_at <= Instant::now()
    }

    /// Whether its log names another hub than the one it follows, or this
    /// server: its copier took the move and stopped before acting on it. Or
    /// it was pointed at the hub of a failover (failover.rs), whose entry it
    /// hasn't read there yet.
    fn elsewhere(&self) -> bool {
        let from = &self.source;
        let hub = self.copied.state.hub.as_ref();
        hub.is_some_and(|h| h.domain != from.from || h.space != from.space)
    }

    fn log_behind(&self, head: &pb::PeerHead) -> bool {
        self.copied.broken
            || self.copied.uncompared
            || self.copied.unasked
            || head.log_head > self.copied.state.head_sequence
    }

    fn messages_behind(&self, head: &pb::PeerHead) -> bool {
        head.messages_through > self.copied.messages_after
    }

    fn groups_behind(&self, head: &pb::PeerHead) -> bool {
        let after = &self.copied.commits_after;
        head.groups
            .iter()
            .any(|g| moves::steps_of(after, g.name) != g.epoch)
            || after
                .keys()
                .any(|name| !head.groups.iter().any(|g| g.name == *name))
    }

    /// The highest id copied by a pass at least `SETTLE` ago, if past the
    /// ids already checked.
    fn settled(&mut self, now: Instant) -> Option<u64> {
        while self.marks.len() > 1 && now.duration_since(self.marks[1].0) >= SETTLE {
            self.marks.pop_front();
        }
        let (at, id) = *self.marks.front()?;
        (now.duration_since(at) >= SETTLE && id > self.checked).then_some(id)
    }

    /// Whether it lacks files that are due another try.
    fn lacks_due(&self) -> bool {
        self.copied.lacks && self.fetch_at <= Instant::now()
    }

    fn failed(&mut self, now: Instant) {
        self.failures = self.failures.saturating_add(1);
        let wait = Duration::from_secs(1 << self.failures.min(9)).min(MOST_BACKOFF);
        self.failed_at = now;
        self.retry_at = Some(now + wait);
    }

    /// Its hub gives no more for now: left alone for as long as it says.
    fn later(&mut self, wait: Duration) {
        self.failures = self.failures.max(1);
        let wait = wait.clamp(FOLLOW_EVERY, MOST_BACKOFF);
        self.retry_at = Some(Instant::now() + wait);
    }

    /// Its hub may be back: asked again soon, whatever the wait was, if it
    /// is waited for because it couldn't be reached. One that answered is
    /// not back, and may have too much to do.
    fn again(&mut self) {
        if self.reached != Some(false) {
            return;
        }
        self.retry_at = self.retry_at.map(|at| at.min(self.failed_at + AGAIN));
    }
}

/// A hub replicas here follow.
#[derive(Default)]
struct Hub {
    /// Questions about its heads not answered yet.
    asking: usize,
    /// Replicas being pulled from it, and those whose turn is to come.
    pulling: usize,
    due: VecDeque<u64>,
    slow_since: Option<Instant>,
    files: Option<Arc<Semaphore>>,
}

impl Hub {
    fn slow(&self) -> bool {
        self.slow_since.is_some_and(|at| at.elapsed() < SLOW_FOR)
    }

    /// Notes that hub `name` kept this server waiting for `waited`.
    fn waited(&mut self, app: &App, name: &Host, waited: Duration) {
        if waited < moves::SLOW_AFTER {
            return;
        }
        if !self.slow() {
            tracing::warn!(
                "a server whose conversations are copied here answers slowly; its copies wait for their own places, and the others go on"
            );
        }
        self.slow_since = Some(Instant::now());
        app.copies.prove(name, false);
    }
}

/// What is pulled for one account.
#[derive(Default)]
struct Account {
    pulling: HashMap<Pace, usize>,
    /// The one file of theirs fetched at a time.
    files: Option<Arc<Semaphore>>,
    /// The hubs where one of theirs waits for another to end.
    held_up: HashSet<Host>,
}

/// A replica this process holds the lease of and is to follow, once it is
/// read back from what is stored.
struct Unread {
    source: Source,
    account: Vec<u8>,
    checked: u64,
}

impl Unread {
    async fn read(self, app: &App) -> Result<Followed, Copying> {
        let id = self.source.id;
        let copied = moves::load(app, id).await?;
        let statuses = crate::status::digest(&app.pool, id).await?;
        let now = Instant::now();
        Ok(Followed {
            marks: VecDeque::from([(now, copied.messages_after)]),
            source: self.source,
            copied,
            account: self.account,
            checked: self.checked,
            counted_at: now,
            fetch_at: now,
            failures: 0,
            failed_at: now,
            retry_at: None,
            head: None,
            due: false,
            reached: None,
            noted: None,
            silent: false,
            statuses,
            statuses_at: now,
        })
    }
}

/// What a task of the follower's came to.
enum Done {
    /// A replica read back.
    Read(Result<Box<Followed>, Copying>),
    /// How far the hub said those replicas got, and how long it took.
    Heads(Vec<u64>, Result<pb::PeerHeads, PullError>, Duration),
    /// The replica if it is still followed, and how long its hub kept it
    /// waiting.
    Step(Option<Box<Followed>>, Duration),
}

/// What a task of the follower's is for.
struct Task {
    hub: Host,
    what: What,
}

enum What {
    /// Reads this replica back.
    Reads(u64),
    /// Asks the hub how far its spaces got, counted for this account.
    Asks(Vec<u8>),
    /// Pulls this replica, for the account it is charged to, at this pace.
    Pulls(u64, Vec<u8>, Pace),
}

impl Task {
    /// The replica it has, which isn't among those followed meanwhile.
    fn replica(&self) -> Option<u64> {
        match self.what {
            What::Reads(id) | What::Pulls(id, ..) => Some(id),
            What::Asks(_) => None,
        }
    }
}

/// What this process follows, and what it is doing for it.
struct Follower {
    app: Arc<App>,
    token: [u8; 16],
    landing: Landing,
    followed: HashMap<u64, Followed>,
    /// Those to be read back, in the order of their turns.
    unread: VecDeque<Unread>,
    /// The hubs to be asked how far they got, in the order of their turns,
    /// each with the replicas of one question and the accounts those are
    /// charged to.
    to_ask: VecDeque<Question>,
    hubs: HashMap<Host, Hub>,
    accounts: HashMap<Vec<u8>, Account>,
    work: JoinSet<Done>,
    tasks: HashMap<tokio::task::Id, Task>,
}

/// Follows every complete replica whose lease lapsed or is this process's,
/// every second, for as long as the server runs.
pub async fn follow(app: Arc<App>) {
    let mut follower = Follower {
        app,
        token: crate::random_bytes(),
        landing: Landing::default(),
        followed: HashMap::new(),
        unread: VecDeque::new(),
        to_ask: VecDeque::new(),
        hubs: HashMap::new(),
        accounts: HashMap::new(),
        work: JoinSet::new(),
        tasks: HashMap::new(),
    };
    let mut tick = tokio::time::interval(FOLLOW_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let failing = crate::health::Outage::default();
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let claimed = follower.claim().await;
                if failing.now(claimed.is_err())
                    && let Err(e) = claimed
                {
                    tracing::warn!(error = %e, "following replicas failed; retrying each second");
                }
            }
            Some(done) = follower.work.join_next_with_id() => follower.done(done).await,
        }
    }
}

impl Follower {
    /// Takes each replica's lease, and asks each hub not asked already how
    /// far it got.
    async fn claim(&mut self) -> Result<(), ServerError> {
        let app = self.app.clone();
        let app = &app;
        let token = self.token;
        let busy: HashSet<u64> = self.tasks.values().filter_map(Task::replica).collect();
        let followed = &mut self.followed;
        // Takes those whose lease lapsed, renews its own once a third of the
        // lease has passed, and reads the rest of its own as they are.
        // Its hub asked lately whether the copy is complete, as it does
        // before it takes a move here: nobody can write until that lands.
        type Row = (i64, String, i64, i64, Vec<u8>, bool, bool);
        let claimed: Vec<Row> = sqlx::query_as(
            "WITH taken AS (
                 UPDATE spaces SET copier = $1, progress_at = now()
                 WHERE replica AND NOT landed AND copied_at IS NOT NULL
                   AND (progress_at IS NULL
                        OR progress_at < now() - make_interval(
                               secs => CASE WHEN copier = $1 THEN $2 / 3 ELSE $2 END))
                 RETURNING id, moved_from, moved_space, replica_checked, creator, ready_at,
                           hub_unreachable_since)
             SELECT id, moved_from, moved_space, replica_checked, creator,
                    coalesce(ready_at > now() - make_interval(secs => $3), false),
                    hub_unreachable_since IS NULL FROM taken
             UNION
             SELECT id, moved_from, moved_space, replica_checked, creator,
                    coalesce(ready_at > now() - make_interval(secs => $3), false),
                    hub_unreachable_since IS NULL FROM spaces
             WHERE replica AND NOT landed AND copied_at IS NOT NULL AND copier = $1",
        )
        .bind(token.as_slice())
        .bind(f64::from(moves::LEASE_SECONDS))
        .bind(app.config.move_answer_window.as_secs_f64())
        .fetch_all(&app.pool)
        .await?;
        // One landing here is no longer followed.
        let claimed: Vec<_> = {
            let landing = self.landing.ids.lock().expect("landing lock");
            claimed
                .into_iter()
                .filter(|c| !landing.contains(&(c.0 as u64)))
                .collect()
        };
        let mut unread = Vec::new();
        let ids: BTreeSet<u64> = claimed.iter().map(|c| c.0 as u64).collect();
        // Another process took over one whose lease lapsed here.
        followed.retain(|id, _| ids.contains(id));
        for (id, from, space, checked, account, moving, noted) in claimed {
            let id = id as u64;
            let Ok(from) = Host::parse(&from) else {
                tracing::error!(space = id, "a replica follows a bad domain; left alone");
                continue;
            };
            if let Some(f) = followed.get_mut(&id) {
                // A member may have taken a visitor's over.
                f.account = account;
                f.noted = Some(noted);
                // A failover elsewhere pointed the copy at its new hub
                // (failover.rs).
                if f.source.from != from || f.source.space != space as u64 {
                    f.source = f.source.at(from, space as u64);
                    f.copied.unasked = true;
                    f.reached = None;
                    f.retry_at = None;
                }
                if moving {
                    f.again();
                }
                continue;
            }
            if busy.contains(&id) {
                continue;
            }
            let source = Source {
                id,
                from,
                space: space as u64,
                copier: token,
                replica: true,
                grant: None,
                visit: None,
            };
            unread.push(Unread {
                source,
                account,
                checked: checked as u64,
            });
        }
        self.read_in_turns(unread);
        // Those whose stored log says that the conversation moved here, the
        // process that took the move having stopped or failed before it
        // landed: whatever their hub answers now, and with replicas off too,
        // since this server is the hub.
        for (_, f) in self.followed.extract_if(|_, f| f.copied.named()) {
            land(app, &self.landing, f);
        }
        if !app.config.replicas {
            for (_, f) in self.followed.drain() {
                tracing::info!(
                    space = f.source.id,
                    "replicas are off here; a replica is deleted"
                );
                moves::drop_copy(app, &f.source).await;
            }
            return Ok(());
        }

        let from: HashSet<&Host> = self.followed.values().map(|f| &f.source.from).collect();
        self.hubs.retain(|name, hub| {
            hub.asking > 0 || hub.pulling > 0 || hub.slow() || from.contains(name)
        });

        // What each hub holds now, asked once for up to 100 of its spaces.
        let waiting = self.followed.values().filter(|f| f.retry_at.is_some());
        let back = app
            .copies
            .awaited()
            .wait_for(waiting.map(|f| f.source.from.clone()).collect());
        for f in self.followed.values_mut() {
            if back.contains(&f.source.from) {
                f.again();
            }
        }
        let now = Instant::now();
        let mut by_hub: HashMap<Host, Vec<(u64, Vec<u8>)>> = HashMap::new();
        for (id, f) in self.followed.iter() {
            if f.retry_at.is_none_or(|at| at <= now) {
                let theirs = by_hub.entry(f.source.from.clone()).or_default();
                theirs.push((*id, f.account.clone()));
            }
        }
        by_hub.retain(|name, _| self.hubs.get(name).is_none_or(|hub| hub.asking == 0));
        // What waited is as it is now: from that hub still, due, and charged to
        // whom it is.
        let mut waiting = std::mem::take(&mut self.to_ask);
        waiting.retain_mut(|(name, page, accounts)| {
            let due = |id: &u64| {
                let theirs = self.followed.get(id).filter(|f| f.source.from == *name);
                theirs.filter(|f| f.retry_at.is_none_or(|at| at <= now))
            };
            page.retain(|id| due(id).is_some());
            *accounts = page
                .iter()
                .filter_map(|id| Some(due(id)?.account.clone()))
                .collect();
            !page.is_empty()
        });
        self.to_ask = questions(waiting, by_hub, self.asking());
        self.ask_next();
        Ok(())
    }

    /// How many questions are out for each account.
    fn asking(&self) -> HashMap<Vec<u8>, usize> {
        let mut asking = HashMap::new();
        for task in self.tasks.values() {
            if let What::Asks(account) = &task.what {
                *asking.entry(account.clone()).or_default() += 1;
            }
        }
        asking
    }

    /// Asks the hubs whose turn it is: the first that one of the accounts its
    /// copies are charged to has a place for, so that one person's many names
    /// for nothing take none from others.
    fn ask_next(&mut self) {
        let mut asking = self.asking();
        let mut places = ASK_AT_ONCE.saturating_sub(asking.values().sum());
        let mut wait = VecDeque::new();
        while let Some((name, mut page, accounts)) = self.to_ask.pop_front() {
            let free = fewest(&accounts, &asking).filter(|(_, n)| places > 0 && *n < ASK_OF_ONE);
            let Some((account, _)) = free else {
                wait.push_back((name, page, accounts));
                if places == 0 {
                    break;
                }
                continue;
            };
            // One taken up otherwise since isn't asked about.
            let theirs = |id: &u64| self.followed.get(id).filter(|f| f.source.from == name);
            page.retain(|id| theirs(id).is_some());
            if page.is_empty() {
                continue;
            }
            let spaces: Vec<String> = page
                .iter()
                .filter_map(|id| Some(theirs(id)?.source.space.to_string()))
                .collect();
            let path = format!("/v1/peer/heads?spaces={}", spaces.join(","));
            *asking.entry(account.clone()).or_default() += 1;
            places -= 1;
            self.hubs.entry(name.clone()).or_default().asking += 1;
            let (app, to) = (self.app.clone(), name.clone());
            let task = self.work.spawn(async move {
                let asked = Instant::now();
                let give = Give::IfTold;
                let heads =
                    peer::pull_granted(&app, &to, &path, give, None, PULL_TIMEOUT, HEADS_BYTES)
                        .await;
                Done::Heads(page, heads, asked.elapsed())
            });
            let what = What::Asks(account.clone());
            self.tasks.insert(task.id(), Task { hub: name, what });
        }
        wait.append(&mut self.to_ask);
        self.to_ask = wait;
    }

    /// Has `unread` read back, all that this process is to follow and
    /// doesn't yet. The accounts they are charged to take turns, and so do the
    /// hubs, those with more followed already after the others: thousands of
    /// one person's or from one hub don't hold up the only one of another.
    fn read_in_turns(&mut self, unread: Vec<Unread>) {
        let mut before = Turns::default();
        if !unread.is_empty() {
            for f in self.followed.values() {
                before.next(&f.account, &f.source.from);
            }
            // Those being read or pulled count by their hub alone.
            for task in self.tasks.values().filter(|t| t.replica().is_some()) {
                before.of_hub(&task.hub);
            }
        }
        self.unread = in_turns(unread, before, |next| (&next.account, &next.source.from));
        self.read_next();
    }

    /// Starts reading back those whose turn it is.
    fn read_next(&mut self) {
        let reads = |t: &&Task| matches!(t.what, What::Reads(_));
        for _ in self.tasks.values().filter(reads).count()..READ_BACK_AT_ONCE {
            let Some(next) = self.unread.pop_front() else {
                return;
            };
            let (hub, what) = (next.source.from.clone(), What::Reads(next.source.id));
            let app = self.app.clone();
            let read = async move { Done::Read(next.read(&app).await.map(Box::new)) };
            let task = self.work.spawn(read);
            self.tasks.insert(task.id(), Task { hub, what });
        }
    }

    /// Takes in what a task came to, and starts what is due at its hub.
    async fn done(&mut self, done: Result<(tokio::task::Id, Done), JoinError>) {
        let id = match &done {
            Ok((id, _)) => *id,
            Err(e) => e.id(),
        };
        let Some(task) = self.tasks.remove(&id) else {
            return;
        };
        let replica = task.replica();
        let Task { hub: name, what } = task;
        if let What::Reads(id) = what {
            match done {
                // Its hub is asked, or it lands, from the next claim on.
                Ok((_, Done::Read(Ok(f)))) => {
                    self.followed.insert(id, *f);
                }
                Ok((_, Done::Read(Err(e)))) => {
                    tracing::error!(error = %e, space = id, "a replica couldn't be read back; trying again in a second");
                }
                Ok(_) => {}
                // The server is ending, and its tasks before this one.
                Err(e) if e.is_cancelled() => {}
                Err(e) => {
                    tracing::error!(error = %e, space = id, "reading a replica back stopped; trying again in a second");
                }
            }
            self.read_next();
            return;
        }
        let app = self.app.clone();
        let hub = self.hubs.entry(name.clone()).or_default();
        // The hubs where something may be due now.
        let mut next = HashSet::from([name.clone()]);
        if let What::Pulls(_, account, pace) = &what {
            hub.pulling -= 1;
            next.extend(self.ended(account, *pace));
        } else {
            hub.asking -= 1;
            self.ask_next();
        }
        let hub = self.hubs.entry(name.clone()).or_default();
        match done {
            Ok((_, Done::Heads(page, heads, waited))) => {
                hub.waited(&app, &name, waited);
                self.heads(&name, &page, heads).await;
            }
            Ok((_, Done::Step(kept, waited))) => {
                hub.waited(&app, &name, waited);
                if let Some(f) = kept {
                    if waited < moves::SLOW_AFTER && f.failures == 0 && !hub.slow() {
                        app.copies.prove(&name, true);
                    }
                    self.followed.insert(f.source.id, *f);
                }
            }
            // The server is ending, and its tasks before this one.
            Err(e) if e.is_cancelled() => {}
            Ok((_, Done::Read(_))) => {}
            // Read back from what is stored, at the next claim.
            Err(e) => {
                tracing::error!(error = %e, space = replica, "following a replica stopped; taken up again in a second");
            }
        }
        for name in next {
            self.pull(&name);
        }
    }

    /// Notes that a pull for `account` at `pace` ended: the hubs where
    /// another of theirs waited for one to.
    fn ended(&mut self, account: &[u8], pace: Pace) -> HashSet<Host> {
        let Some(theirs) = self.accounts.get_mut(account) else {
            return HashSet::new();
        };
        if let Some(n) = theirs.pulling.get_mut(&pace) {
            *n -= 1;
        }
        let held_up = std::mem::take(&mut theirs.held_up);
        if held_up.is_empty() && theirs.pulling.values().all(|n| *n == 0) {
            self.accounts.remove(account);
        }
        held_up
    }

    /// Notes what hub `name` answered about the heads of `ids`, and which
    /// of them are due to be pulled.
    async fn heads(&mut self, name: &Host, ids: &[u64], heads: Result<pb::PeerHeads, PullError>) {
        let now = Instant::now();
        let reached = !matches!(
            heads,
            Err(PullError::Unreachable(_) | PullError::Unreadable(_))
        );
        let mut noted = Vec::new();
        for id in ids {
            // One being pulled, or pointed at another hub since, isn't here.
            let Some(f) = self.followed.get_mut(id).filter(|f| f.source.from == *name) else {
                continue;
            };
            f.silent = matches!(heads, Err(PullError::Unreachable(_)));
            if f.noted != Some(reached) {
                noted.push((*id, f.head.as_ref().map(|h| h.messages_through)));
                f.noted = Some(reached);
            }
            if f.reached != Some(reached) {
                f.reached = Some(reached);
                if reached {
                    // The wait grows anew for what may fail from now on.
                    f.failures = 0;
                }
            }
            let behind = match &heads {
                Ok(h) => {
                    // Left out: its hub doesn't name this server for
                    // it now; a whole pass says why.
                    f.head = h.heads.iter().find(|h| h.space == f.source.space).cloned();
                    f.head.as_ref().is_none_or(|h| f.behind(h))
                }
                Err(e) => {
                    if f.failures == 0 {
                        tracing::info!(error = %e, space = id, "a replica's hub didn't answer; trying again later");
                    }
                    match moves::later(e) {
                        Some(wait) => f.later(wait),
                        None => f.failed(now),
                    }
                    if f.counted_at.elapsed() < self.app.config.recount_every {
                        continue;
                    }
                    // Whether it is still kept is asked again all the same.
                    true
                }
            };
            let wanted = behind
                || f.elsewhere()
                || f.settled(now).is_some()
                || f.counted_at.elapsed() >= self.app.config.recount_every
                || f.lacks_due();
            if wanted && !f.due {
                f.due = true;
                let hub = self.hubs.entry(name.clone()).or_default();
                hub.due.push_back(*id);
            }
        }
        // Only of those this answer was taken in for. What isn't stored after
        // all shows at the next round.
        if !noted.is_empty() {
            failover::note_reachable(&self.app, self.token, name, &noted, reached).await;
        }
    }

    /// Starts pulling what is due from hub `name`, within its places and
    /// those of the accounts it is charged to.
    fn pull(&mut self, name: &Host) {
        let Some(hub) = self.hubs.get_mut(name) else {
            return;
        };
        let (pace, places) = if hub.slow() {
            (Pace::Slow, FROM_SLOW)
        } else if self.app.copies.proven(name) {
            (Pace::Quick, FROM_ONE)
        } else {
            (Pace::New, FROM_SLOW)
        };
        for _ in 0..hub.due.len() {
            if hub.pulling >= places {
                return;
            }
            let Some(id) = hub.due.pop_front() else {
                return;
            };
            let Some(f) = self.followed.get(&id) else {
                continue;
            };
            let account = self.accounts.entry(f.account.clone()).or_default();
            let pulling = account.pulling.entry(pace).or_default();
            if *pulling >= of_one(pace) {
                account.held_up.insert(name.clone());
                hub.due.push_back(id);
                continue;
            }
            *pulling += 1;
            let one = |files: &mut Option<Arc<Semaphore>>| {
                files
                    .get_or_insert_with(|| Arc::new(Semaphore::new(1)))
                    .clone()
            };
            let visit = Visit::new(pace, vec![one(&mut hub.files), one(&mut account.files)]);
            let mut f = self.followed.remove(&id).expect("just found");
            f.due = false;
            f.source.visit = Some(visit.clone());
            let what = What::Pulls(id, f.account.clone(), pace);
            let (app, landing) = (self.app.clone(), self.landing.clone());
            let task = self.work.spawn(async move {
                let kept = step(&app, &landing, f).await;
                Done::Step(kept.map(Box::new), visit.waited())
            });
            hub.pulling += 1;
            let hub = name.clone();
            self.tasks.insert(task.id(), Task { hub, what });
        }
    }
}

/// A hub to ask, about which replicas, and the accounts those are charged to.
type Question = (Host, Vec<u64>, HashSet<Vec<u8>>);

/// What is to be asked, in the order of the turns of accounts that have so
/// many questions out: what is `waiting`, which stays until it is asked, since
/// a hub with thousands of copies has more questions than there are places,
/// and after it what is `due` at each hub besides, with the account of each.
fn questions(
    waiting: VecDeque<Question>,
    due: HashMap<Host, Vec<(u64, Vec<u8>)>>,
    mut out: HashMap<Vec<u8>, usize>,
) -> VecDeque<Question> {
    let mut all = Vec::from(waiting);
    let had: HashSet<u64> = all.iter().flat_map(|(_, page, _)| page).copied().collect();
    for (name, mut theirs) in due {
        theirs.retain(|(id, _)| !had.contains(id));
        for page in theirs.chunks(HEADS_PAGE) {
            let (ids, accounts) = page.iter().cloned().unzip();
            all.push((name.clone(), ids, accounts));
        }
    }
    all.sort_by_cached_key(|(_, _, accounts)| {
        let next = fewest(accounts, &out).map(|(a, n)| (a.clone(), n + 1));
        let (account, turn) = next.expect("each page has a replica");
        out.insert(account, turn);
        turn
    });
    all.into()
}

/// The one of `accounts` with the fewest in `counted`, and how many.
fn fewest<'a>(
    accounts: &'a HashSet<Vec<u8>>,
    counted: &HashMap<Vec<u8>, usize>,
) -> Option<(&'a Vec<u8>, usize)> {
    let each = accounts.iter();
    each.map(|a| (a, counted.get(a).copied().unwrap_or(0)))
        .min_by_key(|(_, n)| *n)
}

/// How many copies each account and each hub had a turn for.
#[derive(Default)]
struct Turns {
    accounts: HashMap<Vec<u8>, usize>,
    hubs: HashMap<Host, usize>,
}

impl Turns {
    /// The next turn of one of `account`'s from `hub`: the later of the two.
    fn next(&mut self, account: &[u8], hub: &Host) -> usize {
        self.of_account(account).max(self.of_hub(hub))
    }

    fn of_account(&mut self, account: &[u8]) -> usize {
        let turn = self.accounts.entry(account.to_vec()).or_default();
        *turn += 1;
        *turn
    }

    fn of_hub(&mut self, hub: &Host) -> usize {
        let turn = self.hubs.entry(hub.clone()).or_default();
        *turn += 1;
        *turn
    }
}

/// `waiting` in the order of their turns, each being of an account and from a
/// hub that had those `before`. A name for a hub costs nothing, so the
/// account counts too; and who has the fewest comes first at each hub.
fn in_turns<T>(
    waiting: Vec<T>,
    mut before: Turns,
    of: impl Fn(&T) -> (&Vec<u8>, &Host),
) -> VecDeque<T> {
    let mut by_account = Turns {
        accounts: before.accounts.clone(),
        ..Default::default()
    };
    let mut turns: Vec<(usize, T)> = waiting
        .into_iter()
        .map(|next| (by_account.of_account(of(&next).0), next))
        .collect();
    turns.sort_by_key(|(turn, _)| *turn);
    for (turn, next) in &mut turns {
        let (account, hub) = of(next);
        *turn = before.next(account, hub);
    }
    turns.sort_by_key(|(turn, _)| *turn);
    turns.into_iter().map(|(_, next)| next).collect()
}

/// Pulls what replica `f` lacks and acts on what its log now says; the
/// replica if it is still followed.
async fn step(app: &Arc<App>, landing: &Landing, mut f: Followed) -> Option<Followed> {
    let id = f.source.id;
    let now = Instant::now();
    // What the hub said moved, unless the copy is counted again first.
    let mut moved = f.head.take();
    let statuses = moved.as_ref().filter(|h| f.statuses_behind(h));
    let statuses = statuses.map(|h| h.statuses.clone());
    let recount = f.counted_at.elapsed() >= app.config.recount_every;
    if f.elsewhere() {
        moved = None;
    }
    if recount {
        moved = None;
        match moves::load(app, id).await {
            Ok(copied) => {
                f.copied = copied;
                f.counted_at = now;
            }
            Err(e) => {
                tracing::warn!(error = %e, space = id, "a replica couldn't be counted again; trying again in a second");
                return Some(f);
            }
        }
    }
    let head = f.copied.state.head_sequence;
    let messages = f.copied.messages_after;
    let broken = f.copied.broken;
    if recount && f.retry_at.is_some_and(|at| at > now) {
        // Its hub isn't asked for more before then, but this server may have
        // left the network, or its members this server.
        return if broken {
            // Read before the damage, it is still served here. Other
            // processes that serve it take the days back (`Spaces::sweep`).
            let served = app.spaces.loaded(id).await.is_some();
            let gone = f.silent && !served && hub_is_gone(app, &f.source).await;
            if gone {
                moves::drop_copy(app, &f.source).await;
            }
            (!gone).then_some(f)
        } else {
            settle(app, landing, f).await
        };
    }
    let pulled = async {
        // Only what the hub said moved, so following a quiet conversation
        // costs the hub one question shared with its others.
        match moved {
            Some(h) => {
                if f.log_behind(&h) {
                    moves::pass_log(app, &f.source, &mut f.copied).await?;
                }
                if f.groups_behind(&h) {
                    moves::pass_groups(app, &f.source, &mut f.copied).await?;
                }
                if f.messages_behind(&h) {
                    moves::pass_messages(app, &f.source, &mut f.copied).await?;
                }
            }
            _ => moves::pass(app, &f.source, &mut f.copied).await?,
        }
        if let Some(statuses) = statuses.filter(|_| !f.elsewhere()) {
            let held = moves::pass_statuses(app, &f.source, &f.copied).await?;
            f.statuses = statuses;
            f.statuses_at = Instant::now()
                + if held > MANY_STATUSES {
                    MANY_STATUSES_EVERY
                } else {
                    STATUSES_EVERY
                };
        }
        if let Some(copied) = f.copied.went_back_to.take() {
            // The hub before listed what was checked since.
            f.checked = f.checked.min(copied);
            f.marks = VecDeque::from([(now, f.copied.messages_after)]);
        }
        if let Some(settled) = f.settled(now) {
            moves::fill_gaps(app, &f.source, &mut f.copied, &mut f.checked, settled).await?;
            // The list ends before it where the newest was deleted there.
            f.checked = settled;
            sqlx::query(
                "UPDATE spaces SET replica_checked = $2 WHERE id = $1 AND NOT landed AND copier = $3",
            )
            .bind(id as i64)
            .bind(settled as i64)
            .bind(f.source.copier.as_slice())
            .execute(&app.pool)
            .await?;
        }
        if f.lacks_due() {
            let began = Instant::now();
            let lack = moves::fetch_lacked(app, &f.source, &mut f.copied).await?;
            let every = app.config.recount_every;
            f.fetch_at = Instant::now()
                + match lack {
                    Some(Lack::There(_)) => every,
                    Some(Lack::Later(wait)) => wait.max(Duration::from_secs(1)).min(every),
                    Some(Lack::Turn) => Duration::ZERO,
                    // Many take long to go through, even for nothing.
                    _ => FETCH_EVERY.min(every).max(began.elapsed() * 20),
                };
        }
        Ok::<_, Copying>(())
    };
    let pulled = pulled.await;
    // A file's turn ended: its places are free, and it goes on the next time.
    if f.source.visit.as_ref().is_some_and(|v| v.went_on_here()) {
        f.fetch_at = Instant::now();
    }
    let read = pulled.is_ok();
    match pulled {
        Ok(()) => {
            f.failures = 0;
            f.retry_at = None;
        }
        Err(Copying::Stopped) => return None,
        Err(Copying::Turn) => {}
        Err(Copying::TooLarge(reason)) => {
            tracing::warn!(
                reason,
                space = id,
                "a replica grew past this server's bounds; deleted"
            );
            moves::keep_refusal(app, &f.source, reason, moves::NETWORK_REFUSAL_KEPT_SECONDS).await;
            moves::drop_copy(app, &f.source).await;
            return None;
        }
        Err(
            e @ (Copying::Unreachable(_)
            | Copying::Refused(_)
            | Copying::Invalid(_)
            | Copying::Unreplayable(_)
            | Copying::Stuck),
        ) => {
            if f.failures == 0 {
                tracing::warn!(error = %e, space = id, "a replica couldn't be brought up to date; kept, and tried again later");
            }
            f.failed(now);
        }
        Err(Copying::Later(wait)) => {
            if f.failures == 0 {
                tracing::info!(
                    ?wait,
                    space = id,
                    "a replica's hub gives no more for now; trying again when it says"
                );
            }
            f.later(wait);
        }
        Err(Copying::Server(e)) => {
            tracing::error!(error = %e, space = id, "a replica couldn't be stored; trying again in a second");
        }
    }
    if broken && !f.copied.broken {
        tracing::info!(
            space = id,
            "a replica's log is whole again; it is served again"
        );
        app.spaces.mended(id);
    }
    if f.copied.messages_after != messages {
        f.marks.push_back((now, f.copied.messages_after));
    }
    // Judged only once whole: until then its state stops where the damage is,
    // and says nothing of who joined after that.
    if f.copied.broken {
        return Some(f);
    }
    // Entries taken before a later pull failed count too: the one that
    // stopped the log naming this server is the last its hub sends here.
    // At each recount, whether it is still kept is asked again as well:
    // this server, or its hub, may have left the network.
    if f.copied.state.head_sequence != head || broken || recount || (read && f.elsewhere()) {
        return settle(app, landing, f).await;
    }
    Some(f)
}

/// Counts today as a day on which the hub of `source`'s damaged copy gave no
/// answer; whether there were enough of them to give it up. Days this server
/// didn't run, or didn't ask, count for nothing.
async fn hub_is_gone(app: &App, source: &Source) -> bool {
    let counted: Result<Option<i32>, _> = sqlx::query_scalar(
        "UPDATE spaces SET
             hub_silent_days = CASE WHEN hub_silent_from = hub_unreachable_since
                                    THEN hub_silent_days + 1 ELSE 1 END,
             hub_silent_from = hub_unreachable_since,
             hub_silent_on = (now() AT TIME ZONE 'UTC')::date
         WHERE id = $1 AND NOT landed AND copier = $2 AND hub_unreachable_since IS NOT NULL
           AND (hub_silent_from IS DISTINCT FROM hub_unreachable_since
                OR hub_silent_on < (now() AT TIME ZONE 'UTC')::date)
         RETURNING hub_silent_days",
    )
    .bind(source.id as i64)
    .bind(source.copier.as_slice())
    .fetch_optional(&app.pool)
    .await;
    let days = match counted {
        Ok(Some(days)) => days,
        // Counted today already.
        Ok(None) => return false,
        Err(e) => {
            tracing::warn!(error = %e, space = source.id, "a day without an answer from a damaged copy's hub couldn't be counted; tried again within the hour");
            return false;
        }
    };
    let left = SILENT_DAYS - days;
    if left < 0 {
        tracing::warn!(
            space = source.id,
            days,
            "a copy of a conversation is deleted: it is damaged, and its server gave no answer all this time"
        );
    } else if left < WARNED_DAYS {
        tracing::warn!(space = source.id, hub = %source.from, days_left = left + 1, "a copy of a conversation here is damaged, and its server doesn't answer. A backup of this server from before the damage has the copy whole. Without that or an answer, the copy is deleted when these days are over");
    }
    left < 0
}

/// What a replica's log, just advanced, asks of it.
enum Next {
    Keep,
    Drop(&'static str),
    /// A move named this copy: it becomes the hub.
    Land,
    /// The conversation moved to another hub, followed from now on.
    Follow(moose_log::community::Hub),
}

/// Acts on what a replica's log now says: copies turned off, no member at
/// home here, or the conversation moved, here or elsewhere. The replica if
/// it is still followed here.
async fn settle(app: &Arc<App>, landing: &Landing, mut f: Followed) -> Option<Followed> {
    let id = f.source.id;
    let next = match next(app, &f).await {
        Ok(next) => next,
        Err(e) => {
            tracing::warn!(error = %e, space = id, "whether a replica is still kept here couldn't be read; asked again next pass");
            Next::Keep
        }
    };
    match next {
        Next::Keep => {}
        Next::Drop(why) => {
            tracing::info!(space = id, why, "a replica is deleted");
            moves::drop_copy(app, &f.source).await;
            return None;
        }
        Next::Land => {
            land(app, landing, f);
            return None;
        }
        Next::Follow(hub) => {
            let moved = sqlx::query(
                "UPDATE spaces SET moved_from = $2, moved_space = $3, hub_unreachable_since = NULL
                 WHERE id = $1 AND NOT landed AND copier = $4",
            )
            .bind(id as i64)
            .bind(hub.domain.to_string())
            .bind(hub.space as i64)
            .bind(f.source.copier.as_slice())
            .execute(&app.pool)
            .await;
            match moved {
                Ok(r) if r.rows_affected() == 0 => return None,
                Ok(_) => {
                    tracing::info!(
                        space = id,
                        "a replica follows its conversation to its new hub"
                    );
                    app.doors.changed();
                    f.source = f.source.at(hub.domain, hub.space);
                    f.copied.unasked = true;
                    f.reached = None;
                    f.noted = None;
                }
                Err(e) => {
                    // Another copy here already follows that hub.
                    tracing::warn!(error = %e, space = id, "a replica couldn't follow its conversation's move; deleted");
                    moves::drop_copy(app, &f.source).await;
                    return None;
                }
            }
        }
    }
    tell_readers(app, id).await;
    Some(f)
}

/// Shows members reading replica `id` the entries it took, here and at the
/// other processes, which would refuse what builds on them until they catch up
/// by themselves.
async fn tell_readers(app: &App, id: u64) {
    app.events.log_advanced(id);
    match app.spaces.get(id).await {
        Ok(Some(service)) => {
            if let Err(e) = service.sync().await {
                tracing::warn!(error = %e, space = id, "a replica's readers here couldn't be told of new entries");
            }
        }
        Ok(None) => {}
        Err(e) => {
            tracing::warn!(error = %e, space = id, "a replica couldn't be loaded to serve it");
        }
    }
}

/// Lands replica `f`, whose log says that the conversation moved here, in a
/// task of its own. One that fails is taken up again by whichever process's
/// follower claims it next, in a second or once its lease lapses.
fn land(app: &Arc<App>, landing: &Landing, mut f: Followed) {
    let id = f.source.id;
    let ids = landing.ids.clone();
    ids.lock().expect("landing lock").insert(id);
    let app = app.clone();
    let mut tasks = landing.tasks.lock().expect("landing tasks lock");
    while tasks.try_join_next().is_some() {}
    tasks.spawn(async move {
        // Members reading it here learn that it moved here, and that it
        // opens for writing in a moment, not to follow it elsewhere.
        tell_readers(&app, id).await;
        let landed = moves::land_named(&app, &f.source, &mut f.copied, f.checked).await;
        match landed {
            Ok(()) | Err(Copying::Stopped) => {}
            Err(Copying::Stuck) => {
                tracing::error!(
                    space = id,
                    "a conversation moved here, but its copy is past what this server takes; kept, closed to writing, and tried again in an hour"
                );
                tokio::time::sleep(Duration::from_secs(moves::KEPT_SECONDS as u64)).await;
            }
            Err(e) => {
                tracing::error!(error = %e, space = id, "a conversation moved here, but opening it failed; trying again");
            }
        }
        ids.lock().expect("landing lock").remove(&id);
    });
}

async fn next(app: &App, f: &Followed) -> Result<Next, sqlx::Error> {
    // Before anything that has a copy deleted: this one is the conversation.
    if f.copied.named() {
        return Ok(Next::Land);
    }
    let state = &f.copied.state;
    // Kept for the hub's network while its log names this server among
    // those keeping copies; a hub that can't be reached now (down, perhaps
    // for good) is no reason to delete it, even one taken off the network's
    // list for that. This server's own leaving is.
    let hub = state.hub.as_ref().map_or(&f.source.from, |h| &h.domain);
    let named = state.replica_servers.contains(&app.config.domain);
    let for_network = named
        && if f.reached == Some(false) {
            app.network.lists(&app.config.domain)
        } else {
            app.network.shares(app, hub).await != crate::network::Shared::No
        };
    if !for_network && let Some(why) = not_kept_at_home(app, state).await? {
        return Ok(Next::Drop(if named {
            "this server and its hub are no longer in one network"
        } else {
            why
        }));
    }
    Ok(match &state.hub {
        Some(hub) if hub.domain == app.config.domain => {
            Next::Drop("the conversation is hosted here under another id")
        }
        Some(hub) if hub.domain != f.source.from || hub.space != f.source.space => {
            Next::Follow(hub.clone())
        }
        _ => Next::Keep,
    })
}

/// Why this server keeps no copy of `state` for its members at home here,
/// if it doesn't.
async fn not_kept_at_home(
    app: &App,
    state: &Community,
) -> Result<Option<&'static str>, sqlx::Error> {
    if !state.replicas_on_homes {
        return Ok(Some("its log turned copies on members' homes off"));
    }
    let members: Vec<&[u8]> = state
        .members
        .keys()
        .map(|k| k.as_bytes().as_slice())
        .collect();
    let at_home: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = ANY($1))",
    )
    .bind(&members)
    .fetch_one(&app.pool)
    .await?;
    if !at_home {
        return Ok(Some("none of its members has an account here any more"));
    }
    // An account outlives its owner's moving home elsewhere: the log, as
    // the hub reads it, decides whether a member is still at home here.
    if !crate::community::names_member_home(state, &app.config.domain) {
        return Ok(Some("its log names no member at home here any more"));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Thousands of one person's, from one hub or from as many names, don't
    /// hold up another's, nor one from the same hub.
    #[test]
    fn accounts_and_hubs_take_turns_whose_copies_are_read_back() {
        type Copy = (Vec<u8>, Host, u64);
        let hub = |name: &str| Host::parse(name).unwrap();
        let copy = |of: u8, name: &str, id: u64| (vec![of], hub(name), id);
        let turns = |waiting: Vec<Copy>, before: &[(u8, &str, usize)]| {
            let mut had = Turns::default();
            for (of, name, n) in before {
                (0..*n).for_each(|_| _ = had.next(&[*of], &hub(name)));
            }
            let turns = in_turns(waiting, had, |(of, hub, _)| (of, hub));
            turns.into_iter().map(|(.., id)| id).collect::<Vec<_>>()
        };
        for names in [false, true] {
            let many = |id: u64| match names {
                true => copy(1, &format!("n{id}.example"), id),
                false => copy(1, "many.example", id),
            };
            let mut waiting: Vec<Copy> = (0..4_000).map(many).collect();
            waiting.push(copy(2, "few.example", 5_000));
            waiting.push(copy(2, "few.example", 5_001));
            waiting.push(copy(3, "one.example", 9_000));
            let first = turns(waiting.clone(), &[]);
            assert_eq!(first[..6], [0, 5_000, 9_000, 1, 5_001, 2]);
            assert_eq!(first.len(), 4_003);
            // Those read already count, or its next would come first each
            // round.
            let next = turns(waiting, &[(1, "many.example", 100)]);
            assert_eq!(next[..4], [5_000, 9_000, 5_001, 0]);
        }
        // At the same hub too, whoever has the fewest comes first.
        let mut waiting: Vec<Copy> = (0..4_000).map(|id| copy(1, "a.example", id)).collect();
        waiting.push(copy(2, "a.example", 5_000));
        assert_eq!(turns(waiting, &[])[..3], [0, 5_000, 1]);
    }

    /// What waits stays, and keeps none of another's at the same hub from
    /// being asked about meanwhile.
    #[test]
    fn a_question_that_waits_holds_up_no_other_copy_from_its_hub() {
        let hub = |name: &str| Host::parse(name).unwrap();
        let mine = |ids: std::ops::Range<u64>| ids.map(|id| (id, vec![1u8]));
        let waiting: Question = (hub("a.example"), (0..100).collect(), [vec![1]].into());
        let mut at_a: Vec<_> = mine(0..100).collect();
        at_a.push((500, vec![2]));
        let due = HashMap::from([
            (hub("a.example"), at_a),
            (hub("b.example"), mine(600..750).collect()),
        ]);
        // The first has as many out as it may.
        let out = HashMap::from([(vec![1], ASK_OF_ONE)]);
        let next = questions([waiting.clone()].into(), due, out);
        assert_eq!(next[0], (hub("a.example"), vec![500], [vec![2]].into()));
        assert_eq!(next[1], waiting);
        let rest: Vec<usize> = next.iter().skip(2).map(|(_, ids, _)| ids.len()).collect();
        assert_eq!(rest, [100, 50]);
    }
}
