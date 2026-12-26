//! What a sign-in alone, which someone may have copied, can't have done: a
//! device's fresh signature renews its own sign-in or asks for a new
//! password, and a way in (the password, a passkey or the recovery key)
//! stands behind a move and a change of passkeys.

use std::time::Duration;

use moose_core::account::DeviceOrder;
use moose_core::address::Host;

use super::*;

/// A device that showed its key comes back for so long after its last use.
pub(crate) const RETURN_DAYS: i32 = 180;
/// A password asked for by a signed-in device waits so long...
const WAIT_DAYS: i32 = 3;
/// ...and is asked for only by one so long on the account, and so long after
/// a device was last taken off it.
const SETTLED_DAYS: i32 = 30;
/// How often the server notes that it runs (`keep_alive`). It didn't, once
/// this long times `MISSED` went by since.
pub const ALIVE_EVERY: Duration = Duration::from_secs(60);
const MISSED: u32 = 3;
/// Far more than anyone's devices and password managers.
const MAX_PASSKEYS: i64 = 20;

/// The challenge a device signs an order over.
#[derive(Deserialize, Serialize, Debug)]
pub struct Challenge {
    pub ceremony: String,
    /// 32 bytes, unpadded base64url.
    pub challenge: String,
}

/// An order (`moose_core::account::DeviceOrder`) signed in answer to the
/// challenge of `ceremony`.
#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct Ordered {
    pub ceremony: String,
    pub signature: String,
}

/// `POST /v1/account/challenge`: the same for everyone.
pub async fn challenge(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<Challenge>, Failure> {
    limit(&app, peer, &headers)?;
    let challenge: [u8; 32] = random_bytes();
    let ceremony = put_ceremony(&app.pool, "device", None, &challenge).await?;
    Ok(Json(Challenge {
        ceremony,
        challenge: B64.encode(challenge),
    }))
}

/// An order's signature and the challenge it answers, which is spent.
pub(super) struct Answer {
    challenge: [u8; 32],
    signature: Vec<u8>,
}

impl Ordered {
    /// Before anything is locked, and for good, whatever comes of it.
    pub(super) async fn take(&self, app: &App) -> Result<Answer, Failure> {
        let (_, challenge) = take_ceremony(&app.pool, "device", &self.ceremony).await?;
        Ok(Answer {
            challenge: challenge
                .try_into()
                .map_err(|_| ServerError::Corrupt("device challenge of another length".into()))?,
            signature: decode_b64(&self.signature)?,
        })
    }
}

impl Answer {
    /// Whether `device` signed `order`.
    fn by(&self, app: &App, device: &PublicKey, order: DeviceOrder<'_>) -> Result<(), Failure> {
        order
            .verify(device, &self.signature, &app.config.domain, &self.challenge)
            .map_err(|_| not_a_proved_device("do this"))
    }

    /// The device of the asking session, which must be on the account, have
    /// shown its key there and have signed `order`.
    pub(super) async fn by_asking(
        &self,
        app: &App,
        conn: &mut sqlx::PgConnection,
        name: &str,
        headers: &HeaderMap,
        order: DeviceOrder<'_>,
    ) -> Result<Vec<u8>, Failure> {
        let device = proved_device(conn, name, headers)
            .await?
            .ok_or_else(|| not_a_proved_device("do this"))?;
        let key =
            PublicKey::from_bytes(&device).map_err(|e| ServerError::Corrupt(e.to_string()))?;
        self.by(app, &key, order)?;
        Ok(device)
    }
}

#[derive(Deserialize, Serialize, Debug)]
pub struct SignedByDevice {
    pub device_key: String,
    #[serde(flatten)]
    pub ordered: Ordered,
}

/// `POST /v1/account/session/renew`, without a sign-in: a new token for the
/// device's own, which goes on otherwise as it was. Its row is its right to
/// come back, so whatever ends that ends this. The token before is dead at
/// once, and with it any copy.
pub async fn renew(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<SignedByDevice>,
) -> Result<Json<SessionBody>, Failure> {
    let device = device_key(Some(&body.device_key))?.ok_or_else(Failure::malformed)?;
    let answer = body.ordered.take(&app).await?;
    answer
        .by(&app, &device, DeviceOrder::Renew)
        .map_err(refused)?;
    let device = device.to_vec();
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM account_sessions WHERE proved_device = $1 AND device_key = $1
         GROUP BY name ORDER BY max(id) DESC",
    )
    .bind(&device)
    .fetch_all(&app.pool)
    .await?;
    for name in names {
        let mut tx = app.pool.begin().await?;
        sqlx::query("SELECT 1 FROM home_accounts WHERE name = $1 FOR UPDATE")
            .bind(&name)
            .execute(&mut *tx)
            .await?;
        let row: Option<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT s.id, s.token_hash FROM account_sessions s JOIN home_accounts a USING (name)
             WHERE s.name = $1 AND s.proved_device = $2 AND s.device_key = $2
               AND s.used_at > now() - make_interval(days => $3) AND a.suspended_at IS NULL
             ORDER BY s.id DESC LIMIT 1",
        )
        .bind(&name)
        .bind(&device)
        .bind(RETURN_DAYS)
        .fetch_optional(&mut *tx)
        .await?;
        let (Some((id, before)), Some(document)) = (row, account_document(&mut tx, &name).await?)
        else {
            continue;
        };
        if !on_account(&mut tx, &document, &device).await? {
            continue;
        }
        let token: [u8; 32] = random_bytes();
        let after = Sha256::digest(token).to_vec();
        // By the day, as `signed_in` keeps its use.
        sqlx::query(
            "UPDATE account_sessions
             SET token_hash = $2, used_at = GREATEST(signed_in_at, date_trunc('day', now(), 'UTC')),
                 created_at = GREATEST(signed_in_at, date_trunc('day', now(), 'UTC')),
                 expires_at = date_trunc('day', now(), 'UTC') + make_interval(days => $3)
             WHERE id = $1",
        )
        .bind(id)
        .bind(&after)
        .bind(SESSION_DAYS)
        .execute(&mut *tx)
        .await?;
        for table in ["account_notices", "account_notices_seen"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET session = $2 WHERE session = $1"
            )))
            .bind(&before)
            .bind(&after)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            "DELETE FROM account_sessions
             WHERE name = $1 AND device_key = $2 AND id <> $3 AND (proved_device = $2 OR id < $3)",
        )
        .bind(&name)
        .bind(&device)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        // A place someone signed in from stays one while they come from it.
        let ip = client_ip(app.config.behind_proxy, peer, &headers);
        sqlx::query(
            "UPDATE sign_in_places SET last_at = date_trunc('day', now(), 'UTC')
             WHERE name = $1 AND place = $2",
        )
        .bind(&name)
        .bind(place(&app, &name, ip))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(Json(SessionBody {
            token: B64.encode(token),
            name,
        }));
    }
    Err(Failure::not_signed_in())
}

