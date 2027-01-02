//! A step by request: a device that comes onto the account, one that leaves
//! it, a new name. What takes the ways in or the vault's key along is a
//! renewal (`renew`). And the account's chain as anybody may read it, and its
//! end.

use std::collections::BTreeMap;

use moose_identity::chain::{AccountState, WayKind, step_hash};
use moose_identity::ways::WayOrder;

use super::*;
use sessions::Asking;

/// A step that follows on the chain this server holds.
#[derive(Deserialize, Serialize, Debug)]
pub struct StepPut {
    /// An `Account` (protobuf) with the one step, unpadded base64url.
    pub steps: String,
    /// The vault key sealed to the device that the step adds, by its key.
    #[serde(default)]
    pub devices: BTreeMap<String, String>,
}

/// The answer to a step made from anything but the newest: another device
/// changed the account. Nothing was changed.
#[derive(Deserialize, Serialize, Debug)]
pub struct StepConflict {
    pub code: String,
    pub message: String,
    /// The account's chain now: an `Account` (protobuf), unpadded base64url.
    pub steps: String,
    /// The vault's version now.
    pub version: i64,
}

pub(super) async fn conflict(
    conn: &mut sqlx::PgConnection,
    name: &str,
    chain: &AccountState,
) -> Result<Response, Failure> {
    let conflict = StepConflict {
        code: code_name(ErrorCode::StaleHead),
        message: "Your account changed on another device. Look at your devices again.".into(),
        steps: B64.encode(chain.to_proto(0).encode_to_vec()),
        version: vault::version_of(conn, name).await?,
    };
    Ok((StatusCode::CONFLICT, Json(conflict)).into_response())
}

/// What `text` holds of an account's chain.
pub(super) fn read_account(text: &str) -> Result<pb::Account, Failure> {
    pb::Account::decode(decode_b64(text)?.as_slice()).map_err(|_| Failure::malformed())
}

/// The one step a request brings.
pub(super) fn read_step(given: &pb::Account) -> Result<pb::AccountStep, Failure> {
    let [signed] = given.steps.as_slice() else {
        return Err(Failure::malformed());
    };
    pb::AccountStep::decode(signed.body.as_slice()).map_err(|_| Failure::malformed())
}

/// `POST /v1/account/steps` (a session or a ticket): one step. A ticket ends
/// with it.
pub async fn send(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<StepPut>,
) -> Result<Response, Failure> {
    let (name, asking) = sessions::asking(&app.pool, &headers).await?;
    let given = read_account(&body.steps)?;
    let step = read_step(&given)?;
    if step.password.is_some() || step.recovery.is_some() || step.secrets.is_some() {
        return Err(Failure::bad_request(
            "New keys come with the vault and the password they belong to.",
        ));
    }
    let sealed = vault::parse_devices(&body.devices)?;
    if !step.add.iter().map(|add| &add.key).eq(sealed.keys()) {
        return Err(Failure::bad_request(
            "The vault key is sealed to the device that comes, and to no other.",
        ));
    }
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let held = steps::named(&mut tx, &name).await?;
    // Sent again after its answer was lost.
    if step_hash(&given.steps[0].body) == *held.head() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    if step.account != held.account().as_bytes() {
        return Err(Failure::malformed());
    }
    if step.previous != *held.head() {
        return conflict(&mut tx, &name, &held).await;
    }
    let taken = steps::take(&mut tx, &given, None, false, now_seconds()).await?;
    let steps::Taken::New(changed) = taken else {
        return conflict(&mut tx, &name, &held).await;
    };
    vault::seal_to(&mut tx, &name, &sealed).await?;
    if matches!(asking, Asking::Ticket) {
        sessions::end_tickets(&mut tx, &name).await?;
    }
    steps::commit(&app, tx, changed).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// -- The end of an account ------------------------------------------------------

/// An order of the password or the recovery key that the account is deleted
/// (`WayOrder::Delete`), in answer to a challenge.
#[derive(Deserialize, Serialize, Debug)]
pub struct AccountDeletion {
    pub ceremony: String,
    pub signature: String,
    /// Only says whether the order would be carried out, so that the app
    /// leaves communities for no order that isn't. The challenge stays good.
    #[serde(default)]
    pub check: bool,
}

/// `POST /v1/account/delete` (session required): deletes the account by the
/// order of one of its ways, so that nobody can who only holds a device. Its
/// devices are told to delete what they kept. The owner of the community here
/// is refused: nobody could manage it afterwards.
pub async fn delete(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<AccountDeletion>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let challenge = match body.check {
        true => sessions::look_at_challenge(&app, &body.ceremony).await?,
        false => sessions::take_challenge(&app, &body.ceremony).await?,
    };
    let signature = decode_b64(&body.signature)?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let chain = steps::named(&mut tx, &name).await?;
    let either = [WayKind::Password, WayKind::Recovery];
    let order = WayOrder::Delete;
    if !ways::ordered(&app, &chain, order, &either, &signature, &challenge) {
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            "That isn't this account's password or recovery key.",
        ));
    }
    if crate::operator::owns(&app.community, chain.account().as_bytes()).await {
        return Err(Failure::new(
            StatusCode::CONFLICT,
            ErrorCode::NotPermitted,
            "You own a community on this server. Hand it over to another member first, or ask whoever runs the server to delete your account: without an owner, nobody could manage it.",
        ));
    }
    if body.check {
        return Ok(StatusCode::NO_CONTENT);
    }
    crate::operator::erase(&mut tx, &name, true).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// -- The chain, for anybody ------------------------------------------------------

fn shown(chain: &AccountState) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/x-protobuf"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        chain.to_proto(0).encode_to_vec(),
    )
        .into_response()
}

/// `GET /.well-known/moose/id/{name}`: the chain of a user whose home is this
/// server, as an `Account` (protobuf). Any site may read it.
pub async fn by_name(State(app): State<Arc<App>>, Path(name): Path<String>) -> Response {
    // Names are stored lowercase; one that cannot exist is simply not found.
    let name = address::parse_name(&name).unwrap_or_default();
    let read = async {
        let mut conn = app.pool.acquire().await?;
        let here: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM home_accounts WHERE name = $1)")
                .bind(&name)
                .fetch_one(&mut *conn)
                .await?;
        match here {
            true => steps::named(&mut conn, &name).await.map(Some),
            false => Ok::<_, ServerError>(None),
        }
    };
    match read.await {
        Ok(Some(chain)) => shown(&chain),
        Ok(None) => no_such_thing(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// `GET /.well-known/moose/account/{id}`: the same by the account's id
/// (unpadded base64url), for a device that isn't let in any more and looks for
/// itself whether the account took it off. 410 for an account whose person
/// deleted it here, so that each device deletes what it kept.
pub async fn by_id(State(app): State<Arc<App>>, Path(id): Path<String>) -> Response {
    let Ok(id) = key(&id) else {
        return no_such_thing();
    };
    let read = async {
        let ordered: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM closed_identities
                            WHERE key_hash = sha256($1) AND ordered)",
        )
        .bind(id.as_bytes().as_slice())
        .fetch_one(&app.pool)
        .await?;
        Ok::<_, ServerError>((ordered, steps::held(&app.pool, &id).await?))
    };
    match read.await {
        Ok((true, _)) => Failure::new(
            StatusCode::GONE,
            ErrorCode::NotFound,
            "This account was deleted.",
        )
        .into_response(),
        Ok((false, Some(chain))) => shown(&chain),
        Ok((false, None)) => no_such_thing(),
        Err(e) => Failure::from(e).into_response(),
    }
}
