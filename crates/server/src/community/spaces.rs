//! Conversations hosted beside the community: each is a space, a signed
//! log of its own kept by a [`CommunityService`] keyed by the space's id.
//! Space 0 is the community and lives in [`crate::App::community`]; this
//! registry holds every other space.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use moose_crypto::keys::PublicKey;
use moose_identity::address::Host;
use moose_proto::v1::{self as pb, ErrorCode};
use sqlx::PgPool;
use tokio::sync::{Mutex, RwLock};

use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};
use crate::events::Events;

/// Pulls back the time a space was made at, where a clock that was ahead set
/// one which is yet to come, now that it is right. What is ahead by an hour
/// at most stays.
pub(crate) async fn pull_back(pool: &PgPool) -> Result<(), ServerError> {
    let sql = format!(
        "UPDATE spaces SET created_at = now()
         WHERE created_at > now() + interval '1 hour' AND now() > {}",
        crate::db::MADE_ON
    );
    sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?;
    Ok(())
}

/// Spaces one home account may have made and not yet emptied.
pub const MAX_SPACES_PER_CREATOR: i64 = 500;
/// How long a space made but never founded is kept.
const UNFOUNDED_HOURS: i32 = 24;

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
    /// stored for them is deleted.
    set_aside: std::sync::Mutex<HashSet<u64>>,
}

/// A stored space as `Spaces` loads it: its id, creator and kind.
type Row = (i64, Vec<u8>, i16);

/// Replays one stored space.
async fn load_one(
    pool: &PgPool,
    events: &Arc<Events>,
    here: &Host,
    (space, creator, kind): Row,
) -> Result<Arc<CommunityService>, ServerError> {
    let space = space as u64;
    let creator = PublicKey::from_bytes(&creator)
        .map_err(|_| ServerError::Corrupt(format!("space {space} has a bad creator")))?;
    let kind = kind_of(kind)
        .ok_or_else(|| ServerError::Corrupt(format!("space {space} has a bad kind")))?;
    CommunityService::load_space(
        pool.clone(),
        events.clone(),
        space,
        Some((creator, kind)),
        Some(here.clone()),
    )
    .await
}

/// Every stored space, or the one numbered `id`.
async fn rows(pool: &PgPool, id: Option<i64>) -> Result<Vec<Row>, ServerError> {
    let rows = sqlx::query_as(
        "SELECT id, creator, kind FROM spaces WHERE $1::bigint IS NULL OR id = $1 ORDER BY id",
    );
    Ok(rows.bind(id).fetch_all(pool).await?)
}

/// A stored kind, a conversation's: this server's community, space 0, has
/// no row.
fn kind_of(stored: i16) -> Option<pb::SpaceKind> {
    let kind = pb::SpaceKind::try_from(i32::from(stored)).ok();
    kind.filter(|kind| *kind != pb::SpaceKind::Community)
}

/// A new space's number, at random: it says nothing of how many others this
/// server hosts. Below 2^53, which a browser reads exactly.
fn new_number() -> u64 {
    (u64::from_be_bytes(crate::random_bytes::<8>()) >> 11).max(1)
}

impl Spaces {
    /// Replays every stored space. One that doesn't replay is set aside: the
    /// others are served without it.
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
        for row in rows(&spaces.pool, None).await? {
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

    /// The space, if it exists: one not loaded here, which another process
    /// made, is read from the database. One deleted anywhere is dropped.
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

    /// Loads a stored space, its lock ([`Self::turn`]) held.
    async fn load_stored(&self, space: u64) -> Result<Option<Arc<CommunityService>>, ServerError> {
        let Some(row) = rows(&self.pool, Some(space as i64)).await?.pop() else {
            return Ok(None);
        };
        let service = self.replay(row).await?;
        self.map.write().await.insert(space, service.clone());
        Ok(Some(service))
    }

    /// The space if this process has it loaded, deleted or not.
    pub async fn loaded(&self, space: u64) -> Option<Arc<CommunityService>> {
        self.map.read().await.get(&space).cloned()
    }

    /// Every space now.
    pub async fn all(&self) -> Vec<Arc<CommunityService>> {
        self.map.read().await.values().cloned().collect()
    }

    /// Every space stored, those not loaded yet among them, for what must miss
    /// none: an error if one can't be read.
    pub async fn all_stored(&self) -> Result<Vec<Arc<CommunityService>>, ServerError> {
        let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM spaces ORDER BY id")
            .fetch_all(&self.pool)
            .await?;
        let mut all = Vec::with_capacity(ids.len());
        for id in ids {
            all.extend(self.get(id as u64).await?);
        }
        Ok(all)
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
                "Only who has an account here starts conversations.",
            )
            .into());
        }
        let _making = self.making.lock().await;
        let made: i64 = sqlx::query_scalar("SELECT count(*) FROM spaces WHERE creator = $1")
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
        )
        .await?;
        self.map.write().await.insert(space, service);
        Ok(space)
    }

    /// Deletes every space whose members have all left, and every space
    /// made more than a day ago and never founded, with everything stored
    /// for it. One that fails is left to the next sweep, and holds up none of
    /// the others. What goes by its age stays unless the clock is `sure`.
    pub async fn sweep(&self, sure: bool) -> Result<(), ServerError> {
        let aside = self.set_aside.lock().expect("set aside lock").clone();
        for space in aside {
            // Repaired since.
            self.set_aside
                .lock()
                .expect("set aside lock")
                .remove(&space);
            if let Err(e) = self.get(space).await {
                tracing::warn!(error = %e, space, "a conversation is still set aside; trying again in an hour");
            }
        }
        // A space made as the database went away, whose maker never heard of
        // it, is judged here too.
        let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM spaces")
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
            let unfounded = sure && stale.contains(&(space as i64));
            match service.delete_if_unused(unfounded).await {
                Ok(true) => {
                    self.map.write().await.remove(&space);
                }
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(error = %e, space, "deleting an emptied conversation failed; retrying in an hour");
                }
            }
        }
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
