//! Moving a conversation to this server from its hub, server to server.
//!
//! A member asks here (`MoveSpace`, space 0) for a copy of a conversation
//! hosted at another server. This server reads its log there, as a
//! member's home (peer.rs), checks that it replays from the founding entry
//! the member named, that the member is in it and that one of its members
//! has an account here, then copies its groups, commits, messages, files
//! and attestations under a space id of its own, as stored, without
//! serving them (`spaces.landed` false). The copy is that account's: one
//! at a time, bounded in size and, until its move, in time. Where no
//! member has an account here, a server whose operator hosts
//! conversations for its community's members (`MOOSE_HOST_FOR_MEMBERS`)
//! copies one all of whose members belong to its community, charged to
//! the asker's identity as an account's would be; it reads it from the hub
//! by the `CopyGrant` the asker signed, which the hub also asks for before
//! it takes the move. Once complete (READY), a member signs a
//! `HubMove` naming this server and that id, and submits it at the old
//! hub, which first asks here whether the copy is complete
//! (`GET /v1/peer/moves/{space}`). The copier sees the move in the log,
//! takes the last of what the old hub stored, fetches any message its
//! list of ids shows the copy lacks, and serves the space.
//!
//! One copier copies a space at a time: the one holding its lease, renewed
//! before each request to the old hub (`spaces.progress_at`) and lapsing
//! after 90 seconds, by the token it drew when it took the copy
//! (`spaces.copier`); every process resumes, every 90 seconds and so at
//! start, copies whose copier stopped. Each write to the copy checks the
//! token in its own transaction, holding the space's row shared
//! ([`begin_write`]), so a copier stalled past its lease writes nothing once
//! another has taken the copy over or landed it.
//! A copy that no move follows within 10 minutes of being complete, or
//! whose log moves elsewhere, is dropped, but never while a move may name
//! it ([`give_up`]), unless its old hub can't be read for
//! `VOUCHED_KEPT_DAYS` after. One its own stored log says moved here is
//! never dropped: once its old hub has been out of reach for 10 minutes, it
//! is served with what it holds ([`land_held`]).
//!
//! What another server says of a conversation never touches what a space
//! here holds of it, nor keeps out a copy from elsewhere: any member can
//! show a conversation's log, or list another's file, from a server of
//! their own, so copies from several servers stand side by side, each with
//! files of its own (`Media::note_missing`). A file already here passes only
//! from a space that gave way to the very hub copied from
//! ([`given_way_to`]).

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use moose_crypto::keys::{PublicKey, Purpose};
use moose_identity::address::Host;
use moose_log::community::{self, Applied, Community, Effect, Hub};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, ErrorCode, Signed};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::App;
use crate::community::Failure;
use crate::doors::{Give, Named};
use crate::error::{ApiError, ServerError};
use crate::identity::Session;
use crate::limits::{Episodes, Place, Places};
use crate::media::{CopiedFile, Noted, lacked};
use crate::network::Shared;
use crate::peer::{self, PullError};
use crate::replicas;
use crate::shares::Taken;
use crate::told::Stamp;

/// Copies one process runs at once.
pub const COPIES_AT_ONCE: usize = 4;
/// Of those, from one server: half, so one that answers slowly leaves
/// places for copies from others. One person holds a single place.
const COPIES_FROM_ONE: usize = 2;
/// Of those, reading the log for people with no account or membership
/// here: whether the conversation has a member at home here shows only
/// once its log is read. The places left are for this server's own people.
const COPIES_FOR_STRANGERS: usize = 2;
/// How long reading the whole log may take, for this server's own people
/// and for others: the longest log is 64 MiB.
const LOG_WITHIN: Duration = Duration::from_secs(300);
const LOG_WITHIN_FOR_STRANGERS: Duration = Duration::from_secs(60);
/// A copier silent this long has stopped; the next to ask takes over.
pub const LEASE_SECONDS: i32 = 90;
/// The most conversations copied here for people with neither an account
/// here nor a place in its community, all together; of those, as many from
/// one server as one account may have (`MAX_SPACES_PER_CREATOR`).
const MAX_FOR_VISITORS: i64 = 2_000;
/// Of those, the most not landed yet. Each may be from a server its asker
/// runs, and all may move here at once: no more are taken than can land
/// within a few minutes, however slowly those servers answer.
const MAX_UNDER_WAY_FOR_VISITORS: i64 = 100;
/// How often a complete copy reads the old hub's log for the move.
const POLL: Duration = Duration::from_secs(2);
/// How long after the move the copier waits before its last pass, for a
/// write the old hub let past its checks just before the move.
pub(crate) const GRACE: Duration = Duration::from_secs(2);
/// How long a copy kept because its fate couldn't be settled waits before
/// it is tried again.
pub(crate) const KEPT_SECONDS: i32 = 3600;
/// Days a copy this server answered for as complete is kept while its old
/// hub can't be read, so that whether a move names it isn't known: it may be
/// the only whole copy left.
const VOUCHED_KEPT_DAYS: i32 = 90;
/// The most such copies one account may have before no other conversation is
/// copied for it: each may hold files up to a tenth of the media cap.
const MAX_VOUCHED: i64 = 3;
/// Such a copy, among the rows of `spaces` not landed (as the index
/// `spaces_one_copy` leaves them out, migration 0250).
macro_rules! vouched {
    () => {
        "(NOT replica AND copied_at IS NULL AND ready_at IS NOT NULL)"
    };
}
/// A conversation moves at most once in this many days.
const MOVE_EVERY_DAYS: i32 = 7;
/// The longest log a conversation copied here may have.
const MAX_ENTRIES: u64 = 100_000;
/// The most bytes of log a conversation copied here may have, which its
/// copier holds while it first reads it: at `COPIES_AT_ONCE` copies, a quarter
/// of a GiB per process.
const MAX_LOG_BYTES: usize = 64 * 1024 * 1024;
/// Entries of a stored log read at once, 16 KiB each at most: a log is
/// replayed page by page, so that several at once hold little.
pub(crate) const REPLAY_PAGE: i64 = 500;
/// The most groups and segments a conversation copied here may have: one
/// segment for each time a channel moved to another group.
const MAX_GROUP_ROWS: usize = 200_000;
/// What a row without content of its own takes in the database.
const ROW_BYTES: u64 = 100;
/// The most messages a conversation copied here may have.
const MAX_MESSAGES: u64 = 1_000_000;
/// How long a copy may take to complete before its move: the old hub
/// can't keep one going by sending slowly.
const COPY_WITHIN: Duration = Duration::from_secs(6 * 3600);
/// How long a member asking again for a copy refused as too large is
/// answered with that refusal, rather than copying it again; and how long
/// a network peer's copy whose log doesn't replay here waits, since a newer
/// version of this server may replay it.
const REFUSAL_KEPT_SECONDS: i32 = 3600;
/// As `REFUSAL_KEPT_SECONDS`, for a copy a network peer lists refused for
/// a lasting reason (a conversation too large, a log that isn't the
/// conversation named): asked for again every 30 seconds by each process,
/// so copying it again sooner would mostly copy it to drop it again.
pub(crate) const NETWORK_REFUSAL_KEPT_SECONDS: i32 = 7 * 24 * 3600;
pub(crate) const TOO_LARGE: &str =
    "This conversation is larger than this server takes from another server. Choose another one.";
const OUT_OF_SPACE: &str =
    "This server has no room for this conversation's files. Ask its owner to make some.";
const FILE_TOO_LARGE: &str = "This conversation has a file larger than this server takes. Ask its owner to allow larger ones.";
const COULD_NOT_COPY: &str = "This server couldn't copy the conversation from its server.";
const TOO_SLOW: &str = "Copying this conversation from its server took too long. Try again later.";
/// How long one request to the old hub may take, and one file's: each
/// ends within the lease its copier renewed just before it, with time
/// left to store what it brought.
const PULL_TIMEOUT: Duration = Duration::from_secs(30);
/// The most files a hub may say one release's message has: as many as any
/// server lets a release hold, and the file that lists them.
const MOST_LISTED: u32 = crate::config::MOST_RELEASE_FILES + 1;
const RENEWED_EVERY: Duration = Duration::from_secs(LEASE_SECONDS as u64 / 3);

impl peer::Page for pb::PeerLog {
    /// Its attestations too, one of a member at most.
    const ROWS: usize = peer::LOG_PAGE as usize + MAX_ENTRIES as usize;
}
impl peer::Page for pb::PeerGroups {
    /// Five numbers and a flag a row, at most 60 bytes with their tags.
    const BYTES: usize = 64 * MAX_GROUP_ROWS;
    const ROWS: usize = MAX_GROUP_ROWS;
}
impl peer::Page for pb::PeerCommits {
    const ROWS: usize = peer::COMMITS_PAGE as usize;
}
impl peer::Page for pb::PeerMessages {
    const ROWS: usize = peer::MESSAGES_PAGE as usize * (1 + crate::media::MAX_ATTACHMENTS);
    /// 20 of each, and of a message its deletions.
    const IN_ROWS: usize =
        20 * Self::ROWS + peer::MESSAGES_PAGE as usize * moose_log::deletion::MAX_DELETIONS;
}
impl peer::Page for pb::PeerReleaseFiles {
    const ROWS: usize = peer::RELEASE_PAGE;
}
impl peer::Page for pb::PeerMessageIds {
    const BYTES: usize = 128 * 1024;
    const ROWS: usize = peer::MESSAGE_IDS_PAGE as usize;
}
impl peer::Page for pb::PeerStatuses {
    const BYTES: usize = 2 * moose_log::status::SEALED_BYTES * crate::status::PAGE;
    const ROWS: usize = crate::status::PAGE;
}
impl peer::Page for pb::PeerMoveReady {
    const ROWS: usize = 0;
}

fn i(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn u(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

fn refused(code: ErrorCode, message: &str) -> Failure {
    ApiError::new(code, message).into()
}

/// What copying from other servers shares, for conversations moving here and
/// for replicas (`App::copies`).
pub struct Copies {
    /// Places for copying conversations moving here.
    places: Arc<Semaphore>,
    /// Who holds those places.
    copying: CopyPlaces,
    /// Places for what replicas here read from their hubs.
    pulls: Pulls,
    /// The hubs replicas here wait for.
    waited: replicas::Waited,
}

impl Default for Copies {
    fn default() -> Self {
        Self {
            places: Arc::new(Semaphore::new(COPIES_AT_ONCE)),
            copying: CopyPlaces::default(),
            pulls: Pulls::default(),
            waited: replicas::Waited::default(),
        }
    }
}

impl Copies {
    /// Whether no place for copying a conversation is free.
    pub(crate) fn all_places_taken(&self) -> bool {
        self.places.available_permits() == 0
    }

    /// Notes whether `hub` answered a copy or a visit quickly.
    pub(crate) fn prove(&self, hub: &Host, quickly: bool) {
        self.pulls.prove(hub, quickly);
    }

    /// Whether `hub` answered its last copy or visit quickly.
    pub(crate) fn proven(&self, hub: &Host) -> bool {
        self.pulls.proven(hub)
    }

    /// Notes that `hub` may be back.
    pub(crate) fn heard_of(&self, hub: &Host) {
        self.waited.heard_of(hub);
    }

    /// The hubs replicas here wait for, which the follower sets.
    pub(crate) fn awaited(&self) -> &replicas::Waited {
        &self.waited
    }

    /// How many places for copying a conversation are free.
    #[doc(hidden)]
    pub fn free_places(&self) -> usize {
        self.places.available_permits()
    }

    /// Takes `count` places for copying, if as many are free.
    #[doc(hidden)]
    pub fn try_hold_places(&self, count: u32) -> Option<OwnedSemaphorePermit> {
        self.places.clone().try_acquire_many_owned(count).ok()
    }

    /// Takes a place for copying, once one is free.
    #[doc(hidden)]
    pub async fn hold_place(&self) -> OwnedSemaphorePermit {
        let place = self.places.clone().acquire_owned().await;
        place.expect("never closed")
    }
}

/// The places for copies (`Copies::places`) by who holds them.
pub struct CopyPlaces {
    /// By the identity that asked, or the network peer's server key.
    askers: Arc<Places<Vec<u8>>>,
    servers: Arc<Places<Host>>,
    strangers: Arc<Places<Host>>,
    line: std::sync::Mutex<Line>,
    refused: Episodes<()>,
    /// Who is in the copies asked about lately ([`ready`]).
    who: Known,
}

/// For each copy not served yet, who its log names as of an entry: read
/// once, however often its old hub asks, and by one of those asking at a
/// time. Those not asked about now are forgotten past `KNOWN_COPIES`.
type Known = std::sync::Mutex<HashMap<u64, Arc<tokio::sync::Mutex<Option<KnownAt>>>>>;

/// Who a copy's log named as of the entry of this sequence and hash. The
/// hash tells its conversation: once a copy is deleted, another's may take
/// its id.
type KnownAt = (i64, moose_log::community::Hash, Arc<Who>);

const KNOWN_COPIES: usize = 64;

/// What of a copy's log says whether this server may host it.
struct Who {
    is_conversation: bool,
    members: Vec<PublicKey>,
    /// Whether it names this server among those keeping copies.
    keeps: bool,
}

impl Who {
    fn of(state: &Community, here: &Host) -> Self {
        Self {
            is_conversation: state.is_conversation(),
            members: state.members.keys().copied().collect(),
            keeps: state.replica_servers.contains(here),
        }
    }
}

impl Default for CopyPlaces {
    fn default() -> Self {
        Self {
            askers: Places::new(1, usize::MAX),
            servers: Places::new(COPIES_FROM_ONE, usize::MAX),
            strangers: Places::new(1, COPIES_FOR_STRANGERS),
            line: std::sync::Mutex::default(),
            refused: Episodes::default(),
            who: Known::default(),
        }
    }
}

/// Those who asked for a copy place while none was free, the first to ask
/// first: a free one is theirs in that order, though whoever asks takes it
/// once those before them left it free for `OFFERED`.
#[derive(Default)]
struct Line {
    /// Each with when they last asked.
    waiting: Vec<(Vec<u8>, Instant)>,
    /// Since when a place was free that those first in line didn't take.
    offered: Option<Instant>,
}

/// An app asks again every few seconds, a network peer's copy is tried
/// every 30.
const IN_LINE: Duration = Duration::from_secs(60);
const OFFERED: Duration = Duration::from_secs(10);

impl Line {
    /// Whether anyone waits at `now`.
    fn waits(&mut self, now: Instant) -> bool {
        self.waiting
            .retain(|(_, asked)| now.saturating_duration_since(*asked) < IN_LINE);
        !self.waiting.is_empty()
    }

    /// Whether `asker` may take one of `free` places at `now`; else they
    /// are in line for one.
    fn turn(&mut self, asker: &[u8], free: usize, now: Instant) -> bool {
        self.waits(now);
        let place = match self.waiting.iter().position(|(a, _)| a == asker) {
            Some(place) => place,
            None => {
                self.waiting.push((asker.to_vec(), now));
                self.waiting.len() - 1
            }
        };
        self.waiting[place].1 = now;
        if free == 0 {
            self.offered = None;
            return false;
        }
        let left_free = now.saturating_duration_since(*self.offered.get_or_insert(now));
        if place >= free && left_free < OFFERED {
            return false;
        }
        self.waiting.remove(place);
        self.offered = None;
        true
    }
}

/// One copy place, held from reading the conversation's log until its copy
/// ends, or others wait for one and its hub kept it waiting too long.
struct CopyPlace {
    _place: tokio::sync::OwnedSemaphorePermit,
    _asker: Place<Vec<u8>>,
    _server: Place<Host>,
}

/// Answers from hubs that replicas here read at once: from those that
/// answer, and beside them from the slow ones. A file counts as
/// `FILE_PLACES`.
const PULLS: usize = 16;
const PULLS_FROM_SLOW: usize = 4;
const FILE_PLACES: u32 = 4;
/// Answers read at once for copies their moves name, which land without a
/// copy place: apart from everything else, so only other landings are ever
/// before one. From hubs that used up a visit before, fewer, and apart from
/// the rest. Files have their own, each held for one turn
/// (`Config::copy_file_turn`): a file still coming then queues again, so hubs
/// that trickle stop no other landing's files for longer.
const LANDING_PULLS: usize = 16;
const LANDING_PULLS_FROM_SLOW: usize = 8;
const LANDING_FILES: usize = 4;
/// Of those, from one server, whichever landings they are for: each waits
/// its turn for each answer, so that large landings don't hold up a small
/// one, whoever had them made.
const LANDING_PULLS_FROM_ONE: usize = 2;
const LANDING_FILES_FROM_ONE: usize = 1;
/// Moves whose new server is asked at once whether its copy is ready: of
/// one such server, and in all.
pub const CHECKS_AT_ONE: usize = 4;
pub const CHECKS: usize = 200;
/// How far a hub may fall behind the slowest link during one visit before
/// it counts as slow, and before the visit ends.
pub(crate) const SLOW_AFTER: Duration = Duration::from_secs(5);
const VISIT: Duration = Duration::from_secs(30);

/// The places for what replicas here read from their hubs.
pub struct Pulls {
    quick: Semaphore,
    slow: Semaphore,
    /// The hubs whose last copy or visit was answered quickly.
    proven: std::sync::Mutex<HashSet<Host>>,
    landings: Landings,
}

/// The places for what copies read that land without a copy place.
struct Landings {
    quick: Semaphore,
    slow: Semaphore,
    files: Semaphore,
    hubs: std::sync::Mutex<HashMap<Host, std::sync::Weak<LandingsFrom>>>,
    /// The hubs that used up a landing's visit since they last landed one.
    slowed: std::sync::Mutex<HashSet<Host>>,
}

/// One hub's turns among them.
struct LandingsFrom {
    pulls: Semaphore,
    files: Semaphore,
    slow: bool,
}

impl Landings {
    /// What a landing's visit to `hub` takes its turns by.
    fn from(&self, hub: &Host) -> Arc<LandingsFrom> {
        let slow = self.slowed.lock().expect("slowed lock").contains(hub);
        let mut hubs = self.hubs.lock().expect("landings lock");
        if let Some(from) = hubs.get(hub).and_then(std::sync::Weak::upgrade)
            && from.slow == slow
        {
            return from;
        }
        hubs.retain(|_, from| from.strong_count() > 0);
        let from = Arc::new(LandingsFrom {
            pulls: Semaphore::new(LANDING_PULLS_FROM_ONE),
            files: Semaphore::new(LANDING_FILES_FROM_ONE),
            slow,
        });
        hubs.insert(hub.clone(), Arc::downgrade(&from));
        from
    }

    /// Notes whether `hub` used up a landing's visit.
    fn note(&self, hub: &Host, slow: bool) {
        let mut slowed = self.slowed.lock().expect("slowed lock");
        if !slow {
            slowed.remove(hub);
        } else {
            if slowed.len() >= 10_000 {
                slowed.clear();
            }
            slowed.insert(hub.clone());
        }
    }
}

impl Pulls {
    /// Notes whether `hub` answered a copy or a visit quickly.
    pub fn prove(&self, hub: &Host, quickly: bool) {
        let mut proven = self.proven.lock().expect("proven lock");
        if !quickly {
            proven.remove(hub);
        } else if !proven.contains(hub) {
            // Forgotten together: each is proven again by its next visit.
            if proven.len() >= 10_000 {
                proven.clear();
            }
            proven.insert(hub.clone());
        }
    }

    pub fn proven(&self, hub: &Host) -> bool {
        self.proven.lock().expect("proven lock").contains(hub)
    }
}

impl Default for Pulls {
    fn default() -> Self {
        Self {
            quick: Semaphore::new(PULLS),
            slow: Semaphore::new(PULLS_FROM_SLOW),
            proven: std::sync::Mutex::default(),
            landings: Landings {
                quick: Semaphore::new(LANDING_PULLS),
                slow: Semaphore::new(LANDING_PULLS_FROM_SLOW),
                files: Semaphore::new(LANDING_FILES),
                hubs: std::sync::Mutex::default(),
                slowed: std::sync::Mutex::default(),
            },
        }
    }
}

/// What [`Visit::pull`] goes by.
fn of(app: &App) -> (&Pulls, u64) {
    (&app.copies.pulls, app.config.slowest_link_bytes_per_second)
}

/// Which places a visit's answers take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Pace {
    /// The first copy of a conversation has a place of its own.
    Copy,
    /// So has reading its log before, which can't be resumed: given up past
    /// a visit's time only while others wait for the place.
    Log,
    /// To a hub that answered its last visit quickly.
    Quick,
    /// To a hub that hasn't shown yet that it answers: among the slow
    /// places, and given up sooner.
    New,
    /// To one that kept a visit waiting.
    Slow,
    /// A copy its move names, landing without a copy place.
    Landing,
}

impl Pace {
    /// How long the hub may keep such a visit waiting.
    fn within(self) -> Duration {
        match self {
            Pace::New => SLOW_AFTER,
            Pace::Log => LOG_WITHIN,
            Pace::Copy | Pace::Quick | Pace::Slow | Pace::Landing => VISIT,
        }
    }
}

/// One copier's or replica's pass over its hub: bounded by how long the hub
/// keeps it waiting, beyond the time its answers need on the slowest link.
pub(crate) struct Visit {
    pace: Pace,
    waited: std::sync::Mutex<Duration>,
    /// How long turns of files that went on kept it waiting: the hub is slow
    /// by that too, but is still asked.
    dawdled: std::sync::Mutex<Duration>,
    /// Whether a file's turn ended: no more files are fetched in this visit.
    cut: AtomicBool,
    answered: AtomicBool,
    /// The one file a hub's replicas fetch at a time, and the one those
    /// charged to an account do.
    files: Vec<Arc<Semaphore>>,
    /// Its hub's turns, for a landing, and how long it waited for those of
    /// files.
    landing: Option<Arc<LandingsFrom>>,
    queued: std::sync::Mutex<Duration>,
}

impl Visit {
    pub fn new(pace: Pace, files: Vec<Arc<Semaphore>>) -> Arc<Self> {
        Arc::new(Self {
            pace,
            waited: std::sync::Mutex::default(),
            dawdled: std::sync::Mutex::default(),
            cut: AtomicBool::new(false),
            answered: AtomicBool::new(false),
            files,
            landing: None,
            queued: std::sync::Mutex::default(),
        })
    }

    /// A visit to `hub` for a copy that lands without a copy place.
    fn landing(pulls: &Pulls, hub: &Host) -> Arc<Self> {
        Arc::new(Self {
            pace: Pace::Landing,
            waited: std::sync::Mutex::default(),
            dawdled: std::sync::Mutex::default(),
            cut: AtomicBool::new(false),
            answered: AtomicBool::new(false),
            files: Vec::new(),
            landing: Some(pulls.landings.from(hub)),
            queued: std::sync::Mutex::default(),
        })
    }

    /// A landing's turn for one answer, or for a file: its hub's, then one
    /// of all. `None` once it waited a visit's time for files' turns: the
    /// conversation lands without those, which are fetched later.
    async fn turn<'a>(
        &'a self,
        landings: &'a Landings,
        file: bool,
    ) -> Option<[tokio::sync::SemaphorePermit<'a>; 2]> {
        let from = self.landing.as_ref()?;
        let (own, all) = if file {
            (&from.files, &landings.files)
        } else if from.slow {
            (&from.pulls, &landings.slow)
        } else {
            (&from.pulls, &landings.quick)
        };
        // Never closed.
        let both = async { Some([own.acquire().await.ok()?, all.acquire().await.ok()?]) };
        if !file {
            return both.await;
        }
        let queued = *self.queued.lock().expect("visit lock");
        let began = tokio::time::Instant::now();
        let turn = tokio::time::timeout(VISIT.saturating_sub(queued), both).await;
        *self.queued.lock().expect("visit lock") += began.elapsed();
        turn.ok()?
    }

    /// How long the hub kept this visit waiting so far.
    pub fn waited(&self) -> Duration {
        self.held_against() + *self.dawdled.lock().expect("visit lock")
    }

    /// What of that bounds what else it is asked.
    fn held_against(&self) -> Duration {
        *self.waited.lock().expect("visit lock")
    }

    /// Notes that a file's turn ended with the file still coming: what it
    /// took since `held_against` was `before` doesn't end the visit.
    fn went_on(&self, before: Duration) {
        let mut waited = self.waited.lock().expect("visit lock");
        *self.dawdled.lock().expect("visit lock") += waited.saturating_sub(before);
        *waited = before;
        self.cut.store(true, Ordering::Relaxed);
    }

    /// Whether a file's turn ended in this visit.
    pub(crate) fn went_on_here(&self) -> bool {
        self.cut.load(Ordering::Relaxed)
    }

    /// Whether the hub answered anything.
    fn answered(&self) -> bool {
        self.answered.load(Ordering::Relaxed)
    }

    /// Whether the hub's time is up.
    fn over(&self) -> bool {
        self.held_against() >= self.pace.within()
    }

    /// Runs `pulled` once `places` of `pulls` are free, unless the hub's time
    /// is up; `link` is the slowest link's bytes a second, `size` tells the
    /// bytes of its answer. A new hub's answer is cut off as its time ends:
    /// the next visit, to it as a slow one, gives it longer. A file's turn is
    /// cut by what fetches it ([`fetch_file`]).
    async fn pull<T>(
        &self,
        (pulls, link): (&Pulls, u64),
        places: u32,
        pulled: impl Future<Output = Result<T, PullError>>,
        size: impl FnOnce(&T) -> usize,
    ) -> Result<T, PullError> {
        let late =
            || PullError::Unreachable("it answered too slowly; the rest is read later".into());
        if self.over() {
            return Err(late());
        }
        let _turn = match self.pace {
            Pace::Landing => {
                let turn = self.turn(&pulls.landings, places == FILE_PLACES).await;
                Some(turn.ok_or_else(late)?)
            }
            _ => None,
        };
        let _places = match self.pace {
            Pace::Copy | Pace::Log | Pace::Landing => None,
            Pace::Quick => Some(pulls.quick.acquire_many(places).await),
            Pace::New | Pace::Slow => Some(pulls.slow.acquire_many(places).await),
        };
        let began = Instant::now();
        let answer = if self.pace == Pace::New && places != FILE_PLACES {
            let left = self.pace.within().saturating_sub(self.waited());
            tokio::time::timeout(left, pulled)
                .await
                .unwrap_or_else(|_| Err(late()))
        } else {
            pulled.await
        };
        let bytes = answer.as_ref().map_or(0, size) as f64;
        let link = link.max(1) as f64;
        *self.waited.lock().expect("visit lock") += began
            .elapsed()
            .saturating_sub(Duration::from_secs_f64(bytes / link));
        if answer.is_ok() {
            self.answered.store(true, Ordering::Relaxed);
        }
        answer
    }
}