/// One answer for whoever may not: it tells nobody which devices there are.
fn refused(failure: Failure) -> Failure {
    if failure.status == StatusCode::FORBIDDEN {
        Failure::not_signed_in()
    } else {
        failure
    }
}

// -- A way in ---------------------------------------------------------------

/// What shows that whoever asks has a way into the account, not only a
/// device signed in to it. One of them.
#[derive(Deserialize, Serialize, Debug, Default)]
pub struct Proof {
    #[serde(default)]
    pub password: Option<PasswordProof>,
    #[serde(default)]
    pub passkey: Option<PasskeyProof>,
    /// The recovery key's order for exactly this
    /// (`moose_core::account::RecoveryOrder`), unpadded base64url.
    #[serde(default)]
    pub recovery: Option<String>,
}

/// As a password sign-in ends.
#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct PasswordProof {
    pub ceremony: String,
    pub finalization: String,
}

/// As a passkey sign-in ends.
#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct PasskeyProof {
    pub ceremony: String,
    pub credential: PublicKeyCredential,
}

/// A `Proof` whose ceremony is spent.
pub(super) enum Shown {
    Password { record: Vec<u8> },
    Passkey(Box<(PublicKeyCredential, DiscoverableAuthentication)>),
    Recovery(String),
}

impl Proof {
    pub(super) async fn take(&self, app: &App, name: &str) -> Result<Shown, Failure> {
        if let Some(signature) = &self.recovery {
            return Ok(Shown::Recovery(signature.clone()));
        }
        if let Some(proof) = &self.password {
            let (of, state) = take_ceremony(&app.pool, "password-login", &proof.ceremony).await?;
            if of.as_deref() != Some(name) {
                return Err(Failure::malformed());
            }
            let record = password_proved(&state, &proof.finalization)?.to_vec();
            return Ok(Shown::Password { record });
        }
        let proof = self.passkey.as_ref().ok_or_else(Failure::malformed)?;
        let (_, state) = take_ceremony(&app.pool, "passkey-login", &proof.ceremony).await?;
        let state =
            serde_json::from_slice(&state).map_err(|e| ServerError::Corrupt(e.to_string()))?;
        Ok(Shown::Passkey(Box::new((proof.credential.clone(), state))))
    }
}

impl Shown {
    /// Whether it is a way into the account of `name`, which is locked, now.
    pub(super) async fn check(
        self,
        app: &App,
        conn: &mut sqlx::PgConnection,
        name: &str,
        order: RecoveryOrder<'_>,
        session: &[u8],
    ) -> Result<(), Failure> {
        let (credential, state) = match self {
            Self::Recovery(signature) => {
                return check_order(app, conn, name, order, &signature, session).await;
            }
            Self::Password { record } => {
                let current: Option<Vec<u8>> =
                    sqlx::query_scalar("SELECT opaque_record FROM home_accounts WHERE name = $1")
                        .bind(name)
                        .fetch_one(conn)
                        .await?;
                return match current {
                    Some(r) if Sha256::digest(&r).as_slice() == record => Ok(()),
                    _ => Err(Failure::sign_in_failed()),
                };
            }
            Self::Passkey(both) => *both,
        };
        let webauthn = &app.accounts.webauthn;
        let (user_handle, id) = webauthn
            .identify_discoverable_authentication(&credential)
            .map_err(|_| Failure::sign_in_failed())?;
        let stored: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT p.passkey FROM passkeys p JOIN home_accounts a USING (name)
             WHERE p.credential_id = $1 AND a.user_handle = $2 AND a.name = $3",
        )
        .bind(id)
        .bind(user_handle.as_bytes().as_slice())
        .bind(name)
        .fetch_optional(&mut *conn)
        .await?;
        let mut passkey: Passkey =
            serde_json::from_value(stored.ok_or_else(Failure::sign_in_failed)?)
                .map_err(|e| ServerError::Corrupt(e.to_string()))?;
        let result = webauthn
            .finish_discoverable_authentication_v2(&credential, state, &passkey)
            .map_err(|_| Failure::sign_in_failed())?;
        if passkey.update_credential(&result) == Some(true) {
            sqlx::query("UPDATE passkeys SET passkey = $2 WHERE credential_id = $1")
                .bind(AsRef::<[u8]>::as_ref(passkey.cred_id()))
                .bind(
                    serde_json::to_value(&passkey)
                        .map_err(|e| ServerError::Corrupt(e.to_string()))?,
                )
                .execute(conn)
                .await?;
        }
        Ok(())
    }
}

