//! Private mode's doors. A server's door is a secret first part of its
//! addresses' path; in private mode its Caddy lets nobody through who
//! doesn't know it (deploy/Caddyfile). This server never sees a stranger's
//! request, so nothing here decides who gets in: it tells its own people
//! and the servers it deals with the door, before it is needed, and says
//! who wouldn't get in yet (`moosed private-check`).
//!
//! Another server gives its door in the `Moose-Door` header of the requests
//! it signs. It is kept once that server's card was read through it and the
//! key there signed the request, so nobody can give a wrong one for another.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use moose_core::address::Host;
use moose_core::community::Community;
use moose_core::identity::verify_document;
use moose_core::keys::PublicKey;
use moose_core::member::MEMBER_DOMAIN;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, ErrorCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::account::Failure;
use crate::community::CommunityService;
use crate::config::Config;
use crate::error::ServerError;
use crate::gateway::{client_ip, now_seconds};
use crate::limits::Limiter;
use crate::{App, peer};

/// The header a server gives its door in, with a request it signs.
pub const HEADER: &str = "moose-door";
/// The header Caddy names the door in that a request came through; it takes
/// off any that came with a request.
pub const CAME_THROUGH: &str = "moose-way";
/// Where servers greet each other.
pub const HELLO: &str = "/v1/peer/hello";

/// A door: 32 characters of `0-9a-f`. Never logged.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Door(String);

impl Door {
    pub fn parse(text: &str) -> Option<Self> {
        let fits = text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        fits.then(|| Self(text.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// What is stored of this server's own.
    fn hash(&self) -> Vec<u8> {
        Sha256::digest(self.0.as_bytes()).to_vec()
    }
}

impl fmt::Debug for Door {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Door(..)")
    }
}

/// The door `headers` give under `name`.
pub fn door_in(headers: &HeaderMap, name: &str) -> Option<Door> {
    Door::parse(headers.get(name)?.to_str().ok()?)
}

/// The door a request came through, as Caddy says.
pub(crate) fn way(headers: &HeaderMap) -> Option<Door> {
    door_in(headers, CAME_THROUGH)
}

/// Whether `way` is this server's door as it is now.
pub(crate) fn newest(app: &App, way: Option<&Door>) -> bool {
    way.is_some() && way == app.config.door.as_ref()
}

/// What someone may be told: the door lets whoever holds it in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tell {
    Door,
    Nothing,
}

/// What a request to another server may carry of this server's door. Whether
/// it does is decided as it is sent, by the server it goes to ([`given`]):
/// who asks for it can only hold the door back, or show that someone here
/// named that one server.
#[derive(Clone, Copy)]
pub enum Give<'a> {
    Nothing,
    /// The door, where that server is one of those told ([`told_to`]).
    IfTold,
    /// The same, or where someone here `Named` it.
    Named(&'a Named),
}

/// `person`, signed in here, asks for something at `host`, which this server
/// may not deal with yet. Good for requests to that server, while the person
/// is one of this server's own.
pub struct Named {
    person: PublicKey,
    host: Host,
}

impl Named {
    pub fn new(person: PublicKey, host: Host) -> Self {
        Self { person, host }
    }
}

/// Whether a request that goes to `host` now carries this server's door. The
/// one place that says so, for every request to another server.
pub(crate) async fn given(app: &App, host: &Host, give: Give<'_>) -> bool {
    if app.config.door.is_none() || matches!(give, Give::Nothing) {
        return false;
    }
    let may = async || {
        if told(app, host).await? {
            return Ok(true);
        }
        match give {
            Give::Named(named) if named.host == *host => {
                let barred = barred(&app.pool, &app.community).await?;
                any_of_ours(app, &barred, vec![named.person.to_vec()]).await
            }
            _ => Ok(false),
        }
    };
    match may().await {
        Ok(may) => may,
        Err(e) => {
            let e: ServerError = e;
            tracing::warn!(error = %e, "whether a server may be told this one's door couldn't be read; it isn't told now");
            false
        }
    }
}

/// Whether `host` is one of those told the door ([`told_to`]), as worked out
/// since anything it rests on last changed in this process, and within a
/// round, for what another process or `moosed` changed.
async fn told(app: &App, host: &Host) -> Result<bool, ServerError> {
    // What has changed by now counts, not what does while this waits: one
    // works it out for all who ask meanwhile, however fast it changes.
    let (asked, began) = (app.doors.changes(app), Instant::now());
    let mut told = app.doors.told.lock().await;
    if let Some(told) = told.as_ref()
        && told.changes.0 >= asked.0
        && told.changes.1 >= asked.1
        && (told.at >= began || told.at.elapsed() < ROUND)
    {
        return Ok(told.hosts.contains(host));
    }
    let (changes, at) = (app.doors.changes(app), Instant::now());
    app.doors.worked_out.fetch_add(1, Ordering::Relaxed);
    let hosts = told_to(app).await?.told;
    let may = hosts.contains(host);
    *told = Some(Told { hosts, changes, at });
    Ok(may)
}

/// The servers told the door, as last worked out.
struct Told {
    hosts: BTreeSet<Host>,
    /// The changes it takes in ([`Doors::changes`]).
    changes: (u64, u64),
    at: Instant,
}

/// What [`told_to`] finds.
pub(crate) struct Dealings {
    pub told: BTreeSet<Host>,
    /// Those that would be told once someone here opens a copy they are in,
    /// which somebody asked this server for. Nobody relies on it for one
    /// kept for the network alone until they open that.
    pub unopened: BTreeSet<Host>,
}

/// What may be told to `person`, someone let in here, or for them: the
/// door, unless they are banned from this server's community.
pub(crate) async fn tell_for(app: &App, person: &PublicKey) -> Tell {
    let may = async || {
        let barred = barred(&app.pool, &app.community).await?;
        Ok(!barred.contains(person.as_bytes().as_slice()))
    };
    told_if(app, may).await
}

/// What may be told to `person`, a member of `space`, in it: as
/// [`tell_for`], where someone of this server's own is in it too
/// ([`told_to`]). Anyone may be in one that none of them is in any more, or
/// that this server only copied for a stranger.
pub(crate) async fn tell_in(app: &App, space: &CommunityService, person: &PublicKey) -> Tell {
    let may = async || {
        let barred = barred(&app.pool, &app.community).await?;
        let person = person.as_bytes().as_slice();
        if barred.contains(person) {
            return Ok(false);
        }
        if space.space() == 0 || any_of_ours(app, &barred, vec![person.to_vec()]).await? {
            return Ok(true);
        }
        let copy: Option<(Vec<u8>, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT creator, opened_by FROM spaces WHERE id = $1 AND moved_from IS NOT NULL",
        )
        .bind(space.space() as i64)
        .fetch_optional(&app.pool)
        .await?;
        if let Some((creator, opened_by)) = copy {
            let asked: Vec<_> = opened_by.into_iter().chain([creator]).collect();
            if !any_of_ours(app, &barred, asked).await? {
                return Ok(false);
            }
        }
        let members = |c: &Community| c.members.keys().map(PublicKey::to_vec).collect::<Vec<_>>();
        let members = space.inspect(members);
        any_of_ours(app, &barred, members.await.unwrap_or_default()).await
    };
    told_if(app, may).await
}

async fn told_if(app: &App, may: impl AsyncFnOnce() -> Result<bool, ServerError>) -> Tell {
    if app.config.door.is_none() {
        return Tell::Nothing;
    }
    match may().await {
        Ok(true) => Tell::Door,
        Ok(false) => Tell::Nothing,
        Err(e) => {
            tracing::warn!(error = %e, "whether someone may be told the door couldn't be read; they aren't told it now");
            Tell::Nothing
        }
    }
}

/// Whether one of `keys` is someone of this server's own: with an account
/// here that isn't suspended or in its community, and not banned from that.
async fn any_of_ours(
    app: &App,
    barred: &HashSet<Vec<u8>>,
    mut keys: Vec<Vec<u8>>,
) -> Result<bool, ServerError> {
    keys.retain(|key| !barred.contains(key));
    let account: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM home_accounts
                        WHERE identity_key = ANY($1) AND suspended_at IS NULL)",
    )
    .bind(&keys)
    .fetch_one(&app.pool)
    .await?;
    if account {
        return Ok(true);
    }
    let keys = keys
        .iter()
        .filter_map(|key| PublicKey::from_bytes(key).ok());
    let members = app.community.members_of(&keys.collect::<Vec<_>>()).await;
    Ok(!members.is_empty())
}