/// The space `from` hosts as `space`, copied here under `id` by the
/// copier holding token `copier`: for a move, or kept as a replica.
pub(crate) struct Source {
    pub id: u64,
    pub from: Host,
    pub space: u64,
    pub copier: [u8; 16],
    pub replica: bool,
    /// The member's grant to copy it here, which a server that is no
    /// member's home needs at the hub.
    pub grant: Option<Signed>,
    /// What bounds the time this hub is given; `None` until a visit begins.
    pub visit: Option<Arc<Visit>>,
}

impl Source {
    /// The same copy, pulled from `from`'s space `space` instead.
    pub fn at(&self, from: Host, space: u64) -> Source {
        Source {
            id: self.id,
            from,
            space,
            copier: self.copier,
            replica: self.replica,
            grant: self.grant.clone(),
            visit: None,
        }
    }

    /// The same copy, for another visit to its hub.
    fn again(&self) -> Source {
        Source {
            visit: Some(Visit::new(Pace::Copy, Vec::new())),
            ..self.at(self.from.clone(), self.space)
        }
    }

    /// The same copy, landing without a copy place.
    fn landing(&self, pulls: &Pulls) -> Source {
        Source {
            visit: Some(Visit::landing(pulls, &self.from)),
            ..self.at(self.from.clone(), self.space)
        }
    }

    fn hub(&self) -> Hub {
        Hub {
            domain: self.from.clone(),
            space: self.space,
        }
    }

    fn path(&self, rest: &str) -> String {
        format!("/v1/peer/spaces/{}/{rest}", self.space)
    }
}

/// Answers `MoveSpace`: starts the copy on first asking, and says how far
/// it got.
pub async fn ask(
    app: &Arc<App>,
    session: &Session,
    m: &pb::MoveSpace,
) -> Result<pb::MoveState, Failure> {
    if !app.config.hub_moves {
        return Err(refused(
            ErrorCode::NotPermitted,
            "This server doesn't take conversations from other servers.",
        ));
    }
    let asked = start(
        app,
        session,
        &m.from,
        m.space,
        &m.root_hash,
        false,
        m.grant.as_ref(),
    )
    .await?;
    let state = match asked.stage {
        Stage::Copying => pb::move_state::State::Copying,
        Stage::Ready => pb::move_state::State::Ready,
        Stage::Landed => pb::move_state::State::Moved,
    };
    Ok(pb::MoveState {
        state: state as i32,
        space: asked.id,
    })
}

/// A copy asked for: its id here, and how far it got.
pub(crate) struct Asked {
    pub id: u64,
    pub stage: Stage,
}

pub(crate) enum Stage {
    Copying,
    /// Complete: for a move, ready to be named; a replica is served.
    Ready,
    /// Served here as its hub.
    Landed,
}

/// Starts copying the conversation `from` hosts as `space`, founded by
/// the entry `root` names, for `session`'s member, on first asking: for a
/// move here, or kept as a replica. `grant` is the member's grant to copy
/// it here (moves only). Asked again, says how far it got.
pub(crate) async fn start(
    app: &Arc<App>,
    session: &Session,
    from: &str,
    space: u64,
    root: &[u8],
    replica: bool,
    grant: Option<&Signed>,
) -> Result<Asked, Failure> {
    let from = Host::parse(from).map_err(|_| ApiError::malformed())?;
    let root: [u8; 32] = root.try_into().map_err(|_| ApiError::malformed())?;
    if from == app.config.domain || i64::try_from(space).is_err() {
        return Err(ApiError::malformed().into());
    }
    // Only the asker's own grant, to copy this conversation here.
    let grant = grant
        .cloned()
        .filter(|g| own_grant(g, &session.identity, &from, space, &app.config.domain));
    charge_to_member(app, &from, space, &session.identity).await?;
    if let Some(state) = current(app, &from, space, &root, replica).await? {
        if let Some(copy) = app.spaces.loaded(state.id).await {
            crate::doors::opened(app, &copy, &session.identity).await;
        }
        return Ok(state);
    }
    // Space 0 is `from`'s community, which only the servers its log names
    // copy (`keep_for_network`): a member is told of such a copy above.
    if space == 0 {
        return Err(refused(
            ErrorCode::NotPermitted,
            "This server keeps no copy of that community.",
        ));
    }
    refused_lately(app, &from, space, REFUSAL_KEPT_SECONDS).await?;
    let member = app.community.is_member(&session.identity).await;
    let charged = member.then_some(&session.identity);
    let from_there = from.to_string();
    if !app.media.takes_copies(&from_there, charged, 0).await? {
        return Err(refused(
            ErrorCode::Unavailable,
            "This server has no room for more conversations from that server. Ask its owner to make some.",
        ));
    }
    // First asking: the log is read and judged now, so a refusal reaches
    // the member who asked; within a copy place, taken first, since the
    // log is held whole while it is read (who may ask for it is known
    // only once it is). Without one, the asker's app asks again in a few
    // seconds, as while a copy runs.
    let asker = session.identity.as_bytes().as_slice();
    let known = member || has_account(app, asker).await?;
    if !known {
        room_for_visitor(app, &from).await?;
    }
    let waits = Asked {
        id: 0,
        stage: Stage::Copying,
    };
    let Some(place) = copy_place(app, asker, &from, known) else {
        return Ok(waits);
    };
    let stranger = if known {
        None
    } else {
        let Some(place) = app.copies.copying.strangers.take(from.clone()) else {
            return Ok(waits);
        };
        Some(place)
    };
    let within = if known {
        LOG_WITHIN
    } else {
        LOG_WITHIN_FOR_STRANGERS
    };
    // Named by whoever asks: a stranger's word tells no server the door,
    // unless this one deals with it anyway. Once the copy is stored it says
    // for itself whether its hub is told.
    let named = Named::new(session.identity, from.clone());
    let source = Source {
        id: 0,
        from,
        space,
        copier: crate::random_bytes(),
        replica,
        grant,
        visit: Some(Visit::new(Pace::Log, Vec::new())),
    };
    let (entries, state) = read_log_within(app, &source, Give::Named(&named), root, within)
        .await
        .map_err(unread)?;
    drop(stranger);
    still_there(&state, &source)?;
    if !state.is_member(&session.identity) {
        return Err(ApiError::not_a_member().into());
    }
    if replica && !state.replicas_on_homes {
        return Err(refused(
            ErrorCode::NotPermitted,
            "This conversation keeps no copies on its members' servers.",
        ));
    }
    // Kept where a member has a home account, or for members of this
    // server's community; an identity document naming this server is only
    // its holder's claim. It is the asker's to account for, with or
    // without an account, never another member's.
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
    .await
    .map_err(ServerError::from)?;
    if !at_home && !hosts_for_members(app, source.grant.is_some(), state.members.keys()).await {
        return Err(refused(
            ErrorCode::NotPermitted,
            if app.config.host_for_members {
                "This server hosts a conversation only when one of its members has an account here, or all of them belong to its community."
            } else {
                "No one in this conversation has an account on this server."
            },
        ));
    }
    let account = session.identity.as_bytes().as_slice();
    begin(app, place, account, source, &root, &state, &entries).await
}

/// Makes the copy of `from`'s `space` that `member` asks for theirs, if it
/// is a visitor's and they are in the conversation and known here: it has a
/// member's turn and share from then on. Left as it is while they have
/// another under way, or as many as one account may.
async fn charge_to_member(
    app: &App,
    from: &Host,
    space: u64,
    member: &PublicKey,
) -> Result<(), Failure> {
    let copy: Option<(i64, Vec<u8>, bool)> = sqlx::query_as(
        "SELECT id, creator, replica FROM spaces
         WHERE moved_from = $1 AND moved_space = $2 AND NOT landed",
    )
    .bind(from.to_string())
    .bind(i(space))
    .fetch_optional(&app.pool)
    .await
    .map_err(ServerError::from)?;
    let Some((id, visitor, replica)) = copy else {
        return Ok(());
    };
    let key = member.as_bytes().as_slice();
    if visitor == key
        || !known_here(app, key, from).await?
        || known_here(app, &visitor, from).await?
    {
        return Ok(());
    }
    // Its log is read whole: one at a time for each who asks.
    let Some(_one) = app.copies.copying.askers.take(key.to_vec()) else {
        return Ok(());
    };
    let log = replay(app, u(id), i64::MAX).await?;
    if !log.is_some_and(|state| state.is_member(member)) {
        return Ok(());
    }
    let charged = sqlx::query(
        "UPDATE spaces SET creator = $2 WHERE id = $1 AND NOT landed AND creator = $3
           AND (SELECT count(*) FROM spaces WHERE creator = $2 AND replica = $4) < $5",
    )
    .bind(id)
    .bind(key)
    .bind(&visitor)
    .bind(replica)
    .bind(crate::spaces::MAX_SPACES_PER_CREATOR)
    .execute(&app.pool)
    .await;
    match charged {
        // `spaces_one_copy`: they have another under way.
        Err(e)
            if e.as_database_error()
                .is_some_and(|d| d.is_unique_violation()) =>
        {
            Ok(())
        }
        charged => charged.map(drop).map_err(|e| ServerError::from(e).into()),
    }
}

/// Refuses a visitor, someone with neither an account here nor a place in
/// this server's community, another copy from `from` while visitors' copies
/// are as many as this server keeps, or as it has under way. Anyone can sign
/// in with a new identity, so what one account may hold bounds no visitor;
/// nobody else's copies count here, nor are they refused.
async fn room_for_visitor(app: &App, from: &Host) -> Result<(), Failure> {
    // Not by who has a stored identity: those of new people are kept for a
    // few only (identity.rs), and the others' copies count all the same.
    let mut copies: Vec<(Vec<u8>, i64, i64, i64)> = sqlx::query_as(concat!(
        "SELECT creator, count(*), count(*) FILTER (WHERE moved_from = $1),
                count(*) FILTER (WHERE NOT landed AND NOT (replica AND copied_at IS NOT NULL)
                                   AND NOT ",
        vouched!(),
        ")
         FROM spaces
         WHERE moved_from IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = creator)
         GROUP BY creator",
    ))
    .bind(from.to_string())
    .fetch_all(&app.pool)
    .await
    .map_err(ServerError::from)?;
    let askers: Vec<PublicKey> = copies
        .iter()
        .filter_map(|(key, ..)| PublicKey::from_bytes(key).ok())
        .collect();
    let members = app.community.members_of(&askers).await;
    copies.retain(|(key, ..)| !members.iter().any(|m| m.as_bytes().as_slice() == key));
    let room = |copies: &[(Vec<u8>, i64, i64, i64)]| {
        let (mut all, mut from_one, mut under_way) = (0, 0, 0);
        for (_, held, from_there, copying) in copies {
            all += held;
            from_one += from_there;
            under_way += copying;
        }
        all < MAX_FOR_VISITORS
            && from_one < crate::spaces::MAX_SPACES_PER_CREATOR
            && under_way < MAX_UNDER_WAY_FOR_VISITORS
    };
    if !room(&copies) {
        // A network peer's copies are charged to its key. One whose card
        // can't be read now has its copies count until it can.
        for peer in app.network.peers(app).await {
            if let Some(key) = peer_key(app, &peer).await {
                copies.retain(|(charged, ..)| key.as_bytes().as_slice() != charged);
            }
        }
    }
    if room(&copies) {
        return Ok(());
    }
    tracing::info!(
        "a copy was refused: people with no account here have as many, in all, under way or from that server, as this server takes for them"
    );
    Err(refused(
        ErrorCode::RateLimited,
        "This server takes no more conversations for people without an account here for now. A member who has one can ask instead.",
    ))
}

/// Starts keeping a replica of the conversation network peer `peer`
/// hosts as `space`, founded by the entry `root` names, on first asking:
/// only while its log names this server among those keeping copies. It is
/// charged to `peer` (its server key stands for an account), within the
/// same 500 and the same bounds as a member's home keeps.
pub(crate) async fn keep_for_network(
    app: &Arc<App>,
    peer: &Host,
    space: u64,
    root: [u8; 32],
) -> Result<Asked, Failure> {
    // Space 0 is the peer's own community.
    if i64::try_from(space).is_err() {
        return Err(ApiError::malformed().into());
    }
    if let Some(state) = current(app, peer, space, &root, true).await? {
        return Ok(state);
    }
    refused_lately(app, peer, space, NETWORK_REFUSAL_KEPT_SECONDS).await?;
    let key = app.peers.key(peer, false).await.map_err(|e| {
        tracing::info!(error = %e, "a network peer's card couldn't be read for a copy");
        refused(
            ErrorCode::Unavailable,
            "The conversation's server can't be reached. Try again in a minute.",
        )
    })?;
    let Some(place) = copy_place(app, key.as_bytes(), peer, true) else {
        return Ok(Asked {
            id: 0,
            stage: Stage::Copying,
        });
    };
    let source = Source {
        id: 0,
        from: peer.clone(),
        space,
        copier: crate::random_bytes(),
        replica: true,
        grant: None,
        visit: Some(Visit::new(Pace::Log, Vec::new())),
    };
    let (entries, state) = match read_log_within(app, &source, Give::IfTold, root, LOG_WITHIN).await
    {
        Ok(read) => read,
        Err(e) => {
            let kept = match &e {
                Copying::TooLarge(reason) => Some((*reason, NETWORK_REFUSAL_KEPT_SECONDS)),
                Copying::Invalid(_) => Some((COULD_NOT_COPY, NETWORK_REFUSAL_KEPT_SECONDS)),
                Copying::Unreplayable(_) => Some((COULD_NOT_COPY, REFUSAL_KEPT_SECONDS)),
                _ => None,
            };
            if let Some((reason, seconds)) = kept {
                keep_refusal(app, &source, reason, seconds).await;
            }
            return Err(unread(e));
        }
    };
    still_there(&state, &source)?;
    if !state.replica_servers.contains(&app.config.domain) {
        return Err(refused(
            ErrorCode::NotPermitted,
            "This conversation's log doesn't name this server to keep a copy.",
        ));
    }
    begin(app, place, key.as_bytes(), source, &root, &state, &entries).await
}

/// Refuses a copy of `from`'s `space` refused within the last `seconds`,
/// or the time that refusal was kept for if shorter, with why.
async fn refused_lately(app: &App, from: &Host, space: u64, seconds: i32) -> Result<(), Failure> {
    let refusal: Option<String> = sqlx::query_scalar(
        "SELECT reason FROM move_refusals WHERE moved_from = $1 AND moved_space = $2
           AND refused_at > now() - make_interval(secs => least(kept_seconds, $3))",
    )
    .bind(from.to_string())
    .bind(i(space))
    .bind(f64::from(seconds))
    .fetch_optional(&app.pool)
    .await
    .map_err(ServerError::from)?;
    match refusal {
        Some(reason) => Err(refused(ErrorCode::NotPermitted, &reason)),
        None => Ok(()),
    }
}

/// What the member asking for a copy is told when its hub's log couldn't
/// be read or judged.
fn unread(e: Copying) -> Failure {
    match e {
        e @ (Copying::Unreachable(_) | Copying::Later(_) | Copying::Turn) => {
            tracing::warn!(error = %e, "a conversation's hub couldn't be read for a copy");
            refused(
                ErrorCode::Unavailable,
                "The conversation's server can't be reached. Try again in a minute.",
            )
        }
        Copying::Refused(e) | Copying::Invalid(e) | Copying::Unreplayable(e) => {
            tracing::info!(error = %e, "a conversation's hub refused a copy");
            refused(ErrorCode::NotPermitted, COULD_NOT_COPY)
        }
        Copying::TooLarge(reason) => refused(ErrorCode::NotPermitted, reason),
        Copying::Stuck => refused(ErrorCode::NotPermitted, TOO_LARGE),
        Copying::Stopped => refused(
            ErrorCode::Unavailable,
            "The conversation's server can't be reached. Try again in a minute.",
        ),
        Copying::Server(e) => Failure::Server(e),
    }
}

/// Refuses a copy of a conversation whose log says it moved from
/// `source`'s server.
fn still_there(state: &Community, source: &Source) -> Result<(), Failure> {
    let there = state
        .hub
        .as_ref()
        .is_none_or(|hub| hub.domain == source.from && hub.space == source.space);
    if !there {
        return Err(refused(
            ErrorCode::NotFound,
            "This conversation has already moved from there.",
        ));
    }
    Ok(())
}

/// One of the process's copy places, for a copy from `from` that `asker`
/// asked for, unless those they may hold are taken, all are, or others
/// waited longer. Someone not `known` here isn't waited for: they take one
/// only while nobody else wants it.
fn copy_place(app: &App, asker: &[u8], from: &Host, known: bool) -> Option<CopyPlace> {
    let now = Instant::now();
    let copying = &app.copies.copying;
    let held = copying.askers.take(asker.to_vec())?;
    let server = copying.servers.take(from.clone())?;
    let place = {
        let mut line = copying.line.lock().expect("line lock");
        let turn = if known {
            line.turn(asker, app.copies.places.available_permits(), now)
        } else {
            !line.waits(now)
        };
        turn.then(|| app.copies.places.clone().try_acquire_owned().ok())
            .flatten()
    };
    let Some(place) = place else {
        if copying.refused.first((), now) {
            tracing::warn!(
                "every place for copying conversations from other servers is taken; more wait for one"
            );
        }
        return None;
    };
    Some(CopyPlace {
        _place: place,
        _asker: held,
        _server: server,
    })
}

/// Whether others wait for a copy place.
fn others_wait(app: &App) -> bool {
    let mut line = app.copies.copying.line.lock().expect("line lock");
    line.waits(Instant::now())
}

/// Whether `identity` has an account here.
async fn has_account(app: &App, identity: &[u8]) -> Result<bool, ServerError> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = $1)")
            .bind(identity)
            .fetch_one(&app.pool)
            .await?,
    )
}

/// The key network peer `peer` signs with, which its copies are charged to;
/// `None` if it is no network peer of this server, or its card can't be read.
async fn peer_key(app: &App, peer: &Host) -> Option<PublicKey> {
    if app.network.shares(app, peer).await != Shared::Yes {
        return None;
    }
    app.peers.key(peer, false).await.ok()
}

/// Whether `account`, which a copy from `from` is charged to, is known here:
/// someone with an account or in this server's community, or `from` itself
/// where it is a network peer.
async fn known_here(app: &App, account: &[u8], from: &Host) -> Result<bool, ServerError> {
    if has_account(app, account).await? {
        return Ok(true);
    }
    let Ok(key) = PublicKey::from_bytes(account) else {
        return Ok(false);
    };
    Ok(app.community.is_member(&key).await || peer_key(app, from).await == Some(key))
}

/// A copy place for copy `id` from `from`, already begun, as [`copy_place`]
/// gives them to whom it is charged to now ([`charge_to_member`]).
async fn place_again(app: &App, id: u64, from: &Host) -> Result<Option<CopyPlace>, ServerError> {
    let account: Option<Vec<u8>> = sqlx::query_scalar("SELECT creator FROM spaces WHERE id = $1")
        .bind(i(id))
        .fetch_optional(&app.pool)
        .await?;
    let Some(account) = account else {
        return Ok(None);
    };
    let known = known_here(app, &account, from).await?;
    Ok(copy_place(app, &account, from, known))
}

/// Starts the copy `source` names for `account`, who asked for it (or the
/// network peer whose key that is), in the copy place `place`, within
/// the account's 500.
async fn begin(
    app: &Arc<App>,
    place: CopyPlace,
    account: &[u8],
    source: Source,
    root: &[u8; 32],
    state: &Community,
    entries: &[Signed],
) -> Result<Asked, Failure> {
    let replica = source.replica;
    let made: i64 =
        sqlx::query_scalar("SELECT count(*) FROM spaces WHERE creator = $1 AND replica = $2")
            .bind(account)
            .bind(replica)
            .fetch_one(&app.pool)
            .await
            .map_err(ServerError::from)?;
    if made >= crate::spaces::MAX_SPACES_PER_CREATOR {
        return Err(refused(
            ErrorCode::RateLimited,
            if replica {
                "This server keeps copies of 500 conversations for this account, the most it keeps."
            } else {
                "500 conversations were started or moved to this server for this account, the most it keeps."
            },
        ));
    }
    if !replica {
        let vouched: i64 = sqlx::query_scalar(concat!(
            "SELECT count(*) FROM spaces WHERE creator = $1 AND NOT landed AND ",
            vouched!()
        ))
        .bind(account)
        .fetch_one(&app.pool)
        .await
        .map_err(ServerError::from)?;
        if vouched >= MAX_VOUCHED {
            return Err(refused(
                ErrorCode::RateLimited,
                "3 conversations being moved to this server for this account wait for servers that can't be reached, the most this server keeps. Try again once one of those servers is back.",
            ));
        }
    }
    let Some(id) = insert(app, account, &source, root, state, entries).await? else {
        // Another request started it first.
        return Ok(current(app, &source.from, source.space, root, replica)
            .await?
            .unwrap_or(Asked {
                id: 0,
                stage: Stage::Copying,
            }));
    };
    // A copy that someone of this server's own asked for counts from now
    // on, so its hub is one this server deals with. One a stranger asked
    // for doesn't, whoever its log names.
    app.doors.changed();
    let source = Source { id, ..source };
    tokio::spawn(run(app.clone(), source, Some(place), false));
    Ok(Asked {
        id,
        stage: Stage::Copying,
    })
}

/// Whether `grant` is `identity`'s own, to copy the conversation `space`
/// hosted at `from` to `here`, unexpired and running at most 8 days.
pub(crate) fn own_grant(
    grant: &Signed,
    identity: &PublicKey,
    from: &Host,
    space: u64,
    here: &Host,
) -> bool {
    let Ok(g) = pb::CopyGrant::decode(grant.body.as_slice()) else {
        return false;
    };
    let now = crate::gateway::now_seconds();
    g.member == identity.as_bytes()
        && g.hub == from.to_string()
        && g.space == space
        && g.to == here.to_string()
        && g.expires > now
        && g.expires <= now.saturating_add(peer::GRANT_FOR)
        && identity.verify(Purpose::CopyGrant, grant).is_ok()
}

/// Whether this server hosts the conversation `state` for members of its
/// community: its operator allows it, a member `granted` the copy, its
/// community is still hosted here (once moved, the members it lists are
/// frozen, and its hub keeps them), and every member belongs to it.
async fn hosts_for_members<'a>(
    app: &App,
    granted: bool,
    members: impl IntoIterator<Item = &'a PublicKey>,
) -> bool {
    if !app.config.host_for_members || !granted || app.community.community_moved().await.is_some() {
        return false;
    }
    for member in members {
        if !app.community.is_member(member).await {
            return false;
        }
    }
    true
}

