//! A renewal: one request that replaces all that lets anybody into an account
//! or opens its vault. A signed step takes devices off and brings the
//! password's new key, and with it come the password's record with a new
//! account code, and the whole vault under a new vault key, sealed for the
//! password, the recovery key and each device that stays. It is taken whole or
//! not at all. The chain's rules want the password or the recovery key for the
//! step, and the step names all the rest by its hash. So whoever had all that
//! a device taken off had gets nothing of what comes after.

use std::collections::BTreeMap;

use moose_identity::account::kept;
use moose_identity::chain::AccountState;

use super::*;
use changes::{conflict, read_step};
use vault::VaultPiece;

/// `POST /v1/account/renew/start`: a registration request for the password.
#[derive(Deserialize, Serialize, Debug)]
pub struct RenewStart {
    pub request: String,
}

/// The renewal. `base` is the version of the vault it was made from.
#[derive(Deserialize, Serialize, Debug)]
pub struct Renewal {
    /// Of [`start`], and what ends that registration.
    pub ceremony: String,
    pub upload: String,
    /// An `Account` (protobuf) with the one step, unpadded base64url.
    pub steps: String,
    pub base: i64,
    pub pieces: Vec<VaultPiece>,
    pub wraps: Wraps,
    /// The vault key sealed to each device that is listed from then on, by its
    /// key.
    pub devices: BTreeMap<String, String>,
}

/// Begins the registration of the password with its new account code, the same
/// password or another.
pub async fn start(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<RenewStart>,
) -> Result<Json<OpaqueStarted>, Failure> {
    limit(&app, peer, &headers)?;
    let (name, _) = sessions::asking(&app.pool, &headers).await?;
    let request = RegistrationRequest::<Suite>::deserialize(&decode_b64(&body.request)?)
        .map_err(|_| Failure::malformed())?;
    let started =
        ServerRegistration::<Suite>::start(&app.accounts.opaque, request, name.as_bytes())
            .map_err(|_| Failure::malformed())?;
    let ceremony = put_ceremony(&app.pool, "renew", Some(&name), &[]).await?;
    Ok(Json(OpaqueStarted {
        ceremony,
        response: B64.encode(started.message.serialize()),
    }))
}

fn read_record(text: &str) -> Result<Vec<u8>, Failure> {
    let upload = RegistrationUpload::<Suite>::deserialize(&decode_b64(text)?)
        .map_err(|_| Failure::malformed())?;
    Ok(ServerRegistration::<Suite>::finish(upload)
        .serialize()
        .to_vec())
}

