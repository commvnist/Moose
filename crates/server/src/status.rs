//! Members' statuses in each space, sealed so that this server can't read
//! them, and who appears offline there (decision record 0013).
//!
//! Who appears offline is held in memory beside each space's state, since
//! everything that tells who is connected (presence.rs) asks it.

use std::collections::HashMap;
use std::time::Instant;

use moose_core::keys::PublicKey;
use moose_core::status::SEALED_BYTES;
use moose_proto::v1::{self as pb, ErrorCode};
use sqlx::PgPool;

use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};
use crate::peer::Served;
use crate::{App, random_bytes};

/// Rows in one page, and tags one request may name.
pub(crate) const PAGE: usize = 500;
/// Statuses a member may set in a space: at once, and a second after that.
pub(crate) const SET_BURST: f64 = 10.0;
pub(crate) const SET_PER_SECOND: f64 = 0.1;

/// What a space keeps in memory of its members' statuses.
pub(crate) struct Kept {
    /// Whether each member that this server knows it of appears offline.
    /// One stored as shown, or only said to be on this process, is `false`.
    /// `None` when it couldn't be read again: then nobody is shown.
    hidden: std::sync::RwLock<Option<HashMap<PublicKey, bool>>>,
    /// Held while one is stored, or read again, and told to the members.
    turn: tokio::sync::Mutex<()>,
    /// What `PeerHead.statuses` says, until something changes, and how
    /// often something did.
    digest: std::sync::Mutex<(u64, Option<Vec<u8>>)>,
}

type Hidden = HashMap<PublicKey, bool>;

async fn stored(pool: &PgPool, space: i64) -> Result<Hidden, ServerError> {
    let rows: Vec<(Vec<u8>, bool)> =
        sqlx::query_as("SELECT member, hidden FROM member_statuses WHERE space = $1")
            .bind(space)
            .fetch_all(pool)
            .await?;
    let rows = rows.iter();
    Ok(rows
        .filter_map(|(member, hidden)| Some((PublicKey::from_bytes(member).ok()?, *hidden)))
        .collect())
}

impl Kept {
    /// As stored for `space`, which isn't served if this can't be read.
    pub(crate) async fn load(pool: &PgPool, space: i64) -> Result<Self, ServerError> {
        Ok(Self {
            hidden: std::sync::RwLock::new(Some(stored(pool, space).await?)),
            turn: tokio::sync::Mutex::default(),
            digest: std::sync::Mutex::default(),
        })
    }

    /// Whether `member` appears offline, where this server knows.
    pub(crate) fn hidden(&self, member: &PublicKey) -> Option<bool> {
        match &*self.hidden.read().expect("hidden lock") {
            Some(hidden) => hidden.get(member).copied(),
            None => Some(true),
        }
    }

    /// Runs `send` unless `member` appears offline (`unknown` says so where
    /// nothing is known): whoever hides them waits, and is told of after.
    pub(crate) fn unless_hidden(&self, member: &PublicKey, unknown: bool, send: impl FnOnce()) {
        let hidden = self.hidden.read().expect("hidden lock");
        if let Some(hidden) = &*hidden
            && !hidden.get(member).copied().unwrap_or(unknown)
        {
            send();
        }
    }

    /// Notes that `member`'s app said they don't appear offline, or had the
    /// time to say otherwise, where nothing is known.
    pub(crate) fn note_shown(&self, member: &PublicKey) {
        if let Some(hidden) = &mut *self.hidden.write().expect("hidden lock") {
            hidden.entry(*member).or_insert(false);
        }
    }

    fn put(&self, member: &PublicKey, now: Option<bool>) -> Option<bool> {
        self.changed();
        let mut hidden = self.hidden.write().expect("hidden lock");
        let hidden = hidden.as_mut()?;
        match now {
            Some(now) => hidden.insert(*member, now),
            None => hidden.remove(member),
        }
    }

    /// `member` is out, and what is stored of them deleted.
    pub(crate) fn removed(&self, member: &PublicKey) {
        self.put(member, None);
    }

