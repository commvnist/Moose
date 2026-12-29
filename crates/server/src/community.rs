//! The community's signed log on this server: every entry is checked by the
//! shared core's replay before it is stored, and the replayed state is kept
//! in memory.
//!
//! Appends are serialised by the state lock within a process and by the
//! table's primary key across processes, so two writers can never store two
//! entries at one sequence. When several processes serve the server, each
//! catches up from the table before appending, when another process says it
//! appended, and after any fan-out it may have missed.

use std::collections::HashSet;
use std::net::IpAddr;

use moose_core::address::Host;
use moose_core::community::{self, Community, Effect, EntryError, Hash, Hub, Id, Invite};
use moose_core::encryption::{Assignment, GroupMode, ReaderTracker, Readers};
use moose_core::identity::KnownIdentity;
use moose_core::keys::PublicKey;
use moose_core::wait;
use moose_proto::Message;
use moose_proto::v1::{self as pb, ErrorCode, Signed, community_entry::Change};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::sync::Arc;

use tokio::sync::{Mutex, RwLock};

use crate::Outgoing;
use crate::bus::Events;
use crate::collecting::{self, Collecting, Waits};
use crate::db;
use crate::delivery::{check_key_packages, store_key_packages};
use crate::error::{ApiError, ServerError};
use crate::gateway::now_seconds;
use crate::log_allowance::{LogAllowance, Over, Whose};
use crate::told::{self, Stamp};

/// How far an entry's own time may be from the server's clock.
pub const MAX_CLOCK_SKEW_SECONDS: u64 = 300;
pub const MAX_ENTRIES_PER_PAGE: u32 = 500;
const BAN_PREFIX_DAYS: i32 = 30;
/// How long an entry given back that this server refuses by rules of its
/// own is refused unread, and how many of those are kept.
const PUT_OFF_SECONDS: u64 = 60;
const PUT_OFF: usize = 1024;
/// Days a conversation that moved away keeps what it stored here.
pub const MOVED_KEPT_DAYS: i32 = 7;
const CLAIM_TOKEN: &str = "claim_token_sha256";
/// The most devices one `GroupBehind` ranks.
const RANKED: usize = 8;

/// The refusal of something made at `made_at` by a device whose clock isn't
/// near this server's. Either may be the wrong one, so the log has by how
/// much: when many devices differ by about the same, it's the server's.
pub(crate) fn clock_off(made_at: u64, now: u64) -> ApiError {
    tracing::warn!(
        seconds_ahead = made_at as i64 - now as i64,
        "refused: a device's clock and this server's are more than 5 minutes apart. If this repeats for many people, this server's clock is wrong"
    );
    ApiError::new(
        ErrorCode::Clock,
        "Your device's clock is more than 5 minutes off. Set it to update automatically, then try again.",
    )
}

/// A log's readers and groups, and when it named each server in a role,
/// as it replays.
struct Views {
    tracker: ReaderTracker,
    groups: Assignment,
    homes: HomeSpans,
    /// For each group, the devices entries here made its readers since the
    /// newest commit stored here, by the sequence that did: no commit has
    /// put them in the group yet, so they can't make the next one.
    waiting: std::collections::BTreeMap<Id, std::collections::BTreeMap<PublicKey, u64>>,
    /// For each group, the entries here that changed its readers since that
    /// commit, and whether each took a device away. At most [`CHANGES_KEPT`].
    changed: std::collections::BTreeMap<Id, std::collections::BTreeMap<u64, bool>>,
}

const CHANGES_KEPT: usize = 100;

/// When a space's log named each host in each role, a member's home
/// apart from a server keeping copies: a member's home is served the
/// entries it was named across, a server keeping copies only while it
/// shares a network with this one.
#[derive(Default)]
struct HomeSpans {
    member_homes: Spans,
    keepers: Spans,
}

impl HomeSpans {
    /// Takes in the state after one more entry.
    fn observe(&mut self, state: &Community) {
        let at = state.head_sequence;
        // A community's members' homes keep no copies of it.
        let homes = if state.is_conversation() {
            state
                .members
                .values()
                .map(|m| m.identity.document().address.host())
                .collect()
        } else {
            Default::default()
        };
        let keepers = state.replica_servers.iter().collect();
        self.member_homes.observe(at, homes);
        self.keepers.observe(at, keepers);
    }
}

/// For each host a log ever named in one role, the spans of entries that
/// named it: from the entry that started naming it to the one that
/// stopped (none while it still does), oldest first.
#[derive(Default)]
struct Spans(std::collections::BTreeMap<Host, Vec<(u64, Option<u64>)>>);

impl Spans {
    /// Takes in the hosts named after entry `at`.
    fn observe(&mut self, at: u64, named: std::collections::BTreeSet<&Host>) {
        for (host, spans) in &mut self.0 {
            if let Some(last @ (_, None)) = spans.last_mut()
                && !named.contains(host)
            {
                last.1 = Some(at);
            }
        }
        for host in named {
            let spans = self.0.entry(host.clone()).or_default();
            if !matches!(spans.last(), Some((_, None))) {
                spans.push((at, None));
            }
        }
    }

    /// The entry that stopped naming `host`, where entry `after` named it.
    fn stopped_after(&self, host: &Host, after: u64) -> Option<u64> {
        let spans = self.0.get(host)?;
        // The last span started at or before `after`.
        let i = spans
            .partition_point(|&(from, _)| from <= after)
            .checked_sub(1)?;
        match spans[i] {
            (_, Some(to)) if after < to => Some(to),
            _ => None,
        }
    }
}

impl Views {
    fn new(mode: GroupMode) -> Self {
        Views {
            tracker: ReaderTracker::default(),
            groups: Assignment::new(mode),
            homes: HomeSpans::default(),
            waiting: Default::default(),
            changed: Default::default(),
        }
    }

    /// Takes in one more entry; returns the groups it left behind, each
    /// with the readers its channels had before the entry when `live` (a
    /// replay at start-up ranks no one, so it keeps none).
    fn observe(
        &mut self,
        state: &Community,
        effect: &Effect,
        live: bool,
    ) -> Vec<(Id, Option<Readers>)> {
        // Who read each group before: kept only for an entry that can
        // change readers, one reader set per group.
        let before: std::collections::BTreeMap<Id, Readers> = match effect {
            _ if !live => Default::default(),
            Effect::None | Effect::MessageDeleted { .. } => Default::default(),
            _ => self
                .groups
                .groups()
                .iter()
                .filter_map(|(&name, g)| {
                    let channel = g.channels.first()?;
                    Some((name, self.tracker.readers.get(channel)?.clone()))
                })
                .collect(),
        };
        let was: std::collections::BTreeMap<Id, Id> = if before.is_empty() {
            Default::default()
        } else {
            self.groups
                .groups()
                .iter()
                .flat_map(|(&name, g)| g.channels.iter().map(move |&c| (c, name)))
                .collect()
        };
        self.homes.observe(state);
        let changed = self.tracker.observe(state, effect, &|_| None);
        let change = self.groups.update(state, &self.tracker, &changed);
        change
            .changed
            .into_iter()
            .map(|group| {
                // The readers its channels had: those of the group any of
                // them was in, which held equal readers.
                let earlier = self.groups.group(group).and_then(|g| {
                    g.channels
                        .iter()
                        .find_map(|c| was.get(c))
                        .and_then(|old| before.get(old).cloned())
                });
                (group, earlier)
            })
            .collect()
    }
}

/// Whom a community message mentions, for waking devices.
#[derive(Debug, PartialEq, Eq)]
pub enum Mentioned {
    /// @everyone, by a sender who may.
    Everyone,
    /// These members.
    These(std::collections::BTreeSet<PublicKey>),
}

/// Whose mentions wake devices.
#[derive(Clone, Copy)]
pub enum Mentioner<'a> {
    Known(&'a PublicKey),
    /// An unnamed member, whose mention token says whom they may name.
    Sealed(MayMention),
}

/// What a sealed message's mention token pays for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MayMention {
    /// It has none.
    #[default]
    NoOne,
    /// Members, and members of roles anyone may mention.
    Named,
    /// Also @everyone, and members of any role.
    Everyone,
}

/// A group of text channels as it stands.
pub struct GroupView {
    pub channels: std::collections::BTreeSet<Id>,
    pub newest: u64,
    pub readers: Readers,
}

pub struct CommunityService {
    /// This service, for what goes on after a request.
    me: std::sync::Weak<Self>,
    pub(crate) pool: PgPool,
    /// The log this service keeps: 0 is the server's community, any other
    /// a conversation hosted beside it.
    space: u64,
    /// For a conversation, the home account's identity that made the
    /// space, the only one that may found it, and the kind it was made for.
    creator: Option<(PublicKey, pb::SpaceKind)>,
    /// This server's domain, for a conversation: a hub its log names
    /// other than this server and this space means it moved away.
    here: Option<Host>,
    /// For a replica, the hub it follows while its log names none: the
    /// server the conversation was founded on.
    founded_at: Option<Hub>,
    state: RwLock<Option<Community>>,
    /// Counts each time the state is taken to be written, before it is let
    /// go, and each time who is held out is worked out again: what was read
    /// of membership before still holds while this is the same.
    written: std::sync::atomic::AtomicU64,
    /// Who may read each channel, the newest entry that changed it, and
    /// each text channel's group. Written only under the state's write
    /// lock, so it never runs ahead of or behind the state for long.
    views: std::sync::RwLock<Views>,
    events: Arc<Events>,
    pub(crate) statuses: crate::status::Kept,
    /// Set, under the state's write lock, once the sweep deleted this
    /// space; a request that still holds the service finds it gone.
    deleted: std::sync::atomic::AtomicBool,
    /// Whether this server serves this space as its hub, or keeps a copy
    /// for another: one whose log names this server already isn't written
    /// until it holds the last of what its old hub stored, and message ids
    /// given here come after its own (`moves::land`).
    landed: std::sync::atomic::AtomicBool,
    /// Held shared by each write outside the log (key packages, commits,
    /// messages) from its access check to its insert, and exclusively by
    /// the sweep's delete, so no such write lands in a deleted space.
    /// Taken before the state lock wherever both are held.
    writes: RwLock<()>,
    /// Held while a commit or message here is stored and its event sent
    /// (delivery.rs), so both go in one order.
    pub(crate) order: Mutex<()>,
    /// Set once what writes here stored for a space another process
    /// deleted is gone too.
    purged: std::sync::atomic::AtomicBool,
    /// The side of a split that won against this copy by a failover's
    /// rule (failover.rs), if one did: writes here are refused, naming its
    /// hub.
    superseded: std::sync::RwLock<Option<pb::Superseded>>,
    /// At the hub a failover moved this conversation to: the old hub's
    /// side of the split (its entries after it), as it answered when it
    /// gave way (failover.rs), checked to follow on from the split.
    lost_side: std::sync::RwLock<Option<Vec<Signed>>>,
    /// What that side narrows beyond what members carried here already,
    /// which this server holds members to until they carry the rest.
    held: std::sync::RwLock<Option<Held>>,
    /// When this server stored each join entry a verification wait has
    /// asked about, by sequence, in seconds since the epoch.
    stored_at: std::sync::Mutex<std::collections::HashMap<u64, u64>>,
    /// What each person may still write to this log. Changed only under
    /// the state's write lock.
    allowance: std::sync::Mutex<LogAllowance>,
    /// Entries given back that [`Self::check_listing`] or [`Self::put_off`]
    /// refused, by their hash, each with the time it is next looked at:
    /// every app that holds one offers it each second.
    refused_lately: std::sync::Mutex<std::collections::HashMap<[u8; 32], u64>>,
    /// After a backup was put back: whether new changes wait for what
    /// members' apps give back (collecting.rs).
    collecting: Option<Collecting>,
}

/// The access a hub holds members to while the losing side of a failover's
/// split is yet to be carried ([`CommunityService::keep_lost_side`]).
struct Held {
    /// The state with what that side narrows taken in.
    access: Community,
    /// The devices of members that side removed or banned, and those it
    /// revoked by a newer identity document.
    devices: std::collections::BTreeSet<PublicKey>,
}

/// Why a side isn't carried over now.
enum Refusal {
    TooLate,
    /// What the old hub answered is still to be carried.
    AnotherFirst,
}

impl Held {
    /// What `lost_side` narrows in `state` and is yet to be carried, if
    /// anything; logged and held to nothing where it doesn't replay.
    fn of(space: u64, state: &Community, lost_side: &[Signed]) -> Option<Self> {
        let access = match state.narrowed_by_lost(lost_side) {
            Ok(access) => access?,
            Err(e) => {
                tracing::warn!(space, error = %e, "the losing side of a failover doesn't follow on from the split; members aren't held to it");
                return None;
            }
        };
        let devices = state
            .members
            .iter()
            .flat_map(|(key, m)| {
                let there = access.members.get(key).map(|m| m.identity.document());
                m.identity
                    .document()
                    .devices
                    .iter()
                    .map(|d| d.device_key)
                    .filter(move |d| there.is_none_or(|doc| doc.device(d).is_err()))
            })
            .collect();
        Some(Self { access, devices })
    }
}

/// The invite a code hash names, if it can still be used at `now`.
fn valid_invite<'a>(c: &'a Community, code_hash: &[u8], now: u64) -> Result<&'a Invite, ApiError> {
    let hash: Hash = code_hash.try_into().map_err(|_| ApiError::malformed())?;
    let invite = c
        .invites
        .get(&hash)
        .ok_or_else(|| refused(&EntryError::NotFound("invite")))?;
    let expired = invite.expires_at != 0 && now > invite.expires_at;
    let used_up = invite.max_uses != 0 && invite.uses >= invite.max_uses;
    if invite.revoked || used_up || c.maker_banned(invite) {
        return Err(ApiError::new(
            ErrorCode::EntryRefused,
            "This invite no longer works. Ask for a new one.",
        ));
    }
    if expired {
        return Err(refused(&EntryError::Invalid(
            "the invite is no longer valid",
        )));
    }
    Ok(invite)
}

/// The network a ban extends to: the /64 of an IPv6 address, or the IPv4
/// address itself.
pub fn prefix(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{v4}/32"),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => format!("{v4}/32"),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
    }
}

/// The network one site is usually given: the /56 of an IPv6 address
/// (spanning 256 /64s), or the IPv4 address itself. For limits a site
/// could otherwise multiply across its /64s.
pub fn site(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{v4}/32"),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => format!("{v4}/32"),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/56", s[0], s[1], s[2], s[3] & 0xff00)
            }
        },
    }
}

/// The network many sites share, a hoster's or a provider's: the /32 of an
/// IPv6 address, the /16 of an IPv4 one.
pub(crate) fn wide(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(v4) => format!("{}.{}/16", v4.octets()[0], v4.octets()[1]),
        IpAddr::V6(v6) => format!("{:x}:{:x}::/32", v6.segments()[0], v6.segments()[1]),
    }
}

/// Of an identity document whose version is ahead of what changes lead to.
pub(crate) const CLOCK_MAY_BE_WRONG: &str =
    "This device's clock may be wrong, so its keys can't be saved. Set the clock and try again.";

pub(crate) fn refused(e: &EntryError) -> ApiError {
    match e {
        EntryError::WrongSequence { .. } | EntryError::WrongPrevious => ApiError::new(
            ErrorCode::StaleHead,
            "The server has newer changes. The app will catch up and try again.",
        ),
        EntryError::NotAMember => ApiError::not_a_member(),
        EntryError::NotPermitted | EntryError::Hierarchy => ApiError::not_permitted(),
        EntryError::OpensChannel => ApiError::new(
            ErrorCode::NotPermitted,
            "That would change who can see the channel, which needs the “Manage roles” permission.",
        ),
        EntryError::OpensHiddenChannel => ApiError::new(
            ErrorCode::NotPermitted,
            "That would let people into a channel you can't see. Ask someone who can see it.",
        ),
        EntryError::VersionLeaps => ApiError::new(ErrorCode::EntryRefused, CLOCK_MAY_BE_WRONG),
        EntryError::Invalid("banned") => ApiError::banned(),
        EntryError::Invalid("the invite is no longer valid") => ApiError::new(
            ErrorCode::EntryRefused,
            "This invite has expired. Ask for a new one.",
        ),
        EntryError::Invalid("the invite is for someone else") => ApiError::new(
            ErrorCode::EntryRefused,
            "This invite was made for someone else, or for you before your keys were changed. Ask for a new one.",
        ),
        EntryError::NotFound("invite") => ApiError::new(
            ErrorCode::NotFound,
            "This invite doesn't exist. Check the link, or ask for a new one.",
        ),
        other => ApiError::new(
            ErrorCode::EntryRefused,
            format!("The server refused this change: {other}."),
        ),
    }
}

/// Whether a stored entry is a `TakeOver`, or carries one from the losing
/// side of a split: a release from before it refuses both.
fn holds_take_over(entry: &Signed) -> bool {
    match community::decode_entry(&entry.body).and_then(|e| e.change) {
        Some(Change::TakeOver(_)) => true,
        Some(Change::LostBranch(lost)) => lost.entries.iter().any(holds_take_over),
        _ => false,
    }
}

/// Whether `lost` holds an entry from after `carried_at`, when a member
/// signed for carrying it over: what is carried was in the other log by then.
/// The two devices' clocks may differ by as much as each may from a server's.
/// The old hub may well have taken entries long after the failover, cut off
/// from the others as it was, so they aren't held against that.
fn dated_later(lost: &pb::LostBranch, carried_at: u64) -> bool {
    let latest = carried_at.saturating_add(2 * MAX_CLOCK_SKEW_SECONDS);
    let made_at = |signed: &Signed| community::open_entry(signed).map(|(e, _)| e.created_at);
    lost.entries
        .iter()
        .any(|signed| made_at(signed).is_ok_and(|at| at > latest))
}

fn head_of(c: &Community) -> pb::Head {
    pb::Head {
        root_hash: c.root_hash.to_vec(),
        sequence: c.head_sequence,
        hash: c.head_hash.to_vec(),
        invite_keyed: false,
    }
}

/// The side of a split that won against this server's own community
/// (space 0), encoded, if one did (failover.rs).
async fn founding_superseded(pool: &PgPool) -> Result<Option<Vec<u8>>, ServerError> {
    Ok(
        sqlx::query_scalar("SELECT superseded FROM founding_superseded WHERE space = 0")
            .fetch_optional(pool)
            .await?,
    )
}

impl CommunityService {
    /// Replays the community's stored log (space 0) of this server,
    /// `here`: once a move names another hub, it is read here, never
    /// written.
    pub async fn load(
        pool: PgPool,
        events: Arc<Events>,
        here: Host,
    ) -> Result<Arc<Self>, ServerError> {
        Self::load_space(pool, events, 0, None, Some(here), None).await
    }

