//! What a sign-in alone, which someone may have copied, can't have done: a
//! device's fresh signature renews its own sign-in, and a way in (the password or the recovery key) stands behind a
//! move.

use moose_identity::account::DeviceOrder;
use moose_identity::address::Host;

use super::*;

/// A device that showed its key comes back for so long after its last use.
pub(crate) const RETURN_DAYS: i32 = 180;

/// The challenge a device signs an order over.
#[derive(Deserialize, Serialize, Debug)]
pub struct Challenge {
    pub ceremony: String,
    /// 32 bytes, unpadded base64url.
    pub challenge: String,
}

/// An order (`moose_identity::account::DeviceOrder`) signed in answer to the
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
    /// The recovery key's order for exactly this
    /// (`moose_identity::account::RecoveryOrder`), unpadded base64url.
    #[serde(default)]
    pub recovery: Option<String>,
}

/// As a password sign-in ends.
#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct PasswordProof {
    pub ceremony: String,
    pub finalization: String,
}

/// A `Proof` whose ceremony is spent.
pub(super) enum Shown {
    Password { record: Vec<u8> },
    Recovery(String),
}

impl Proof {
    pub(super) async fn take(&self, app: &App, name: &str) -> Result<Shown, Failure> {
        if let Some(signature) = &self.recovery {
            return Ok(Shown::Recovery(signature.clone()));
        }
        let proof = self.password.as_ref().ok_or_else(Failure::malformed)?;
        let (of, state) = take_ceremony(&app.pool, "password-login", &proof.ceremony).await?;
        if of.as_deref() != Some(name) {
            return Err(Failure::malformed());
        }
        let record = password_proved(&state, &proof.finalization)?.to_vec();
        Ok(Shown::Password { record })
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
        match self {
            Self::Recovery(signature) => {
                check_order(app, conn, name, order, &signature, session).await
            }
            Self::Password { record } => {
                let current: Option<Vec<u8>> =
                    sqlx::query_scalar("SELECT opaque_record FROM home_accounts WHERE name = $1")
                        .bind(name)
                        .fetch_one(conn)
                        .await?;
                match current {
                    Some(r) if Sha256::digest(&r).as_slice() == record => Ok(()),
                    _ => Err(Failure::sign_in_failed()),
                }
            }
        }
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

// -- Documents from elsewhere -------------------------------------------------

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

/// What follows from the document `after`, which someone brought here in place
/// of `before`, an account's: the devices it leaves out are taken off. Only
/// one that a device signed in here brought (`by`) ends sign-ins: the identity
/// key alone, which a removed device still holds, signs any document.
pub(crate) async fn document_brought(
    conn: &mut sqlx::PgConnection,
    before: &identity::Document,
    after: &identity::Document,
    by: Option<&PublicKey>,
) -> Result<(), ServerError> {
    // The account before its document, as everywhere.
    let name: Option<String> =
        sqlx::query_scalar("SELECT name FROM home_accounts WHERE identity_key = $1 FOR UPDATE")
            .bind(after.identity_key.as_bytes().as_slice())
            .fetch_optional(&mut *conn)
            .await?;
    if let (Some(name), Some(_)) = (name, by) {
        let off = taken_off(before, after);
        forget_devices(conn, &name, &after.identity_key, &off).await?;
    }
    Ok(())
}