/// `person`, a member of `space`, opens it or asks for it: a copy counts
/// from then on ([`told_to`]) while they are someone of this server's own.
/// Who brought it here may be nobody known, with a log from before they were
/// removed, or be banned later. Noted beside them is one person; once that
/// one is no longer this server's own either, the next to open it takes
/// their place, and until then the copy doesn't count.
pub(crate) async fn opened(app: &App, space: &CommunityService, person: &PublicKey) {
    let note = async || -> Result<bool, ServerError> {
        let copy: Option<(Vec<u8>, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT creator, opened_by FROM spaces WHERE id = $1 AND moved_from IS NOT NULL",
        )
        .bind(space.space() as i64)
        .fetch_optional(&app.pool)
        .await?;
        let Some((creator, opened_by)) = copy else {
            return Ok(false);
        };
        let barred = barred(&app.pool, &app.community).await?;
        let person = person.as_bytes().as_slice();
        if creator == person
            || any_of_ours(app, &barred, opened_by.into_iter().collect()).await?
            || !any_of_ours(app, &barred, vec![person.to_vec()]).await?
        {
            return Ok(false);
        }
        sqlx::query("UPDATE spaces SET opened_by = $2 WHERE id = $1")
            .bind(space.space() as i64)
            .bind(person)
            .execute(&app.pool)
            .await?;
        Ok(true)
    };
    if space.space() == 0 || !space.is_member(person).await {
        return;
    }
    match note().await {
        // Its hub is told of it now.
        Ok(true) => {
            app.doors.changed();
            app.doors.unnoted.store(true, Ordering::Relaxed);
        }
        Ok(false) => {}
        Err(e) => {
            tracing::warn!(error = %e, space = space.space(), "that someone here opened a copy couldn't be stored; it is once they open it again");
        }
    }
}

/// `address`, one of this server's own, for someone signed in here who may
/// be told what `tell` says and came through the door `way`; `None` where
/// they would need a door that they don't have.
pub(crate) fn address_for(
    config: &Config,
    address: &str,
    tell: Tell,
    way: Option<&Door>,
) -> Option<String> {
    if !config.private || tell == Tell::Door {
        return Some(config.reached(address));
    }
    // One of those Caddy lets in now.
    let way = way.filter(|way| {
        let doors = [&config.door, &config.door_before];
        doors.into_iter().flatten().any(|door| door == *way)
    });
    let unchanged = config.reached(address) == address;
    match way {
        Some(way) => Some(config.through(way, address)),
        None => unchanged.then(|| address.to_owned()),
    }
}

/// The keys of everyone banned from `community`, this server's own, those
/// of their accounts here among them. Nobody's once it moved: its hub keeps
/// the bans then.
async fn barred(
    pool: &PgPool,
    community: &CommunityService,
) -> Result<HashSet<Vec<u8>>, ServerError> {
    if community.community_moved().await.is_some() {
        return Ok(HashSet::new());
    }
    crate::operator::all_keys_of(pool, community.banned().await).await
}