    /// `old` goes on as `new`, and stays hidden where they were.
    pub(crate) fn rotated(&self, old: &PublicKey, new: &PublicKey) {
        let was = self.put(old, None);
        self.put(new, was);
    }

    /// Nobody is shown until who appears offline is read again.
    pub(crate) fn unread(&self) {
        *self.hidden.write().expect("hidden lock") = None;
    }

    fn changed(&self) {
        let mut digest = self.digest.lock().expect("digest lock");
        *digest = (digest.0 + 1, None);
    }

    /// What differs once any row of `space` does, for the servers that keep
    /// copies of it.
    pub(crate) async fn digest(&self, pool: &PgPool, space: u64) -> Result<Vec<u8>, sqlx::Error> {
        let (changes, known) = self.digest.lock().expect("digest lock").clone();
        if let Some(known) = known {
            return Ok(known);
        }
        let read = digest(pool, space).await?;
        let mut digest = self.digest.lock().expect("digest lock");
        if digest.0 == changes {
            digest.1 = Some(read.clone());
        }
        Ok(read)
    }
}

/// [`Kept::digest`], of what is stored here for `space`; empty for nothing.
pub(crate) async fn digest(pool: &PgPool, space: u64) -> Result<Vec<u8>, sqlx::Error> {
    let digest: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT sha256(string_agg(
             member || (CASE WHEN hidden THEN '\\x01' ELSE '\\x00' END)::bytea
                 || coalesce(tag, ''::bytea), ''::bytea ORDER BY member))
         FROM member_statuses WHERE space = $1",
    )
    .bind(space as i64)
    .fetch_one(pool)
    .await?;
    Ok(digest.unwrap_or_default())
}

/// The spaces hosted here, not copies of others', that `identity` is a
/// member of.
pub(crate) async fn hosted<'a>(app: &'a App, identity: &PublicKey) -> Vec<Served<'a>> {
    let mut all = vec![Served::Community(&app.community)];
    all.extend(app.spaces.all().await.into_iter().map(Served::Space));
    let mut hosted = Vec::new();
    for space in all {
        if space.is_member(identity).await && space.moved_refusal().await.is_none() {
            hosted.push(space);
        }
    }
    hosted
}

/// Whether `identity` appears offline in a space that knows nothing of it:
/// as its app said signing in, else as in the community, else as in every
/// conversation here that knows. One conversation alone hides them from
/// someone they blocked.
pub(crate) async fn hides(app: &App, identity: &PublicKey) -> bool {
    if crate::presence::said_hidden(app, identity) {
        return true;
    }
    let mut hidden = false;
    for space in hosted(app, identity).await {
        match space.statuses.hidden(identity) {
            here if space.space() == 0 => return here == Some(true),
            Some(false) => return false,
            Some(true) => hidden = true,
            None => {}
        }
    }
    hidden
}

/// Whether `identity`, who opens `space`, appears offline there. Where
/// nothing is known and they do elsewhere, that is stored here too.
pub(crate) async fn opened(app: &App, space: &CommunityService, identity: &PublicKey) -> bool {
    if !space.is_member(identity).await {
        return false;
    }
    if let Some(hidden) = space.statuses.hidden(identity) {
        return hidden;
    }
    if !hides(app, identity).await {
        return false;
    }
    hide(app, space, identity).await.unwrap_or_else(|e| {
        tracing::warn!(cause = %told(&e), space = space.space(), "that a member appears offline couldn't be stored; their app says it again");
        true
    })
}

fn told(e: &Failure) -> String {
    match e {
        Failure::Refused(e) => e.message.clone(),
        Failure::Server(e) => e.to_string(),
    }
}