    /// Replays a space's stored log; `creator` names who made a
    /// conversation's space and for which kind, `here` this server's
    /// domain, and `founded_at`, for a replica, the server its
    /// conversation was founded on.
    pub async fn load_space(
        pool: PgPool,
        events: Arc<Events>,
        space: u64,
        creator: Option<(PublicKey, pb::SpaceKind)>,
        here: Option<Host>,
        founded_at: Option<Hub>,
    ) -> Result<Arc<Self>, ServerError> {
        let (state, views, allowance) = replay(&pool, space, events.group_mode()).await?;
        type Stored = (Option<Vec<u8>>, Option<Vec<u8>>, bool);
        let (superseded, lost_side, landed): Stored = match space {
            // A failover's server never takes the old hub's side as
            // space 0, so it holds no lost side.
            0 => (founding_superseded(&pool).await?, None, true),
            _ => sqlx::query_as("SELECT superseded, lost_side, landed FROM spaces WHERE id = $1")
                .bind(space as i64)
                .fetch_optional(&pool)
                .await?
                .unwrap_or((None, None, true)),
        };
        let superseded = superseded
            .map(|b| pb::Superseded::decode(b.as_slice()))
            .transpose()
            .map_err(|e| ServerError::Corrupt(format!("space {space}'s superseding side: {e}")))?;
        let lost_side = lost_side
            .map(|b| pb::LostBranch::decode(b.as_slice()).map(|l| l.entries))
            .transpose()
            .map_err(|e| ServerError::Corrupt(format!("space {space}'s lost side: {e}")))?;
        let held = match (&state, &lost_side) {
            (Some(c), Some(lost)) => Held::of(space, c, lost),
            _ => None,
        };
        let statuses = crate::status::Kept::load(&pool, space as i64, state.as_ref()).await?;
        let collecting = match &state {
            Some(c) if landed => Collecting::load(&pool, space as i64, c.hub_moved_at).await?,
            _ => None,
        };
        if let Some(c) = &state {
            events.webhooks.learn(space, c);
        }
        Ok(Arc::new_cyclic(|me| Self {
            me: me.clone(),
            pool,
            space,
            creator,
            here,
            founded_at,
            state: RwLock::new(state),
            written: std::sync::atomic::AtomicU64::new(0),
            views: std::sync::RwLock::new(views),
            events,
            statuses,
            deleted: std::sync::atomic::AtomicBool::new(false),
            purged: std::sync::atomic::AtomicBool::new(false),
            landed: std::sync::atomic::AtomicBool::new(landed),
            writes: RwLock::new(()),
            order: Mutex::new(()),
            superseded: std::sync::RwLock::new(superseded),
            lost_side: std::sync::RwLock::new(lost_side),
            stored_at: Default::default(),
            allowance: std::sync::Mutex::new(allowance),
            refused_lately: Default::default(),
            collecting,
            held: std::sync::RwLock::new(held),
        }))
    }

    /// This service, unless it is about to go.
    pub(crate) fn handle(&self) -> Option<Arc<Self>> {
        self.me.upgrade()
    }

    /// Takes in what `stamp`'s transaction stored, once the database says
    /// that it did: the log's next entry, whose commit it gave no answer to.
    /// Until then, this process may let somebody in whom that entry put out.
    /// `joined` are a member the entry let in and the devices that then lost
    /// their packages.
    fn sync_once_stored(&self, stamp: Stamp, joined: Option<(PublicKey, Vec<PublicKey>)>) {
        let Some(service) = self.handle() else {
            return;
        };
        tokio::spawn(async move {
            if !stamp.settled(&service.pool).await {
                return;
            }
            while let Err(e) = service.sync().await {
                if !matches!(e, ServerError::Database(_)) {
                    tracing::error!(error = %e, space = service.space, "an entry stored just now couldn't be read back");
                    return;
                }
                tokio::time::sleep(told::ASKED_EVERY).await;
            }
            service.events.log_advanced(service.space);
            if let Some((member, devices)) = joined {
                service
                    .events
                    .devices_rejoined(service.space, member, devices);
            }
        });
    }

    pub fn space(&self) -> u64 {
        self.space
    }

    /// Whether this is a direct or group conversation, not a community or
    /// a copy of one.
    pub fn is_conversation(&self) -> bool {
        self.creator
            .is_some_and(|(_, kind)| kind != pb::SpaceKind::Community)
    }

    fn sql_space(&self) -> i64 {
        self.space as i64
    }

    /// Whether this space's log has no members left (a conversation
    /// everyone left, or one never founded).
    pub async fn is_empty(&self) -> bool {
        self.state
            .read()
            .await
            .as_ref()
            .is_none_or(|c| c.members.is_empty())
    }