/// Runs `attempt`, which checks `proof`, within the limits on wrong
/// passwords where it is one: the recovery key's order is no guess.
pub(super) async fn guessed<T>(
    app: &App,
    peer: SocketAddr,
    headers: &HeaderMap,
    name: &str,
    proof: &Proof,
    attempt: impl Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    if proof.recovery.is_some() {
        attempt.await
    } else {
        limit_guesses(app, peer, headers, name, attempt).await
    }
}

// -- Moving ------------------------------------------------------------------

/// The server an account is to move to.
#[derive(Deserialize, Serialize, Debug)]
pub struct MoveAllow {
    pub to: String,
    pub proof: Proof,
}

/// `POST /v1/account/move/allow`: the asking device, which `may_move`, may
/// name the server `to` as the account's home for a day.
pub async fn move_allow(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<MoveAllow>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let to = Host::parse(&body.to).map_err(|_| Failure::malformed())?;
    let session = bearer_hash(&headers)?;
    guessed(&app, peer, &headers, &name, &body.proof, async {
        let shown = body.proof.take(&app, &name).await?;
        let mut tx = app.pool.begin().await?;
        lock_account(&mut tx, &name, &headers).await?;
        let device = may_move_now(&mut tx, &name, &headers).await?;
        let order = RecoveryOrder::Move(&to);
        shown.check(&app, &mut tx, &name, order, &session).await?;
        sqlx::query(
            "INSERT INTO moves_allowed (name, device_key, host, until)
             VALUES ($1, $2, $3, now() + interval '1 day')
             ON CONFLICT (name) DO UPDATE SET device_key = $2, host = $3, until = excluded.until",
        )
        .bind(&name)
        .bind(&device)
        .bind(to.as_str())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// Whether `device` may name `to` as the home of the account with this
/// identity key: its person showed a way in for that, or the account was
/// said to be there already.
pub(super) async fn move_allowed(
    conn: &mut sqlx::PgConnection,
    identity: &[u8],
    device: &[u8],
    to: &address::Address,
) -> Result<bool, ServerError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM moves_allowed m JOIN home_accounts a USING (name)
                        WHERE a.identity_key = $1 AND m.device_key = $2 AND m.host = $3
                          AND m.until > now())
             OR EXISTS (SELECT 1 FROM announced_moves WHERE identity_key = $1 AND address = $4)",
    )
    .bind(identity)
    .bind(device)
    .bind(to.host().as_str())
    .bind(to.to_string())
    .fetch_one(conn)
    .await?)
}

// -- A new password without the old one ---------------------------------------

#[derive(Deserialize, Serialize, Debug)]
pub struct PasswordAsk {
    /// Of `password/change/start`.
    pub change: String,
    pub upload: String,
    pub wrapped: String,
    #[serde(flatten)]
    pub ordered: Ordered,
}

/// A password that waits.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
pub struct PasswordRequest {
    /// When it was asked for and from when it counts, seconds since 1970.
    pub at: i64,
    pub due: i64,
    /// The device that asked.
    pub device_key: String,
}

