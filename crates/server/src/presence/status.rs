//! Members' statuses in each space, sealed so that this server can't read
//! them, and who appears offline there (decision record 0013).
//!
//! Who appears offline is held in memory beside each space's state, since
//! everything that tells who is connected (presence.rs) asks it.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use moose_crypto::keys::PublicKey;
use moose_log::community::Community;
use moose_log::status::SEALED_BYTES;
use moose_proto::v1::{self as pb, ErrorCode};
use sqlx::PgPool;

use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};
use crate::peer::Served;
use crate::{App, random_bytes, told};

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
    /// Whom members connected to this process were last told are online.
    told: std::sync::Mutex<HashSet<PublicKey>>,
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

/// The sequence of the entry by which `member` joined, as stored.
fn joined_by(state: &Community, member: &PublicKey) -> Option<i64> {
    let member = state.members.get(member)?;
    Some(member.joined_sequence as i64)
}

impl Kept {
    /// As stored for `space`, which isn't served if this can't be read.
    /// Deletes what is left of memberships that `state` doesn't hold, which
    /// ended while a version ran that keeps no statuses.
    pub(crate) async fn load(
        pool: &PgPool,
        space: i64,
        state: Option<&Community>,
    ) -> Result<Self, ServerError> {
        let mut hidden = stored(pool, space).await?;
        if let Some(state) = state {
            let rows: Vec<(Vec<u8>, i64)> =
                sqlx::query_as("SELECT member, joined FROM member_statuses WHERE space = $1")
                    .bind(space)
                    .fetch_all(pool)
                    .await?;
            let left = rows.into_iter().filter(|(member, joined)| {
                let member = PublicKey::from_bytes(member).ok();
                member.and_then(|m| joined_by(state, &m)) != Some(*joined)
            });
            let (members, joined): (Vec<Vec<u8>>, Vec<i64>) = left.unzip();
            if !members.is_empty() {
                // Unless the log went on since, and may have them back.
                let deleted: Vec<Vec<u8>> = sqlx::query_scalar(
                    "DELETE FROM member_statuses WHERE space = $1
                       AND (member, joined) IN (SELECT * FROM unnest($2::bytea[], $3::bigint[]))
                       AND (SELECT max(sequence) FROM governance_log WHERE space = $1) = $4
                     RETURNING member",
                )
                .bind(space)
                .bind(&members)
                .bind(&joined)
                .bind(state.head_sequence as i64)
                .fetch_all(pool)
                .await?;
                for member in deleted {
                    if let Ok(member) = PublicKey::from_bytes(&member) {
                        hidden.remove(&member);
                    }
                }
            }
        }
        Ok(Self::of(hidden))
    }

    fn of(hidden: Hidden) -> Self {
        Self {
            hidden: std::sync::RwLock::new(Some(hidden)),
            turn: tokio::sync::Mutex::default(),
            digest: std::sync::Mutex::default(),
            told: std::sync::Mutex::default(),
        }
    }

    /// Whether `member` appears offline, where this server knows.
    pub(crate) fn hidden(&self, member: &PublicKey) -> Option<bool> {
        match &*self.hidden.read().expect("hidden lock") {
            Some(hidden) => hidden.get(member).copied(),
            None => Some(true),
        }
    }

    /// Runs `send`, which tells that `member` is `online` or no longer,
    /// unless they appear offline (`unknown` says so where nothing is
    /// known): whoever hides them waits, and is told of after. Whoever was
    /// shown online is told of as gone in any case.
    pub(crate) fn tell(
        &self,
        member: &PublicKey,
        online: bool,
        unknown: bool,
        send: impl FnOnce(),
    ) {
        let hidden = self.hidden.read().expect("hidden lock");
        if let Some(hidden) = &*hidden
            && !hidden.get(member).copied().unwrap_or(unknown)
        {
            self.note_told(member, online);
            send();
        } else if !online && self.note_told(member, false) {
            send();
        }
    }

    /// As [`Self::tell`], for a list of who is online: whether to name
    /// `member` in it.
    pub(crate) fn listed(&self, member: &PublicKey, unknown: bool) -> bool {
        let mut listed = false;
        self.tell(member, true, unknown, || listed = true);
        listed
    }