/// Stores that `identity` appears offline in `space`, which knew nothing of
/// it and has told nobody that they are here; answers with what is stored
/// there now, which another process may have been first with.
pub(crate) async fn hide(
    app: &App,
    space: &CommunityService,
    identity: &PublicKey,
) -> Result<bool, Failure> {
    let _turn = space.statuses.turn.lock().await;
    let hidden = {
        let _gate = space.write_gate().await?;
        let state = space.held_state().await;
        if !state.as_ref().is_some_and(|c| c.is_member(identity)) {
            return Err(ApiError::not_a_member().into());
        }
        let mut tx = app.pool.begin().await?;
        space.hold_space(&mut tx).await?;
        sqlx::query(
            "INSERT INTO member_statuses (space, member, hidden) VALUES ($1, $2, true)
             ON CONFLICT (space, member) DO NOTHING",
        )
        .bind(space.space() as i64)
        .bind(identity.as_bytes().as_slice())
        .execute(&mut *tx)
        .await?;
        let hidden: bool = sqlx::query_scalar(
            "SELECT hidden FROM member_statuses WHERE space = $1 AND member = $2",
        )
        .bind(space.space() as i64)
        .bind(identity.as_bytes().as_slice())
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        hidden
    };
    space.statuses.put(identity, Some(hidden));
    app.events.status_stored(space.space(), identity, false);
    Ok(hidden)
}

/// Whether `s` says something, and seals it in the one size there is.
pub(crate) fn well_formed(s: &pb::SetStatus) -> bool {
    let whole = |sealed: &Vec<u8>| sealed.is_empty() || sealed.len() == SEALED_BYTES;
    s.sealed.as_ref().map_or(s.hidden.is_some(), whole)
}

/// Answers `SetStatus`: a member's own, in `space`.
pub(crate) async fn set(
    app: &App,
    space: &CommunityService,
    identity: &PublicKey,
    s: pb::SetStatus,
) -> Result<pb::StatusKept, Failure> {
    if !well_formed(&s) {
        return Err(ApiError::malformed().into());
    }
    if !space.is_member(identity).await {
        return Err(ApiError::not_a_member().into());
    }
    if let Err(wait) = app
        .statuses
        .take(&(space.space(), *identity), Instant::now())
    {
        let message = format!("Slow down. Try again {}.", moose_core::wait::after(wait));
        return Err(ApiError::new(ErrorCode::RateLimited, message).into());
    }
    let _turn = space.statuses.turn.lock().await;
    let unknown = match space.statuses.hidden(identity) {
        Some(hidden) => hidden,
        None => hides(app, identity).await,
    };
    let (kept, changed, hidden) = store(app, space, identity, &s, unknown).await?;
    let id = identity.to_vec();
    let event = changed.then(|| {
        pb::event::Event::StatusChanged(pb::StatusChanged {
            row: Some(pb::StatusRow {
                member: id,
                tag: kept.tag.clone(),
                sealed: s.sealed.unwrap_or_default(),
            }),
        })
    });
    // Whoever hides is gone before what they changed is told, and whoever
    // comes back is there only after: nobody sees them with the one before.
    if hidden {
        turned(app, space, identity, unknown, hidden).await;
    }
    if let Some(event) = event {
        space.announce(event).await;
    }
    if !hidden {
        turned(app, space, identity, unknown, hidden).await;
    }
    Ok(kept)
}