/// The servers told this one's door, of those it deals with
/// (`servers::dealt_with`): those of its network, the homes of its
/// community's members, and for each space here that someone of its own is
/// in, its hub, the servers its log names to keep copies of it and the homes
/// of the people in it. Someone banned from this server's community counts
/// for none of that, and a copy counts only once someone of this server's
/// own asked for it or opened it: a stranger can bring an old log, or one of
/// their own making, but nobody else to open it.
async fn told_to(app: &App) -> Result<Dealings, ServerError> {
    let barred = barred(&app.pool, &app.community).await?;
    let accounts: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE suspended_at IS NULL")
            .fetch_all(&app.pool)
            .await?;
    let mut ours: HashSet<Vec<u8>> = accounts.into_iter().collect();
    let mut told: BTreeSet<Host> = app.network.listed(&app.config.domain).into_iter().collect();
    let community = |c: &moose_core::community::Community| {
        let members = c.members.iter();
        members
            .map(|(key, m)| (key.to_vec(), m.identity.document().address.host().clone()))
            .collect::<Vec<_>>()
    };
    for (key, home) in app.community.inspect(community).await.unwrap_or_default() {
        ours.insert(key);
        told.insert(home);
    }
    ours.retain(|key| !barred.contains(key));
    // One kept for the network alone is charged to a server's key.
    type Copy = (i64, String, Vec<u8>, Option<Vec<u8>>, bool);
    let copies: Vec<Copy> = sqlx::query_as(
        "SELECT id, moved_from, creator, opened_by,
                NOT landed AND EXISTS (SELECT 1 FROM peers WHERE server_key = creator)
         FROM spaces WHERE moved_from IS NOT NULL",
    )
    .fetch_all(&app.pool)
    .await?;
    let networks: HashSet<u64> = copies
        .iter()
        .filter(|(.., network)| *network)
        .map(|(space, ..)| *space as u64)
        .collect();
    // The hub of each, and whether it counts.
    let mut hubs: HashMap<u64, (Option<Host>, bool)> = copies
        .into_iter()
        .map(|(space, hub, creator, opened_by, _)| {
            let counts = ours.contains(&creator) || opened_by.is_some_and(|by| ours.contains(&by));
            (space as u64, (Host::parse(&hub).ok(), counts))
        })
        .collect();
    let keepers: Vec<(i64, String)> = sqlx::query_as("SELECT space, domain FROM space_replicas")
        .fetch_all(&app.pool)
        .await?;
    let mut keeping: HashMap<u64, Vec<Host>> = HashMap::new();
    for (space, domain) in keepers {
        let there = keeping.entry(space as u64).or_default();
        there.extend(Host::parse(&domain).ok());
    }
    let mut unopened = BTreeSet::new();
    for space in app.spaces.all().await {
        let (hub, counts) = hubs.remove(&space.space()).unwrap_or((None, true));
        if !counts && networks.contains(&space.space()) {
            continue;
        }
        let keeping = keeping.remove(&space.space()).unwrap_or_default();
        let theirs = space
            .inspect(|c| {
                let mut members = c.members.keys();
                let known = members.any(|key| ours.contains(key.as_bytes().as_slice()));
                known.then(|| {
                    let members = c.members.iter();
                    let homes = members
                        .filter(|(key, _)| !barred.contains(key.as_bytes().as_slice()))
                        .map(|(_, m)| m.identity.document().address.host().clone());
                    homes.chain(keeping).collect::<Vec<_>>()
                })
            })
            .await;
        if let Some(Some(theirs)) = theirs {
            let whose = if counts { &mut told } else { &mut unopened };
            whose.extend(theirs);
            whose.extend(hub);
        }
    }
    // Those still being copied: whoever they count for was in the log read
    // first.
    let copied = hubs.into_values().filter(|(_, counts)| *counts);
    told.extend(copied.filter_map(|(hub, _)| hub));
    told.retain(|host| *host != app.config.domain && host.as_str() != MEMBER_DOMAIN);
    unopened.retain(|host| *host != app.config.domain && host.as_str() != MEMBER_DOMAIN);
    unopened.retain(|host| !told.contains(host));
    Ok(Dealings { told, unopened })
}

/// Whether an answer is Moose's own 404: a private server's Caddy gives one
/// with nothing in it to whoever comes without its door.
pub(crate) fn no_such(status: StatusCode, body: &[u8]) -> bool {
    status == StatusCode::NOT_FOUND
        && serde_json::from_slice::<crate::account::ErrorBody>(body).is_ok()
}

/// How often what is due is looked for, and how often who this server deals
/// with is.
const ROUND: Duration = Duration::from_secs(5);
const DEALINGS: Duration = Duration::from_secs(60);
/// A server that answered is greeted again after so long, and one that
/// didn't at most so long after.
const AGAIN: i64 = 3600;
/// Enough that servers which don't answer hold up nobody else.
const AT_ONCE: usize = 64;
/// A server that sends a request is greeted then if the last hello was at
/// least so many seconds ago: one that has yet to answer, and one whose
/// version knew no hello, which may have been updated since.
const HEARD_AFTER: i64 = 10;
const OLD_HEARD_AFTER: i64 = 60;
const HELLO_WITHIN: Duration = Duration::from_secs(10);

/// What the rounds and the apps' questions keep in memory.
pub struct Doors {
    /// Dealt with, and yet to answer to this server's door, or to a hello;
    /// and how long after the last a request of theirs brings another.
    unanswered: Mutex<HashMap<Host, i64>>,
    /// A door came of a server not noted as dealt with, which it may be by
    /// now.
    unnoted: AtomicBool,
    told: tokio::sync::Mutex<Option<Told>>,
    /// Counts what changed here of who is told the door.
    changes: AtomicU64,
    /// How often who is told was worked out for a request.
    pub worked_out: AtomicU64,
    /// One of those sent a request: it may answer now.
    heard: tokio::sync::Notify,
    /// Questions for others' doors, per account.
    asked: Limiter<String>,
    /// People whose home was asked whether they are its own, what it said
    /// and when.
    confirmed: Mutex<HashMap<(Host, PublicKey), (bool, Instant)>>,
}

