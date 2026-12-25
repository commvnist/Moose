//! Getting an account back through trusted friends, at the account's home
//! (docs/adr/0014-getting-back-in-through-friends.md): it keeps what the
//! friends' apps and a new device need, passes sealed shares between them,
//! and has everybody wait while the account's devices can stop it. It can
//! open none of it, and the friends' apps don't rely on its waits.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_core::account::RecoveryOrder;
use moose_core::helpers::{self, HelperSet, PASSED_BYTES, Slot};
use moose_proto::v1::ErrorCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};

use crate::App;
use crate::account::{
    Failure, bearer_hash, check_name, check_order, decode_b64, lock_account, network_hash,
    signed_in, tell_account,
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
/// Of those, how many an account has at once, one site's and one wide
/// network's.
const UNANSWERED: i64 = 50;
const UNANSWERED_OF_SITE: i64 = 5;
const UNANSWERED_OF_WIDE: i64 = 10;
/// Requests kept as ended.
const ENDED_KEPT: i64 = 20;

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

/// `PUT /v1/account/helpers`: this set takes the place of any other, by the
/// recovery key's order. Requests under way end.
pub async fn put(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<SetPut>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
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
    let Some(needed) = needed else {
        return Err(Failure::malformed());
    };
    let session = bearer_hash(&headers)?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let order = RecoveryOrder::Helpers(&set.digest());
    check_order(&app, &mut tx, &name, order, &body.order, &session).await?;
    forget(&mut tx, &name).await?;
    sqlx::query("INSERT INTO helper_sets (name, set_id, needed, boxes) VALUES ($1, $2, $3, $4)")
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
    tx.commit().await?;
    tell_account(&app, &name, Kind::Friends, &session).await;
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
}

pub async fn get(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<Helpers>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let mut tx = app.pool.begin().await?;
    let gives_at: Option<i64> = sqlx::query_scalar(
        "SELECT extract(epoch FROM min(first_yes) + make_interval(days => $2))::bigint
         FROM helper_requests WHERE name = $1 AND NOT ended AND given_at IS NULL",
    )
    .bind(&name)
    .bind(WAIT_DAYS)
    .fetch_one(&mut *tx)
    .await?;
    let Some(set) = settled(&mut tx, &name).await? else {
        tx.commit().await?;
        return Ok(Json(Helpers {
            gives_at,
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
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Drop>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let id: helpers::SetId = bytes(&body.set)?;
    let session = bearer_hash(&headers)?;
    let mut tx = app.pool.begin().await?;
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
    tx.commit().await?;
    tell_account(&app, &name, Kind::Friends, &session).await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/account/helpers/undo`: what a session had dropped stays.
pub async fn undo(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let mut tx = app.pool.begin().await?;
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
pub async fn stop(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    end_requests(&mut tx, &name).await?;
    tx.commit().await?;
    tell_account(&app, &name, Kind::Friends, &bearer_hash(&headers)?).await;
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
    /// `helpers::proof`, for the friends.
    pub proof: String,
    /// When it first asked (Unix seconds): the home may have had to forget
    /// the request since.
    pub asked: i64,
}

/// What came of a request. Until a friend said yes to it, it depends on the
/// request's own words alone: `ended` where it says it was made too long ago,
/// and else nothing. So it is the same for a name nobody has, an account
/// without helpers and one with some (`said`).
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
/// again, with the same words, for what came of it.
pub async fn ask(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Ask>,
) -> Result<Json<Asked>, Failure> {
    limit(&app, peer, &headers)?;
    let name = check_name(&body.name)?;
    let id = helpers::request_id(&bytes(&body.token)?);
    let key: [u8; 32] = bytes(&body.key)?;
    let proof: [u8; 32] = bytes(&body.proof)?;
    // By what the request itself says alone, before the account is looked at.
    let now = now_seconds() as i64;
    if body.asked <= now - i64::from(REQUEST_DAYS) * 24 * 3600 {
        return Ok(Json(Asked::over()));
    }
    // An earlier time only has a friend's app look back further.
    let asked = body.asked.min(now);
    let mut tx = app.pool.begin().await?;
    let set = settled(&mut tx, &name).await?;
    let mut given = false;
    let answer = match said(&mut tx, &name, &id, set.as_ref()).await? {
        Some(answer) => {
            given = answer.given.is_some() && note_given(&mut tx, &name, &id).await?;
            answer
        }
        // As for a name nobody has, whatever is kept here of the request.
        None => {
            if set.is_some() {
                let ip = client_ip(app.config.behind_proxy, peer, &headers);
                let site = network_hash(&app, &name, &format!("helpers {}", community::site(ip)));
                let wide = network_hash(&app, &name, &format!("helpers {}", community::wide(ip)));
                keep_request(&mut tx, &name, &id, [&key, &proof], [&site, &wide], asked).await?;
            }
            Asked::default()
        }
    };
    tx.commit().await?;
    if given {
        tell_account(&app, &name, Kind::Friends, &[]).await;
    }
    Ok(Json(answer))
}

/// What came of a request that a friend said yes to; none for every other,
/// which is answered as if the account had no helpers, or there were none.
/// Whether it was made too long ago isn't said here either: the row's time
/// isn't the one that a request says.
async fn said(
    tx: &mut PgConnection,
    name: &str,
    id: &[u8; 32],
    set: Option<&Set>,
) -> Result<Option<Asked>, Failure> {
    let held: Option<(bool, bool, i64)> = sqlx::query_as(
        "SELECT ended, first_yes + make_interval(days => $3) <= now(),
                extract(epoch FROM first_yes + make_interval(days => $3))::bigint
         FROM helper_requests WHERE name = $1 AND id = $2 AND first_yes IS NOT NULL",
    )
    .bind(name)
    .bind(id.as_slice())
    .bind(WAIT_DAYS)
    .fetch_optional(&mut *tx)
    .await?;
    let (ready, ready_at, set) = match (held, set) {
        (None, _) => return Ok(None),
        (Some((false, ready, ready_at)), Some(set)) => (ready, ready_at, set),
        (Some(_), _) => return Ok(Some(Asked::over())),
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
    let given = if ready && shares.len() >= set.needed as usize {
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
    Ok(Some(Asked {
        ended: false,
        yes,
        needed: Some(set.needed),
        ready_at: Some(ready_at),
        given,
    }))
}

/// Notes that the shares of a request went out, from which its device can
/// have the recovery key: no stop takes that back. Whether it was the first
/// time.
async fn note_given(tx: &mut PgConnection, name: &str, id: &[u8; 32]) -> Result<bool, Failure> {
    let first = sqlx::query(
        "UPDATE helper_requests SET given_at = now()
         WHERE name = $1 AND id = $2 AND given_at IS NULL",
    )
    .bind(name)
    .bind(id.as_slice())
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if first {
        note(tx, name, GIVEN, &[]).await?;
        settle_notice(tx, name).await?;
    }
    Ok(first)
}

/// Keeps a request until a friend looks for it, unless it is here already.
async fn keep_request(
    tx: &mut PgConnection,
    name: &str,
    id: &[u8; 32],
    [key, proof]: [&[u8; 32]; 2],
    [site, wide]: [&[u8]; 2],
    asked: i64,
) -> Result<(), Failure> {
    let here: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM helper_requests WHERE name = $1 AND id = $2)",
    )
    .bind(name)
    .bind(id.as_slice())
    .fetch_one(&mut *tx)
    .await?;
    if here {
        return Ok(());
    }
    make_room(tx, name, site, wide).await?;
    sqlx::query(
        "INSERT INTO helper_requests (name, id, key, proof, site, wide, asked_at)
         VALUES ($1, $2, $3, $4, $5, $6, to_timestamp($7))",
    )
    .bind(name)
    .bind(id.as_slice())
    .bind(key.as_slice())
    .bind(proof.as_slice())
    .bind(site)
    .bind(wide)
    .bind(asked as f64)
    .execute(tx)
    .await?;
    Ok(())
}

/// Has room for one more request nobody answered: the oldest of its site, of
/// its wide network or of all goes, whose device puts it back.
async fn make_room(
    tx: &mut PgConnection,
    name: &str,
    site: &[u8],
    wide: &[u8],
) -> Result<(), Failure> {
    for (network, of, most) in [
        ("site = $2", site, UNANSWERED_OF_SITE),
        ("wide = $2", wide, UNANSWERED_OF_WIDE),
        ("$2 IS NOT NULL", site, UNANSWERED),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM helper_requests WHERE name = $1 AND id IN (
                 SELECT id FROM helper_requests
                 WHERE name = $1 AND first_yes IS NULL AND NOT ended AND {network}
                 ORDER BY put_at DESC, id OFFSET $3)"
        )))
        .bind(name)
        .bind(of)
        .bind(most - 1)
        .execute(&mut *tx)
        .await?;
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
    pub proof: String,
    /// When it was made, by what its device says (Unix seconds).
    pub asked: i64,
}

/// Its id, key and proof, and when it was made.
type OpenRow = (Vec<u8>, Vec<u8>, Vec<u8>, i64);

/// `POST /v1/helpers/look`
pub async fn look(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Look>,
) -> Result<Json<Looked>, Failure> {
    limit(&app, peer, &headers)?;
    let name = check_name(&body.name)?;
    let token = hash(&bytes(&body.token)?);
    let mut tx = app.pool.begin().await?;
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
        "SELECT id, key, proof, extract(epoch FROM asked_at)::bigint FROM helper_requests
         WHERE name = $1 AND NOT ended AND asked_at > now() - make_interval(days => $2)",
    )
    .bind(&name)
    .bind(REQUEST_DAYS)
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
                .map(|(id, key, proof, asked)| Open {
                    id: B64.encode(id),
                    key: B64.encode(key),
                    proof: B64.encode(proof),
                    asked,
                })
                .collect(),
        }),
    }))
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
}

/// Fails with the same words whether the name, the helper or the request
/// isn't there.
async fn answering(tx: &mut PgConnection, body: &Answer) -> Result<Answering, Failure> {
    let name = check_name(&body.name)?;
    let request: [u8; 32] = bytes(&body.request)?;
    let answer = hash(&bytes(&body.answer)?);
    settled(tx, &name).await?;
    let slot: Option<i16> = sqlx::query_scalar(
        "SELECT s.slot FROM helper_slots s JOIN helper_requests r USING (name)
         WHERE s.name = $1 AND s.answer_hash = $2 AND r.id = $3 AND NOT r.ended
           AND r.asked_at > now() - make_interval(days => $4)",
    )
    .bind(&name)
    .bind(&answer)
    .bind(request.as_slice())
    .bind(REQUEST_DAYS)
    .fetch_optional(&mut *tx)
    .await?;
    let slot = slot.ok_or_else(|| gone("This request is over."))?;
    Ok(Answering {
        name,
        slot,
        request,
    })
}

/// `POST /v1/helpers/yes`: the helper says that the request is the person's.
/// It takes back what they said of another. From the first one on the
/// account's devices are told, and wait.
pub async fn yes(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Answer>,
) -> Result<Json<Answered>, Failure> {
    limit(&app, peer, &headers)?;
    let mut tx = app.pool.begin().await?;
    let Answering {
        name,
        slot,
        request,
    } = answering(&mut tx, &body).await?;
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
    if new {
        sqlx::query(
            "UPDATE helper_requests SET first_yes = coalesce(first_yes, now())
             WHERE name = $1 AND id = $2",
        )
        .bind(&name)
        .bind(request.as_slice())
        .execute(&mut *tx)
        .await?;
        note(&mut tx, &name, ASKED, &[]).await?;
    }
    drop_unanswered(&mut tx, &name).await?;
    let (_, ready_at) = ready(&mut tx, &name, &request).await?;
    tx.commit().await?;
    if new {
        tell_account(&app, &name, Kind::Friends, &[]).await;
    }
    Ok(Json(Answered { ready_at }))
}

/// `POST /v1/helpers/no`: the helper takes their yes back.
pub async fn no(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Answer>,
) -> Result<StatusCode, Failure> {
    limit(&app, peer, &headers)?;
    let mut tx = app.pool.begin().await?;
    let of = answering(&mut tx, &body).await?;
    sqlx::query("DELETE FROM helper_answers WHERE name = $1 AND slot = $2 AND request = $3")
        .bind(&of.name)
        .bind(of.slot)
        .bind(of.request.as_slice())
        .execute(&mut *tx)
        .await?;
    drop_unanswered(&mut tx, &of.name).await?;
    tx.commit().await?;
    tell_account(&app, &of.name, Kind::Friends, &[]).await;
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
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Answer>,
) -> Result<Json<Share>, Failure> {
    limit(&app, peer, &headers)?;
    let mut tx = app.pool.begin().await?;
    let of = answering(&mut tx, &body).await?;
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
pub async fn pass(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Answer>,
) -> Result<StatusCode, Failure> {
    limit(&app, peer, &headers)?;
    let sealed: [u8; PASSED_BYTES] = bytes(body.sealed.as_deref().unwrap_or_default())?;
    let mut tx = app.pool.begin().await?;
    let of = answering(&mut tx, &body).await?;
    may_give(&mut tx, &of).await?;
    sqlx::query("UPDATE helper_answers SET passed = $3 WHERE name = $1 AND slot = $2")
        .bind(&of.name)
        .bind(of.slot)
        .bind(sealed.as_slice())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Whether the wait of a request with a yes is over, and when.
async fn ready(
    tx: &mut PgConnection,
    name: &str,
    request: &[u8; 32],
) -> Result<(bool, i64), Failure> {
    Ok(sqlx::query_as(
        "SELECT first_yes + make_interval(days => $3) <= now(),
                extract(epoch FROM first_yes + make_interval(days => $3))::bigint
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

// -- Shared steps ---------------------------------------------------------------

/// Kinds of `account::AccountNotice`: friends were asked to give the account
/// to a new device, a device was given all it needs for it, and who can give
/// it was changed. The second stands on each device until it answers, or
/// the recovery key is replaced.
const ASKED: &str = "friends";
pub(crate) const GIVEN: &str = "friends-given";
const CHANGED: &str = "friends-changed";

struct Set {
    id: helpers::SetId,
    needed: i16,
}

/// The set of `name`, locked, without what had its time. The account's row
/// comes first, as in whatever ends a set with it.
async fn settled(tx: &mut PgConnection, name: &str) -> Result<Option<Set>, Failure> {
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
    sqlx::query("DELETE FROM helper_slots WHERE name = $1 AND drops_at <= now()")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    // Fewer than must agree are no way back.
    let over = sqlx::query(
        "DELETE FROM helper_sets s WHERE name = $1
           AND (drops_at <= now()
                OR (SELECT count(*) FROM helper_slots WHERE name = s.name) < s.needed)",
    )
    .bind(name)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    // Before those whose answers went with the set look like unanswered ones.
    if over {
        end_requests(tx, name).await?;
        return Ok(None);
    }
    drop_unanswered(tx, name).await?;
    let id = id
        .try_into()
        .map_err(|_| ServerError::Corrupt("a helper set's id of another length".into()))?;
    Ok(Some(Set { id, needed }))
}

/// Requests without a yes any more are as if there had been none, and go
/// after their time.
async fn drop_unanswered(tx: &mut PgConnection, name: &str) -> Result<(), Failure> {
    sqlx::query(
        "UPDATE helper_requests r SET first_yes = NULL, put_at = now()
         WHERE name = $1 AND first_yes IS NOT NULL AND NOT ended
           AND NOT EXISTS (SELECT 1 FROM helper_answers
                           WHERE name = r.name AND request = r.id)",
    )
    .bind(name)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM helper_requests WHERE name = $1 AND first_yes IS NULL AND NOT ended
           AND put_at < now() - make_interval(hours => $2)",
    )
    .bind(name)
    .bind(UNANSWERED_HOURS)
    .execute(&mut *tx)
    .await?;
    Ok(settle_notice(tx, name).await?)
}

/// "Friends were asked" goes with the last request it is about, and once
/// that was given the account.
async fn settle_notice(tx: &mut PgConnection, name: &str) -> Result<(), ServerError> {
    sqlx::query(
        "DELETE FROM account_notices WHERE name = $1 AND kind = $2
           AND NOT EXISTS (SELECT 1 FROM helper_requests
                           WHERE name = $1 AND first_yes IS NOT NULL AND NOT ended
                             AND given_at IS NULL)",
    )
    .bind(name)
    .bind(ASKED)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Ends the requests of `name` that a friend said yes to: someone who can
/// use the account stopped them, or signed in. The caller holds the
/// account's row.
pub(crate) async fn end_requests(tx: &mut PgConnection, name: &str) -> Result<(), ServerError> {
    // As `settled` does, so that no two wait for each other's rows.
    sqlx::query("SELECT 1 FROM helper_sets WHERE name = $1 FOR UPDATE")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE helper_requests SET ended = true WHERE name = $1 AND first_yes IS NOT NULL",
    )
    .bind(name)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM helper_answers a USING helper_requests r
         WHERE a.name = $1 AND r.name = a.name AND r.id = a.request AND r.ended",
    )
    .bind(name)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM helper_requests WHERE name = $1 AND ended AND id NOT IN (
             SELECT id FROM helper_requests WHERE name = $1 AND ended
             ORDER BY first_yes DESC, id LIMIT $2)",
    )
    .bind(name)
    .bind(ENDED_KEPT)
    .execute(&mut *tx)
    .await?;
    settle_notice(tx, name).await
}

/// Drops the set of `name`, as what it gives back or opens by is no longer
/// the account's: its recovery key, identity key or address changed. The
/// caller holds the account's row.
pub(crate) async fn forget(tx: &mut PgConnection, name: &str) -> Result<(), Failure> {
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
pub(crate) async fn replaced(tx: &mut PgConnection, name: &str) -> Result<(), Failure> {
    sqlx::query("DELETE FROM account_notices WHERE name = $1 AND kind = $2")
        .bind(name)
        .bind(GIVEN)
        .execute(tx)
        .await?;
    Ok(())
}

/// Tells the account's sessions but `session`, once however often it
/// happens before they answer.
async fn note(
    tx: &mut PgConnection,
    name: &str,
    kind: &str,
    session: &[u8],
) -> Result<(), Failure> {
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

/// Requests over their time go; the server runs it hourly. What had its time
/// otherwise goes when next asked for.
pub async fn expire(pool: &PgPool) -> Result<(), ServerError> {
    sqlx::query("DELETE FROM helper_requests WHERE asked_at < now() - make_interval(days => $1)")
        .bind(REQUEST_DAYS + 1)
        .execute(pool)
        .await?;
    Ok(())
}

/// How long an answer takes at least. What is looked up for one name and not
/// for another takes a few milliseconds, which would tell who has helpers.
const STEP: Duration = Duration::from_millis(100);

/// Has each answer go out at the end of a `STEP`, whatever it took to make.
pub async fn evened(request: Request, next: Next) -> Response {
    let began = tokio::time::Instant::now();
    let response = next.run(request).await;
    let steps = began.elapsed().as_millis() / STEP.as_millis() + 1;
    tokio::time::sleep_until(began + STEP * steps as u32).await;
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
