//! A renewal: one request that replaces all that lets anybody into an account
//! or opens its vault. The devices it has from then on, the password with a
//! new account code, and the whole vault under a new vault key, sealed for the
//! password, the recovery key and each of those devices. It is taken whole or
//! not at all, and only with the password or the recovery key. So whoever had
//! all that a device taken off had gets nothing of what comes after.

use std::collections::BTreeMap;

use moose_identity::account::renewal_digest;

use super::*;
use crate::delivery::ended;
use crate::push::Kind;

/// `POST /v1/account/renew/start`: a registration request for the password.
#[derive(Deserialize, Serialize, Debug)]
pub struct RenewStart {
    pub request: String,
}

/// The renewal. `base` is the version of the vault and `document` the one
/// after the account's stored document, or that one where no device comes or
/// goes.
#[derive(Deserialize, Serialize, Debug)]
pub struct Renewal {
    pub proof: signin::Proof,
    /// Of [`start`], and what ends that registration.
    pub ceremony: String,
    pub upload: String,
    pub document: String,
    pub base: i64,
    pub pieces: Vec<VaultPiece>,
    /// `said` stays as it was where it is left out.
    pub wraps: Wraps,
    /// The vault key sealed to each device that `document` lists, by its key.
    pub devices: BTreeMap<String, String>,
}

/// The answer to a renewal made from anything but the newest: another device
/// changed the account. Nothing was changed, and the person is asked again.
#[derive(Deserialize, Serialize, Debug)]
pub struct RenewConflict {
    pub code: String,
    pub message: String,
    /// The account's document now, and the vault's version.
    pub current: String,
    pub version: i64,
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
    let name = signed_in(&app.pool, &headers).await?;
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

/// A renewal, as far as it can be checked before the account is locked.
struct Checked {
    presented: Signed,
    upload: Vec<u8>,
    /// The password's wrap, which the recovery key's order names.
    wrapped: Vec<u8>,
    whole: vault::Whole,
    devices: BTreeMap<Vec<u8>, Vec<u8>>,
    base: i64,
}

fn parse(body: &Renewal) -> Result<Checked, Failure> {
    let presented =
        Signed::decode(decode_b64(&body.document)?.as_slice()).map_err(|_| Failure::malformed())?;
    let (Some(wrapped), Some(_)) = (&body.wraps.password, &body.wraps.recovery) else {
        return Err(Failure::malformed());
    };
    let devices = body
        .devices
        .iter()
        .map(|(device, sealed)| Ok((decode_b64(device)?, vault::parse_wrap(sealed)?)))
        .collect::<Result<_, Failure>>()?;
    Ok(Checked {
        presented,
        upload: decode_b64(&body.upload)?,
        wrapped: vault::parse_wrap(wrapped)?,
        whole: vault::parse_whole(&body.pieces, &body.wraps)?,
        devices,
        base: body.base,
    })
}

/// `POST /v1/account/renew`: see the module. Every sign-in ends but the asking
/// one and those that showed the key of a device that stays, and with them
/// their push addresses; those that stay are told.
pub async fn renew(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Renewal>,
) -> Result<Response, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let checked = parse(&body)?;
    let upload = RegistrationUpload::<Suite>::deserialize(&checked.upload)
        .map_err(|_| Failure::malformed())?;
    let record = ServerRegistration::<Suite>::finish(upload).serialize();
    let (of, _) = take_ceremony(&app.pool, "renew", &body.ceremony).await?;
    if of.as_deref() != Some(name.as_str()) {
        return Err(Failure::malformed());
    }
    let taken = take(&app, &headers, &name, &body.proof, checked, &record);
    signin::guessed(&app, peer, &headers, &name, &body.proof, taken).await
}