/// `POST /v1/account/renew` (a session or a ticket): see the module. The
/// devices that stay are told.
pub async fn renew(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Renewal>,
) -> Result<Response, Failure> {
    let (name, _) = sessions::asking(&app.pool, &headers).await?;
    let given = read_account(&body.steps)?;
    let step = read_step(&given)?;
    if step.password.is_none() || step.secrets.is_none() {
        return Err(Failure::malformed());
    }
    let whole = vault::parse_whole(&body.pieces, &body.wraps)?;
    let sealed = vault::parse_devices(&body.devices)?;
    let record = read_record(&body.upload)?;
    let (of, _) = take_ceremony(&app.pool, "renew", &body.ceremony).await?;
    if of.as_deref() != Some(name.as_str()) {
        return Err(Failure::malformed());
    }
    let now = now_seconds();
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let held = steps::named(&mut tx, &name).await?;
    if step.account != held.account().as_bytes() {
        return Err(Failure::malformed());
    }
    if step.previous != *held.head() || body.base != vault::version_of(&mut tx, &name).await? {
        return conflict(&mut tx, &name, &held).await;
    }
    let taken = steps::take(&mut tx, &given, None, false, now).await?;
    let steps::Taken::New(changed) = taken else {
        return conflict(&mut tx, &name, &held).await;
    };
    let chain = &changed.chain;
    whole.fits(chain, &record, now)?;
    vault::check_sealed(chain, &sealed)?;
    set_record(&mut tx, &name, &record).await?;
    vault::replace(&mut tx, &name, whole, &sealed).await?;
    // Sign-ins under way began with the password from before.
    sqlx::query("DELETE FROM ceremonies WHERE name = $1")
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    sessions::end_tickets(&mut tx, &name).await?;
    steps::commit(&app, tx, changed).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn set_record(
    tx: &mut sqlx::PgConnection,
    name: &str,
    record: &[u8],
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE home_accounts SET opaque_record = $2 WHERE name = $1")
        .bind(name)
        .bind(record)
        .execute(tx)
        .await?;
    Ok(())
}

/// Whether `wraps` and `record` are what the newest renewal in `chain` says
/// was put here with it.
pub(super) fn fits(chain: &AccountState, record: &[u8], wraps: &vault::Ways) -> bool {
    let of = |way: &Option<Vec<u8>>| way.clone().unwrap_or_default();
    let hash = kept(
        record,
        &of(&wraps.password),
        &of(&wraps.recovery),
        &of(&wraps.waiting),
    );
    chain.secrets().is_some_and(|secrets| secrets.kept == hash)
}

/// What a restore lost of the last renewal, as one of the account's devices
/// keeps it or makes it anew. `base` is the version of the vault here.
#[derive(Deserialize, Serialize, Debug)]
pub struct LastRenewal {
    pub record: String,
    pub base: i64,
    pub pieces: Vec<VaultPiece>,
    pub wraps: Wraps,
    pub devices: BTreeMap<String, String>,
}

/// `PUT /v1/account/kept`: gives back the password's record, the vault and
/// its key's wraps that a restore lost, after the step that names them.
pub async fn give_kept(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<LastRenewal>,
) -> Result<Response, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let record = read_record(&body.record)?;
    let whole = vault::parse_whole(&body.pieces, &body.wraps)?;
    let sealed = vault::parse_devices(&body.devices)?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let chain = steps::named(&mut tx, &name).await?;
    if body.base != vault::version_of(&mut tx, &name).await? {
        return conflict(&mut tx, &name, &chain).await;
    }
    whole.fits(&chain, &record, now_seconds())?;
    vault::check_sealed(&chain, &sealed)?;
    set_record(&mut tx, &name, &record).await?;
    vault::replace(&mut tx, &name, whole, &sealed).await?;
    commit_changed(&app, tx, *chain.account()).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Ends the sign-ins of `devices`, which left the account of `name`, with
/// their push addresses, and deletes the vault key sealed to them, their
/// remote-wipe shares and what [`forget_keys`] does.
pub(super) async fn forget_devices(
    conn: &mut sqlx::PgConnection,
    name: &str,
    devices: &[PublicKey],
) -> Result<(), sqlx::Error> {
    if devices.is_empty() {
        return Ok(());
    }
    let keys: Vec<Vec<u8>> = devices.iter().map(PublicKey::to_vec).collect();
    for of_account in [
        "DELETE FROM account_sessions WHERE name = $1 AND device_key = ANY($2)",
        "DELETE FROM device_wraps WHERE name = $1 AND device_key = ANY($2)",
        "DELETE FROM device_locks WHERE name = $1 AND device_key = ANY($2)",
    ] {
        sqlx::query(of_account)
            .bind(name)
            .bind(&keys)
            .execute(&mut *conn)
            .await?;
    }
    forget_keys(conn, devices).await
}

/// Deletes the key packages by which others would let `devices` into a group,
/// and what would wake them.
pub(super) async fn forget_keys(
    conn: &mut sqlx::PgConnection,
    devices: &[PublicKey],
) -> Result<(), sqlx::Error> {
    if devices.is_empty() {
        return Ok(());
    }
    let keys: Vec<Vec<u8>> = devices.iter().map(PublicKey::to_vec).collect();
    for of_device in [
        "DELETE FROM key_packages WHERE device_key = ANY($1)",
        "DELETE FROM push_wakes WHERE device = ANY($1)",
    ] {
        sqlx::query(of_device)
            .bind(&keys)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}
