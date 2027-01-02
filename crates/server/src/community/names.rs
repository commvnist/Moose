//! The sealed names beside the log: of channels, categories and tags, topics,
//! and the reasons of bans, removals and time-outs. Entries, which every
//! member gets, hold their hashes alone ([`moose_log::community::hashed`]);
//! here is who is given the names.
//!
//! A name comes with the entry that sets it, or is given back after the server
//! was put back to an older state. It goes as soon as the log has another in
//! its place. Whoever comes to see a channel asks for its names: an app knows
//! from the log which it lacks.

use std::collections::{BTreeMap, BTreeSet};

use moose_crypto::keys::PublicKey;
use moose_log::community::hashed::{Brought, fits};
use moose_log::community::{Community, Hash, Id, decode_entry, hashed};
use moose_log::names::hash_of;
use moose_proto::v1::{self as pb, ErrorCode, Signed};
use sqlx::PgConnection;

use super::{CommunityService, Failure, PendingAppend, not_founded};
use crate::Outgoing;
use crate::error::{ApiError, ServerError};

/// The most asked for or given in one request.
const AT_ONCE: usize = 200;

/// Hashes the log holds, by what they belong to.
pub(super) type Lacking = BTreeSet<(Id, Hash)>;

/// What stands in `c` of the hashes of names.
fn standing(c: &Community) -> Lacking {
    let places = c.named_places();
    places
        .flat_map(|place| {
            let hashes = c.hashes_at(place).into_iter();
            hashes.map(move |(_, hash)| (place, hash))
        })
        .collect()
}

fn check_count(count: usize) -> Result<(), ApiError> {
    match count {
        0 => Err(ApiError::malformed()),
        n if n > AT_ONCE => Err(ApiError::new(
            ErrorCode::TooLarge,
            "That is too much at once.",
        )),
        _ => Ok(()),
    }
}

/// What the names that `entry` sets belong to.
pub(super) fn place_of(entry: &Signed) -> Option<Id> {
    let entry = decode_entry(&entry.body)?;
    Some(hashed::hashes_of(&entry.change?, entry.sequence)?.0)
}

/// The names that `entry` holds the hashes of, of those in `names`.
pub(super) fn names_of(entry: &Signed, names: &[pb::SealedName]) -> Vec<Vec<u8>> {
    let entry = decode_entry(&entry.body);
    let hashes = entry.and_then(|e| hashed::hashes_of(&e.change?, e.sequence));
    let Some((place, hashes)) = hashes else {
        return Vec::new();
    };
    let holds = |sealed: &[u8]| {
        let hash = hash_of(sealed);
        let mut of = hashes.iter().filter(|(_, h)| *h == hash);
        of.any(|(field, _)| fits(*field, sealed))
    };
    let names = names.iter().filter(|n| n.place == place);
    let held: BTreeSet<&Vec<u8>> = names.map(|n| &n.sealed).filter(|s| holds(s)).collect();
    held.into_iter().cloned().collect()
}

impl CommunityService {
    /// Works out anew which names of `c` this server lacks.
    pub(super) async fn look_for_lacking(&self, c: &Community) -> Result<(), ServerError> {
        let mut lacking = standing(c);
        let rows: Vec<(i64, Vec<u8>)> =
            sqlx::query_as("SELECT place, hash FROM log_names WHERE space = $1")
                .bind(self.sql_space())
                .fetch_all(&self.pool)
                .await?;
        for (place, hash) in rows {
            if let Ok(hash) = Hash::try_from(hash.as_slice()) {
                lacking.remove(&(place as Id, hash));
            }
        }
        *self.lacking.lock().expect("lacking lock") = lacking;
        Ok(())
    }

