//! Who asks over HTTPS. A session is a device's: it is given for a challenge
//! that a device signs which the account lists now, and for nothing else. A
//! way into the account alone, the password or the recovery key, gives a
//! ticket, with which a new device reads what it needs to add itself and sends
//! the step that does so (`ways`).

use super::*;

/// A session's token lasts so long, so one that leaked ends however often it
/// is used. The device's signature gets it a new one.
const SESSION_DAYS: i32 = 30;
/// How long a device's row outlasts its use: it says when the device was last
/// here.
const ROW_DAYS: i32 = 180;
/// How long a ticket lasts.
const TICKET_MINUTES: i32 = 10;

/// The challenge that a device or a way signs.
#[derive(Deserialize, Serialize, Debug)]
pub struct Challenge {
    pub ceremony: String,
    /// 32 bytes, unpadded base64url.
    pub challenge: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct SessionBody {
    pub token: String,
    pub name: String,
}

/// A device's sign-in (`moose_identity::account::sign_in`).
#[derive(Deserialize, Serialize, Debug)]
pub struct DeviceSignIn {
    /// The account's id and the device's key, unpadded base64url.
    pub account: String,
    pub device_key: String,
    pub ceremony: String,
    pub signature: String,
}

/// `POST /v1/account/challenge`: the same for everyone.
pub async fn challenge(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<Challenge>, Failure> {
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    let limits = &app.accounts.challenges;
    limits.take(ip, Instant::now()).map_err(Failure::limited)?;
    let challenge: [u8; 32] = random_bytes();
    let ceremony = put_ceremony(&app.pool, "challenge", None, &challenge).await?;
    Ok(Json(Challenge {
        ceremony,
        challenge: B64.encode(challenge),
    }))
}

/// The challenge of `ceremony`, which is spent, whatever comes of it.
pub(super) async fn take_challenge(app: &App, ceremony: &str) -> Result<[u8; 32], Failure> {
    let (_, challenge) = take_ceremony(&app.pool, "challenge", ceremony).await?;
    let wrong = |_| ServerError::Corrupt("a challenge of another length".into()).into();
    challenge.try_into().map_err(wrong)
}

/// The challenge of `ceremony`, which stays good.
pub(super) async fn look_at_challenge(app: &App, ceremony: &str) -> Result<[u8; 32], Failure> {
    let challenge = look_at_ceremony(&app.pool, "challenge", ceremony).await?;
    let wrong = |_| ServerError::Corrupt("a challenge of another length".into()).into();
    challenge.try_into().map_err(wrong)
}

/// `POST /v1/account/session`: a token for a device that its account lists.
/// The one it had is dead at once, and with it any copy.
pub async fn sign_in(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<DeviceSignIn>,
) -> Result<Json<SessionBody>, Failure> {
    let (account, device) = (key(&body.account)?, key(&body.device_key)?);
    let challenge = take_challenge(&app, &body.ceremony).await?;
    let signature = decode_b64(&body.signature)?;
    let mut tx = app.pool.begin().await?;
    // Locked, so a step that takes the device off, or a suspension, commits
    // wholly before or after this.
    let name: Option<String> =
        sqlx::query_scalar("SELECT name FROM home_accounts WHERE identity_key = $1 FOR UPDATE")
            .bind(account.as_bytes().as_slice())
            .fetch_optional(&mut *tx)
            .await?;
    let Some(name) = name else {
        return Err(Failure::new(
            StatusCode::NOT_FOUND,
            ErrorCode::NotFound,
            "That account isn't on this server.",
        ));
    };
    let chain = steps::named(&mut tx, &name).await?;
    let here = &app.config.domain;
    if !steps::signed_by(&chain, &device, &signature, here, &challenge) {
        // The app looks at the chain itself, and erases nothing on this word.
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::DeviceRevoked,
            "This device isn't on your account. Sign in again to add it back.",
        ));
    }
    let token = begin(&mut tx, &name, &device).await?;
    // A place someone signed in from stays one while they come from it.
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    sqlx::query(
        "UPDATE sign_in_places SET last_at = date_trunc('day', now(), 'UTC')
         WHERE name = $1 AND place = $2",
    )
    .bind(&name)
    .bind(ways::place(&app, &name, ip))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(SessionBody { token, name }))
}

