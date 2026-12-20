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

/// `pg_restore --clean` makes the tables again in the same database, so
/// only the table's number tells.
#[tokio::test]
async fn a_database_put_back_from_a_backup_is_made_ready_once() {
    let pool = fresh_database().await;
    let start = async || comvoip_server::db::after_restore(&pool).await.unwrap();
    let state = async || -> (i64, i64) {
        sqlx::query_as(
            "SELECT (SELECT last_value FROM messages_id_seq), (SELECT count(*) FROM key_packages)",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    for last_resort in [false, true] {
        sqlx::query(
            "INSERT INTO key_packages (device_key, package, last_resort) VALUES ($1, '\\x00', $2)",
        )
        .bind([1u8; 32].as_slice())
        .bind(last_resort)
        .execute(&pool)
        .await
        .unwrap();
    }

    // The first start after updating, and any start on the same database.
    start().await;
    start().await;
    assert_eq!(state().await, (1, 2));

    sqlx::raw_sql(
        "ALTER TABLE server_settings RENAME TO old; \
         CREATE TABLE server_settings (LIKE old INCLUDING ALL); \
         INSERT INTO server_settings SELECT * FROM old; DROP TABLE old",
    )
    .execute(&pool)
    .await
    .unwrap();
    start().await;
    let (id, packages) = state().await;
    assert_eq!(packages, 1, "only the last-resort package is kept");
    assert!(id > 1 << 24, "{id}");
    start().await;
    assert_eq!(state().await, (id, 1), "done once");
    let mark = comvoip_server::db::setting(&pool, "restored")
        .await
        .unwrap();
    let mark: serde_json::Value = serde_json::from_slice(&mark.unwrap()).unwrap();
    assert_eq!(mark["steps_moved"], false, "{mark}");
}
