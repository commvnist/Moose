//! Conversations hosted beside the community: each is a space, a signed
//! log of its own kept by a [`CommunityService`] keyed by the space's id.
//! Space 0 is the community and lives in [`crate::App::community`]; this
//! registry holds every other space, copies of other servers' communities
//! kept for the network among them.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Weak};

use moose_crypto::keys::PublicKey;
use moose_identity::address::Host;
use moose_log::community::Community;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, ErrorCode};
use sqlx::PgPool;
use tokio::sync::{Mutex, RwLock};

use crate::bus::Events;
use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};
use moose_log::community::Hub;

/// Pulls back the space times a clock that was ahead set to times which are
/// yet to come, now that it is right. What is ahead by no more than it may
/// rightly be, and an hour, stays.
pub(crate) async fn pull_back(pool: &PgPool) -> Result<(), ServerError> {
    let columns = [
        "progress_at",
        "ready_at",
        "created_at",
        "hub_unreachable_since",
    ];
    let set: Vec<String> = columns
        .iter()
        .map(|c| format!("{c} = CASE WHEN {c} > now() THEN now() ELSE {c} END"))
        .collect();
    let sql = format!(
        "UPDATE spaces SET {} WHERE greatest({}) > now() + interval '1 hour' AND now() > {}",
        set.join(", "),
        columns.join(", "),
        crate::db::MADE_ON
    );
    sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?;
    Ok(())
}

/// Notes that `person` opened the copy of conversation `id`, so the copy
/// counts as this server's own from then.
pub(crate) async fn set_opened_by(
    pool: &PgPool,
    id: u64,
    person: &[u8],
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE spaces SET opened_by = $2 WHERE id = $1")
        .bind(id as i64)
        .bind(person)
        .execute(pool)
        .await?;
    Ok(())
}

/// Spaces one home account may have made and not yet emptied.
pub const MAX_SPACES_PER_CREATOR: i64 = 500;
/// How long a space made but never founded is kept.
const UNFOUNDED_HOURS: i32 = 24;

/// Where a space stands here, as [`Spaces::lookup`] finds it.
pub enum Lookup {
    Served(Arc<CommunityService>),
    /// Being moved here, and not served until its move lands.
    Landing,
    Missing,
}

pub struct Spaces {
    pool: PgPool,
    events: Arc<Events>,
    /// This server's domain.
    here: Host,
    /// Never held while a log is read: every request takes it.
    map: RwLock<HashMap<u64, Arc<CommunityService>>>,
    /// One lock for each space being loaded, made or let go now
    /// ([`Self::turn`]).
    turns: std::sync::Mutex<HashMap<u64, Weak<Mutex<()>>>>,
    /// Held while a space is made, so that what its creator made is counted
    /// one at a time.
    making: Mutex<()>,
    /// Those whose stored log doesn't replay, answered as unavailable
    /// without reading it again but once an hour ([`Self::sweep`]): nothing
    /// stored for them is deleted. A copy of a conversation hosted elsewhere
    /// is served again once its follower read its log from its hub again
    /// ([`Self::mended`]).
    set_aside: std::sync::Mutex<HashSet<u64>>,
}

/// A stored space as `Spaces` loads it: its id, creator, kind, and for a
/// replica the hub it was copied from.
type Row = (i64, Vec<u8>, i16, Option<(String, i64)>);

/// The spaces this server serves: those landed here, and replicas once
/// complete (read-only).
const SERVED: &str = "landed OR (replica AND copied_at IS NOT NULL)";

/// Replays one stored space.
async fn load_one(
    pool: &PgPool,
    events: &Arc<Events>,
    here: &Host,
    (space, creator, kind, copied_from): Row,
) -> Result<Arc<CommunityService>, ServerError> {
    let space = space as u64;
    let creator = PublicKey::from_bytes(&creator)
        .map_err(|_| ServerError::Corrupt(format!("space {space} has a bad creator")))?;
    let kind = kind_of(kind)
        .ok_or_else(|| ServerError::Corrupt(format!("space {space} has a bad kind")))?;
    let founded_at = match copied_from {
        Some((domain, id)) => Some(Hub {
            domain: Host::parse(&domain).map_err(|_| {
                ServerError::Corrupt(format!("replica {space} follows a bad domain"))
            })?,
            space: id as u64,
        }),
        None => None,
    };
    CommunityService::load_space(
        pool.clone(),
        events.clone(),
        space,
        Some((creator, kind)),
        Some(here.clone()),
        founded_at,
    )
    .await
}