/// Gives `device` of the account `name`, which is locked, a new token. What
/// waits for the device here goes on waiting.
pub(super) async fn begin(
    tx: &mut sqlx::PgConnection,
    name: &str,
    device: &PublicKey,
) -> Result<String, Failure> {
    not_suspended(tx, name).await?;
    let token: [u8; 32] = random_bytes();
    // Of its use only the day is kept.
    sqlx::query(
        "INSERT INTO account_sessions AS held (token_hash, name, expires_at, device_key)
         VALUES ($1, $2, now() + make_interval(days => $3), $4)
         ON CONFLICT (name, device_key) DO UPDATE
             SET token_hash = excluded.token_hash,
                 used_at = GREATEST(held.signed_in_at, date_trunc('day', now(), 'UTC')),
                 created_at = GREATEST(held.signed_in_at, date_trunc('day', now(), 'UTC')),
                 expires_at = date_trunc('day', now(), 'UTC') + make_interval(days => $3)",
    )
    .bind(Sha256::digest(token).as_slice())
    .bind(name)
    .bind(SESSION_DAYS)
    .bind(device.to_vec())
    .execute(tx)
    .await?;
    Ok(B64.encode(token))
}

async fn not_suspended(tx: &mut sqlx::PgConnection, name: &str) -> Result<(), Failure> {
    let suspended: bool =
        sqlx::query_scalar("SELECT suspended_at IS NOT NULL FROM home_accounts WHERE name = $1")
            .bind(name)
            .fetch_one(tx)
            .await?;
    match suspended {
        false => Ok(()),
        true => Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            crate::operator::SUSPENDED,
        )),
    }
}

/// A ticket for whoever showed a way into the account `name`, which is locked.
pub(super) async fn ticket(tx: &mut sqlx::PgConnection, name: &str) -> Result<String, Failure> {
    not_suspended(tx, name).await?;
    let token: [u8; 32] = random_bytes();
    sqlx::query(
        "INSERT INTO tickets (token_hash, name, expires_at)
         VALUES ($1, $2, now() + make_interval(mins => $3))",
    )
    .bind(Sha256::digest(token).as_slice())
    .bind(name)
    .bind(TICKET_MINUTES)
    .execute(tx)
    .await?;
    Ok(B64.encode(token))
}

/// Ends every ticket of `name`: a step that came by one is its last, and none
/// outlasts the way it was given for.
pub(super) async fn end_tickets(
    tx: &mut sqlx::PgConnection,
    name: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM tickets WHERE name = $1")
        .bind(name)
        .execute(tx)
        .await?;
    Ok(())
}

// -- Who asks ---------------------------------------------------------------

/// The account a bearer token signs in. None that is suspended, though its
/// sessions end with the suspension and none is made after.
///
/// Its first use of a day (UTC) is kept as that day's start, so what is
/// stored says on which day it was used and not when.
pub(crate) async fn signed_in(pool: &PgPool, headers: &HeaderMap) -> Result<String, Failure> {
    device_of(pool, headers).await.map(|(name, _)| name)
}

/// As [`signed_in`], with the device whose session it is.
pub(crate) async fn device_of(
    pool: &PgPool,
    headers: &HeaderMap,
) -> Result<(String, PublicKey), Failure> {
    let live: Option<(String, Vec<u8>)> = sqlx::query_as(
        "WITH live AS (
             SELECT token_hash, name, device_key FROM account_sessions s
             WHERE token_hash = $1 AND expires_at > now()
               AND NOT EXISTS (SELECT 1 FROM home_accounts a
                               WHERE a.name = s.name AND a.suspended_at IS NOT NULL)),
         used AS (
             UPDATE account_sessions s SET used_at = date_trunc('day', now(), 'UTC')
             FROM live WHERE s.token_hash = live.token_hash
               AND s.used_at NOT BETWEEN date_trunc('day', now(), 'UTC') AND now())
         SELECT name, device_key FROM live",
    )
    .bind(bearer_hash(headers)?)
    .fetch_optional(pool)
    .await?;
    let (name, device) = live.ok_or_else(Failure::not_signed_in)?;
    let device = PublicKey::from_bytes(&device).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    Ok((name, device))
}

