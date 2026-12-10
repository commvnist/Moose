//! Conversations hosted beside the community: each is a space, a signed
//! log of its own kept by a [`CommunityService`] keyed by the space's id.
//! Space 0 is the community and lives in [`crate::App::community`]; this
//! registry holds every other space.

use std::collections::HashMap;
use std::sync::Arc;

use comvoip_core::keys::PublicKey;
use comvoip_proto::v1::{self as pb, ErrorCode};
use sqlx::PgPool;
use tokio::sync::{RwLock, broadcast};

use crate::Outgoing;
use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};

/// Spaces one home account may have made and not yet emptied.
pub const MAX_SPACES_PER_CREATOR: i64 = 500;
/// How long a space made but never founded is kept.
const UNFOUNDED_HOURS: i32 = 24;

pub struct Spaces {
    pool: PgPool,
    events: broadcast::Sender<Arc<Outgoing>>,
    map: RwLock<HashMap<u64, Arc<CommunityService>>>,
}

fn kind_of(stored: i16) -> Option<pb::SpaceKind> {
    pb::SpaceKind::try_from(i32::from(stored))
        .ok()
        .filter(|k| *k != pb::SpaceKind::Community)
}

impl Spaces {
    /// Replays every stored space.
    pub async fn load(
        pool: PgPool,
        events: broadcast::Sender<Arc<Outgoing>>,
    ) -> Result<Self, ServerError> {
        let rows: Vec<(i64, Vec<u8>, i16)> =
            sqlx::query_as("SELECT id, creator, kind FROM spaces ORDER BY id")
                .fetch_all(&pool)
                .await?;
        let mut map = HashMap::new();
        for (id, creator, kind) in rows {
            let space = id as u64;
            let creator = PublicKey::from_bytes(&creator)
                .map_err(|_| ServerError::Corrupt(format!("space {space} has a bad creator")))?;
            let kind = kind_of(kind)
                .ok_or_else(|| ServerError::Corrupt(format!("space {space} has a bad kind")))?;
            let service = CommunityService::load_space(
                pool.clone(),
                events.clone(),
                space,
                Some((creator, kind)),
            )
            .await?;
            map.insert(space, Arc::new(service));
        }
        Ok(Self {
            pool,
            events,
            map: RwLock::new(map),
        })
    }

    pub async fn get(&self, space: u64) -> Option<Arc<CommunityService>> {
        self.map.read().await.get(&space).cloned()
    }

    /// Every space now.
    pub async fn all(&self) -> Vec<Arc<CommunityService>> {
        self.map.read().await.values().cloned().collect()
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
        let mut map = self.map.write().await;
        let made: i64 = sqlx::query_scalar("SELECT count(*) FROM spaces WHERE creator = $1")
            .bind(key)
            .fetch_one(&self.pool)
            .await
            .map_err(ServerError::from)?;
        if made >= MAX_SPACES_PER_CREATOR {
            return Err(ApiError::new(
                ErrorCode::RateLimited,
                "You've started as many conversations as this server keeps. Leave some you no longer use, then try again.",
            )
            .into());
        }
        // A random id: a conversation's number says nothing of how many
        // others this server hosts. Positive, as stored.
        let space = loop {
            let id = u64::from_be_bytes(crate::random_bytes::<8>()) >> 1;
            if id != 0 && !map.contains_key(&id) {
                break id;
            }
        };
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
        )
        .await?;
        map.insert(space, Arc::new(service));
        Ok(space)
    }

    /// Deletes every space whose members have all left, and every space
    /// made more than a day ago and never founded, with everything stored
    /// for it.
    pub async fn sweep(&self) -> Result<(), ServerError> {
        let stale: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM spaces WHERE created_at < now() - make_interval(hours => $1)",
        )
        .bind(UNFOUNDED_HOURS)
        .fetch_all(&self.pool)
        .await?;
        let mut map = self.map.write().await;
        let mut gone = Vec::new();
        for (&space, service) in map.iter() {
            let unfounded = !service.is_founded().await && stale.contains(&(space as i64));
            if unfounded || (service.is_founded().await && service.is_empty().await) {
                gone.push(space);
            }
        }
        for space in gone {
            let mut tx = self.pool.begin().await?;
            for delete in [
                "DELETE FROM messages WHERE space = $1",
                "DELETE FROM groups WHERE space = $1",
                "DELETE FROM key_packages WHERE space = $1",
                "DELETE FROM attestations WHERE space = $1",
                "DELETE FROM member_presence WHERE space = $1",
                "DELETE FROM ban_prefixes WHERE space = $1",
                "DELETE FROM governance_log WHERE space = $1",
            ] {
                sqlx::query(delete)
                    .bind(space as i64)
                    .execute(&mut *tx)
                    .await?;
            }
            sqlx::query("DELETE FROM spaces WHERE id = $1")
                .bind(space as i64)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            map.remove(&space);
        }
        Ok(())
    }
}