/// Stores what `s` changes, and answers with whether the sealed part did,
/// and whether the member appears offline from now.
async fn store(
    app: &App,
    space: &CommunityService,
    identity: &PublicKey,
    s: &pb::SetStatus,
    unknown: bool,
) -> Result<(pb::StatusKept, bool, bool), Failure> {
    let _gate = space.write_gate().await?;
    // Held until it is stored, so a removal, which deletes it, can't land
    // between the check and the insert.
    let state = space.held_state().await;
    if !state.as_ref().is_some_and(|c| c.is_member(identity)) {
        return Err(ApiError::not_a_member().into());
    }
    let (id, member) = (space.space() as i64, identity.as_bytes().as_slice());
    let mut tx = app.pool.begin().await?;
    space.hold_space(&mut tx).await?;
    sqlx::query(
        "INSERT INTO member_statuses (space, member, hidden) VALUES ($1, $2, $3)
         ON CONFLICT (space, member) DO NOTHING",
    )
    .bind(id)
    .bind(member)
    .bind(unknown)
    .execute(&mut *tx)
    .await?;
    let (sealed, tag, was): (Option<Vec<u8>>, Option<Vec<u8>>, bool) = sqlx::query_as(
        "SELECT sealed, tag, hidden FROM member_statuses
         WHERE space = $1 AND member = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(member)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(hidden) = s.hidden {
        sqlx::query("UPDATE member_statuses SET hidden = $3 WHERE space = $1 AND member = $2")
            .bind(id)
            .bind(member)
            .bind(hidden)
            .execute(&mut *tx)
            .await?;
    }
    let there = tag.unwrap_or_default();
    let (kept, changed) = match &s.sealed {
        None => (pb::StatusKept::default(), false),
        Some(_) if there != s.replaces => {
            let kept = pb::StatusKept {
                taken: false,
                tag: there,
                sealed: sealed.unwrap_or_default(),
            };
            (kept, false)
        }
        Some(new) => {
            let tag = (!new.is_empty()).then(|| random_bytes::<8>().to_vec());
            sqlx::query(
                "UPDATE member_statuses SET sealed = $3, tag = $4 WHERE space = $1 AND member = $2",
            )
            .bind(id)
            .bind(member)
            .bind(tag.is_some().then_some(new))
            .bind(&tag)
            .execute(&mut *tx)
            .await?;
            let changed = tag.is_some() || !there.is_empty();
            let kept = pb::StatusKept {
                taken: true,
                tag: tag.unwrap_or_default(),
                sealed: Vec::new(),
            };
            (kept, changed)
        }
    };
    tx.commit().await?;
    Ok((kept, changed, s.hidden.unwrap_or(was)))
}

/// Takes in that `identity` appears offline in `space` or doesn't, and
/// tells its members where they saw something else, `was` where nothing
/// was known, here and on the other processes. Its turn is held.
async fn turned(
    app: &App,
    space: &CommunityService,
    identity: &PublicKey,
    was: bool,
    hidden: bool,
) {
    let before = space.statuses.put(identity, Some(hidden)).unwrap_or(was);
    // Asked once it is taken in: who is let on to be here from now on is
    // held back by it, and who was before hears that they went.
    let here = online(app, identity).await;
    app.events.status_stored(space.space(), identity, here);
    if here && before != hidden {
        tell(space, identity, !hidden).await;
        // Closed meanwhile, which may have been told before this was.
        if !hidden && !online(app, identity).await {
            tell(space, identity, false).await;
        }
    }
}

async fn online(app: &App, identity: &PublicKey) -> bool {
    crate::bus::connected(app).await.contains(identity)
}

async fn tell(space: &CommunityService, identity: &PublicKey, online: bool) {
    let event = crate::presence::event(*identity, online);
    space.announce_here(event).await;
}

/// Another process stored `identity`'s in `space`, where they were `here`:
/// told to the members connected to this one.
pub(crate) async fn heard(app: &App, space: u64, identity: PublicKey, here: bool) {
    let Some(space) = loaded(app, space).await else {
        return;
    };
    let was = hides(app, &identity).await;
    let _turn = space.statuses.turn.lock().await;
    let hidden: Result<Option<bool>, _> =
        sqlx::query_scalar("SELECT hidden FROM member_statuses WHERE space = $1 AND member = $2")
            .bind(space.space() as i64)
            .bind(identity.as_bytes().as_slice())
            .fetch_optional(&app.pool)
            .await;
    match hidden {
        Ok(hidden) => {
            let before = space.statuses.put(&identity, hidden);
            if let Some(hidden) = hidden
                && here
                && before.unwrap_or(was) != hidden
            {
                tell(&space, &identity, !hidden).await;
            }
        }
        Err(e) => {
            unread(&space, &e.into());
            if here {
                tell(&space, &identity, false).await;
            }
        }
    }
}

fn unread(space: &CommunityService, e: &ServerError) {
    tracing::warn!(error = %e, space = space.space(), "reading who appears offline failed; nobody is shown online there until it is read");
    space.statuses.unread();
}

async fn loaded(app: &App, space: u64) -> Option<Served<'_>> {
    if space == 0 {
        return Some(Served::Community(&app.community));
    }
    app.spaces.loaded(space).await.map(Served::Space)
}

