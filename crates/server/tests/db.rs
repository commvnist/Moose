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
async fn an_index_whose_build_was_cut_off_is_built_again() {
    let pool = fresh_database().await;
    // As a build cut off part way leaves it: the index invalid, and its
    // migration not recorded as done.
    sqlx::query(
        "UPDATE pg_index SET indisvalid = false WHERE indexrelid = 'messages_deleted'::regclass",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version = 191")
        .execute(&pool)
        .await
        .unwrap();
    comvoip_server::db::migrate(&pool).await.unwrap();
    let valid: bool = sqlx::query_scalar(
        "SELECT indisvalid FROM pg_index WHERE indexrelid = 'messages_deleted'::regclass",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(valid);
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

    make_settings_again(&pool).await;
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
    assert_eq!(mark["went_back"], false, "only its owner knows: {mark}");
    assert_eq!(mark["steps_moved"], false, "{mark}");
}

/// As `pg_restore --clean` does.
async fn make_settings_again(pool: &sqlx::PgPool) {
    sqlx::raw_sql(
        "ALTER TABLE server_settings RENAME TO old; \
         CREATE TABLE server_settings (LIKE old INCLUDING ALL); \
         INSERT INTO server_settings SELECT * FROM old; DROP TABLE old",
    )
    .execute(pool)
    .await
    .unwrap();
}

/// The steps go by the clock, so a backup put back twice gives none out
/// twice. Space 5 is a conversation hosted here, 6 a replica of one hosted
/// elsewhere.
#[tokio::test]
async fn only_a_database_that_went_back_has_the_steps_of_groups_hosted_here_moved_on() {
    let pool = fresh_database().await;
    comvoip_server::db::after_restore(&pool).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO spaces (id, creator, kind, landed, replica) VALUES
             (5, decode(repeat('00', 32), 'hex'), 2, true, false),
             (6, decode(repeat('00', 32), 'hex'), 2, false, true);
         INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch)
             VALUES (0, 1, 7, 3, 2), (5, 1, 8, 3, 0), (6, 1, 9, 3, 0);
         INSERT INTO call_groups (space, channel, epoch, head_sequence, start_epoch)
             VALUES (0, 1, 4, 3, 1);
         INSERT INTO call_commits (space, channel, epoch, commit, head_sequence)
             VALUES (0, 1, 3, '\\x00', 3)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let steps = async || -> Vec<(i64, i64)> {
        sqlx::query_as("SELECT epoch, start_epoch FROM groups ORDER BY space")
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    let minutes = || {
        let since_1970 = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        i64::try_from((since_1970 - 1_767_225_600) / 60).unwrap()
    };

    // Put in place by hand, as when it is moved to another machine: every
    // device would have to get into every group again, for nothing.
    let as_they_were = steps().await;
    sqlx::query(
        "INSERT INTO webhook_posts (webhook, channel, content, received_at) VALUES (1, 1, 'x', 0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    make_settings_again(&pool).await;
    comvoip_server::db::after_restore(&pool).await.unwrap();
    assert_eq!(steps().await, as_they_were);
    let posts = "SELECT count(*) FROM webhook_posts";
    let waiting: i64 = sqlx::query_scalar(posts).fetch_one(&pool).await.unwrap();
    assert_eq!(waiting, 1, "a post nobody delivered is kept");

    // As `moose restore` and `moose restored yes` do. Several server
    // processes then start together.
    let before = minutes();
    sqlx::raw_sql(concat!(
        "SET comvoip.went_back = 'yes';",
        include_str!("../../../deploy/after-restore.sql"),
        "RESET comvoip.went_back;"
    ))
    .execute(&pool)
    .await
    .unwrap();
    let start = || comvoip_server::db::after_restore(&pool);
    let (a, b, c) = tokio::join!(start(), start(), start());
    a.and(b).and(c).unwrap();
    let waiting: i64 = sqlx::query_scalar(posts).fetch_one(&pool).await.unwrap();
    assert_eq!(waiting, 0);
    let moved = steps().await;
    let further = moved[0].0 - 7;
    assert_eq!(moved, [(7 + further, 2), (8 + further, 0), (9, 0)]);
    assert_eq!(further % (1 << 20), 0);
    assert!((before..=minutes()).contains(&(further >> 20)), "{further}");
    let call: (i64, i64, i64) = sqlx::query_as(
        "SELECT epoch, start_epoch, (SELECT count(*) FROM call_commits) FROM call_groups",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(call, (4 + further, 4 + further, 0));

    comvoip_server::db::after_restore(&pool).await.unwrap();
    assert_eq!(steps().await, moved, "moved once");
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