/// Whoever may read the vault's wraps and send a step: a device that is signed
/// in, or a new one by its ticket.
pub(super) enum Asking {
    Device(PublicKey),
    Ticket,
}

/// The account that the bearer token is of, a session's or a ticket's.
pub(super) async fn asking(
    pool: &PgPool,
    headers: &HeaderMap,
) -> Result<(String, Asking), Failure> {
    let by_ticket: Option<String> = sqlx::query_scalar(
        "SELECT name FROM tickets t JOIN home_accounts a USING (name)
         WHERE token_hash = $1 AND expires_at > now() AND a.suspended_at IS NULL",
    )
    .bind(bearer_hash(headers)?)
    .fetch_optional(pool)
    .await?;
    if let Some(name) = by_ticket {
        return Ok((name, Asking::Ticket));
    }
    let (name, device) = device_of(pool, headers).await?;
    Ok((name, Asking::Device(device)))
}

/// Locks the account's row for a write, and checks again under the lock
/// that the session or ticket asking still exists: a renewal or removal that
/// committed while the write waited has ended it.
pub(crate) async fn lock_account(
    tx: &mut sqlx::PgConnection,
    name: &str,
    headers: &HeaderMap,
) -> Result<(), Failure> {
    sqlx::query("SELECT 1 FROM home_accounts WHERE name = $1 FOR UPDATE")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    let live: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM account_sessions WHERE token_hash = $1 AND name = $2)
             OR EXISTS (SELECT 1 FROM tickets WHERE token_hash = $1 AND name = $2)",
    )
    .bind(bearer_hash(headers)?)
    .bind(name)
    .fetch_one(&mut *tx)
    .await?;
    if live {
        Ok(())
    } else {
        Err(Failure::not_signed_in())
    }
}

/// The stored hash of the bearer token `headers` carry.
pub(crate) fn bearer_hash(headers: &HeaderMap) -> Result<Vec<u8>, Failure> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(Failure::not_signed_in)?;
    let token = B64.decode(token).map_err(|_| Failure::not_signed_in())?;
    Ok(Sha256::digest(&token).to_vec())
}

// -- Signed-in account -----------------------------------------------------

#[derive(Deserialize, Serialize, Debug)]
pub struct Me {
    pub name: String,
    /// The account's id, unpadded base64url.
    pub account: String,
    /// While the account's devices get no pushes.
    pub quiet: Option<Quiet>,
}

/// The account's devices get no pushes, but those about its safety.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Quiet {
    /// Until then, Unix seconds; without it until the person ends it.
    pub until: Option<u64>,
}

impl Quiet {
    /// As stored. Past what a moment in the database can be, it is as good
    /// as for ever.
    pub(crate) fn ends(&self) -> Option<i64> {
        let until = self.until.filter(|&until| until < 1 << 40);
        until.map(|until| until as i64)
    }
}

pub async fn me(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Me>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let (key, quiet, until): (Vec<u8>, bool, Option<i64>) = sqlx::query_as(
        "SELECT identity_key, coalesce(quiet_until > now(), false),
                CASE WHEN isfinite(quiet_until) THEN extract(epoch FROM quiet_until)::bigint END
         FROM home_accounts WHERE name = $1",
    )
    .bind(&name)
    .fetch_one(&app.pool)
    .await?;
    let until = until.and_then(|until| u64::try_from(until).ok());
    Ok(Json(Me {
        name,
        account: B64.encode(key),
        quiet: quiet.then_some(Quiet { until }),
    }))
}