async fn take(
    app: &Arc<App>,
    headers: &HeaderMap,
    name: &str,
    proof: &signin::Proof,
    asked: Checked,
    record: &[u8],
) -> Result<Response, Failure> {
    let session = bearer_hash(headers)?;
    let shown = proof.take(app, name).await?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, name, headers).await?;
    let stored: Vec<u8> = sqlx::query_scalar(
        "SELECT i.document FROM home_accounts a JOIN identities i USING (identity_key)
         WHERE a.name = $1 FOR UPDATE OF i",
    )
    .bind(name)
    .fetch_one(&mut *tx)
    .await?;
    let stored_signed =
        Signed::decode(stored.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let known = KnownIdentity::first_seen(&stored_signed)
        .map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let current = known.document().clone();
    let document = identity::verify_document(&asked.presented).map_err(|_| Failure::malformed())?;
    let same = document.digest == current.digest;
    let version = vault::version_of(&mut tx, name).await?;
    // Before the proof is looked at: a renewal that came first changed the
    // password too, and this person's was right.
    if asked.base != version || !(same || document.version > current.version) {
        let conflict = RenewConflict {
            code: code_name(ErrorCode::StaleHead),
            message: "Your account changed on another device. Look at your devices again.".into(),
            current: B64.encode(&stored),
            version,
        };
        return Ok((StatusCode::CONFLICT, Json(conflict)).into_response());
    }
    follows(known, &asked.presented, same)?;
    let named = sqlx::query_scalar::<_, Option<Vec<u8>>>(
        "SELECT device_key FROM account_sessions WHERE token_hash = $1",
    )
    .bind(&session)
    .fetch_one(&mut *tx)
    .await?;
    check_devices(&current, &document, named.as_deref(), &asked.devices)?;

    let by_recovery = matches!(shown, signin::Shown::Recovery(_));
    let digest = renewal_digest(&asked.presented, &asked.upload, &asked.wrapped);
    let order = RecoveryOrder::Renew(&digest);
    match shown {
        // A server put back to a backup may pin the key before: the document
        // follows from its own by that key's word, so either is the person's.
        signin::Shown::Recovery(signature) => {
            let signature = decode_b64(&signature)?;
            let by = |key: &PublicKey| {
                let server = &app.config.domain;
                order.verify(key, &signature, server, &session).is_ok()
            };
            if !by(&current.recovery.sign_key) && !by(&document.recovery.sign_key) {
                return Err(not_recovery_key());
            }
        }
        password => password.check(app, &mut tx, name, order, &session).await?,
    }

    let off = signin::taken_off(&current, &document);
    let asking = proved_device(&mut tx, name, headers).await?;
    let identity = document.identity_key;
    let erased = match &asking {
        _ if by_recovery => off.clone(),
        Some(asking) => erasable(&mut tx, identity.as_bytes(), asking, &off).await?,
        None => Vec::new(),
    };
    if !same {
        crate::identity::update_stored_document(&mut tx, &document, &asked.presented).await?;
        for listing in [&current, &document] {
            crate::identity::note_listed(&mut tx, listing).await?;
        }
    }
    sqlx::query("UPDATE home_accounts SET opaque_record = $2 WHERE name = $1")
        .bind(name)
        .bind(record)
        .execute(&mut *tx)
        .await?;
    let recovery = &document.recovery.sign_key;
    vault::replace(&mut tx, name, asked.whole, recovery, &asked.devices).await?;
    // Sign-ins under way began with the password from before.
    sqlx::query("DELETE FROM ceremonies WHERE name = $1")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    note_password_change(&mut tx, name, &session).await?;
    end_unproved(&mut tx, name, &session).await?;
    leave(&mut tx, name, &identity, &off, &erased).await?;
    ended::raise(&mut tx, ended::By::Member(&identity)).await?;

    let gone: Vec<PublicKey> = off
        .iter()
        .filter_map(|device| PublicKey::from_bytes(device).ok())
        .collect();
    let (owner, told, by) = (app.clone(), name.to_owned(), session.clone());
    told::commit_and_tell(&app.pool, tx, async move {
        owner.events.devices_revoked(identity, gone);
        tell_account(&owner, &told, Kind::Account, &by).await;
    })
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Refuses a document that isn't the account's next one.
fn follows(mut known: KnownIdentity, presented: &Signed, same: bool) -> Result<(), Failure> {
    if same {
        return Ok(());
    }
    let address = known.document().address.clone();
    match known.offer_document(presented) {
        Ok(_) => {}
        Err(
            IdentityError::NotCurrentIdentity
            | IdentityError::RecoveryMismatch
            | IdentityError::Disputed,
        ) => return Err(not_the_accounts()),
        Err(_) => return Err(Failure::malformed()),
    }
    let document = known.document();
    if identity::version_leaps(document.version, now_seconds()) {
        return Err(Failure::bad_request(crate::community::CLOCK_MAY_BE_WRONG));
    }
    if document.address != address {
        return Err(Failure::bad_request(&format!(
            "The identity document must name {address}."
        )));
    }
    Ok(())
}

/// The device `named` by the asking session stays, each device that stays has
/// the vault key sealed to it, and no other.
fn check_devices(
    current: &identity::Document,
    document: &identity::Document,
    named: Option<&[u8]>,
    sealed: &BTreeMap<Vec<u8>, Vec<u8>>,
) -> Result<(), Failure> {
    let mut listed = listed_in(document);
    if !named.is_some_and(|named| listed.iter().any(|d| d == named)) {
        return Err(Failure::bad_request(
            "The device that renews the account has to stay on it.",
        ));
    }
    listed.sort();
    if !listed.iter().eq(sealed.keys()) {
        return Err(Failure::bad_request(
            "The vault key is sealed to each of the account's devices, and to no other.",
        ));
    }
    if badly_named(current, document) {
        return Err(bad_device_name());
    }
    Ok(())
}

/// Ends every sign-in of `name` but `session` and those that showed the key
/// of a listed device.
async fn end_unproved(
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

/// The devices `off` aren't on the account of `name` any more: what they left
/// here for others goes. Those `erased` delete what they kept on this server's
/// word. Each other one keeps its remote-wipe share, without which it couldn't
/// open that.
async fn leave(
    conn: &mut sqlx::PgConnection,
    name: &str,
    identity: &PublicKey,
    off: &[Vec<u8>],
    erased: &[Vec<u8>],
) -> Result<(), Failure> {
    forget_devices(conn, name, identity, off).await?;
    sqlx::query(
        "INSERT INTO signed_out_devices (identity_key, device_key)
         SELECT $1, unnest($2::bytea[]) ON CONFLICT DO NOTHING",
    )
    .bind(identity.as_bytes().as_slice())
    .bind(off)
    .execute(&mut *conn)
    .await?;
    // Past the most that are kept, one is only signed out.
    sqlx::query(
        "INSERT INTO removed_devices (identity_key, device_key)
         SELECT $1, unnest($2::bytea[])
         WHERE (SELECT count(*) FROM removed_devices WHERE identity_key = $1) < $3
         ON CONFLICT DO NOTHING",
    )
    .bind(identity.as_bytes().as_slice())
    .bind(erased)
    .bind(MAX_REMOVED)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM device_locks WHERE name = $1 AND device_key = ANY($2)")
        .bind(name)
        .bind(erased)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Ends the sign-ins of `devices`, which left the account of `name`, with
/// their push addresses, and deletes the vault key sealed to them and the key
/// packages by which others would let them into a group: not those of a device
/// that another account lists too, as anyone can list any.
pub(super) async fn forget_devices(
    conn: &mut sqlx::PgConnection,
    name: &str,
    identity: &PublicKey,
    devices: &[Vec<u8>],
) -> Result<(), ServerError> {
    for of_account in [
        "DELETE FROM account_sessions
         WHERE name = $1 AND (device_key = ANY($2) OR proved_device = ANY($2))",
        "DELETE FROM device_wraps WHERE name = $1 AND device_key = ANY($2)",
    ] {
        sqlx::query(of_account)
            .bind(name)
            .bind(devices)
            .execute(&mut *conn)
            .await?;
    }
    for of_device in [
        "DELETE FROM key_packages p WHERE device_key = ANY($1) AND NOT EXISTS (
             SELECT 1 FROM listed_devices l
             WHERE l.device_key = p.device_key AND l.identity_key <> $2)",
        "DELETE FROM push_wakes w WHERE device = ANY($1) AND NOT EXISTS (
             SELECT 1 FROM listed_devices l
             WHERE l.device_key = w.device AND l.identity_key <> $2)",
    ] {
        sqlx::query(of_device)
            .bind(devices)
            .bind(identity.as_bytes().as_slice())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}