/// Reads stored spaces `filter` names, as [`load_one`] takes them.
async fn rows(pool: &PgPool, filter: &str, id: Option<i64>) -> Result<Vec<Row>, ServerError> {
    type Stored = (i64, Vec<u8>, i16, Option<String>, Option<i64>);
    let rows: Vec<Stored> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, creator, kind, CASE WHEN replica THEN moved_from END,
                    CASE WHEN replica THEN moved_space END
             FROM spaces WHERE ({filter}) AND ($1::bigint IS NULL OR id = $1) ORDER BY id"
    )))
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, creator, kind, from, space)| (id, creator, kind, from.zip(space)))
        .collect())
}

/// A stored kind: a conversation's, or a community's for a copy of one
/// another server hosts (space 0 is this server's own, and has no row).
fn kind_of(stored: i16) -> Option<pb::SpaceKind> {
    pb::SpaceKind::try_from(i32::from(stored)).ok()
}

/// A new space's number, at random. Below 2^53: a refusal names the space a
/// community moved to as a number in JSON, which browsers read exactly only
/// up to there.
pub(crate) fn new_number() -> u64 {
    (u64::from_be_bytes(crate::random_bytes::<8>()) >> 11).max(1)
}

impl Spaces {
    /// Replays every stored space, but those still being moved here. One
    /// that doesn't replay is set aside: the others are served without it.
    pub async fn load(pool: PgPool, events: Arc<Events>, here: Host) -> Result<Self, ServerError> {
        let spaces = Self {
            pool,
            events,
            here,
            map: RwLock::default(),
            turns: std::sync::Mutex::default(),
            making: Mutex::default(),
            set_aside: std::sync::Mutex::default(),
        };
        for row in rows(&spaces.pool, SERVED, None).await? {
            let space = row.0 as u64;
            match spaces.replay(row).await {
                Ok(service) => {
                    spaces.map.write().await.insert(space, service);
                }
                Err(ServerError::SetAside(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(spaces)
    }

    /// Replays the stored space `row`, or sets it aside.
    async fn replay(&self, row: Row) -> Result<Arc<CommunityService>, ServerError> {
        let space = row.0 as u64;
        match load_one(&self.pool, &self.events, &self.here, row).await {
            Ok(service) => Ok(service),
            Err(ServerError::Corrupt(why)) => {
                tracing::error!(
                    space,
                    why,
                    "a conversation's stored log can't be read, so nobody can open it here; nothing of it was deleted. The other conversations work. A backup from before the damage has it whole"
                );
                self.set_aside.lock().expect("set aside lock").insert(space);
                Err(ServerError::SetAside(space))
            }
            Err(e) => Err(e),
        }
    }

    /// Serves again a copy that was set aside, its log read from its hub
    /// again.
    pub fn mended(&self, space: u64) {
        self.set_aside
            .lock()
            .expect("set aside lock")
            .remove(&space);
    }

    /// The space a client names, or whether it is being moved here. A move
    /// marks its space landed before this process serves it, so one found
    /// neither served nor landing is read again, from the database: it may
    /// have landed since it was first looked for.
    pub async fn lookup(&self, space: u64) -> Result<Lookup, ServerError> {
        if let Some(service) = self.get(space).await? {
            return Ok(Lookup::Served(service));
        }
        if self.is_landing(space).await? {
            return Ok(Lookup::Landing);
        }
        Ok(match self.get(space).await? {
            Some(service) => Lookup::Served(service),
            None => Lookup::Missing,
        })
    }

    /// The space, if it exists: one not loaded here is read from the
    /// database. Another process may have made it, and a copy is stored as
    /// complete, which its members may tell others, before this one serves
    /// it. One deleted anywhere is dropped.
    pub async fn get(&self, space: u64) -> Result<Option<Arc<CommunityService>>, ServerError> {
        if let Some(service) = self.map.read().await.get(&space) {
            return Ok(Some(service.clone()).filter(|s| !s.is_deleted()));
        }
        if space == 0 || i64::try_from(space).is_err() {
            return Ok(None);
        }
        let turn = self.turn(space);
        let _turn = turn.lock().await;
        if let Some(service) = self.map.read().await.get(&space) {
            // One deleted stays until the catch-up purges and drops it.
            return Ok(Some(service.clone()).filter(|s| !s.is_deleted()));
        }
        if self
            .set_aside
            .lock()
            .expect("set aside lock")
            .contains(&space)
        {
            return Err(ServerError::SetAside(space));
        }
        self.load_stored(space).await
    }

    /// `space`'s lock, under which it is put in the map or taken out: its
    /// log is read once, and only those after this space wait for that.
    fn turn(&self, space: u64) -> Arc<Mutex<()>> {
        let mut turns = self.turns.lock().expect("turns lock");
        if let Some(turn) = turns.get(&space).and_then(Weak::upgrade) {
            return turn;
        }
        turns.retain(|_, turn| turn.strong_count() > 0);
        let turn = Arc::default();
        turns.insert(space, Arc::downgrade(&turn));
        turn
    }

    /// Loads a stored space, landed, its lock ([`Self::turn`]) held.
    async fn load_stored(&self, space: u64) -> Result<Option<Arc<CommunityService>>, ServerError> {
        let Some(row) = rows(&self.pool, SERVED, Some(space as i64)).await?.pop() else {
            return Ok(None);
        };
        let service = self.replay(row).await?;
        // Another process may have stored who appears offline since it was
        // read, and told of it before this one serves the space: read again
        // once it does, and nobody is shown until then.
        let shared = self.events.is_shared();
        if shared {
            service.statuses.unread();
        }
        self.map.write().await.insert(space, service.clone());
        self.events.membership_changed();
        if shared {
            crate::status::read_again(&self.pool, &service).await;
        }
        Ok(Some(service))
    }

    /// Serves a space whose move here just landed, or a replica just
    /// complete; one served already as a replica takes in the entries
    /// its copier stored since, the move that landed it among them.
    pub async fn land(&self, space: u64) -> Result<(), ServerError> {
        let turn = self.turn(space);
        let _turn = turn.lock().await;
        let served = self.map.read().await.get(&space).cloned();
        match served {
            Some(service) => service.sync().await,
            None => self.load_stored(space).await.map(|_| ()),
        }
    }

    /// Stops serving a replica whose copy was deleted.
    pub async fn forget(&self, space: u64) {
        let turn = self.turn(space);
        let _turn = turn.lock().await;
        self.mended(space);
        let served = self.map.write().await.remove(&space);
        self.events.membership_changed();
        if let Some(service) = served {
            service.forget().await;
        }
    }

    /// Whether `space` is being moved here and isn't served yet.
    async fn is_landing(&self, space: u64) -> Result<bool, ServerError> {
        let Ok(id) = i64::try_from(space) else {
            return Ok(false);
        };
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM spaces WHERE id = $1 AND NOT landed AND NOT replica)",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Catches up every space loaded here with entries other processes
    /// stored, in one query, and drops those another process deleted.
    pub async fn sync_all(&self) -> Result<(), ServerError> {
        let loaded = self.all().await;
        if loaded.is_empty() {
            return Ok(());
        }
        let ids: Vec<i64> = loaded.iter().map(|s| s.space() as i64).collect();
        type Row = (i64, Option<i64>, bool, Option<Vec<u8>>, Option<Vec<u8>>);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT s.id, (SELECT max(sequence) FROM governance_log g WHERE g.space = s.id),
                    s.landed, s.superseded, s.lost_side
             FROM spaces s WHERE s.id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&self.pool)
        .await?;
        let mut superseded = HashMap::new();
        let mut lost_sides = HashMap::new();
        let stored: HashMap<u64, (Option<u64>, bool)> = rows
            .into_iter()
            .map(|(id, head, landed, side, lost)| {
                if let Some(side) = side.and_then(|b| pb::Superseded::decode(b.as_slice()).ok()) {
                    superseded.insert(id as u64, side);
                }
                if let Some(lost) = lost.and_then(|b| pb::LostBranch::decode(b.as_slice()).ok()) {
                    lost_sides.insert(id as u64, lost.entries);
                }
                (id as u64, (head.map(|h| h as u64), landed))
            })
            .collect();
        // A failover's split another process settled.
        for service in &loaded {
            service.adopt_superseded(superseded.remove(&service.space()));
            service
                .adopt_lost_side(lost_sides.remove(&service.space()))
                .await;
        }
        // One space that fails holds up none of the others.
        for service in &loaded {
            let found = stored.get(&service.space());
            let synced = service
                .sync_to(
                    found.and_then(|(head, _)| *head),
                    found.map(|(_, landed)| *landed),
                )
                .await;
            if let Err(e) = match synced {
                Ok(()) => service.purge_if_deleted_elsewhere().await,
                Err(e) => Err(e),
            } {
                tracing::warn!(error = %e, space = service.space(), "catching up with a conversation failed; retrying within 5 seconds");
            }
        }
        // A deleted space stays until what writes here stored for it is gone.
        self.map
            .write()
            .await
            .retain(|_, s| !s.is_deleted() || !s.is_purged());
        Ok(())
    }

    /// The space if this process has it loaded, deleted or not.
    pub async fn loaded(&self, space: u64) -> Option<Arc<CommunityService>> {
        self.map.read().await.get(&space).cloned()
    }

    /// The community numbered `space`, this server's own for 0; None for a
    /// conversation, or where there is none.
    pub(crate) async fn community(
        &self,
        app: &crate::App,
        space: u64,
    ) -> Result<Option<Arc<CommunityService>>, ServerError> {
        if space == 0 {
            return Ok(Some(app.community.clone()));
        }
        Ok(self.get(space).await?.filter(|s| !s.is_conversation()))
    }

    /// The communities beside this server's own that live here.
    pub(crate) async fn communities(&self) -> Vec<Arc<CommunityService>> {
        let mut all = self.all().await;
        all.retain(|s| !s.is_conversation());
        let mut hosted = Vec::with_capacity(all.len());
        for space in all {
            if !space.is_deleted() && space.is_hosted_community().await {
                hosted.push(space);
            }
        }
        hosted
    }

    /// Loads the communities another process took in and this one hasn't
    /// served yet; whether all here can be read.
    pub(crate) async fn load_communities(&self) -> Result<bool, ServerError> {
        let whole = self.set_aside.lock().expect("set aside lock").is_empty();
        if whole && !self.events.is_shared() {
            return Ok(true);
        }
        let ids: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM spaces WHERE kind = 0 AND {SERVED}"
        )))
        .fetch_all(&self.pool)
        .await?;
        let mut all = true;
        for id in ids {
            match self.get(id as u64).await {
                Ok(_) => {}
                Err(ServerError::SetAside(_)) => all = false,
                Err(e) => return Err(e),
            }
        }
        Ok(all)
    }