/// Opens the inbox of the account `name`, or closes it (`inbox.rs`).
pub(crate) async fn open_inbox(pool: &PgPool, name: &str, open: bool) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE home_accounts SET inbox_open = $2 WHERE name = $1")
        .bind(name)
        .bind(open)
        .execute(pool)
        .await?;
    Ok(())
}

/// `PUT /v1/account/quiet {until}`: the account's devices get no pushes
/// until then, from this server or any that asks it; this server compares
/// the time itself, so they start again with no device open. New devices
/// and a renewed account are still told.
pub async fn quiet(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(q): Json<Quiet>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    sqlx::query(
        "UPDATE home_accounts SET quiet_until =
             CASE WHEN $2::bigint IS NULL THEN 'infinity' ELSE to_timestamp($2) END
         WHERE name = $1",
    )
    .bind(&name)
    .bind(q.ends())
    .execute(&app.pool)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/account/quiet`: pushes go again.
pub async fn quiet_over(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    sqlx::query("UPDATE home_accounts SET quiet_until = NULL WHERE name = $1")
        .bind(&name)
        .execute(&app.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// When a device of the account was here, as its person sees it.
#[derive(Deserialize, Serialize, Debug)]
pub struct AccountSession {
    pub device_key: String,
    /// Whether it is the one asking.
    pub current: bool,
    /// When it first signed in and was last used, in seconds since 1970. Of
    /// the use only the day is known: this is its midday (UTC), the same day
    /// nearly everywhere, or its start while that is still to come. The one
    /// asking is used now.
    pub created: i64,
    pub used: i64,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct AccountSessions {
    pub sessions: Vec<AccountSession>,
}

/// `GET /v1/account/sessions`: the last used first. A device that the chain
/// lists and that is left out here never signed in, or not for long.
pub async fn sessions(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<AccountSessions>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    type Row = (Vec<u8>, bool, i64, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT device_key, token_hash = $2,
                extract(epoch FROM signed_in_at)::bigint,
                extract(epoch FROM CASE
                    WHEN token_hash = $2 THEN now()
                    WHEN used_at = signed_in_at THEN signed_in_at
                    ELSE GREATEST(signed_in_at, date_trunc('day', used_at, 'UTC') + CASE
                        WHEN now() - date_trunc('day', used_at, 'UTC') < interval '12 hours'
                        THEN interval '0' ELSE interval '12 hours' END)
                END)::bigint AS used
         FROM account_sessions WHERE name = $1 ORDER BY used DESC, id DESC",
    )
    .bind(&name)
    .bind(bearer_hash(&headers)?)
    .fetch_all(&app.pool)
    .await?;
    let sessions = rows
        .into_iter()
        .map(|(device, current, created, used)| AccountSession {
            device_key: B64.encode(device),
            current,
            created,
            used,
        });
    Ok(Json(AccountSessions {
        sessions: sessions.collect(),
    }))
}

// -- Upkeep -----------------------------------------------------------------

/// Deletes what nobody used for long, so only by a clock that is sure.
pub async fn expire(pool: &PgPool) -> Result<(), ServerError> {
    sqlx::query(
        "DELETE FROM account_sessions
         WHERE expires_at < now() AND used_at < now() - make_interval(days => $1)",
    )
    .bind(ROW_DAYS)
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes what else goes by its age, so only by a clock that is sure.
pub(crate) async fn expire_others(pool: &PgPool) -> Result<(), ServerError> {
    for lapsed in [
        "DELETE FROM ceremonies WHERE expires_at < now()",
        "DELETE FROM tickets WHERE expires_at < now()",
        "UPDATE home_accounts SET quiet_until = NULL WHERE quiet_until <= now()",
    ] {
        sqlx::query(lapsed).execute(pool).await?;
    }
    ways::expire_places(pool).await?;
    notices::expire(pool).await?;
    Ok(())
}