/// `POST /v1/account/password/request`: a new password from a device that
/// has been on the account for a while, for someone who forgot the old one.
/// It counts after `WAIT_DAYS`, unless someone with a way in, or another
/// device, objects.
pub async fn password_request(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<PasswordAsk>,
) -> Result<Json<PasswordRequest>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let wrapped = decode_b64(&body.wrapped)?;
    if wrapped.is_empty() || wrapped.len() > MAX_WRAPPED_KEY_BYTES {
        return Err(Failure::malformed());
    }
    let upload = decode_b64(&body.upload)?;
    let record = ServerRegistration::<Suite>::finish(
        RegistrationUpload::<Suite>::deserialize(&upload).map_err(|_| Failure::malformed())?,
    )
    .serialize();
    let (changing, _) = take_ceremony(&app.pool, "password-change", &body.change).await?;
    if changing.as_ref() != Some(&name) {
        return Err(Failure::malformed());
    }
    let answer = body.ordered.take(&app).await?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let order = DeviceOrder::Password {
        upload: &upload,
        wrapped: &wrapped,
    };
    let device = answer
        .by_asking(&app, &mut tx, &name, &headers, order)
        .await?;
    let not_yet =
        |message: &str| Failure::new(StatusCode::FORBIDDEN, ErrorCode::NotPermitted, message);
    if waiting(&mut tx, &name).await?.is_some() {
        return Err(Failure::new(
            StatusCode::CONFLICT,
            ErrorCode::NotPermitted,
            "A new password waits already. Cancel that one first.",
        ));
    }
    let document = account_document(&mut tx, &name).await?;
    if document.is_none_or(|d| *d.address.host() != app.config.domain) {
        return Err(not_yet(
            "Your account moved. Set a password at its new home.",
        ));
    }
    // An account's first devices count as there for ever: then the account
    // itself has to have been here for so long.
    let (settled, removed): (bool, bool) = sqlx::query_as(
        "SELECT a.created_at < now() - make_interval(days => $3) AND EXISTS (
                    SELECT 1 FROM listed_devices l
                    WHERE l.identity_key = a.identity_key AND l.device_key = $2
                      AND l.listed_at < now() - make_interval(days => $3)),
                coalesce(a.device_removed_at > now() - make_interval(days => $3), false)
         FROM home_accounts a WHERE a.name = $1",
    )
    .bind(&name)
    .bind(&device)
    .bind(SETTLED_DAYS)
    .fetch_one(&mut *tx)
    .await?;
    if !settled {
        return Err(not_yet(
            "This device hasn't been on your account for 30 days yet. Use one that has, or your recovery key.",
        ));
    }
    if removed {
        return Err(not_yet(
            "A device was taken off your account in the last 30 days. To keep a thief from setting a password, you can't set one this way until 30 days after that. Your recovery key works now. If you removed none lately, one you removed earlier may still know your account's keys: only new keys end that, and they need your recovery key.",
        ));
    }
    let (at, due): (i64, i64) = sqlx::query_as(
        "INSERT INTO password_requests (name, instead_of, device_key, record, wrapped, due_at)
         SELECT name, sha256(a.identity_key || coalesce(a.opaque_record, '')),
                $2, $3, $4, now() + make_interval(days => $5)
         FROM home_accounts a WHERE name = $1
         RETURNING extract(epoch FROM asked_at)::bigint, extract(epoch FROM due_at)::bigint",
    )
    .bind(&name)
    .bind(&device)
    .bind(record.as_slice())
    .bind(&wrapped)
    .bind(WAIT_DAYS)
    .fetch_one(&mut *tx)
    .await?;
    let session = bearer_hash(&headers)?;
    note(&mut tx, &name, "password", &session, Some(&device), true).await?;
    tx.commit().await?;
    // The asking one too: it may have been in other hands for a moment.
    tell(&app, &name, &[]).await;
    Ok(Json(PasswordRequest {
        at,
        due,
        device_key: B64.encode(device),
    }))
}

/// `DELETE /v1/account/password/request`: any sign-in drops it.
pub async fn password_request_cancel(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    drop_password(&mut tx, &name).await?;
    tx.commit().await?;
    tell(&app, &name, &bearer_hash(&headers)?).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Serialize, Debug)]
pub struct WaitingAsk {
    #[serde(flatten)]
    pub by: SignedByDevice,
    #[serde(default)]
    pub cancel: bool,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct WaitingPassword {
    pub request: Option<PasswordRequest>,
}

/// `POST /v1/account/password/waiting`, without a sign-in: a device on the
/// account whose own ended long ago hears of a password that waits, and can
/// drop it. Not one listed only since: nobody links a device meanwhile, but
/// whoever holds the identity key can list one.
pub async fn password_waiting(
    State(app): State<Arc<App>>,
    Json(body): Json<WaitingAsk>,
) -> Result<Json<WaitingPassword>, Failure> {
    let device = device_key(Some(&body.by.device_key))?.ok_or_else(Failure::malformed)?;
    let order = if body.cancel {
        DeviceOrder::Cancel
    } else {
        DeviceOrder::Waiting
    };
    let answer = body.by.ordered.take(&app).await?;
    answer.by(&app, &device, order).map_err(refused)?;
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT a.name FROM listed_devices l JOIN home_accounts a USING (identity_key)
         WHERE l.device_key = $1",
    )
    .bind(device.to_vec())
    .fetch_all(&app.pool)
    .await?;
    for name in names {
        let mut tx = app.pool.begin().await?;
        sqlx::query("SELECT 1 FROM home_accounts WHERE name = $1 FOR UPDATE")
            .bind(&name)
            .execute(&mut *tx)
            .await?;
        let Some(document) = account_document(&mut tx, &name).await? else {
            continue;
        };
        if !on_account(&mut tx, &document, &device.to_vec()).await? {
            continue;
        }
        let before: bool = sqlx::query_scalar(
            "SELECT NOT EXISTS (
                 SELECT 1 FROM password_requests r, listed_devices l
                 WHERE r.name = $1 AND l.identity_key = $2 AND l.device_key = $3
                   AND l.listed_at >= r.asked_at)",
        )
        .bind(&name)
        .bind(document.identity_key.as_bytes().as_slice())
        .bind(device.to_vec())
        .fetch_one(&mut *tx)
        .await?;
        if !before {
            continue;
        }
        let request = request_of(&mut tx, &name).await?;
        let dropped = body.cancel && request.is_some();
        if dropped {
            drop_password(&mut tx, &name).await?;
        }
        tx.commit().await?;
        if dropped {
            tell(&app, &name, &[]).await;
        }
        return Ok(Json(WaitingPassword {
            request: request.filter(|_| !dropped),
        }));
    }
    Err(Failure::not_signed_in())
}