    /// Whether members here held `member` for online until now.
    fn note_told(&self, member: &PublicKey, online: bool) -> bool {
        let mut told = self.told.lock().expect("told lock");
        if online {
            !told.insert(*member)
        } else {
            told.remove(member)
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
        self.note_told(member, false);
    }

    /// `old` goes on as `new`, and stays hidden where they were.
    pub(crate) fn rotated(&self, old: &PublicKey, new: &PublicKey) {
        self.note_told(old, false);
        let was = self.put(old, None);
        self.put(new, was);
    }

    /// Nobody is shown until who appears offline is read again.
    pub(crate) fn unread(&self) {
        *self.hidden.write().expect("hidden lock") = None;
    }

    /// Takes in what is stored for all, read again.
    fn take_in(&self, mut now: Hidden) {
        self.changed();
        let mut hidden = self.hidden.write().expect("hidden lock");
        for (member, was) in hidden.take().unwrap_or_default() {
            if !was {
                now.entry(member).or_insert(false);
            }
        }
        *hidden = Some(now);
    }

    fn changes(&self) -> u64 {
        self.digest.lock().expect("digest lock").0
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
             member || int8send(joined)
                 || (CASE WHEN hidden THEN '\\x01' ELSE '\\x00' END)::bytea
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
    !hiding(app, vec![*identity]).await.is_empty()
}

/// Which of `identities` [`hides`] says yes of, looking through the
/// conversations once, and only for those who aren't in the community.
pub(crate) async fn hiding(app: &App, identities: Vec<PublicKey>) -> HashSet<PublicKey> {
    let (mut hiding, mut left): (HashSet<_>, HashSet<_>) = identities
        .into_iter()
        .partition(|k| crate::presence::said_hidden(app, k));
    let served = async |space: &CommunityService| space.moved_refusal().await.is_none();
    if !left.is_empty() && served(&app.community).await {
        for member in app.community.members_among(&left).await {
            left.remove(&member);
            if app.community.statuses.hidden(&member) == Some(true) {
                hiding.insert(member);
            }
        }
    }
    if left.is_empty() {
        return hiding;
    }
    let mut hidden = HashSet::new();
    for space in app.spaces.all().await {
        let there = space.members_among(&left).await;
        if there.is_empty() || !served(&space).await {
            continue;
        }
        for member in there {
            match space.statuses.hidden(&member) {
                Some(false) => {
                    left.remove(&member);
                    hidden.remove(&member);
                }
                Some(true) => {
                    hidden.insert(member);
                }
                None => {}
            }
        }
    }
    hiding.extend(hidden);
    hiding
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
        let Some(joined) = state.as_ref().and_then(|c| joined_by(c, identity)) else {
            return Err(ApiError::not_a_member().into());
        };
        let mut tx = app.pool.begin().await?;
        space.hold_space(&mut tx).await?;
        sqlx::query(
            "INSERT INTO member_statuses (space, member, joined, hidden) VALUES ($1, $2, $3, true)
             ON CONFLICT (space, member) DO NOTHING",
        )
        .bind(space.space() as i64)
        .bind(identity.as_bytes().as_slice())
        .bind(joined)
        .execute(&mut *tx)
        .await?;
        let hidden: bool = sqlx::query_scalar(
            "SELECT hidden FROM member_statuses WHERE space = $1 AND member = $2",
        )
        .bind(space.space() as i64)
        .bind(identity.as_bytes().as_slice())
        .fetch_one(&mut *tx)
        .await?;
        let late = told_anew(app, space.space(), *identity, false);
        told::commit(&app.pool, tx, late).await?;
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
        let message = format!("Slow down. Try again {}.", moose_log::wait::after(wait));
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
    let Some(joined) = state.as_ref().and_then(|c| joined_by(c, identity)) else {
        return Err(ApiError::not_a_member().into());
    };
    let (id, member) = (space.space() as i64, identity.as_bytes().as_slice());
    let mut tx = app.pool.begin().await?;
    space.hold_space(&mut tx).await?;
    sqlx::query(
        "INSERT INTO member_statuses (space, member, joined, hidden) VALUES ($1, $2, $3, $4)
         ON CONFLICT (space, member) DO NOTHING",
    )
    .bind(id)
    .bind(member)
    .bind(joined)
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
    let late = told_anew(app, space.space(), *identity, changed);
    told::commit(&app.pool, tx, late).await?;
    Ok((kept, changed, s.hidden.unwrap_or(was)))
}

/// Takes in and tells what is stored of `identity` in `space`, whose commit
/// the database gave no answer to: whether they appear offline, and with
/// `sealed` what they say of themselves.
fn told_anew(
    app: &App,
    space: u64,
    identity: PublicKey,
    sealed: bool,
) -> impl Future<Output = ()> + Send + 'static {
    let owner = app.peers.owner();
    async move {
        let Some(app) = owner else { return };
        let here = online(&app, &identity).await;
        heard(&app, space, identity, here).await;
        app.events.status_stored(space, &identity, here);
        if sealed && let Some(space) = loaded(&app, space).await {
            let _turn = space.statuses.turn.lock().await;
            type Said = (Option<Vec<u8>>, Option<Vec<u8>>);
            let row: Result<Option<Said>, _> = sqlx::query_as(
                "SELECT tag, sealed FROM member_statuses WHERE space = $1 AND member = $2",
            )
            .bind(space.space() as i64)
            .bind(identity.as_bytes().as_slice())
            .fetch_optional(&app.pool)
            .await;
            match row {
                Ok(Some((tag, sealed))) => {
                    let row = pb::StatusRow {
                        member: identity.to_vec(),
                        tag: tag.unwrap_or_default(),
                        sealed: sealed.unwrap_or_default(),
                    };
                    let event = pb::StatusChanged { row: Some(row) };
                    space.announce(pb::event::Event::StatusChanged(event)).await;
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "reading a member's status to tell the others failed; they read it when they next connect");
                }
            }
        }
    }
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
    let told = hidden && space.statuses.note_told(identity, false);
    if (here && before != hidden) || told {
        tell(space, identity, !hidden).await;
        // Closed meanwhile, which may have been told before this was.
        if !hidden && !online(app, identity).await {
            tell(space, identity, false).await;
        }
    }
}