/// How far a copy already asked for has got, taking over its copying if
/// its copier stopped; `None` if none was asked for. A replica is ready for
/// a move only once it lacks no file, which its follower sees to; refused
/// where this server has no room for them.
async fn current(
    app: &Arc<App>,
    from: &Host,
    space: u64,
    root: &[u8; 32],
    replica: bool,
) -> Result<Option<Asked>, Failure> {
    let row: Option<(i64, bool, bool, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT id, landed, copied_at IS NOT NULL, moved_root FROM spaces
         WHERE moved_from = $1 AND moved_space = $2",
    )
    .bind(from.to_string())
    .bind(i(space))
    .fetch_optional(&app.pool)
    .await
    .map_err(ServerError::from)?;
    let Some((id, landed, copied, moved_root)) = row else {
        return Ok(None);
    };
    if moved_root.as_deref() != Some(root.as_slice()) {
        return Err(refused(
            ErrorCode::NotFound,
            "Another conversation is being moved here from there.",
        ));
    }
    let id = u(id);
    let stage = if landed {
        Stage::Landed
    } else {
        app.copies.heard_of(from);
        resume(app, id).await?;
        if copied && (replica || !lacks_now(app, id, from).await?) {
            Stage::Ready
        } else {
            Stage::Copying
        }
    };
    Ok(Some(Asked { id, stage }))
}

/// Whether `id`, a copy from `from`, lacks files, refused where this server
/// can't take them as it is.
async fn lacks_now(app: &App, id: u64, from: &Host) -> Result<bool, Failure> {
    let lacking = app.media.lacking(id).await;
    let (files, bytes, largest) = lacking.map_err(ServerError::from)?;
    if files == 0 {
        return Ok(false);
    }
    if largest > app.media.max_copied() {
        return Err(refused(ErrorCode::NotPermitted, FILE_TOO_LARGE));
    }
    let charged = charged_member(app, id).await?;
    let from = from.to_string();
    if !app.media.has_room(bytes).await.map_err(ServerError::from)?
        || !app
            .media
            .takes_copies(&from, charged.as_ref(), bytes)
            .await?
    {
        return Err(refused(ErrorCode::Unavailable, OUT_OF_SPACE));
    }
    Ok(true)
}

/// Takes over copying space `id` if its copier stopped and a copy may
/// start here now.
pub async fn resume(app: &Arc<App>, id: u64) -> Result<(), ServerError> {
    let held: Option<(Option<String>, bool)> = sqlx::query_as(
        "SELECT moved_from, copied_at IS NOT NULL OR ready_at IS NOT NULL FROM spaces
         WHERE id = $1 AND NOT landed AND NOT (replica AND copied_at IS NOT NULL)
           AND (progress_at IS NULL OR progress_at < now() - make_interval(secs => $2))",
    )
    .bind(i(id))
    .bind(f64::from(LEASE_SECONDS))
    .fetch_optional(&app.pool)
    .await?;
    let Some((from, complete)) = held else {
        return Ok(());
    };
    let from = from
        .and_then(|from| Host::parse(&from).ok())
        .ok_or_else(|| ServerError::Corrupt(format!("space {id} moves from a bad domain")))?;
    let place = place_again(app, id, &from).await?;
    if place.is_none() && !complete {
        return Ok(());
    }
    let copier: [u8; 16] = crate::random_bytes();
    // A complete replica is the replica follower's (replicas.rs).
    let claimed: Option<(String, i64, bool, Option<Vec<u8>>)> = sqlx::query_as(
        "UPDATE spaces SET progress_at = now(), copier = $3
         WHERE id = $1 AND NOT landed AND NOT (replica AND copied_at IS NOT NULL)
           AND (progress_at IS NULL OR progress_at < now() - make_interval(secs => $2))
         RETURNING moved_from, moved_space, replica, moved_grant",
    )
    .bind(i(id))
    .bind(f64::from(LEASE_SECONDS))
    .bind(copier.as_slice())
    .fetch_optional(&app.pool)
    .await?;
    if let Some((from, space, replica, grant)) = claimed {
        let from = Host::parse(&from)
            .map_err(|_| ServerError::Corrupt(format!("space {id} moves from a bad domain")))?;
        let source = Source {
            id,
            from,
            space: u(space),
            copier,
            replica,
            grant: grant.and_then(|g| Signed::decode(g.as_slice()).ok()),
            visit: None,
        };
        tokio::spawn(run(app.clone(), source, place, complete));
    }
    Ok(())
}

/// Stores the space's row, under a number of its own here, with the log read so far, for home account `account`. `None` if
/// another request stored one for the same space first; refused while
/// another copy for the account is under way (`spaces_one_copy`).
async fn insert(
    app: &App,
    account: &[u8],
    source: &Source,
    root: &[u8; 32],
    state: &Community,
    entries: &[Signed],
) -> Result<Option<u64>, Failure> {
    loop {
        // Not the one at its hub: a server set up anew, or put back to before
        // it had the conversation, would come to serve it under the number it
        // had there, and apps would take it for never having been away.
        let id = crate::spaces::new_number();
        let mut tx = app.pool.begin().await.map_err(ServerError::from)?;
        let inserted: Result<Option<i64>, sqlx::Error> = sqlx::query_scalar(
            "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, moved_root, progress_at, copier, replica, moved_grant)
             VALUES ($1, $2, $3, false, $4, $5, $6, now(), $7, $8, $9)
             ON CONFLICT (id) DO NOTHING RETURNING id",
        )
        .bind(i(id))
        .bind(account)
        .bind(state.kind as i32 as i16)
        .bind(source.from.to_string())
        .bind(i(source.space))
        .bind(root.as_slice())
        .bind(source.copier.as_slice())
        .bind(source.replica)
        .bind(source.grant.as_ref().map(|g| g.encode_to_vec()))
        .fetch_optional(&mut *tx)
        .await;
        let index = |e: &sqlx::Error| {
            e.as_database_error()
                .filter(|d| d.is_unique_violation())
                .and_then(|d| d.constraint().map(str::to_owned))
        };
        let inserted = match inserted {
            Err(e) if index(&e).as_deref() == Some("spaces_moved") => return Ok(None),
            Err(e) if index(&e).as_deref() == Some("spaces_one_copy") => {
                return Err(refused(
                    ErrorCode::RateLimited,
                    "Another conversation is moving to this server for the same account. Try again once it has moved.",
                ));
            }
            inserted => inserted.map_err(ServerError::from)?,
        };
        if inserted.is_none() {
            continue;
        }
        for (sequence, signed) in entries.iter().enumerate() {
            store_entry(&mut tx, id, sequence as u64, signed).await?;
        }
        tx.commit().await.map_err(ServerError::from)?;
        return Ok(Some(id));
    }
}

/// The hub that space `id`, hosted here until then, gave way to, by what
/// this server itself stored: its log's move, or the side of a split that
/// won against it. `None` while it is hosted here, and for a copy, whose
/// log names the hub it follows. Once given, the answer stays: a space
/// that gave way takes no entry again.
pub(crate) async fn given_way_to(app: &App, id: u64) -> Result<Option<Hub>, ServerError> {
    let found;
    let service = if id == 0 {
        &*app.community
    } else {
        let row: Option<(bool, Option<Vec<u8>>)> =
            sqlx::query_as("SELECT landed, superseded FROM spaces WHERE id = $1")
                .bind(i(id))
                .fetch_optional(&app.pool)
                .await?;
        let (Some((true, side)), Some(service)) = (row, app.spaces.get(id).await?) else {
            return Ok(None);
        };
        service.adopt_superseded(side.and_then(|s| pb::Superseded::decode(s.as_slice()).ok()));
        found = service;
        &*found
    };
    // Another process may have stored the entry that moved it.
    service.sync().await?;
    Ok(service.moved_to().await)
}

/// Why a copy stopped.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Copying {
    /// The old hub didn't answer: tried again.
    #[error("{0}")]
    Unreachable(String),
    /// Too much was asked of the old hub for now: it gives the rest after
    /// this long.
    #[error("too much was asked of it for now; it gives more in {0:?}")]
    Later(Duration),
    /// A file's turn ended with the file still coming: it goes on at once,
    /// once it has its places again. No failure.
    #[error("a file of it is still coming")]
    Turn,
    /// The old hub refused, or what it sent doesn't replay: the copy is
    /// dropped.
    #[error("{0}")]
    Refused(String),
    /// The log the old hub sent isn't the conversation named: as
    /// `Refused`, and for good, since a log only grows.
    #[error("{0}")]
    Invalid(String),
    /// The log the old hub sent doesn't replay on this server's version: as
    /// `Refused`; a newer version may replay it.
    #[error("{0}")]
    Unreplayable(String),
    /// Past this server's bounds for a copy: dropped, and the reason, a
    /// sentence for people, given to whoever asks for it for an hour.
    #[error("{0}")]
    TooLarge(&'static str),
    /// Past twice those bounds after its move named this server: kept
    /// unserved, as a copy is whose fate can't be settled ([`keep`]).
    #[error("past twice this server's bounds for a copy after its move")]
    Stuck,
    /// The copy landed, was dropped, or was taken over by another copier
    /// after this one's lease lapsed: this one writes nothing more.
    #[error("the copy is no longer this copier's")]
    Stopped,
    #[error("{0}")]
    Server(#[from] ServerError),
}

impl Copying {
    /// Whether the old hub may answer if asked again.
    fn passes(&self) -> bool {
        matches!(self, Copying::Unreachable(_) | Copying::Later(_))
    }

    /// Whether what the old hub answered ended the copy.
    fn is_the_hubs(&self) -> bool {
        matches!(
            self,
            Copying::Refused(_) | Copying::Invalid(_) | Copying::Unreplayable(_)
        )
    }
}

/// How long a hub that refused with `e` wants to be left alone, if all it
/// says is that too much was asked of it for now.
pub(crate) fn later(e: &PullError) -> Option<Duration> {
    match e {
        PullError::Refused {
            code, retry_after, ..
        } if code == "RATE_LIMITED" => Some(retry_after.map_or(LATER, Duration::from_secs)),
        _ => None,
    }
}

impl From<PullError> for Copying {
    fn from(e: PullError) -> Self {
        if let Some(wait) = later(&e) {
            return Copying::Later(wait);
        }
        match e {
            PullError::Unreachable(e) | PullError::Unreadable(e) => Copying::Unreachable(e),
            refused @ PullError::Refused { .. } => Copying::Refused(refused.to_string()),
        }
    }
}

impl From<sqlx::Error> for Copying {
    fn from(e: sqlx::Error) -> Self {
        Copying::Server(e.into())
    }
}

/// As [`read_log`], within `within` in all, however many answers it comes
/// in, and less once its hub kept it waiting while others wait for a place.
async fn read_log_within(
    app: &App,
    source: &Source,
    give: Give<'_>,
    root: [u8; 32],
    within: Duration,
) -> Result<(Vec<Signed>, Community), Copying> {
    let held_up = async {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let waited = source.visit.as_ref().map_or(Duration::ZERO, |v| v.waited());
            if waited >= VISIT && others_wait(app) {
                return;
            }
        }
    };
    tokio::select! {
        read = read_log(app, source, give, root) => read,
        () = tokio::time::sleep(within) => {
            let within = within.as_secs();
            Err(Copying::Unreachable(format!(
                "its log didn't come whole within {within} seconds"
            )))
        }
        () = held_up => Err(Copying::Unreachable(
            "its log came too slowly while others waited to be copied".into(),
        )),
    }
}

/// Reads the whole log from `source`, checking that it replays from the
/// founding entry `root` names.
pub(crate) async fn read_log(
    app: &App,
    source: &Source,
    give: Give<'_>,
    root: [u8; 32],
) -> Result<(Vec<Signed>, Community), Copying> {
    let first: pb::PeerLog = pull_giving(app, source, give, &source.path("log")).await?;
    let Some(founding) = first.entries.first() else {
        return Err(Copying::Invalid("the log is empty".into()));
    };
    if community::entry_hash(founding) != root {
        return Err(Copying::Invalid(
            "the log isn't the conversation named".into(),
        ));
    }
    let (mut state, _) = Community::found(founding)
        .map_err(|e| Copying::Unreplayable(format!("the founding entry doesn't replay: {e}")))?;
    // A community is copied only for a network peer that hosts it.
    if !state.is_conversation() && !source.replica {
        return Err(Copying::Invalid("only conversations move".into()));
    }
    let mut entries = vec![founding.clone()];
    let mut bytes = founding.encoded_len();
    let mut page = first.entries[1..].to_vec();
    loop {
        for signed in &page {
            state.apply(signed).map_err(|e| {
                Copying::Unreplayable(format!("entry {} doesn't replay: {e}", entries.len()))
            })?;
            bytes += signed.encoded_len();
            entries.push(signed.clone());
        }
        if entries.len() as u64 > MAX_ENTRIES || bytes > MAX_LOG_BYTES {
            return Err(Copying::TooLarge(TOO_LARGE));
        }
        if page.is_empty() {
            return Ok((entries, state));
        }
        let path = format!("{}?after={}", source.path("log"), state.head_sequence);
        page = pull_giving::<pb::PeerLog>(app, source, give, &path)
            .await?
            .entries;
    }
}

async fn pull<T: peer::Page>(app: &App, source: &Source, path: &str) -> Result<T, PullError> {
    pull_giving(app, source, Give::IfTold, path).await
}

/// As [`pull`], with what `give` allows of this server's door.
async fn pull_giving<T: peer::Page>(
    app: &App,
    source: &Source,
    give: Give<'_>,
    path: &str,
) -> Result<T, PullError> {
    let pulled = peer::pull_granted(
        app,
        &source.from,
        path,
        give,
        source.grant.as_ref(),
        PULL_TIMEOUT,
        T::BYTES,
    );
    match &source.visit {
        Some(visit) => visit.pull(of(app), 1, pulled, T::encoded_len).await,
        None => pulled.await,
    }
}

/// As [`pull`], for the copier: its lease renewed first, which the pull
/// ends within.
async fn pull_held<T: peer::Page>(
    app: &App,
    source: &Source,
    copied: &Copied,
    path: &str,
) -> Result<T, Copying> {
    Ok(holding(app, source, copied, pull(app, source, path)).await??)
}

/// Does `work` for the copier, its lease renewed first and for as long as
/// the work waits its turn.
async fn holding<T>(
    app: &App,
    source: &Source,
    copied: &Copied,
    work: impl Future<Output = T>,
) -> Result<T, Copying> {
    let mut work = std::pin::pin!(work);
    loop {
        progress(app, source, copied).await?;
        tokio::select! {
            done = &mut work => return Ok(done),
            () = tokio::time::sleep(RENEWED_EVERY) => {}
        }
    }
}

/// Stores one entry of the copy, as it came: only after the one before it,
/// so a log stored here never has a gap. One stored already, its commit's
/// answer lost, is left as it is; another entry in its place is refused.
async fn store_entry(
    tx: &mut sqlx::PgConnection,
    id: u64,
    sequence: u64,
    signed: &Signed,
) -> Result<(), ServerError> {
    let entry = signed.encode_to_vec();
    let stored = sqlx::query(
        "INSERT INTO governance_log (space, sequence, hash, entry)
         SELECT $1, $2, $3, $4 WHERE $2 = 0
            OR EXISTS (SELECT 1 FROM governance_log WHERE space = $1 AND sequence = $2 - 1)
         ON CONFLICT (space, sequence) DO NOTHING",
    )
    .bind(i(id))
    .bind(i(sequence))
    .bind(community::entry_hash(signed).as_slice())
    .bind(&entry)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if stored > 0 {
        return Ok(());
    }
    let same: Option<bool> = sqlx::query_scalar(
        "SELECT entry = $3 FROM governance_log WHERE space = $1 AND sequence = $2",
    )
    .bind(i(id))
    .bind(i(sequence))
    .bind(&entry)
    .fetch_optional(&mut *tx)
    .await?;
    match same {
        Some(true) => Ok(()),
        Some(false) => Err(ServerError::Corrupt(format!(
            "copied space {id}: another entry {sequence} is stored already"
        ))),
        None => Err(ServerError::Corrupt(format!(
            "copied space {id}: entry {sequence} came, but the one before it isn't stored"
        ))),
    }
}