impl Default for Doors {
    fn default() -> Self {
        Self {
            unanswered: Mutex::default(),
            unnoted: AtomicBool::new(false),
            told: tokio::sync::Mutex::default(),
            changes: AtomicU64::new(0),
            worked_out: AtomicU64::new(0),
            heard: tokio::sync::Notify::new(),
            asked: Limiter::new(10.0 / 60.0, 30.0),
            confirmed: Mutex::default(),
        }
    }
}

impl Doors {
    /// A space here has another hub or someone else counts for it, or an
    /// account here ended: who is told the door is worked out again before
    /// it next goes to anyone.
    pub fn changed(&self) {
        self.changes.fetch_add(1, Ordering::SeqCst);
    }

    /// Those, and the changes to the members of any space served here.
    fn changes(&self, app: &App) -> (u64, u64) {
        (
            self.changes.load(Ordering::SeqCst),
            app.events.memberships(),
        )
    }
}

/// Greets the servers this one deals with until the server stops: all at
/// once at start, since the door may be another, then each hour.
pub async fn follow(app: Arc<App>) {
    let began = sqlx::query("UPDATE doors SET next_at = 0, tries = 0")
        .execute(&app.pool)
        .await;
    if let Err(e) = began {
        tracing::warn!(error = %e, "the servers to greet couldn't be read; they are greeted within the hour");
    }
    let mut looked: Option<Instant> = None;
    let mut greeting = Greeting::default();
    loop {
        if let Err(e) = round(&app, &mut looked, &mut greeting).await {
            tracing::warn!(error = %e, "greeting the servers this one deals with failed; retrying");
        }
        let next = tokio::time::sleep(ROUND);
        tokio::pin!(next);
        loop {
            tokio::select! {
                () = &mut next => break,
                () = app.doors.heard.notified() => break,
                Some(done) = greeting.tasks.join_next_with_id() => {
                    let id = match &done {
                        Ok((id, ())) => *id,
                        Err(e) => e.id(),
                    };
                    greeting.now.remove(&id);
                }
            }
        }
    }
}

/// The hellos under way: they go on beside the rounds, so that a slow
/// server holds up no other.
#[derive(Default)]
struct Greeting {
    tasks: tokio::task::JoinSet<()>,
    now: HashMap<tokio::task::Id, Host>,
}

async fn round(
    app: &Arc<App>,
    looked: &mut Option<Instant>,
    greeting: &mut Greeting,
) -> Result<(), ServerError> {
    let unnoted = app.doors.unnoted.swap(false, Ordering::Relaxed);
    if unnoted || looked.is_none_or(|at| at.elapsed() >= DEALINGS) {
        // Those only other processes have served so far among them.
        let all = app.spaces.all_stored().await;
        let hosts = crate::servers::dealt_with(app).await?;
        note(app, &hosts).await?;
        match all {
            Ok(_) => {
                // One no longer dealt with, and not yet forgotten.
                let dealt: Vec<String> = hosts.iter().map(Host::to_string).collect();
                sqlx::query(
                    "UPDATE doors SET kept_from = true, unopened = false
                     WHERE (NOT kept_from OR unopened) AND domain <> ALL($1)",
                )
                .bind(dealt)
                .execute(&app.pool)
                .await?;
            }
            Err(e) => {
                tracing::warn!(error = %e, "a conversation couldn't be read; servers only it names aren't told this one's door");
            }
        }
        *looked = Some(Instant::now());
    }
    type Row = (String, Option<String>, Option<Vec<u8>>, bool);
    let rows: Vec<Row> = sqlx::query_as("SELECT domain, door, told, old FROM doors")
        .fetch_all(&app.pool)
        .await?;
    let ours = app.config.door.as_ref().map(Door::hash);
    let mut unanswered = HashMap::new();
    for (domain, door, told, old) in rows {
        let Ok(domain) = Host::parse(&domain) else {
            continue;
        };
        if ours.is_some() && told != ours {
            unanswered.insert(domain.clone(), HEARD_AFTER);
        } else if ours.is_some() && old {
            unanswered.insert(domain.clone(), OLD_HEARD_AFTER);
        }
        if let Some(door) = door.as_deref().and_then(Door::parse) {
            app.peers.know(domain, door);
        }
    }
    *app.doors.unanswered.lock().expect("unanswered lock") = unanswered;
    let Some(ours) = ours else {
        return Ok(());
    };
    // Each server is greeted by one of the processes. The first tries come
    // soon: Caddy may take this server's new door a moment after it starts.
    let room = AT_ONCE.saturating_sub(greeting.now.len());
    let under_way: Vec<String> = greeting.now.values().map(Host::to_string).collect();
    // Those that answered before first: they most likely do again.
    let due: Vec<String> = sqlx::query_scalar(
        "UPDATE doors SET tries = least(tries + 1, 20), asked_at = $1,
             next_at = $1 + least($2, 5 * power(2, least(tries, 20))::bigint)
         WHERE domain IN (SELECT domain FROM doors
                          WHERE next_at <= $1 AND NOT kept_from AND domain <> ALL($3)
                          ORDER BY tries, told IS NULL, next_at LIMIT $4 FOR UPDATE SKIP LOCKED)
         RETURNING domain",
    )
    .bind(i64::try_from(now_seconds()).unwrap_or(i64::MAX))
    .bind(AGAIN)
    .bind(under_way)
    .bind(room as i64)
    .fetch_all(&app.pool)
    .await?;
    for domain in due.iter().filter_map(|d| Host::parse(d).ok()) {
        let task = greet_and_note(app.clone(), domain.clone(), ours.clone());
        let task = greeting.tasks.spawn(task);
        greeting.now.insert(task.id(), domain);
    }
    Ok(())
}

