//! Getting an account back through trusted friends, at the account's home
//! (docs/adr/0014-getting-back-in-through-friends.md): it keeps what the
//! friends' apps and a new device need, passes sealed shares between them,
//! and has everybody wait while the account's devices can stop it. It can
//! open none of it, and the friends' apps don't rely on its waits.

use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::{self, ConnectInfo, Request};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_identity::account::RecoveryOrder;
use moose_identity::helpers::{self, HelperSet, PASSED_BYTES, Slot};
use moose_proto::v1::ErrorCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};

use crate::App;
use crate::account::{
    Failure, bearer_hash, check_name, check_order, commit_telling, decode_b64, lock_account,
    network_hash, signed_in, signin,
};
use crate::community;
use crate::error::ServerError;
use crate::gateway::{client_ip, now_seconds};
use crate::json::Json;
use crate::push::Kind;

/// How long the account's devices have to stop a request after the first
/// friend's yes, and to undo what a session alone had dropped.
const WAIT_DAYS: i32 = 7;
/// How long a request can be answered, and one that was ended is known as
/// that.
const REQUEST_DAYS: i32 = 30;
/// How long one that no friend said yes to is kept, unless put again.
const UNANSWERED_HOURS: i32 = 48;
/// How far ahead of this server's clock a request may say it was made: the
/// device takes the time from this server.
const AHEAD_SECONDS: i64 = 60;
/// Of those nobody answered, how many an account has at once, one site's and
/// one wide network's.
const UNANSWERED: i64 = 50;
const UNANSWERED_OF_SITE: i64 = 5;
const UNANSWERED_OF_WIDE: i64 = 10;
/// Requests kept as ended.
const ENDED_KEPT: i64 = 20;
/// Requests that wait to be looked at (`Inbox`).
const INBOX: usize = 1000;
/// How long each has at least, so that the work one makes shows as little as
/// can be in what everybody else waits for.
const TURN: Duration = Duration::from_millis(10);

fn bytes<const N: usize>(text: &str) -> Result<[u8; N], Failure> {
    decode_b64(text)?
        .try_into()
        .map_err(|_| Failure::bad_request("A field has the wrong length."))
}

fn hash(secret: &[u8; 32]) -> Vec<u8> {
    Sha256::digest(secret).to_vec()
}

// -- What the account's own devices do ----------------------------------------