/// Copies space `source.id` until its move lands or the copy is dropped, in
/// `place`, one of the process's copy places. Once its hub
/// kept it waiting too long while others wait for a place, it leaves its own
/// to them, and goes on from what is stored when its turn comes again.
///
/// One that was `complete` once waits for no place: until its move names it
/// it reads only its log, and then it is the conversation, closed to
/// everyone until it lands, which reads what it lacks in turns of its own
/// ([`Landings`]).
///
/// Once its stored log says that the conversation moved here, nothing its
/// old hub answers, or doesn't, gives it up ([`land_held`]).
async fn run(app: Arc<App>, source: Source, mut place: Option<CopyPlace>, mut complete: bool) {
    let mut unreachable_since: Option<Instant> = None;
    let mut named = false;
    loop {
        if place.is_none() && !complete {
            place = wait_for_place(&app, &source).await;
            if place.is_none() {
                tracing::info!(
                    space = source.id,
                    "a copy landed, was dropped or was taken over elsewhere; its copier here stops"
                );
                return;
            }
        }
        let source = source.again();
        let refusal = match copy(&app, &source, &mut place, &mut complete, &mut named).await {
            Ok(()) => return,
            // Goes on at once, after those that wait for its place.
            Err(Copying::Turn) => {
                unreachable_since = None;
                if others_wait(&app) {
                    place = None;
                }
                continue;
            }
            Err(e) if e.passes() || (named && e.is_the_hubs()) => {
                let visit = source.visit.as_ref().expect("set above");
                let slow = visit.answered() && visit.over();
                // One that asks for time answers: only a hub that is gone
                // has the conversation opened without its last word.
                if slow || (named && matches!(e, Copying::Later(_))) {
                    unreachable_since = None;
                }
                let since = *unreachable_since.get_or_insert_with(Instant::now);
                if since.elapsed() <= app.config.move_wait {
                    if let Copying::Later(wait) = e {
                        let wait = wait.clamp(Duration::from_secs(5), MAX_LATER);
                        tracing::info!(error = %e, space = source.id, ?wait, "a conversation's hub gives no more for now; trying again after the wait");
                        place = None;
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    tracing::info!(error = %e, space = source.id, "a conversation's hub couldn't be read; trying again in 5 seconds");
                    let gives_up = others_wait(&app);
                    if gives_up {
                        place = None;
                    }
                    if !slow && (complete || !gives_up) {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                    continue;
                }
                if named {
                    match land_held(&app, &source, &e).await {
                        Ok(()) | Err(Copying::Stopped) => {}
                        Err(Copying::Stuck) => keep(&app, &source, true).await,
                        Err(e) => {
                            tracing::error!(error = %e, space = source.id, "opening a conversation that moved here failed; it is tried again within 2 minutes");
                        }
                    }
                    return;
                }
                tracing::warn!(error = %e, space = source.id, "a conversation's hub stayed unreachable for 10 minutes; its copy here is given up");
                None
            }
            Err(Copying::Refused(e) | Copying::Invalid(e) | Copying::Unreplayable(e)) => {
                tracing::warn!(error = %e, space = source.id, "a conversation's copy here is given up");
                None
            }
            Err(Copying::TooLarge(reason)) => {
                tracing::warn!(
                    reason,
                    space = source.id,
                    "a conversation's copy here is past this server's bounds; given up"
                );
                Some(reason)
            }
            Err(Copying::Stopped) => {
                tracing::info!(
                    space = source.id,
                    "a copy landed, was dropped or was taken over elsewhere; its copier here stops"
                );
                return;
            }
            Err(Copying::Stuck) => {
                tracing::error!(
                    space = source.id,
                    "a conversation whose move names this server sent more than twice this server's bounds for a copy; kept unserved, and tried again in an hour"
                );
                keep(&app, &source, true).await;
                return;
            }
            Err(e) => {
                // Taken over by the next sweep once the lease lapses.
                tracing::error!(error = %e, space = source.id, "copying a conversation here failed; it resumes within 2 minutes");
                return;
            }
        };
        // Settling what becomes of it reads at most its log.
        place = None;
        match give_up(&app, &source, refusal).await {
            Settled::Land => unreachable_since = None,
            Settled::Done => return,
        }
    }
}

/// The copy place `source`'s copy goes on in, once it is its turn, its lease
/// renewed while it waits; `None` once the copy is no longer this copier's.
async fn wait_for_place(app: &App, source: &Source) -> Option<CopyPlace> {
    loop {
        let held = sqlx::query(
            "UPDATE spaces SET progress_at = now() WHERE id = $1 AND NOT landed AND copier = $2",
        )
        .bind(i(source.id))
        .bind(source.copier.as_slice())
        .execute(&app.pool)
        .await;
        if held.is_ok_and(|r| r.rows_affected() == 0) {
            return None;
        }
        match place_again(app, source.id, &source.from).await {
            Ok(None) => {}
            Ok(place) => return place,
            Err(e) => {
                tracing::warn!(error = %e, space = source.id, "whom a copy is for couldn't be read; it asks for its place again in 2 seconds");
            }
        }
        tokio::time::sleep(POLL).await;
    }
}

/// What a copy given up comes to.
enum Settled {
    /// Its move named it after all: the copy goes on, to land.
    Land,
    /// Dropped, kept for later, or already landed or gone.
    Done,
}

/// Drops a copy that won't land, unless a move may name it. The old hub
/// takes a move only once this server answers that the copy is complete
/// (`ready`, which notes when in `ready_at`). So the answer is withdrawn
/// first (`copied_at` cleared, which `ready` requires); a copy never
/// answered for is dropped at once. Otherwise, once a move that answer
/// let through would be stored (`move_answer_window`), the old hub's log is
/// read again: the copy lands if it names it, is dropped if not, and is
/// kept ([`keep`]) if it can't be read. `refusal`, if
/// any, is what asking again is told for an hour once it is dropped.
async fn give_up(app: &Arc<App>, source: &Source, refusal: Option<&'static str>) -> Settled {
    let withdrawn: Result<Option<Option<f64>>, sqlx::Error> = sqlx::query_scalar(
        "UPDATE spaces SET copied_at = NULL WHERE id = $1 AND NOT landed AND copier = $2
         RETURNING extract(epoch FROM now() - ready_at)::float8",
    )
    .bind(i(source.id))
    .bind(source.copier.as_slice())
    .fetch_optional(&app.pool)
    .await;
    let answered_ago = match withdrawn {
        Ok(None) => return Settled::Done,
        Ok(Some(ago)) => ago,
        Err(e) => {
            tracing::error!(error = %e, space = source.id, "a copy given up couldn't be withdrawn; it resumes within 2 minutes");
            return Settled::Done;
        }
    };
    if let Some(ago) = answered_ago {
        let window = app
            .config
            .move_answer_window
            .saturating_sub(Duration::from_secs_f64(ago.max(0.0)));
        let until = Instant::now() + window;
        while Instant::now() < until {
            tokio::time::sleep(POLL.min(until - Instant::now())).await;
            // Still this copier's.
            let held = sqlx::query(
                "UPDATE spaces SET progress_at = now() WHERE id = $1 AND NOT landed AND copier = $2",
            )
            .bind(i(source.id))
            .bind(source.copier.as_slice())
            .execute(&app.pool)
            .await;
            if held.is_ok_and(|r| r.rows_affected() == 0) {
                return Settled::Done;
            }
        }
        let mut named = false;
        let read = async {
            let mut copied = load(app, source.id).await?;
            // It was complete when answered for: no time bound applies.
            copied.complete = true;
            let read = pass_log(app, source, &mut copied).await;
            named = copied.named();
            read
        };
        match read.await {
            Err(Copying::Stopped) => return Settled::Done,
            // Stored, whatever its hub did after giving it.
            _ if named => {
                tracing::info!(
                    space = source.id,
                    "a copy given up is named by its move after all; landing it"
                );
                return Settled::Land;
            }
            Ok(()) => {}
            Err(e) => {
                tracing::warn!(error = %e, from = %source.from, space = source.id, "this server said that its copy of a conversation was complete, and its old server can't be read since: whether the conversation moved here isn't known. The copy is kept, unopened, for 90 days, and tried again in an hour");
                keep(app, source, false).await;
                return Settled::Done;
            }
        }
    }
    if let Some(reason) = refusal {
        keep_refusal(app, source, reason, NETWORK_REFUSAL_KEPT_SECONDS).await;
    }
    drop_copy(app, source).await;
    Settled::Done
}

/// Leaves a copy whose fate couldn't be settled to the sweep in an hour,
/// its answer that it is complete withdrawn; or, unless the conversation's
/// move `named` it, drops it once `VOUCHED_KEPT_DAYS` have passed since it
/// was last answered for (since it was asked for, if never). Its account may
/// have a few such copies (`MAX_VOUCHED`).
async fn keep(app: &App, source: &Source, named: bool) {
    // By a clock set ahead by mistake it would be dropped far too early.
    let named = named || !app.delivery.clock.is_sure(crate::gateway::now_seconds());
    // Whether it is still within its time; no row if it is no longer
    // this copier's.
    let kept: Result<Option<bool>, sqlx::Error> = sqlx::query_scalar(
        "UPDATE spaces SET copied_at = NULL, progress_at = CASE
                 WHEN $5 OR coalesce(ready_at, created_at) > now() - make_interval(days => $4)
                 THEN now() + make_interval(secs => $2) ELSE progress_at END
         WHERE id = $1 AND NOT landed AND copier = $3
         RETURNING $5 OR coalesce(ready_at, created_at) > now() - make_interval(days => $4)",
    )
    .bind(i(source.id))
    .bind(f64::from(KEPT_SECONDS - LEASE_SECONDS))
    .bind(source.copier.as_slice())
    .bind(VOUCHED_KEPT_DAYS)
    .bind(named)
    .fetch_optional(&app.pool)
    .await;
    match kept {
        Ok(None) => {
            tracing::info!(
                space = source.id,
                "a copy to be kept was taken over or landed meanwhile; its copier here stops"
            );
        }
        Ok(Some(false)) => {
            tracing::warn!(
                space = source.id,
                "a copy kept for 90 days after this server said that it was complete is still unsettled, its old server out of reach all that time; dropped"
            );
            drop_copy(app, source).await;
        }
        Ok(Some(true)) => {}
        Err(e) => {
            tracing::warn!(error = %e, space = source.id, "a kept copy is tried again within 2 minutes instead of an hour");
        }
    }
}

/// How much a copy holds.
#[derive(Clone, Copy, Default)]
struct Held {
    /// Bytes stored: log entries, commits, messages and files.
    bytes: u64,
    /// Those of its log among them.
    log: u64,
    messages: u64,
}

/// What a copy holds so far, as stored: what a transaction adds counts here
/// only once it is committed, so after one that failed the next pass asks
/// for the same again.
#[derive(Clone)]
pub(crate) struct Copied {
    pub state: Community,
    pub messages_after: u64,
    pub commits_after: HashMap<u64, u64>,
    held: Held,
    /// When the copy was asked for, and whether it was ever complete.
    started: std::time::SystemTime,
    complete: bool,
    /// Where it lands: once the log names it, the old hub takes no more
    /// writes, and what it stored before is copied whole.
    pub here: Hub,
    /// Whether it may lack files of messages it holds ([`fetch_missing`]).
    pub lacks: bool,
    /// Whether the log stored for it, a replica, goes on past `state` with
    /// entries that don't replay (one between them is missing, say): read
    /// from its hub again from there on ([`pass_log`]).
    pub broken: bool,
    /// Whether a failover came to be known that its messages weren't compared
    /// after yet ([`drop_lost`]).
    pub uncompared: bool,
    /// Whether the hub it follows wasn't asked for its log yet: it may know of
    /// a failover whose entry came from the hub before, which told nothing else
    /// of it.
    pub unasked: bool,
    /// How far such a failover's hub had copied, once they were.
    pub went_back_to: Option<u64>,
}

impl Copied {
    /// Whether the conversation's move names this copy.
    pub(crate) fn named(&self) -> bool {
        self.state.hub.as_ref() == Some(&self.here)
    }

    /// Replays `signed` as the log's next entry and counts it.
    pub(crate) fn take(&mut self, signed: &Signed, max_bytes: u64) -> Result<Applied, Copying> {
        let applied = self.state.apply(signed).map_err(|e| {
            Copying::Refused(format!(
                "entry {} doesn't replay: {e}",
                self.state.head_sequence + 1
            ))
        })?;
        let bytes = signed.encoded_len() as u64;
        let mut held = self.held;
        held.log = held.log.saturating_add(bytes);
        self.held = self.charge(held, max_bytes, bytes, 0)?;
        Ok(applied)
    }

    /// Its newest message is `newest` now and the last step of its groups
    /// `steps`, since it went back to what a failover's hub had, `through`.
    fn went_back(&mut self, newest: u64, steps: Vec<(u64, Option<u64>)>, through: u64) {
        self.messages_after = newest;
        for (group, last) in steps {
            match last {
                Some(last) => self.commits_after.insert(group, last),
                None => self.commits_after.remove(&group),
            };
        }
        let before = self.went_back_to.unwrap_or(u64::MAX);
        self.went_back_to = Some(before.min(through));
    }

    /// A copy that holds `state` and is to land at `here`.
    #[cfg(any(test, feature = "fuzzing"))]
    pub(crate) fn of(state: Community, here: Hub) -> Self {
        Copied {
            state,
            messages_after: 0,
            commits_after: HashMap::new(),
            held: Held::default(),
            started: std::time::SystemTime::now(),
            complete: false,
            here,
            lacks: false,
            broken: false,
            uncompared: false,
            unasked: true,
            went_back_to: None,
        }
    }

    /// `held` with `bytes` and `messages` more, for the caller to keep in
    /// `self.held` once they are stored. Refused past the bounds: those of a
    /// copy, or twice them once its move names this server, so writes
    /// made while the copy waited for its move still land and a hub
    /// sending without end still stops.
    fn charge(
        &self,
        held: Held,
        max_bytes: u64,
        bytes: u64,
        messages: u64,
    ) -> Result<Held, Copying> {
        let held = Held {
            bytes: held.bytes.saturating_add(bytes),
            log: held.log,
            messages: held.messages.saturating_add(messages),
        };
        let named = self.named();
        let factor = if named { 2 } else { 1 };
        if held.bytes > max_bytes.saturating_mul(factor)
            || held.log > MAX_LOG_BYTES as u64 * factor
            || held.messages > MAX_MESSAGES * factor
            || self.state.head_sequence >= MAX_ENTRIES * factor
        {
            return Err(if named {
                Copying::Stuck
            } else {
                Copying::TooLarge(TOO_LARGE)
            });
        }
        Ok(held)
    }

    /// Refuses a copy still incomplete `COPY_WITHIN` after it was asked
    /// for, unless its move already names this server.
    fn in_time(&self) -> Result<(), Copying> {
        let late = self.started.elapsed().unwrap_or_default() > COPY_WITHIN;
        if late && !self.complete && !self.named() {
            return Err(Copying::TooLarge(TOO_SLOW));
        }
        Ok(())
    }
}

/// One copy, from what is stored here so far to the move landing: without a
/// place, what was `complete` before takes no more than its log until then.
/// `named` tells whether the log it stored says that the conversation moved
/// here, however this ends.
async fn copy(
    app: &Arc<App>,
    source: &Source,
    place: &mut Option<CopyPlace>,
    complete: &mut bool,
    named: &mut bool,
) -> Result<(), Copying> {
    let mut copied = load(app, source.id).await?;
    let ended = copy_on(app, source, &mut copied, place, complete).await;
    *named = copied.named();
    ended
}

/// [`copy`], from what `copied` holds.
async fn copy_on(
    app: &Arc<App>,
    source: &Source,
    copied: &mut Copied,
    place: &mut Option<CopyPlace>,
    complete: &mut bool,
) -> Result<(), Copying> {
    if place.is_some() {
        pass(app, source, copied).await?;
        if !copied.named() {
            fetch_lacked(app, source, copied).await?;
        }
        if source
            .visit
            .as_ref()
            .is_some_and(|v| v.waited() < SLOW_AFTER)
        {
            app.copies.prove(&source.from, true);
        }
    } else {
        // No bound of an incomplete copy applies to it.
        copied.complete = true;
        pass_log(app, source, copied).await?;
    }
    // Its hub's log, read to the end, may name another hub by now: that is
    // the one to follow, also where the old one stops for good after this.
    if source.replica
        && let Some(hub) = &copied.state.hub
        && hub.domain != app.config.domain
        && (hub.domain != source.from || hub.space != source.space)
    {
        sqlx::query(
            "UPDATE spaces SET moved_from = $3, moved_space = $4
             WHERE id = $1 AND NOT landed AND copier = $2",
        )
        .bind(i(source.id))
        .bind(source.copier.as_slice())
        .bind(hub.domain.to_string())
        .bind(i(hub.space))
        .execute(&app.pool)
        .await?;
    }
    // Marked complete, unless its answer was withdrawn (`give_up`), which
    // is never given again: a kept copy's time ([`keep`]) counts from its
    // last answer, and an old hub asking again can't extend it.
    let marked = sqlx::query(
        "UPDATE spaces SET copied_at = CASE WHEN ready_at IS NULL THEN coalesce(copied_at, now())
                                            ELSE copied_at END
         WHERE id = $1 AND NOT landed AND copier = $2",
    )
    .bind(i(source.id))
    .bind(source.copier.as_slice())
    .execute(&app.pool)
    .await?
    .rows_affected();
    if marked == 0 {
        return Err(Copying::Stopped);
    }
    copied.complete = true;
    *complete = true;
    if source.replica {
        // Served from now on, read-only, and followed by whichever
        // process's follower takes its lease, let go here (replicas.rs).
        sqlx::query("UPDATE spaces SET progress_at = NULL WHERE id = $1 AND copier = $2")
            .bind(i(source.id))
            .bind(source.copier.as_slice())
            .execute(&app.pool)
            .await?;
        app.spaces.land(source.id).await?;
        tracing::info!(
            space = source.id,
            "a conversation's replica is complete here"
        );
        return Ok(());
    }
    let here = copied.here.clone();
    let waited = Instant::now();
    loop {
        match &copied.state.hub {
            Some(hub) if *hub == here => break,
            Some(hub) if hub.domain != source.from || hub.space != source.space => {
                return Err(Copying::Refused(
                    "the conversation moved to another server instead".into(),
                ));
            }
            _ => {}
        }
        if waited.elapsed() > app.config.move_wait {
            return Err(Copying::Refused(
                "no move followed the copy within 10 minutes".into(),
            ));
        }
        tokio::time::sleep(POLL).await;
        // Waiting for its move it needs no place, but to take more than
        // its log before that.
        if others_wait(app) {
            *place = None;
        }
        let source = &source.again();
        if place.is_some() {
            pass(app, source, copied).await?;
        } else {
            pass_log(app, source, copied).await?;
        }
    }
    match place {
        Some(_) => finish(app, &source.again(), copied, 0).await,
        None => finish_in_turn(app, source, copied, 0).await,
    }
}

/// [`finish`], in the turns kept for landings.
async fn finish_in_turn(
    app: &App,
    source: &Source,
    copied: &mut Copied,
    checked: u64,
) -> Result<(), Copying> {
    let last = source.landing(&app.copies.pulls);
    let landed = finish(app, &last, copied, checked).await;
    let over = last.visit.as_ref().is_some_and(|v| v.over());
    if landed.is_ok() || over {
        app.copies.pulls.landings.note(&source.from, over);
    }
    landed
}

/// Lands a complete replica whose stored log says that the conversation
/// moved here, as [`run`] does a copy made for a move: with what it holds,
/// once its old hub has been out of reach for `move_wait`.
pub(crate) async fn land_named(
    app: &App,
    source: &Source,
    copied: &mut Copied,
    checked: u64,
) -> Result<(), Copying> {
    let mut unreachable_since: Option<Instant> = None;
    loop {
        let e = match finish_in_turn(app, source, copied, checked).await {
            Err(Copying::Turn) => {
                unreachable_since = None;
                progress(app, source, copied).await?;
                continue;
            }
            Err(e) if e.passes() || e.is_the_hubs() => e,
            ended => return ended,
        };
        if matches!(e, Copying::Later(_)) {
            unreachable_since = None;
        }
        let since = *unreachable_since.get_or_insert_with(Instant::now);
        if since.elapsed() > app.config.move_wait {
            return land_held(app, source, &e).await;
        }
        tracing::info!(error = %e, space = source.id, "a conversation moved here, and its old hub couldn't be read to the end; trying again");
        progress(app, source, copied).await?;
        let wait = match e {
            Copying::Later(wait) => wait.clamp(Duration::from_secs(5), MAX_LATER),
            _ => Duration::from_secs(5),
        };
        tokio::time::sleep(wait).await;
    }
}

/// Lands a copy its move names: takes the last of what the old hub stored,
/// once writes let past its checks just before the move are in, and every
/// message its list of ids after `checked` shows the copy lacks.
pub(crate) async fn finish(
    app: &App,
    source: &Source,
    copied: &mut Copied,
    mut checked: u64,
) -> Result<(), Copying> {
    tokio::time::sleep(GRACE).await;
    // Its log ends with the move, and its hub takes no more statuses either:
    // read first, since files may use up the time this hub is given.
    pass_statuses(app, source, copied).await?;
    pass(app, source, copied).await?;
    let newest = copied.messages_after;
    fill_gaps(app, source, copied, &mut checked, newest).await?;
    if let Some(Lack::Turn) = fetch_lacked(app, source, copied).await? {
        return Err(Copying::Turn);
    }
    land(app, source, &copied.state, true).await?;
    if copied.lacks {
        tracing::error!(
            space = source.id,
            "a conversation moved here without some of its files; they are fetched hourly for as long as its old server keeps them, a week: make room for files now"
        );
    }
    tracing::info!(space = source.id, "a conversation moved here");
    Ok(())
}

/// Serves copy `source.id`, whose stored log says that the conversation
/// moved here, with what it holds: its old hub takes no more writes, and has
/// been out of reach (`why`) for as long as a copier waits for one, so
/// nobody could write anywhere until then.
async fn land_held(app: &App, source: &Source, why: &Copying) -> Result<(), Copying> {
    let copied = load(app, source.id).await?;
    if copied.broken {
        delete_entries_from(app, source, copied.state.head_sequence + 1).await?;
    }
    land(app, source, &copied.state, false).await?;
    tracing::error!(error = %why, from = %source.from, space = source.id, "a conversation moved here, and its old server couldn't be read to the end for 10 minutes since: it is open here with what was copied. What was sent there shortly before it moved, and some files, may be missing");
    Ok(())
}

/// Fetches what the copy lacks since an earlier pass. One whose move names
/// it goes on without what can't be had now, as `copied.lacks` then says:
/// the conversation has no other hub, so holding it back would keep
/// everyone out of it, and it was whole when its old hub took the move.
/// Why it still lacks any, if it does.
pub(crate) async fn fetch_lacked(
    app: &App,
    source: &Source,
    copied: &mut Copied,
) -> Result<Option<Lack>, Copying> {
    if !copied.lacks {
        return Ok(None);
    }
    let lack = fetch_missing(app, source, Some(copied), 0, u64::MAX).await?;
    copied.lacks = lack.is_some();
    match lack {
        Some(lack) if !source.replica && !copied.named() => Err(lack.unfinished()),
        None => {
            tracing::info!(space = source.id, "a copy has all its files now");
            Ok(None)
        }
        lack => Ok(lack),
    }
}

/// Replays the governance log a copy `id` stored, through entry
/// `through`: `None` where it holds no entry yet; `Corrupt` where an entry
/// doesn't decode or replay, since every entry was checked before it was
/// stored.
pub(crate) async fn replay(
    app: &App,
    id: u64,
    through: i64,
) -> Result<Option<Community>, ServerError> {
    match replay_prefix(app, id, through).await? {
        Some(Replayed {
            broken: Some(e), ..
        }) => Err(e),
        Some(replayed) => Ok(Some(replayed.state)),
        None => Ok(None),
    }
}

/// What a stored log says, as far as it replays.
struct Replayed {
    state: Community,
    /// Why it goes no further, if it doesn't.
    broken: Option<ServerError>,
}

/// As [`replay`], as far as the log replays, and why it does no further. A
/// long log takes seconds: on a thread of its own, not one that serves.
async fn replay_prefix(app: &App, id: u64, through: i64) -> Result<Option<Replayed>, ServerError> {
    let mut replayed = None;
    let mut after = -1;
    loop {
        let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT sequence, entry FROM governance_log
             WHERE space = $1 AND sequence > $2 AND sequence <= $3 ORDER BY sequence LIMIT $4",
        )
        .bind(i(id))
        .bind(after)
        .bind(through)
        .bind(REPLAY_PAGE)
        .fetch_all(&app.pool)
        .await?;
        let last = (rows.len() as i64) < REPLAY_PAGE;
        after = rows.last().map_or(after, |(sequence, _)| *sequence);
        replayed = tokio::task::spawn_blocking(move || replay_page(id, replayed, rows))
            .await
            .map_err(|e| ServerError::Corrupt(format!("replaying space {id} stopped: {e}")))??;
        if last || replayed.as_ref().is_none_or(|r| r.broken.is_some()) {
            return Ok(replayed);
        }
    }
}

/// Goes on with `replayed`, what the log of copied space `id` said so far, by
/// its next entries.
fn replay_page(
    id: u64,
    mut replayed: Option<Replayed>,
    rows: Vec<(i64, Vec<u8>)>,
) -> Result<Option<Replayed>, ServerError> {
    let corrupt = |e: String| ServerError::Corrupt(format!("copied space {id}: {e}"));
    for (_, entry) in rows {
        let entry = Signed::decode(entry.as_slice()).map_err(|e| corrupt(e.to_string()));
        let Some(Replayed { state, broken }) = &mut replayed else {
            let (state, _) = Community::found(&entry?).map_err(|e| corrupt(e.to_string()))?;
            replayed = Some(Replayed {
                state,
                broken: None,
            });
            continue;
        };
        let applied = entry.and_then(|entry| {
            let after = state.head_sequence;
            let applied = state.apply(&entry);
            applied.map_err(|e| corrupt(format!("after entry {after}: {e}")))
        });
        if let Err(e) = applied {
            *broken = Some(e);
            break;
        }
    }
    Ok(replayed)
}

/// Replays what a copy stored so far: of a replica whose log is broken, as
/// far as it replays, since its hub holds the rest.
pub(crate) async fn load(app: &App, id: u64) -> Result<Copied, Copying> {
    let Some(Replayed { state, broken }) = replay_prefix(app, id, i64::MAX).await? else {
        return Err(Copying::Refused("the copy holds no log".into()));
    };
    if let Some(e) = broken.as_ref() {
        let replica: Option<bool> =
            sqlx::query_scalar("SELECT replica AND NOT landed FROM spaces WHERE id = $1")
                .bind(i(id))
                .fetch_optional(&app.pool)
                .await?;
        if replica != Some(true) {
            return Err(Copying::Server(broken.expect("just seen")));
        }
        tracing::warn!(error = %e, space = id, "the log of a conversation's copy here is broken; it is read from its hub again from there on");
    }
    let messages_after: Option<i64> =
        sqlx::query_scalar("SELECT max(id) FROM messages WHERE space = $1 AND id > 0")
            .bind(i(id))
            .fetch_one(&app.pool)
            .await?;
    let commits: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT g.channel, least(max(c.epoch), g.epoch - 1)
         FROM groups g JOIN group_commits c USING (space, channel)
         WHERE space = $1 AND g.epoch > 0 GROUP BY g.channel, g.epoch",
    )
    .bind(i(id))
    .fetch_all(&app.pool)
    .await?;
    let (log, others, messages, started, complete, uncompared, lacks): (
        i64,
        i64,
        i64,
        i64,
        bool,
        bool,
        bool,
    ) = sqlx::query_as(concat!(
        "SELECT (SELECT coalesce(sum(length(entry)), 0) FROM governance_log
                 WHERE space = s.id AND sequence <= $2)::bigint,
                ((SELECT coalesce(sum(length(commit) + coalesce(length(welcome), 0)
                   + coalesce(length(tree), 0)), 0) FROM group_commits WHERE space = s.id)
              + (SELECT coalesce(sum(length(envelope)), 0) FROM messages WHERE space = s.id)
              + (SELECT coalesce(sum(size), 0) FROM blobs WHERE space = s.id))::bigint,
                (SELECT count(*) FROM messages WHERE space = s.id),
                extract(epoch FROM created_at)::bigint, copied_at IS NOT NULL,
                EXISTS (SELECT 1 FROM takeovers WHERE space = s.id AND NOT compared),
                EXISTS (SELECT 1 FROM messages WHERE space = s.id
                  AND id > 0 AND unlisted IS NOT NULL AND deleted_hash IS NULL)
                OR EXISTS (SELECT 1 FROM blobs WHERE space = s.id AND ",
        lacked!(),
        ")
         FROM spaces s WHERE id = $1",
    ))
    .bind(i(id))
    // What doesn't replay is read again, and counts then.
    .bind(i(state.head_sequence))
    .fetch_one(&app.pool)
    .await?;
    Ok(Copied {
        state,
        messages_after: messages_after.map_or(0, u),
        commits_after: commits.into_iter().map(|(g, e)| (u(g), u(e))).collect(),
        held: Held {
            bytes: u(log) + u(others),
            log: u(log),
            messages: u(messages),
        },
        started: std::time::UNIX_EPOCH + Duration::from_secs(u(started)),
        complete,
        here: Hub {
            domain: app.config.domain.clone(),
            space: id,
        },
        lacks,
        broken: broken.is_some(),
        uncompared,
        unasked: true,
        went_back_to: None,
    })
}

/// Renews this copier's lease, if the copy is still within its time and
/// still this copier's to copy: another copier that took over after the
/// lease lapsed may hold it, or have landed or dropped it.
pub(crate) async fn progress(app: &App, source: &Source, copied: &Copied) -> Result<(), Copying> {
    copied.in_time()?;
    let marked = sqlx::query(
        "UPDATE spaces SET progress_at = now() WHERE id = $1 AND NOT landed AND copier = $2",
    )
    .bind(i(source.id))
    .bind(source.copier.as_slice())
    .execute(&app.pool)
    .await?
    .rows_affected();
    if marked == 0 {
        return Err(Copying::Stopped);
    }
    Ok(())
}

/// Begins a transaction that writes to the copy, holding the space's row
/// shared while the copy is still this copier's: a copier taking it over
/// ([`resume`]) or landing it ([`land`]) waits for the write in flight,
/// and once either has, this copier writes nothing more. The lease alone
/// can't fence it: a copier can stall past its lease between renewing it
/// and writing what it pulled.
pub(crate) async fn begin_write(
    app: &App,
    source: &Source,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, Copying> {
    let mut tx = app.pool.begin().await?;
    let mine: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM spaces WHERE id = $1 AND NOT landed AND copier = $2 FOR SHARE",
    )
    .bind(i(source.id))
    .bind(source.copier.as_slice())
    .fetch_optional(&mut *tx)
    .await?;
    if mine.is_none() {
        return Err(Copying::Stopped);
    }
    Ok(tx)
}