/// The password that waits for `name`.
pub(super) async fn request_of(
    conn: &mut sqlx::PgConnection,
    name: &str,
) -> Result<Option<PasswordRequest>, ServerError> {
    let row: Option<(i64, i64, Vec<u8>)> = sqlx::query_as(
        "SELECT extract(epoch FROM asked_at)::bigint, extract(epoch FROM due_at)::bigint, device_key
         FROM password_requests WHERE name = $1",
    )
    .bind(name)
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|(at, due, device)| PasswordRequest {
        at,
        due,
        device_key: B64.encode(device),
    }))
}

/// The device whose new password waits.
async fn waiting(
    conn: &mut sqlx::PgConnection,
    name: &str,
) -> Result<Option<Vec<u8>>, ServerError> {
    Ok(
        sqlx::query_scalar("SELECT device_key FROM password_requests WHERE name = $1")
            .bind(name)
            .fetch_optional(conn)
            .await?,
    )
}

/// Refuses `what` while a new password waits: it could take from the others
/// the time or the means to object.
pub(super) async fn none_waits(
    conn: &mut sqlx::PgConnection,
    name: &str,
    what: &str,
) -> Result<(), Failure> {
    match waiting(conn, name).await? {
        None => Ok(()),
        Some(_) => Err(waits(what)),
    }
}

fn waits(what: &str) -> Failure {
    Failure::new(
        StatusCode::CONFLICT,
        ErrorCode::NotPermitted,
        &format!("A new password waits for your account. Cancel it first, then {what}."),
    )
}

/// Someone showed a way into the account of `name`: a password that waits
/// is dropped, and what friends were asked for ends, as neither is needed.
/// The caller holds the account's row.
pub(crate) async fn way_in_shown(
    conn: &mut sqlx::PgConnection,
    name: &str,
) -> Result<(), ServerError> {
    drop_password(conn, name).await?;
    crate::helpers::end_requests(conn, name).await
}

/// Drops the password that waits for `name`, if any.
pub(crate) async fn drop_password(
    conn: &mut sqlx::PgConnection,
    name: &str,
) -> Result<(), ServerError> {
    let dropped = sqlx::query("DELETE FROM password_requests WHERE name = $1")
        .bind(name)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    if dropped > 0 {
        sqlx::query("DELETE FROM account_notices WHERE name = $1 AND asked")
            .bind(name)
            .execute(conn)
            .await?;
    }
    Ok(())
}

/// A device was taken off the account of `name`.
pub(crate) async fn note_removal(
    conn: &mut sqlx::PgConnection,
    name: &str,
) -> Result<(), ServerError> {
    sqlx::query("UPDATE home_accounts SET device_removed_at = now() WHERE name = $1")
        .bind(name)
        .execute(conn)
        .await?;
    Ok(())
}

/// The devices on the account by the document `before` that aren't by
/// `after`, and those it newly revokes: a document may only leave one out.
pub(crate) fn taken_off(before: &identity::Document, after: &identity::Document) -> Vec<Vec<u8>> {
    let listed = listed_in(after);
    let mut off: Vec<Vec<u8>> = listed_in(before)
        .into_iter()
        .filter(|d| !listed.contains(d))
        .chain(
            after
                .revoked
                .difference(&before.revoked)
                .map(|k| k.to_vec()),
        )
        .collect();
    off.sort();
    off.dedup();
    off
}

/// Whether `off` may be taken off the account of `name` by the device `by`,
/// and what follows. While a new password waits only the device that asked
/// for it goes, and with it that password, or `by` itself: false for any other.
async fn takes_off(
    conn: &mut sqlx::PgConnection,
    name: &str,
    off: &[Vec<u8>],
    by: Option<&[u8]>,
) -> Result<bool, ServerError> {
    if off.is_empty() {
        return Ok(true);
    }
    if let Some(asked) = waiting(conn, name).await? {
        if off.iter().any(|d| *d != asked && Some(d.as_slice()) != by) {
            return Ok(false);
        }
        if off.contains(&asked) {
            drop_password(conn, name).await?;
        }
    }
    note_removal(conn, name).await?;
    Ok(true)
}

/// As `takes_off`, for one who can be told.
pub(super) async fn take_off(
    conn: &mut sqlx::PgConnection,
    name: &str,
    off: &[Vec<u8>],
    by: Option<&[u8]>,
) -> Result<(), Failure> {
    if takes_off(conn, name, off, by).await? {
        Ok(())
    } else {
        Err(waits("remove the device"))
    }
}

