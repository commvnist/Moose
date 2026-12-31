//! Account-owned records that other services change only through these
//! calls, so the account service remains the only writer of its tables.

use moose_identity::identity::Document;

use crate::error::ServerError;

/// Drops what was said of a move elsewhere than `document`'s address: the
/// account went on from there, or came back.
pub(crate) async fn forget_other_move(
    db: impl sqlx::PgExecutor<'_>,
    document: &Document,
) -> Result<(), ServerError> {
    sqlx::query("DELETE FROM announced_moves WHERE identity_key = $1 AND address <> $2")
        .bind(document.identity_key.as_bytes().as_slice())
        .bind(document.address.to_string())
        .execute(db)
        .await?;
    Ok(())
}
