//! The schema: a server goes on starting on a database a newer release
//! migrated, which is its way back.
//!
//! Set COMVOIP_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use common::*;

#[tokio::test]
async fn a_database_holding_a_newer_release_s_migration_still_starts_this_one() {
    let pool = fresh_database().await;
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES (99999999, 'from a newer release', true, '\\x00', 0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    comvoip_server::db::migrate(&pool).await.unwrap();
}