/// Reads again who appears offline in `space`.
pub(crate) async fn read_again(pool: &PgPool, space: &CommunityService) {
    let _turn = space.statuses.turn.lock().await;
    let read = stored(pool, space.space() as i64).await;
    space.statuses.changed();
    match read {
        Ok(mut now) => {
            let mut hidden = space.statuses.hidden.write().expect("hidden lock");
            for (member, was) in hidden.take().unwrap_or_default() {
                if !was {
                    now.entry(member).or_insert(false);
                }
            }
            *hidden = Some(now);
        }
        Err(e) => unread(space, &e),
    }
}

/// [`read_again`] where it couldn't be read before.
pub(crate) async fn settle(app: &App, space: &CommunityService) {
    let unread = space.statuses.hidden.read().expect("hidden lock").is_none();
    if unread {
        read_again(&app.pool, space).await;
    }
}

/// [`read_again`] for `space` as another process copied it.
pub(crate) async fn heard_all(app: &App, space: u64) {
    if let Some(space) = loaded(app, space).await {
        read_again(&app.pool, &space).await;
    }
}

/// Reads again who appears offline in every space here: what other
/// processes stored may have been missed.
pub(crate) async fn read_all_again(app: &App) {
    read_again(&app.pool, &app.community).await;
    for space in app.spaces.all().await {
        read_again(&app.pool, &space).await;
    }
}

/// A member, the tag of what is stored of them, and that, but where the
/// asker holds it.
pub(crate) type Row = (Vec<u8>, Vec<u8>, Option<Vec<u8>>);

/// Answers `GetStatuses`: the statuses of the members in the range asked
/// for, but those the asker holds.
pub(crate) async fn page(
    app: &App,
    space: &CommunityService,
    identity: &PublicKey,
    g: pb::GetStatuses,
) -> Result<pb::Statuses, Failure> {
    if g.have.len() > PAGE {
        return Err(ApiError::malformed().into());
    }
    if !space.is_member(identity).await {
        return Err(ApiError::not_a_member().into());
    }
    let mut rows: Vec<Row> = sqlx::query_as(
        "SELECT member, tag, CASE WHEN tag = ANY($4) THEN NULL ELSE sealed END
         FROM member_statuses
         WHERE space = $1 AND member > $2 AND (length($3) = 0 OR member <= $3)
           AND sealed IS NOT NULL
         ORDER BY member LIMIT $5",
    )
    .bind(space.space() as i64)
    .bind(&g.after)
    .bind(&g.through)
    .bind(&g.have)
    .bind(PAGE as i64 + 1)
    .fetch_all(&app.pool)
    .await?;
    let more = rows.len() > PAGE;
    rows.truncate(PAGE);
    let through = rows.last().filter(|_| more).map(|r| r.0.clone());
    let members = |rows: Vec<Row>| {
        move |c: &moose_core::community::Community| {
            let member = |k: &[u8]| PublicKey::from_bytes(k).is_ok_and(|k| c.is_member(&k));
            let rows = rows.into_iter().filter(|r| member(&r.0));
            rows.collect::<Vec<_>>()
        }
    };
    let rows = space.inspect(members(rows)).await.unwrap_or_default();
    Ok(but_held(rows, &g.have, through.unwrap_or_default()))
}

/// `rows` for one who holds those tagged as `have` says.
pub(crate) fn but_held(rows: Vec<Row>, have: &[Vec<u8>], through: Vec<u8>) -> pb::Statuses {
    let mut kept = vec![0u8; have.len().div_ceil(8)];
    let there: std::collections::HashSet<&[u8]> = rows
        .iter()
        .filter(|r| r.2.is_none())
        .map(|r| r.1.as_slice())
        .collect();
    for (i, tag) in have.iter().enumerate() {
        if there.contains(tag.as_slice()) {
            kept[i / 8] |= 1 << (i % 8);
        }
    }
    let rows = rows.into_iter().filter_map(|(member, tag, sealed)| {
        Some(pb::StatusRow {
            member,
            tag,
            sealed: sealed?,
        })
    });
    pb::Statuses {
        rows: rows.collect(),
        kept,
        through,
    }
}

