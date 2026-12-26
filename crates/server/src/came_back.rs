//! What a version up to 0.15.2, gone back to on this database for a while,
//! left untrue: it changes passwords, keys, devices and sign-ins without
//! knowing what they end since 0.16.0. This version makes good for that when
//! it starts, before it answers anybody or lets anything come due. It goes by
//! what is in the tables, never by which version ran: after this version's
//! own writes there is nothing to do.

use sqlx::{PgConnection, PgPool};

use crate::account::signin;
use crate::error::ServerError;
use crate::helpers;

/// All of it or nothing; without it the server doesn't start. `domain`: this
/// server's own.
pub async fn settle(pool: &PgPool, domain: &str) -> Result<(), ServerError> {
    let mut tx = pool.begin().await?;
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM home_accounts
         WHERE name IN (SELECT name FROM password_requests UNION SELECT name FROM helper_sets
                        UNION SELECT name FROM helper_given)
         ORDER BY name FOR UPDATE",
    )
    .fetch_all(&mut *tx)
    .await?;
    for name in names {
        settle_one(&mut tx, &name, domain).await?;
    }
    // It knows no date for the devices it takes off, but the tables do.
    sqlx::query(
        "UPDATE home_accounts a SET device_removed_at = o.at
         FROM (SELECT identity_key, max(at) AS at
               FROM (SELECT identity_key, at FROM removed_devices
                     UNION ALL SELECT identity_key, at FROM signed_out_devices) both_kinds
               GROUP BY identity_key) o
         WHERE o.identity_key = a.identity_key
           AND (a.device_removed_at IS NULL OR a.device_removed_at < o.at)",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn settle_one(conn: &mut PgConnection, name: &str, domain: &str) -> Result<(), ServerError> {
    if way_in_was_shown(conn, name).await? {
        signin::way_in_shown(conn, name).await?;
    }
    // One that is suspended can't stop them.
    let suspended: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM home_accounts a JOIN helper_requests r USING (name)
                        WHERE name = $1 AND a.suspended_at IS NOT NULL AND r.state <> 'ended')",
    )
    .bind(name)
    .fetch_one(&mut *conn)
    .await?;
    if suspended {
        helpers::end_requests(conn, name).await?;
    }
    let changed: Option<bool> = sqlx::query_scalar(
        "SELECT s.recovery_key <> i.recovery_key OR s.identity_key <> a.identity_key
                OR i.address <> a.name || '@' || $2
         FROM helper_sets s JOIN home_accounts a USING (name)
              JOIN identities i ON i.identity_key = a.identity_key
         WHERE s.name = $1",
    )
    .bind(name)
    .bind(domain)
    .fetch_optional(&mut *conn)
    .await?;
    if changed == Some(true) {
        helpers::forget(conn, name).await?;
    }
    // What a device was given opens nothing any more.
    let replaced: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM helper_given g JOIN home_accounts a USING (name)
                             JOIN identities i ON i.identity_key = a.identity_key
                        WHERE name = $1 AND g.recovery_key <> i.recovery_key)",
    )
    .bind(name)
    .fetch_one(&mut *conn)
    .await?;
    if replaced {
        helpers::replaced(conn, name).await?;
    }
    helpers::warn_again(conn, name).await
}

/// Whether somebody with a way in was here since a new password was asked for,
/// or since friends could last be asked: another password or other keys, or a
/// sign-in that no device linked. A linked one of an older version counts
/// too, as it isn't told apart; whoever asked can ask again.
async fn way_in_was_shown(conn: &mut PgConnection, name: &str) -> Result<bool, ServerError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM password_requests r JOIN home_accounts a USING (name)
             WHERE name = $1 AND (r.instead_of <> sha256(a.identity_key || coalesce(a.opaque_record, ''))
                 OR EXISTS (SELECT 1 FROM account_sessions s
                            WHERE s.name = r.name AND s.linked_by IS NULL
                              AND s.signed_in_at > r.asked_at)))
         OR EXISTS (
             SELECT 1 FROM helper_sets h JOIN account_sessions s USING (name)
             WHERE name = $1 AND s.linked_by IS NULL AND s.signed_in_at > h.asks_from)",
    )
    .bind(name)
    .fetch_one(conn)
    .await?)
}