/// Takes the log entries the old hub stored since the last pass, each
/// checked by replay before it is stored, and its attestations.
pub(crate) async fn pass_log(
    app: &App,
    source: &Source,
    copied: &mut Copied,
) -> Result<(), Copying> {
    let id = source.id;
    let max_bytes = app.config.move_max_bytes;
    loop {
        let path = format!(
            "{}?after={}&copy={id}",
            source.path("log"),
            copied.state.head_sequence
        );
        let page: pb::PeerLog = pull_held(app, source, copied, &path).await?;
        if page.entries.is_empty() {
            if copied.broken {
                // Whole again, up to where its hub's ends.
                delete_entries_from(app, source, copied.state.head_sequence + 1).await?;
                copied.broken = false;
            }
            copied.uncompared |= store_attestations(app, source, &copied.state, &page).await?;
            if copied.uncompared {
                drop_lost(app, source, copied).await?;
            }
            copied.unasked = false;
            return Ok(());
        }
        // Taken in once the page is stored: a page refused half way, or a
        // write that failed, leaves the copy where it was.
        let mut next = copied.clone();
        let mut tx = begin_write(app, source).await?;
        for signed in &page.entries {
            let applied = next.take(signed, max_bytes)?;
            if copied.broken {
                replace_other(&mut tx, id, applied.sequence, signed).await?;
            }
            store_entry(&mut tx, id, applied.sequence, signed).await?;
            if let Effect::MessageDeleted {
                channel,
                message_id,
            } = &applied.effect
            {
                crate::delivery::delete_message(&mut tx, i(id), *channel, message_id).await?;
            }
        }
        if !page.undone.is_empty() && next.named() {
            // Its members are held to it once this copy lands.
            let undone = pb::LostBranch {
                entries: page.undone,
            };
            sqlx::query("UPDATE spaces SET lost_side = $2 WHERE id = $1")
                .bind(i(id))
                .bind(undone.encode_to_vec())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        let back = page.entries.last().and_then(crate::failover::failover_move);
        if back.is_some() && next.named() && !copied.named() {
            tracing::warn!(
                space = id,
                from = %source.from,
                "this server had taken a conversation over and was put back to before that; the server it took it from handed the takeover back, and it goes on here"
            );
        }
        *copied = next;
    }
}

/// Makes room for entry `signed` of a replica's broken log, where another
/// is stored in its place: that one and all after it go.
async fn replace_other(
    tx: &mut sqlx::PgConnection,
    id: u64,
    sequence: u64,
    signed: &Signed,
) -> Result<(), ServerError> {
    sqlx::query(
        "DELETE FROM governance_log WHERE space = $1 AND sequence >= $2
           AND EXISTS (SELECT 1 FROM governance_log
                       WHERE space = $1 AND sequence = $2 AND entry <> $3)",
    )
    .bind(i(id))
    .bind(i(sequence))
    .bind(signed.encode_to_vec())
    .execute(tx)
    .await?;
    Ok(())
}

/// Deletes the entries of `source`'s copy from `sequence` on.
async fn delete_entries_from(app: &App, source: &Source, sequence: u64) -> Result<(), Copying> {
    let mut tx = begin_write(app, source).await?;
    sqlx::query("DELETE FROM governance_log WHERE space = $1 AND sequence >= $2")
        .bind(i(source.id))
        .bind(i(sequence))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Takes everything the old hub stored since the last pass: the log, the
/// groups and their commits, the messages with their files, and the
/// attestations.
pub(crate) async fn pass(app: &App, source: &Source, copied: &mut Copied) -> Result<(), Copying> {
    pass_log(app, source, copied).await?;
    pass_groups(app, source, copied).await?;
    pass_messages(app, source, copied).await
}

/// Leaves of `groups` those a log up to entry `head` can hold.
pub(crate) fn keep_known(groups: &mut pb::PeerGroups, head: u64) {
    let name = |name: u64| name <= head.saturating_mul(2);
    groups.groups.retain(|g| name(g.name));
    groups
        .segments
        .retain(|s| s.channel <= head && name(s.group_name));
}

/// No step of a group past this is taken from another server. Steps are
/// counted on from there: by what a group had in others before, by one for
/// each change, by 2^20 for each it lacks some and by 2^20 for each minute
/// since 2026 for each restore. The sum of any two up to here, and of 2^42
/// such minutes, is still a number the database holds.
const MAX_STEP: u64 = 1 << 61;

/// Whether every step and entry `groups` names is one to go on from.
fn steps_in_bounds(groups: &pb::PeerGroups) -> bool {
    let groups_are = groups.groups.iter().all(|g| {
        [g.epoch, g.start_epoch, g.head_sequence]
            .iter()
            .all(|n| *n <= MAX_STEP)
    });
    groups_are
        && groups.segments.iter().all(|s| {
            [s.channel_start, s.group_start, s.ended_at_head]
                .iter()
                .all(|n| *n <= MAX_STEP)
        })
}

/// Takes the groups as the old hub holds them now, and their commits
/// since the last pass.
pub(crate) async fn pass_groups(
    app: &App,
    source: &Source,
    copied: &mut Copied,
) -> Result<(), Copying> {
    let id = source.id;
    let max_bytes = app.config.move_max_bytes;
    // The groups, as the old hub holds them now.
    let mut groups: pb::PeerGroups = pull_held(app, source, copied, &source.path("groups")).await?;
    if groups.groups.len() + groups.segments.len() > MAX_GROUP_ROWS {
        return Err(Copying::Refused(format!(
            "it lists more than {MAX_GROUP_ROWS} groups and segments"
        )));
    }
    if !steps_in_bounds(&groups) {
        return Err(Copying::Refused(
            "it names a step of a group past what any server gives".into(),
        ));
    }
    // A channel's id is the entry that made it: only those of the log, read
    // again if it grew meanwhile. A group is named by a channel, or by one
    // past the highest of them and their groups.
    let newest = |groups: &pb::PeerGroups| groups.segments.iter().map(|s| s.channel).max();
    if newest(&groups) > Some(copied.state.head_sequence) {
        pass_log(app, source, copied).await?;
    }
    let head = copied.state.head_sequence;
    keep_known(&mut groups, head);
    // Each group's commits since the last pass, before the step it is at: were
    // the hub gone in between, the group would wait here for steps nobody has.
    for g in &groups.groups {
        if steps_of(&copied.commits_after, g.name) >= g.epoch {
            // Nothing new since the last pass.
            continue;
        }
        let mut tx = begin_write(app, source).await?;
        sqlx::query(
            "INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch)
             VALUES ($1, $2, 0, 0, 0) ON CONFLICT DO NOTHING",
        )
        .bind(i(id))
        .bind(i(g.name))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        loop {
            let after = copied.commits_after.get(&g.name);
            let path = match after {
                Some(a) => format!("{}?group={}&after={a}", source.path("events"), g.name),
                None => format!("{}?group={}", source.path("events"), g.name),
            };
            let page: pb::PeerCommits = pull_held(app, source, copied, &path).await?;
            let Some(last) = page.commits.last().map(|c| c.epoch) else {
                break;
            };
            if !steps_go_on(&page, after.copied()) {
                return Err(Copying::Refused(format!(
                    "the steps of group {} don't go on from the last one taken",
                    g.name
                )));
            }
            let mut held = copied.held;
            let mut tx = begin_write(app, source).await?;
            let now = crate::gateway::now_seconds();
            // One ordered since the groups were listed comes with the next pass.
            for c in page.commits.iter().filter(|c| c.epoch < g.epoch) {
                let stored = sqlx::query(
                    "INSERT INTO group_commits (space, channel, epoch, commit, welcome, tree, head_sequence, created_at)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, to_timestamp($8))
                     ON CONFLICT (space, channel, epoch) DO NOTHING",
                )
                .bind(i(id))
                .bind(i(g.name))
                .bind(i(c.epoch))
                .bind(&c.commit)
                .bind(c.has_welcome.then_some(&c.welcome))
                .bind(c.has_tree.then_some(&c.tree))
                .bind(i(c.head_sequence))
                .bind(c.created_at.min(now) as f64)
                .execute(&mut *tx)
                .await?
                .rows_affected();
                if stored > 0 {
                    let bytes = c.commit.len() + c.welcome.len() + c.tree.len();
                    held = copied.charge(held, max_bytes, bytes as u64 + ROW_BYTES, 0)?;
                }
            }
            tx.commit().await?;
            copied.held = held;
            copied.commits_after.insert(g.name, last.min(g.epoch - 1));
            if last + 1 >= g.epoch {
                break;
            }
        }
    }
    let mut tx = begin_write(app, source).await?;
    let names: Vec<i64> = groups.groups.iter().map(|g| i(g.name)).collect();
    // A group gone there goes here, with its commits.
    sqlx::query("DELETE FROM groups WHERE space = $1 AND NOT channel = ANY($2)")
        .bind(i(id))
        .bind(&names)
        .execute(&mut *tx)
        .await?;
    // Only what changed is written, and counted: a hub may say at every
    // round that its groups moved.
    let group = |f: fn(&pb::PeerGroup) -> u64| -> Vec<i64> {
        groups.groups.iter().map(|g| i(f(g))).collect()
    };
    let mut written = sqlx::query(
        "INSERT INTO groups AS held (space, channel, epoch, head_sequence, start_epoch)
         SELECT DISTINCT ON (n) $1, n, e, h, s FROM unnest($2::bigint[], $3::bigint[], $4::bigint[], $5::bigint[]) AS t(n, e, h, s)
         ON CONFLICT (space, channel) DO UPDATE SET epoch = EXCLUDED.epoch,
           head_sequence = EXCLUDED.head_sequence, start_epoch = EXCLUDED.start_epoch
         WHERE (held.epoch, held.head_sequence, held.start_epoch)
           <> (EXCLUDED.epoch, EXCLUDED.head_sequence, EXCLUDED.start_epoch)",
    )
    .bind(i(id))
    .bind(&names)
    .bind(group(|g| g.epoch))
    .bind(group(|g| g.head_sequence))
    .bind(group(|g| g.start_epoch))
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let segment = |f: fn(&pb::PeerSegment) -> u64| -> Vec<i64> {
        groups.segments.iter().map(|s| i(f(s))).collect()
    };
    let (channels, starts) = (segment(|s| s.channel), segment(|s| s.channel_start));
    sqlx::query(
        "DELETE FROM group_segments WHERE space = $1 AND (channel, channel_start) NOT IN
           (SELECT * FROM unnest($2::bigint[], $3::bigint[]))",
    )
    .bind(i(id))
    .bind(&channels)
    .bind(&starts)
    .execute(&mut *tx)
    .await?;
    let ended: Vec<Option<i64>> = groups
        .segments
        .iter()
        .map(|s| s.ended.then_some(i(s.ended_at_head)))
        .collect();
    written += sqlx::query(
        "INSERT INTO group_segments AS held
           (space, channel, channel_start, group_name, group_start, ended_at_head)
         SELECT DISTINCT ON (c, cs) $1, c, cs, n, s, e
         FROM unnest($2::bigint[], $3::bigint[], $4::bigint[], $5::bigint[], $6::bigint[]) AS t(c, cs, n, s, e)
         ON CONFLICT (space, channel, channel_start) DO UPDATE SET group_name = EXCLUDED.group_name,
           group_start = EXCLUDED.group_start, ended_at_head = EXCLUDED.ended_at_head
         WHERE (held.group_name, held.group_start, held.ended_at_head)
           IS DISTINCT FROM (EXCLUDED.group_name, EXCLUDED.group_start, EXCLUDED.ended_at_head)",
    )
    .bind(i(id))
    .bind(&channels)
    .bind(&starts)
    .bind(segment(|s| s.group_name))
    .bind(segment(|s| s.group_start))
    .bind(ended)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let held = copied.charge(copied.held, max_bytes, written * ROW_BYTES, 0)?;
    tx.commit().await?;
    copied.held = held;
    let steps = groups.groups.iter();
    copied.commits_after = steps
        .filter_map(|g| Some((g.name, g.epoch.checked_sub(1)?)))
        .collect();
    Ok(())
}

/// How many steps of `group` were taken, by the last of each group's `after`.
pub(crate) fn steps_of(after: &HashMap<u64, u64>, group: u64) -> u64 {
    after.get(&group).map_or(0, |last| last + 1)
}

/// A group this much further than the last step stored, and than where it last
/// began again, was moved on before, by a restore ([`crate::db`]) or by
/// [`settle_steps`]; one less far lacks steps.
const STEPS_LACKING: i64 = 1 << 19;

/// Where `space` lacks steps that a group of it took, as it becomes the
/// conversation's hub: its copier stopped before it had them all, or before
/// the group got to where they are. A device still on its way there would
/// wait for steps nobody has. So the group goes on as far ahead as after a
/// restore, for apps to take it for lost, keep its keys and start it again: no
/// step is given twice, and what was sent under those that are lost stays
/// readable to whoever has their keys. Whether any group was moved on.
pub async fn settle_steps(tx: &mut sqlx::PgConnection, space: i64) -> Result<bool, sqlx::Error> {
    // Another process may order a step now: seen by what follows.
    sqlx::query("SELECT 1 FROM groups WHERE space = $1 FOR UPDATE")
        .bind(space)
        .execute(&mut *tx)
        .await?;
    // Whoever took these is ahead of the group: were others to take different
    // ones up to there, neither would notice.
    let mut groups: Vec<i64> = sqlx::query_scalar(
        "DELETE FROM group_commits c USING groups g
         WHERE g.space = $1 AND c.space = g.space AND c.channel = g.channel AND c.epoch >= g.epoch
         RETURNING c.channel",
    )
    .bind(space)
    .fetch_all(&mut *tx)
    .await?;
    type Lacking = (i64, Option<i64>, Option<Vec<u8>>);
    let lacking: Vec<Lacking> = sqlx::query_as(
        "SELECT g.channel, held.next, l.entry
         FROM groups g
         CROSS JOIN LATERAL (
             SELECT max(epoch) + 1 AS next FROM group_commits c
             WHERE c.space = g.space AND c.channel = g.channel) held
         LEFT JOIN governance_log l ON l.space = g.space AND l.sequence = g.head_sequence
         WHERE g.space = $1 AND coalesce(held.next, 0) < g.epoch
           AND g.epoch - greatest(held.next, g.start_epoch) < $2",
    )
    .bind(space)
    .bind(STEPS_LACKING)
    .fetch_all(&mut *tx)
    .await?;
    // Where none is held, they may all have gone by their age. Not where the
    // change they were made after is younger than that.
    let kept = moose_mls_wire::encryption::COMMITS_KEPT_DAYS * 86_400;
    let since = crate::gateway::now_seconds().saturating_sub(kept);
    let lacks = |(_, held, entry): &Lacking| {
        held.is_some()
            || entry
                .as_ref()
                .and_then(|entry| Signed::decode(&entry[..]).ok())
                .and_then(|entry| pb::CommunityEntry::decode(&entry.body[..]).ok())
                .is_some_and(|entry| entry.created_at > since)
    };
    groups.extend(lacking.iter().filter(|g| lacks(g)).map(|g| g.0));
    if groups.is_empty() {
        return Ok(false);
    }
    start_again(tx, space, &groups).await?;
    Ok(true)
}

/// Moves `groups` of `space` on so far that apps start them again. One past
/// what is taken from another server ([`MAX_STEP`]) stays where it is.
async fn start_again(
    tx: &mut sqlx::PgConnection,
    space: i64,
    groups: &[i64],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE groups SET epoch = epoch + $3
         WHERE space = $1 AND channel = ANY($2) AND epoch <= $4",
    )
    .bind(space)
    .bind(groups)
    .bind(i(crate::delivery::EPOCHS_APART))
    .bind(i(2 * MAX_STEP))
    .execute(tx)
    .await?;
    Ok(())
}

/// Whether a page of a group's commits asked for after step `after` is in
/// order, all of it after that step and within what can be stored: only then
/// does each page bring the copy nearer to its end.
fn steps_go_on(page: &pb::PeerCommits, after: Option<u64>) -> bool {
    let steps = &page.commits;
    steps.windows(2).all(|w| w[0].epoch < w[1].epoch)
        && steps
            .first()
            .is_some_and(|c| after.is_none_or(|after| c.epoch > after))
        && steps.last().is_some_and(|c| c.epoch <= MAX_STEP)
}

/// Takes the messages after the highest id copied, with the files they
/// carry.
pub(crate) async fn pass_messages(
    app: &App,
    source: &Source,
    copied: &mut Copied,
) -> Result<(), Copying> {
    loop {
        let path = format!(
            "{}?after={}",
            source.path("messages"),
            copied.messages_after
        );
        let page: pb::PeerMessages = pull_held(app, source, copied, &path).await?;
        if page.through <= copied.messages_after {
            break;
        }
        store_messages(app, source, copied, copied.messages_after, &page).await?;
        copied.messages_after = page.through;
    }
    Ok(())
}

/// Refuses a page of messages asked for after id `after` whose ids are out
/// of order or not after it, or a file in it that none of them carries.
pub(crate) fn check_page(page: &pb::PeerMessages, after: u64) -> Result<(), Copying> {
    let ordered = page.messages.windows(2).all(|w| w[0].id < w[1].id)
        && page.messages.first().is_some_and(|m| m.id > after)
        && page.messages.last().map(|m| m.id) == Some(page.through);
    if !ordered {
        return Err(Copying::Refused(format!(
            "a page of messages after id {after} isn't in order or doesn't end at its id {}",
            page.through
        )));
    }
    let carried = |b: &pb::PeerBlob| {
        b.id.len() == 16
            && b.read_hash.len() == 32
            && b.size > 0
            && i64::try_from(b.size).is_ok()
            && b.release.is_empty()
            && !b.list
            && page
                .messages
                .binary_search_by_key(&b.message, |m| m.id)
                // A release's files are listed apart.
                .is_ok_and(|at| page.messages[at].release.is_empty())
    };
    let released = page.messages.iter().all(|m| match m.release.len() {
        0 => m.files == 0 && !m.adds_files,
        16 => m.files <= MOST_LISTED,
        _ => false,
    });
    if !released {
        return Err(Copying::Refused(
            "a release listed with a page of messages is malformed or has too many files".into(),
        ));
    }
    let most = page.messages.len() * crate::media::MAX_ATTACHMENTS;
    if page.blobs.len() > most || !page.blobs.iter().all(carried) {
        return Err(Copying::Refused(
            "a file listed with a page of messages is malformed or none of them carries it".into(),
        ));
    }
    Ok(())
}

/// Stores a page of messages read after id `after` as they came, with a
/// note of each file they carry, in one transaction, then fetches the
/// files: a copy stopped anywhere knows which it lacks
/// ([`fetch_missing`]). Refused unless its ids are in order, in
/// (`after`, `through`], and within what this server gives out
/// ([`id_ceiling`]): they keep their ids here, and the server's message
/// id sequence is moved past them when the copy lands.
async fn store_messages(
    app: &App,
    source: &Source,
    copied: &mut Copied,
    after: u64,
    page: &pb::PeerMessages,
) -> Result<(), Copying> {
    let max_bytes = app.config.move_max_bytes;
    let mut held = copied.held;
    let mut tx = begin_write(app, source).await?;
    check_page(page, after)?;
    let ceiling = copy_ceiling(&mut tx).await?;
    if page.through > ceiling {
        return Err(Copying::Refused(format!(
            "message id {} is past {ceiling}, the highest this server takes from another",
            page.through
        )));
    }
    let now = crate::gateway::now_seconds();
    // Messages whose time was over before they came: only their places are
    // kept, for the sweep here to clear like any.
    let mut over: HashSet<u64> = HashSet::new();
    let any_aside = crate::aside::any(&mut tx, i(source.id)).await?;
    // Only a community has libraries.
    if copied.state.is_conversation() && page.messages.iter().any(|m| !m.release.is_empty()) {
        return Err(Copying::Refused(
            "it lists a release in a conversation, which has none".into(),
        ));
    }
    for m in &page.messages {
        // Later than now by more than two clocks may differ, it would stay
        // past every time set for it, and hold up whatever goes by the newest.
        let server_time = m.server_time.min(now + peer::SIGNED_WITHIN);
        let ordinary = !m.control && !m.pins && m.deletes.is_empty();
        let expires_at =
            crate::expiry::expires_at(server_time, m.disappears_after).filter(|_| ordinary);
        let mut envelope = m.envelope.as_slice();
        let mut deleted_hash = (m.deleted_hash.len() == 32).then(|| m.deleted_hash.clone());
        if app.delivery.clock.over(expires_at, now) {
            over.insert(m.id);
            deleted_hash.get_or_insert_with(|| Sha256::digest(envelope).to_vec());
            envelope = &[];
        }
        // A hub from before 0.10 names the senders of a conversation's
        // messages, and one from before 0.15 those of a community's control
        // messages: they aren't kept here either.
        let named = !m.sender_device.is_empty();
        let unkept_control = named && m.control && !copied.state.is_conversation();
        let nameless = named
            && copied.state.is_conversation()
            && !crate::delivery::keeps_sender(
                copied
                    .state
                    .channels
                    .get(&m.channel)
                    .is_some_and(|c| c.slowmode_seconds > 0),
                ordinary,
                &m.delete_tag,
            );
        let (sender_device, send_id) = if nameless {
            let id = crate::delivery::sealed_send_id(&m.send_id, &m.delete_tag);
            (&[][..], id)
        } else if unkept_control {
            let id = crate::delivery::control_send_id(&m.send_id, &m.sender_device);
            (&[][..], id)
        } else {
            (m.sender_device.as_slice(), m.send_id.clone())
        };
        // Two devices' messages may come to one send id once neither names
        // its sender: the first keeps it, and both are stored. So are two
        // of one device, if a hub sends them.
        let sent = (!m.send_id.is_empty()).then_some(send_id);
        let met = crate::aside::Met {
            id: i(m.id),
            channel: i(m.channel),
            thread: i(m.thread),
            sender: sender_device,
            send_id: sent.as_deref(),
            envelope,
            deleted: deleted_hash.as_deref(),
        };
        if any_aside {
            crate::aside::met(&mut tx, i(source.id), &met).await?;
        }
        // Its files are noted once they are read ([`list_releases`]).
        let unlisted = (m.files > 0 && deleted_hash.is_none()).then_some(m.files as i32);
        let kept: Option<bool> = sqlx::query_scalar(
            "INSERT INTO messages (space, id, channel, sender_device, epoch, envelope, server_time, control, send_id, thread, pins,
                                   delete_tag, deletes, deleted_hash, expires_at, headline, release, unlisted, adds_files)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8,
                     CASE WHEN NOT EXISTS (SELECT 1 FROM messages
                               WHERE space = $1 AND sender_device = $4 AND send_id = $9) THEN $9 END,
                     $10, $11, $12, $13, $14, $15, $16, $17, $18, $19)
             ON CONFLICT (space, id) DO NOTHING
             RETURNING send_id IS NOT DISTINCT FROM $9",
        )
        .bind(i(source.id))
        .bind(i(m.id))
        .bind(i(m.channel))
        .bind(sender_device)
        .bind(i(m.epoch))
        .bind(envelope)
        .bind(i(server_time))
        .bind(m.control)
        .bind(&sent)
        .bind(i(m.thread))
        .bind(m.pins)
        .bind((m.delete_tag.len() == 32).then_some(&m.delete_tag))
        .bind(crate::delivery::stored_deletes(&m.deletes))
        .bind(deleted_hash)
        .bind(expires_at)
        // None without a thread, as a hub takes it.
        .bind(m.headline && m.thread != 0)
        .bind((!m.release.is_empty()).then_some(&m.release))
        .bind(unlisted)
        .bind(m.adds_files)
        .fetch_optional(&mut *tx)
        .await?;
        let stored = u64::from(kept.is_some());
        if let (Some(false), Some(sent), false) = (kept, &sent, nameless || unkept_control) {
            sent_again(&mut tx, source.id, sender_device, sent, m.id).await?;
        }
        if !m.deletes.is_empty() && m.deletes.len() <= moose_log::deletion::MAX_DELETIONS {
            crate::delivery::delete_own(
                &mut tx,
                i(source.id),
                i(m.channel),
                &m.deletes,
                crate::delivery::Own::Copy,
            )
            .await
            .map_err(|e| Copying::Refused(format!("a deletion couldn't be copied: {e:?}")))?;
        }
        held = copied.charge(held, max_bytes, envelope.len() as u64 * stored, stored)?;
    }
    if !over.is_empty() {
        let over: Vec<i64> = over.iter().map(|id| i(*id)).collect();
        crate::delivery::mark_deleted(&mut tx, i(source.id), &over).await?;
    }
    for blob in page.blobs.iter().filter(|b| !over.contains(&b.message)) {
        let nameless;
        let blob = if copied.state.is_conversation() {
            nameless = pb::PeerBlob {
                uploader: Vec::new(),
                ..blob.clone()
            };
            &nameless
        } else {
            blob
        };
        match app.media.note_missing(&mut tx, source.id, blob).await? {
            Noted::Missing => held = copied.charge(held, max_bytes, blob.size, 0)?,
            Noted::Known => {}
            Noted::Busy => {
                return Err(Copying::Unreachable(
                    "a file of an earlier copy is being deleted here".into(),
                ));
            }
        }
    }
    tx.commit().await?;
    copied.held = held;
    if page.blobs.is_empty() && page.messages.iter().all(|m| m.files == 0) {
        return Ok(());
    }
    if copied.named() {
        // The conversation is closed until it lands: its files come last
        // (`finish`), once everything else is here.
        copied.lacks = true;
        return Ok(());
    }
    match fetch_missing(app, source, Some(copied), after, page.through).await? {
        // A replica's later messages are worth keeping without a file.
        Some(why) if source.replica => {
            if !copied.lacks && !matches!(why, Lack::Turn) {
                tracing::warn!(
                    ?why,
                    space = source.id,
                    "a copy goes on without some of its files; they are tried again until it has them"
                );
            }
            copied.lacks = true;
            Ok(())
        }
        Some(lack) => Err(lack.unfinished()),
        None => Ok(()),
    }
}