/// Whether the document `after`, which someone brought here in place of
/// `before`, an account's, is taken; false while a new password waits that
/// it would touch. What it leaves out counts as taken off. Only one that a
/// device signed in here brought (`by`) ends sign-ins: the identity key
/// alone, which a removed device still holds, signs any document.
pub(crate) async fn document_brought(
    conn: &mut sqlx::PgConnection,
    before: &identity::Document,
    after: &identity::Document,
    by: Option<&PublicKey>,
) -> Result<bool, ServerError> {
    // The account before its document, as everywhere.
    let name: Option<String> =
        sqlx::query_scalar("SELECT name FROM home_accounts WHERE identity_key = $1 FOR UPDATE")
            .bind(after.identity_key.as_bytes().as_slice())
            .fetch_optional(&mut *conn)
            .await?;
    let Some(name) = name else {
        return Ok(true);
    };
    if before.address != after.address && waiting(conn, &name).await?.is_some() {
        return Ok(false);
    }
    let off = taken_off(before, after);
    if !takes_off(conn, &name, &off, None).await? {
        return Ok(false);
    }
    if by.is_some() {
        sqlx::query("DELETE FROM account_sessions WHERE name = $1 AND device_key = ANY($2)")
            .bind(&name)
            .bind(&off)
            .execute(&mut *conn)
            .await?;
    }
    if before.recovery != after.recovery || before.address != after.address {
        crate::helpers::forget(conn, &name).await?;
    }
    if before.recovery != after.recovery {
        crate::helpers::replaced(conn, &name).await?;
        way_in_shown(conn, &name).await?;
    }
    Ok(true)
}

/// Notes that this server runs. Where it didn't for a while, what waits for
/// somebody to object waits so much longer, as nobody could meanwhile: a
/// password, and what friends were asked for. It is noted each `every`.
async fn alive(pool: &PgPool, every: Duration) -> Result<(), ServerError> {
    let mut tx = pool.begin().await?;
    // Locked, so that of two at once only one counts the time.
    sqlx::query("SELECT 1 FROM server_alive WHERE id = 1 FOR UPDATE")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE password_requests SET due_at = due_at + (now() - GREATEST(at, asked_at))
         FROM server_alive WHERE now() - at > make_interval(secs => $1) AND asked_at < now()",
    )
    .bind((every * MISSED).as_secs_f64())
    .execute(&mut *tx)
    .await?;
    crate::helpers::wait_longer(&mut tx, every * MISSED).await?;
    sqlx::query(
        "INSERT INTO server_alive (id, at) VALUES (1, now())
         ON CONFLICT (id) DO UPDATE SET at = GREATEST(server_alive.at, now())",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// As `alive`, where that wasn't noted for a while: before something is done
/// because its time came.
pub(crate) async fn alive_now(pool: &PgPool) -> Result<(), ServerError> {
    let missed: Option<bool> = sqlx::query_scalar(
        "SELECT now() - at > make_interval(secs => $1) FROM server_alive WHERE id = 1",
    )
    .bind((ALIVE_EVERY * MISSED).as_secs_f64())
    .fetch_optional(pool)
    .await?;
    if missed == Some(true) {
        alive(pool, ALIVE_EVERY).await?;
    }
    Ok(())
}

/// Notes each `every` that this server runs, from now on.
pub async fn keep_alive(pool: &PgPool, every: Duration) {
    loop {
        if let Err(e) = alive(pool, every).await {
            tracing::warn!(error = %e, "noting that the server runs failed; trying again soon");
        }
        tokio::time::sleep(every).await;
    }
}

/// Puts the passwords in place whose wait is over; the server runs it hourly,
/// and as someone signs in to `only`.
pub(crate) async fn passwords_due(app: &App, only: Option<&str>) -> Result<(), Failure> {
    let due = "SELECT name FROM password_requests
               WHERE due_at <= now() AND ($1::text IS NULL OR name = $1)";
    let any: Vec<String> = sqlx::query_scalar(due)
        .bind(only)
        .fetch_all(&app.pool)
        .await?;
    if any.is_empty() {
        return Ok(());
    }
    alive(&app.pool, ALIVE_EVERY).await?;
    let names: Vec<String> = sqlx::query_scalar(due)
        .bind(only)
        .fetch_all(&app.pool)
        .await?;
    for name in names {
        // One that fails keeps nobody else waiting.
        if let Err(e) = password_due(app, &name).await {
            tracing::warn!(error = ?e, "putting a new password that waited in place failed; retrying in an hour");
        }
    }
    Ok(())
}

async fn password_due(app: &App, name: &str) -> Result<(), Failure> {
    let mut tx = app.pool.begin().await?;
    let suspended: Option<bool> = sqlx::query_scalar(
        "SELECT suspended_at IS NOT NULL FROM home_accounts WHERE name = $1 FOR UPDATE",
    )
    .bind(name)
    .fetch_optional(&mut *tx)
    .await?;
    let row: Option<(Vec<u8>, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT device_key, record, wrapped FROM password_requests
         WHERE name = $1 AND due_at <= now()",
    )
    .bind(name)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((device, record, wrapped)) = row else {
        return Ok(());
    };
    drop_password(&mut tx, name).await?;
    let stands = match account_document(&mut tx, name).await? {
        Some(d) if *d.address.host() == app.config.domain => {
            on_account(&mut tx, &d, &device).await?
        }
        _ => false,
    };
    if stands && suspended == Some(false) {
        set_password(&mut tx, name, &record, &wrapped).await?;
        let session: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT token_hash FROM account_sessions WHERE name = $1 AND proved_device = $2
             ORDER BY id DESC LIMIT 1",
        )
        .bind(name)
        .bind(&device)
        .fetch_optional(&mut *tx)
        .await?;
        let session = session.unwrap_or_default();
        // The device that asked is told as every other: somebody else may
        // have held it then.
        note(&mut tx, name, "password", &[], Some(&device), false).await?;
        end_unproved(&mut tx, name, &session).await?;
    }
    tx.commit().await?;
    tell(app, name, &[]).await;
    Ok(())
}

