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

#[tokio::test]
async fn a_server_that_is_set_up_keeps_its_name() {
    let pool = fresh_database().await;
    let host = |name: &str| comvoip_core::address::Host::parse(name).unwrap();
    let keep = async |name: &str| comvoip_server::db::keep_domain(&pool, &host(name)).await;

    // Before anyone owns it, its name may still be put right.
    keep("typo.example").await.unwrap();
    keep("chat.example").await.unwrap();
    sqlx::query(
        "INSERT INTO governance_log (space, sequence, entry, hash) VALUES (0, 0, '\\x00', $1)",
    )
    .bind([0u8; 32].as_slice())
    .execute(&pool)
    .await
    .unwrap();

    keep("chat.example").await.unwrap();
    let refused = keep("new.example").await.unwrap_err().to_string();
    assert!(
        refused.contains("set COMVOIP_DOMAIN back to chat.example"),
        "{refused}"
    );
    keep("chat.example").await.unwrap();
}