/// How far back a copy may hold messages that a hub which came to be it, or
/// came back from a backup, doesn't: before that, its word deletes none.
const LOST_WITHIN: i64 = 7 * 86_400;

/// Message `id` of copy `space` was stored beside another with its send id,
/// which no hub holds twice: the hub lost that one, and its sender's app sent
/// it again.
async fn sent_again(
    tx: &mut sqlx::PgConnection,
    space: u64,
    sender: &[u8],
    send_id: &[u8],
    id: u64,
) -> Result<(), sqlx::Error> {
    let before: Vec<i64> = sqlx::query_scalar(
        "SELECT m.id FROM messages m JOIN messages n ON n.space = m.space AND n.id = $4
         WHERE m.space = $1 AND m.sender_device = $2 AND m.send_id = $3 AND m.id > 0 AND m.id < $4
           AND m.deleted_hash IS NULL AND m.server_time >= n.server_time - $5",
    )
    .bind(i(space))
    .bind(sender)
    .bind(send_id)
    .bind(i(id))
    .bind(LOST_WITHIN)
    .fetch_all(&mut *tx)
    .await?;
    if before.is_empty() {
        return Ok(());
    }
    forget_messages(tx, space, &before).await?;
    sqlx::query("UPDATE messages SET send_id = $3 WHERE space = $1 AND id = $2")
        .bind(i(space))
        .bind(i(id))
        .bind(send_id)
        .execute(tx)
        .await?;
    Ok(())
}

/// Deletes messages `ids` of copy `space` as if they had never come; the
/// sweep deletes their files.
async fn forget_messages(
    tx: &mut sqlx::PgConnection,
    space: u64,
    ids: &[i64],
) -> Result<(), sqlx::Error> {
    for forget in [
        "UPDATE blobs SET message = NULL WHERE space = $1 AND message = ANY($2)",
        "DELETE FROM reports WHERE space = $1 AND message = ANY($2)",
        "DELETE FROM messages WHERE space = $1 AND id = ANY($2)",
    ] {
        sqlx::query(forget)
            .bind(i(space))
            .bind(ids)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

/// Brings a copy that followed a failover to where its new hub went on from:
/// what it had of the hub before and the new one never got goes, messages
/// and steps of the groups. Else a message sent again there would stand
/// twice, one its sender takes back would come up again here, and the groups
/// would go on from steps nobody took. What the new hub lacks, its senders'
/// apps send it again; the old hub, once back, still has it.
///
/// Only what the new hub answered that it doesn't have. Messages are set
/// aside, in case it says so wrongly ([`crate::aside`]); of the groups' steps,
/// only those from no longer than [`LOST_WITHIN`] before the newest message
/// copied go.
async fn drop_lost(app: &App, source: &Source, copied: &mut Copied) -> Result<(), Copying> {
    let taken: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT entry, copied, first FROM takeovers
         WHERE space = $1 AND NOT compared ORDER BY entry",
    )
    .bind(i(source.id))
    .fetch_all(&app.pool)
    .await?;
    for (entry, through, first) in taken {
        let since: Option<i64> = sqlx::query_scalar(
            "SELECT server_time FROM messages WHERE space = $1 AND id > 0 AND id < $2 AND channel <> 0
             ORDER BY id DESC LIMIT 1",
        )
        .bind(i(source.id))
        .bind(first)
        .fetch_optional(&app.pool)
        .await?;
        let since = since.unwrap_or(0) - LOST_WITHIN;
        // Past `first` too: the hub before may have been further on than the
        // new one knew, which then began below ids this copy has.
        let held: Vec<i64> =
            sqlx::query_scalar("SELECT id FROM messages WHERE space = $1 AND id > $2")
                .bind(i(source.id))
                .bind(through)
                .fetch_all(&app.pool)
                .await?;
        let newest = held.iter().max().copied().map_or(0, u);
        let mut lost: HashSet<i64> = held.into_iter().collect();
        let mut after = u(through);
        while !lost.is_empty() && after < newest {
            let path = format!("{}?after={after}", source.path("message-ids"));
            let page: pb::PeerMessageIds = pull_held(app, source, copied, &path).await?;
            if page.through <= after {
                break;
            }
            if !ids_ordered(&page, after) {
                return Err(Copying::Refused(
                    "the list of message ids isn't in order".into(),
                ));
            }
            for id in &page.ids {
                lost.remove(&i(*id));
            }
            after = page.through;
        }
        let other = other_steps(app, source, copied, since).await?;
        let lost: Vec<i64> = lost.into_iter().collect();
        let mut tx = begin_write(app, source).await?;
        crate::aside::put(&mut tx, i(source.id), &lost, since).await?;
        // All its hub had up to here was checked to be in this copy, by the
        // hub before unless there is something of this one's already, and is
        // at this one too: so it held that, whatever it says.
        let shown: Option<i64> = sqlx::query_scalar(
            "SELECT least(replica_checked, $2 - 1) FROM spaces
             WHERE id = $1 AND replica AND replica_checked > 0
               AND NOT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id >= $2 - 1)",
        )
        .bind(i(source.id))
        .bind(first)
        .fetch_optional(&mut *tx)
        .await?;
        let shown = shown.map(|all| lost.iter().fold(all, |all, id| all.min(id - 1)));
        let steps = drop_steps(&mut tx, source, &other).await?;
        crate::takeovers::note_compared(&mut tx, source.id, entry, shown).await?;
        // The hub before gave those, so nobody who goes on from here may.
        sqlx::query(
            "UPDATE spaces SET replica_checked = least(replica_checked, $2),
                    given_through = greatest(given_through, $3)
             WHERE id = $1",
        )
        .bind(i(source.id))
        .bind(through)
        .bind(lost.iter().max())
        .execute(&mut *tx)
        .await?;
        let newest: Option<i64> =
            sqlx::query_scalar("SELECT max(id) FROM messages WHERE space = $1 AND id > 0")
                .bind(i(source.id))
                .fetch_one(&mut *tx)
                .await?;
        tx.commit().await?;
        if !lost.is_empty() || !other.is_empty() {
            tracing::info!(
                space = source.id,
                messages = lost.len(),
                groups = other.len(),
                "a copy let go of what its conversation's new hub never got"
            );
        }
        copied.went_back(newest.map_or(0, u), steps, u(through));
    }
    copied.uncompared = false;
    Ok(())
}

/// Deletes the steps `other` ([`other_steps`]) of the copy's groups; the last
/// one left of each.
async fn drop_steps(
    tx: &mut sqlx::PgConnection,
    source: &Source,
    other: &[(u64, u64)],
) -> Result<Vec<(u64, Option<u64>)>, sqlx::Error> {
    let mut steps = Vec::new();
    for (group, epoch) in other {
        sqlx::query("DELETE FROM group_commits WHERE space = $1 AND channel = $2 AND epoch >= $3")
            .bind(i(source.id))
            .bind(i(*group))
            .bind(i(*epoch))
            .execute(&mut *tx)
            .await?;
        // Should this server become the hub before it has the others, apps
        // start the group again.
        start_again(tx, i(source.id), &[i(*group)]).await?;
        let last: Option<i64> = sqlx::query_scalar(
            "SELECT max(epoch) FROM group_commits WHERE space = $1 AND channel = $2",
        )
        .bind(i(source.id))
        .bind(i(*group))
        .fetch_one(&mut *tx)
        .await?;
        steps.push((*group, last.map(u)));
    }
    Ok(steps)
}

/// From which step on the copy's commits of each group, of those stored since
/// `since` there, aren't its hub's.
async fn other_steps(
    app: &App,
    source: &Source,
    copied: &Copied,
    since: i64,
) -> Result<Vec<(u64, u64)>, Copying> {
    let recent: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT channel, min(epoch) FROM group_commits
         WHERE space = $1 AND created_at >= to_timestamp($2) GROUP BY channel",
    )
    .bind(i(source.id))
    .bind(since as f64)
    .fetch_all(&app.pool)
    .await?;
    let mut other = Vec::new();
    for (group, from) in recent {
        let mut next = u(from);
        loop {
            let after = next.checked_sub(1);
            let after = after.map_or(String::new(), |after| format!("&after={after}"));
            let path = format!("{}?group={group}{after}", source.path("events"));
            let page: pb::PeerCommits = pull_held(app, source, copied, &path).await?;
            let here: Vec<(i64, Vec<u8>)> = sqlx::query_as(
                "SELECT epoch, commit FROM group_commits
                 WHERE space = $1 AND channel = $2 AND epoch >= $3 ORDER BY epoch LIMIT $4",
            )
            .bind(i(source.id))
            .bind(group)
            .bind(i(next))
            .bind(page.commits.len().max(1) as i64)
            .fetch_all(&app.pool)
            .await?;
            let differs = here.iter().enumerate().find(|(n, (epoch, commit))| {
                let there = page.commits.get(*n);
                there.is_none_or(|c| i(c.epoch) != *epoch || c.commit != *commit)
            });
            if let Some((_, (epoch, _))) = differs {
                other.push((u(group), u(*epoch)));
                break;
            }
            match here.last() {
                Some((last, _)) => next = u(*last) + 1,
                None => break,
            }
        }
    }
    Ok(other)
}

/// Whether a list of message ids asked for after id `after` is in order.
pub(crate) fn ids_ordered(page: &pb::PeerMessageIds, after: u64) -> bool {
    page.ids.windows(2).all(|w| w[0] < w[1])
        && page.ids.first().is_some_and(|f| *f > after)
        && page.ids.last() == Some(&page.through)
}

/// Fetches each message the old hub lists after `after`, through id
/// `through`, that the copy lacks, moving `after` along. A hub can list
/// ids without end, so nothing past `through`, the newest copied, is asked
/// for: later passes bring it. Passes read messages after the highest id
/// copied, but ids come from one sequence while writes on several
/// processes commit in any order, so a message can be stored there under
/// a lower id after a pass read a higher one. Run for a move once the old
/// hub takes no more writes; for a replica, over ids listed a while ago.
pub(crate) async fn fill_gaps(
    app: &App,
    source: &Source,
    copied: &mut Copied,
    after: &mut u64,
    through: u64,
) -> Result<(), Copying> {
    while *after < through {
        let path = format!("{}?after={after}", source.path("message-ids"));
        let page: pb::PeerMessageIds = pull_held(app, source, copied, &path).await?;
        if page.through <= *after {
            return Ok(());
        }
        if !ids_ordered(&page, *after) {
            return Err(Copying::Refused(
                "the list of message ids isn't in order".into(),
            ));
        }
        let held: Vec<i64> =
            sqlx::query_scalar("SELECT id FROM messages WHERE space = $1 AND id > $2 AND id <= $3")
                .bind(i(source.id))
                .bind(i(*after))
                .bind(i(page.through))
                .fetch_all(&app.pool)
                .await?;
        let held: std::collections::HashSet<u64> = held.into_iter().map(u).collect();
        // Each run of ids missing here, fetched as one page from the id
        // before it.
        let mut listed = page.ids.clone();
        listed.retain(|id| *id <= through);
        let mut listed = listed.into_iter().peekable();
        while let Some(first) = listed.next() {
            if held.contains(&first) {
                continue;
            }
            let mut run = 1u32;
            while listed.next_if(|id| !held.contains(id)).is_some() {
                run += 1;
            }
            fetch_run(app, source, copied, first, run).await?;
        }
        *after = page.through.min(through);
    }
    Ok(())
}

/// Fetches `run` messages from id `first` on, as the old hub lists them.
async fn fetch_run(
    app: &App,
    source: &Source,
    copied: &mut Copied,
    first: u64,
    run: u32,
) -> Result<(), Copying> {
    let mut after = first - 1;
    let mut left = run;
    while left > 0 {
        let limit = left.min(peer::MESSAGES_PAGE);
        let path = format!("{}?after={after}&limit={limit}", source.path("messages"));
        let page: pb::PeerMessages = pull_held(app, source, copied, &path).await?;
        let got = u32::try_from(page.messages.len()).unwrap_or(u32::MAX);
        if got == 0 || page.through <= after {
            // Gone there since it was listed (expired): nothing to copy.
            return Ok(());
        }
        store_messages(app, source, copied, after, &page).await?;
        after = page.through;
        left = left.saturating_sub(got);
    }
    Ok(())
}