/// Greets `domain`, and stores that it answered to the door hashed `ours`.
async fn greet_and_note(app: Arc<App>, domain: Host, ours: Vec<u8>) {
    let Some(old) = greet(&app, &domain).await else {
        return;
    };
    let kept = sqlx::query(
        "UPDATE doors SET told = $2, old = $3, tries = 0, next_at = $4 WHERE domain = $1",
    )
    .bind(domain.to_string())
    .bind(&ours)
    .bind(old)
    .bind(i64::try_from(now_seconds()).unwrap_or(i64::MAX) + AGAIN)
    .execute(&app.pool)
    .await;
    if let Err(e) = kept {
        tracing::warn!(error = %e, "that a server answered couldn't be stored; it is asked again");
    }
}

/// Notes `hosts` as dealt with, which of them are told this server's door,
/// and the doors in memory of those that had no place for one before.
async fn note(app: &App, hosts: &std::collections::BTreeSet<Host>) -> Result<(), ServerError> {
    let Dealings { told, unopened } = told_to(app).await?;
    let (mut domains, mut doors) = (Vec::new(), Vec::new());
    let (mut kept_from, mut not_opened) = (Vec::new(), Vec::new());
    for host in hosts {
        let door = app.peers.door_of(host);
        domains.push(host.to_string());
        doors.push(door.map(|door| door.as_str().to_owned()));
        kept_from.push(!told.contains(host));
        not_opened.push(unopened.contains(host));
    }
    sqlx::query(
        "INSERT INTO doors (domain, door, kept_from, unopened)
         SELECT * FROM unnest($1::text[], $2::text[], $3::boolean[], $4::boolean[])
             AS dealt (domain, door, kept_from, unopened)
         ORDER BY domain
         ON CONFLICT (domain) DO UPDATE SET
             door = coalesce(doors.door, EXCLUDED.door), kept_from = EXCLUDED.kept_from,
             unopened = EXCLUDED.unopened
         WHERE doors.door IS NULL AND EXCLUDED.door IS NOT NULL
            OR (doors.kept_from, doors.unopened) <> (EXCLUDED.kept_from, EXCLUDED.unopened)",
    )
    .bind(domains)
    .bind(doors)
    .bind(kept_from)
    .bind(not_opened)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// Notes `hosts`, every server this one deals with, and forgets the others.
pub(crate) async fn settle(
    app: &App,
    hosts: &std::collections::BTreeSet<Host>,
) -> Result<(), ServerError> {
    note(app, hosts).await?;
    let kept: Vec<String> = hosts.iter().map(Host::to_string).collect();
    sqlx::query("DELETE FROM doors WHERE domain <> ALL($1)")
        .bind(kept)
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// Greets `domain`, which reads this server's card through its door before
/// it answers. Whether its version knows no hello; `None` where it gave no
/// answer to go by.
async fn greet(app: &App, domain: &Host) -> Option<bool> {
    let signature = peer::sign(app, domain, "GET", HELLO, &[], now_seconds());
    let answer = app
        .peers
        .get(
            domain,
            HELLO,
            (&signature, Give::IfTold),
            None,
            HELLO_WITHIN,
            1024,
        )
        .await;
    match answer {
        // Kept from the door since that was last noted.
        Ok(a) if !a.door => None,
        Ok(a) if a.status == StatusCode::NO_CONTENT => Some(false),
        Ok(a) if no_such(a.status, &a.body) => Some(true),
        Ok(a) => {
            tracing::debug!(server = %domain, status = %a.status, "a server took no hello; it is greeted again");
            None
        }
        Err(e) => {
            tracing::debug!(server = %domain, error = %e, "a server gave no answer to a hello; it is greeted again");
            None
        }
    }
}

/// A request of `from`'s was verified, and within its allowance: where it
/// has yet to answer to this server's door, or to any hello, it is greeted
/// now, or once the last hello is long enough ago.
pub(crate) async fn heard(app: &App, from: &Host) {
    let after = app
        .doors
        .unanswered
        .lock()
        .expect("unanswered lock")
        .remove(from);
    let Some(after) = after else {
        return;
    };
    let due: Result<Option<i64>, _> = sqlx::query_scalar(
        "UPDATE doors SET next_at = least(next_at, asked_at + $2) WHERE domain = $1 RETURNING next_at",
    )
    .bind(from.to_string())
    .bind(after)
    .fetch_optional(&app.pool)
    .await;
    match due {
        Ok(at) if at.is_some_and(|at| at <= i64::try_from(now_seconds()).unwrap_or(i64::MAX)) => {
            app.doors.heard.notify_one();
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "a server to greet couldn't be noted"),
    }
}

/// Stores the door `from` gave, once verified, if this server deals with it.
pub(crate) async fn store(app: &App, from: &Host, door: &Door) {
    let stored = sqlx::query("UPDATE doors SET door = $2 WHERE domain = $1")
        .bind(from.to_string())
        .bind(door.as_str())
        .execute(&app.pool)
        .await;
    match stored {
        Ok(rows) if rows.rows_affected() == 0 => app.doors.unnoted.store(true, Ordering::Relaxed),
        Ok(_) => {}
        Err(e) => {
            tracing::warn!(error = %e, "a server's door couldn't be stored; it gives it again within the hour");
        }
    }
}

/// `GET /v1/peer/hello`: 204 to a server whose card this one read, through
/// the door the request names if it names one.
pub async fn hello(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<StatusCode, Failure> {
    let ip = client_ip(app.config.behind_proxy, addr, &headers);
    let from = peer::authenticate(&app, ip, "GET", HELLO, &headers, &[]).await?;
    if let Some(door) = door_in(&headers, HEADER)
        && app.peers.door_of(&from).as_ref() != Some(&door)
    {
        return Err(peer::refused(
            StatusCode::UNAUTHORIZED,
            ErrorCode::PeerUnknown,
            "This server couldn't read the requesting server's card through its door.",
            "a hello through a door that doesn't lead to its sender's card",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// This server's door, for someone signed in here.
#[derive(Serialize, Deserialize, Debug)]
pub struct AccountDoor {
    /// Null where this server has none, and for an account banned from its
    /// community: what that one has goes on working until its owner ends it.
    pub door: Option<String>,
    /// Whether nobody gets in without it, so that links must carry it.
    pub private: bool,
}

fn account_door(app: &App, tell: Tell) -> impl IntoResponse + use<> {
    let door = app.config.door.as_ref().filter(|_| tell == Tell::Door);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(AccountDoor {
            door: door.map(|d| d.as_str().to_owned()),
            private: app.config.private,
        }),
    )
}

/// What may be told to the account `name` ([`tell_for`]).
async fn tell_account(app: &App, name: &str) -> Result<Tell, ServerError> {
    let key: Vec<u8> = sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
        .bind(name)
        .fetch_one(&app.pool)
        .await?;
    let key = PublicKey::from_bytes(&key).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    Ok(tell_for(app, &key).await)
}

/// `GET /v1/account/door`.
pub async fn own(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, Failure> {
    let name = crate::account::signed_in(&app.pool, &headers).await?;
    Ok(account_door(&app, tell_account(&app, &name).await?))
}

#[derive(Deserialize)]
pub struct Entered {
    door: String,
}

/// `POST /v1/account/door`: the app got in through `door`. Answers as the
/// `GET` does, so an app that came through an earlier one learns the newest.
pub async fn entered(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Entered>,
) -> Result<impl IntoResponse, Failure> {
    let name = crate::account::signed_in(&app.pool, &headers).await?;
    let mut tell = tell_account(&app, &name).await?;
    if let Some(door) = &app.config.door
        && Door::parse(&body.door).as_ref() == Some(door)
    {
        sqlx::query("UPDATE account_sessions SET door_known = $2 WHERE token_hash = $1")
            .bind(crate::account::bearer_hash(&headers)?)
            .bind(door.hash())
            .execute(&app.pool)
            .await?;
        // It has it.
        tell = Tell::Door;
    }
    Ok(account_door(&app, tell))
}

/// Servers in one question for their doors.
const ASKED_AT_ONCE: usize = 50;
/// People of one server whose home is asked about them for one question.
const CONFIRMED_OF_ONE: usize = 5;
const CONFIRMED_FOR: Duration = Duration::from_secs(24 * 3600);
/// How long one a home didn't confirm isn't asked about again; the next
/// question is about others of its people.
const DENIED_FOR: Duration = Duration::from_secs(60);
const CONFIRMED_KEPT: usize = 4096;
const CONFIRM_WITHIN: Duration = Duration::from_secs(3);

#[derive(Deserialize)]
pub struct Asked {
    servers: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Known {
    /// Of the servers asked about, those with a door known here.
    pub doors: BTreeMap<String, String>,
}

/// `POST /v1/account/doors`: the doors of servers the account's own
/// conversations lead to, and of no others: those that host one, and the
/// homes of the people in them. A log says only what someone wrote of
/// themselves, so a home has to confirm them first.
pub async fn others(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Asked>,
) -> Result<impl IntoResponse, Failure> {
    let name = crate::account::signed_in(&app.pool, &headers).await?;
    app.doors
        .asked
        .take(&name, Instant::now())
        .map_err(Failure::limited)?;
    if body.servers.len() > ASKED_AT_ONCE {
        return Err(Failure::bad_request(
            "Ask about at most 50 servers at once.",
        ));
    }
    let key: Vec<u8> = sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
        .bind(&name)
        .fetch_one(&app.pool)
        .await?;
    let person = PublicKey::from_bytes(&key).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let hubs: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, moved_from FROM spaces WHERE replica AND moved_from IS NOT NULL",
    )
    .fetch_all(&app.pool)
    .await?;
    let hubs: HashMap<i64, String> = hubs.into_iter().collect();
    let mut hosting = HashSet::new();
    let mut living: HashMap<Host, Vec<(PublicKey, String)>> = HashMap::new();
    for space in app.spaces.all().await {
        if !space.is_member(&person).await {
            continue;
        }
        let hub = i64::try_from(space.space())
            .ok()
            .and_then(|id| hubs.get(&id));
        hosting.extend(hub.and_then(|hub| Host::parse(hub).ok()));
        space
            .inspect(|c| {
                for (key, member) in &c.members {
                    let address = &member.identity.document().address;
                    let there = living.entry(address.host().clone()).or_default();
                    there.push((*key, address.name().to_owned()));
                }
            })
            .await;
    }
    let mut doors = BTreeMap::new();
    // One server is asked once, however often and however it is written.
    let mut answers: HashMap<Host, Option<String>> = HashMap::new();
    for server in &body.servers {
        let Ok(host) = Host::parse(server) else {
            continue;
        };
        if !answers.contains_key(&host) {
            let people = living.get(&host).map_or(&[][..], Vec::as_slice);
            let known = match app.peers.door_of(&host) {
                Some(door) if hosting.contains(&host) || confirmed(&app, &host, people).await => {
                    Some(door.as_str().to_owned())
                }
                _ => None,
            };
            answers.insert(host.clone(), known);
        }
        if let Some(door) = &answers[&host] {
            doors.insert(server.clone(), door.clone());
        }
    }
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(Known { doors })))
}

/// Whether `host` says that one of `people`, each a key and a name there,
/// is at home there.
async fn confirmed(app: &App, host: &Host, people: &[(PublicKey, String)]) -> bool {
    let fresh = |(there, at): &(bool, Instant)| {
        at.elapsed() < if *there { CONFIRMED_FOR } else { DENIED_FOR }
    };
    let mut asked = Vec::new();
    {
        let confirmed = app.doors.confirmed.lock().expect("confirmed lock");
        for (key, name) in people {
            let said = confirmed.get(&(host.clone(), *key));
            match said.filter(|said| fresh(said)) {
                Some((true, _)) => return true,
                Some((false, _)) => {}
                None => asked.push((said.map(|(_, at)| *at), key, name)),
            }
        }
    }
    // Those never asked about first, then those longest ago: whoever a log
    // makes up keeps nobody else from their turn.
    asked.sort_by_key(|(at, ..)| *at);
    for (_, key, name) in asked.into_iter().take(CONFIRMED_OF_ONE) {
        let path = format!("/.well-known/moose/id/{name}");
        let answer = app.peers.get_public(host, &path, CONFIRM_WITHIN, 64 * 1024);
        let there = answer
            .await
            .ok()
            .filter(|a| a.status == StatusCode::OK)
            .and_then(|a| pb::Signed::decode(a.body.as_slice()).ok())
            .and_then(|signed| verify_document(&signed).ok())
            .is_some_and(|d| d.identity_key == *key && d.address.host() == host);
        {
            let mut confirmed = app.doors.confirmed.lock().expect("confirmed lock");
            if confirmed.len() >= CONFIRMED_KEPT {
                confirmed.retain(|_, said| fresh(said));
                if confirmed.len() >= CONFIRMED_KEPT {
                    confirmed.clear();
                }
            }
            confirmed.insert((host.clone(), *key), (there, Instant::now()));
        }
        if there {
            return true;
        }
    }
    false
}

/// `member`'s app connected through this server's door.
pub(crate) async fn let_in(app: &App, member: &PublicKey) -> Result<(), sqlx::Error> {
    let door = app.config.door.as_ref().map(Door::hash);
    sqlx::query(
        "UPDATE identities SET door_known = $2 WHERE identity_key = $1 AND door_known IS DISTINCT FROM $2",
    )
    .bind(member.as_bytes().as_slice())
    .bind(door)
    .execute(&app.pool)
    .await?;
    Ok(())
}

async fn members_of(community: &CommunityService) -> HashSet<Vec<u8>> {
    community
        .inspect(|c| c.members.keys().map(PublicKey::to_vec).collect())
        .await
        .unwrap_or_default()
}

/// The links to this server that communities here made and that still work,
/// by their entries.
#[derive(Default)]
struct Made {
    webhook_spaces: Vec<i64>,
    webhooks: Vec<i64>,
    webhook_keys: Vec<i64>,
    invite_spaces: Vec<i64>,
    invites: Vec<i64>,
}

impl Made {
    async fn add(&mut self, community: &CommunityService, now: u64) {
        let space = community.space();
        let signed = |id: u64| i64::try_from(id).unwrap_or(i64::MAX);
        let add = |c: &Community| {
            for &webhook in c.webhooks.keys() {
                self.webhook_spaces.push(signed(space));
                self.webhooks.push(signed(webhook));
                self.webhook_keys.push(webhook_key(space, webhook));
            }
            for i in c.invites.values() {
                if !i.revoked
                    && (i.expires_at == 0 || i.expires_at >= now)
                    && (i.max_uses == 0 || i.uses < i.max_uses)
                    && !c.maker_banned(i)
                {
                    self.invite_spaces.push(signed(space));
                    self.invites.push(signed(i.created));
                }
            }
        };
        community.inspect(add).await;
    }
}

/// Where it is kept what door the service behind `webhook` of `space` knows:
/// webhooks are numbered within their space, and those of this server's own
/// community by that alone.
fn webhook_key(space: u64, webhook: u64) -> i64 {
    if space == 0 {
        return i64::try_from(webhook).unwrap_or(i64::MAX);
    }
    let mut hash = Sha256::new();
    hash.update(space.to_be_bytes());
    hash.update(webhook.to_be_bytes());
    let hash = hash.finalize();
    i64::from_be_bytes(hash[..8].try_into().expect("8 bytes")) | i64::MIN
}

/// The keys of all of `space`'s.
pub(crate) fn webhook_keys(space: u64, c: &Community) -> impl Iterator<Item = i64> {
    c.webhooks.keys().map(move |w| webhook_key(space, *w))
}

/// A post for `webhook` of `space` came through this server's door.
pub(crate) async fn posted(app: &App, space: u64, webhook: u64) -> Result<(), sqlx::Error> {
    let door = app.config.door.as_ref().map(Door::hash);
    sqlx::query(
        "INSERT INTO webhook_doors (webhook, door_known) VALUES ($1, $2)
         ON CONFLICT (webhook) DO UPDATE SET door_known = $2 WHERE webhook_doors.door_known <> $2",
    )
    .bind(webhook_key(space, webhook))
    .bind(door)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// The setting that keeps since when links are made with the door they are
/// made with now.
const LINKS: &str = "links_door";

#[derive(Serialize, Deserialize)]
struct Links {
    /// The door's SHA-256 while private; none otherwise.
    door: Option<Vec<u8>>,
    /// Unix seconds.
    since: u64,
}

/// Notes at start since when links carry the door they carry now.
pub(crate) async fn note_links(pool: &PgPool, config: &Config) -> Result<(), ServerError> {
    let door = config.door.as_ref().filter(|_| config.private);
    let door = door.map(Door::hash);
    let kept = crate::db::setting(pool, LINKS).await?;
    let kept: Option<Links> = kept.and_then(|kept| serde_json::from_slice(&kept).ok());
    if kept.is_some_and(|kept| kept.door == door) {
        return Ok(());
    }
    // The next second: nothing of the one the server stopped in counts as
    // made with this door.
    let since = now_seconds() + 1;
    let links = serde_json::to_vec(&Links { door, since }).expect("plain JSON");
    crate::db::set_setting(pool, LINKS, &links).await?;
    Ok(())
}

/// Who and what wouldn't get in, were this server's door the only way:
/// `moosed private-check`'s lines, without the door or anyone's address.
pub async fn check(config: &Config) -> Result<Vec<String>, ServerError> {
    let pool = crate::db::connect(&config.database_url).await?;
    check_in(config, pool).await
}

/// [`check`], in the database `pool` leads to.
pub async fn check_in(config: &Config, pool: PgPool) -> Result<Vec<String>, ServerError> {
    let door = config
        .door
        .as_ref()
        .ok_or_else(|| ServerError::Corrupt("MOOSE_DOOR is not set".into()))?
        .hash();
    let domain = config.domain.to_string();
    let load = |space| {
        let (pool, here) = (pool.clone(), Some(config.domain.clone()));
        CommunityService::load_space(pool, crate::bus::Events::local(1), space, None, here, None)
    };
    let community = load(0).await?;
    let barred = barred(&pool, &community).await?;
    let barred: Vec<Vec<u8>> = barred.into_iter().collect();
    // A device is one, however many sessions it left behind.
    let devices: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
             SELECT FROM account_sessions s JOIN home_accounts a USING (name)
             LEFT JOIN identities i USING (identity_key)
             WHERE s.expires_at > now() AND a.suspended_at IS NULL
               AND split_part(coalesce(i.address, '@' || $2), '@', 2) = $2
               AND a.identity_key <> ALL($3)
             GROUP BY s.name, coalesce(s.device_key, s.token_hash)
             HAVING NOT bool_or(s.door_known IS NOT DISTINCT FROM $1)) AS outside",
    )
    .bind(&door)
    .bind(&domain)
    .bind(&barred)
    .fetch_one(&pool)
    .await?;
    // Accounts signed in here that aren't told a new door.
    let banned: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM home_accounts a LEFT JOIN identities i USING (identity_key)
         WHERE a.identity_key = ANY($2) AND a.suspended_at IS NULL
           AND split_part(coalesce(i.address, '@' || $1), '@', 2) = $1
           AND EXISTS (SELECT 1 FROM account_sessions s
                       WHERE s.name = a.name AND s.expires_at > now())",
    )
    .bind(&domain)
    .bind(&barred)
    .fetch_one(&pool)
    .await?;
    let now = now_seconds();
    let mut members = members_of(&community).await;
    let mut links = Made::default();
    links.add(&community, now).await;
    // Nor would the people of other servers who only share a conversation
    // hosted here.
    let hosted: Vec<i64> = sqlx::query_scalar("SELECT id FROM spaces WHERE landed ORDER BY id")
        .fetch_all(&pool)
        .await?;
    for space in hosted {
        let service = match load(space as u64).await {
            Ok(service) => service,
            // Nobody gets into one that can't be read.
            Err(ServerError::Corrupt(_)) => continue,
            Err(e) => return Err(e),
        };
        if service.moved_refusal().await.is_some() {
            continue;
        }
        members.extend(members_of(&service).await);
        if !service.is_conversation() {
            links.add(&service, now).await;
        }
    }
    for key in &barred {
        members.remove(key);
    }
    let members: Vec<Vec<u8>> = members.into_iter().collect();
    // Members whose app hasn't come through the door yet. At home here are
    // the accounts that haven't moved away, known also by the member keys
    // they showed; one who joined under a member key they never showed
    // counts here, and their devices above.
    let elsewhere: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM unnest($3::bytea[]) AS member (key)
         LEFT JOIN identities i ON i.identity_key = member.key
         WHERE i.door_known IS DISTINCT FROM $1
           AND NOT EXISTS (SELECT 1 FROM home_accounts a
                           WHERE a.identity_key = member.key
                             AND split_part(coalesce(i.address, '@' || $2), '@', 2) = $2)
           AND NOT EXISTS (SELECT 1 FROM account_member_keys k WHERE k.member_key = member.key)",
    )
    .bind(&door)
    .bind(&domain)
    .bind(members)
    .fetch_one(&pool)
    .await?;
    let kept = crate::db::setting(&pool, LINKS).await?;
    let kept: Option<Links> = kept.and_then(|kept| serde_json::from_slice(&kept).ok());
    // Made while links carried this door; none, if they don't yet.
    let since = kept
        .filter(|links| links.door.as_ref() == Some(&door))
        .map(|links| links.since as f64);
    let webhooks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM unnest($1::bigint[], $4::bigint[], $5::bigint[]) AS made (space, at, key)
         JOIN governance_log l ON l.space = made.space AND l.sequence = made.at
         LEFT JOIN webhook_doors d ON d.webhook = made.key
         WHERE d.door_known IS DISTINCT FROM $2
           AND ($3::float8 IS NULL OR l.appended_at < to_timestamp($3)) AND $6",
    )
    .bind(&links.webhook_spaces)
    .bind(&door)
    .bind(since)
    .bind(&links.webhooks)
    .bind(&links.webhook_keys)
    // With bots off none is served as it is.
    .bind(config.bots)
    .fetch_one(&pool)
    .await?;
    let invites: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM unnest($1::bigint[], $3::bigint[]) AS made (space, at)
         JOIN governance_log l ON l.space = made.space AND l.sequence = made.at
         WHERE $2::float8 IS NULL OR l.appended_at < to_timestamp($2)",
    )
    .bind(&links.invite_spaces)
    .bind(since)
    .bind(&links.invites)
    .fetch_one(&pool)
    .await?;
    type Row = (String, Option<Vec<u8>>, bool, bool, bool);
    let servers: Vec<Row> =
        sqlx::query_as("SELECT domain, told, old, kept_from, unopened FROM doors ORDER BY domain")
            .fetch_all(&pool)
            .await?;
    let mut lines = vec![
        format!("devices: {devices}"),
        format!("elsewhere: {elsewhere}"),
        format!("webhooks: {webhooks}"),
        format!("invites: {invites}"),
        format!("banned: {banned}"),
    ];
    lines.extend(
        servers
            .into_iter()
            .map(|(domain, told, old, kept_from, unopened)| {
                let state = match told {
                    Some(told) if told == door && old => "old",
                    Some(told) if told == door => "ok",
                    // Told once someone here opens what they share.
                    _ if unopened => "unopened",
                    // Nor is it going to be.
                    _ if kept_from => "untold",
                    _ => "waiting",
                };
                format!("server: {domain} {state}")
            }),
    );
    Ok(lines)
}