/// Puts `record` in place of the account's password, with the vault key
/// `wrapped` under it.
pub(super) async fn set_password(
    conn: &mut sqlx::PgConnection,
    name: &str,
    record: &[u8],
    wrapped: &[u8],
) -> Result<(), Failure> {
    sqlx::query("UPDATE home_accounts SET opaque_record = $2 WHERE name = $1")
        .bind(name)
        .bind(record)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "INSERT INTO vault_items (name, item, ciphertext, version) VALUES ($1, 'wrap/password', $2, 1)
         ON CONFLICT (name, item) DO UPDATE SET ciphertext = $2, version = vault_items.version + 1",
    )
    .bind(name)
    .bind(wrapped)
    .execute(conn)
    .await?;
    Ok(())
}

/// Ends every sign-in of `name` but `session` and those that showed the key
/// of a listed device.
pub(super) async fn end_unproved(
    conn: &mut sqlx::PgConnection,
    name: &str,
    session: &[u8],
) -> Result<(), Failure> {
    let listed = listed_devices(conn, name).await?;
    sqlx::query(
        "DELETE FROM account_sessions
         WHERE name = $1 AND token_hash <> $2
           AND NOT coalesce(proved_device = device_key AND device_key = ANY($3), false)",
    )
    .bind(name)
    .bind(session)
    .bind(listed)
    .execute(conn)
    .await?;
    Ok(())
}

/// Tells every sign-in of `name` but `session` of something done to the
/// account by `device`. With `asked` it is only asked for yet.
async fn note(
    conn: &mut sqlx::PgConnection,
    name: &str,
    kind: &str,
    session: &[u8],
    device: Option<&[u8]>,
    asked: bool,
) -> Result<(), ServerError> {
    sqlx::query(
        "DELETE FROM account_notices
         WHERE name = $1 AND at < now() - make_interval(days => $2) AND kind <> $3",
    )
    .bind(name)
    .bind(NOTICE_DAYS)
    .bind(crate::helpers::GIVEN)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO account_notices (name, kind, session, device_key, asked)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(name)
    .bind(kind)
    .bind(session)
    .bind(device)
    .bind(asked)
    .execute(conn)
    .await?;
    Ok(())
}

/// Has the account's devices read its notices again, open or not, but the
/// one of `session`.
async fn tell(app: &App, name: &str, session: &[u8]) {
    let identity: Result<Option<Vec<u8>>, _> =
        sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
            .bind(name)
            .fetch_optional(&app.pool)
            .await;
    if let Ok(Some(identity)) = identity
        && let Ok(identity) = PublicKey::from_bytes(&identity)
    {
        account_changed(app, identity);
    }
    app.push
        .wake_account_but(&app.pool, name, crate::push::Kind::Account, session)
        .await;
}

// -- Passkeys of an account ----------------------------------------------------