/// Why a copy still lacks a file.
#[derive(Debug)]
pub(crate) enum Lack {
    /// This server doesn't take it, for now or ever: the reason, a sentence
    /// for people.
    Here(&'static str),
    /// Its hub didn't give it, though it answers otherwise.
    There(String),
    /// Too much was asked of its hub for now: what the copy lacks is asked
    /// for again after this long.
    Later(Duration),
    /// A file's turn ended with more of it here: it goes on once it has its
    /// places again.
    Turn,
}

/// How long a hub that was asked for too much is left alone where it names
/// no time.
const LATER: Duration = Duration::from_secs(10);
/// The longest a copier, whose lease has to outlast it, and
/// [`fetch_lacking`] wait for such hubs before they ask again.
const MAX_LATER: Duration = Duration::from_secs(60);
const _: () = assert!(MAX_LATER.as_secs() < LEASE_SECONDS as u64);
/// How often [`fetch_lacking`] goes round in its hour.
const FETCH_ROUNDS: usize = 10;
/// How long [`fetch_lacking`] goes on with files still coming: the next hour's
/// begins with all that lack some.
const FETCH_WITHIN: Duration = Duration::from_secs(50 * 60);

impl Lack {
    /// What a copy comes to that its move doesn't name yet: its hub still
    /// holds everything, so it waits or is given up, and is never called
    /// complete.
    fn unfinished(self) -> Copying {
        match self {
            Lack::Here(reason) => Copying::TooLarge(reason),
            Lack::There(why) => Copying::Unreachable(why),
            Lack::Later(wait) => Copying::Later(wait),
            Lack::Turn => Copying::Turn,
        }
    }
}

/// Fetches the files `source`'s copy lacks of its messages after `after`
/// through `through`; why it still lacks any, if it does. A file its hub no
/// longer has is lacked no more. `copied` is the copy while its copier
/// holds it, none once it landed.
pub(crate) async fn fetch_missing(
    app: &App,
    source: &Source,
    mut copied: Option<&mut Copied>,
    after: u64,
    through: u64,
) -> Result<Option<Lack>, Copying> {
    // Once the move names this server, its old hub deletes what it has: only
    // the cap holds then.
    let named = copied.as_deref().is_none_or(Copied::named);
    let closed = copied.as_deref().is_some_and(Copied::named);
    let listed = list_releases(app, source, copied.as_deref_mut(), after, through).await?;
    if let Some(Lack::Later(_)) = listed {
        return Ok(listed);
    }
    let (mut lack, mut after) = (listed, after);
    loop {
        let missing = app.media.missing(source.id, after, through).await?;
        let Some(last) = missing.last() else {
            return Ok(lack);
        };
        after = last.message;
        for blob in &missing {
            let fetched = fetch_file(app, source, blob, named, closed);
            let fetched = keeping(app, source, copied.as_deref(), fetched).await??;
            if let Some(why) = fetched {
                tracing::debug!(?why, from = %source.from, space = source.id, message = blob.message, "a copied message still lacks one of its files");
                if let Lack::Later(_) | Lack::Turn = why {
                    return Ok(Some(why));
                }
                lack = Some(why);
            }
        }
    }
}

/// [`holding`] for the copier; for a conversation that landed, its space
/// kept claimed while `work` runs, so no other process starts on its files.
async fn keeping<T>(
    app: &App,
    source: &Source,
    copied: Option<&Copied>,
    work: impl Future<Output = T>,
) -> Result<T, Copying> {
    if let Some(copied) = copied {
        return holding(app, source, copied, work).await;
    }
    let mut work = std::pin::pin!(work);
    loop {
        sqlx::query("UPDATE spaces SET progress_at = now() WHERE id = $1")
            .bind(i(source.id))
            .execute(&app.pool)
            .await?;
        tokio::select! {
            done = &mut work => return Ok(done),
            () = tokio::time::sleep(RENEWED_EVERY) => {}
        }
    }
}

/// [`list_release`] for each release's message of the copy after `after`
/// through `through` whose files aren't all noted yet; why some still
/// aren't, if so.
async fn list_releases(
    app: &App,
    source: &Source,
    mut copied: Option<&mut Copied>,
    after: u64,
    through: u64,
) -> Result<Option<Lack>, Copying> {
    let (mut lack, mut after) = (None, after);
    loop {
        let unlisted: Vec<(i64, i64, Vec<u8>, i32)> = sqlx::query_as(
            "SELECT id, channel, release, unlisted FROM messages
             WHERE space = $1 AND id > $2 AND id <= $3
               AND unlisted IS NOT NULL AND deleted_hash IS NULL
             ORDER BY id LIMIT 100",
        )
        .bind(i(source.id))
        .bind(i(after))
        .bind(i(through))
        .fetch_all(&app.pool)
        .await?;
        let Some(last) = unlisted.last() else {
            return Ok(lack);
        };
        after = u(last.0);
        for (message, channel, release, said) in unlisted {
            let listed = Listed {
                message: u(message),
                channel: u(channel),
                release,
                said: u64::try_from(said).unwrap_or(0),
            };
            match list_release(app, source, copied.as_deref_mut(), &listed).await? {
                Some(Lack::Later(wait)) => return Ok(Some(Lack::Later(wait))),
                Some(why) => lack = Some(why),
                None => {}
            }
        }
    }
}

/// A release's message in a copy, and how many files its hub said it has.
struct Listed {
    message: u64,
    channel: u64,
    release: Vec<u8>,
    said: u64,
}

/// Reads the list of a release's files from the hub, page by page, and notes
/// that the copy lacks each; why the list isn't all noted, if it isn't.
async fn list_release(
    app: &App,
    source: &Source,
    mut copied: Option<&mut Copied>,
    of_message: &Listed,
) -> Result<Option<Lack>, Copying> {
    let Listed {
        message,
        channel,
        ref release,
        said,
    } = *of_message;
    let named = copied.as_deref().is_none_or(Copied::named);
    let (mut after, mut listed) = (Vec::new(), 0);
    loop {
        let query = match after.as_slice() {
            [] => String::new(),
            id => format!("?after={}", crate::media::hex(id)),
        };
        let path = source.path(&format!("releases/{message}{query}"));
        let pulled = pull::<pb::PeerReleaseFiles>(app, source, &path);
        let page = match keeping(app, source, copied.as_deref(), pulled).await? {
            Ok(page) => page,
            // Deleted there meanwhile.
            Err(PullError::Refused { code, .. }) if code == "NOT_FOUND" => {
                all_listed(app, source, message).await?;
                return Ok(None);
            }
            Err(e @ PullError::Refused { .. }) => {
                return Ok(Some(match later(&e) {
                    Some(wait) => Lack::Later(wait),
                    None => Lack::There(e.to_string()),
                }));
            }
            Err(e) if named && source.visit.as_ref().is_some_and(|v| v.over()) => {
                return Ok(Some(Lack::There(e.to_string())));
            }
            Err(e) => return Err(e.into()),
        };
        let fits = page.blobs.len() <= peer::RELEASE_PAGE
            && page.blobs.iter().all(|b| {
                b.id.len() == 16
                    && b.read_hash.len() == 32
                    && b.size > 0
                    && i64::try_from(b.size).is_ok()
                    && b.message == message
                    && b.channel == channel
                    && &b.release == release
            })
            && page.blobs.first().is_none_or(|b| b.id > after)
            && page.blobs.windows(2).all(|w| w[0].id < w[1].id)
            && (page.next.is_empty() || page.blobs.last().map(|b| &b.id) == Some(&page.next));
        if !fits {
            return Err(Copying::Refused(
                "a release's list of files is malformed".into(),
            ));
        }
        listed += page.blobs.len() as u64;
        if listed > said {
            return Err(Copying::Refused(
                "it lists more files of a release than it said there are".into(),
            ));
        }
        let mut tx = match copied {
            Some(_) => begin_write(app, source).await?,
            None => app.pool.begin().await?,
        };
        let mut held = copied.as_deref().map(|c| c.held);
        for blob in &page.blobs {
            match app.media.note_missing(&mut tx, source.id, blob).await? {
                Noted::Missing => {
                    if let (Some(copied), Some(so_far)) = (copied.as_deref(), held) {
                        let bytes = blob.size.saturating_add(ROW_BYTES);
                        let max = app.config.move_max_bytes;
                        held = Some(copied.charge(so_far, max, bytes, 0)?);
                    }
                }
                Noted::Known => {}
                Noted::Busy => {
                    return Err(Copying::Unreachable(
                        "a file of an earlier copy is being deleted here".into(),
                    ));
                }
            }
        }
        tx.commit().await?;
        if let (Some(copied), Some(held)) = (copied.as_deref_mut(), held) {
            copied.held = held;
        }
        if page.next.is_empty() {
            break;
        }
        after = page.next;
    }
    if listed < said {
        // Fewer than it said: how many it has now.
        let path = format!("{}?after={}&limit=1", source.path("messages"), message - 1);
        let pulled = pull::<pb::PeerMessages>(app, source, &path);
        let now = keeping(app, source, copied.as_deref(), pulled).await??;
        let has = now.messages.iter().find(|m| m.id == message);
        if has.is_some_and(|m| u64::from(m.files) > listed) {
            return Ok(Some(Lack::There(
                "a release's list of files ended before all of them".into(),
            )));
        }
    }
    all_listed(app, source, message).await?;
    Ok(None)
}

/// Notes that every file of release message `message` of the copy is noted.
async fn all_listed(app: &App, source: &Source, message: u64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE messages SET unlisted = NULL WHERE space = $1 AND id = $2")
        .bind(i(source.id))
        .bind(i(message))
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// Fetches one file a copy lacks, for one turn; why it still lacks it, if
/// so. `named` says whether the conversation's move names this server, and
/// `closed` whether it is kept closed meanwhile.
async fn fetch_file(
    app: &App,
    source: &Source,
    blob: &pb::PeerBlob,
    named: bool,
    closed: bool,
) -> Result<Option<Lack>, Copying> {
    // A turn ended in this visit: what is left waits for the next.
    if source.visit.as_ref().is_some_and(|v| v.went_on_here()) {
        return Ok(Some(Lack::Turn));
    }
    if blob.size > app.media.max_copied() {
        return Ok(Some(Lack::Here(FILE_TOO_LARGE)));
    }
    let given_way = given_way(app, source, blob).await?;
    // One passing from a space here takes no room.
    let mut share = None;
    if given_way.is_none() {
        if !app.media.has_room(blob.size).await? {
            return Ok(Some(Lack::Here(OUT_OF_SPACE)));
        }
        if !named {
            share = take_share(app, source, blob.size).await?;
            if share.is_none() {
                return Ok(Some(Lack::Here(OUT_OF_SPACE)));
            }
        }
    }
    let hex: String = blob.id.iter().map(|b| format!("{b:02x}")).collect();
    let path = source.path(&format!("blobs/{hex}"));
    let part = app.media.copy_part(&blob.id, i(source.id));
    let turn = match &source.visit {
        // A hub that hasn't answered yet is given less.
        Some(visit) if visit.pace == Pace::New => app.config.copy_file_turn.min(SLOW_AFTER),
        _ => app.config.copy_file_turn,
    };
    let pulled = peer::pull_to_file(
        app,
        &source.from,
        &path,
        Give::IfTold,
        source.grant.as_ref(),
        &part,
        blob.size,
        turn,
    );
    let pulled = match &source.visit {
        Some(visit) => {
            let mut files = Vec::new();
            for one in &visit.files {
                files.push(one.acquire().await);
            }
            let brought = |t: &peer::Turned| usize::try_from(t.brought).unwrap_or(usize::MAX);
            let before = visit.held_against();
            let pulled = visit.pull(of(app), FILE_PLACES, pulled, brought).await;
            if pulled.as_ref().is_ok_and(|t| !t.whole) {
                visit.went_on(before);
            }
            pulled
        }
        None => pulled.await,
    };
    match pulled {
        Ok(turned) if turned.whole => {}
        // Its places are free here. A conversation kept closed by it still
        // lands without it once its hub fell a visit's time behind.
        Ok(_) => {
            let behind = |v: &Arc<Visit>| v.waited() >= v.pace.within();
            let behind = closed && source.visit.as_ref().is_some_and(behind);
            return Ok(Some(if behind {
                Lack::There("a file takes its old server too long".into())
            } else {
                Lack::Turn
            }));
        }
        Err(PullError::Refused { code, .. }) if code == "NOT_FOUND" => {
            tracing::info!(
                space = source.id,
                message = blob.message,
                file = hex,
                "a copied message's file is gone at its hub"
            );
            app.media.not_missing(source.id, &blob.id).await?;
            return Ok(None);
        }
        Err(e @ PullError::Refused { .. }) => {
            return Ok(Some(match later(&e) {
                Some(wait) => Lack::Later(wait),
                None => Lack::There(e.to_string()),
            }));
        }
        // A conversation whose move names this server isn't kept closed for
        // a file its hub takes too long over.
        Err(e) if named && source.visit.as_ref().is_some_and(|v| v.over()) => {
            return Ok(Some(Lack::There(e.to_string())));
        }
        Err(e) => {
            // Unless it is the hub that doesn't answer, not the file.
            let _: pb::PeerGroups = pull(app, source, &source.path("groups")).await?;
            return Ok(Some(Lack::There(e.to_string())));
        }
    };
    let stored = app.media.store_copy(source.id, blob, &part, given_way);
    Ok(match stored.await? {
        CopiedFile::Stored => {
            if let Some(taken) = share {
                taken.keep();
            }
            None
        }
        CopiedFile::NotMissing => None,
        CopiedFile::NoRoom => Some(Lack::Here(OUT_OF_SPACE)),
    })
}

/// The space here file `blob` may pass from once its bytes came: the one
/// that gave way to this very hub, so no copy given up later takes the last
/// of it.
async fn given_way(
    app: &App,
    source: &Source,
    blob: &pb::PeerBlob,
) -> Result<Option<u64>, ServerError> {
    let holder: Option<i64> =
        sqlx::query_scalar("SELECT space FROM blobs WHERE id = $1 AND space <> $2 AND complete")
            .bind(&blob.id)
            .bind(i(source.id))
            .fetch_optional(&app.pool)
            .await?;
    Ok(match holder.map(u) {
        Some(holder) if given_way_to(app, holder).await? == Some(source.hub()) => Some(holder),
        _ => None,
    })
}

/// Fetches, for conversations hosted here, the files they still lack from
/// the server they came from: one that failed over holds what its replica
/// lacked, and one that moved what was sent just before it and found no
/// room. Their old hub keeps them for a week after it learns of the move.
/// Each space once an hour, by one process; where the old server was asked
/// for too much for now, again once the others had their turn. One whose file
/// is still coming after its turn goes on after the others', claimed still.
pub async fn fetch_lacking(app: &App) -> Result<(), ServerError> {
    let mut ids = app.media.hosted_lacking().await?;
    let (mut going_on, mut later, mut wait) = (Vec::new(), Vec::new(), LATER);
    let (mut rounds, began) = (0, Instant::now());
    loop {
        for id in std::mem::take(&mut ids) {
            if !going_on.is_empty() {
                sqlx::query("UPDATE spaces SET progress_at = now() WHERE id = ANY($1)")
                    .bind(&going_on)
                    .execute(&app.pool)
                    .await?;
            }
            let claimed = going_on.contains(&id);
            let again = fetch_hosted(app, id, claimed).await?;
            going_on.retain(|held| *held != id);
            match again {
                Some(Again::AtOnce) => going_on.push(id),
                Some(Again::After(named)) => {
                    later.push(id);
                    wait = wait.max(named.min(MAX_LATER));
                }
                None => {}
            }
        }
        // Each turn brought more of a file, but maybe a byte: those asked for
        // later, and those new since, don't wait for the end of it.
        if !going_on.is_empty() && began.elapsed() >= FETCH_WITHIN {
            sqlx::query("UPDATE spaces SET progress_at = NULL WHERE id = ANY($1)")
                .bind(&going_on)
                .execute(&app.pool)
                .await?;
            return Ok(());
        }
        if !going_on.is_empty() {
            ids = going_on.clone();
            continue;
        }
        rounds += 1;
        if later.is_empty() || rounds == FETCH_ROUNDS {
            return Ok(());
        }
        tokio::time::sleep(wait).await;
        (ids, wait) = (std::mem::take(&mut later), LATER);
    }
}

/// When [`fetch_lacking`] asks for a space again in this hour.
enum Again {
    AtOnce,
    After(Duration),
}

/// [`fetch_lacking`] for space `id`, which this process claimed before where
/// `ours` says so.
async fn fetch_hosted(app: &App, id: i64, ours: bool) -> Result<Option<Again>, ServerError> {
    let claimed: Option<(String, i64)> = sqlx::query_as(
        "UPDATE spaces SET progress_at = now() WHERE id = $1 AND landed AND moved_from IS NOT NULL
           AND ($2 OR progress_at IS NULL OR progress_at < now() - interval '50 minutes')
         RETURNING moved_from, moved_space",
    )
    .bind(id)
    .bind(ours)
    .fetch_optional(&app.pool)
    .await?;
    let Some((from, space)) = claimed else {
        return Ok(None);
    };
    let from = Host::parse(&from)
        .map_err(|_| ServerError::Corrupt(format!("space {id} came from a bad domain")))?;
    let source = Source {
        id: u(id),
        from,
        space: u(space),
        copier: [0; 16],
        replica: false,
        grant: None,
        // Another conversation's files never wait for a slow hub's.
        visit: Some(Visit::new(Pace::Slow, Vec::new())),
    };
    match fetch_missing(app, &source, None, 0, u64::MAX).await {
        Ok(None) => {
            tracing::info!(
                space = id,
                "a conversation hosted here has all the files its old server still had"
            );
        }
        Ok(Some(Lack::Later(wait))) | Err(Copying::Later(wait)) => {
            sqlx::query("UPDATE spaces SET progress_at = NULL WHERE id = $1")
                .bind(id)
                .execute(&app.pool)
                .await?;
            return Ok(Some(Again::After(wait)));
        }
        Ok(Some(Lack::Turn)) | Err(Copying::Turn) => return Ok(Some(Again::AtOnce)),
        Ok(Some(why)) => {
            tracing::warn!(
                ?why,
                space = id,
                "a conversation hosted here still lacks files its old server has; trying again in an hour"
            );
        }
        Err(Copying::Server(e)) => return Err(e),
        Err(e) => {
            tracing::warn!(error = %e, space = id, "a conversation hosted here lacks files, and its old server can't be read; trying again in an hour");
        }
    }
    Ok(None)
}

/// The member of this server's community copy `id` is charged to, if one is.
async fn charged_member(app: &App, id: u64) -> Result<Option<PublicKey>, ServerError> {
    let account: Option<Vec<u8>> = sqlx::query_scalar("SELECT creator FROM spaces WHERE id = $1")
        .bind(i(id))
        .fetch_optional(&app.pool)
        .await?;
    let Some(account) = account.and_then(|a| PublicKey::from_bytes(&a).ok()) else {
        return Ok(None);
    };
    let member = app.community.is_member(&account).await;
    Ok(member.then_some(account))
}

/// Counts `size` more bytes as held in copies from `source`'s server, if
/// they fit within the share of the media cap those may hold.
async fn take_share(app: &App, source: &Source, size: u64) -> Result<Option<Taken>, ServerError> {
    let charged = charged_member(app, source.id).await?;
    let from = source.from.to_string();
    app.media.take_copy(&from, charged.as_ref(), size).await
}

/// Replaces what the copy holds of its members' statuses with what its hub
/// does; how many that are. A hub that keeps none, being older, knows no
/// such path: what the copy holds stays. Any other refusal is one to ask
/// again after, since the copy would show who appears offline.
pub(crate) async fn pass_statuses(
    app: &App,
    source: &Source,
    copied: &Copied,
) -> Result<usize, Copying> {
    let members = copied.state.members.len();
    let mut statuses = crate::status::Columns::default();
    let mut after = String::new();
    // More than its members could have is no answer to go on reading.
    for _ in 0..=members.div_ceil(crate::status::PAGE) {
        let path = format!("{}?after={after}", source.path("statuses"));
        let pulled = pull::<pb::PeerStatuses>(app, source, &path);
        let page = match holding(app, source, copied, pulled).await? {
            Ok(page) => page,
            Err(PullError::Refused { code, .. }) if code == "NOT_FOUND" => {
                tracing::debug!(space = source.id, "no statuses to copy");
                return Ok(0);
            }
            Err(e) => return Err(e.into()),
        };
        if page.statuses.len() > crate::status::PAGE {
            return Err(Copying::Refused(format!(
                "it lists more than {} statuses at once",
                crate::status::PAGE
            )));
        }
        let last = page.statuses.last().and_then(|s| s.row.as_ref());
        after = crate::media::hex(last.map_or(&[][..], |r| &r.member));
        statuses.add(&copied.state, page.statuses);
        if !page.more || statuses.members.len() >= members {
            break;
        }
    }
    let held = statuses.members.len();
    let mut tx = begin_write(app, source).await?;
    crate::status::replace(&mut tx, source.id, &statuses).await?;
    tx.commit().await?;
    crate::status::heard_all(app, source.id).await;
    app.events.statuses_stored(source.id);
    Ok(held)
}

/// Replaces the copy's attestations with those the old hub holds that
/// verify against the copy's log, and keeps what it told of failovers;
/// whether any of those was news.
async fn store_attestations(
    app: &App,
    source: &Source,
    state: &Community,
    page: &pb::PeerLog,
) -> Result<bool, Copying> {
    let id = source.id;
    let mut tx = begin_write(app, source).await?;
    let ceiling = copy_ceiling(&mut tx).await?;
    let told = crate::takeovers::believable(&page.takeovers, ceiling);
    let here = app.config.domain.to_string();
    let news = crate::takeovers::keep_told(&mut tx, id, &told, &here).await?;
    sqlx::query("DELETE FROM attestations WHERE space = $1")
        .bind(i(id))
        .execute(&mut *tx)
        .await?;
    for a in &page.attestations {
        let (Ok(signer), Some(signed)) = (PublicKey::from_bytes(&a.signer), &a.attestation) else {
            continue;
        };
        let Ok(attested) = community::verify_attestation(state, &signer, signed) else {
            continue;
        };
        if attested.head_sequence > state.head_sequence {
            continue;
        }
        sqlx::query(
            "INSERT INTO attestations (space, signer, head_sequence, created_at, attestation)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(i(id))
        .bind(signer.as_bytes().as_slice())
        .bind(i(attested.head_sequence))
        .bind(i(attested.created_at))
        .bind(signed.encode_to_vec())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(news)
}

/// Serves the copy: its messages' ids stay as they were, so ids given out
/// here from now on come after them, and after a gap where the old hub
/// couldn't be read to its `end`.
pub(crate) async fn land(
    app: &App,
    source: &Source,
    state: &Community,
    end: bool,
) -> Result<(), Copying> {
    let id = source.id;
    let mut tx = app.pool.begin().await?;
    let stamp = Stamp::of(&mut tx).await?;
    let landed = sqlx::query(
        "UPDATE spaces SET landed = true, replica = false, kind = $2
         WHERE id = $1 AND NOT landed AND copier = $3",
    )
    .bind(i(id))
    .bind(state.kind as i32 as i16)
    .bind(source.copier.as_slice())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if landed == 0 {
        return Err(Copying::Stopped);
    }
    crate::community::store_replica_servers(&mut tx, id, &state.replica_servers).await?;
    crate::takeovers::vouch(&mut tx, id, true).await?;
    // The hub before may never have had them.
    crate::aside::bring_back(&mut tx, i(id)).await?;
    settle_steps(&mut tx, i(id)).await?;
    // From here on every message sent to this server waits for the end.
    let numbered = if end {
        advance_message_ids(&mut tx, id).await
    } else {
        leave_gap(&mut tx, id).await.map(|_| ())
    };
    if let Err(e) = numbered {
        return Err(match e {
            MessageIds::PastCeiling { .. } => {
                tracing::error!(error = %e, space = id, "a copy's message ids are past what this server gives out; kept unserved");
                Copying::Stuck
            }
            MessageIds::Server(e) => Copying::Server(e),
        });
    }
    // It took the move, but may be put back to a backup from before it.
    sqlx::query(
        "INSERT INTO failover_notices (space, domain, by_move)
         SELECT id, moved_from, true FROM spaces WHERE id = $1 AND moved_from IS NOT NULL
         ON CONFLICT (space, domain) DO UPDATE
         SET by_move = true, created_at = now(), next_at = now(), tries = 0",
    )
    .bind(i(id))
    .execute(&mut *tx)
    .await?;
    if let Err(lost) = tx.commit().await
        && !stamp.settled(&app.pool).await
    {
        return Err(lost.into());
    }
    note_soon(&app.pool, &app.events);
    // Stored as landed, it is no copier's to try again: a process serving it
    // as a copy goes on refusing writes until it has read that itself.
    while let Err(e) = app.spaces.land(id).await {
        if !matches!(e, ServerError::Database(_)) {
            return Err(e.into());
        }
        tracing::warn!(error = %e, space = id, "a conversation that moved here couldn't be read back to open it; trying again in 2 seconds");
        tokio::time::sleep(POLL).await;
    }
    // Read by itself where this fails, as another process does.
    if let Err(e) = keep_undone(app, id).await {
        tracing::warn!(error = %e, space = id, "what a conversation's old hub undid couldn't be read yet");
    }
    Ok(())
}

/// Holds the members of `id` to what its old hub had to undo, and offers it to
/// them, where it came with the log ([`pass_log`]).
async fn keep_undone(app: &App, id: u64) -> Result<(), ServerError> {
    let stored: Option<Vec<u8>> = sqlx::query_scalar("SELECT lost_side FROM spaces WHERE id = $1")
        .bind(i(id))
        .fetch_optional(&app.pool)
        .await?
        .flatten();
    let undone = stored.and_then(|side| pb::LostBranch::decode(side.as_slice()).ok());
    if let Some(undone) = undone
        && let Some(service) = app.spaces.get(id).await?
    {
        service.keep_lost_side(undone.entries).await?;
    }
    Ok(())
}

/// No message id above this is taken from another server, however many
/// copies land here: the shared sequence then stays at least 2^52 ids
/// (half of 2^53) short of where ids stop being exact as numbers in
/// browsers, room for this server's own messages.
pub(crate) const MAX_MESSAGE_ID: u64 = 1 << 52;
/// The ceiling for message ids rises by so many each second, on all servers
/// alike: far faster than any gives them out, and for 136 years until
/// [`MAX_MESSAGE_ID`].
const IDS_A_SECOND: u64 = 1 << 20;
/// Beside the years, what is given past a ceiling: nothing there comes near.
const _: () = assert!(MAX_MESSAGE_ID / IDS_A_SECOND > 130 * 31_557_600);
/// How far past that a copy may land: 17 minutes of it, for clocks that
/// differ and for a hub at the ceiling that moves its own ids on. Servers
/// whose clocks differ by more than five minutes copy nothing from each other
/// anyway ([`peer::SIGNED_WITHIN`]).
const LANDS_WITHIN: u64 = 1 << 30;
/// How far past it a copy may hold ids, an hour of it: whatever lands on a
/// server, the others go on copying from it.
const COPIES_WITHIN: u64 = 1 << 32;

/// The highest message id with which a copy lands here now. It goes by the
/// clock, not by what this server gave: a hub that lies can lift whoever takes
/// its conversations over up to the ceiling, but as that is the same for all,
/// everybody still copies that server's other conversations. Counted from each
/// server's own ids, two such landings lifted one past what the others take.
async fn id_ceiling(tx: &mut sqlx::PgConnection) -> Result<u64, ServerError> {
    Ok(by_clock(tx, LANDS_WITHIN).await?)
}

/// By a clock that says a time before this version was made, as after a power
/// cut where the machine keeps none, the ceiling is the one of that day:
/// lower, it would refuse what other servers gave rightly.
async fn by_clock(tx: &mut sqlx::PgConnection, further: u64) -> Result<u64, sqlx::Error> {
    let sql = format!(
        "SELECT floor(extract(epoch FROM greatest(now(), {}) - TIMESTAMPTZ '2026-01-01 00:00:00+00'))::bigint",
        crate::db::MADE_ON
    );
    let seconds: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(tx)
        .await?;
    let now = u(seconds).saturating_mul(IDS_A_SECOND);
    Ok(now.saturating_add(further).min(MAX_MESSAGE_ID))
}

/// The highest message id a copy may hold here now.
pub(crate) async fn copy_ceiling(tx: &mut sqlx::PgConnection) -> Result<u64, ServerError> {
    Ok(by_clock(tx, COPIES_WITHIN).await?)
}

/// What a failover leaves free after the last message id known of the hub
/// that is gone, and up to as much again at random: more than it gives in any
/// time a copy lags. Random, so that where two servers take the same
/// conversation over, neither gives the other's ids to other messages; the
/// loser's requests still wait in apps. 2^27 failovers in a row fit into
/// [`MAX_MESSAGE_ID`]. A restore leaves twice the
/// most of it (deploy/after-restore.sql), so that what a failover gave since
/// the backup is behind it too. A server's numbers may move on further than
/// this in a conversation where nobody writes meanwhile, by a restore or as
/// another lands: [`note_given`] has its copies hear of that.
pub const FAILOVER_GAP: u64 = 1 << 24;

/// What a failover leaves free where the server's own numbers are past
/// [`FAILOVER_GAP`] already, and up to as much again.
const FAILOVER_HOP: u64 = 1 << 16;

/// Why a copy's message ids couldn't be made this server's.
#[derive(Debug, thiserror::Error)]
pub enum MessageIds {
    #[error("the copy's highest message id {max} is past {ceiling}")]
    PastCeiling { max: u64, ceiling: u64 },
    #[error("{0}")]
    Server(#[from] ServerError),
}

impl From<sqlx::Error> for MessageIds {
    fn from(e: sqlx::Error) -> Self {
        MessageIds::Server(e.into())
    }
}

/// The last message id given out; null before the first. PostgreSQL writes
/// a value 32 ahead into a sequence's row for a moment, each time it logs
/// it, which only this function's lock on the row hides: a plain read can
/// show ids as given that are given later.
pub const LAST_ID_GIVEN: &str = "SELECT pg_sequence_last_value('messages_id_seq')";

/// The highest message id known to have been given in `space`, wherever: by
/// what is stored of it (of the newest message at least its place stays), by
/// this server's own failovers, which gave none of what they left free, and by
/// a restore. What others said, its hub of the last id and any of failovers,
/// counts for no more than a failover leaves free: that is their word alone,
/// and the place they keep ([`mark_given`]) says it too.
///
/// No server gives an id up to this one there. Every landing goes by it.
async fn given_there(tx: &mut sqlx::PgConnection, space: u64) -> Result<Given, sqlx::Error> {
    let (stored, known, heard): (Option<i64>, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT m.id, greatest(m.id, s.replica_checked, s.given_through, t.own - 1),
                greatest(s.hub_through, t.heard - 1)
         FROM (SELECT max(id) AS id FROM messages WHERE space = $1 AND id > 0) m
         LEFT JOIN spaces s ON s.id = $1
         LEFT JOIN (SELECT max(first) FILTER (WHERE trust = 2) AS own, max(first) AS heard
                    FROM takeovers WHERE space = $1) t ON true",
    )
    .bind(i(space))
    .fetch_one(tx)
    .await?;
    let known = known.map_or(0, u);
    let heard = heard.map_or(0, u).min(known.saturating_add(FAILOVER_GAP));
    Ok(Given {
        stored: stored.map_or(0, u),
        known,
        through: known.max(heard),
    })
}

struct Given {
    /// The highest one stored here.
    stored: u64,
    /// By more than its hub's word.
    known: u64,
    through: u64,
}

/// Has the server's message ids go on past those given in space `space` as
/// its copy lands here ([`given_there`]), in its transaction. Refused,
/// changing nothing, where they are past [`id_ceiling`].
///
/// No id is given twice: the sequence is only ever moved forward, and while
/// it is, until the transaction ends, a message being stored waits for its
/// id. It is left alone where it is past them already.
pub async fn advance_message_ids(
    tx: &mut sqlx::PgConnection,
    space: u64,
) -> Result<(), MessageIds> {
    let given = given_there(tx, space).await?;
    if given.through == 0 {
        return Ok(());
    }
    // Where it has to move at all, not right behind them: the hub before may
    // have moved on to the same number for this conversation's sake, and given
    // the next ones in another that is taken over here.
    let further = given.through.saturating_add(random() % FAILOVER_HOP);
    give_past(tx, given.known, given.through, further, 0).await?;
    if given.through > given.stored {
        mark_given(tx, space, given.through).await?;
    }
    Ok(())
}

/// As [`advance_message_ids`] where the hub before may have given ids this
/// copy never heard of: past them too, by [`FAILOVER_GAP`]. Returns the first
/// id that may be given now.
///
/// The gap counts from the copy, not from where the ids here are, so that a
/// hub that takes over many conversations at once leaves one gap for all.
/// Past that already, it leaves [`FAILOVER_HOP`]: two servers can be at the
/// same id, where a conversation moved from one to the other, and the hub
/// before gave the next ones.
pub async fn leave_gap(tx: &mut sqlx::PgConnection, space: u64) -> Result<u64, MessageIds> {
    let given = given_there(tx, space).await?;
    let gap = FAILOVER_GAP + random() % FAILOVER_GAP;
    let to = given.through.saturating_add(gap);
    let to = to.min(MAX_MESSAGE_ID).max(given.through);
    let hop = FAILOVER_HOP + random() % FAILOVER_HOP;
    let last = give_past(tx, given.known, to, to, hop).await?;
    mark_given(tx, space, last).await?;
    Ok(last + 1)
}

/// Where numbers begin that no hub before gave in `space`, up to all known and
/// as far again as a failover leaves free: for what comes back beside others of
/// the same number.
pub(crate) async fn unused_there(
    tx: &mut sqlx::PgConnection,
    space: u64,
) -> Result<u64, sqlx::Error> {
    let given = given_there(tx, space).await?;
    let gap = FAILOVER_GAP + random() % FAILOVER_GAP;
    Ok(given.through.saturating_add(gap))
}

fn random() -> u64 {
    let mut bytes = [0; 8];
    getrandom::getrandom(&mut bytes).expect("the operating system's random source");
    u64::from_le_bytes(bytes)
}

/// Keeps among `space`'s messages that ids up to `through` are given: the
/// place of a deleted one, in no channel, at no time. So it shows nowhere, and
/// whoever goes on from a copy goes on past it, a server that knows nothing of
/// failovers too. It goes as any such place does, once a newer message is there.
async fn mark_given(
    tx: &mut sqlx::PgConnection,
    space: u64,
    through: u64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO messages (space, id, channel, sender_device, epoch, envelope, server_time, deleted_hash)
         VALUES ($1, $2, 0, '', 0, '', 0, sha256(''))
         ON CONFLICT (space, id) DO NOTHING",
    )
    .bind(i(space))
    .bind(i(through))
    .execute(tx)
    .await?;
    Ok(())
}

/// Moves the sequence to `to` where it is before `least`, or else by `hop`,
/// for a conversation known to have ids up to `known`. Returns the last id given
/// then, or one before it.
async fn give_past(
    tx: &mut sqlx::PgConnection,
    known: u64,
    least: u64,
    to: u64,
    hop: u64,
) -> Result<u64, MessageIds> {
    // One landing at a time: each only looks at the sequence at first, and
    // two that have looked would wait for each other to move it.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('advance_message_ids'))")
        .execute(&mut *tx)
        .await?;
    let given: Option<i64> = sqlx::query_scalar(LAST_ID_GIVEN)
        .fetch_one(&mut *tx)
        .await?;
    let mut to = to;
    if let Some(given) = given.map(u).filter(|given| *given >= least) {
        if hop == 0 {
            return Ok(given);
        }
        to = given.saturating_add(hop);
    }
    let ceiling = id_ceiling(tx).await?;
    if known > ceiling {
        return Err(MessageIds::PastCeiling {
            max: known,
            ceiling,
        });
    }
    // Changes nothing but takes the sequence's lock, which `LOCK` can't:
    // an id given between reading where it is and moving it would be given
    // again.
    sqlx::query("ALTER SEQUENCE messages_id_seq INCREMENT BY 1")
        .execute(&mut *tx)
        .await?;
    // One given since it was read may be past `to`.
    let last: i64 = sqlx::query_scalar(
        "SELECT CASE WHEN is_called AND last_value >= $1 THEN last_value
                     ELSE setval('messages_id_seq', $1) END
         FROM messages_id_seq",
    )
    .bind(i(to))
    .fetch_one(&mut *tx)
    .await?;
    Ok(u(last))
}

/// How far the server's numbers may be past the newest message of a
/// conversation here before its copies are told: well within what they leave
/// free when they take it over ([`FAILOVER_GAP`]).
const NOTED_AFTER: i64 = 1 << 22;

/// The conversations here that aren't copies, this server's own community
/// (space 0) among them, and that another server asked for lately: only what
/// has a copy needs to tell one.
const COPIED: &str = "SELECT id FROM spaces s
         WHERE landed AND EXISTS (SELECT 1 FROM peer_contact p WHERE p.space = s.id)
     UNION SELECT 0 WHERE EXISTS (SELECT 1 FROM governance_log WHERE space = 0)
                      AND EXISTS (SELECT 1 FROM founding_contact WHERE space = 0)";

/// How long after one landing its numbers are told, so that all that land in
/// one go are told of once.
const NOTED_WITHIN: Duration = Duration::from_secs(2);

/// Keeps in every conversation that this server is the hub of and others copy
/// how far its numbers have gone, where that is far past the newest message
/// there ([`mark_given`]): the next one it gives there will be past that, and a
/// copy that takes the conversation over must know, or it goes on below ids
/// which other copies and apps have. Copies hear of it as of any new message.
/// Run hourly, soon after a landing that moves the numbers on ([`note_soon`]),
/// and by the first start after a restore (db.rs).
pub async fn note_given(pool: &sqlx::PgPool) -> Result<(), sqlx::Error> {
    let behind: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT s.id FROM ({COPIED}) s
         WHERE coalesce((SELECT max(id) FROM messages WHERE space = s.id), 0)
             < coalesce(({LAST_ID_GIVEN}), 0) - $1"
    )))
    .bind(NOTED_AFTER)
    .fetch_all(pool)
    .await?;
    // So many at once hold no row for long.
    for spaces in behind.chunks(1_000) {
        let mut tx = pool.begin().await?;
        // One of its own, so that it is nobody's.
        let last: i64 = sqlx::query_scalar("SELECT nextval('messages_id_seq')")
            .fetch_one(&mut *tx)
            .await?;
        for sql in [
            "INSERT INTO messages (space, id, channel, sender_device, epoch, envelope, server_time, deleted_hash)
             SELECT s, $2, 0, '', 0, '', 0, sha256('') FROM unnest($1::bigint[]) s
             ON CONFLICT DO NOTHING",
            // The place before it has said what it could.
            "DELETE FROM messages WHERE space = ANY($1) AND channel = 0 AND id < $2
               AND deleted_hash IS NOT NULL AND send_id IS NULL",
        ] {
            sqlx::query(sql)
                .bind(spaces)
                .bind(last)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
    }
    Ok(())
}

/// Runs [`note_given`] shortly, once for all that asks for it until then. A
/// server that stops before does it within its first hour.
pub(crate) fn note_soon(pool: &sqlx::PgPool, events: &Arc<crate::bus::Events>) {
    use std::sync::atomic::Ordering::SeqCst;
    if events.noting.swap(true, SeqCst) {
        return;
    }
    let (pool, events) = (pool.clone(), events.clone());
    tokio::spawn(async move {
        tokio::time::sleep(NOTED_WITHIN).await;
        events.noting.store(false, SeqCst);
        if let Err(e) = note_given(&pool).await {
            tracing::warn!(error = %e, "noting how far message numbers have gone failed; retrying in an hour");
        }
    });
}

/// Answers asking again for `source`'s copy with `reason` for `seconds`:
/// a member's asking for at most an hour, a network peer's listing for all
/// of it.
pub(crate) async fn keep_refusal(app: &App, source: &Source, reason: &str, seconds: i32) {
    let kept = sqlx::query(
        "INSERT INTO move_refusals (moved_from, moved_space, reason, kept_seconds) VALUES ($1, $2, $3, $4)
         ON CONFLICT (moved_from, moved_space)
         DO UPDATE SET reason = $3, refused_at = now(), kept_seconds = $4",
    )
    .bind(source.from.to_string())
    .bind(i(source.space))
    .bind(reason)
    .bind(seconds)
    .execute(&app.pool)
    .await;
    if let Err(e) = kept {
        tracing::warn!(error = %e, space = source.id, "why a copy was refused couldn't be kept; asking again copies it again");
    }
}

/// Deletes a copy that won't land, or a replica no longer kept, with
/// everything stored for it.
pub(crate) async fn drop_copy(app: &App, source: &Source) {
    let id = source.id;
    let dropped = async {
        let beside = held_beside(app, id).await?;
        let mut tx = app.pool.begin().await?;
        let gone: Option<i64> = sqlx::query_scalar(
            "DELETE FROM spaces WHERE id = $1 AND NOT landed AND copier = $2 RETURNING id",
        )
        .bind(i(id))
        .bind(source.copier.as_slice())
        .fetch_optional(&mut *tx)
        .await?;
        if gone.is_some() {
            delete_stored(&mut tx, id, &beside).await?;
        }
        tx.commit().await?;
        Ok::<_, ServerError>(())
    }
    .await;
    match dropped {
        Ok(()) => app.spaces.forget(id).await,
        Err(e) => {
            tracing::warn!(error = %e, space = id, "a dropped copy couldn't be deleted; the sweep resumes it, to be given up again");
        }
    }
}

/// The spaces here a copy `id` may have taken files from that weren't its
/// to take, as an earlier version of this server let it: those of the same
/// conversation hosted here, now or once, that didn't give way to the hub
/// it was copied from.
async fn held_beside(app: &App, id: u64) -> Result<Vec<i64>, ServerError> {
    let copy: Option<(Vec<u8>, String, i64)> = sqlx::query_as(
        "SELECT g.hash, s.moved_from, s.moved_space FROM spaces s
         JOIN governance_log g ON g.space = s.id AND g.sequence = 0
         WHERE s.id = $1 AND s.moved_from IS NOT NULL",
    )
    .bind(i(id))
    .fetch_optional(&app.pool)
    .await?;
    let Some((root, from, space)) = copy else {
        return Ok(Vec::new());
    };
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT o.id FROM (SELECT id FROM spaces WHERE landed UNION ALL SELECT 0) o
         JOIN governance_log g ON g.space = o.id AND g.sequence = 0
         WHERE g.hash = $1 AND o.id <> $2",
    )
    .bind(&root)
    .bind(i(id))
    .fetch_all(&app.pool)
    .await?;
    let mut beside = Vec::new();
    for other in ids.into_iter().map(u) {
        let gone = given_way_to(app, other).await?;
        if !gone.is_some_and(|hub| hub.domain.to_string() == from && i(hub.space) == space) {
            beside.push(i(other));
        }
    }
    Ok(beside)
}

/// Deletes what is stored for copy `id`, whose row was just deleted. A
/// file of a message a space in `beside` ([`held_beside`]) holds too goes
/// to that space rather than with the copy, which took it from there; not
/// one brought from a hub, or any hub could leave files there.
async fn delete_stored(
    tx: &mut sqlx::PgConnection,
    id: u64,
    beside: &[i64],
) -> Result<(), sqlx::Error> {
    if !beside.is_empty() {
        // Before any file's row, as every change to them (media.rs).
        sqlx::query("SELECT bytes FROM media_usage FOR UPDATE")
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE blobs b SET space = m.space, channel = m.channel FROM messages m
             WHERE b.space = $1 AND NOT b.doomed AND m.space = ANY($2) AND m.id = b.message
               AND substr(b.token_hash, 17) <> $3",
        )
        .bind(i(id))
        .bind(beside)
        .bind(crate::media::BROUGHT.as_slice())
        .execute(&mut *tx)
        .await?;
    }
    for delete in [
        "DELETE FROM messages WHERE space = $1",
        "DELETE FROM deleted_sends WHERE space = $1",
        "DELETE FROM groups WHERE space = $1",
        "DELETE FROM group_segments WHERE space = $1",
        "DELETE FROM attestations WHERE space = $1",
        "DELETE FROM member_statuses WHERE space = $1",
        "DELETE FROM governance_log WHERE space = $1",
    ] {
        sqlx::query(delete).bind(i(id)).execute(&mut *tx).await?;
    }
    Ok(())
}