/// One helper of `PUT /v1/account/helpers`, base64url: `helpers::Slot`.
#[derive(Deserialize, Serialize, Debug)]
pub struct SlotPut {
    pub token: String,
    pub answer_hash: String,
    pub answer: String,
    pub share: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct SetPut {
    pub set: String,
    pub slots: Vec<SlotPut>,
    pub boxes: String,
    /// The recovery key's order (`RecoveryOrder::Helpers`).
    pub order: String,
}

/// The set that `body` holds, and how many of it must agree.
pub(crate) fn set_of(body: &SetPut) -> Result<(HelperSet, usize), Failure> {
    let slots = body.slots.iter().map(|slot| {
        Ok(Slot {
            token_hash: bytes(&slot.token)?,
            answer_hash: bytes(&slot.answer_hash)?,
            answer: decode_b64(&slot.answer)?,
            share: decode_b64(&slot.share)?,
        })
    });
    let set = HelperSet {
        id: bytes(&body.set)?,
        slots: slots.collect::<Result<_, Failure>>()?,
        boxes: decode_b64(&body.boxes)?,
    };
    let needed = helpers::majority(set.slots.len()).filter(|_| set.is_whole());
    Ok((set, needed.ok_or_else(Failure::malformed)?))
}

/// `PUT /v1/account/helpers`: this set takes the place of any other, by the
/// recovery key's order. Requests under way end.
pub async fn put(
    extract::State(app): extract::State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<SetPut>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let (set, needed) = set_of(&body)?;
    let session = bearer_hash(&headers)?;
    let mut tx = begin(&app.pool).await?;
    lock_account(&mut tx, &name, &headers).await?;
    let order = RecoveryOrder::Helpers(&set.digest());
    check_order(&app, &mut tx, &name, order, &body.order, &session).await?;
    forget(&mut tx, &name).await?;
    sqlx::query(
        "INSERT INTO helper_sets
             (name, set_id, needed, boxes, identity_key, recovery_key, address)
         SELECT name, $2, $3, $4, identity_key, recovery_key, address
         FROM home_accounts JOIN identities USING (identity_key) WHERE name = $1",
    )
    .bind(&name)
    .bind(set.id.as_slice())
    .bind(needed as i16)
    .bind(&set.boxes)
    .execute(&mut *tx)
    .await?;
    for (at, slot) in set.slots.iter().enumerate() {
        sqlx::query(
            "INSERT INTO helper_slots (name, slot, token_hash, answer_hash, answer, share)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(&name)
        .bind(at as i16)
        .bind(slot.token_hash.as_slice())
        .bind(slot.answer_hash.as_slice())
        .bind(&slot.answer)
        .bind(&slot.share)
        .execute(&mut *tx)
        .await?;
    }
    note(&mut tx, &name, CHANGED, &session).await?;
    commit_telling(&app, tx, &name, Kind::Friends, &session).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/account/helpers`, times in Unix seconds.
#[derive(Deserialize, Serialize, Debug, Default, PartialEq)]
pub struct Helpers {
    /// The set there is, or none.
    pub set: Option<String>,
    pub needed: i16,
    /// The slots still in it, each with when it goes.
    pub slots: Vec<(i16, Option<i64>)>,
    /// When all of it goes.
    pub drops_at: Option<i64>,
    /// When the soonest request that a friend said yes to is given the
    /// account, unless it is stopped.
    pub gives_at: Option<i64>,
    /// Whose shares a device was given with which it can have the recovery
    /// key there is.
    pub given: Vec<GivenBy>,
}

#[derive(Deserialize, Serialize, Debug, PartialEq)]
pub struct GivenBy {
    /// The set of then, which may be gone.
    pub set: String,
    pub slots: Vec<i16>,
}

pub async fn get(
    extract::State(app): extract::State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<Helpers>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let mut tx = begin(&app.pool).await?;
    let set = settled(&mut tx, &name).await?;
    let gives_at: Option<i64> = sqlx::query_scalar(
        "SELECT extract(epoch FROM min(waits_from) + make_interval(days => $2))::bigint
         FROM helper_requests WHERE name = $1 AND state = 'waiting'",
    )
    .bind(&name)
    .bind(WAIT_DAYS)
    .fetch_one(&mut *tx)
    .await?;
    let given: Vec<(Vec<u8>, Vec<i16>)> =
        sqlx::query_as("SELECT set_id, slots FROM helper_given WHERE name = $1 ORDER BY request")
            .bind(&name)
            .fetch_all(&mut *tx)
            .await?;
    let given = given
        .into_iter()
        .map(|(set, slots)| GivenBy {
            set: B64.encode(set),
            slots,
        })
        .collect();
    let Some(set) = set else {
        tx.commit().await?;
        return Ok(Json(Helpers {
            gives_at,
            given,
            ..Helpers::default()
        }));
    };
    let drops_at: Option<i64> = sqlx::query_scalar(
        "SELECT extract(epoch FROM drops_at)::bigint FROM helper_sets WHERE name = $1",
    )
    .bind(&name)
    .fetch_one(&mut *tx)
    .await?;
    let slots = sqlx::query_as(
        "SELECT slot, extract(epoch FROM drops_at)::bigint FROM helper_slots
         WHERE name = $1 ORDER BY slot",
    )
    .bind(&name)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(Helpers {
        set: Some(B64.encode(set.id)),
        needed: set.needed,
        slots,
        drops_at,
        gives_at,
        given,
    }))
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Drop {
    /// The set it is about, so that nothing is dropped of a newer one.
    pub set: String,
    /// One helper, or all of them.
    #[serde(default)]
    pub slot: Option<u8>,
    /// The recovery key's order (`RecoveryOrder::DropHelpers`): at once.
    #[serde(default)]
    pub order: Option<String>,
}

/// `POST /v1/account/helpers/drop`: at once by the recovery key's order, and
/// in 7 days by a session alone, as whoever has one could be a thief who
/// wants the person's way back gone.
pub async fn drop(
    extract::State(app): extract::State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Drop>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let id: helpers::SetId = bytes(&body.set)?;
    let session = bearer_hash(&headers)?;
    let mut tx = begin(&app.pool).await?;
    lock_account(&mut tx, &name, &headers).await?;
    if settled(&mut tx, &name)
        .await?
        .is_none_or(|set| set.id != id)
    {
        return Err(gone("Your friends were chosen anew meanwhile."));
    }
    if let Some(order) = &body.order {
        let digest = helpers::drop_digest(&id, body.slot);
        let asked = RecoveryOrder::DropHelpers(&digest);
        check_order(&app, &mut tx, &name, asked, order, &session).await?;
    }
    let days = if body.order.is_some() { 0 } else { WAIT_DAYS };
    // One on its way out goes no later than it would have.
    let changed = match body.slot {
        Some(slot) => {
            sqlx::query(
                "UPDATE helper_slots
                 SET drops_at = LEAST(drops_at, now() + make_interval(days => $2))
                 WHERE name = $1 AND slot = $3",
            )
            .bind(&name)
            .bind(days)
            .bind(i16::from(slot))
            .execute(&mut *tx)
            .await?
        }
        None => {
            sqlx::query(
                "UPDATE helper_sets
                 SET drops_at = LEAST(drops_at, now() + make_interval(days => $2))
                 WHERE name = $1",
            )
            .bind(&name)
            .bind(days)
            .execute(&mut *tx)
            .await?
        }
    };
    if changed.rows_affected() > 0 {
        settled(&mut tx, &name).await?;
        note(&mut tx, &name, CHANGED, &session).await?;
    }
    commit_telling(&app, tx, &name, Kind::Friends, &session).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/account/helpers/undo`: what a session had dropped stays.
pub async fn undo(
    extract::State(app): extract::State<Arc<App>>,
    headers: HeaderMap,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let mut tx = begin(&app.pool).await?;
    lock_account(&mut tx, &name, &headers).await?;
    settled(&mut tx, &name).await?;
    for undone in [
        "UPDATE helper_sets SET drops_at = NULL WHERE name = $1",
        "UPDATE helper_slots SET drops_at = NULL WHERE name = $1",
    ] {
        sqlx::query(undone).bind(&name).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/account/helpers/stop`: "Not me". A session is enough, as this
/// gives nothing away. What was handed out before stays handed out, and the
/// notice of it (`GIVEN`).
pub async fn stop(
    extract::State(app): extract::State<Arc<App>>,
    headers: HeaderMap,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let mut tx = begin(&app.pool).await?;
    lock_account(&mut tx, &name, &headers).await?;
    end_requests(&mut tx, &name).await?;
    let session = bearer_hash(&headers)?;
    commit_telling(&app, tx, &name, Kind::Friends, &session).await?;
    Ok(StatusCode::NO_CONTENT)
}

// -- What a new device does ---------------------------------------------------

#[derive(Deserialize, Serialize, Debug)]
pub struct Ask {
    pub name: String,
    /// 32 bytes that nobody else has.
    pub token: String,
    /// The device's one-time key, to which the shares are sealed.
    pub key: String,
    /// When it first asked (Unix seconds): the home may have had to forget
    /// the request since.
    pub asked: i64,
}

/// What came of a request. Until a friend said yes to it, it depends on the
/// request's own words alone: `ended` where it says it was made too long ago,
/// and else nothing. So it is the same for a name nobody has, an account
/// without helpers and one with some.
#[derive(Deserialize, Serialize, Debug, Default, PartialEq)]
pub struct Asked {
    /// Stopped, over, or somebody signed in: it can't go on.
    pub ended: bool,
    /// How many said yes.
    pub yes: i64,
    /// How many must, once one did.
    pub needed: Option<i16>,
    /// When the shares may be passed on, once one did (Unix seconds).
    pub ready_at: Option<i64>,
    /// Once enough shares were passed on.
    pub given: Option<Given>,
}

impl Asked {
    fn over() -> Self {
        Asked {
            ended: true,
            ..Asked::default()
        }
    }
}

#[derive(Deserialize, Serialize, Debug, PartialEq)]
pub struct Given {
    pub set: String,
    /// By slot, each sealed to the request's key.
    pub shares: Vec<(i16, String)>,
    pub boxes: String,
}

/// `POST /v1/helpers/ask`: a new device asks for the account `name`, and asks
/// again, with the same words, for what came of it. Nothing is done here that
/// depends on the name before a friend said yes to the request: it goes to
/// the `Inbox`, whoever it is for.
pub async fn ask(
    extract::State(app): extract::State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Ask>,
) -> Result<Json<Asked>, Failure> {
    limit(&app, peer, &headers)?;
    let name = check_name(&body.name)?;
    let id = helpers::request_id(&bytes(&body.token)?);
    let key: [u8; 32] = bytes(&body.key)?;
    let now = now_seconds() as i64;
    if body.asked <= now - i64::from(REQUEST_DAYS) * 24 * 3600 {
        return Ok(Json(Asked::over()));
    }
    // By its id alone, which is of the device's secret.
    let told: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM helper_requests
                        WHERE id = $1 AND name = $2 AND state <> 'asked')",
    )
    .bind(id.as_slice())
    .bind(&name)
    .fetch_one(&app.pool)
    .await?;
    if told {
        let mut tx = begin(&app.pool).await?;
        let set = settled(&mut tx, &name).await?;
        let answer = said(&mut tx, &name, &id, set.as_ref()).await?;
        tx.commit().await?;
        return Ok(Json(answer));
    }
    // Its code is made of the time as the device says it, so that isn't
    // corrected. One from the future could be put again after it was stopped.
    if body.asked > now + AHEAD_SECONDS {
        return Err(Failure::bad_request(
            "This request's time is ahead of the server's clock. Press “Stop asking” if you see it, then ask again.",
        ));
    }
    app.helper_inbox.put(Arrived {
        name,
        id,
        key,
        asked: body.asked,
        ip: client_ip(app.config.behind_proxy, peer, &headers),
    });
    Ok(Json(Asked::default()))
}

/// What came of a request that a friend said yes to.
async fn said(
    tx: &mut PgConnection,
    name: &str,
    id: &[u8; 32],
    set: Option<&Set>,
) -> Result<Asked, Failure> {
    let state = state_of(tx, name, id).await?;
    let (given, set) = match (state, set) {
        (Some(State::Waiting), Some(set)) => (false, set),
        (Some(State::Given), Some(set)) => (true, set),
        (Some(State::Ended), _) => return Ok(Asked::over()),
        _ => return Ok(Asked::default()),
    };
    let answers: Vec<(i16, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT slot, passed FROM helper_answers WHERE name = $1 AND request = $2 ORDER BY slot",
    )
    .bind(name)
    .bind(id.as_slice())
    .fetch_all(&mut *tx)
    .await?;
    let yes = answers.len() as i64;
    let shares: Vec<(i16, String)> = answers
        .into_iter()
        .filter_map(|(slot, passed)| Some((slot, B64.encode(passed?))))
        .collect();
    let given = if given && shares.len() >= set.needed as usize {
        let boxes: Vec<u8> = sqlx::query_scalar("SELECT boxes FROM helper_sets WHERE name = $1")
            .bind(name)
            .fetch_one(&mut *tx)
            .await?;
        Some(Given {
            set: B64.encode(set.id),
            shares,
            boxes: B64.encode(boxes),
        })
    } else {
        None
    };
    Ok(Asked {
        ended: false,
        yes,
        needed: Some(set.needed),
        ready_at: Some(ready(tx, name, id).await?.1),
        given,
    })
}

/// A request as it came, for a name that may be nobody's.
struct Arrived {
    name: String,
    id: [u8; 32],
    key: [u8; 32],
    asked: i64,
    ip: IpAddr,
}

/// Requests that nobody looked at yet, for all names alike: `ask` answers
/// without them, so its time tells nothing of an account. In memory, as a
/// device asks again anyway.
#[derive(Default)]
pub struct Inbox {
    arrived: Mutex<VecDeque<Arrived>>,
    came: tokio::sync::Notify,
    /// Put here, and dealt with.
    counts: (AtomicU64, AtomicU64),
}

impl Inbox {
    /// One too many goes.
    fn put(&self, request: Arrived) {
        let mut arrived = self.arrived.lock().unwrap_or_else(PoisonError::into_inner);
        if arrived.len() < INBOX {
            arrived.push_back(request);
            self.counts.0.fetch_add(1, Ordering::Relaxed);
            self.came.notify_one();
        }
    }

    async fn next(&self) -> Arrived {
        loop {
            let came = self.came.notified();
            let next = self
                .arrived
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front();
            if let Some(next) = next {
                return next;
            }
            came.await;
        }
    }

    /// Whether everything that came was looked at.
    pub fn is_done(&self) -> bool {
        self.counts.1.load(Ordering::Relaxed) >= self.counts.0.load(Ordering::Relaxed)
    }
}

/// Takes the requests of the `Inbox` one after the other, each in a turn of
/// its own, so that a crowd of them has one connection to the database, and
/// that for a part of the time.
pub async fn take_requests(app: Arc<App>) {
    loop {
        let request = app.helper_inbox.next().await;
        let turn = tokio::time::Instant::now() + TURN;
        if let Err(e) = keep(&app, &request).await {
            tracing::warn!(error = ?e, "keeping a request for an account failed; its device asks again");
        }
        app.helper_inbox.counts.1.fetch_add(1, Ordering::Relaxed);
        tokio::time::sleep_until(turn).await;
    }
}

/// Keeps a request until a friend looks for it, if the account has helpers
/// and it wasn't made before they were the ones it is for. One that is kept
/// already is the newest again.
async fn keep(app: &App, request: &Arrived) -> Result<(), Failure> {
    let Arrived { name, id, .. } = request;
    let mut tx = begin(&app.pool).await?;
    // Somebody busy with one account doesn't keep the others waiting.
    sqlx::query("SET LOCAL lock_timeout = '1s'")
        .execute(&mut *tx)
        .await?;
    let set = settled(&mut tx, name).await?;
    let known = sqlx::query(
        "UPDATE helper_requests SET put_at = now()
         WHERE name = $1 AND id = $2 AND state = 'asked'",
    )
    .bind(name)
    .bind(id.as_slice())
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    let takes: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM helper_sets
                        WHERE name = $1 AND floor(extract(epoch FROM asks_from)) <= $3)
            AND NOT EXISTS (SELECT 1 FROM helper_requests WHERE name = $1 AND id = $2)",
    )
    .bind(name)
    .bind(id.as_slice())
    .bind(request.asked)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(set) = set.filter(|_| takes && !known) {
        let site = format!("helpers {}", community::site(request.ip));
        let wide = format!("helpers {}", community::wide(request.ip));
        let (site, wide) = (
            network_hash(app, name, &site),
            network_hash(app, name, &wide),
        );
        make_room(&mut tx, name, &site, &wide).await?;
        sqlx::query(
            "INSERT INTO helper_requests (name, id, set_id, key, site, wide, asked_at)
             VALUES ($1, $2, $3, $4, $5, $6, to_timestamp($7))",
        )
        .bind(name)
        .bind(id.as_slice())
        .bind(set.id.as_slice())
        .bind(request.key.as_slice())
        .bind(site)
        .bind(wide)
        .bind(request.asked as f64)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Has room for one more request nobody answered, in its site, in its wide
/// network and in all. Who holds the most of the places gives one up: the
/// oldest of the site with the most in the wide network with the most, the
/// new one counted. So a crowd from a few networks takes the places of its
/// own. A device whose request goes puts it back.
async fn make_room(
    tx: &mut PgConnection,
    name: &str,
    site: &[u8],
    wide: &[u8],
) -> Result<(), Failure> {
    for (within, most) in [
        ("site = $2", UNANSWERED_OF_SITE),
        ("wide = $3", UNANSWERED_OF_WIDE),
        ("TRUE", UNANSWERED),
    ] {
        let one_goes = format!(
            "DELETE FROM helper_requests WHERE name = $1 AND id = (
                 SELECT id FROM (
                     SELECT id, put_at, count(*) OVER () AS held,
                            count(*) OVER (PARTITION BY wide) + (wide = $3)::int AS of_wide,
                            count(*) OVER (PARTITION BY wide, site) + (site = $2)::int AS of_site
                     FROM helper_requests WHERE name = $1 AND state = 'asked' AND {within}
                 ) r
                 WHERE held >= $4 ORDER BY of_wide DESC, of_site DESC, put_at, id LIMIT 1)"
        );
        while sqlx::query(sqlx::AssertSqlSafe(one_goes.clone()))
            .bind(name)
            .bind(site)
            .bind(wide)
            .bind(most)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            > 0
        {}
    }
    Ok(())
}

// -- What a helper's app does -------------------------------------------------

#[derive(Deserialize, Serialize, Debug)]
pub struct Look {
    pub name: String,
    /// `helpers::token`.
    pub token: String,
}

/// What a helper's app finds; nothing for a name nobody has, an account
/// without helpers and someone who is none.
#[derive(Deserialize, Serialize, Debug, Default, PartialEq)]
pub struct Looked {
    pub found: Option<Found>,
}

#[derive(Deserialize, Serialize, Debug, PartialEq)]
pub struct Found {
    pub set: String,
    pub slot: i16,
    /// The key that every answer takes, sealed to the helper.
    pub answer: String,
    pub requests: Vec<Open>,
}

/// A request that can be answered.
#[derive(Deserialize, Serialize, Debug, PartialEq)]
pub struct Open {
    pub id: String,
    pub key: String,
    /// When it was made, by what its device says (Unix seconds).
    pub asked: i64,
}

/// Its id and key, and when it was made.
type OpenRow = (Vec<u8>, Vec<u8>, i64);

/// `POST /v1/helpers/look`
pub async fn look(
    extract::State(app): extract::State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Look>,
) -> Result<Json<Looked>, Failure> {
    limit(&app, peer, &headers)?;
    let name = check_name(&body.name)?;
    let token = hash(&bytes(&body.token)?);
    // By the token alone, and nothing more for who is no helper: how long it
    // takes tells nothing of the account.
    if !is_slot(&app.pool, "token_hash", &name, &token).await? {
        return Ok(Json(Looked::default()));
    }
    let mut tx = begin(&app.pool).await?;
    let set = settled(&mut tx, &name).await?;
    let slot: Option<(i16, Vec<u8>)> =
        sqlx::query_as("SELECT slot, answer FROM helper_slots WHERE name = $1 AND token_hash = $2")
            .bind(&name)
            .bind(&token)
            .fetch_optional(&mut *tx)
            .await?;
    let (Some(set), Some((slot, answer))) = (set, slot) else {
        return Ok(Json(Looked::default()));
    };
    let requests: Vec<OpenRow> = sqlx::query_as(
        "SELECT id, key, extract(epoch FROM asked_at)::bigint FROM helper_requests
         WHERE name = $1 AND set_id = $2 AND state <> 'ended' ORDER BY asked_at DESC, id",
    )
    .bind(&name)
    .bind(set.id.as_slice())
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(Looked {
        found: Some(Found {
            set: B64.encode(set.id),
            slot,
            answer: B64.encode(answer),
            requests: requests
                .into_iter()
                .map(|(id, key, asked)| Open {
                    id: B64.encode(id),
                    key: B64.encode(key),
                    asked,
                })
                .collect(),
        }),
    }))
}

/// Whether `name` has a helper whose `column` is `hash`, by an index on it.
async fn is_slot(
    pool: &PgPool,
    column: &'static str,
    name: &str,
    hash: &[u8],
) -> Result<bool, Failure> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS (SELECT 1 FROM helper_slots WHERE {column} = $1 AND name = $2)"
    )))
    .bind(hash)
    .bind(name)
    .fetch_one(pool)
    .await?)
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Answer {
    pub name: String,
    /// The request's id.
    pub request: String,
    /// The answer key.
    pub answer: String,
    /// The share sealed to the request's key, to pass it on.
    #[serde(default)]
    pub sealed: Option<String>,
}

#[derive(Deserialize, Serialize, Debug, PartialEq)]
pub struct Answered {
    /// When the home gives and passes on shares (Unix seconds).
    pub ready_at: i64,
}

/// The helper who answers, and the request, under the set's lock.
struct Answering {
    name: String,
    slot: i16,
    request: [u8; 32],
    state: State,
    needed: i16,
}

/// Fails with the same words whether the name, the helper or the request
/// isn't there, and as soon for the first two.
async fn answering(
    app: &App,
    body: &Answer,
) -> Result<(Transaction<'static, Postgres>, Answering), Failure> {
    let over = || gone("This request is over.");
    let name = check_name(&body.name)?;
    let request: [u8; 32] = bytes(&body.request)?;
    let answer = hash(&bytes(&body.answer)?);
    if !is_slot(&app.pool, "answer_hash", &name, &answer).await? {
        return Err(over());
    }
    let mut tx = begin(&app.pool).await?;
    let set = settled(&mut tx, &name).await?.ok_or_else(over)?;
    let found: Option<(i16, String)> = sqlx::query_as(
        "SELECT s.slot, r.state FROM helper_slots s JOIN helper_requests r USING (name)
         WHERE s.name = $1 AND s.answer_hash = $2 AND r.id = $3 AND r.set_id = $4
           AND r.state <> 'ended'",
    )
    .bind(&name)
    .bind(&answer)
    .bind(request.as_slice())
    .bind(set.id.as_slice())
    .fetch_optional(&mut *tx)
    .await?;
    let (slot, state) = found.ok_or_else(over)?;
    let of = Answering {
        name,
        slot,
        request,
        state: State::read(&state)?,
        needed: set.needed,
    };
    Ok((tx, of))
}

/// `POST /v1/helpers/yes`: the helper says that the request is the person's.
/// It takes back what they said of another. From the first one on the
/// account's devices are told, and wait. Who passed on their share and took
/// it back can't begin again: they could send something else each time.
pub async fn yes(
    extract::State(app): extract::State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Answer>,
) -> Result<Json<Answered>, Failure> {
    limit(&app, peer, &headers)?;
    let (mut tx, of) = answering(&app, &body).await?;
    let Answering {
        name,
        slot,
        request,
        ..
    } = of;
    let spent: bool = sqlx::query_scalar(
        "SELECT $3 = ANY (passed_by) AND NOT EXISTS (
             SELECT 1 FROM helper_answers WHERE name = $1 AND request = $2 AND slot = $3)
         FROM helper_requests WHERE name = $1 AND id = $2",
    )
    .bind(&name)
    .bind(request.as_slice())
    .bind(slot)
    .fetch_one(&mut *tx)
    .await?;
    if spent {
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            "You helped with this code before and took it back. They need to start again and read you a new code.",
        ));
    }
    sqlx::query("DELETE FROM helper_answers WHERE name = $1 AND slot = $2 AND request <> $3")
        .bind(&name)
        .bind(slot)
        .bind(request.as_slice())
        .execute(&mut *tx)
        .await?;
    let new = sqlx::query(
        "INSERT INTO helper_answers (name, slot, request) VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(&name)
    .bind(slot)
    .bind(request.as_slice())
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    // Once it was given, it's too late to say that it can be stopped.
    let tells = new && of.state != State::Given;
    if tells {
        step(&mut tx, &name, &request, State::Waiting).await?;
    }
    tidy(&mut tx, &name).await?;
    let (_, ready_at) = ready(&mut tx, &name, &request).await?;
    if tells {
        commit_telling(&app, tx, &name, Kind::Friends, &[]).await?;
    } else {
        tx.commit().await?;
    }
    Ok(Json(Answered { ready_at }))
}

/// `POST /v1/helpers/no`: the helper takes their yes back.
pub async fn no(
    extract::State(app): extract::State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Answer>,
) -> Result<StatusCode, Failure> {
    limit(&app, peer, &headers)?;
    let (mut tx, of) = answering(&app, &body).await?;
    sqlx::query("DELETE FROM helper_answers WHERE name = $1 AND slot = $2 AND request = $3")
        .bind(&of.name)
        .bind(of.slot)
        .bind(of.request.as_slice())
        .execute(&mut *tx)
        .await?;
    tidy(&mut tx, &of.name).await?;
    commit_telling(&app, tx, &of.name, Kind::Friends, &[]).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Serialize, Debug, PartialEq)]
pub struct Share {
    /// Sealed to the helper.
    pub share: String,
}

/// `POST /v1/helpers/share`: the helper's own share, to pass it on, once they
/// said yes and the account's devices had their time.
pub async fn share(
    extract::State(app): extract::State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Answer>,
) -> Result<Json<Share>, Failure> {
    limit(&app, peer, &headers)?;
    let (mut tx, of) = answering(&app, &body).await?;
    may_give(&mut tx, &of).await?;
    let share: Vec<u8> =
        sqlx::query_scalar("SELECT share FROM helper_slots WHERE name = $1 AND slot = $2")
            .bind(&of.name)
            .bind(of.slot)
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(Json(Share {
        share: B64.encode(share),
    }))
}

/// `POST /v1/helpers/pass`: the helper's share, sealed to the request's key.
/// The first one counts: another changes nothing, and is answered alike, as
/// the first answer may have been lost.
/// With enough of them it is given, and the account's devices are told before
/// the new device can have any.
pub async fn pass(
    extract::State(app): extract::State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Answer>,
) -> Result<StatusCode, Failure> {
    limit(&app, peer, &headers)?;
    let sealed: [u8; PASSED_BYTES] = bytes(body.sealed.as_deref().unwrap_or_default())?;
    let (mut tx, of) = answering(&app, &body).await?;
    may_give(&mut tx, &of).await?;
    let first = sqlx::query(
        "UPDATE helper_answers SET passed = $3
         WHERE name = $1 AND slot = $2 AND request = $4 AND passed IS NULL",
    )
    .bind(&of.name)
    .bind(of.slot)
    .bind(sealed.as_slice())
    .bind(of.request.as_slice())
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if !first {
        tx.commit().await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    sqlx::query(
        "UPDATE helper_requests SET passed_by = array_append(passed_by, $3)
         WHERE name = $1 AND id = $2",
    )
    .bind(&of.name)
    .bind(of.request.as_slice())
    .bind(of.slot)
    .execute(&mut *tx)
    .await?;
    let slots: Vec<i16> = sqlx::query_scalar(
        "SELECT slot FROM helper_answers
         WHERE name = $1 AND request = $2 AND passed IS NOT NULL ORDER BY slot",
    )
    .bind(&of.name)
    .bind(of.request.as_slice())
    .fetch_all(&mut *tx)
    .await?;
    let given = of.state == State::Waiting && slots.len() >= of.needed as usize;
    if given {
        step(&mut tx, &of.name, &of.request, State::Given).await?;
    }
    if given || of.state == State::Given {
        sqlx::query(
            "INSERT INTO helper_given (name, request, set_id, slots, recovery_key)
             SELECT r.name, r.id, r.set_id, $3, s.recovery_key
             FROM helper_requests r JOIN helper_sets s USING (name)
             WHERE r.name = $1 AND r.id = $2
             ON CONFLICT (name, request) DO UPDATE SET slots = ARRAY(
                 SELECT DISTINCT unnest(helper_given.slots || EXCLUDED.slots) ORDER BY 1)",
        )
        .bind(&of.name)
        .bind(of.request.as_slice())
        .bind(&slots)
        .execute(&mut *tx)
        .await?;
    }
    if given {
        commit_telling(&app, tx, &of.name, Kind::Friends, &[]).await?;
    } else {
        tx.commit().await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Whether the wait of a request with a yes is over, and when.
async fn ready(
    tx: &mut PgConnection,
    name: &str,
    request: &[u8; 32],
) -> Result<(bool, i64), Failure> {
    Ok(sqlx::query_as(
        "SELECT waits_from + make_interval(days => $3) <= now(),
                extract(epoch FROM waits_from + make_interval(days => $3))::bigint
         FROM helper_requests WHERE name = $1 AND id = $2",
    )
    .bind(name)
    .bind(request.as_slice())
    .bind(WAIT_DAYS)
    .fetch_one(tx)
    .await?)
}

async fn may_give(tx: &mut PgConnection, of: &Answering) -> Result<(), Failure> {
    let said: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM helper_answers
                        WHERE name = $1 AND slot = $2 AND request = $3)",
    )
    .bind(&of.name)
    .bind(of.slot)
    .bind(of.request.as_slice())
    .fetch_one(&mut *tx)
    .await?;
    if said && ready(tx, &of.name, &of.request).await?.0 {
        return Ok(());
    }
    Err(Failure::new(
        StatusCode::FORBIDDEN,
        ErrorCode::NotPermitted,
        "It isn't time for that yet.",
    ))
}

// -- What becomes of a request ------------------------------------------------

/// `helper_requests.state`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    /// No friend says that it is the person. The account isn't told, nor its
    /// device that it is kept.
    Asked,
    /// One does: the account's devices are told, and have 7 days to stop it.
    Waiting,
    /// Those are over and enough shares passed on: its device can have them.
    Given,
    /// Kept only for its device to be told.
    Ended,
}

/// Every step there is. A request that ends before a friend said yes is
/// deleted instead, as nothing may be said of it.
const STEPS: [(State, State); 6] = [
    // A friend says yes; the wait begins, and every device is told.
    (State::Asked, State::Waiting),
    // One more friend does: told again, and the wait stays as it is.
    (State::Waiting, State::Waiting),
    // Everybody took their yes back.
    (State::Waiting, State::Asked),
    // Enough shares passed on after the wait; every device is told.
    (State::Waiting, State::Given),
    // Stopped, a sign-in, other friends, other keys, or 30 days went by; and
    // everybody took their yes back after it was given.
    (State::Waiting, State::Ended),
    (State::Given, State::Ended),
];

impl State {
    fn word(self) -> &'static str {
        match self {
            State::Asked => "asked",
            State::Waiting => "waiting",
            State::Given => "given",
            State::Ended => "ended",
        }
    }

    fn read(word: &str) -> Result<State, ServerError> {
        [State::Asked, State::Waiting, State::Given, State::Ended]
            .into_iter()
            .find(|state| state.word() == word)
            .ok_or_else(|| ServerError::Corrupt(format!("a request that is {word}")))
    }
}

/// Whether the person of the account `$1` can be told of what friends are
/// asked for, and stop it: it is the account that the set was made for, whose
/// home this is, and it may be used here. Nothing goes on without this,
/// whatever else happens to an account. That no device is signed in doesn't
/// count: the person may have lost them all, and the friends tell them too.
const HEARD: &str = "EXISTS (
    SELECT 1 FROM helper_sets s JOIN home_accounts a USING (name)
                  JOIN identities i ON i.identity_key = a.identity_key
    WHERE s.name = $1 AND a.suspended_at IS NULL AND s.identity_key = i.identity_key
      AND s.recovery_key = i.recovery_key AND s.address = i.address)";

async fn state_of(
    tx: &mut PgConnection,
    name: &str,
    id: &[u8; 32],
) -> Result<Option<State>, ServerError> {
    let word: Option<String> =
        sqlx::query_scalar("SELECT state FROM helper_requests WHERE name = $1 AND id = $2")
            .bind(name)
            .bind(id.as_slice())
            .fetch_optional(tx)
            .await?;
    word.map(|word| State::read(&word)).transpose()
}

/// Takes a request from the state it is in to `to`, with what the account's
/// devices are told of it: the only place that does either. The caller holds
/// the set's row, and tells the devices to look once this is stored.
async fn step(
    tx: &mut PgConnection,
    name: &str,
    id: &[u8; 32],
    to: State,
) -> Result<(), ServerError> {
    let from = state_of(tx, name, id).await?;
    let refused = || ServerError::Corrupt(format!("a request can't go from {from:?} to {to:?}"));
    if !from.is_some_and(|from| STEPS.contains(&(from, to))) {
        return Err(refused());
    }
    let done = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE helper_requests r SET state = $3,
             waits_from = CASE WHEN $3 <> 'asked' THEN coalesce(waits_from, now()) END,
             put_at = CASE WHEN $3 = 'asked' THEN now() ELSE put_at END
         WHERE name = $1 AND id = $2
           -- Whoever calls this for another reason is mistaken.
           AND ($3 = 'ended' OR set_id = (SELECT set_id FROM helper_sets WHERE name = r.name))
           AND ($3 NOT IN ('waiting', 'given') OR {HEARD})
           AND ($3 <> 'given' OR waits_from + make_interval(days => $4) <= now())"
    )))
    .bind(name)
    .bind(id.as_slice())
    .bind(to.word())
    .bind(WAIT_DAYS)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() != 1 {
        return Err(refused());
    }
    match to {
        State::Waiting => note(tx, name, ASKED, &[]).await?,
        State::Given => note(tx, name, GIVEN, &[]).await?,
        State::Asked => {}
        State::Ended => {
            sqlx::query("DELETE FROM helper_answers WHERE name = $1 AND request = $2")
                .bind(name)
                .bind(id.as_slice())
                .execute(&mut *tx)
                .await?;
        }
    }
    // "Friends were asked" goes with the last request that can be stopped.
    sqlx::query(
        "DELETE FROM account_notices WHERE name = $1 AND kind = $2
           AND NOT EXISTS (SELECT 1 FROM helper_requests WHERE name = $1 AND state = 'waiting')",
    )
    .bind(name)
    .bind(ASKED)
    .execute(tx)
    .await?;
    Ok(())
}

/// The requests of `name` that a friend said yes to and for which `sql` (of
/// `r`) is so.
async fn answered(
    tx: &mut PgConnection,
    name: &str,
    sql: &'static str,
) -> Result<Vec<([u8; 32], State)>, ServerError> {
    let rows: Vec<(Vec<u8>, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, state FROM helper_requests r
         WHERE name = $1 AND state IN ('waiting', 'given') AND {sql} ORDER BY id"
    )))
    .bind(name)
    .fetch_all(tx)
    .await?;
    let read = |(id, state): (Vec<u8>, String)| {
        let id = id
            .try_into()
            .map_err(|_| ServerError::Corrupt("a request's id of another length".into()))?;
        Ok((id, State::read(&state)?))
    };
    rows.into_iter().map(read).collect()
}

/// Has the requests of `name` be what they are by now: over after 30 days,
/// and as if there had been no yes once there is none any more. One that was
/// given stays what the account's devices were told of, and ends.
async fn tidy(tx: &mut PgConnection, name: &str) -> Result<(), ServerError> {
    // `REQUEST_DAYS`
    for (id, _) in answered(tx, name, "asked_at <= now() - interval '30 days'").await? {
        step(tx, name, &id, State::Ended).await?;
    }
    let none = "NOT EXISTS (SELECT 1 FROM helper_answers WHERE name = r.name AND request = r.id)";
    for (id, state) in answered(tx, name, none).await? {
        let to = match state {
            State::Given => State::Ended,
            _ => State::Asked,
        };
        step(tx, name, &id, to).await?;
    }
    sqlx::query(
        "DELETE FROM helper_requests WHERE name = $1 AND state = 'asked'
           AND (put_at < now() - make_interval(hours => $2)
                OR asked_at <= now() - make_interval(days => $3))",
    )
    .bind(name)
    .bind(UNANSWERED_HOURS)
    .bind(REQUEST_DAYS)
    .execute(tx)
    .await?;
    Ok(())
}

/// Ends every request of `name`, whether a friend said yes to it or not:
/// someone who can use the account stopped them, or signed in, or whom they
/// are for changed. From now on only later ones count. The caller holds the
/// account's row.
pub(crate) async fn end_requests(tx: &mut PgConnection, name: &str) -> Result<(), ServerError> {
    // The set's row first, as in `settled`, so that no two wait for each
    // other's.
    sqlx::query("UPDATE helper_sets SET asks_from = clock_timestamp() WHERE name = $1")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    for (id, _) in answered(tx, name, "true").await? {
        step(tx, name, &id, State::Ended).await?;
    }
    sqlx::query(
        "DELETE FROM helper_requests WHERE name = $1 AND (state = 'asked' OR id IN (
             SELECT id FROM helper_requests WHERE name = $1 AND state = 'ended'
             ORDER BY waits_from DESC, id OFFSET $2))",
    )
    .bind(name)
    .bind(ENDED_KEPT)
    .execute(tx)
    .await?;
    Ok(())
}

// -- The set, and what the account is told ---------------------------------------

/// Kinds of `account::AccountNotice`: friends were asked to give the account
/// to a new device, a device was given all it needs for it, and who can give
/// it was changed. The second stands on each device until it answers, or
/// the recovery key is replaced.
const ASKED: &str = "friends";
pub(crate) const GIVEN: &str = "friends-given";
const CHANGED: &str = "friends-changed";

/// Each transaction here begins so. What waits for the account's devices to
/// stop it waits longer where the server didn't run, and that is made up for
/// before anything is taken as due.
pub(crate) async fn begin(pool: &PgPool) -> Result<Transaction<'static, Postgres>, ServerError> {
    signin::alive_now(pool).await?;
    Ok(pool.begin().await?)
}

/// Where this server didn't run for longer than `missed`: 7 days that began
/// before are longer by the time since, as nobody could stop anything.
pub(crate) async fn wait_longer(
    tx: &mut PgConnection,
    missed: Duration,
) -> Result<(), ServerError> {
    let missed = missed.as_secs_f64();
    let off: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM server_alive WHERE now() - at > make_interval(secs => $1))",
    )
    .bind(missed)
    .fetch_one(&mut *tx)
    .await?;
    if !off {
        return Ok(());
    }
    // The sets first, as in `settled`.
    sqlx::query("SELECT 1 FROM helper_sets ORDER BY name FOR UPDATE")
        .execute(&mut *tx)
        .await?;
    for sql in [
        "UPDATE helper_sets SET drops_at = drops_at
             + (now() - GREATEST(at, drops_at - make_interval(days => $1)))
         FROM server_alive WHERE drops_at IS NOT NULL",
        "UPDATE helper_slots SET drops_at = drops_at
             + (now() - GREATEST(at, drops_at - make_interval(days => $1)))
         FROM server_alive WHERE drops_at IS NOT NULL",
    ] {
        sqlx::query(sql).bind(WAIT_DAYS).execute(&mut *tx).await?;
    }
    sqlx::query(
        "UPDATE helper_requests SET waits_from = waits_from + (now() - GREATEST(at, waits_from))
         FROM server_alive WHERE state = 'waiting'",
    )
    .execute(tx)
    .await?;
    Ok(())
}

struct Set {
    id: helpers::SetId,
    needed: i16,
}

/// A database put back from a backup has what was stopped or undone since as
/// if it hadn't been: each request ends, and each removal begins anew.
pub(crate) async fn put_back(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
    // `end_requests` in one, for all, before anything else runs.
    for sql in [
        "UPDATE helper_sets SET asks_from = clock_timestamp()",
        "DELETE FROM helper_answers",
        "DELETE FROM helper_requests WHERE state = 'asked'",
        "UPDATE helper_requests SET state = 'ended'",
    ] {
        sqlx::query(sql).execute(&mut *conn).await?;
    }
    sqlx::query("DELETE FROM account_notices WHERE kind = $1")
        .bind(ASKED)
        .execute(&mut *conn)
        .await?;
    for sql in [
        "UPDATE helper_sets SET drops_at = now() + make_interval(days => $1)
         WHERE drops_at IS NOT NULL",
        "UPDATE helper_slots SET drops_at = now() + make_interval(days => $1)
         WHERE drops_at IS NOT NULL",
    ] {
        sqlx::query(sql).bind(WAIT_DAYS).execute(&mut *conn).await?;
    }
    Ok(())
}

/// Has what friends can do for `name` follow from what the account is by now:
/// for who suspends it or lets it in again.
pub(crate) async fn settle(tx: &mut PgConnection, name: &str) -> Result<(), ServerError> {
    settled(tx, name).await.map(|_| ())
}

/// While `name` is suspended nobody can stop anything: its requests end, and
/// the removal of friends waits until then and as long as it still had to.
/// Returns whether it is. It goes by the account alone, as an older version
/// may have suspended it or let it in again.
async fn paused(tx: &mut PgConnection, name: &str) -> Result<bool, ServerError> {
    let (suspended, noted, asked): (bool, bool, bool) = sqlx::query_as(
        "SELECT a.suspended_at IS NOT NULL, s.paused_at IS NOT NULL,
                EXISTS (SELECT 1 FROM helper_requests r
                        WHERE r.name = a.name AND r.state <> 'ended')
         FROM home_accounts a JOIN helper_sets s USING (name) WHERE name = $1",
    )
    .bind(name)
    .fetch_one(&mut *tx)
    .await?;
    if suspended != noted || suspended && asked {
        end_requests(tx, name).await?;
    }
    if suspended && !noted {
        sqlx::query(
            "UPDATE helper_sets s SET paused_at = a.suspended_at
             FROM home_accounts a WHERE a.name = s.name AND s.name = $1",
        )
        .bind(name)
        .execute(&mut *tx)
        .await?;
    }
    if noted && !suspended {
        for sql in [
            "UPDATE helper_slots f SET drops_at = f.drops_at
                 + (now() - GREATEST(s.paused_at, f.drops_at - make_interval(days => $2)))
             FROM helper_sets s WHERE s.name = f.name AND f.name = $1 AND f.drops_at IS NOT NULL",
            "UPDATE helper_sets SET paused_at = NULL, drops_at = drops_at
                 + (now() - GREATEST(paused_at, drops_at - make_interval(days => $2)))
             WHERE name = $1",
        ] {
            sqlx::query(sql)
                .bind(name)
                .bind(WAIT_DAYS)
                .execute(&mut *tx)
                .await?;
        }
    }
    Ok(suspended)
}

/// The set of `name`, locked, without what had its time; none while nobody
/// can stop anything. The account's row comes first, as in whatever ends a
/// set with it.
async fn settled(tx: &mut PgConnection, name: &str) -> Result<Option<Set>, ServerError> {
    sqlx::query("SELECT 1 FROM home_accounts WHERE name = $1 FOR KEY SHARE")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    let set: Option<(Vec<u8>, i16)> =
        sqlx::query_as("SELECT set_id, needed FROM helper_sets WHERE name = $1 FOR UPDATE")
            .bind(name)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((id, needed)) = set else {
        return Ok(None);
    };
    if paused(tx, name).await? {
        return Ok(None);
    }
    let mut over: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT NOT {HEARD}
             OR (SELECT coalesce(drops_at <= now(), false) FROM helper_sets WHERE name = $1)"
    )))
    .bind(name)
    .fetch_one(&mut *tx)
    .await?;
    let left: Vec<bool> = sqlx::query_scalar(
        "SELECT coalesce(drops_at <= now(), false) FROM helper_slots WHERE name = $1",
    )
    .bind(name)
    .fetch_all(&mut *tx)
    .await?;
    let stay = left.iter().filter(|gone| !**gone).count();
    // Fewer than must agree are no way back.
    over = over || stay < needed as usize;
    if over || stay < left.len() {
        end_requests(tx, name).await?;
        sqlx::query("DELETE FROM helper_slots WHERE name = $1 AND drops_at <= now()")
            .bind(name)
            .execute(&mut *tx)
            .await?;
    }
    if over {
        sqlx::query("DELETE FROM helper_sets WHERE name = $1")
            .bind(name)
            .execute(&mut *tx)
            .await?;
        return Ok(None);
    }
    tidy(tx, name).await?;
    let id = id
        .try_into()
        .map_err(|_| ServerError::Corrupt("a helper set's id of another length".into()))?;
    Ok(Some(Set { id, needed }))
}

/// Drops the set of `name`, as what it gives back or opens by is no longer
/// the account's: its recovery key, identity key or address changed. The
/// caller holds the account's row.
pub(crate) async fn forget(tx: &mut PgConnection, name: &str) -> Result<(), ServerError> {
    end_requests(tx, name).await?;
    sqlx::query("DELETE FROM helper_sets WHERE name = $1")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM account_notices WHERE name = $1 AND kind = $2")
        .bind(name)
        .bind(CHANGED)
        .execute(tx)
        .await?;
    Ok(())
}

/// The recovery key that friends may have given to somebody is replaced: it
/// opens nothing any more.
pub(crate) async fn replaced(tx: &mut PgConnection, name: &str) -> Result<(), ServerError> {
    sqlx::query("DELETE FROM account_notices WHERE name = $1 AND kind = $2")
        .bind(name)
        .bind(GIVEN)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM helper_given WHERE name = $1")
        .bind(name)
        .execute(tx)
        .await?;
    Ok(())
}

/// Tells again that a device was given the account, where a version up to
/// 0.15.2 deleted that with other notices.
pub(crate) async fn warn_again(tx: &mut PgConnection, name: &str) -> Result<(), ServerError> {
    let untold: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM helper_given WHERE name = $1)
            AND NOT EXISTS (SELECT 1 FROM account_notices WHERE name = $1 AND kind = $2)",
    )
    .bind(name)
    .bind(GIVEN)
    .fetch_one(&mut *tx)
    .await?;
    if untold {
        note(tx, name, GIVEN, &[]).await?;
    }
    Ok(())
}

/// Tells the account's sessions but `session`, once however often it
/// happens before they answer.
async fn note(
    tx: &mut PgConnection,
    name: &str,
    kind: &str,
    session: &[u8],
) -> Result<(), ServerError> {
    sqlx::query("DELETE FROM account_notices WHERE name = $1 AND kind = $2")
        .bind(name)
        .bind(kind)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO account_notices (name, kind, session, device_key)
         VALUES ($1, $2, $3, (SELECT device_key FROM account_sessions WHERE token_hash = $3))",
    )
    .bind(name)
    .bind(kind)
    .bind(session)
    .execute(tx)
    .await?;
    Ok(())
}

/// What had its time goes, though nobody asks for it; the server runs it
/// hourly.
pub async fn expire(pool: &PgPool) -> Result<(), ServerError> {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM helper_requests
         WHERE state <> 'ended' AND asked_at <= now() - make_interval(days => $1)
            OR state = 'asked' AND put_at < now() - make_interval(hours => $2)
         UNION SELECT name FROM helper_sets WHERE drops_at <= now()
         UNION SELECT name FROM helper_slots WHERE drops_at <= now()",
    )
    .bind(REQUEST_DAYS)
    .bind(UNANSWERED_HOURS)
    .fetch_all(pool)
    .await?;
    for name in names {
        let mut tx = begin(pool).await?;
        match settled(&mut tx, &name).await {
            Ok(_) => tx.commit().await?,
            Err(e) => {
                tracing::warn!(error = ?e, "expiring what an account's friends were asked for failed; retrying in an hour")
            }
        }
    }
    sqlx::query(
        "DELETE FROM helper_requests
         WHERE state = 'ended' AND asked_at < now() - make_interval(days => $1)",
    )
    .bind(REQUEST_DAYS + 1)
    .execute(pool)
    .await?;
    Ok(())
}

/// How long an answer takes at least. None waits for what is done for an
/// account, but the `Inbox` being emptied keeps the server busier for one
/// with helpers, by a fraction of a millisecond in what others wait for.
pub(crate) const STEP: Duration = Duration::from_millis(100);

/// Has each answer go out at the end of a `STEP`, whatever it took to make.
pub async fn evened(
    extract::State(app): extract::State<Arc<App>>,
    request: Request,
    next: Next,
) -> Response {
    let step = app.config.helper_step;
    let began = tokio::time::Instant::now();
    let response = next.run(request).await;
    let steps = began.elapsed().as_millis() / step.as_millis().max(1) + 1;
    tokio::time::sleep_until(began + step * steps as u32).await;
    response
}

fn limit(app: &App, peer: SocketAddr, headers: &HeaderMap) -> Result<(), Failure> {
    let ip = client_ip(app.config.behind_proxy, peer, headers);
    app.helper_limits
        .take(ip, Instant::now())
        .map_err(Failure::limited)
}

fn gone(message: &str) -> Failure {
    Failure::new(StatusCode::NOT_FOUND, ErrorCode::NotFound, message)
}