    /// Holds off the sweep's delete until dropped: take it before a
    /// write's access check and keep it through the insert. Refused once
    /// the space is deleted.
    /// Refused too once the space moved to another server: a move is
    /// stored holding the gate exclusively, so no write passes this check
    /// and lands after the move.
    pub async fn write_gate(&self) -> Result<tokio::sync::RwLockReadGuard<'_, ()>, ApiError> {
        let gate = self.writes.read().await;
        if self.deleted.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(gone());
        }
        if let Some(refusal) = self.moved_refusal().await {
            return Err(refusal);
        }
        Ok(gate)
    }

    /// Where this conversation moved, once its log names a hub other than
    /// this server and this space; for a replica, its hub.
    pub async fn moved_to(&self) -> Option<Hub> {
        self.state
            .read()
            .await
            .as_ref()
            .and_then(|c| self.moved_in(c))
    }

    /// The refusal of a write here, once this space moved away, or while it
    /// is still moving here.
    pub async fn moved_refusal(&self) -> Option<ApiError> {
        let guard = self.state.read().await;
        self.not_written_here(guard.as_ref()?)
    }

    fn not_written_here(&self, c: &Community) -> Option<ApiError> {
        if let Some(hub) = self.moved_in(c) {
            return Some(moved_from(c, &hub));
        }
        let landed = self.landed.load(std::sync::atomic::Ordering::Relaxed);
        (!landed).then(ApiError::landing)
    }

    fn moved_in(&self, c: &Community) -> Option<Hub> {
        self.superseded_by().or_else(|| self.moved_by_log(c))
    }

    fn moved_by_log(&self, c: &Community) -> Option<Hub> {
        let hub = c.hub.as_ref().or(self.founded_at.as_ref())?;
        let here = self.here.as_ref()?;
        (hub.domain != *here || hub.space != self.space).then(|| hub.clone())
    }

    /// The hub of the side of a split that won against this copy, if one
    /// did.
    pub fn superseded_by(&self) -> Option<Hub> {
        let s = self.superseded.read().expect("superseded lock");
        let s = s.as_ref()?;
        Some(Hub {
            domain: Host::parse(&s.domain).ok()?,
            space: s.space,
        })
    }

    /// The side of a split this copy gave way to, a failover to `peer`'s space
    /// `copy`, and the entry it begins with.
    pub fn gave_way_to(&self, peer: &Host, copy: u64) -> Option<(u64, Vec<Signed>)> {
        let side = self.superseded()?;
        let named = side.space == copy && Host::parse(&side.domain).ok().as_ref() == Some(peer);
        if !named || side.refused.is_some() {
            return None;
        }
        let (first, _) = community::open_entry(side.entries.first()?).ok()?;
        Some((first.sequence, side.entries))
    }

    /// The side of a split that won against this copy, for members.
    pub fn superseded(&self) -> Option<pb::Superseded> {
        self.superseded.read().expect("superseded lock").clone()
    }

    /// Gives way to `side`, stored as superseding this copy (failover.rs):
    /// once every write past its check has landed, no other write lands,
    /// and members connected here are told.
    pub async fn supersede(&self, side: pb::Superseded) {
        let _writes = self.writes.write().await;
        *self.superseded.write().expect("superseded lock") = Some(side.clone());
        self.announce_split(pb::event::Event::Superseded(side))
            .await;
    }

    /// At the hub a failover moved this conversation to: keeps `entries`,
    /// the old hub's side of the split as it answered when it gave way,
    /// once they follow on from the split here, holds members to what
    /// they narrow until carried, and offers them to members connected
    /// here to carry. False, keeping nothing, where they don't follow on
    /// or narrow nothing left to carry.
    pub async fn keep_lost_side(&self, entries: Vec<Signed>) -> Result<bool, ServerError> {
        let guard = self.write_state().await;
        let Some(c) = guard.as_ref() else {
            return Ok(false);
        };
        let Some(held) = Held::of(self.space, c, &entries) else {
            return Ok(false);
        };
        let side = pb::LostBranch { entries };
        sqlx::query("UPDATE spaces SET lost_side = $2 WHERE id = $1")
            .bind(self.sql_space())
            .bind(side.encode_to_vec())
            .execute(&self.pool)
            .await?;
        *self.lost_side.write().expect("lost side lock") = Some(side.entries.clone());
        *self.held.write().expect("held lock") = Some(held);
        drop(guard);
        self.announce_split(pb::event::Event::LostBranch(side))
            .await;
        Ok(true)
    }

    /// Sends `event`, a failover's split, to every member now but those
    /// the kept lost side holds out: as `Ready` does, only members are
    /// told of what the split's sides hold.
    async fn announce_split(&self, event: pb::event::Event) {
        self.tell_members(event, |out| self.events.send(out)).await;
    }

    /// Hands `send` the `event`, to every member now but those the kept lost
    /// side holds out, before the next change of who they are.
    pub(crate) async fn tell_members(
        &self,
        event: pb::event::Event,
        send: impl FnOnce(std::sync::Arc<Outgoing>),
    ) {
        let guard = self.state.read().await;
        let members = {
            let held = self.held.read().expect("held lock");
            guard
                .iter()
                .flat_map(|c| c.members.keys())
                .filter(|k| held.as_ref().is_none_or(|h| h.access.is_member(k)))
                .copied()
                .collect()
        };
        send(Outgoing::to_these(self.space, members, event));
    }

    /// Takes the lost side another process kept, if this one doesn't hold
    /// it yet.
    pub async fn adopt_lost_side(&self, entries: Option<Vec<Signed>>) {
        let Some(entries) = entries else { return };
        if self.lost_side.read().expect("lost side lock").as_ref() == Some(&entries) {
            return;
        }
        let guard = self.state.read().await;
        *self.lost_side.write().expect("lost side lock") = Some(entries);
        if let Some(c) = guard.as_ref() {
            self.rehold(c);
        }
    }

    /// Works out again, for `state`, what the kept lost side still holds
    /// members to.
    fn rehold(&self, state: &Community) {
        let lost = self.lost_side.read().expect("lost side lock");
        let held = lost.as_ref().and_then(|l| Held::of(self.space, state, l));
        *self.held.write().expect("held lock") = held;
        // Who is held out changed perhaps, with the state only read.
        self.written
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// The kept lost side, offered to members while some of it is yet to
    /// be carried.
    pub fn lost_side_to_carry(&self) -> Option<pb::LostBranch> {
        self.held.read().expect("held lock").as_ref()?;
        let entries = self.lost_side.read().expect("lost side lock").clone()?;
        Some(pb::LostBranch { entries })
    }

    /// Whether this server holds `identity` out of this conversation: a
    /// member the kept lost side removed or banned, not yet carried.
    fn held_out(&self, identity: &PublicKey) -> bool {
        self.held
            .read()
            .expect("held lock")
            .as_ref()
            .is_some_and(|h| !h.access.is_member(identity))
    }

    /// Whether this server holds `device` out: one of such a member's.
    fn held_device(&self, device: &PublicKey) -> bool {
        self.held
            .read()
            .expect("held lock")
            .as_ref()
            .is_some_and(|h| h.devices.contains(device))
    }

    /// The sequence of the entry that moved this conversation away, if it
    /// moved.
    pub async fn moved_at(&self) -> Option<u64> {
        let guard = self.state.read().await;
        let c = guard.as_ref()?;
        self.moved_by_log(c)?;
        c.hub_moved_at
    }

    /// Whether `member` is timed out at `now`.
    pub async fn timed_out(&self, member: &PublicKey, now: u64) -> bool {
        self.inspect(|c| c.members.get(member).is_some_and(|m| m.timeout_until > now))
            .await
            .unwrap_or(false)
    }

    /// Whether `member` is a bot here.
    pub async fn is_bot(&self, member: &PublicKey) -> bool {
        self.state
            .read()
            .await
            .as_ref()
            .is_some_and(|c| c.is_bot(member))
    }

    /// What `f` reads from the state the log replays to, if founded,
    /// without copying it.
    pub async fn inspect<R>(&self, f: impl FnOnce(&Community) -> R) -> Option<R> {
        self.state.read().await.as_ref().map(f)
    }

    /// A copy of the state the log replays to, if founded.
    pub async fn state(&self) -> Option<Community> {
        self.state.read().await.clone()
    }

    /// The sequence of the latest entry that moved this conversation, to
    /// or from here, if it ever moved.
    pub async fn last_moved_at(&self) -> Option<u64> {
        self.state.read().await.as_ref()?.hub_moved_at
    }

    pub async fn is_founded(&self) -> bool {
        self.state.read().await.is_some()
    }

    /// Deletes this conversation's space and everything stored for it, if
    /// everyone has left it, or it was never founded and `stale` (made
    /// over a day ago). Judged and done under the state's write lock and
    /// the write gate ([`CommunityService::write_gate`]), so neither an
    /// entry nor any other write lands between. True if deleted.
    pub async fn delete_if_unused(&self, stale: bool) -> Result<bool, ServerError> {
        let _writes = self.writes.write().await;
        let mut guard = self.write_state().await;
        if self.space != 0 && self.events.is_shared() {
            // Another process may have stored entries (a join) since.
            self.sync_locked(&mut guard).await?;
        }
        let unused = match guard.as_ref() {
            None => stale,
            Some(c) => c.members.is_empty(),
        };
        if self.space == 0 || !unused {
            return Ok(false);
        }
        let space = self.sql_space();
        let mut tx = self.pool.begin().await?;
        // Every entry insert holds this row shared (store_entry, found), so
        // none lands between the check below and the deletes, on any
        // process.
        let exists: Option<i64> =
            sqlx::query_scalar("SELECT id FROM spaces WHERE id = $1 FOR UPDATE")
                .bind(space)
                .fetch_optional(&mut *tx)
                .await?;
        if exists.is_some() {
            let stored: Option<i64> =
                sqlx::query_scalar("SELECT max(sequence) FROM governance_log WHERE space = $1")
                    .bind(space)
                    .fetch_one(&mut *tx)
                    .await?;
            if stored.map(|s| s as u64) != guard.as_ref().map(|c| c.head_sequence) {
                // An entry landed since the sync: judged again next sweep.
                return Ok(false);
            }
        }
        for delete in [
            "DELETE FROM messages WHERE space = $1",
            "DELETE FROM deleted_sends WHERE space = $1",
            "DELETE FROM groups WHERE space = $1",
            "DELETE FROM group_segments WHERE space = $1",
            "DELETE FROM commit_leases WHERE space = $1",
            "DELETE FROM commit_pace WHERE space = $1",
            "DELETE FROM commit_senders WHERE space = $1",
            "DELETE FROM key_packages WHERE space = $1",
            "DELETE FROM attestations WHERE space = $1",
            "DELETE FROM member_presence WHERE space = $1",
            "DELETE FROM member_statuses WHERE space = $1",
            "DELETE FROM call_rooms WHERE space = $1",
            "DELETE FROM call_servers WHERE space = $1",
            "DELETE FROM ban_prefixes WHERE space = $1",
            "DELETE FROM governance_log WHERE space = $1",
            "DELETE FROM spaces WHERE id = $1",
        ] {
            sqlx::query(delete).bind(space).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        self.purged
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.deleted
            .store(true, std::sync::atomic::Ordering::Relaxed);
        // Other processes drop it at once rather than at their next beat.
        self.events.log_advanced(self.space);
        Ok(true)
    }

    /// Takes in a state after one more entry and announces, to each
    /// group's new readers, that it must be committed at this head before
    /// messages in its channels open, ranking who commits it.
    /// `gone`: who was a member before it, and isn't now.
    fn track(&self, state: &Community, effect: &Effect, gone: &[PublicKey]) {
        if !matches!(
            effect,
            Effect::ChannelsChanged(_) | Effect::MessageDeleted { .. }
        ) {
            self.events.membership_changed();
        }
        if let Effect::IdentityRotated { old, new } = effect {
            self.statuses.rotated(old, new);
        }
        for member in gone {
            self.statuses.removed(member);
        }
        self.rehold(state);
        self.events.webhooks.learn(self.space, state);
        let mut views = self.views.write().expect("views lock");
        let views = &mut *views;
        let now = now_seconds();
        let behind = views.observe(state, effect, true);
        // A group ends with its last channel, and its name may be given again.
        views
            .waiting
            .retain(|&group, _| views.groups.group(group).is_some());
        views
            .changed
            .retain(|&group, _| views.groups.group(group).is_some());
        for (group, before) in behind {
            let Some(g) = views.groups.group(group) else {
                continue;
            };
            let Some(readers) = views.groups.readers(&views.tracker, group) else {
                continue;
            };
            let taken = |before: &Readers| {
                let mut devices = before.devices.keys();
                devices.any(|d| !readers.devices.contains_key(d))
            };
            let changed = views.changed.entry(group).or_default();
            changed.insert(state.head_sequence, before.as_ref().is_some_and(taken));
            if changed.len() > CHANGES_KEPT {
                changed.pop_first();
            }
            let waiting = views.waiting.entry(group).or_default();
            waiting.retain(|device, _| readers.devices.contains_key(device));
            if let Some(before) = &before {
                for device in readers.devices.keys() {
                    if !before.devices.contains_key(device) {
                        waiting.insert(*device, state.head_sequence);
                    }
                }
            }
            let ranked = self.rank(
                state,
                group,
                &g.channels,
                readers,
                before.as_ref(),
                waiting,
                now,
            );
            // Every process derives this from the log itself, ranking the
            // devices connected to it.
            self.events.send_here(Outgoing::to_readers(
                self.space,
                readers,
                pb::event::Event::GroupBehind(pb::GroupBehind {
                    channel: g.channels.first().copied().unwrap_or(group),
                    head_sequence: state.head_sequence,
                    group,
                    ranked,
                }),
            ));
        }
    }

    /// Up to [`RANKED`] devices connected to this process that can commit
    /// a change to `group`: readers before (`before`; None: none could) and
    /// after, allowed to send in one of its channels, in committer order.
    /// Those still `waiting` to be put in the group come last: they are
    /// readers by the log alone, and one ranked first would leave everyone
    /// else waiting for it.
    #[allow(clippy::too_many_arguments)]
    fn rank(
        &self,
        state: &Community,
        group: Id,
        channels: &std::collections::BTreeSet<Id>,
        readers: &Readers,
        before: Option<&Readers>,
        waiting: &std::collections::BTreeMap<PublicKey, u64>,
        now: u64,
    ) -> Vec<Vec<u8>> {
        // A group whose channels no one read before (a new channel's) may
        // be started by any of its readers.
        let before = before.unwrap_or(readers);
        let mut candidates: Vec<((bool, [u8; 32]), PublicKey, PublicKey)> = readers
            .devices
            .iter()
            .filter(|(device, owner)| before.devices.get(device) == Some(owner))
            .filter(|(device, _)| self.events.is_connected(self.space, device))
            // Naming someone who appears offline would tell that they are here.
            .filter(|(_, owner)| {
                !self.events.withheld(owner) && self.statuses.hidden(owner) != Some(true)
            })
            .map(|(device, owner)| {
                let order =
                    moose_core::encryption::committer_order(group, state.head_sequence, device);
                ((waiting.contains_key(device), order), *device, *owner)
            })
            .collect();
        candidates.sort_unstable();
        candidates
            .into_iter()
            .filter(|(_, _, owner)| {
                channels.iter().any(|&c| {
                    state
                        .channel_permissions(owner, c, now)
                        .contains(moose_core::permissions::Permissions::SEND_MESSAGES)
                })
            })
            .take(RANKED)
            .map(|(_, device, _)| device.to_vec())
            .collect()
    }

    /// A commit made at log sequence `head` is stored for `group`: the
    /// readers of then are in it.
    pub fn committed(&self, group: Id, head: u64) {
        let mut views = self.views.write().expect("views lock");
        if let Some(waiting) = views.waiting.get_mut(&group) {
            waiting.retain(|_, since| *since > head);
        }
        if let Some(changed) = views.changed.get_mut(&group) {
            changed.retain(|at, _| *at > head);
        }
    }

    /// The entries after `head`, up to `until`, that changed who reads
    /// `group`, each with whether it took a device away. Of those from before
    /// this process began only the newest is known, and not what it did.
    pub fn changed_since(&self, group: Id, head: u64, until: u64) -> Vec<(u64, bool)> {
        let views = self.views.read().expect("views lock");
        let known = views.changed.get(&group).into_iter().flatten();
        let mut all: Vec<(u64, bool)> = known
            .map(|(&at, &took)| (at, took))
            .filter(|(at, _)| (head + 1..=until).contains(at))
            .collect();
        let newest = views.groups.group(group).map_or(0, |g| g.newest);
        if all.is_empty() && newest > head && newest <= until {
            all.push((newest, false));
        }
        all
    }

    /// Tells the readers of each channel `device` may read that it can be
    /// added now: sent when a device first publishes key packages, so a
    /// listed device that connects after members found it had none is
    /// added at once rather than at their next change.
    /// The devices ranked to add it are this process's, as for any change;
    /// the device itself, which no group holds yet, is never one.
    pub async fn announce_device(&self, device: &PublicKey) {
        let guard = self.state.read().await;
        if let Some(state) = guard.as_ref() {
            self.announce_in(state, device);
        }
    }

    /// [`Self::announce_device`] where the caller holds the state.
    fn announce_in(&self, state: &Community, device: &PublicKey) {
        let now = now_seconds();
        let views = self.views.read().expect("views lock");
        for (&group, g) in views.groups.groups() {
            let Some(readers) = views.groups.readers(&views.tracker, group) else {
                continue;
            };
            if readers.devices.contains_key(device) {
                let mut others = readers.clone();
                others.devices.remove(device);
                let none = Default::default();
                let waiting = views.waiting.get(&group).unwrap_or(&none);
                let ranked = self.rank(state, group, &g.channels, &others, None, waiting, now);
                self.events.send(Outgoing::to_readers(
                    self.space,
                    readers,
                    pb::event::Event::GroupBehind(pb::GroupBehind {
                        channel: g.channels.first().copied().unwrap_or(group),
                        head_sequence: g.newest,
                        group,
                        ranked,
                    }),
                ));
            }
        }
    }

    /// Tells the devices that may commit to `group`, and nobody else, that
    /// `device`, which reads there, asks to be added anew.
    pub async fn announce_to_add_anew(&self, group: Id, device: &PublicKey) {
        let guard = self.state.read().await;
        let Some(state) = guard.as_ref() else { return };
        let now = now_seconds();
        let views = self.views.read().expect("views lock");
        let readers = views.groups.readers(&views.tracker, group);
        let Some((g, readers)) = views.groups.group(group).zip(readers) else {
            return;
        };
        let mut others = readers.clone();
        others.devices.remove(device);
        others.devices.retain(|_, owner| {
            g.channels.iter().any(|&c| {
                state
                    .channel_permissions(owner, c, now)
                    .contains(moose_core::permissions::Permissions::SEND_MESSAGES)
            })
        });
        let none = Default::default();
        let waiting = views.waiting.get(&group).unwrap_or(&none);
        let ranked = self.rank(state, group, &g.channels, &others, None, waiting, now);
        self.events.send(Outgoing::to_readers(
            self.space,
            &others,
            pb::event::Event::ToAddAnew(pb::ToAddAnew {
                group,
                device: device.to_vec(),
                head_sequence: g.newest,
                ranked,
            }),
        ));
    }

    /// Sends `event` to every member now, wherever they are connected.
    pub async fn announce(&self, event: pb::event::Event) {
        self.tell_members(event, |out| self.events.send(out)).await;
    }

    /// Sends `event` to every member connected to this process: for events
    /// each process makes itself, such as presence that Valkey announced.
    pub async fn announce_here(&self, event: pb::event::Event) {
        self.tell_members(event, |out| self.events.send_here(out))
            .await;
    }

    /// Takes in the entries other processes stored since this one's head,
    /// announcing each to the connections here as if submitted here.
    /// A conversation another process deleted is marked deleted here.
    pub async fn sync(&self) -> Result<(), ServerError> {
        if self.space == 0 {
            // A failover's split another process settled; a numbered
            // space's is read with the others (`Spaces::sync_all`).
            let side = founding_superseded(&self.pool)
                .await?
                .and_then(|b| pb::Superseded::decode(b.as_slice()).ok());
            self.adopt_superseded(side);
        }
        let (stored, landed): (Option<i64>, Option<bool>) = sqlx::query_as(
            "SELECT (SELECT max(sequence) FROM governance_log WHERE space = $1),
                    $1 = 0 OR (SELECT landed FROM spaces WHERE id = $1)",
        )
        .bind(self.sql_space())
        .fetch_one(&self.pool)
        .await?;
        self.sync_to(stored.map(|s| s as u64), landed).await
    }

    /// As [`Self::sync`], given the stored head and whether the space
    /// landed (`None` if it no longer exists), as read for many spaces at
    /// once.
    pub async fn sync_to(
        &self,
        stored: Option<u64>,
        landed: Option<bool>,
    ) -> Result<(), ServerError> {
        let Some(landed) = landed else {
            let _guard = self.write_state().await;
            self.deleted
                .store(true, std::sync::atomic::Ordering::Relaxed);
            return Ok(());
        };
        if landed {
            self.landed
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let head = self.state.read().await.as_ref().map(|c| c.head_sequence);
        if stored == head {
            return Ok(());
        }
        let mut guard = self.write_state().await;
        self.sync_locked(&mut guard).await
    }

    /// Once another process deleted this space, deletes what writes here
    /// that passed their checks just before stored for it. Waits for
    /// those writes, so never call it holding the write gate.
    pub async fn purge_if_deleted_elsewhere(&self) -> Result<(), ServerError> {
        use std::sync::atomic::Ordering::Relaxed;
        if !self.is_deleted() || self.purged.load(Relaxed) {
            return Ok(());
        }
        let _writes = self.writes.write().await;
        let mut tx = self.pool.begin().await?;
        for delete in [
            "DELETE FROM messages WHERE space = $1",
            "DELETE FROM deleted_sends WHERE space = $1",
            "DELETE FROM groups WHERE space = $1",
            "DELETE FROM group_segments WHERE space = $1",
            "DELETE FROM commit_leases WHERE space = $1",
            "DELETE FROM commit_pace WHERE space = $1",
            "DELETE FROM commit_senders WHERE space = $1",
            "DELETE FROM key_packages WHERE space = $1",
            "DELETE FROM attestations WHERE space = $1",
            "DELETE FROM member_presence WHERE space = $1",
            "DELETE FROM member_statuses WHERE space = $1",
            "DELETE FROM call_rooms WHERE space = $1",
            "DELETE FROM call_servers WHERE space = $1",
        ] {
            sqlx::query(delete)
                .bind(self.sql_space())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        self.purged.store(true, Relaxed);
        Ok(())
    }

    /// Deletes what this conversation stored here besides its log, a week
    /// after it moved to another server: its members have had that long to
    /// follow it, and the log still tells any late one where it went. A
    /// replica keeps its copy whatever its hub.
    pub async fn purge_if_moved_long_ago(&self) -> Result<(), ServerError> {
        let sequence = self.moved_at().await;
        if sequence.is_none() && self.superseded_by().is_none() {
            return Ok(());
        }
        // A copy a failover's split superseded goes the same way, a week
        // after this server learned of it.
        let long_ago: bool = sqlx::query_scalar(
            "SELECT (EXISTS (SELECT 1 FROM governance_log WHERE space = $1 AND sequence = $2
                       AND appended_at < now() - make_interval(days => $3))
                     OR EXISTS (SELECT 1 FROM spaces WHERE id = $1
                       AND superseded_at < now() - make_interval(days => $3)))
               AND NOT EXISTS (SELECT 1 FROM spaces WHERE id = $1 AND replica)",
        )
        .bind(self.sql_space())
        .bind(sequence.map(|s| s as i64))
        .bind(MOVED_KEPT_DAYS)
        .fetch_one(&self.pool)
        .await?;
        if !long_ago {
            return Ok(());
        }
        let _writes = self.writes.write().await;
        let mut tx = self.pool.begin().await?;
        for delete in [
            "DELETE FROM messages WHERE space = $1",
            "DELETE FROM deleted_sends WHERE space = $1",
            "DELETE FROM groups WHERE space = $1",
            "DELETE FROM group_segments WHERE space = $1",
            "DELETE FROM commit_leases WHERE space = $1",
            "DELETE FROM commit_pace WHERE space = $1",
            "DELETE FROM commit_senders WHERE space = $1",
            "DELETE FROM key_packages WHERE space = $1",
            "DELETE FROM member_presence WHERE space = $1",
            "DELETE FROM member_statuses WHERE space = $1",
            "DELETE FROM call_rooms WHERE space = $1",
            "DELETE FROM call_servers WHERE space = $1",
        ] {
            sqlx::query(delete)
                .bind(self.sql_space())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Whether what writes here stored for this deleted space is gone.
    pub fn is_purged(&self) -> bool {
        self.purged.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Marks this space deleted once what was stored for it is gone (a
    /// replica dropped), so a request still holding it finds it gone.
    pub async fn forget(&self) {
        let _guard = self.write_state().await;
        self.purged
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.deleted
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether the sweep, here or on another process, deleted this space.
    pub fn is_deleted(&self) -> bool {
        self.deleted.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// As [`Self::sync`], when there are other processes.
    pub async fn hear_others(&self) -> Result<(), ServerError> {
        if self.events.is_shared() {
            self.sync().await?;
        }
        Ok(())
    }

    /// Catches up with entries other processes stored, when there are
    /// others: before a write whose check rests on who may read. Refused
    /// once another process deleted the space.
    pub async fn catch_up(&self) -> Result<(), Failure> {
        self.hear_others().await?;
        if self.events.is_shared() && self.is_deleted() {
            return Err(gone().into());
        }
        if let Some(refusal) = self.moved_refusal().await {
            return Err(refusal.into());
        }
        Ok(())
    }

    /// As [`Self::sync`], under the state's write lock.
    async fn sync_locked(&self, guard: &mut Option<Community>) -> Result<(), ServerError> {
        let mut removed = Vec::new();
        let taken = self.take_stored(guard, &mut removed).await;
        removed.retain(|m| guard.as_ref().is_none_or(|c| !c.is_member(m)));
        if !removed.is_empty() {
            // What this process stored of them since the other deleted it.
            let removed: Vec<Vec<u8>> = removed.iter().map(PublicKey::to_vec).collect();
            let deleted =
                sqlx::query("DELETE FROM member_statuses WHERE space = $1 AND member = ANY($2)")
                    .bind(self.sql_space())
                    .bind(&removed)
                    .execute(&self.pool)
                    .await;
            // Why the entries weren't all taken in says more.
            return taken.and(deleted.map(drop).map_err(ServerError::from));
        }
        taken
    }

    /// Takes in what is stored after the head, as [`Self::sync_locked`] does,
    /// adding those it removed to `removed`, also when it fails half way.
    async fn take_stored(
        &self,
        guard: &mut Option<Community>,
        removed: &mut Vec<PublicKey>,
    ) -> Result<(), ServerError> {
        // Page by page, so that several long logs at once take little.
        loop {
            let after = guard.as_ref().map_or(-1, |c| c.head_sequence as i64);
            let rows: Vec<(i64, Vec<u8>, i64)> = sqlx::query_as(
                "SELECT sequence, entry, extract(epoch FROM appended_at)::bigint
                 FROM governance_log WHERE space = $2 AND sequence > $1
                 ORDER BY sequence LIMIT $3",
            )
            .bind(after)
            .bind(self.sql_space())
            .bind(crate::moves::REPLAY_PAGE)
            .fetch_all(&self.pool)
            .await?;
            let last = (rows.len() as i64) < crate::moves::REPLAY_PAGE;
            for (sequence, row, stored_at) in rows {
                let corrupt = |e: EntryError| {
                    ServerError::Corrupt(format!(
                        "stored entry {sequence} of space {} does not replay: {e}",
                        self.space
                    ))
                };
                let signed = Signed::decode(row.as_slice())
                    .map_err(|e| ServerError::Corrupt(e.to_string()))?;
                let event = match guard {
                    None => {
                        let (community, _) = Community::found(&signed).map_err(corrupt)?;
                        self.track(&community, &Effect::AccessChanged, &[]);
                        let event = Outgoing::to_members(
                            self.space,
                            [&community],
                            pb::event::Event::EntryAppended(signed),
                        );
                        *guard = Some(community);
                        event
                    }
                    Some(c) => {
                        let mut next = c.clone();
                        let applied = next.apply(&signed).map_err(corrupt)?;
                        let stored_at = u64::try_from(stored_at).unwrap_or(0);
                        let mut allowance = self.allowance.lock().expect("allowance lock");
                        allowance.count_stored(c, &signed, stored_at, now_seconds());
                        allowance.follow(&applied.effect, stored_at);
                        drop(allowance);
                        let event = Outgoing::to_members(
                            self.space,
                            [&*c, &next],
                            pb::event::Event::EntryAppended(signed),
                        );
                        let gone = gone_from(c, &next);
                        *c = next;
                        self.track(c, &applied.effect, &gone);
                        removed.extend(gone);
                        if let Effect::IdentityRotated { old, .. } = &applied.effect {
                            removed.push(*old);
                        }
                        event
                    }
                };
                self.events.send_here(event);
            }
            if last {
                break;
            }
        }
        Ok(())
    }

    /// The devices that may read a channel now, if it exists.
    pub fn readers(&self, channel: Id) -> Option<Readers> {
        let mut readers = self
            .views
            .read()
            .expect("views lock")
            .tracker
            .readers
            .get(&channel)
            .cloned()?;
        if let Some(h) = self.held.read().expect("held lock").as_ref() {
            readers.devices.retain(|d, _| !h.devices.contains(d));
        }
        Some(readers)
    }

    /// Whether `device` may read `channel` now.
    pub fn is_reader(&self, channel: Id, device: &PublicKey) -> bool {
        !self.held_device(device)
            && self
                .views
                .read()
                .expect("views lock")
                .tracker
                .readers
                .get(&channel)
                .is_some_and(|r| r.devices.contains_key(device))
    }

    /// The sequence of the newest entry that changed who may read a
    /// channel: its group must be committed at least there.
    pub fn newest_change(&self, channel: Id) -> Option<u64> {
        self.views
            .read()
            .expect("views lock")
            .tracker
            .newest(channel)
    }

    /// Whether text channels with the same readers share a group.
    pub fn shares_groups(&self) -> bool {
        self.events.group_mode() == GroupMode::Shared
    }

    /// The group `channel` is in now, if it is a text channel.
    pub fn group_of(&self, channel: Id) -> Option<Id> {
        self.views
            .read()
            .expect("views lock")
            .groups
            .group_of(channel)
    }

    /// A group standing now: its channels, the newest entry its commits
    /// must carry, and its readers.
    pub fn group(&self, group: Id) -> Option<GroupView> {
        let views = self.views.read().expect("views lock");
        let g = views.groups.group(group)?;
        Some(GroupView {
            channels: g.channels.clone(),
            newest: g.newest,
            readers: views.groups.readers(&views.tracker, group)?.clone(),
        })
    }

    /// When `channel` was placed in the group it is in now.
    pub fn placed_at(&self, channel: Id) -> Option<u64> {
        self.views
            .read()
            .expect("views lock")
            .groups
            .placed_at(channel)
    }

    /// The channels of `group` placed in it at the entry at `head` or before.
    pub fn channels_placed_by(&self, group: Id, head: u64) -> Vec<Id> {
        let views = self.views.read().expect("views lock");
        let channels = views.groups.group(group).map(|g| &g.channels);
        let placed = |c: &&Id| views.groups.placed_at(**c).is_some_and(|at| at <= head);
        channels
            .into_iter()
            .flatten()
            .filter(placed)
            .copied()
            .collect()
    }

    /// Every group standing after the entry at `at` with its channels;
    /// `None` past the head.
    pub async fn groups_at(&self, at: u64) -> Option<Vec<(Id, Vec<Id>)>> {
        let guard = self.state.read().await;
        if guard.as_ref().is_none_or(|c| c.head_sequence < at) {
            return None;
        }
        let views = self.views.read().expect("views lock");
        Some(
            views
                .groups
                .names_at(at)
                .into_iter()
                .map(|(name, channels)| (name, channels.into_iter().collect()))
                .collect(),
        )
    }

    /// Every group standing now with its channels, and the head they stand
    /// at.
    pub async fn groups(&self) -> (Vec<(Id, Vec<Id>)>, u64) {
        let guard = self.state.read().await;
        let head = guard.as_ref().map_or(0, |c| c.head_sequence);
        let views = self.views.read().expect("views lock");
        let groups = views
            .groups
            .groups()
            .iter()
            .map(|(&name, g)| (name, g.channels.iter().copied().collect()))
            .collect();
        (groups, head)
    }

    /// A member's permissions in a channel at `now`.
    pub async fn channel_permissions(
        &self,
        member: &PublicKey,
        channel: Id,
        now: u64,
    ) -> moose_core::permissions::Permissions {
        let (permissions, waits_from) = {
            let guard = self.state.read().await;
            let held = self.held.read().expect("held lock");
            match held.as_ref().map(|h| &h.access).or(guard.as_ref()) {
                Some(c) => (
                    c.channel_permissions(member, channel, now),
                    c.wait_counts_from(member),
                ),
                None => return moose_core::permissions::Permissions::NONE,
            }
        };
        // A joiner sets their join entry's time, so a relayed join dated
        // early would skip the wait: it also counts from when this server
        // stored the entry. One that can't be read holds the member back.
        if let Some(sequence) = waits_from {
            let stored = self.stored_at(sequence).await.unwrap_or(u64::MAX);
            if stored.saturating_add(community::VERIFICATION_WAIT_SECONDS) > now {
                return permissions.minus(moose_core::permissions::Permissions::UNVERIFIED_REVOKES);
            }
        }
        permissions
    }

    /// When the entry that last moved [`Self::rights`] was stored, but no
    /// earlier than `least`, in Unix seconds and parts of them.
    pub(crate) async fn rights_moved_at(&self, least: u64) -> Result<f64, ServerError> {
        let at: f64 = sqlx::query_scalar(
            "SELECT greatest($3::float8, (SELECT extract(epoch FROM appended_at)::float8
                 FROM governance_log WHERE space = $1 AND sequence = $2))",
        )
        .bind(self.sql_space())
        .bind(i64::try_from(self.rights().await).unwrap_or(i64::MAX))
        .bind(least as f64)
        .fetch_one(&self.pool)
        .await?;
        Ok(at)
    }

    /// When this server stored the log entry at `sequence`, in seconds
    /// since the epoch, or `None` where it can't be read.
    async fn stored_at(&self, sequence: u64) -> Option<u64> {
        if let Some(&at) = self
            .stored_at
            .lock()
            .expect("stored_at lock")
            .get(&sequence)
        {
            return Some(at);
        }
        let at: Option<i64> = sqlx::query_scalar(
            "SELECT extract(epoch FROM appended_at)::bigint FROM governance_log
             WHERE space = $1 AND sequence = $2",
        )
        .bind(self.sql_space())
        .bind(i64::try_from(sequence).unwrap_or(i64::MAX))
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| tracing::warn!(error = %e, "reading when a join was stored failed"))
        .ok()
        .flatten();
        let at = u64::try_from(at?).ok()?;
        self.stored_at
            .lock()
            .expect("stored_at lock")
            .insert(sequence, at);
        Some(at)
    }

    /// The sequence of the log's newest entry that may narrow what members
    /// may send or read, which send tokens name ([`moose_core::tokens`]);
    /// 0 before the community is founded.
    pub async fn rights(&self) -> u64 {
        self.state.read().await.as_ref().map_or(0, |c| c.rights)
    }

    /// Whether, since `since` (Unix seconds), somebody lost the right to send
    /// here without [`Self::rights`] saying so: an account here was suspended
    /// or deleted, or a member removed a device whose removal doesn't show in
    /// the number of those their document names as removed.
    pub(crate) async fn lost_unsaid_since(&self, since: u64) -> Result<bool, ServerError> {
        let ended: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM home_accounts WHERE suspended_at >= to_timestamp($1))
                 OR EXISTS (SELECT 1 FROM closed_identities WHERE closed_at >= to_timestamp($1))",
        )
        .bind(i64::try_from(since).unwrap_or(i64::MAX))
        .fetch_one(&self.pool)
        .await?;
        Ok(ended || self.removed_unsaid_since(since).await?)
    }

    /// The part of [`Self::lost_unsaid_since`] about members' devices. One
    /// removed before [`Self::rights`] last moved had its tokens ended then.
    pub(crate) async fn removed_unsaid_since(&self, since: u64) -> Result<bool, ServerError> {
        let removed = {
            let state = self.state.read().await;
            let newest = state.as_ref().map(|c| (c.removed_unsaid, c.rights));
            newest.filter(|(removed, rights)| removed > rights)
        };
        let Some((removed, _)) = removed else {
            return Ok(false);
        };
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM governance_log
                 WHERE space = $1 AND sequence = $2 AND appended_at >= to_timestamp($3))",
        )
        .bind(self.sql_space())
        .bind(i64::try_from(removed).unwrap_or(i64::MAX))
        .bind(i64::try_from(since).unwrap_or(i64::MAX))
        .fetch_one(&self.pool)
        .await?)
    }

    /// How many entries since `since` (Unix seconds) did nothing but end
    /// tokens ([`crate::renewal`]).
    pub(crate) async fn renewals_since(&self, since: u64) -> Result<usize, ServerError> {
        // None is longer: a head, two keys, two times and a signature. Read
        // back from the newest to the first from before: no index goes by
        // time.
        let entries: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT entry FROM governance_log
             WHERE space = $1 AND length(entry) < 400 AND appended_at >= to_timestamp($2)
               AND sequence > coalesce((SELECT sequence FROM governance_log
                 WHERE space = $1 AND appended_at < to_timestamp($2)
                 ORDER BY sequence DESC LIMIT 1), -1)",
        )
        .bind(self.sql_space())
        .bind(i64::try_from(since).unwrap_or(i64::MAX))
        .fetch_all(&self.pool)
        .await?;
        let renews = |entry: &Vec<u8>| {
            let signed = Signed::decode(entry.as_slice()).ok()?;
            let entry = pb::CommunityEntry::decode(signed.body.as_slice()).ok()?;
            let change = entry.change?;
            Some(matches!(change, Change::SetCommunity(c) if c == pb::SetCommunity::default()))
        };
        Ok(entries.iter().filter(|e| renews(e) == Some(true)).count())
    }

    /// Whether `channel` has slow mode on, for anyone: a sealed text there
    /// is refused, since its sender's wait can't be judged.
    pub async fn slowmode_on(&self, channel: Id) -> bool {
        let guard = self.state.read().await;
        let held = self.held.read().expect("held lock");
        held.as_ref()
            .map(|h| &h.access)
            .or(guard.as_ref())
            .and_then(|c| c.channels.get(&channel))
            .is_some_and(|c| c.slowmode_seconds > 0)
    }

    /// The channels in slow mode now, as stored.
    pub async fn slow_channels(&self) -> Vec<i64> {
        let guard = self.state.read().await;
        let held = self.held.read().expect("held lock");
        let state = held.as_ref().map(|h| &h.access).or(guard.as_ref());
        let channels = state.map(|c| &c.channels).into_iter().flatten();
        channels
            .filter(|(_, c)| c.slowmode_seconds > 0)
            .map(|(id, _)| *id as i64)
            .collect()
    }

    /// Whether waking all that `wake` names takes the right to mention
    /// everyone (moose-client `mentions::needs_all`).
    pub async fn needs_mention_all(&self, wake: &pb::Wake) -> bool {
        let guard = self.state.read().await;
        guard.as_ref().is_some_and(|c| {
            let open = |r: &Id| c.roles.get(r).is_none_or(|role| role.mentionable);
            wake.everyone || !wake.roles.iter().take(100).all(open)
        })
    }

    /// Whether `member` may attach files in some channel now.
    pub async fn may_attach_somewhere(&self, member: &PublicKey, now: u64) -> bool {
        use moose_core::permissions::Permissions;
        let guard = self.state.read().await;
        let held = self.held.read().expect("held lock");
        let Some(c) = held.as_ref().map(|h| &h.access).or(guard.as_ref()) else {
            return false;
        };
        c.channels.keys().any(|&ch| {
            c.channel_permissions(member, ch, now)
                .contains(Permissions::SEND_MESSAGES | Permissions::ATTACH_FILES)
        })
    }

    /// Seconds `member` must still wait to send text in `channel` under
    /// its slow mode, their last text there stored at `last_sent`.
    pub async fn slowmode_wait(
        &self,
        member: &PublicKey,
        channel: Id,
        last_sent: u64,
        now: u64,
    ) -> u64 {
        let guard = self.state.read().await;
        let held = self.held.read().expect("held lock");
        held.as_ref()
            .map(|h| &h.access)
            .or(guard.as_ref())
            .map_or(0, |c| c.slowmode_wait(member, channel, last_sent, now))
    }

    /// The members holding Manage Messages in `channel` now, each with
    /// their unrevoked devices: who a report about it reaches.
    pub async fn moderators(
        &self,
        channel: Id,
        now: u64,
    ) -> std::collections::BTreeMap<PublicKey, Vec<PublicKey>> {
        let guard = self.state.read().await;
        let held = self.held.read().expect("held lock");
        let Some(c) = held.as_ref().map(|h| &h.access).or(guard.as_ref()) else {
            return Default::default();
        };
        if !c.channels.contains_key(&channel) {
            return Default::default();
        }
        c.members
            .iter()
            .filter(|(id, _)| {
                c.channel_permissions(id, channel, now)
                    .contains(moose_core::permissions::Permissions::MANAGE_MESSAGES)
            })
            .map(|(id, m)| {
                let d = m.identity.document();
                let devices = d
                    .devices
                    .iter()
                    .map(|x| x.device_key)
                    .filter(|k| {
                        !d.revoked.contains(k)
                            && !held.as_ref().is_some_and(|h| h.devices.contains(k))
                    })
                    .collect();
                (*id, devices)
            })
            .collect()
    }

    /// The channels where `member` holds Manage Messages now.
    pub async fn moderated_channels(&self, member: &PublicKey, now: u64) -> Vec<Id> {
        let guard = self.state.read().await;
        let held = self.held.read().expect("held lock");
        let Some(c) = held.as_ref().map(|h| &h.access).or(guard.as_ref()) else {
            return Vec::new();
        };
        c.channels
            .keys()
            .copied()
            .filter(|&ch| {
                c.channel_permissions(member, ch, now)
                    .contains(moose_core::permissions::Permissions::MANAGE_MESSAGES)
            })
            .collect()
    }

    /// Every device `member`'s identity document names, revoked ones too.
    pub async fn member_devices(&self, member: &PublicKey) -> Vec<PublicKey> {
        let guard = self.state.read().await;
        guard
            .as_ref()
            .and_then(|c| c.members.get(member))
            .map(|m| {
                let d = m.identity.document();
                d.devices
                    .iter()
                    .map(|x| x.device_key)
                    .chain(d.revoked.iter().copied())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Who a message from `sender` in `channel` mentions, by the wake
    /// hints it carries (design 0011): the identities named, members of
    /// the roles named that are mentionable or that `sender` may mention,
    /// and everyone when `sender` may mention @everyone there. A sealed
    /// message mentions those its mention token pays for. Readers are not checked here; the
    /// caller wakes readers only. `None` for a conversation, whose every
    /// message wakes.
    pub async fn mentioned(
        &self,
        sender: Mentioner<'_>,
        channel: Id,
        wake: &pb::Wake,
        now: u64,
    ) -> Option<Mentioned> {
        use moose_core::permissions::Permissions;
        let guard = self.state.read().await;
        let c = guard.as_ref()?;
        if c.is_conversation() {
            return None;
        }
        let may = match sender {
            Mentioner::Known(sender) => c
                .channel_permissions(sender, channel, now)
                .contains(Permissions::MENTION_EVERYONE),
            Mentioner::Sealed(MayMention::NoOne) => {
                return Some(Mentioned::These(Default::default()));
            }
            Mentioner::Sealed(MayMention::Named) => false,
            Mentioner::Sealed(MayMention::Everyone) => true,
        };
        if wake.everyone && may {
            return Some(Mentioned::Everyone);
        }
        let roles: std::collections::BTreeSet<Id> = wake
            .roles
            .iter()
            .take(100)
            .copied()
            .filter(|r| c.roles.get(r).is_some_and(|role| may || role.mentionable))
            .collect();
        let mut named: std::collections::BTreeSet<PublicKey> = wake
            .identities
            .iter()
            .take(100)
            .filter_map(|i| PublicKey::from_bytes(i).ok())
            .collect();
        if !roles.is_empty() {
            named.extend(
                c.members
                    .iter()
                    .filter(|(_, m)| m.roles.iter().any(|r| roles.contains(r)))
                    .map(|(k, _)| *k),
            );
        }
        Some(Mentioned::These(named))
    }

    /// Whether `channel` has a call: a voice channel, or in a
    /// conversation its text channel.
    pub async fn is_call_channel(&self, channel: Id) -> bool {
        let guard = self.state.read().await;
        guard.as_ref().is_some_and(|c| {
            c.channels.get(&channel).is_some_and(|ch| {
                ch.kind == moose_core::community::ChannelKind::Voice || c.is_conversation()
            })
        })
    }

    /// Whether `device` is an unrevoked device of member `identity` now.
    pub async fn is_member_device_of(&self, identity: &PublicKey, device: &PublicKey) -> bool {
        if self.held_device(device) {
            return false;
        }
        let guard = self.state.read().await;
        guard
            .as_ref()
            .and_then(|c| c.members.get(identity))
            .is_some_and(|m| {
                let d = m.identity.document();
                d.devices.iter().any(|x| x.device_key == *device) && !d.revoked.contains(device)
            })
    }

    /// Every member whose document lists `device`, revoked or not. Any
    /// member can list another's device in their own document, so more
    /// than one may: the one who holds it is among them, but none of them
    /// is shown to be it.
    pub async fn holders_of(&self, device: &[u8]) -> Vec<PublicKey> {
        let guard = self.state.read().await;
        let Some(c) = guard.as_ref() else {
            return Vec::new();
        };
        c.members
            .iter()
            .filter(|(_, m)| {
                let d = m.identity.document();
                let mut listed = d.devices.iter().map(|x| &x.device_key).chain(&d.revoked);
                listed.any(|k| k.as_bytes().as_slice() == device)
            })
            .map(|(id, _)| *id)
            .collect()
    }

    /// Every device member `identity` has or had, as its document lists
    /// them.
    pub async fn devices_ever(&self, identity: &PublicKey) -> Vec<Vec<u8>> {
        let guard = self.state.read().await;
        let Some(m) = guard.as_ref().and_then(|c| c.members.get(identity)) else {
            return Vec::new();
        };
        let d = m.identity.document();
        let listed = d.devices.iter().map(|x| &x.device_key).chain(&d.revoked);
        listed.map(|k| k.to_vec()).collect()
    }

    /// Whether `device` belongs to a member now.
    pub async fn is_member_device(&self, device: &PublicKey) -> bool {
        if self.held_device(device) {
            return false;
        }
        let guard = self.state.read().await;
        let Some(c) = guard.as_ref() else {
            return false;
        };
        c.members.values().any(|m| {
            let d = m.identity.document();
            d.devices.iter().any(|x| x.device_key == *device) && !d.revoked.contains(device)
        })
    }

    /// The channels that exist now, with the log head they were read at.
    pub async fn channel_ids(&self) -> (Vec<Id>, u64) {
        let guard = self.state.read().await;
        guard.as_ref().map_or((Vec::new(), 0), |c| {
            (c.channels.keys().copied().collect(), c.head_sequence)
        })
    }

    /// Runs `f` with every unrevoked device key of every member, as the log
    /// lists them, holding the state so no member joins until it finishes.
    pub async fn with_member_devices<F, Fut, T>(&self, f: F) -> T
    where
        F: FnOnce(Vec<Vec<u8>>) -> Fut,
        Fut: std::future::Future<Output = T>,
    {
        let guard = self.state.read().await;
        let devices = guard
            .as_ref()
            .map(|c| {
                c.members
                    .values()
                    .flat_map(|m| {
                        let d = m.identity.document();
                        d.devices
                            .iter()
                            .map(|x| x.device_key)
                            .filter(|k| !d.revoked.contains(k))
                            .map(|k| k.to_vec())
                            .collect::<Vec<_>>()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let out = f(devices).await;
        drop(guard);
        out
    }

    /// The retention in days (0: forever). A conversation has none, whatever
    /// its log says: apps set none there, and another server wrote its copy.
    pub async fn retention_days(&self) -> u32 {
        self.state
            .read()
            .await
            .as_ref()
            .filter(|c| !c.is_conversation())
            .map(|c| c.retention_days)
            .unwrap_or(0)
    }

    /// Makes a fresh one-time claim token, replacing any earlier one, and
    /// returns it; `None` once the community is founded, checked in the
    /// same statement that stores it. Whoever presents it may found the
    /// community.
    pub async fn new_claim_token(&self) -> Result<Option<String>, ServerError> {
        self.make_claim_token(true).await
    }

    /// As [`Self::new_claim_token`], where there is none yet: the server
    /// starting mustn't end a setup link that was already shown.
    pub async fn first_claim_token(&self) -> Result<Option<String>, ServerError> {
        self.make_claim_token(false).await
    }

    async fn make_claim_token(&self, replacing: bool) -> Result<Option<String>, ServerError> {
        const ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
        // 32 characters from a 32-letter alphabet: 160 bits, uniform.
        let token: String = crate::random_bytes::<32>()
            .iter()
            .map(|b| ALPHABET[(b % 32) as usize] as char)
            .collect();
        let stored = sqlx::query(
            "INSERT INTO server_settings (name, value)
               SELECT $1, $2 WHERE NOT EXISTS (SELECT 1 FROM governance_log WHERE space = 0)
             ON CONFLICT (name) DO UPDATE SET value = EXCLUDED.value
               WHERE $3 AND NOT EXISTS (SELECT 1 FROM governance_log WHERE space = 0)",
        )
        .bind(CLAIM_TOKEN)
        .bind(Sha256::digest(token.as_bytes()).as_slice())
        .bind(replacing)
        .execute(&self.pool)
        .await?;
        Ok((stored.rows_affected() == 1).then_some(token))
    }

    pub async fn head(&self) -> Option<pb::Head> {
        self.state.read().await.as_ref().map(head_of)
    }

    /// The head, saying whether the invite `code_hash` names (if any) has
    /// a code key, so a joiner knows to prove its code.
    pub async fn head_for_invite(&self, code_hash: &[u8]) -> Option<pb::Head> {
        let guard = self.state.read().await;
        let c = guard.as_ref()?;
        let keyed = <Hash>::try_from(code_hash)
            .ok()
            .and_then(|hash| c.invites.get(&hash))
            .is_some_and(|invite| invite.code_key.is_some());
        Some(pb::Head {
            invite_keyed: keyed,
            ..head_of(c)
        })
    }

    /// Those of `identities` who are members now.
    pub async fn members_of(&self, identities: &[PublicKey]) -> Vec<PublicKey> {
        let guard = self.state.read().await;
        let Some(c) = guard.as_ref() else {
            return Vec::new();
        };
        identities
            .iter()
            .filter(|k| c.is_member(k))
            .copied()
            .collect()
    }

    /// Which of `identities` [`Self::is_member`] says yes of.
    pub(crate) async fn members_among(&self, identities: &HashSet<PublicKey>) -> Vec<PublicKey> {
        let guard = self.state.read().await;
        let Some(c) = guard.as_ref() else {
            return Vec::new();
        };
        let among: Vec<PublicKey> = if c.members.len() < identities.len() {
            let members = c.members.keys();
            members
                .filter(|k| identities.contains(k))
                .copied()
                .collect()
        } else {
            let asked = identities.iter();
            asked.filter(|k| c.is_member(k)).copied().collect()
        };
        among.into_iter().filter(|k| !self.held_out(k)).collect()
    }

    /// Whether this space is a conversation and `host` is the home of one
    /// of its members, as the log's copy of their identity documents says.
    pub async fn is_member_home(&self, host: &Host) -> bool {
        self.state
            .read()
            .await
            .as_ref()
            .is_some_and(|c| names_member_home(c, host))
    }

    /// Adds the homes of this space's members to `hosts`.
    pub async fn add_homes(&self, hosts: &mut std::collections::BTreeSet<Host>) {
        if let Some(c) = self.state.read().await.as_ref() {
            for member in c.members.values() {
                let home = member.identity.document().address.host();
                if !hosts.contains(home) {
                    hosts.insert(home.clone());
                }
            }
        }
    }

    /// The entry that stopped the log naming `host` as a member's home,
    /// where entry `after` still named it so; `None` where it didn't, or no
    /// entry since stopped naming it. Read from the spans kept as the log
    /// applies, so a host never named costs a map lookup.
    pub fn stopped_naming_home(&self, host: &Host, after: u64) -> Option<u64> {
        self.views
            .read()
            .expect("views lock")
            .homes
            .member_homes
            .stopped_after(host, after)
    }

    /// The server the log names as member `identity`'s home: its
    /// identity document's, as the log knows it.
    pub async fn home_of(&self, identity: &PublicKey) -> Option<Host> {
        self.state
            .read()
            .await
            .as_ref()?
            .members
            .get(identity)
            .map(|m| m.identity.document().address.host().clone())
    }

    /// As `stopped_naming_home`, for `host` named among the servers keeping
    /// copies.
    pub fn stopped_naming_keeper(&self, host: &Host, after: u64) -> Option<u64> {
        self.views
            .read()
            .expect("views lock")
            .homes
            .keepers
            .stopped_after(host, after)
    }

    /// Whether the log names `host` as a member's home or among the servers
    /// keeping copies, or ever did.
    pub fn ever_named(&self, host: &Host) -> bool {
        let views = self.views.read().expect("views lock");
        let homes = &views.homes;
        homes.member_homes.0.contains_key(host) || homes.keepers.0.contains_key(host)
    }

    /// The log's root, where it names `host` among the servers keeping
    /// copies of it and is hosted here (no move named another hub, and no
    /// failover's side won against it).
    pub async fn root_naming_keeper(&self, host: &Host) -> Option<Hash> {
        self.state
            .read()
            .await
            .as_ref()
            .filter(|c| {
                c.hub.is_none()
                    && self.superseded_by().is_none()
                    && c.replica_servers.contains(host)
            })
            .map(|c| c.root_hash)
    }

    /// Whether this space's log names `host` among the servers keeping
    /// copies of it.
    pub async fn names_keeper(&self, host: &Host) -> bool {
        self.state
            .read()
            .await
            .as_ref()
            .is_some_and(|c| c.replica_servers.contains(host))
    }

    /// The state, which no entry changes until this is dropped.
    pub(crate) async fn held_state(&self) -> tokio::sync::RwLockReadGuard<'_, Option<Community>> {
        self.state.read().await
    }

    /// The state, to be written; [`Self::written`] counts it.
    async fn write_state(&self) -> tokio::sync::RwLockWriteGuard<'_, Option<Community>> {
        let guard = self.state.write().await;
        self.written
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        guard
    }

    /// How often the state was taken to be written: while it is the same,
    /// [`Self::is_member`] answers as it did, also for a member held out.
    pub fn written(&self) -> u64 {
        self.written.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Whether `identity` is a member, and not held out
    /// ([`CommunityService::keep_lost_side`]).
    pub async fn is_member(&self, identity: &PublicKey) -> bool {
        let guard = self.state.read().await;
        guard.as_ref().is_some_and(|c| c.is_member(identity)) && !self.held_out(identity)
    }

    /// Whether a member's key took the place of `identity`.
    pub async fn is_replaced(&self, identity: &PublicKey) -> bool {
        let guard = self.state.read().await;
        guard.as_ref().is_some_and(|c| {
            c.member_with_key(identity)
                .is_ok_and(|member| member != *identity)
        })
    }

    /// Whether `identity` is the owner here and may act as one.
    pub async fn is_owner(&self, identity: &PublicKey) -> bool {
        let guard = self.state.read().await;
        guard.as_ref().is_some_and(|c| c.acts_as_owner(identity)) && !self.held_out(identity)
    }

    /// Whether `identity` is a person here with the Administrator permission.
    pub async fn administers(&self, identity: &PublicKey) -> bool {
        let guard = self.state.read().await;
        guard.as_ref().is_some_and(|c| {
            c.base_permissions(identity)
                .contains(moose_core::permissions::Permissions::ADMINISTRATOR)
        }) && !self.held_out(identity)
    }

    /// The keys banned, as [`Self::is_banned`] tells of each.
    pub(crate) async fn banned(&self) -> Vec<Vec<u8>> {
        let guard = self.state.read().await;
        let held = self.held.read().expect("held lock");
        let held = held.iter().flat_map(|h| h.access.bans.keys());
        let bans = guard.iter().flat_map(|c| c.bans.keys());
        held.chain(bans).map(PublicKey::to_vec).collect()
    }

    pub async fn is_banned(&self, identity: &PublicKey) -> bool {
        let guard = self.state.read().await;
        let held = self
            .held
            .read()
            .expect("held lock")
            .as_ref()
            .is_some_and(|h| h.access.bans.contains_key(identity));
        held || guard
            .as_ref()
            .is_some_and(|c| c.bans.contains_key(identity))
    }

    /// Whether this server's community or a community whose hub this
    /// server is (not a conversation, nor a copy kept for another hub).
    pub async fn is_hosted_community(&self) -> bool {
        self.state
            .read()
            .await
            .as_ref()
            .is_some_and(|c| !c.is_conversation() && self.moved_in(c).is_none())
    }

    /// What the log knows of a member's identity.
    pub async fn member_identity(&self, identity: &PublicKey) -> Option<KnownIdentity> {
        self.state
            .read()
            .await
            .as_ref()?
            .members
            .get(identity)
            .map(|m| m.identity.clone())
    }

    /// Once this community moved away: where to, for one who can't read
    /// its log. None for a conversation, which only members follow.
    pub async fn community_moved(&self) -> Option<ApiError> {
        let guard = self.state.read().await;
        let c = guard.as_ref().filter(|c| !c.is_conversation())?;
        self.moved_in(c).map(|hub| moved_from(c, &hub))
    }

    /// The invite a code hash names, once usable here: one in a log that
    /// moved away is answered with where it moved, whose hub takes it.
    fn usable_invite<'a>(
        &self,
        c: &'a Community,
        code_hash: &[u8],
        now: u64,
    ) -> Result<&'a Invite, ApiError> {
        let invite = valid_invite(c, code_hash, now)?;
        match self.moved_in(c) {
            Some(hub) => Err(moved_from(c, &hub)),
            None => Ok(invite),
        }
    }

    /// As [`Self::usable_invite`], but nobody joins while the record is
    /// incomplete: the invite may be among what is missing, or its end.
    async fn invite_now<'a>(
        &self,
        c: &'a Community,
        code_hash: &[u8],
        now: u64,
    ) -> Result<&'a Invite, ApiError> {
        let invite = self.usable_invite(c, code_hash, now);
        let unknown = |e: &ApiError| e.code == ErrorCode::NotFound;
        if invite.as_ref().err().is_none_or(unknown)
            && let Some(e) = self
                .collects(c, None, now)
                .await
                .map_err(|e| ApiError::failed(&e))?
        {
            return Err(ApiError::new(ErrorCode::RateLimited, e.message));
        }
        invite
    }

    pub async fn preview_invite(
        &self,
        code_hash: &[u8],
        now: u64,
    ) -> Result<pb::InvitePreview, ApiError> {
        let guard = self.state.read().await;
        let c = guard.as_ref().ok_or_else(not_founded)?;
        self.invite_now(c, code_hash, now).await?;
        Ok(pb::InvitePreview {
            name: c.name.clone(),
            icon: c.icon.clone(),
            member_count: c.members.len() as u32,
            root_hash: c.root_hash.to_vec(),
            sealed_name: c.sealed_name.clone(),
            names_steps: c.steps_to_name(),
        })
    }

    /// The use limit of a usable invite (0: unlimited), for making an
    /// account. An invite naming one identity makes none: a new account
    /// brings a new identity, never the one named.
    pub async fn invite_max_uses(&self, code_hash: &[u8], now: u64) -> Result<u32, ApiError> {
        let guard = self.state.read().await;
        let c = guard.as_ref().ok_or_else(not_founded)?;
        let invite = self.invite_now(c, code_hash, now).await?;
        if invite.invitee.is_some() {
            return Err(ApiError::new(
                ErrorCode::NotPermitted,
                "This invite is for someone who already has an account. Sign in with that account to use it.",
            ));
        }
        Ok(invite.max_uses)
    }

    /// Whether `token` is the current claim token. False once the
    /// community is founded, since founding deletes the token.
    pub async fn claim_token_matches(&self, token: &str) -> Result<bool, ServerError> {
        let stored = db::setting(&self.pool, CLAIM_TOKEN).await?;
        Ok(stored.is_some_and(|hash| {
            // Compare digests, so timing reveals nothing about the token.
            hash.as_slice() == Sha256::digest(token.as_bytes()).as_slice()
        }))
    }

    /// Entries after `after` (or from the founding entry), for members,
    /// but none the kept lost side holds out. An app that doesn't read a
    /// `TakeOver` gets those up to it, then why it gets no more.
    pub async fn entries(
        &self,
        reader: &PublicKey,
        device: &PublicKey,
        asked: &pb::GetEntries,
    ) -> Result<pb::Entries, Failure> {
        let head = {
            let guard = self.state.read().await;
            let c = guard.as_ref().ok_or_else(not_founded)?;
            if !c.is_member(reader) || self.held_out(reader) {
                return Err(ApiError::not_a_member().into());
            }
            head_of(c)
        };
        if let Some(collecting) = &self.collecting {
            let known = (!asked.from_start).then_some(asked.after);
            collecting
                .hear(&self.pool, device, known, head.sequence, now_seconds())
                .await
                .map_err(ServerError::from)?;
        }
        let limit = match asked.limit {
            0 => 100,
            n => n.min(MAX_ENTRIES_PER_PAGE),
        };
        let first: i64 = if asked.from_start {
            0
        } else {
            asked.after.saturating_add(1).min(i64::MAX as u64) as i64
        };
        let rows: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT entry FROM governance_log WHERE space = $3 AND sequence >= $1 ORDER BY sequence LIMIT $2",
        )
        .bind(first)
        .bind(limit as i64)
        .bind(self.sql_space())
        .fetch_all(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let mut entries: Vec<Signed> = rows
            .iter()
            .map(|b| Signed::decode(b.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string())))
            .collect::<Result<_, _>>()?;
        if !asked.reads_take_over
            && let Some(at) = entries.iter().position(holds_take_over)
        {
            if at == 0 {
                return Err(ApiError::new(
                    ErrorCode::NotPermitted,
                    "This community has a new owner, and this app is too old to follow it from there. Update the app to go on.",
                )
                .into());
            }
            entries.truncate(at);
        }
        Ok(pb::Entries {
            entries,
            head: Some(head),
        })
    }

    /// Up to `limit` stored entries from sequence `first`, as stored, and
    /// the head; for a server this space's log names.
    pub async fn stored_entries(
        &self,
        first: u64,
        limit: i64,
    ) -> Result<(Vec<Signed>, Option<pb::Head>), ServerError> {
        let head = self.head().await;
        let rows: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT entry FROM governance_log WHERE space = $3 AND sequence >= $1 ORDER BY sequence LIMIT $2",
        )
        .bind(i64::try_from(first).unwrap_or(i64::MAX))
        .bind(limit)
        .bind(self.sql_space())
        .fetch_all(&self.pool)
        .await?;
        let entries = rows
            .iter()
            .map(|b| Signed::decode(b.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string())))
            .collect::<Result<_, _>>()?;
        Ok((entries, head))
    }

    /// Every member's latest attestation, as stored; for a server this
    /// space's log names.
    pub async fn stored_attestations(&self) -> Result<Vec<pb::AttestationEvent>, ServerError> {
        let rows: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
            "SELECT signer, attestation FROM attestations WHERE space = $1 ORDER BY signer",
        )
        .bind(self.sql_space())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|(signer, encoded)| {
                Ok(pb::AttestationEvent {
                    signer,
                    attestation: Some(
                        Signed::decode(encoded.as_slice())
                            .map_err(|e| ServerError::Corrupt(e.to_string()))?,
                    ),
                })
            })
            .collect()
    }

    /// Checks an entry with the shared core and, if it replays, stores it.
    /// `author` is the signed-in identity, which must have signed it, and
    /// `device` its device; `packages`, that device's key packages, are
    /// stored with the entry when it is the author's own and leaves the
    /// author a member, so members told of it can add the device at once.
    /// `ip` is the client's address, for ban prefixes; `now` is Unix
    /// seconds.
    #[allow(clippy::too_many_arguments)]
    pub async fn submit(
        &self,
        author: &PublicKey,
        device: &PublicKey,
        signed: &Signed,
        claim_token: &str,
        relay: Option<&pb::Relay>,
        packages: Option<&pb::PublishKeyPackages>,
        // The author's address while bans extend to networks
        // (`MOOSE_NETWORK_BANS`), else `None`: nothing is recorded or
        // checked by network.
        ip: Option<IpAddr>,
        now: u64,
    ) -> Result<pb::EntryAccepted, Failure> {
        if let Some(p) = packages {
            check_key_packages(&p.packages, &p.last_resort)?;
        }
        let (entry, signer) = community::open_entry(signed).map_err(|e| match e {
            EntryError::BadSignature => ApiError::new(
                ErrorCode::BadSignature,
                "This change's signature doesn't verify.",
            ),
            _ => ApiError::malformed(),
        })?;
        // An entry is the submitter's own, signed now, unless it is relayed:
        // one the community accepted before (a server restored from an old
        // backup, or one that withheld it), vouched for by a member.
        let own = signer == *author && entry.created_at.abs_diff(now) <= MAX_CLOCK_SKEW_SECONDS;
        // A relayed entry may be old, never from the future: every later
        // entry would be refused until its time.
        let from_future = entry.created_at > now.saturating_add(MAX_CLOCK_SKEW_SECONDS);
        if (!own && relay.is_none()) || from_future {
            return Err(if signer != *author && relay.is_none() {
                ApiError::new(
                    ErrorCode::NotPermitted,
                    "Changes must be signed by the identity you're signed in as.",
                )
            } else {
                clock_off(entry.created_at, now)
            }
            .into());
        }
        // An entry its author didn't submit may be from before these limits.
        // Two accounts can so still store a long one, dated back; it counts
        // by its bytes as any other (log_allowance.rs).
        if signer == *author {
            community::check_lengths(&entry, signed.body.len())
                .map_err(|e| Failure::from(refused(&e)))?;
        }
        if self.held_out(&signer) {
            return Err(match relay {
                Some(_) => self.put_off(signed, now).await,
                None => ApiError::not_a_member(),
            }
            .into());
        }
        // A new key brings nobody back in whose account here is suspended or
        // was deleted, and nobody hands the community to them.
        let concerned = match &entry.change {
            Some(Change::RotateIdentity(r)) => community::key_replaced(r),
            Some(Change::TakeOver(_)) => Some(signer),
            Some(Change::SetCommunity(c)) => c
                .offer_to
                .as_deref()
                .and_then(|to| PublicKey::from_bytes(to).ok()),
            _ => None,
        };
        if let Some(key) = concerned {
            let known = self.member_identity(&key).await;
            let keys = crate::operator::keys_of(&key, known.as_ref());
            if let Some(why) = crate::operator::shut_out(&self.pool, &keys).await? {
                let offers = matches!(entry.change, Some(Change::SetCommunity(_)));
                let refusal = match relay {
                    Some(_) => self.put_off(signed, now).await,
                    None if offers => ApiError::new(
                        ErrorCode::NotPermitted,
                        "Their account on this server is suspended or was deleted, so you can't offer them the community.",
                    ),
                    None => ApiError::new(ErrorCode::NotPermitted, why.message),
                };
                return Err(refusal.into());
            }
        }
        let hash = community::entry_hash(signed);
        let accepted = pb::EntryAccepted {
            sequence: entry.sequence,
            hash: hash.to_vec(),
        };

        // A move waits for every write past its check to land, and holds
        // off the rest until it is stored: each then finds it moved.
        let _moving = match entry.change {
            Some(Change::HubMove(_)) => Some(self.writes.write().await),
            _ => None,
        };
        let mut guard = self.write_state().await;
        if self.deleted.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(gone().into());
        }
        if self.events.is_shared() {
            self.sync_locked(&mut guard).await?;
        }
        if let Some(c) = guard.as_ref()
            && let Some(refusal) = self.not_written_here(c)
        {
            return Err(refusal.into());
        }
        let Some(c) = guard.as_mut() else {
            let packages = packages.filter(|_| own).map(|p| (device, p));
            return self
                .found(&mut guard, signed, claim_token, packages, accepted)
                .await;
        };
        let vouched = match relay.filter(|_| !own) {
            Some(relay) => Voucher::of(c, relay, entry.sequence, &hash),
            None => None,
        };
        // A new key gets nobody past what was done to their account here.
        let vouched = match vouched {
            Some(v) if v.key != v.member => {
                let known = c.members.get(&v.member).map(|m| &m.identity);
                let keys = crate::operator::keys_of(&v.member, known);
                let out = self.held_out(&v.member)
                    || crate::operator::shut_out(&self.pool, &keys)
                        .await?
                        .is_some();
                (!out).then_some(v)
            }
            vouched => vouched,
        };
        let voucher = (!own).then(|| vouched.as_ref().map_or(*author, |v| v.member));
        // What is given back completes the record. A move waits all the same:
        // it takes everyone elsewhere, and what was lost may be that its
        // signer was removed.
        let moves = matches!(entry.change, Some(Change::HubMove(_)));
        let collects = match relay {
            Some(_) if !moves => None,
            // One given back is never refused outright, which an app takes
            // for this server hiding changes (put_off).
            Some(_) => self
                .collects(c, Some(&entry), now)
                .await?
                .map(|wait| ApiError::new(ErrorCode::RateLimited, wait.message)),
            None => self.collects(c, Some(&entry), now).await?,
        };
        if entry.sequence <= c.head_sequence {
            // A repeat of an entry already stored is accepted again, and not
            // announced again.
            let stored: Option<Vec<u8>> = sqlx::query_scalar(
                "SELECT hash FROM governance_log WHERE space = $2 AND sequence = $1",
            )
            .bind(entry.sequence as i64)
            .bind(self.sql_space())
            .fetch_optional(&self.pool)
            .await
            .map_err(ServerError::from)?;
            return match stored {
                Some(h) if h == hash => {
                    // Two devices of one identity that sign the same change on
                    // the same head in the same second make the same entry:
                    // the second device's key packages are still its own to
                    // publish, or members could never add it.
                    if let (true, Some(p)) = (own, packages)
                        && c.is_member(author)
                    {
                        self.publish_repeat_packages(c, device, p).await?;
                    }
                    Ok(accepted)
                }
                // Told to wait before told to catch up: an app catches up
                // only so many times before it gives the change up.
                _ => Err(collects
                    .or_else(|| self.over_allowance(c, &entry, signer, voucher, signed, now))
                    .unwrap_or_else(|| {
                        refused(&EntryError::WrongSequence {
                            expected: c.head_sequence + 1,
                        })
                    })
                    .into()),
            };
        }
        if let Some(refusal) =
            collects.or_else(|| self.over_allowance(c, &entry, signer, voucher, signed, now))
        {
            return Err(refusal.into());
        }
        // Who changed keys is known here by the old one, and their recovery
        // key says that it was them.
        let replaced = match &entry.change {
            Some(Change::RotateIdentity(r)) => community::key_replaced(r),
            _ => None,
        };
        let writer = replaced.as_ref().unwrap_or(&signer);
        if let (Some(_), Some(collecting)) = (relay, &self.collecting)
            && !backed_by_more_than_its_author(c, writer, &signer, author, vouched.as_ref())
            && collecting
                .word_alone_waits(&self.pool, c.head_sequence, c.members.len(), now)
                .await
                .map_err(ServerError::from)?
        {
            // Never as a refusal, which an app takes for this server hiding
            // changes: it gives the entry back again.
            return Err(ApiError::new(ErrorCode::RateLimited, Waits::Minutes.says()).into());
        }
        if voucher.is_some() && self.refused_lately(&hash, now) {
            return Err(listing_waits().into());
        }
        if let (true, Some(Change::Join(join)), Some(ip)) = (own, &entry.change, ip) {
            self.check_ban_prefix(c, join, ip).await?;
        }
        let by_rules = if own {
            c.check_new(signed)
        } else if let Some(voucher) = &vouched {
            c.check_relayed(signed, &voucher.member)
        } else if c.is_member(&signer) {
            c.check_relayed(signed, &signer)
        } else {
            // Vouched for by nobody: refused below.
            Ok(())
        };
        if let Err(e) = by_rules {
            // Apps from before these rules give such an entry back, and take
            // any other refusal for a server hiding changes (put_off).
            if !own && e.is_later_rule() {
                self.remember_refused(hash, now);
                return Err(ApiError::new(
                    ErrorCode::RateLimited,
                    "This server doesn't take this change. Try again later.",
                )
                .into());
            }
            return Err(refused(&e).into());
        }
        // The hub a failover left can still take the community back, with
        // the owner it had then, until it answered the notice of it.
        if let Some(Change::TakeOver(_)) = &entry.change
            && self.failover_open().await?
        {
            if !own {
                self.remember_refused(hash, now);
                return Err(ApiError::new(
                    ErrorCode::RateLimited,
                    "This server doesn't take this change yet. Try again later.",
                )
                .into());
            }
            return Err(ApiError::new(
                ErrorCode::NotPermitted,
                "This community came here because its server was out of reach, and could still go back there. You can become its owner once that server has answered, or a week after the move.",
            )
            .into());
        }
        if let Some(Change::LostBranch(lost)) = &entry.change
            && dated_later(lost, entry.created_at)
        {
            if !own {
                self.remember_refused(hash, now);
                return Err(ApiError::new(
                    ErrorCode::RateLimited,
                    "This server doesn't take this change. Try again later.",
                )
                .into());
            }
            // No code for trying again: apps would at once, over and over, and
            // send nothing else meanwhile, though its dates stay as they are.
            return Err(ApiError::new(
                ErrorCode::NotPermitted,
                "Changes from the server this was on before are dated later than now, so they can't be brought here. Your app tries again the next time it connects.",
            )
            .into());
        }
        if let Some(Change::LostBranch(lost)) = &entry.change
            && let Some(refusal) = self.refuses_lost(c, lost, !own).await?
        {
            let (code, why) = match refusal {
                Refusal::TooLate if own => (
                    ErrorCode::NotPermitted,
                    "This moved here more than a week ago, so who was removed on the old server since isn't removed here. Remove them here too if you still want to.",
                ),
                _ => (
                    ErrorCode::RateLimited,
                    "This server doesn't take this change yet. Try again later.",
                ),
            };
            return Err(ApiError::new(code, why).into());
        }
        // Apply to a copy; the state moves only once the entry is stored.
        let mut next = c.clone();
        let applied = next.apply(signed).map_err(|e| Failure::from(refused(&e)))?;
        // What a member here wrote is as good from anybody's hand: they
        // could vouch for it themselves, and after a restore whoever it
        // removed may be the only one who holds it. What another writes, a
        // join above all, needs a member's word: only its author says when
        // it was made, and an invite may have ended since.
        if !own && !vouched.as_ref().is_some_and(|v| v.stays(&next)) {
            if !c.is_member(&signer) {
                return Err(ApiError::new(
                    ErrorCode::NotPermitted,
                    "This change isn't vouched for by a current member, so it can't be added for someone else.",
                )
                .into());
            }
            if vouched.is_some() {
                c.check_relayed(signed, &signer)
                    .map_err(|e| Failure::from(refused(&e)))?;
            }
        }
        self.check_listing(
            c,
            &next,
            &applied.effect,
            voucher.map(|_| (hash, now)),
            (author, device),
        )
        .await?;
        let submitted = own.then(|| (device, packages.filter(|_| next.is_member(author))));
        // Kept all the same, for copies that still have the message.
        let lost = match &applied.effect {
            Effect::MessageDeleted { message_id, .. } if own => {
                let named = Vec::from_iter(community::message_number(message_id));
                let mut conn = self.pool.acquire().await.map_err(ServerError::from)?;
                let lost = crate::takeovers::lost(&mut conn, self.sql_space(), &named).await?;
                !lost.is_empty()
            }
            _ => false,
        };
        let stored = match self
            .store_entry(signed, &applied, (c, &next), author, submitted, ip)
            .await
        {
            Err(Failure::Refused(e)) => Err(e.into()),
            Ok(dropped) => {
                self.count(c, signed, voucher, &applied.effect, now);
                // Sent under the lock, so members receive entries in order.
                let event = Outgoing::to_members(
                    self.space,
                    [&*c, &next],
                    pb::event::Event::EntryAppended(signed.clone()),
                );
                let gone = gone_from(c, &next);
                *c = next;
                self.track(c, &applied.effect, &gone);
                self.events.send_here(event);
                self.events.log_advanced(self.space);
                // Who joined, not who wrote it: an admin adds a bot.
                if let Effect::MemberJoined(member) = &applied.effect {
                    self.events.devices_rejoined(self.space, *member, dropped);
                }
                Ok(accepted)
            }
            Err(Failure::Server(e)) => {
                // The commit may have landed with its acknowledgement lost,
                // or another process may have stored an entry at this
                // sequence first: catch up from the table if it can be read
                // (announcing what it holds), else keep the old state.
                if self.sync_locked(&mut guard).await.is_err() {
                    return Err(e.into());
                }
                let stored: Result<Option<Vec<u8>>, _> = sqlx::query_scalar(
                    "SELECT hash FROM governance_log WHERE space = $2 AND sequence = $1",
                )
                .bind(applied.sequence as i64)
                .bind(self.sql_space())
                .fetch_optional(&self.pool)
                .await;
                match stored {
                    Ok(Some(h)) if h == applied.hash => {
                        // The rest follows ([`Self::sync_once_stored`]).
                        Ok(accepted)
                    }
                    Ok(Some(_)) => Err(refused(&EntryError::WrongPrevious).into()),
                    _ => Err(e.into()),
                }
            }
        };
        if lost && stored.is_ok() {
            return Err(crate::takeovers::was_lost().into());
        }
        stored
    }

    /// The refusal of a new change, or of an invite's use (`None`), while
    /// what changed since the backup that was put back is still on its way
    /// here (collecting.rs).
    async fn collects(
        &self,
        c: &Community,
        entry: Option<&pb::CommunityEntry>,
        now: u64,
    ) -> Result<Option<ApiError>, ServerError> {
        let Some(collecting) = &self.collecting else {
            return Ok(None);
        };
        let waits = collecting
            .waits(
                &self.pool,
                c.head_sequence,
                c.members.len(),
                entry.is_some(),
                now,
            )
            .await?;
        Ok(waits.map(|waits| {
            let change = entry.and_then(|e| e.change.as_ref());
            // An app told to slow down offers the change again each second,
            // saying nothing, until it would be too old: shown before that.
            // Whoever leaves hears it at once: an account deleted meanwhile
            // could never leave.
            let made = entry.map_or(now, |e| e.created_at);
            let lasts = (made + MAX_CLOCK_SKEW_SECONDS).saturating_sub(now);
            let leaves = matches!(change, Some(Change::Leave(_)));
            let code = match waits {
                Waits::Minutes if lasts > collecting::ASK_AGAIN && !leaves => {
                    ErrorCode::RateLimited
                }
                _ => ErrorCode::EntryRefused,
            };
            let mut says = waits.says().to_string();
            if matches!(change, Some(Change::Kick(_) | Change::Ban(_))) {
                says.push_str(collecting::KEEP_OUT);
            }
            ApiError::new(code, says)
        }))
    }

    /// Whether the entry with `hash`, given back, was refused by a rule of
    /// this server's own within the last [`PUT_OFF_SECONDS`].
    pub fn refused_lately(&self, hash: &[u8; 32], now: u64) -> bool {
        let refused = self.refused_lately.lock().expect("refused lock");
        refused.get(hash).is_some_and(|until| *until > now)
    }

    /// Whether a server is still to be told of the failover that brought
    /// this conversation here, and it isn't over a week old: one gone for
    /// good must not keep a community with its owner.
    async fn failover_open(&self) -> Result<bool, ServerError> {
        let open = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM failover_notices
             WHERE space = $1 AND NOT by_move AND created_at > now() - make_interval(days => $2))",
        );
        let open = open
            .bind(self.sql_space())
            .bind(crate::failover::TELL_FOR_DAYS);
        Ok(open.fetch_one(&self.pool).await?)
    }

    /// Why `lost`, which a member would carry over from the hub a failover
    /// left, comes too late for `state`; `None` where it doesn't. What that hub
    /// answered itself as it gave way ([`Self::keep_lost_side`]) never does,
    /// and the rest only a week after the failover: a member's word is all
    /// there is for its being so old. One `given_back` is taken for a week
    /// after this server was restored from a backup: its date is its signer's
    /// word, and apps vouch by themselves. Whose entries count is no matter of
    /// this server's (`Community::apply`). Nor does another go before what
    /// that hub answered.
    async fn refuses_lost(
        &self,
        state: &Community,
        lost: &pb::LostBranch,
        given_back: bool,
    ) -> Result<Option<Refusal>, ServerError> {
        let hashes = |entries: &[Signed]| -> HashSet<_> {
            entries.iter().map(community::entry_hash).collect()
        };
        let mut side = {
            let kept = self.lost_side.read().expect("lost side lock");
            kept.clone().unwrap_or_default()
        };
        let mut handed = hashes(&side);
        let all = hashes(&lost.entries);
        if all.is_subset(&handed) {
            return Ok(None);
        }
        // Another process may have been answered since.
        let stored: Option<Option<Vec<u8>>> =
            sqlx::query_scalar("SELECT lost_side FROM spaces WHERE id = $1")
                .bind(self.sql_space())
                .fetch_optional(&self.pool)
                .await?;
        if let Some(stored) = stored.flatten()
            && let Ok(stored) = pb::LostBranch::decode(stored.as_slice())
        {
            handed.extend(hashes(&stored.entries));
            side = stored.entries;
        }
        if all.is_subset(&handed) || (given_back && crate::db::went_back_lately(&self.pool).await?)
        {
            return Ok(None);
        }
        if let Some(at) = state.hub_moved_at
            && crate::failover::week_old(&self.pool, self.space, at).await?
        {
            return Ok(Some(Refusal::TooLate));
        }
        let first = state.left_to_carry(&side);
        let along = first
            .iter()
            .all(|e| all.contains(&community::entry_hash(e)));
        // One that doesn't follow on nobody can carry.
        if !along && state.narrowed_by_lost(&side).is_ok() {
            return Ok(Some(Refusal::AnotherFirst));
        }
        Ok(None)
    }

    fn remember_refused(&self, hash: [u8; 32], now: u64) {
        let mut refused = self.refused_lately.lock().expect("refused lock");
        refused.retain(|_, until| *until > now);
        if refused.len() < PUT_OFF {
            refused.entry(hash).or_insert(now + PUT_OFF_SECONDS);
        }
    }

    /// The refusal of `signed`, an entry given back that replays but breaks
    /// a rule of this server's own (its settings, where and how often a
    /// conversation moves, who it holds out), which no app can know. Any
    /// member can have others' apps give such an entry back, and apps of
    /// 0.8.0 take any other refusal for a server hiding changes, and stop
    /// sending; told to slow down they carry on. Once the log holds another
    /// entry in its place, they are told so, and follow the log.
    pub async fn put_off(&self, signed: &Signed, now: u64) -> ApiError {
        let Ok((entry, _)) = community::open_entry(signed) else {
            return ApiError::malformed();
        };
        let head = self.inspect(|c| c.head_sequence).await;
        if let Some(head) = head.filter(|head| entry.sequence <= *head) {
            return refused(&EntryError::WrongSequence { expected: head + 1 });
        }
        self.remember_refused(community::entry_hash(signed), now);
        ApiError::new(
            ErrorCode::RateLimited,
            "This server doesn't take this change. Try again later.",
        )
    }

    /// Refuses an entry with `effect`, taking `c` to `next`, that lists
    /// another member's device as its subject's own. Once such an entry is in
    /// the log, apps hold the device for whoever listed it first
    /// (`Community::lists_before`), even where that isn't whose it is: the
    /// log is all they share, it doesn't show that, and apps that hold
    /// different readers refuse each other's changes to a group, which stops
    /// everyone. So what can be known here is asked before: a device signs
    /// its key packages, and they name the member it belongs to. They decide
    /// for someone who left too, or their devices could be taken while they
    /// are out. Where it has none here, the account whose session showed that
    /// it holds the device's key decides: members who join their home's
    /// community do so with the keys others may know from elsewhere. A device
    /// with neither is taken as listed, and stays with whoever that lists it
    /// for until they are out. For a week after a backup was restored, no
    /// session stops an entry given back: a server from before this rule may
    /// have taken it, and the log can't go on without it.
    ///
    /// The device's own word also counts: `session`, the identity and the
    /// device that submit the entry, may list itself.
    ///
    /// An entry given back (`given_back`: its hash, and the time) is held to
    /// this too: a member's app gives back whatever entry another member's
    /// message names, so one refused here would come in that way. Such an
    /// app stops sending when a server refuses an entry it gives back, as
    /// that looks like hiding changes, which would let any member silence
    /// everyone. Told to slow down, it offers the entry again each second
    /// and carries on.
    ///
    /// Entries form a chain: one lost in a restore and refused here blocks
    /// those after it, and what members still hold of the log never comes
    /// back. Taking back a restored log has to skip this check, which is
    /// made in `submit` alone.
    async fn check_listing(
        &self,
        c: &Community,
        next: &Community,
        effect: &Effect,
        given_back: Option<([u8; 32], u64)>,
        session: (&PublicKey, &PublicKey),
    ) -> Result<(), Failure> {
        let (was, is) = match effect {
            Effect::MemberJoined(m) | Effect::MemberChanged(m) => (m, m),
            Effect::IdentityRotated { old, new } => (old, new),
            _ => return Ok(()),
        };
        let Some(member) = next.members.get(is) else {
            return Ok(());
        };
        let lists = |m: &community::Member, device: &PublicKey| {
            let mut devices = m.identity.document().devices.iter();
            devices.any(|d| d.device_key == *device)
        };
        for listed in &member.identity.document().devices {
            let device = &listed.device_key;
            if c.members.get(was).is_some_and(|m| lists(m, device)) || session == (is, device) {
                continue;
            }
            let package: Option<Vec<u8>> = sqlx::query_scalar(
                "SELECT package FROM key_packages WHERE space = $1 AND device_key = $2
                 ORDER BY last_resort DESC, id DESC LIMIT 1",
            )
            .bind(self.sql_space())
            .bind(device.as_bytes().as_slice())
            .fetch_optional(&self.pool)
            .await
            .map_err(ServerError::from)?;
            let owner = package.and_then(|p| moose_core::encryption::key_package_owner(&p));
            let anothers = match owner {
                Some((owner, signer)) => signer == *device && owner != *was && owner != *is,
                None if given_back.is_some()
                    && crate::db::went_back_lately(&self.pool)
                        .await
                        .map_err(ServerError::from)? =>
                {
                    false
                }
                None => crate::operator::signed_in_to_another(&self.pool, device, &[*was, *is])
                    .await
                    .map_err(ServerError::from)?,
            };
            if !anothers {
                continue;
            }
            tracing::warn!(
                space = self.space,
                given_back = given_back.is_some(),
                "refused a change that lists another member's device, which would stop them reading. If members give it back after an older backup was restored, no later change they hold comes back either"
            );
            let Some((hash, now)) = given_back else {
                return Err(ApiError::new(
                    ErrorCode::NotPermitted,
                    "One of these devices belongs to another member here.",
                )
                .into());
            };
            self.remember_refused(hash, now);
            return Err(listing_waits().into());
        }
        Ok(())
    }

    /// Takes `signed`, a failover move naming this replica, by `author`
    /// (failover.rs): stored as the log's next entry in the transaction
    /// that lands the copy as the conversation's hub, with a notice for
    /// each server in `notify`, and announced to members connected here.
    /// Refused, changing nothing, unless the copy is a complete replica
    /// whose follower has found its hub out of reach for `after`, and the
    /// log takes the entry.
    pub async fn take_failover(
        &self,
        signed: &Signed,
        author: &PublicKey,
        after: std::time::Duration,
        notify: &[Host],
    ) -> Result<pb::EntryAccepted, Failure> {
        // As for a move: every write past its check lands first.
        let _moving = self.writes.write().await;
        let mut guard = self.write_state().await;
        if self.deleted.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(gone().into());
        }
        if self.events.is_shared() {
            self.sync_locked(&mut guard).await?;
        }
        let c = guard.as_mut().ok_or_else(not_founded)?;
        community::open_entry(signed)
            .and_then(|(entry, _)| community::check_lengths(&entry, signed.body.len()))
            .map_err(|e| Failure::from(refused(&e)))?;
        let mut next = c.clone();
        let applied = next.apply(signed).map_err(|e| Failure::from(refused(&e)))?;
        if applied.author != *author {
            return Err(ApiError::new(
                ErrorCode::NotPermitted,
                "Changes must be signed by the identity you're signed in as.",
            )
            .into());
        }
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        let landed: Option<i32> = sqlx::query_scalar(
            "UPDATE spaces SET landed = true, replica = false, copier = NULL, progress_at = NULL,
                    hub_unreachable_since = NULL,
                    failed_over_through = replica_checked
             WHERE id = $1 AND replica AND NOT landed AND copied_at IS NOT NULL
               AND hub_unreachable_since <= now() - make_interval(secs => $2)
             RETURNING 1",
        )
        .bind(self.sql_space())
        .bind(after.as_secs_f64())
        .fetch_optional(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        if landed.is_none() {
            return Err(ApiError::new(
                ErrorCode::NotPermitted,
                "This server reached the conversation's server lately, so it doesn't take the conversation over yet.",
            )
            .into());
        }
        let stamp: String = sqlx::query_scalar(
            "INSERT INTO governance_log (space, sequence, hash, entry) VALUES ($4, $1, $2, $3)
             RETURNING pg_current_xact_id()::text",
        )
        .bind(applied.sequence as i64)
        .bind(applied.hash.as_slice())
        .bind(signed.encode_to_vec())
        .bind(self.sql_space())
        .fetch_one(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        store_replica_servers(&mut tx, self.space, &next.replica_servers).await?;
        crate::takeovers::vouch(&mut tx, self.space, false)
            .await
            .map_err(ServerError::from)?;
        crate::aside::bring_back(&mut tx, self.sql_space()).await?;
        crate::moves::settle_steps(&mut tx, self.sql_space())
            .await
            .map_err(ServerError::from)?;
        // From here on every message sent to this server waits for the end.
        let first = match crate::moves::leave_gap(&mut tx, self.space).await {
            Ok(first) => first,
            Err(e @ crate::moves::MessageIds::PastCeiling { .. }) => {
                tracing::error!(error = %e, space = self.space, "a replica's message ids are past what this server gives out; it doesn't take the conversation over");
                return Err(ApiError::new(
                    ErrorCode::NotPermitted,
                    "This server's copy of the conversation can't take it over.",
                )
                .into());
            }
            Err(crate::moves::MessageIds::Server(e)) => return Err(e.into()),
        };
        // Lower than as it landed where something was brought back.
        let copied: i64 = sqlx::query_scalar("SELECT replica_checked FROM spaces WHERE id = $1")
            .bind(self.sql_space())
            .fetch_one(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        let taken = pb::Takeover {
            entry: applied.sequence,
            copied: copied as u64,
            first,
        };
        crate::takeovers::keep(&mut tx, self.space, &taken)
            .await
            .map_err(ServerError::from)?;
        for domain in notify {
            sqlx::query(
                "INSERT INTO failover_notices (space, domain, server_key)
                 VALUES ($1, $2, (SELECT server_key FROM peers WHERE domain = $2))",
            )
            .bind(self.sql_space())
            .bind(domain.to_string())
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        }
        if let Err(lost) = tx.commit().await {
            self.sync_once_stored(Stamp::given(stamp), None);
            return Err(ServerError::from(lost).into());
        }
        self.landed
            .store(true, std::sync::atomic::Ordering::Relaxed);
        crate::moves::note_soon(&self.pool, &self.events);
        self.count(c, signed, None, &applied.effect, now_seconds());
        let event = Outgoing::to_members(
            self.space,
            [&*c, &next],
            pb::event::Event::EntryAppended(signed.clone()),
        );
        let gone = gone_from(c, &next);
        *c = next;
        self.track(c, &applied.effect, &gone);
        self.events.send_here(event);
        self.events.log_advanced(self.space);
        Ok(pb::EntryAccepted {
            sequence: applied.sequence,
            hash: applied.hash.to_vec(),
        })
    }

    /// The refusal to let the conversation go by a move of `author`'s that
    /// another server tells of, while the author may have been removed: the
    /// record still lacks something, or a lost side says so. The server
    /// telling tries again.
    pub async fn stays_for_now(&self, author: &PublicKey) -> Result<Option<ApiError>, ServerError> {
        match self.state.read().await.as_ref() {
            Some(c) => self.author_in_doubt(c, author).await,
            None => Ok(None),
        }
    }

    async fn author_in_doubt(
        &self,
        c: &Community,
        author: &PublicKey,
    ) -> Result<Option<ApiError>, ServerError> {
        if self.held_out(author) {
            return Ok(Some(ApiError::not_a_member()));
        }
        self.collects(c, None, now_seconds()).await
    }

    /// At a conversation's old hub: takes `signed`, a failover move
    /// another server took that builds on this log's head, or a move by
    /// hand lost here, as the log's next entry, so the conversation moved
    /// there, as after any move. False, changing nothing, where it doesn't
    /// build on the head now. Refused where its author couldn't write here
    /// either: somebody the record this server lacks may have removed, or
    /// where the conversation already is elsewhere.
    pub async fn take_moved_away(&self, signed: &Signed) -> Result<bool, Failure> {
        let _moving = self.writes.write().await;
        let mut guard = self.write_state().await;
        if self.deleted.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(gone().into());
        }
        if self.events.is_shared() {
            self.sync_locked(&mut guard).await?;
        }
        let c = guard.as_mut().ok_or_else(not_founded)?;
        if let Some(refusal) = self.not_written_here(c) {
            return Err(refusal.into());
        }
        let mut next = c.clone();
        let Ok(applied) = next.apply(signed) else {
            return Ok(false);
        };
        if let Some(refusal) = self.author_in_doubt(c, &applied.author).await? {
            return Err(refusal.into());
        }
        self.store_entry(signed, &applied, (c, &next), &applied.author, None, None)
            .await?;
        self.count(c, signed, None, &applied.effect, now_seconds());
        let event = Outgoing::to_members(
            self.space,
            [&*c, &next],
            pb::event::Event::EntryAppended(signed.clone()),
        );
        let gone = gone_from(c, &next);
        *c = next;
        self.track(c, &applied.effect, &gone);
        self.events.send_here(event);
        self.events.log_advanced(self.space);
        Ok(true)
    }

    /// The refusal of `entry` while its writer, or everyone who manages
    /// nothing here together, has written as much as this server takes for
    /// now (log_allowance.rs).
    fn over_allowance(
        &self,
        state: &Community,
        entry: &pb::CommunityEntry,
        signer: PublicKey,
        voucher: Option<PublicKey>,
        signed: &Signed,
        now: u64,
    ) -> Option<ApiError> {
        let bytes = signed.encoded_len();
        let over = self
            .allowance
            .lock()
            .expect("allowance lock")
            .check(state, entry, signer, voucher, bytes, now);
        let Over {
            wait,
            who,
            most,
            tell,
        } = over.err()?;
        if tell {
            let space = self.space;
            // As the app names someone whose name it can't read, in the
            // audit log and among the bans: enough to find them there.
            let hex = |key: &PublicKey| crate::media::hex(&key.as_bytes()[..4]);
            let most = most.iter().map(hex).collect::<Vec<_>>().join(" ");
            match who {
                Whose::Person(who) => {
                    let member = hex(&who);
                    tracing::warn!(
                        space,
                        member,
                        "a member wrote as much to this log as one person may for now; their further changes wait. Remove them if they mean to fill it"
                    );
                }
                Whose::Newcomers => {
                    tracing::warn!(
                        space,
                        most,
                        "people who joined within the last day wrote as much to this log as newcomers may together for now; their further changes and new joins wait, nobody else's. Close the invites they came by if they mean to fill it, and remove them; `most` names who wrote the most"
                    );
                }
                Whose::Members => {
                    tracing::warn!(
                        space,
                        most,
                        "members without a role that manages wrote as much to this log as they may together for now; their further changes wait. Remove those who mean to fill it; `most` names who wrote the most"
                    );
                }
            }
        }
        // An app offers the same entry again each second while told to slow
        // down, saying nothing: told the rest only where the entry would be
        // too old by then, which it shows, or signs the change anew.
        let lasts = match voucher {
            Some(_) => u64::MAX,
            None => (entry.created_at + MAX_CLOCK_SKEW_SECONDS).saturating_sub(now),
        };
        Some(if wait <= lasts {
            ApiError::new(
                ErrorCode::RateLimited,
                format!("Slow down. Try again {}.", wait::after(wait)),
            )
        } else {
            let whose = match who {
                Whose::Person(_) => "You've",
                Whose::Newcomers | Whose::Members => "Members have",
            };
            ApiError::new(
                ErrorCode::EntryRefused,
                format!(
                    "{whose} made many changes here lately. Try again {}.",
                    wait::after(wait)
                ),
            )
        })
    }

    /// Counts an entry just stored on top of `state` against its writer's
    /// allowance.
    fn count(
        &self,
        state: &Community,
        signed: &Signed,
        voucher: Option<PublicKey>,
        effect: &Effect,
        now: u64,
    ) {
        let mut allowance = self.allowance.lock().expect("allowance lock");
        allowance.count(state, signed, voucher, now);
        allowance.follow(effect, now);
    }

    /// Takes the superseding side another process stored, if this one
    /// doesn't hold it yet.
    pub fn adopt_superseded(&self, side: Option<pb::Superseded>) {
        let mut held = self.superseded.write().expect("superseded lock");
        if side.is_some() && *held != side {
            *held = side;
        }
    }

    /// Stores an applied entry and what it implies (ban prefixes, the
    /// removed member's attestation, a joiner's network and key packages of
    /// an earlier membership, the submitting device's key packages) in one
    /// transaction. `next` is the state after `before` and the entry;
    /// `submitted`, of an entry its author's device submitted, that device
    /// and the packages it sent. Returns the joined member's other devices whose packages it
    /// dropped.
    async fn store_entry(
        &self,
        signed: &Signed,
        applied: &community::Applied,
        (before, next): (&Community, &Community),
        author: &PublicKey,
        submitted: Option<(&PublicKey, Option<&pb::PublishKeyPackages>)>,
        ip: Option<IpAddr>,
    ) -> Result<Vec<PublicKey>, Failure> {
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        self.hold_space(&mut tx).await?;
        let stamp: String = sqlx::query_scalar(
            "INSERT INTO governance_log (space, sequence, hash, entry) VALUES ($4, $1, $2, $3)
             RETURNING pg_current_xact_id()::text",
        )
        .bind(applied.sequence as i64)
        .bind(applied.hash.as_slice())
        .bind(signed.encode_to_vec())
        .bind(self.sql_space())
        .fetch_one(&mut *tx)
        .await?;
        match &applied.effect {
            Effect::MemberRemoved { member, banned } => {
                let key = member.as_bytes().as_slice();
                if *banned {
                    sqlx::query(
                        "INSERT INTO ban_prefixes (space, prefix, ban_sequence, expires_at)
                         SELECT $4, prefix, $2, now() + make_interval(days => $3)
                         FROM member_presence
                         WHERE space = $4 AND identity_key = $1 AND prefix IS NOT NULL",
                    )
                    .bind(key)
                    .bind(applied.sequence as i64)
                    .bind(BAN_PREFIX_DAYS)
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
                }
                sqlx::query("DELETE FROM attestations WHERE space = $2 AND signer = $1")
                    .bind(key)
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
            }
            Effect::MemberJoined(member) if member == author => {
                if let Some(ip) = ip {
                    record_presence(&mut tx, self.space, member, ip).await?;
                }
            }
            Effect::IdentityRotated { old, new } => {
                // The member's network and attestations go with the key:
                // the network to the new key (taken afresh when the new
                // key submitted the change), the old key's attestations
                // dropped, since it attests nothing now.
                let (old, new) = (old.as_bytes().as_slice(), new.as_bytes().as_slice());
                sqlx::query("DELETE FROM member_presence WHERE space = $2 AND identity_key = $1")
                    .bind(new)
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(
                    "UPDATE member_presence SET identity_key = $2 WHERE space = $3 AND identity_key = $1",
                )
                .bind(old)
                .bind(new)
                .bind(self.sql_space())
                .execute(&mut *tx)
                .await?;
                sqlx::query("DELETE FROM attestations WHERE space = $2 AND signer = $1")
                    .bind(old)
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
                // Who appeared offline still does. What they said of
                // themselves was signed by a device of the old key.
                sqlx::query("DELETE FROM member_statuses WHERE space = $2 AND member = $1")
                    .bind(new)
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(
                    "UPDATE member_statuses SET member = $2, sealed = NULL, tag = NULL
                     WHERE space = $3 AND member = $1",
                )
                .bind(old)
                .bind(new)
                .bind(self.sql_space())
                .execute(&mut *tx)
                .await?;
                // Nor does a new key bring anybody a new allowance.
                for change in [
                    "DELETE FROM commit_pace WHERE space = $3 AND identity = $2 AND $1 <> $2",
                    "UPDATE commit_pace SET identity = $2 WHERE space = $3 AND identity = $1",
                    "UPDATE commit_senders SET identity = $2 WHERE space = $3 AND identity = $1",
                    "UPDATE commit_senders SET start_by = $2 WHERE space = $3 AND start_by = $1",
                ] {
                    sqlx::query(change)
                        .bind(old)
                        .bind(new)
                        .bind(self.sql_space())
                        .execute(&mut *tx)
                        .await?;
                }
                if let (true, Some(ip)) = (new == author.as_bytes().as_slice(), ip) {
                    record_presence(&mut tx, self.space, author, ip).await?;
                }
            }
            // The servers named to keep copies, as an index for network
            // peers asking which to copy: none once it moved away. This
            // server's community (space 0) has no row to index; peers are
            // answered from its state (network.rs).
            Effect::ReplicasChanged | Effect::HubMoved(_) if self.space != 0 => {
                sqlx::query("DELETE FROM space_replicas WHERE space = $1")
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
                if matches!(applied.effect, Effect::ReplicasChanged) {
                    store_replica_servers(&mut tx, self.space, &next.replica_servers).await?;
                }
            }
            Effect::MessageDeleted {
                channel,
                message_id,
            } => {
                let space = self.sql_space();
                crate::delivery::delete_message(&mut tx, space, *channel, message_id).await?;
            }
            _ => {}
        }
        // What is kept of the status of whoever the entry takes out; and of
        // a joiner's, from an earlier membership that ended while a version
        // ran that keeps none.
        let mut without: Vec<Vec<u8>> = gone_from(before, next)
            .iter()
            .map(PublicKey::to_vec)
            .collect();
        if let Effect::MemberJoined(member) = &applied.effect {
            without.push(member.to_vec());
        }
        if !without.is_empty() {
            sqlx::query("DELETE FROM member_statuses WHERE space = $1 AND member = ANY($2)")
                .bind(self.sql_space())
                .bind(&without)
                .execute(&mut *tx)
                .await?;
        }
        // Only a member publishes packages, so any a joiner's devices have
        // here are from an earlier membership, whose app state may be gone
        // ([`store_key_packages`]). A joining device's come with the entry;
        // the others publish theirs when they connect again, so the caller
        // closes the connections of those that had any here. One whose
        // packages the hourly sweep deleted while its member was out was
        // closed then. A relayed entry (a restored log given back) is old:
        // it drops none published since.
        let mut dropped = std::collections::BTreeSet::new();
        if let (Some((device, _)), Effect::MemberJoined(member)) = (submitted, &applied.effect) {
            let rows: Vec<Vec<u8>> = sqlx::query_scalar(
                "DELETE FROM key_packages WHERE space = $2 AND device_key = ANY($1) \
                 RETURNING device_key",
            )
            .bind(
                own_devices(next, member)
                    .iter()
                    .map(|d| d.to_vec())
                    .collect::<Vec<_>>(),
            )
            .bind(self.sql_space())
            .fetch_all(&mut *tx)
            .await?;
            dropped.extend(rows.iter().filter_map(|k| PublicKey::from_bytes(k).ok()));
            dropped.remove(device);
        }
        if let Some((device, Some(p))) = submitted {
            store_key_packages(&mut tx, self.space, device, &p.packages, &p.last_resort).await?;
        }
        let dropped: Vec<PublicKey> = dropped.into_iter().collect();
        if let Err(lost) = tx.commit().await {
            let joined = match &applied.effect {
                Effect::MemberJoined(member) => Some((*member, dropped)),
                _ => None,
            };
            self.sync_once_stored(Stamp::given(stamp), joined);
            return Err(lost.into());
        }
        Ok(dropped)
    }

    /// Stores key packages sent with a repeat of an entry already stored,
    /// announcing the device if this gives it its first last-resort
    /// package: members told of the entry before found it unclaimable.
    async fn publish_repeat_packages(
        &self,
        state: &Community,
        device: &PublicKey,
        p: &pb::PublishKeyPackages,
    ) -> Result<(), Failure> {
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        self.hold_space(&mut tx).await?;
        let had: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM key_packages WHERE space = $2 AND device_key = $1 AND last_resort)",
        )
        .bind(device.as_bytes().as_slice())
        .bind(self.sql_space())
        .fetch_one(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        store_key_packages(&mut tx, self.space, device, &p.packages, &p.last_resort)
            .await
            .map_err(ServerError::from)?;
        let first = !had && !p.last_resort.is_empty();
        let (service, announced) = (self.handle().filter(|_| first), *device);
        let late = async move {
            if let Some(service) = service {
                service.announce_device(&announced).await;
            }
        };
        told::commit(&self.pool, tx, late)
            .await
            .map_err(ServerError::from)?;
        if first {
            self.announce_in(state, device);
        }
        Ok(())
    }

    async fn found(
        &self,
        guard: &mut Option<Community>,
        signed: &Signed,
        claim_token: &str,
        packages: Option<(&PublicKey, &pb::PublishKeyPackages)>,
        accepted: pb::EntryAccepted,
    ) -> Result<pb::EntryAccepted, Failure> {
        let (community, applied) =
            Community::found(signed).map_err(|e| Failure::from(refused(&e)))?;
        match self.creator {
            // A conversation is founded by the home account that made its
            // space, as the kind it was made for.
            Some((creator, kind)) => {
                if applied.author != creator || community.kind != kind {
                    return Err(ApiError::new(
                        ErrorCode::NotPermitted,
                        "Only the person who started this conversation can set it up.",
                    )
                    .into());
                }
            }
            None => {
                let expected = db::setting(&self.pool, CLAIM_TOKEN)
                    .await
                    .map_err(ServerError::from)?;
                let presented: Vec<u8> = Sha256::digest(claim_token.as_bytes()).to_vec();
                if claim_token.is_empty() || expected.as_deref() != Some(presented.as_slice()) {
                    return Err(ApiError::new(
                        ErrorCode::NotPermitted,
                        "This server hasn't been set up yet. Open the setup link from the server's install output.",
                    )
                    .into());
                }
                if community.is_conversation() {
                    return Err(ApiError::malformed().into());
                }
            }
        }
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        self.hold_space(&mut tx).await?;
        let stamp: String = sqlx::query_scalar(
            "INSERT INTO governance_log (space, sequence, hash, entry) VALUES ($3, 0, $1, $2)
             RETURNING pg_current_xact_id()::text",
        )
        .bind(applied.hash.as_slice())
        .bind(signed.encode_to_vec())
        .bind(self.sql_space())
        .fetch_one(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        if self.space == 0 {
            sqlx::query("DELETE FROM server_settings WHERE name = $1")
                .bind(CLAIM_TOKEN)
                .execute(&mut *tx)
                .await
                .map_err(ServerError::from)?;
            if let Some(here) = &self.here {
                db::set_setting(&mut *tx, db::DOMAIN, here.to_string().as_bytes())
                    .await
                    .map_err(ServerError::from)?;
            }
        }
        if let Some((device, p)) = packages {
            store_key_packages(&mut tx, self.space, device, &p.packages, &p.last_resort)
                .await
                .map_err(ServerError::from)?;
        }
        if let Err(lost) = tx.commit().await {
            self.sync_once_stored(Stamp::given(stamp), None);
            return Err(ServerError::from(lost).into());
        }
        self.track(&community, &Effect::AccessChanged, &[]);
        let event = Outgoing::to_members(
            self.space,
            [&community],
            pb::event::Event::EntryAppended(signed.clone()),
        );
        *guard = Some(community);
        self.events.send_here(event);
        self.events.log_advanced(self.space);
        Ok(accepted)
    }

    /// Holds a conversation's row shared until `tx` ends, so the sweep on
    /// any process can't delete the space under an entry being stored.
    /// Refused, and marked deleted here, once the space is gone.
    pub(crate) async fn hold_space(&self, tx: &mut sqlx::PgConnection) -> Result<(), Failure> {
        if self.space == 0 {
            return Ok(());
        }
        let held: Option<i64> = sqlx::query_scalar("SELECT id FROM spaces WHERE id = $1 FOR SHARE")
            .bind(self.sql_space())
            .fetch_optional(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        if held.is_none() {
            self.deleted
                .store(true, std::sync::atomic::Ordering::Relaxed);
            return Err(gone().into());
        }
        Ok(())
    }

    /// A join from a network a ban extends to needs an invite created after
    /// that ban.
    async fn check_ban_prefix(
        &self,
        c: &Community,
        join: &pb::Join,
        ip: IpAddr,
    ) -> Result<(), Failure> {
        let newest_ban: Option<i64> = sqlx::query_scalar(
            "SELECT max(ban_sequence) FROM ban_prefixes WHERE space = $2 AND prefix = $1 AND expires_at > now()",
        )
        .bind(prefix(ip))
        .bind(self.sql_space())
        .fetch_one(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let Some(ban) = newest_ban else { return Ok(()) };
        // A Join proving an invite's code names the invite by the code's
        // hash; an older Join shows the code itself.
        let invite_created = community::invite_named(join)
            .ok()
            .flatten()
            .and_then(|hash| c.invites.get(&hash))
            .map(|i| i.created);
        match invite_created {
            Some(created) if created as i64 > ban => Ok(()),
            _ => Err(ApiError::new(
                ErrorCode::Banned,
                "Someone on your network was banned from this server. Ask an admin for a new invite.",
            )
            .into()),
        }
    }

    /// Records where a member connects from, so a ban can extend to that
    /// network. Non-members leave no record.
    pub async fn seen(&self, identity: &PublicKey, ip: IpAddr) -> Result<(), ServerError> {
        if !self.is_member(identity).await {
            return Ok(());
        }
        let mut conn = self.pool.acquire().await?;
        record_presence(&mut conn, self.space, identity, ip).await
    }

    /// The latest attestation of each current moderator (a member holding
    /// Kick, Ban or Manage Roles): the only ones a client's trust rests on,
    /// so other members can't crowd them out. A removed member's is
    /// deleted with them.
    pub async fn attestations(&self) -> Result<pb::Attestations, Failure> {
        let moderators: Vec<Vec<u8>> = {
            let guard = self.state.read().await;
            let c = guard.as_ref().ok_or_else(not_founded)?;
            c.members
                .keys()
                .filter(|m| {
                    c.base_permissions(m)
                        .intersects(moose_core::gossip::MODERATION)
                })
                .map(|m| m.to_vec())
                .collect()
        };
        let rows: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
            "SELECT signer, attestation FROM attestations WHERE space = $2 AND signer = ANY($1)",
        )
        .bind(&moderators)
        .bind(self.sql_space())
        .fetch_all(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let attestations = rows
            .into_iter()
            .filter_map(|(signer, encoded)| {
                Some(pb::AttestationEvent {
                    signer,
                    attestation: Some(Signed::decode(encoded.as_slice()).ok()?),
                })
            })
            .collect();
        Ok(pb::Attestations { attestations })
    }

    /// Keeps a member's latest attestation of a head this server holds.
    /// One dated ahead of `now` (Unix seconds) past what clocks differ by is
    /// refused, or it would vouch for its signer until its time; where a
    /// server before this rule kept one, the next takes its place.
    pub async fn attest(
        &self,
        signer: &PublicKey,
        signed: &Signed,
        now: u64,
    ) -> Result<(), Failure> {
        // Held until the row is stored, so a removal (which deletes the
        // member's attestation) cannot land between the check and the insert.
        let guard = self.state.read().await;
        let attested = {
            let c = guard.as_ref().ok_or_else(not_founded)?;
            community::verify_attestation(c, signer, signed).map_err(|e| match e {
                EntryError::NotAMember => ApiError::not_a_member(),
                EntryError::BadSignature => ApiError::new(
                    ErrorCode::BadSignature,
                    "This attestation's signature doesn't verify.",
                ),
                _ => ApiError::malformed(),
            })?
        };
        let latest = now.saturating_add(MAX_CLOCK_SKEW_SECONDS);
        if attested.created_at > latest {
            return Err(clock_off(attested.created_at, now).into());
        }
        let stored: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT hash FROM governance_log WHERE space = $2 AND sequence = $1",
        )
        .bind(attested.head_sequence.min(i64::MAX as u64) as i64)
        .bind(self.sql_space())
        .fetch_optional(&self.pool)
        .await
        .map_err(ServerError::from)?;
        if stored.as_deref() != Some(attested.head_hash.as_slice()) {
            return Err(ApiError::new(
                ErrorCode::StaleHead,
                "This server doesn't hold the changes your app has. The app will send them.",
            )
            .into());
        }
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        sqlx::query(
            "INSERT INTO attestations (space, signer, head_sequence, created_at, attestation) VALUES ($5, $1, $2, $3, $4)
             ON CONFLICT (space, signer) DO UPDATE SET head_sequence = EXCLUDED.head_sequence,
               created_at = EXCLUDED.created_at, attestation = EXCLUDED.attestation
             WHERE attestations.created_at < EXCLUDED.created_at OR attestations.created_at > $6",
        )
        .bind(signer.as_bytes().as_slice())
        .bind(attested.head_sequence as i64)
        .bind(attested.created_at.min(i64::MAX as u64) as i64)
        .bind(signed.encode_to_vec())
        .bind(self.sql_space())
        .bind(latest.min(i64::MAX as u64) as i64)
        .execute(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        let event = pb::AttestationEvent {
            signer: signer.to_vec(),
            attestation: Some(signed.clone()),
        };
        let event = pb::event::Event::Attestation(event);
        let told = Outgoing::to_members(self.space, guard.iter(), event);
        let events = self.events.clone();
        told::commit_and_tell(&self.pool, tx, async move { events.send(told) })
            .await
            .map_err(ServerError::from)?;
        drop(guard);
        Ok(())
    }

    /// Deletes every member's network prefix and every ban's extension to
    /// networks, in every space: what a server keeps while bans don't
    /// extend to networks (`MOOSE_NETWORK_BANS` off).
    pub async fn forget_networks(pool: &PgPool) -> Result<(), ServerError> {
        let mut tx = pool.begin().await?;
        sqlx::query("DELETE FROM ban_prefixes")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM member_presence")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Clears network prefixes and ban extensions older than 30 days.
    pub async fn expire(&self) -> Result<(), ServerError> {
        sqlx::query(
            "UPDATE member_presence SET prefix = NULL WHERE prefix IS NOT NULL AND last_seen < now() - interval '30 days'",
        )
        .execute(&self.pool)
        .await?;
        sqlx::query("DELETE FROM ban_prefixes WHERE expires_at <= now()")
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

/// The devices `member`'s document lists that no other member's does: a
/// document lists devices without their say.
fn own_devices(c: &Community, member: &PublicKey) -> Vec<PublicKey> {
    let devices = |m: &community::Member| -> Vec<PublicKey> {
        let document = m.identity.document();
        document.devices.iter().map(|d| d.device_key).collect()
    };
    let Some(m) = c.members.get(member) else {
        return Vec::new();
    };
    let mut own = devices(m);
    for (_, m) in c.members.iter().filter(|(other, _)| *other != member) {
        let theirs = devices(m);
        own.retain(|d| !theirs.contains(d));
    }
    own
}

/// The refusal of a change given back that lists another member's device:
/// an app told to slow down offers it again, saying nothing.
fn listing_waits() -> ApiError {
    ApiError::new(
        ErrorCode::RateLimited,
        "This change lists another member's device. Try again later.",
    )
}

fn not_founded() -> ApiError {
    ApiError::new(ErrorCode::NotFound, "This server hasn't been set up yet.")
}

async fn record_presence(
    conn: &mut sqlx::PgConnection,
    space: u64,
    identity: &PublicKey,
    ip: IpAddr,
) -> Result<(), ServerError> {
    sqlx::query(
        "INSERT INTO member_presence (space, identity_key, prefix, last_seen) VALUES ($3, $1, $2, now())
         ON CONFLICT (space, identity_key) DO UPDATE SET prefix = EXCLUDED.prefix, last_seen = now()",
    )
    .bind(identity.as_bytes().as_slice())
    .bind(prefix(ip))
    .bind(space as i64)
    .execute(conn)
    .await?;
    Ok(())
}

/// What a log replayed so far says.
struct Replayed {
    state: Option<Community>,
    views: Views,
    allowance: LogAllowance,
}

/// Page by page, so that several long logs at once take little.
async fn replay(
    pool: &PgPool,
    space: u64,
    mode: GroupMode,
) -> Result<(Option<Community>, Views, LogAllowance), ServerError> {
    let mut replayed = Replayed {
        state: None,
        views: Views::new(mode),
        allowance: LogAllowance::default(),
    };
    let mut after = -1;
    loop {
        let rows: Vec<(i64, Vec<u8>, i64)> = sqlx::query_as(
            "SELECT sequence, entry, extract(epoch FROM appended_at)::bigint FROM governance_log
             WHERE space = $1 AND sequence > $2 ORDER BY sequence LIMIT $3",
        )
        .bind(space as i64)
        .bind(after)
        .bind(crate::moves::REPLAY_PAGE)
        .fetch_all(pool)
        .await?;
        let last = (rows.len() as i64) < crate::moves::REPLAY_PAGE;
        after = rows.last().map_or(after, |(sequence, ..)| *sequence);
        // A long log takes seconds: on a thread of its own, not one that
        // serves.
        replayed = tokio::task::spawn_blocking(move || replay_page(replayed, rows))
            .await
            .map_err(|e| ServerError::Corrupt(format!("replaying space {space} stopped: {e}")))??;
        if last {
            return Ok((replayed.state, replayed.views, replayed.allowance));
        }
    }
}

/// Goes on with a log by `rows`, its next entries and when each was stored.
fn replay_page(
    mut replayed: Replayed,
    rows: Vec<(i64, Vec<u8>, i64)>,
) -> Result<Replayed, ServerError> {
    let Replayed {
        state,
        views,
        allowance,
    } = &mut replayed;
    for (sequence, row, stored_at) in rows {
        let corrupt = |e: EntryError| {
            ServerError::Corrupt(format!("stored entry {sequence} does not replay: {e}"))
        };
        let signed =
            Signed::decode(row.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string()))?;
        let Some(community) = state else {
            let (community, applied) = Community::found(&signed).map_err(corrupt)?;
            views.observe(&community, &applied.effect, false);
            *state = Some(community);
            continue;
        };
        let stored_at = u64::try_from(stored_at).unwrap_or(0);
        allowance.count_stored(community, &signed, stored_at, now_seconds());
        let applied = community.apply(&signed).map_err(corrupt)?;
        allowance.follow(&applied.effect, stored_at);
        views.observe(community, &applied.effect, false);
    }
    Ok(replayed)
}

/// Stores `servers` as those conversation `space` names to keep copies of
/// it, for network peers asking which to copy.
pub(crate) async fn store_replica_servers(
    tx: &mut sqlx::PgConnection,
    space: u64,
    servers: &std::collections::BTreeSet<Host>,
) -> Result<(), sqlx::Error> {
    let domains: Vec<String> = servers.iter().map(Host::to_string).collect();
    sqlx::query(
        "INSERT INTO space_replicas (space, domain) SELECT $1, d FROM unnest($2::text[]) d
         ON CONFLICT DO NOTHING",
    )
    .bind(space as i64)
    .bind(&domains)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Whether `state` is a conversation that names `host` as the home of one
/// of its members.
pub(crate) fn names_member_home(state: &Community, host: &Host) -> bool {
    state.is_conversation()
        && state
            .members
            .values()
            .any(|m| m.identity.document().address.host() == host)
}

/// The refusal of a write to `c`, a space that moved to `hub`.
fn moved_from(c: &Community, hub: &Hub) -> ApiError {
    moved_space(
        hub,
        if c.is_conversation() {
            "conversation"
        } else {
            "community"
        },
    )
}

/// The refusal of a write to a space (`what`: "conversation" or
/// "community") that moved to `hub`, naming it for one who can't read the
/// log.
pub fn moved_space(hub: &Hub, what: &str) -> ApiError {
    ApiError {
        moved_to: Some(Box::new(hub.clone())),
        ..ApiError::new(
            ErrorCode::SpaceMoved,
            format!(
                "This {what} moved to {}. The app will follow it there.",
                hub.domain
            ),
        )
    }
}

/// The members of `before` who are none in `next`, one entry later; none
/// where a member only changed their key.
fn gone_from(before: &Community, next: &Community) -> Vec<PublicKey> {
    if next.members.len() >= before.members.len() {
        return Vec::new();
    }
    let members = before.members.keys();
    members.filter(|k| !next.is_member(k)).copied().collect()
}

fn gone() -> ApiError {
    ApiError::new(ErrorCode::NotFound, "This conversation no longer exists.")
}

/// Why a request failed: refused for the client's reasons, or broken on the
/// server's side.
#[derive(Debug)]
pub enum Failure {
    Refused(ApiError),
    Server(ServerError),
}

/// As the log says it.
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(e) => f.write_str(&e.message),
            Self::Server(e) => e.fmt(f),
        }
    }
}

impl From<ApiError> for Failure {
    fn from(e: ApiError) -> Self {
        Failure::Refused(e)
    }
}

impl From<sqlx::Error> for Failure {
    fn from(e: sqlx::Error) -> Self {
        Failure::Server(e.into())
    }
}

impl From<ServerError> for Failure {
    fn from(e: ServerError) -> Self {
        Failure::Server(e)
    }
}

/// Whether an entry by `signer`, given back by `author`, has more behind it
/// than who wrote it (collecting.rs). `writer` is the signer by the key they
/// have in `c`.
fn backed_by_more_than_its_author(
    c: &Community,
    writer: &PublicKey,
    signer: &PublicKey,
    author: &PublicKey,
    voucher: Option<&Voucher>,
) -> bool {
    let manages = |who: &PublicKey| crate::log_allowance::manages(c, who);
    let voucher = voucher
        .map(|v| v.member)
        .filter(|voucher| signer != author && voucher != signer);
    manages(writer) || voucher.is_some_and(|v| manages(&v) || c.is_member(signer))
}

/// Who vouches for an entry given back: a member of the record before it.
struct Voucher {
    member: PublicKey,
    /// The key they vouched with, another one where they changed it since the
    /// record ends.
    key: PublicKey,
}

impl Voucher {
    /// Whoever `relay` shows to vouch for exactly the entry at `sequence`
    /// with `hash`, if they are a member of `c`.
    fn of(c: &Community, relay: &pb::Relay, sequence: u64, hash: &[u8; 32]) -> Option<Self> {
        let key = PublicKey::from_bytes(&relay.attester).ok()?;
        let vouch = community::open_vouch(c, &key, relay.attestation.as_ref()?).ok()?;
        if vouch.head_sequence != sequence || vouch.head_hash != *hash {
            return None;
        }
        let member = match c.is_member(&key) {
            true => key,
            false => c.member_behind(&key, &relay.replaced)?,
        };
        Some(Self { member, key })
    }

    /// They are a member after the entry too: whoever it removes vouches for
    /// nothing.
    fn stays(&self, after: &Community) -> bool {
        after.is_member(&self.member) || after.is_member(&self.key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field added since 0.9.2 that doesn't decode hides nothing.
    #[test]
    fn a_take_over_is_told_by_what_every_release_reads() {
        // Field 90, a message, as a number.
        const MALFORMED: [u8; 3] = [0xd0, 0x05, 7];
        let entry = |change| {
            let entry = pb::CommunityEntry {
                change: Some(change),
                ..Default::default()
            };
            Signed {
                body: [entry.encode_to_vec(), MALFORMED.to_vec()].concat(),
                signature: vec![],
            }
        };
        let taken = entry(Change::TakeOver(Default::default()));
        assert!(pb::CommunityEntry::decode(taken.body.as_slice()).is_err());
        assert!(holds_take_over(&taken));
        assert!(holds_take_over(&entry(Change::LostBranch(
            pb::LostBranch {
                entries: vec![taken],
            }
        ))));
        assert!(!holds_take_over(&entry(Change::Leave(Default::default()))));
    }

    #[test]
    fn a_prefix_is_the_ipv4_address_or_the_ipv6_slash_64() {
        assert_eq!(prefix("203.0.113.7".parse().unwrap()), "203.0.113.7/32");
        assert_eq!(
            prefix("2001:db8:aa:bb:1:2:3:4".parse().unwrap()),
            "2001:db8:aa:bb::/64"
        );
        assert_eq!(
            prefix("::ffff:203.0.113.7".parse().unwrap()),
            "203.0.113.7/32"
        );
    }
}