async fn online(app: &App, identity: &PublicKey) -> bool {
    crate::bus::is_connected(app, identity).await
}

async fn tell(space: &CommunityService, identity: &PublicKey, online: bool) {
    space.statuses.note_told(identity, online);
    let event = crate::presence::event(*identity, online);
    space.announce_here(event).await;
}

/// Sends what another process sent to those connected here too. Whom it
/// shows them online is noted, and isn't shown them once hidden here, which
/// that process may have to hear of yet.
pub(crate) async fn pass_on(app: &App, out: std::sync::Arc<crate::Outgoing>) {
    if let Some(pb::event::Event::Presence(p)) = &out.event.event
        && let Ok(identity) = PublicKey::from_bytes(&p.identity)
        && let Some(space) = loaded(app, out.space).await
    {
        if !p.online {
            space.statuses.note_told(&identity, false);
        } else if !space.statuses.listed(&identity, false) {
            return;
        }
    }
    app.events.send_here(out);
}

/// Another process stored `identity`'s in `space`, where they were `here`:
/// told to the members connected to this one. Whoever they held for online
/// goes offline once hidden, though that process didn't find them here yet;
/// nothing is told of anyone else, who would show that they hide.
pub(crate) async fn heard(app: &App, space: u64, identity: PublicKey, here: bool) {
    let Some(space) = loaded(app, space).await else {
        return;
    };
    let _turn = space.statuses.turn.lock().await;
    let was = match space.statuses.hidden(&identity) {
        Some(hidden) => hidden,
        None => hides(app, &identity).await,
    };
    let hidden: Result<Option<bool>, _> =
        sqlx::query_scalar("SELECT hidden FROM member_statuses WHERE space = $1 AND member = $2")
            .bind(space.space() as i64)
            .bind(identity.as_bytes().as_slice())
            .fetch_optional(&app.pool)
            .await;
    match hidden {
        Ok(hidden) => {
            space.statuses.put(&identity, hidden);
            let told = hidden == Some(true) && space.statuses.note_told(&identity, false);
            if let Some(hidden) = hidden
                && ((here && was != hidden) || told)
            {
                tell(&space, &identity, !hidden).await;
            }
        }
        Err(e) => {
            unread(&space, &e.into());
            if space.statuses.note_told(&identity, false) || here {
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
    match stored(pool, space.space() as i64).await {
        Ok(now) => space.statuses.take_in(now),
        Err(e) => {
            space.statuses.changed();
            unread(space, &e);
        }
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
/// The connections here end, so nobody is held for online any more.
pub(crate) async fn read_all_again(app: &App) {
    let mut all = vec![Served::Community(&app.community)];
    all.extend(app.spaces.all().await.into_iter().map(Served::Space));
    for space in &all {
        space.statuses.told.lock().expect("told lock").clear();
    }
    let changes: Vec<u64> = all.iter().map(|s| s.statuses.changes()).collect();
    let mut stored = match all_stored(&app.pool, &all).await {
        Ok(stored) => stored,
        Err(e) => {
            for space in &all {
                space.statuses.changed();
                space.statuses.unread();
            }
            tracing::warn!(error = %e, "reading who appears offline failed; nobody is shown online until it is read");
            return;
        }
    };
    for (space, changes) in all.iter().zip(changes) {
        let turn = space.statuses.turn.lock().await;
        if space.statuses.changes() == changes {
            let now = stored.remove(&(space.space() as i64));
            space.statuses.take_in(now.unwrap_or_default());
        } else {
            // Something was stored meanwhile, perhaps after the reading.
            drop(turn);
            read_again(&app.pool, space).await;
        }
    }
}

/// [`stored`] of each of `spaces` that has any, in one query.
async fn all_stored(
    pool: &PgPool,
    spaces: &[Served<'_>],
) -> Result<HashMap<i64, Hidden>, sqlx::Error> {
    let ids: Vec<i64> = spaces.iter().map(|s| s.space() as i64).collect();
    let rows: Vec<(i64, Vec<u8>, bool)> =
        sqlx::query_as("SELECT space, member, hidden FROM member_statuses WHERE space = ANY($1)")
            .bind(&ids)
            .fetch_all(pool)
            .await?;
    let mut all: HashMap<i64, Hidden> = HashMap::new();
    for (space, member, hidden) in rows {
        if let Ok(member) = PublicKey::from_bytes(&member) {
            all.entry(space).or_default().insert(member, hidden);
        }
    }
    Ok(all)
}

/// Deletes what is left of conversations that are gone, which a version
/// that keeps no statuses deleted.
pub(crate) async fn sweep(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM member_statuses m
         WHERE space <> 0 AND NOT EXISTS (SELECT 1 FROM spaces s WHERE s.id = m.space)",
    )
    .execute(pool)
    .await?;
    Ok(())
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
        move |c: &Community| {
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
    joined: Vec<i64>,
    pub(crate) hidden: Vec<bool>,
    pub(crate) tags: Vec<Option<Vec<u8>>>,
    pub(crate) sealed: Vec<Option<Vec<u8>>>,
}

impl Columns {
    /// Adds what is stored of `rows` in a copy whose log says `state`.
    pub(crate) fn add(&mut self, state: &Community, rows: Vec<pb::PeerStatus>) {
        for status in rows {
            let Some(row) = status.row else { continue };
            let member = PublicKey::from_bytes(&row.member).ok();
            let Some(joined) = member.and_then(|m| joined_by(state, &m)) else {
                continue;
            };
            let whole = row.tag.len() == 8 && row.sealed.len() == SEALED_BYTES;
            self.members.push(row.member);
            self.joined.push(joined);
            self.hidden.push(status.hidden);
            self.tags.push(whole.then_some(row.tag));
            self.sealed.push(whole.then_some(row.sealed));
        }
    }
}

/// Stores `all` that a hub gave as all that is said of statuses in the copy
/// `space`.
pub(crate) async fn replace(
    tx: &mut sqlx::PgConnection,
    space: u64,
    all: &Columns,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM member_statuses WHERE space = $1")
        .bind(space as i64)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO member_statuses (space, member, joined, hidden, tag, sealed)
         SELECT $1, * FROM
           unnest($2::bytea[], $3::bigint[], $4::boolean[], $5::bytea[], $6::bytea[])
         ON CONFLICT (space, member) DO NOTHING",
    )
    .bind(space as i64)
    .bind(&all.members)
    .bind(&all.joined)
    .bind(&all.hidden)
    .bind(&all.tags)
    .bind(&all.sealed)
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
        let [shown, unknown] =
            [(); 2].map(|()| moose_crypto::keys::SigningKey::generate().public());
        let kept = Kept::of(HashMap::from([(shown, false)]));
        let told = |member| kept.listed(member, false);
        assert!(told(&shown) && told(&unknown));
        kept.unread();
        for member in [&shown, &unknown] {
            kept.note_shown(member);
            assert_eq!(kept.hidden(member), Some(true));
            assert!(!told(member));
        }
    }
}
