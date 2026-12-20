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

/// Two processes that start on one database at the same moment, as after an
/// install with `COMVOIP_PROCESSES`, both start: while one waits for the
/// other's migrations it holds nothing that an index built there waits for.
#[tokio::test]
async fn processes_starting_at_once_on_an_empty_database_all_start() {
    let url = empty_database().await;
    let starts = (0..4).map(|_| comvoip_server::db::connect(&url));
    for started in futures_util::future::join_all(starts).await {
        started.unwrap();
    }
}

/// A process waits for another's migrations, of whichever release, for a
/// while only, and not for one that died.
#[tokio::test]
async fn a_process_waits_for_another_s_migrations_while_it_lives() {
    use sqlx::migrate::Migrate as _;
    let pool = sqlx::PgPool::connect(&empty_database().await)
        .await
        .unwrap();
    // As every release takes its turn.
    let mut other = pool.acquire().await.unwrap().detach();
    other.lock().await.unwrap();
    let within = std::time::Duration::from_secs(1);
    let waited = comvoip_server::db::migrate_within(&pool, within).await;
    let said = waited.unwrap_err().to_string();
    assert!(said.contains("another process is still changing"), "{said}");
    drop(other);
    let within = std::time::Duration::from_secs(10);
    comvoip_server::db::migrate_within(&pool, within)
        .await
        .unwrap();
}