/// The rows of `space` after `after`, for a server that keeps a copy.
pub(crate) async fn peer_page(
    pool: &PgPool,
    space: u64,
    after: &[u8],
) -> Result<pb::PeerStatuses, sqlx::Error> {
    type Held = (Vec<u8>, bool, Option<Vec<u8>>, Option<Vec<u8>>);
    let mut rows: Vec<Held> = sqlx::query_as(
        "SELECT member, hidden, tag, sealed FROM member_statuses
         WHERE space = $1 AND member > $2 ORDER BY member LIMIT $3",
    )
    .bind(space as i64)
    .bind(after)
    .bind(PAGE as i64 + 1)
    .fetch_all(pool)
    .await?;
    let more = rows.len() > PAGE;
    rows.truncate(PAGE);
    let status = |(member, hidden, tag, sealed): Held| pb::PeerStatus {
        row: Some(pb::StatusRow {
            member,
            tag: tag.unwrap_or_default(),
            sealed: sealed.unwrap_or_default(),
        }),
        hidden,
    };
    Ok(pb::PeerStatuses {
        statuses: rows.into_iter().map(status).collect(),
        more,
    })
}

/// What a copy stores of its members' statuses, a row across.
#[derive(Default)]
pub(crate) struct Columns {
    pub(crate) members: Vec<Vec<u8>>,
    pub(crate) hidden: Vec<bool>,
    pub(crate) tags: Vec<Option<Vec<u8>>>,
    pub(crate) sealed: Vec<Option<Vec<u8>>>,
}

/// What is stored of `rows` in a copy whose log says `state`.
pub(crate) fn columns(
    state: &moose_core::community::Community,
    rows: Vec<pb::PeerStatus>,
) -> Columns {
    let mut all = Columns::default();
    for status in rows {
        let Some(row) = status.row else { continue };
        if !PublicKey::from_bytes(&row.member).is_ok_and(|m| state.is_member(&m)) {
            continue;
        }
        let whole = row.tag.len() == 8 && row.sealed.len() == SEALED_BYTES;
        all.members.push(row.member);
        all.hidden.push(status.hidden);
        all.tags.push(whole.then_some(row.tag));
        all.sealed.push(whole.then_some(row.sealed));
    }
    all
}

/// Stores `rows`, as its hub gave them, as all that is said of statuses in
/// the copy `space`, whose log says `state`.
pub(crate) async fn replace(
    tx: &mut sqlx::PgConnection,
    space: u64,
    state: &moose_core::community::Community,
    rows: Vec<pb::PeerStatus>,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM member_statuses WHERE space = $1")
        .bind(space as i64)
        .execute(&mut *tx)
        .await?;
    let Columns {
        members,
        hidden,
        tags,
        sealed,
    } = columns(state, rows);
    sqlx::query(
        "INSERT INTO member_statuses (space, member, hidden, tag, sealed)
         SELECT $1, * FROM unnest($2::bytea[], $3::boolean[], $4::bytea[], $5::bytea[])
         ON CONFLICT (space, member) DO NOTHING",
    )
    .bind(space as i64)
    .bind(&members)
    .bind(&hidden)
    .bind(&tags)
    .bind(&sealed)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Also a member of whom it was known that they don't hide: they may
    /// since.
    #[test]
    fn nobody_is_shown_while_who_appears_offline_cant_be_read() {
        let [shown, unknown] = [(); 2].map(|()| moose_core::keys::SigningKey::generate().public());
        let kept = Kept {
            hidden: std::sync::RwLock::new(Some(HashMap::from([(shown, false)]))),
            turn: tokio::sync::Mutex::default(),
            digest: std::sync::Mutex::default(),
        };
        let told = |member| {
            let mut told = false;
            kept.unless_hidden(member, false, || told = true);
            told
        };
        assert!(told(&shown) && told(&unknown));
        kept.unread();
        for member in [&shown, &unknown] {
            kept.note_shown(member);
            assert_eq!(kept.hidden(member), Some(true));
            assert!(!told(member));
        }
    }
}