/// Deletes replica `id`, whichever process follows it, with everything
/// stored for it: its log split from its conversation's (failover.rs).
/// Members' apps ask for a copy again, copied afresh from the hub.
pub(crate) async fn delete_replica(app: &App, id: u64) {
    let dropped = async {
        let beside = held_beside(app, id).await?;
        let mut tx = app.pool.begin().await?;
        let gone: Option<i64> = sqlx::query_scalar(
            "DELETE FROM spaces WHERE id = $1 AND replica AND NOT landed RETURNING id",
        )
        .bind(i(id))
        .fetch_optional(&mut *tx)
        .await?;
        if gone.is_some() {
            delete_stored(&mut tx, id, &beside).await?;
        }
        tx.commit().await?;
        Ok::<_, ServerError>(())
    }
    .await;
    match dropped {
        Ok(()) => app.spaces.forget(id).await,
        Err(e) => {
            tracing::warn!(error = %e, space = id, "a replica whose log split couldn't be deleted; its follower keeps failing on it");
        }
    }
}

/// Resumes copies whose copier stopped (a process that ended, a failure),
/// as many as this process has places for: each then lands, or is given
/// up as [`give_up`] says. Run every 90 seconds, and so at start.
pub async fn sweep(app: &Arc<App>) -> Result<(), ServerError> {
    let stale: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM spaces WHERE NOT landed AND NOT (replica AND copied_at IS NOT NULL)
           AND (progress_at IS NULL OR progress_at < now() - make_interval(secs => $1))
         ORDER BY progress_at NULLS FIRST",
    )
    .bind(f64::from(LEASE_SECONDS))
    .fetch_all(&app.pool)
    .await?;
    for id in stale {
        resume(app, u(id)).await?;
    }
    sqlx::query(
        "DELETE FROM move_refusals WHERE refused_at < now() - make_interval(secs => kept_seconds)",
    )
    .execute(&app.pool)
    .await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct MovedFrom {
    from: u64,
}

/// `GET /v1/peer/moves/{space}?from={id}`: whether the copy of the
/// asking server's space `from`, held here as `space`, is complete, lacks no
/// file, and its copier alive (a replica's follower, any process's, always is); answered
/// only to that server, and noted (`ready_at`).
pub async fn ready(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(space): Path<u64>,
    Query(q): Query<MovedFrom>,
    uri: axum::http::Uri,
) -> Result<Response, crate::account::Failure> {
    let ip = crate::gateway::client_ip(app.config.behind_proxy, addr, &headers);
    let path = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
    let peer = peer::authenticate(&app, ip, "GET", path, &headers, &[]).await?;
    // Noted, so the copy is never dropped while a move this answer lets
    // through may yet be stored (`give_up`).
    let head: Option<(Option<i64>, Option<Vec<u8>>)> = sqlx::query_as(concat!(
        "UPDATE spaces s SET ready_at = now()
         WHERE id = $1 AND moved_from = $2 AND moved_space = $3 AND copied_at IS NOT NULL
           AND (landed OR replica OR progress_at > now() - make_interval(secs => $4))
           AND (landed OR NOT EXISTS (SELECT 1 FROM blobs
                WHERE space = s.id AND ",
        lacked!(),
        "))
         RETURNING (SELECT max(sequence) FROM governance_log g WHERE g.space = s.id), moved_grant",
    ))
    .bind(i(space))
    .bind(peer.to_string())
    .bind(i(q.from))
    .bind(f64::from(LEASE_SECONDS))
    .fetch_optional(&app.pool)
    .await
    .map_err(ServerError::from)?;
    let Some((Some(head), grant)) = head else {
        return Err(peer::not_named("no complete copy of that space"));
    };
    // Members may have joined, or left this server's community, since the
    // copy was asked for: the move is taken only while this server would
    // still take the copy.
    if !still_hosts(&app, space, head, grant.is_some()).await? {
        return Err(peer::not_named(
            "the copy's members no longer include an account here or all belong to this server's community",
        ));
    }
    Ok(peer::answer(pb::PeerMoveReady {
        head_sequence: u(head),
        grant: grant.and_then(|g| Signed::decode(g.as_slice()).ok()),
    }))
}

/// Whether this server would still copy the conversation its copy `id`
/// holds, as of entry `head`: one of its members has an account here, or
/// it hosts it for members of its community (`granted`: a member granted
/// the copy); for a community, its log names this server to keep a copy.
async fn still_hosts(app: &App, id: u64, head: i64, granted: bool) -> Result<bool, ServerError> {
    let who = who(app, id, head).await?;
    if !who.is_conversation {
        // A community moves only to a server keeping its copy for the
        // network, which its log names.
        return Ok(who.keeps);
    }
    let members: Vec<&[u8]> = who
        .members
        .iter()
        .map(|k| k.as_bytes().as_slice())
        .collect();
    let home: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = ANY($1))",
    )
    .bind(&members)
    .fetch_one(&app.pool)
    .await?;
    Ok(home || hosts_for_members(app, granted, &who.members).await)
}

/// Who the log of space `id`, held here through entry `head`, names. A long
/// log takes seconds to replay, and another server may ask as often as it
/// likes: one served here is held replayed already.
async fn who(app: &App, id: u64, head: i64) -> Result<Arc<Who>, ServerError> {
    let here = &app.config.domain;
    if let Some(service) = app.spaces.get(id).await? {
        service.sync().await?;
        if let Some(who) = service.inspect(|state| Who::of(state, here)).await {
            return Ok(Arc::new(who));
        }
    }
    let known = {
        let mut copies = app.copies.copying.who.lock().expect("known copies lock");
        if copies.len() >= KNOWN_COPIES && !copies.contains_key(&id) {
            copies.retain(|_, known| Arc::strong_count(known) > 1);
        }
        copies.entry(id).or_default().clone()
    };
    let mut known = known.lock().await;
    if let Some((at, hash, who)) = known.as_ref().filter(|(at, ..)| *at >= head) {
        let held: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT hash FROM governance_log WHERE space = $1 AND sequence = $2",
        )
        .bind(i(id))
        .bind(at)
        .fetch_optional(&app.pool)
        .await?;
        if held.is_some_and(|held| held == hash) {
            return Ok(who.clone());
        }
    }
    let state = replay(app, id, head)
        .await?
        .ok_or_else(|| ServerError::Corrupt(format!("copied space {id}: the copy holds no log")))?;
    let who = Arc::new(Who::of(&state, here));
    *known = Some((head, state.head_hash, who.clone()));
    Ok(who)
}

/// Refuses a move of `conversation` made at `at` (Unix seconds) within
/// `MOVE_EVERY_DAYS` of its last, as this server stored that one (a move
/// made elsewhere is stored here when copied, seconds after), so members
/// can't bounce it between servers. A failover carrying signed
/// reachability reports from most members is exempt, and one whose other
/// members are all out of reach is let through (failover.rs decides both
/// before or after calling this).
pub(crate) async fn once_a_week(
    app: &App,
    conversation: &crate::community::CommunityService,
    at: u64,
) -> Result<(), Failure> {
    let last = conversation.last_moved_at().await;
    once_a_week_after(app, conversation, last, at).await
}

/// As [`once_a_week`], judged from the move at entry `last`.
pub(crate) async fn once_a_week_after(
    app: &App,
    conversation: &crate::community::CommunityService,
    last: Option<u64>,
    at: u64,
) -> Result<(), Failure> {
    let Some(last) = last else {
        return Ok(());
    };
    let left: Option<f64> = sqlx::query_scalar(
        "SELECT extract(epoch FROM appended_at + make_interval(days => $3) - to_timestamp($4))::float8
         FROM governance_log WHERE space = $1 AND sequence = $2",
    )
    .bind(i(conversation.space()))
    .bind(i(last))
    .bind(MOVE_EVERY_DAYS)
    .bind(at as f64)
    .fetch_optional(&app.pool)
    .await
    .map_err(ServerError::from)?;
    let what = kind(conversation.state().await.as_ref());
    match left {
        Some(left) if left > 0.0 => Err(refused(
            ErrorCode::NotPermitted,
            &format!(
                "This {what} moved less than a week ago. It can move again {}.",
                in_time_to_come(left)
            ),
        )),
        _ => Ok(()),
    }
}

/// What a log is, for people: a "community" or a "conversation".
fn kind(state: Option<&Community>) -> &'static str {
    match state {
        Some(c) if !c.is_conversation() => "community",
        _ => "conversation",
    }
}

/// `seconds` from now, for people: "in 3 days", "in 5 hours".
fn in_time_to_come(seconds: f64) -> String {
    let hours = (seconds / 3600.0).ceil().max(1.0) as u64;
    if hours <= 24 {
        let s = if hours == 1 { "" } else { "s" };
        return format!("in {hours} hour{s}");
    }
    let days = (seconds / 86400.0).ceil() as u64;
    format!("in {days} days")
}

/// At the old hub, before it takes `entry`, a move of `conversation` (or
/// of a community): whether the server it names is the home of one of its
/// members, or one a member granted a copy to (for a community, one its
/// log names to keep copies, which the log's replay checks), and holds a
/// complete copy up to the entry before it.
pub async fn check_ready(
    app: &App,
    conversation: &crate::community::CommunityService,
    entry_signed: &Signed,
) -> Result<(), Failure> {
    let space = conversation.space();
    let Ok((entry, _)) = community::open_entry(entry_signed) else {
        // Refused as it is when submitted.
        return Ok(());
    };
    let Some(pb::community_entry::Change::HubMove(m)) = entry.change else {
        return Ok(());
    };
    let state = conversation.state().await;
    let what = kind(state.as_ref());
    if !app.config.hub_moves {
        return Err(refused(
            ErrorCode::NotPermitted,
            if what == "community" {
                "Moving communities is turned off on this server."
            } else {
                "Moving conversations is turned off on this server."
            },
        ));
    }
    if m.reason == pb::MoveReason::Failover as i32 {
        return Err(refused(
            ErrorCode::NotPermitted,
            &format!(
                "This {what}'s server can be reached, so it doesn't fail over. Move it instead."
            ),
        ));
    }
    let Ok(to) = Host::parse(&m.to_domain) else {
        return Ok(());
    };
    let Some(state) = state else {
        return Ok(());
    };
    if to == app.config.domain && state.is_conversation() {
        return Err(refused(
            ErrorCode::NotPermitted,
            "This conversation is already on this server.",
        ));
    }
    // Refused as it is when submitted, before anything is fetched: a
    // community moves only by those its log entitles, to a server it
    // names to keep its copy.
    if !state.is_conversation()
        && let Err(e) = state.clone().apply(entry_signed)
    {
        return Err(crate::community::refused(&e).into());
    }
    // Checked before anything is fetched from the server the move names.
    once_a_week(app, conversation, crate::gateway::now_seconds()).await?;
    let Some(_asks) = app.move_checks.take(to.clone()) else {
        return Err(refused(
            ErrorCode::SpaceMoving,
            "Other conversations are moving to that server right now. The app will try again.",
        ));
    };
    let path = format!("/v1/peer/moves/{}?from={space}", m.space);
    // Any member may name any server here: it gets the door only if this
    // one deals with it.
    let give = Give::IfTold;
    let ready =
        peer::pull_granted::<pb::PeerMoveReady>(app, &to, &path, give, None, PULL_TIMEOUT, 4096)
            .await;
    if state.is_conversation() && !conversation.is_member_home(&to).await {
        let granted = match &ready {
            Ok(pb::PeerMoveReady {
                grant: Some(grant), ..
            }) => peer::granted(app, conversation, &to, grant).await,
            _ => false,
        };
        if !granted {
            return Err(refused(
                ErrorCode::NotPermitted,
                "A conversation moves only to the home server of one of its members, or to a server a member chose that all of them belong to.",
            ));
        }
    }
    let not_ready = || {
        refused(
            ErrorCode::SpaceMoving,
            &format!(
                "The new server hasn't finished copying this {what} yet. The app will try again."
            ),
        )
    };
    match ready {
        Ok(r) if r.head_sequence.checked_add(1) == Some(entry.sequence) => Ok(()),
        Ok(_) => Err(not_ready()),
        Err(e) => {
            tracing::info!(error = %e, space, "a move's new server isn't ready");
            Err(not_ready())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A log that grew while it was followed is one this server can read back.
    #[test]
    fn a_log_past_what_a_copy_may_have_is_refused_entry_by_entry() {
        let owner = moose_crypto::keys::SigningKey::generate();
        let sign = |sequence, before, change| {
            moose_log::community::sign_entry(&owner, sequence, before, 1_750_000_000, change)
        };
        let content = moose_identity::identity::DocumentContent {
            recovery: moose_identity::identity::RecoveryKey::generate().public(),
            address: moose_identity::address::Address::parse("someone@a.example").unwrap(),
            display_name: "Someone".into(),
            devices: vec![],
            revoked: vec![],
            version: 1,
        };
        let founding = sign(
            0,
            None,
            pb::community_entry::Change::Found(pb::Found {
                name: "Friends".into(),
                owner_document: Some(moose_identity::identity::sign_document(&owner, &content)),
                ..Default::default()
            }),
        );
        let (state, _) = Community::found(&founding).unwrap();
        let change = pb::community_entry::Change::CreateChannel(pb::CreateChannel {
            name: "general".into(),
            ..Default::default()
        });
        let entry = sign(1, Some(community::entry_hash(&founding)), change);
        let here = Hub {
            domain: Host::parse("b.example").unwrap(),
            space: 7,
        };
        let bytes = entry.encoded_len() as u64;
        for (held, fits) in [(bytes, true), (bytes - 1, false)] {
            let mut copied = Copied::of(state.clone(), here.clone());
            copied.held.log = MAX_LOG_BYTES as u64 - held;
            let taken = copied.take(&entry, u64::MAX);
            let refused = matches!(taken, Err(Copying::TooLarge(_)));
            assert_eq!((taken.is_ok(), refused), (fits, !fits));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn one_hub_s_landings_leave_turns_to_another_s_and_wait_briefly_for_files() {
        let pulls = Pulls::default();
        let [busy, other] = ["busy.example", "other.example"].map(|h| Host::parse(h).unwrap());
        let visits: Vec<_> = (0..4).map(|_| Visit::landing(&pulls, &busy)).collect();
        let landings = &pulls.landings;
        let _first = visits[0].turn(landings, false).await.unwrap();
        let _second = visits[1].turn(landings, false).await.unwrap();
        let third = visits[2].turn(landings, false);
        let soon = Duration::from_secs(60);
        assert!(tokio::time::timeout(soon, third).await.is_err());
        let theirs = Visit::landing(&pulls, &other);
        let turn = tokio::time::timeout(soon, theirs.turn(landings, false));
        assert!(turn.await.unwrap().is_some());

        let _file = visits[0].turn(landings, true).await.unwrap();
        let began = tokio::time::Instant::now();
        for _ in 0..2 {
            assert!(visits[3].turn(landings, true).await.is_none());
        }
        assert!(began.elapsed() < 2 * VISIT);
    }

    /// Whether a visit at `pace`, which its hub kept waiting for `waited`
    /// already, gets an answer.
    async fn answered(pulls: &Pulls, pace: Pace, waited: Duration) -> bool {
        let visit = Visit::new(pace, Vec::new());
        *visit.waited.lock().unwrap() = waited;
        let pulled = visit.pull((pulls, 1000), 1, async { Ok(()) }, |()| 0);
        let within = tokio::time::timeout(Duration::from_millis(100), pulled);
        within.await.is_ok_and(|answer| answer.is_ok())
    }

    #[tokio::test]
    async fn slow_hubs_take_no_place_of_the_others_and_a_visit_ends() {
        let soon = Duration::ZERO;
        let pulls = Pulls::default();
        let _slow = pulls.slow.acquire_many(PULLS_FROM_SLOW as u32).await;
        assert!(!answered(&pulls, Pace::Slow, soon).await);
        assert!(!answered(&pulls, Pace::New, soon).await);
        assert!(answered(&pulls, Pace::Quick, soon).await);
        let late = answered(&pulls, Pace::Quick, VISIT).await;
        assert!(!late, "its time was up");
    }

    #[test]
    fn places_for_copies_go_to_those_who_waited_longest() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut line = Line::default();
        assert!(line.turn(b"a", 1, start));
        assert!(!line.waits(start));
        assert!(!line.turn(b"b", 0, at(1)));
        assert!(!line.turn(b"c", 0, at(2)));
        assert!(line.waits(at(2)));
        // One comes free: whoever asks later doesn't take it before those
        // who waited, unless they no longer ask.
        assert!(!line.turn(b"d", 1, at(3)));
        assert!(!line.turn(b"c", 1, at(4)));
        assert!(line.turn(b"b", 1, at(5)));
        assert!(!line.turn(b"d", 1, at(6)));
        assert!(line.turn(b"d", 1, at(6) + OFFERED));
        assert!(line.waits(at(17)));
        assert!(!line.waits(at(4) + IN_LINE));
    }
}
