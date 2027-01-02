//! What was done to an account, for its other devices to tell the person: each
//! belongs to the step that did it, so the chain says which devices were
//! there before it.

use moose_identity::account::verify_notice_answer;
use moose_identity::chain::AccountState;

use super::*;
use crate::push::Kind;

/// Notices of one kind that one answer lists, the newest first, and that are
/// kept: so many new devices never hide a changed password.
const NOTICES_LISTED: i64 = 20;
/// They are told for so long.
const NOTICE_DAYS: i32 = 180;

/// Something done to the account that its other devices are told of.
#[derive(Serialize, Deserialize, Debug)]
pub struct AccountNotice {
    pub id: i64,
    /// `password`: the account was renewed, with a new password or the same
    /// and a new account code. `sign-in`: a device came onto it. An app leaves
    /// out a kind it doesn't know.
    pub kind: String,
    /// The device that came, or that renewed the account.
    pub device_key: String,
    /// The device whose step it was: the new one itself, where it came by the
    /// password or the recovery key.
    pub by: String,
    /// Seconds since 1970.
    pub at: i64,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct AccountNotices {
    pub notices: Vec<AccountNotice>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct NoticesSeen {
    pub ids: Vec<i64>,
    /// The device's signature over `ids`
    /// (`moose_identity::account::sign_notice_answer`), unpadded base64url:
    /// answers for the account's other devices too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

/// Keeps what the steps of `chain` after the first `common` did to the account
/// of `name`, for its other devices. Says whom to wake for the newest.
pub(super) async fn note_steps(
    tx: &mut sqlx::PgConnection,
    name: &str,
    chain: &AccountState,
    common: usize,
) -> Result<Option<(Kind, PublicKey)>, ServerError> {
    let mut newest = None;
    for (number, signed) in chain.steps().iter().enumerate().skip(common.max(1)) {
        let corrupt = |e: &dyn std::fmt::Display| ServerError::Corrupt(e.to_string());
        let step = pb::AccountStep::decode(signed.body.as_slice()).map_err(|e| corrupt(&e))?;
        let by = PublicKey::from_bytes(&step.signer).map_err(|e| corrupt(&e))?;
        let (kind, push, device) = match step.add.first() {
            _ if step.secrets.is_some() => ("password", Kind::Account, &step.signer),
            Some(added) => ("sign-in", Kind::SignIn, &added.key),
            None => continue,
        };
        sqlx::query(
            "INSERT INTO account_notices (name, kind, step, by_device, device_key)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(name)
        .bind(kind)
        .bind(number as i32)
        .bind(by.as_bytes().as_slice())
        .bind(device)
        .execute(&mut *tx)
        .await?;
        newest = Some((push, by));
    }
    if newest.is_some() {
        sqlx::query(
            "DELETE FROM account_notices WHERE id IN (
                 SELECT id FROM account_notices WHERE name = $1 AND kind = 'sign-in'
                 ORDER BY id DESC OFFSET $2)",
        )
        .bind(name)
        .bind(NOTICES_LISTED)
        .execute(tx)
        .await?;
    }
    Ok(newest)
}

/// Forgets what steps from `number` on did: others took their place.
pub(super) async fn forget_from(
    tx: &mut sqlx::PgConnection,
    name: &str,
    number: usize,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM account_notices WHERE name = $1 AND step >= $2")
        .bind(name)
        .bind(number as i32)
        .execute(tx)
        .await?;
    Ok(())
}

/// `GET /v1/account/notices`: what the asking device has yet to answer, of
/// what was done since it came.
pub async fn notices(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<AccountNotices>, Failure> {
    let (name, device) = sessions::device_of(&app.pool, &headers).await?;
    let mut conn = app.pool.acquire().await?;
    let chain = steps::named(&mut conn, &name).await?;
    let Some(here) = chain.device(&device) else {
        return Err(Failure::not_signed_in());
    };
    type Row = (i64, String, Vec<u8>, Vec<u8>, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, kind, device_key, by_device, at FROM (
             SELECT n.id, n.kind, n.device_key, n.by_device, extract(epoch FROM n.at)::bigint AS at,
                    row_number() OVER (PARTITION BY n.kind ORDER BY n.id DESC) AS nth
             FROM account_notices n
             WHERE n.name = $1 AND n.by_device <> $2 AND n.step > $5
               AND n.at > now() - make_interval(days => $3)
               AND n.answered_by IS NULL
               AND NOT EXISTS (SELECT 1 FROM account_notices_seen s
                               WHERE s.notice = n.id AND s.device_key = $2)
         ) unanswered
         WHERE nth <= $4 ORDER BY id DESC",
    )
    .bind(&name)
    .bind(device.to_vec())
    .bind(NOTICE_DAYS)
    .bind(NOTICES_LISTED)
    .bind(here.added_in as i32)
    .fetch_all(&mut *conn)
    .await?;
    let notices = rows
        .into_iter()
        .map(|(id, kind, device, by, at)| AccountNotice {
            id,
            kind,
            device_key: B64.encode(device),
            by: B64.encode(by),
            at,
        });
    Ok(Json(AccountNotices {
        notices: notices.collect(),
    }))
}

/// `POST /v1/account/notices/seen`: the asking device answered `ids`; the
/// account's others are still told. But that a device came is answered for
/// all of them by one that was there before it and signs its answer.
pub async fn notices_seen(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<NoticesSeen>,
) -> Result<StatusCode, Failure> {
    let (name, device) = sessions::device_of(&app.pool, &headers).await?;
    if body.ids.len() > 2 * NOTICES_LISTED as usize {
        return Err(Failure::malformed());
    }
    sqlx::query(
        "INSERT INTO account_notices_seen (notice, device_key)
         SELECT id, $2 FROM account_notices WHERE name = $1 AND id = ANY($3)
         ON CONFLICT DO NOTHING",
    )
    .bind(&name)
    .bind(device.to_vec())
    .bind(&body.ids)
    .execute(&app.pool)
    .await?;
    let Some(signature) = &body.signature else {
        return Ok(StatusCode::NO_CONTENT);
    };
    verify_notice_answer(
        &device,
        &decode_b64(signature)?,
        &app.config.domain,
        &body.ids,
    )
    .map_err(|_| Failure::malformed())?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let chain = steps::named(&mut tx, &name).await?;
    let Some(here) = chain.device(&device) else {
        return Err(Failure::not_signed_in());
    };
    let answered = sqlx::query(
        "UPDATE account_notices SET answered_by = $2
         WHERE name = $1 AND kind = 'sign-in' AND id = ANY($3) AND answered_by IS NULL
           AND step > $4",
    )
    .bind(&name)
    .bind(device.to_vec())
    .bind(&body.ids)
    .bind(here.added_in as i32)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if answered > 0 {
        commit_changed(&app, tx, *chain.account()).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes what is told no longer.
pub(super) async fn expire(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM account_notices WHERE at < now() - make_interval(days => $1)")
        .bind(NOTICE_DAYS)
        .execute(pool)
        .await?;
    Ok(())
}