    /// Stores what `append` brought, and deletes what it replaced.
    pub(super) async fn store_names(
        &self,
        tx: &mut PgConnection,
        append: &PendingAppend<'_>,
    ) -> Result<(), sqlx::Error> {
        let stands = standing(append.next);
        let gone = standing(append.before);
        let gone: Vec<_> = gone.difference(&stands).collect();
        if !gone.is_empty() {
            let places: Vec<i64> = gone.iter().map(|(place, _)| *place as i64).collect();
            let hashes: Vec<Vec<u8>> = gone.iter().map(|(_, hash)| hash.to_vec()).collect();
            sqlx::query(
                "DELETE FROM log_names USING unnest($2::bigint[], $3::bytea[]) AS gone (place, hash)
                 WHERE space = $1 AND log_names.place = gone.place AND log_names.hash = gone.hash",
            )
            .bind(self.sql_space())
            .bind(places)
            .bind(hashes)
            .execute(&mut *tx)
            .await?;
        }
        let Some(place) = append.place() else {
            return Ok(());
        };
        for Brought { hash, sealed } in append.names {
            if stands.contains(&(place, *hash)) {
                self.store_name(&mut *tx, place, hash, sealed).await?;
            }
        }
        Ok(())
    }

    async fn store_name(
        &self,
        tx: &mut PgConnection,
        place: Id,
        hash: &Hash,
        sealed: &[u8],
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO log_names (space, hash, place, sealed) VALUES ($1, $2, $3, $4)
             ON CONFLICT DO NOTHING",
        )
        .bind(self.sql_space())
        .bind(&hash[..])
        .bind(place as i64)
        .bind(sealed)
        .execute(tx)
        .await?;
        Ok(())
    }

    /// Notes that `append` is stored; returns what it holds the hashes of and
    /// nobody brought.
    pub(super) fn names_stored(&self, append: &PendingAppend<'_>) -> Vec<Hash> {
        let stands = standing(append.next);
        let before = standing(append.before);
        let mut lacking = self.lacking.lock().expect("lacking lock");
        lacking.retain(|held| stands.contains(held));
        let brought = |hash: &Hash| append.names.iter().any(|b| b.hash == *hash);
        for held @ (_, hash) in &stands {
            if brought(hash) {
                lacking.remove(held);
            }
        }
        let new = stands.difference(&before).filter(|(_, h)| !brought(h));
        let new: Vec<_> = new.copied().collect();
        lacking.extend(new.iter().copied());
        new.into_iter().map(|(_, hash)| hash).collect()
    }

    /// Tells of an entry just stored: the names that came with it go to
    /// whoever may see them in `next`, and what it lacks is asked of those.
    pub(super) fn tell_entry(
        &self,
        entry: &Signed,
        both: [&Community; 2],
        place: Option<Id>,
        names: &[Brought],
        lacks: &[Hash],
    ) {
        let [before, next] = both;
        let event = pb::event::Event::EntryAppended(entry.clone());
        let Some(place) = place.filter(|_| !names.is_empty() || !lacks.is_empty()) else {
            self.events
                .send(Outgoing::to_members(self.space, [before, next], event));
            return;
        };
        let all = before.members.keys().chain(next.members.keys());
        let (see, others): (BTreeSet<_>, BTreeSet<_>) =
            all.partition(|who| next.may_read_names(who, place));
        let sealed = names.iter().map(|b| (place, b.sealed.clone()));
        let named = pb::Event {
            event: Some(event.clone()),
            names: hashed::placed(sealed),
        };
        if !others.is_empty() {
            self.events
                .send(Outgoing::to_these(self.space, others, event));
        }
        if !see.is_empty() {
            self.events
                .send(Outgoing::with_names(self.space, see.clone(), named));
        }
        if !lacks.is_empty() && !see.is_empty() {
            let hashes = lacks.iter().map(|hash| hash.to_vec()).collect();
            let event = pb::event::Event::NamesLacked(pb::NamesLacked { hashes });
            self.events.send(Outgoing::to_these(self.space, see, event));
        }
    }

    /// What this server lacks of the names that `member` may see, for their
    /// app to give.
    pub async fn names_lacked(&self, member: &PublicKey) -> Vec<Vec<u8>> {
        let guard = self.state.read().await;
        let Some(c) = guard.as_ref().filter(|c| c.is_member(member)) else {
            return Vec::new();
        };
        let lacking = self.lacking.lock().expect("lacking lock").clone();
        let may: BTreeMap<Id, bool> = lacking
            .iter()
            .map(|(place, _)| *place)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|place| (place, c.may_read_names(member, place)))
            .collect();
        let lacking = lacking.iter().filter(|(place, _)| may[place]);
        lacking.map(|(_, hash)| hash.to_vec()).collect()
    }

    /// The names with these hashes that `reader` may see now.
    pub async fn names(
        &self,
        reader: &PublicKey,
        hashes: &[Vec<u8>],
    ) -> Result<pb::Names, Failure> {
        check_count(hashes.len())?;
        // Held until the names are read, so that they are those of this state.
        let guard = self.state.read().await;
        let c = guard.as_ref().ok_or_else(not_founded)?;
        if !c.is_member(reader) {
            return Err(ApiError::not_a_member().into());
        }
        let names = self.visible(c, reader, hashes).await?;
        Ok(pb::Names { names })
    }

    /// The names that `entries` hold the hashes of and `reader` may see now.
    pub(super) async fn names_beside(
        &self,
        reader: &PublicKey,
        entries: &[Signed],
    ) -> Result<Vec<pb::SealedName>, ServerError> {
        let entries = entries.iter().filter_map(|e| decode_entry(&e.body));
        let hashes = entries.filter_map(|e| hashed::hashes_of(&e.change?, e.sequence));
        let hashes: Vec<Vec<u8>> = hashes
            .flat_map(|(_, hashes)| hashes)
            .map(|(_, hash)| hash.to_vec())
            .collect();
        let guard = self.state.read().await;
        match guard.as_ref().filter(|c| c.is_member(reader)) {
            Some(c) if !hashes.is_empty() => self.visible(c, reader, &hashes).await,
            _ => Ok(Vec::new()),
        }
    }

    async fn visible(
        &self,
        c: &Community,
        reader: &PublicKey,
        hashes: &[Vec<u8>],
    ) -> Result<Vec<pb::SealedName>, ServerError> {
        let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT place, sealed FROM log_names WHERE space = $1 AND hash = ANY($2)
             ORDER BY place, hash",
        )
        .bind(self.sql_space())
        .bind(hashes)
        .fetch_all(&self.pool)
        .await?;
        let mut may = BTreeMap::new();
        let rows = rows
            .into_iter()
            .map(|(place, sealed)| (place as Id, sealed));
        let seen = rows.filter(|(place, _)| {
            *may.entry(*place)
                .or_insert_with(|| c.may_read_names(reader, *place))
        });
        Ok(hashed::placed(seen))
    }

    /// Takes the names that `giver` has of those lacking here, and gives them
    /// to whoever may see them.
    pub async fn give_names(
        &self,
        giver: &PublicKey,
        names: &[pb::SealedName],
    ) -> Result<(), Failure> {
        check_count(names.len())?;
        let guard = self.write_state().await;
        let c = guard.as_ref().ok_or_else(not_founded)?;
        if !c.is_member(giver) {
            return Err(ApiError::not_a_member().into());
        }
        let mut taken: BTreeMap<Id, Vec<Brought>> = BTreeMap::new();
        {
            let lacking = self.lacking.lock().expect("lacking lock");
            for name in names {
                let hash = hash_of(&name.sealed);
                let hashes = c.hashes_at(name.place);
                let mut of = hashes.iter().filter(|(_, h)| *h == hash);
                let sealed = name.sealed.clone();
                if lacking.contains(&(name.place, hash))
                    && of.any(|(field, _)| fits(*field, &sealed))
                    && c.may_read_names(giver, name.place)
                {
                    let taken = taken.entry(name.place).or_default();
                    taken.push(Brought { hash, sealed });
                }
            }
        }
        if taken.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        self.hold_space(&mut tx).await?;
        for (place, names) in &taken {
            for Brought { hash, sealed } in names {
                self.store_name(&mut tx, *place, hash, sealed)
                    .await
                    .map_err(ServerError::from)?;
            }
        }
        // Where no answer comes, they count as lacking: given again, they are
        // there already.
        tx.commit().await.map_err(ServerError::from)?;
        for (place, names) in taken {
            let mut lacking = self.lacking.lock().expect("lacking lock");
            for Brought { hash, .. } in &names {
                lacking.remove(&(place, *hash));
            }
            drop(lacking);
            let members = c.members.keys();
            let see = members.filter(|who| c.may_read_names(who, place));
            let names = names.into_iter().map(|b| (place, b.sealed));
            let event = pb::Event {
                event: None,
                names: hashed::placed(names),
            };
            self.events.send(Outgoing::with_names(
                self.space,
                see.copied().collect(),
                event,
            ));
        }
        Ok(())
    }
}