#[derive(Deserialize, Serialize, Debug)]
pub struct OwnPasskeys {
    pub passkeys: Vec<OwnPasskey>,
    /// Whether the account has a password too.
    pub password: bool,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct OwnPasskey {
    /// The credential's id, unpadded base64url.
    pub id: String,
    /// Seconds since 1970.
    pub created: i64,
}

/// `GET /v1/account/passkeys`: the account's passkeys, the oldest first.
pub async fn passkeys(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<OwnPasskeys>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let rows: Vec<(Vec<u8>, i64)> = sqlx::query_as(
        "SELECT credential_id, extract(epoch FROM created_at)::bigint FROM passkeys
         WHERE name = $1 ORDER BY created_at, credential_id",
    )
    .bind(&name)
    .fetch_all(&app.pool)
    .await?;
    let password: bool =
        sqlx::query_scalar("SELECT opaque_record IS NOT NULL FROM home_accounts WHERE name = $1")
            .bind(&name)
            .fetch_one(&app.pool)
            .await?;
    let passkeys = rows
        .into_iter()
        .map(|(id, created)| OwnPasskey {
            id: B64.encode(id),
            created,
        })
        .collect();
    Ok(Json(OwnPasskeys { passkeys, password }))
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasskeyAddStart {
    pub display_name: String,
}

/// `POST /v1/account/passkeys/start`: the options for one more passkey.
pub async fn passkey_add_start(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasskeyAddStart>,
) -> Result<Json<PasskeyRegisterStarted>, Failure> {
    limit(&app, peer, &headers)?;
    let name = signed_in(&app.pool, &headers).await?;
    let handle: Vec<u8> =
        sqlx::query_scalar("SELECT user_handle FROM home_accounts WHERE name = $1")
            .bind(&name)
            .fetch_one(&app.pool)
            .await?;
    let handle =
        Uuid::from_slice(&handle).map_err(|e| ServerError::Corrupt(format!("user handle: {e}")))?;
    let (options, state) =
        start_discoverable_registration(&app, handle, &name, &body.display_name)?;
    let state = serde_json::to_vec(&state).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let ceremony = put_ceremony(&app.pool, "passkey-add", Some(&name), &state).await?;
    Ok(Json(PasskeyRegisterStarted { ceremony, options }))
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasskeyAddFinish {
    /// Of `passkeys/start`.
    pub adding: String,
    pub credential: RegisterPublicKeyCredential,
    /// The vault key wrapped under it: the vault's item for this passkey.
    pub wrapped: String,
    pub proof: Proof,
    #[serde(flatten)]
    pub ordered: Ordered,
}

/// The vault's item with the vault key wrapped under the passkey `id`.
fn wrap_item(id: &[u8]) -> String {
    use std::fmt::Write;
    let mut item = String::from("wrap/passkey/");
    for byte in &Sha256::digest(id)[..16] {
        write!(item, "{byte:02x}").expect("writing to a string");
    }
    item
}

/// `POST /v1/account/passkeys/finish`: the new passkey signs in from now on.
/// By a device of the account and a way in there is already.
pub async fn passkey_add_finish(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasskeyAddFinish>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let session = bearer_hash(&headers)?;
    let wrapped = decode_b64(&body.wrapped)?;
    if wrapped.is_empty() || wrapped.len() > MAX_WRAPPED_KEY_BYTES {
        return Err(Failure::malformed());
    }
    let (of, state) = take_ceremony(&app.pool, "passkey-add", &body.adding).await?;
    if of.as_ref() != Some(&name) {
        return Err(Failure::malformed());
    }
    let state: PasskeyRegistration =
        serde_json::from_slice(&state).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let passkey = app
        .accounts
        .webauthn
        .finish_passkey_registration(&body.credential, &state)
        .map_err(|_| Failure::bad_request("The new passkey didn't work. Try again."))?;
    let id = AsRef::<[u8]>::as_ref(passkey.cred_id()).to_vec();
    let answer = body.ordered.take(&app).await?;
    guessed(&app, peer, &headers, &name, &body.proof, async {
        let shown = body.proof.take(&app, &name).await?;
        let mut tx = app.pool.begin().await?;
        lock_account(&mut tx, &name, &headers).await?;
        none_waits(&mut tx, &name, "add the passkey").await?;
        let order = DeviceOrder::AddPasskey(&id);
        let device = answer
            .by_asking(&app, &mut tx, &name, &headers, order)
            .await?;
        let order = RecoveryOrder::AddPasskey(&id);
        shown.check(&app, &mut tx, &name, order, &session).await?;
        let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM passkeys WHERE name = $1")
            .bind(&name)
            .fetch_one(&mut *tx)
            .await?;
        if kept >= MAX_PASSKEYS {
            return Err(Failure::new(
                StatusCode::CONFLICT,
                ErrorCode::NotPermitted,
                "Your account has 20 passkeys, the most it can. Remove one you don't use first.",
            ));
        }
        insert_passkey(&mut tx, &name, &passkey).await?;
        sqlx::query(
            "INSERT INTO vault_items (name, item, ciphertext, version) VALUES ($1, $2, $3, 1)
             ON CONFLICT (name, item) DO UPDATE SET ciphertext = $3, version = vault_items.version + 1",
        )
        .bind(&name)
        .bind(wrap_item(&id))
        .bind(&wrapped)
        .execute(&mut *tx)
        .await?;
        note(&mut tx, &name, "passkey-added", &session, Some(&device), false).await?;
        tx.commit().await?;
        Ok(())
    })
    .await?;
    tell(&app, &name, &session).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasskeyRemoval {
    pub id: String,
    pub proof: Proof,
    #[serde(flatten)]
    pub ordered: Ordered,
}

/// `POST /v1/account/passkeys/remove`: that passkey signs in no more. The
/// account keeps a passkey or a password.
pub async fn passkey_remove(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasskeyRemoval>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let session = bearer_hash(&headers)?;
    let id = decode_b64(&body.id)?;
    let answer = body.ordered.take(&app).await?;
    guessed(&app, peer, &headers, &name, &body.proof, async {
        let shown = body.proof.take(&app, &name).await?;
        let mut tx = app.pool.begin().await?;
        lock_account(&mut tx, &name, &headers).await?;
        none_waits(&mut tx, &name, "remove the passkey").await?;
        let order = DeviceOrder::RemovePasskey(&id);
        let device = answer
            .by_asking(&app, &mut tx, &name, &headers, order)
            .await?;
        let order = RecoveryOrder::RemovePasskey(&id);
        shown.check(&app, &mut tx, &name, order, &session).await?;
        let another: bool = sqlx::query_scalar(
            "SELECT opaque_record IS NOT NULL OR EXISTS (
                 SELECT 1 FROM passkeys p WHERE p.name = a.name AND p.credential_id <> $2)
             FROM home_accounts a WHERE name = $1",
        )
        .bind(&name)
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
        if !another {
            return Err(Failure::new(
                StatusCode::CONFLICT,
                ErrorCode::NotPermitted,
                "This is your only way to sign in. Set a password or add another passkey first.",
            ));
        }
        let gone = sqlx::query("DELETE FROM passkeys WHERE name = $1 AND credential_id = $2")
            .bind(&name)
            .bind(&id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if gone > 0 {
            sqlx::query("DELETE FROM vault_items WHERE name = $1 AND item = $2")
                .bind(&name)
                .bind(wrap_item(&id))
                .execute(&mut *tx)
                .await?;
            note(
                &mut tx,
                &name,
                "passkey-removed",
                &session,
                Some(&device),
                false,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    })
    .await?;
    tell(&app, &name, &session).await;
    Ok(StatusCode::NO_CONTENT)
}