    /// Every space now.
    pub async fn all(&self) -> Vec<Arc<CommunityService>> {
        self.map.read().await.values().cloned().collect()
    }

    /// Every space stored, those only other processes have served so far
    /// among them, for what must miss none: an error if one can't be read.
    pub async fn all_stored(&self) -> Result<Vec<Arc<CommunityService>>, ServerError> {
        let ids: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM spaces WHERE {SERVED} ORDER BY id"
        )))
        .fetch_all(&self.pool)
        .await?;
        let mut all = Vec::with_capacity(ids.len());
        for id in ids {
            all.extend(self.get(id as u64).await?);
        }
        Ok(all)
    }

    /// Whether `host` is a member's home, the old hub or a keeper of
    /// copies of a space here.
    pub async fn deal_with(&self, host: &Host) -> Result<bool, ServerError> {
        for space in self.all().await {
            let home = |c: &Community| {
                let mut members = c.members.values();
                members.any(|m| m.identity.document().address.host() == host)
            };
            if space.inspect(home).await == Some(true) {
                return Ok(true);
            }
        }
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM space_replicas WHERE domain = $1)
                 OR EXISTS (SELECT 1 FROM spaces WHERE moved_from = $1)",
        )
        .bind(host.to_string())
        .fetch_one(&self.pool)
        .await?)
    }

    /// The servers [`Spaces::deal_with`] answers for.
    pub async fn dealt_with(&self) -> Result<BTreeSet<Host>, ServerError> {
        let mut hosts = BTreeSet::new();
        for space in self.all().await {
            space.add_homes(&mut hosts).await;
        }
        let stored: Vec<String> = sqlx::query_scalar(
            "SELECT domain FROM space_replicas
             UNION SELECT moved_from FROM spaces WHERE moved_from IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await?;
        hosts.extend(stored.iter().filter_map(|domain| Host::parse(domain).ok()));
        Ok(hosts)
    }

    /// Makes an empty space for a conversation of `kind` that only
    /// `creator`, a home account of this server, may found.
    pub async fn create(&self, creator: &PublicKey, kind: pb::SpaceKind) -> Result<u64, Failure> {
        if kind == pb::SpaceKind::Community {
            return Err(ApiError::malformed().into());
        }
        let key = creator.as_bytes().as_slice();
        let home: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = $1)",
        )
        .bind(key)
        .fetch_one(&self.pool)
        .await
        .map_err(ServerError::from)?;
        if !home {
            return Err(ApiError::new(
                ErrorCode::NotPermitted,
                "Conversations are started on your home server.",
            )
            .into());
        }
        let _making = self.making.lock().await;
        let made: i64 =
            sqlx::query_scalar("SELECT count(*) FROM spaces WHERE creator = $1 AND NOT replica")
                .bind(key)
                .fetch_one(&self.pool)
                .await
                .map_err(ServerError::from)?;
        if made >= MAX_SPACES_PER_CREATOR {
            return Err(ApiError::new(
                ErrorCode::RateLimited,
                "You've started 500 conversations on this server, the most it keeps. A conversation frees its place once everyone has left it.",
            )
            .into());
        }
        // A random id: a conversation's number says nothing of how many
        // others this server hosts. Below 2^53, which a browser reads exactly.
        let space = loop {
            let id = new_number();
            if !self.map.read().await.contains_key(&id) {
                break id;
            }
        };
        // Before it is stored, so nothing else loads it beside this.
        let turn = self.turn(space);
        let _turn = turn.lock().await;
        sqlx::query("INSERT INTO spaces (id, creator, kind) VALUES ($1, $2, $3)")
            .bind(space as i64)
            .bind(key)
            .bind(kind as i32 as i16)
            .execute(&self.pool)
            .await
            .map_err(ServerError::from)?;
        let service = CommunityService::load_space(
            self.pool.clone(),
            self.events.clone(),
            space,
            Some((*creator, kind)),
            Some(self.here.clone()),
            None,
        )
        .await?;
        self.map.write().await.insert(space, service);
        self.events.membership_changed();
        Ok(space)
    }

    /// Deletes every space whose members have all left, and every space
    /// made more than a day ago and never founded, with everything stored
    /// for it. One that fails is left to the next sweep, and holds up none of
    /// the others. Takes back the days counted towards deleting a damaged copy
    /// (`replicas`) that this process still serves.
    /// What goes by its age stays unless the clock is `sure`.
    pub async fn sweep(&self, sure: bool) -> Result<(), ServerError> {
        let aside = self.set_aside.lock().expect("set aside lock").clone();
        for space in aside {
            // Repaired since, or read from its hub again by another process.
            self.mended(space);
            if let Err(e) = self.get(space).await {
                tracing::warn!(error = %e, space, "a conversation is still set aside; trying again in an hour");
            }
        }
        // Spaces other processes made since this one started, which no client
        // here opened, are judged here too: the process that made one may
        // have stopped for good. So is one made as the database went away,
        // whose maker never heard of it.
        let ids: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM spaces WHERE {SERVED}"
        )))
        .fetch_all(&self.pool)
        .await?;
        for id in ids {
            // Of one set aside, it was told above.
            if let Err(e) = self.get(id as u64).await
                && !matches!(e, ServerError::SetAside(_))
            {
                tracing::warn!(error = %e, space = id, "loading a conversation to judge it failed; retrying in an hour");
            }
        }
        let stale: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM spaces WHERE created_at < now() - make_interval(hours => $1)",
        )
        .bind(UNFOUNDED_HOURS)
        .fetch_all(&self.pool)
        .await?;
        for service in self.all().await {
            let space = service.space();
            if sure && let Err(e) = service.purge_if_moved_long_ago().await {
                tracing::warn!(error = %e, space, "deleting what is left of a conversation that moved away failed; retrying in an hour");
            }
            let unfounded = sure && stale.contains(&(space as i64));
            match service.delete_if_unused(unfounded).await {
                Ok(true) => {
                    self.map.write().await.remove(&space);
                    self.events.membership_changed();
                }
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(error = %e, space, "deleting an emptied conversation failed; retrying in an hour");
                }
            }
        }
        // A copy served here is of use, whatever became of its stored log:
        // days another process counted towards deleting it don't count.
        let served: Vec<i64> = self.map.read().await.keys().map(|id| *id as i64).collect();
        sqlx::query(
            "UPDATE spaces SET hub_silent_days = NULL, hub_silent_from = NULL, hub_silent_on = NULL
             WHERE id = ANY($1) AND hub_silent_days IS NOT NULL",
        )
        .bind(served)
        .execute(&self.pool)
        .await?;
        crate::status::sweep(&self.pool).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_space_s_number_is_exact_in_a_browser() {
        for _ in 0..1000 {
            let number = super::new_number();
            assert!(number > 0 && number < 1 << 53, "{number}");
        }
    }
}
