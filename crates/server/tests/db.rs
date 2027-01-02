//! The schema: a server goes on starting on a database a newer release
//! migrated, which is its way back.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use common::*;
use moose_server::db::line::Database;
use sqlx::PgPool;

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
    moose_server::db::migrate(&pool).await.unwrap();
}

/// The release before has to run on what this one made of the database: an
/// update that fails, or `moose rollback`, goes back to it. What nothing uses
/// any more is dropped once that release doesn't either.
#[test]
fn no_migration_takes_away_what_the_release_before_needs() {
    const RELEASED: i64 = 400;
    let mut looked_at = 0;
    for migration in sqlx::migrate!("./migrations").iter() {
        if migration.version <= RELEASED {
            continue;
        }
        looked_at += 1;
        let sql = migration.sql.as_str().to_uppercase();
        for gone in [
            "DROP TABLE",
            "DROP COLUMN",
            "DROP INDEX",
            "RENAME",
            "SET NOT NULL",
        ] {
            assert!(
                !sql.contains(gone),
                "{gone} in migration {}",
                migration.version
            );
        }
    }
    assert!(looked_at > 0);
}

/// An update taken back and made again: 0.17 stored packages for calls, which
/// nobody may be handed for a channel.
#[tokio::test]
async fn key_packages_for_calls_that_0_17_stored_go_at_the_next_start() {
    let pool = fresh_database().await;
    // As 0.17.2 asks for them.
    for call in [false, true] {
        for (package, last_resort) in [("one", false), ("last", true), ("newer", true)] {
            let sql = match last_resort {
                true => {
                    "INSERT INTO key_packages (space, device_key, package, last_resort, call)
                     VALUES (1, 'device', $1, true, $2)
                     ON CONFLICT (space, device_key, call) WHERE last_resort
                     DO UPDATE SET package = EXCLUDED.package"
                }
                false => {
                    "INSERT INTO key_packages (space, device_key, package, call)
                     VALUES (1, 'device', $1, $2)"
                }
            };
            sqlx::query(sql)
                .bind(package.as_bytes())
                .bind(call)
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::query(
            "INSERT INTO claimed_key_packages (space, device_key, reference, call)
             VALUES (1, 'device', $1, $2)",
        )
        .bind([u8::from(call); 32].as_slice())
        .bind(call)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::raw_sql(
        "SELECT epoch, head_sequence, start_epoch FROM call_groups;
         SELECT epoch, commit, welcome, tree, head_sequence FROM call_commits",
    )
    .execute(&pool)
    .await
    .unwrap();
    moose_server::db::migrate(&pool).await.unwrap();
    let left: Vec<String> = sqlx::query_scalar(
        "SELECT encode(package, 'escape') || ' ' || call FROM key_packages ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(left, ["one false", "newer false"]);
    let claimed: Vec<bool> = sqlx::query_scalar("SELECT call FROM claimed_key_packages")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(claimed, [false]);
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
    moose_server::db::migrate(&pool).await.unwrap();
    let valid: bool = sqlx::query_scalar(
        "SELECT indisvalid FROM pg_index WHERE indexrelid = 'messages_deleted'::regclass",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(valid);
}

/// The server ends while the database builds an index: what is left of it goes
/// at the next start, which builds it anew.
#[tokio::test]
async fn an_index_whose_build_ends_under_way_is_built_at_the_next_start() {
    let pool = fresh_database().await;
    let run = async |sql: &'static str| sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    let state = async || -> Option<bool> {
        sqlx::query_scalar(
            "SELECT indisvalid FROM pg_index WHERE indexrelid = to_regclass('messages_delete_tag')",
        )
        .fetch_optional(&pool)
        .await
        .unwrap()
    };
    run("DROP INDEX messages_delete_tag; DELETE FROM _sqlx_migrations WHERE version = 401").await;
    // A build waits for whoever writes there.
    let mut writes = pool.begin().await.unwrap();
    sqlx::query("LOCK messages IN ROW EXCLUSIVE MODE")
        .execute(&mut *writes)
        .await
        .unwrap();
    let cut_off = async {
        let since = std::time::Instant::now();
        while state().await != Some(false) {
            assert!(since.elapsed() < std::time::Duration::from_secs(60));
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        run("SELECT pg_terminate_backend(pid) FROM pg_stat_activity
             WHERE datname = current_database() AND query LIKE '%CREATE INDEX CONCURRENTLY%'
               AND pid <> pg_backend_pid()")
        .await;
    };
    let (started, ()) = tokio::join!(moose_server::db::migrate(&pool), cut_off);
    assert!(started.is_err(), "it was cut off");
    assert_eq!(state().await, Some(false));
    writes.rollback().await.unwrap();
    moose_server::db::migrate(&pool).await.unwrap();
    assert_eq!(state().await, Some(true));
}

/// A disk too full for an index keeps nobody out: the server starts without
/// it, leaves nothing half built, and builds it once there is room. What a
/// migration changes besides isn't gone without.
#[tokio::test]
async fn an_index_there_is_no_room_for_waits_for_a_later_start() {
    let pool = fresh_database().await;
    let run = async |sql: &'static str| sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    let state = async || -> Option<bool> {
        sqlx::query_scalar(
            "SELECT indisvalid FROM pg_index WHERE indexrelid = to_regclass('messages_delete_tag')",
        )
        .fetch_optional(&pool)
        .await
        .unwrap()
    };
    run("DROP INDEX messages_delete_tag; DELETE FROM _sqlx_migrations WHERE version = 401").await;
    run("CREATE FUNCTION no_room() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN
             IF current_query() LIKE '%IF NOT EXISTS _sqlx_migrations%' THEN RETURN; END IF;
             RAISE EXCEPTION 'could not extend file' USING ERRCODE = 'disk_full';
         END $$;
         CREATE EVENT TRIGGER no_room ON ddl_command_start WHEN TAG IN ('CREATE INDEX', 'CREATE TABLE')
             EXECUTE FUNCTION no_room()")
    .await;
    moose_server::db::migrate(&pool).await.unwrap();
    assert_eq!(state().await, None);
    // Not even begun where the disk is seen to be nearly full.
    let nearly_full = async || {
        let within = std::time::Duration::from_secs(60);
        moose_server::db::migrate_within(&pool, within, Some(100 << 20)).await
    };
    nearly_full().await.unwrap();
    let left = async || {
        let done = sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success")
            .fetch_all(&pool)
            .await
            .unwrap();
        moose_server::db::indexes_left(&done)
    };
    assert_eq!(left().await, 1, "`moosed status` says so");

    // One before it is yet to be done, which makes tables.
    run("UPDATE _sqlx_migrations SET version = -400 WHERE version = 400").await;
    assert!(moose_server::db::migrate(&pool).await.is_err());
    assert!(nearly_full().await.is_err());
    run("UPDATE _sqlx_migrations SET version = 400 WHERE version = -400").await;

    run("DROP EVENT TRIGGER no_room").await;
    nearly_full().await.unwrap();
    assert_eq!(state().await, None);
    moose_server::db::migrate(&pool).await.unwrap();
    assert_eq!((state().await, left().await), (Some(true), 0));
}

/// The database ends while it builds an index, as it does where there is no
/// room for its own log, and is back a moment later: the server starts without
/// that index, and the next start builds it.
#[tokio::test]
async fn an_index_the_database_ended_over_waits_for_a_later_start() {
    let url = empty_database().await;
    let direct = sqlx::PgPool::connect(&url).await.unwrap();
    moose_server::db::migrate(&direct).await.unwrap();
    let run = async |sql: &'static str| sqlx::raw_sql(sql).execute(&direct).await.unwrap();
    let state = async || -> Option<bool> {
        sqlx::query_scalar(
            "SELECT indisvalid FROM pg_index WHERE indexrelid = to_regclass('messages_delete_tag')",
        )
        .fetch_optional(&direct)
        .await
        .unwrap()
    };
    run("DROP INDEX messages_delete_tag; DELETE FROM _sqlx_migrations WHERE version = 401").await;
    let (url, gone) = ends(&url).await;
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    let mut writes = direct.begin().await.unwrap();
    sqlx::query("LOCK messages IN ROW EXCLUSIVE MODE")
        .execute(&mut *writes)
        .await
        .unwrap();
    let ended = async {
        let since = std::time::Instant::now();
        while state().await != Some(false) {
            assert!(since.elapsed() < std::time::Duration::from_secs(60));
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        gone.send_replace(true);
        run("SELECT pg_terminate_backend(pid) FROM pg_stat_activity
             WHERE datname = current_database() AND query LIKE '%CREATE INDEX CONCURRENTLY%'
               AND pid <> pg_backend_pid()")
        .await;
        writes.rollback().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        gone.send_replace(false);
    };
    let (started, ()) = tokio::join!(moose_server::db::migrate(&pool), ended);
    started.unwrap();
    assert_eq!(state().await, None, "nothing half built is left");
    moose_server::db::migrate(&pool).await.unwrap();
    assert_eq!(state().await, Some(true));
}

/// The way to the database at `url`, which breaks each connection, and takes
/// none, while it is said to be gone.
async fn ends(url: &str) -> (String, tokio::sync::watch::Sender<bool>) {
    let options: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
    let to = (options.get_host().to_owned(), options.get_port());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let gone = tokio::sync::watch::Sender::new(false);
    let ended = gone.clone();
    tokio::spawn(async move {
        loop {
            let (mut near, _) = listener.accept().await.unwrap();
            let (to, mut gone) = (to.clone(), ended.subscribe());
            tokio::spawn(async move {
                let mut far = tokio::net::TcpStream::connect(to).await.unwrap();
                tokio::select! {
                    biased;
                    _ = gone.wait_for(|gone| *gone) => {}
                    _ = tokio::io::copy_bidirectional(&mut near, &mut far) => {}
                }
            });
        }
    });
    let (who, _) = url.rsplit_once('@').unwrap();
    let database = options.get_database().unwrap();
    (format!("{who}@{at}/{database}"), gone)
}

/// A group so far on that no step is left after it keeps the server from
/// starting neither after a restore nor later, and the other groups are moved
/// on.
#[tokio::test]
async fn a_group_at_the_last_step_there_is_keeps_no_server_from_starting() {
    let pool = fresh_database().await;
    moose_server::db::after_restore(&pool).await.unwrap();
    let last = i64::MAX - 5;
    for sql in [
        "INSERT INTO spaces (id, creator, kind) VALUES (5, sha256('x'), 2), (6, sha256('x'), 2)",
        "INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch)
             VALUES (5, 1, $1, 3, 0), (6, 1, 9, 3, 0)",
    ] {
        let sql = match sql.contains("$1") {
            true => sqlx::query(sql).bind(last),
            false => sqlx::query(sql),
        };
        sql.execute(&pool).await.unwrap();
    }
    sqlx::raw_sql(concat!(
        "SET moose.went_back = 'yes';",
        include_str!("../../../deploy/after-restore.sql"),
        "RESET moose.went_back;"
    ))
    .execute(&pool)
    .await
    .unwrap();
    let server = TestServer::start_configured(pool, |_| {}).await;
    let steps: Vec<i64> = sqlx::query_scalar("SELECT epoch FROM groups ORDER BY space")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert_eq!(steps[0], last);
    assert!(steps[1] > 1 << 20, "{steps:?}");
}

/// Of two last-resort packages with one key nothing says whose it is; one for
/// a single use is the copy, since whoever sees such a one takes it away.
#[tokio::test]
async fn copies_of_a_key_package_stored_before_go() {
    let pool = fresh_database().await;
    let package = |init: u8, leaf: u8| {
        let mut bytes = vec![0; 10];
        bytes.extend([init; 1216]);
        bytes.extend([0; 2]);
        bytes.extend([leaf; 1216]);
        bytes
    };
    sqlx::raw_sql(BEFORE_0410).execute(&pool).await.unwrap();
    for (space, device, last_resort, package) in [
        (1, "one", true, package(1, 2)),
        (1, "its copy", true, package(3, 2)),
        (1, "two", true, package(4, 5)),
        (1, "crossed", false, package(5, 6)),
        // Its own twice, another place's, and what isn't a package.
        (1, "two", false, package(4, 7)),
        (2, "elsewhere", true, package(1, 2)),
        (1, "short", true, vec![1]),
        (1, "short too", true, vec![1]),
    ] {
        sqlx::query(
            "INSERT INTO key_packages (space, device_key, last_resort, package) VALUES ($1, $2, $3, $4)",
        )
        .bind(i64::from(space))
        .bind(device.as_bytes())
        .bind(last_resort)
        .bind(package)
        .execute(&pool)
        .await
        .unwrap();
    }
    moose_server::db::migrate(&pool).await.unwrap();
    let left: Vec<String> = sqlx::query_scalar(
        "SELECT encode(device_key, 'escape') || ' ' || last_resort FROM key_packages ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        left,
        [
            "two true",
            "two false",
            "elsewhere true",
            "short true",
            "short too true"
        ]
    );
    // Among many, what the server asks for each set published goes by both
    // indexes: read one by one, 3,000 took 80 ms.
    sqlx::raw_sql(
        "INSERT INTO key_packages (space, device_key, last_resort, package)
         SELECT 1, convert_to('device ' || n, 'UTF8'), true, decode(repeat(md5(n::text), 160), 'hex')
         FROM generate_series(1, 3000) AS n",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql("ANALYZE key_packages")
        .execute(&pool)
        .await
        .unwrap();
    let query = moose_server::delivery::PACKAGES_WITH_KEYS;
    let mut plan = String::new();
    for line in sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(format!("EXPLAIN {query}")))
        .bind("somebody".as_bytes())
        .bind(1_i64)
        .bind(vec![vec![1_u8; 32], vec![2; 32]])
        .fetch_all(&pool)
        .await
        .unwrap()
    {
        plan.push_str(&line);
    }
    for index in ["key_packages_init_key", "key_packages_leaf_key"] {
        assert!(plan.contains(index), "{plan}");
    }
}

/// As a 0.13 leaves them, and as it goes on writing them after a rollback.
#[tokio::test]
async fn times_kept_by_0_13_become_days_and_it_can_go_on_writing_its_own() {
    let pool = fresh_database().await;
    sqlx::raw_sql(
        "ALTER TABLE sign_in_places DROP COLUMN sealed;
         ALTER TABLE account_sessions DROP COLUMN made_under;
         ALTER TABLE claimed_key_packages
             ALTER COLUMN claimed_at SET DEFAULT now(), DROP COLUMN call;
         DELETE FROM _sqlx_migrations WHERE version = 290;
         INSERT INTO identities (identity_key, document, version, recovery_key, address)
             VALUES (repeat('a', 32)::bytea, '', 1, '', 'ada@localhost');
         INSERT INTO home_accounts (name, identity_key) VALUES ('ada', repeat('a', 32)::bytea);
         INSERT INTO account_sessions (token_hash, name, created_at, used_at, expires_at) VALUES
             ('old', 'ada', '2026-12-01 09:10Z', '2026-12-05 11:12Z', '2027-01-04 11:12Z'),
             ('new', 'ada', '2026-12-05 09:10Z', '2026-12-05 11:12Z', '2027-01-04 11:12Z'),
             ('end', 'ada', '2026-10-01 09:10Z', '2026-12-05 11:12Z', '2026-12-30 09:10Z');
         INSERT INTO claimed_key_packages (space, device_key, reference, claimed_at)
             VALUES (0, 'd', 'before', '2026-12-05 11:12Z');
         INSERT INTO sign_in_places (name, place, last_at)
             VALUES ('ada', repeat('b', 32)::bytea, '2026-12-05 11:12Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    moose_server::db::migrate(&pool).await.unwrap();
    let read = async |sql: &'static str| -> Vec<String> {
        sqlx::query_scalar(sql).fetch_all(&pool).await.unwrap()
    };
    assert_eq!(
        read(
            "SELECT concat_ws(' ', convert_from(token_hash, 'UTF8'),
                 to_char(used_at AT TIME ZONE 'UTC', 'MM-DD HH24:MI'),
                 to_char(expires_at AT TIME ZONE 'UTC', 'MM-DD HH24:MI'))
             FROM account_sessions ORDER BY created_at"
        )
        .await,
        [
            "end 12-05 00:00 12-30 09:10",
            "old 12-05 00:00 01-04 00:00",
            // Used on the day it was made, so no earlier than that.
            "new 12-05 09:10 01-04 09:10",
        ]
    );

    sqlx::raw_sql(
        "INSERT INTO claimed_key_packages (space, device_key, reference) VALUES (0, 'd', 'after')
             ON CONFLICT (space, device_key, reference) DO UPDATE SET claimed_at = now();
         INSERT INTO sign_in_places (name, place) VALUES ('ada', repeat('a', 32)::bytea)
             ON CONFLICT (name, place) DO UPDATE SET last_at = now()",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        read(
            "SELECT concat_ws(' ', convert_from(reference, 'UTF8'),
                 claimed_at = date_trunc('day', claimed_at, 'UTC'))
             FROM claimed_key_packages ORDER BY claimed_at"
        )
        .await,
        ["before t", "after t"]
    );
    assert_eq!(
        read(
            "SELECT concat_ws(' ', left(convert_from(place, 'UTF8'), 1), sealed)
             FROM sign_in_places ORDER BY last_at"
        )
        .await,
        ["b f", "a f"]
    );
}

#[tokio::test]
async fn a_server_that_is_set_up_keeps_its_name() {
    let pool = fresh_database().await;
    let host = |name: &str| moose_core::address::Host::parse(name).unwrap();
    let keep = async |name: &str| moose_server::db::keep_domain(&pool, &host(name)).await;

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
        refused.contains("set MOOSE_DOMAIN back to chat.example"),
        "{refused}"
    );
    keep("chat.example").await.unwrap();
}

/// `pg_restore --clean` makes the tables again in the same database, so
/// only the table's number tells.
#[tokio::test]
async fn a_database_put_back_from_a_backup_is_made_ready_once() {
    let pool = fresh_database().await;
    let start = async || moose_server::db::after_restore(&pool).await.unwrap();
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
    assert!(id >= 1 << 26, "{id}");
    let lost = async || moose_server::db::numbers_lost(&pool).await.unwrap();
    assert_eq!(lost().await, [(0, id as u64)]);
    start().await;
    assert_eq!(state().await, (id, 1), "done once");
    assert_eq!(lost().await, [(0, id as u64)]);
    let mark = moose_server::db::setting(&pool, "restored").await.unwrap();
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

/// 0.17.2's mark doesn't say how far message numbers went on, nor that the
/// conversations here don't know it yet.
#[tokio::test]
async fn a_restore_by_0_17_2_is_noted_in_each_conversation_too() {
    let pool = fresh_database().await;
    moose_server::db::after_restore(&pool).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO spaces (id, creator, kind) VALUES (5, decode(repeat('00', 32), 'hex'), 2);
         INSERT INTO server_settings (name, value) VALUES ('restored', convert_to(
             '{\"at\": 1, \"backup\": null, \"went_back\": true, \"steps_moved\": true}', 'UTF8'))",
    )
    .execute(&pool)
    .await
    .unwrap();
    let noted = async || -> Option<i64> {
        sqlx::query_scalar("SELECT max(id) FROM messages WHERE space = 5")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    assert_eq!(noted().await, None);
    moose_server::db::after_restore(&pool).await.unwrap();
    let once = noted().await;
    let last: i64 = sqlx::query_scalar("SELECT last_value FROM messages_id_seq")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(once, Some(last));
    moose_server::db::after_restore(&pool).await.unwrap();
    assert_eq!(noted().await, once, "noted once");
}

/// The last message number given.
async fn last_number(pool: &sqlx::PgPool) -> i64 {
    sqlx::query_scalar("SELECT last_value FROM messages_id_seq")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// How far a restore moves the numbers on: by the age of the backup, never by
/// a message dated ahead, and each time by something else.
#[tokio::test]
async fn a_restore_goes_further_each_time_whatever_its_messages_are_dated() {
    let pool = fresh_database().await;
    moose_server::db::migrate(&pool).await.unwrap();
    let day = |ago: i64| now() as i64 - ago * 86_400;
    let mut leaps = Vec::new();
    for (made, dated) in [
        (None, i64::MAX),
        (None, i64::MAX),
        (Some(day(-2)), day(0)),
        (Some(day(-2)), day(0)),
        (Some(day(2)), day(0)),
        (None, day(2)),
        (Some(now() as i64 - 60), day(0)),
    ] {
        sqlx::query("DELETE FROM messages")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time)
             VALUES (0, 1, '', 1, '', $1)",
        )
        .bind(dated)
        .execute(&pool)
        .await
        .unwrap();
        let made = made.map_or(String::new(), |made: i64| made.to_string());
        let before = last_number(&pool).await;
        let mut db = pool.acquire().await.unwrap().detach();
        for sql in [
            format!("SET moose.backup_made = '{made}'"),
            include_str!("../../../deploy/after-restore.sql").into(),
        ] {
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                .execute(&mut db)
                .await
                .unwrap();
        }
        leaps.push(last_number(&pool).await - before);
    }
    let least = 1i64 << 26;
    assert!(
        leaps[..4].iter().all(|l| (least..2 * least).contains(l)),
        "{leaps:?}"
    );
    assert!(leaps[0] != leaps[1] && leaps[2] != leaps[3], "{leaps:?}");
    let two_days = least + 2 * 86_400 * 1024;
    assert!(leaps[4..6].iter().all(|l| *l >= two_days), "{leaps:?}");
    // With the clock right again, past where any with a wrong one ended.
    assert!(leaps[6] >= 2 * least, "{leaps:?}");
}

/// The restore's own SQL notes in each conversation how far numbers went, since
/// after `moose rollback --with-data` a server starts that doesn't. A backup
/// that lacks the column for it has this done once it was migrated.
#[tokio::test]
async fn a_restore_notes_how_far_numbers_went_whichever_server_starts_then() {
    let pool = fresh_database().await;
    moose_server::db::migrate(&pool).await.unwrap();
    let run = async |sql: &'static str| sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    let noted = async || -> (i64, bool) {
        sqlx::query_as(
            "SELECT (SELECT coalesce(max(id), 0) FROM messages WHERE space = 1 AND channel = 0),
                    (r->>'numbers_noted')::boolean
             FROM (SELECT convert_from(value, 'UTF8')::jsonb AS r
                   FROM server_settings WHERE name = 'restored') AS mark",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    run(
        "INSERT INTO identities (identity_key, document, version, recovery_key, address)
             VALUES (repeat('a', 32)::bytea, '', 1, '', 'ada@localhost');
         INSERT INTO spaces (id, creator, kind) VALUES (1, repeat('a', 32)::bytea, 1);
         INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time)
             VALUES (7, 1, 1, '', 1, '', 0)",
    )
    .await;
    let restore = include_str!("../../../deploy/after-restore.sql");
    run(restore).await;
    assert_eq!(noted().await, (last_number(&pool).await, true));

    run("DELETE FROM messages WHERE channel = 0;
         ALTER TABLE messages RENAME COLUMN deleted_hash TO not_yet")
    .await;
    run(restore).await;
    assert_eq!(noted().await, (0, false));
    run("ALTER TABLE messages RENAME COLUMN not_yet TO deleted_hash").await;
    moose_server::db::after_restore(&pool).await.unwrap();
    assert_eq!(noted().await, (last_number(&pool).await, true));
}

/// A server put back to a backup gives no message a number it gave since,
/// also where the same backup is put back twice and the last number given
/// can't be read.
#[tokio::test]
async fn a_backup_put_back_twice_gives_no_number_again() {
    let domain = |c: &mut Config| c.domain = moose_core::address::Host::parse("a.example").unwrap();
    let mut a = TestServer::start_configured(fresh_database().await, domain).await;
    let mut chat = common::kept::conversation(&a, pb::SpaceKind::Group).await;
    let first = start_group(&mut chat.at_a_alice, &chat.alice, chat.channel).await;
    let mut alice = chat.at_a_alice;
    let text = async |alice: &mut Client, epoch: u64, n: u8| -> u64 {
        let text = pb::SendMessage {
            channel: chat.channel,
            epoch,
            envelope: vec![n; 32],
            send_id: vec![n; 16],
            delete_tag: moose_core::deletion::tag(&[n; 32]).to_vec(),
            ..Default::default()
        };
        match alice.request(Request::SendMessage(text)).await.unwrap() {
            Reply::MessageAccepted(m) => m.id,
            other => panic!("unexpected reply {other:?}"),
        }
    };
    text(&mut alice, first, 1).await;
    kept_aside(&a.pool).await;
    let mut last = 0;
    for round in 0..3u8 {
        let step: i64 = sqlx::query_scalar("SELECT epoch FROM groups WHERE space = $1")
            .bind(chat.space as i64)
            .fetch_one(&a.pool)
            .await
            .unwrap();
        for n in 0..5 {
            let id = text(&mut alice, step as u64, 10 + round * 10 + n).await;
            assert!(id > last, "{id} after {last}");
            last = id;
        }
        a = a.restart_after(put_back).await;
        let document = chat.alice.document_at("alice@a.example", 1);
        (alice, _) = Client::login_with(&a, &chat.alice, document).await;
        alice.open_space(chat.space).await.unwrap();
    }
}

/// A backup that still holds copies of other servers' conversations: what is
/// this server's own goes on past all it ever gave out, and the rest goes.
#[tokio::test]
async fn a_backup_with_copies_of_others_conversations_is_put_back_and_goes_on_alone() {
    const COPIES_GO: i64 = 478;
    let pool = sqlx::PgPool::connect(&empty_database().await)
        .await
        .unwrap();
    let mut before = sqlx::migrate!("./migrations");
    before.migrations.to_mut().retain(|m| m.version < COPIES_GO);
    before.run(&pool).await.unwrap();
    // 1 is this server's own, 2 a copy, and 3 was on its way here.
    sqlx::raw_sql(
        "INSERT INTO spaces (id, creator, kind, landed, replica) VALUES
             (1, sha256('x'), 2, true, false), (2, sha256('x'), 2, false, true),
             (3, sha256('y'), 2, false, false);
         INSERT INTO governance_log (space, sequence, entry, hash) VALUES
             (0, 0, '\\x00', sha256('0')), (1, 0, '\\x00', sha256('1')),
             (2, 0, '\\x00', sha256('2')), (3, 0, '\\x00', sha256('3'));
         INSERT INTO messages (space, id, channel, sender_device, epoch, envelope, server_time)
             VALUES (0, 6, 1, '', 1, '', 0), (1, 7, 1, '', 1, '', 0), (2, 8, 1, '', 1, '', 0),
                    (3, 9, 1, '', 1, '', 0), (1, -5, 1, '', 1, '', 0);
         INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch)
             VALUES (0, 1, 3, 1, 0), (1, 1, 4, 1, 0), (2, 1, 5, 1, 0), (3, 1, 6, 1, 0);
         INSERT INTO key_packages (space, device_key, package, last_resort)
             VALUES (1, 'd', 'once', false), (1, 'd', 'last', true), (2, 'd', 'copy', true);
         SELECT setval('messages_id_seq', 9)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let tokens = async || -> i64 {
        sqlx::query_scalar("SELECT number FROM tokens_ended")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let tokens_before = tokens().await;

    // The last number that the database it replaces had given.
    const GIVEN: i64 = 1_000_000;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "SET moose.went_back = 'yes'; SET moose.numbered = '{GIVEN}'; {};
         RESET moose.went_back; RESET moose.numbered",
        include_str!("../../../deploy/after-restore.sql")
    )))
    .execute(&pool)
    .await
    .unwrap();
    moose_server::db::migrate(&pool).await.unwrap();
    moose_server::db::after_restore(&pool).await.unwrap();

    let last = last_number(&pool).await;
    assert!(last >= GIVEN + (1 << 26), "{last}");
    assert!(tokens().await > tokens_before);
    let state = async || {
        let messages: Vec<(i64, i64, i64)> =
            sqlx::query_as("SELECT space, id, channel FROM messages ORDER BY space, id")
                .fetch_all(&pool)
                .await
                .unwrap();
        let groups: Vec<(i64, i64)> =
            sqlx::query_as("SELECT space, epoch FROM groups ORDER BY space")
                .fetch_all(&pool)
                .await
                .unwrap();
        let logs: Vec<i64> = sqlx::query_scalar("SELECT space FROM governance_log ORDER BY space")
            .fetch_all(&pool)
            .await
            .unwrap();
        let packages: Vec<String> =
            sqlx::query_scalar("SELECT convert_from(package, 'UTF8') FROM key_packages")
                .fetch_all(&pool)
                .await
                .unwrap();
        (messages, groups, logs, packages)
    };
    let once = state().await;
    let (messages, groups, logs, packages) = &once;
    // Each knows how far numbers went by the place of a deleted message.
    let own = [(0, 6, 1), (0, last, 0), (1, 7, 1), (1, last, 0)];
    assert_eq!(*messages, own);
    assert_eq!(*logs, [0, 1]);
    assert_eq!(*packages, ["last"]);
    let [(0, community), (1, conversation)] = groups[..] else {
        panic!("{groups:?}");
    };
    assert!(community > 1 << 20 && conversation == community + 1);
    let spaces: Vec<i64> = sqlx::query_scalar("SELECT id FROM spaces WHERE id > 0")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(spaces, [1]);
    moose_server::db::after_restore(&pool).await.unwrap();
    assert_eq!(state().await, once, "done once");
    assert_eq!(last_number(&pool).await, last);
}

/// Copies every table of the database beside it, as a backup.
async fn kept_aside(pool: &sqlx::PgPool) {
    sqlx::raw_sql(
        "DO $$ DECLARE t TEXT; BEGIN
             DROP SCHEMA IF EXISTS backup CASCADE;
             CREATE SCHEMA backup;
             FOR t IN SELECT tablename FROM pg_tables WHERE schemaname = 'public' LOOP
                 EXECUTE format('CREATE TABLE backup.%I AS TABLE public.%I', t, t);
             END LOOP;
             CREATE TABLE backup.numbers AS
                 SELECT sequencename::text AS name, last_value FROM pg_sequences
                 WHERE schemaname = 'public';
         END $$",
    )
    .execute(pool)
    .await
    .unwrap();
}

/// Puts the database back to when it was [`kept_aside`], as `moose restore`
/// does where the last number given can't be read.
async fn put_back(pool: &sqlx::PgPool) {
    let mut db = pool.acquire().await.unwrap().detach();
    sqlx::raw_sql(
        "SET session_replication_role = replica;
         DO $$ DECLARE t TEXT; columns TEXT; n RECORD; BEGIN
             FOR t IN SELECT tablename FROM pg_tables WHERE schemaname = 'public' LOOP
                 EXECUTE format('DELETE FROM public.%I', t);
                 SELECT string_agg(quote_ident(attname), ', ') INTO columns FROM pg_attribute
                     WHERE attrelid = format('public.%I', t)::regclass AND attnum > 0
                       AND NOT attisdropped AND attgenerated = '';
                 EXECUTE format('INSERT INTO public.%I (%s) OVERRIDING SYSTEM VALUE SELECT %s FROM backup.%I',
                                t, columns, columns, t);
             END LOOP;
             FOR n IN SELECT name, last_value FROM backup.numbers LOOP
                 PERFORM setval(format('public.%I', n.name), coalesce(n.last_value, 1), n.last_value IS NOT NULL);
             END LOOP;
         END $$;
         SET session_replication_role = DEFAULT;",
    )
    .execute(&mut db)
    .await
    .unwrap();
    for sql in [
        "SET moose.went_back = 'yes'",
        include_str!("../../../deploy/after-restore.sql"),
        // Two days ago, so that no change waits for lost ones any more.
        "UPDATE server_settings
         SET value = convert_to(jsonb_set(r, '{at}', to_jsonb((r->>'at')::bigint - 172800))::text, 'UTF8')
         FROM (SELECT convert_from(value, 'UTF8')::jsonb AS r
               FROM server_settings WHERE name = 'restored') AS mark
         WHERE name = 'restored'",
    ] {
        sqlx::raw_sql(sql)
            .execute(&mut db)
            .await
            .unwrap();
    }
}

/// The steps go by the clock, so a backup put back twice gives none out
/// twice.
#[tokio::test]
async fn only_a_database_that_went_back_has_the_steps_of_its_groups_moved_on() {
    let pool = fresh_database().await;
    moose_server::db::after_restore(&pool).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO spaces (id, creator, kind) VALUES (5, decode(repeat('00', 32), 'hex'), 2);
         INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch)
             VALUES (0, 1, 7, 3, 2), (5, 1, 8, 3, 0)",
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
    make_settings_again(&pool).await;
    moose_server::db::after_restore(&pool).await.unwrap();
    assert_eq!(steps().await, as_they_were);

    // As `moose restore` and `moose restored yes` do. Several server
    // processes then start together.
    let before = minutes();
    sqlx::raw_sql(concat!(
        "SET moose.went_back = 'yes';",
        include_str!("../../../deploy/after-restore.sql"),
        "RESET moose.went_back;"
    ))
    .execute(&pool)
    .await
    .unwrap();
    let start = || moose_server::db::after_restore(&pool);
    let (a, b, c) = tokio::join!(start(), start(), start());
    a.and(b).and(c).unwrap();
    let moved = steps().await;
    let further = moved[0].0 - 7;
    assert_eq!(moved, [(7 + further, 2), (8 + further, 0)]);
    assert_eq!(further % (1 << 20), 0);
    assert!((before..=minutes()).contains(&(further >> 20)), "{further}");
    moose_server::db::after_restore(&pool).await.unwrap();
    assert_eq!(steps().await, moved, "moved once");

    // Moved to another machine later, with nothing lost, which its owner
    // says: what was lost before still is.
    make_settings_again(&pool).await;
    moose_server::db::after_restore(&pool).await.unwrap();
    let mark = moose_server::db::setting(&pool, "restored").await.unwrap();
    let mark: serde_json::Value = serde_json::from_slice(&mark.unwrap()).unwrap();
    assert_eq!(mark["went_back"], false, "{mark}");
    for said in [false, true] {
        if said {
            moose_server::db::delete_setting(&pool, "restored")
                .await
                .unwrap();
        }
        let mut conn = pool.acquire().await.unwrap();
        let lost = moose_server::db::steps_lost(&mut conn).await.unwrap();
        let lost = lost.expect("steps were lost") as i64;
        assert!((before..=minutes()).contains(&(lost >> 20)), "{lost}");
        assert!(moose_server::db::went_back_lately(&pool).await.unwrap());
    }
}

/// Two processes that start on one database at the same moment, as a command
/// run beside the server may, both start: while one waits for the
/// other's migrations it holds nothing that an index built there waits for.
#[tokio::test]
async fn processes_starting_at_once_on_an_empty_database_all_start() {
    let url = empty_database().await;
    let starts = (0..4).map(|_| moose_server::db::connect(&url));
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
    let waited = moose_server::db::migrate_within(&pool, within, None).await;
    let said = waited.unwrap_err().to_string();
    assert!(said.contains("another process is still changing"), "{said}");
    drop(other);
    let within = std::time::Duration::from_secs(10);
    moose_server::db::migrate_within(&pool, within, None)
        .await
        .unwrap();
}

/// Stands between a server and its database. While `still`, what it carries
/// stops, and nothing says so: the database's machine is off, or its
/// processes stand still.
async fn between(url: &str) -> (String, tokio::sync::watch::Sender<bool>) {
    let options: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
    let to = (options.get_host().to_owned(), options.get_port());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let still = tokio::sync::watch::Sender::new(false);
    let stands = still.clone();
    tokio::spawn(async move {
        loop {
            let (mut near, _) = listener.accept().await.unwrap();
            let (to, mut still) = (to.clone(), stands.subscribe());
            tokio::spawn(async move {
                let mut far = tokio::net::TcpStream::connect(to).await.unwrap();
                loop {
                    tokio::select! {
                        biased;
                        _ = still.wait_for(|still| *still) => {}
                        _ = tokio::io::copy_bidirectional(&mut near, &mut far) => return,
                    }
                    let _ = still.wait_for(|still| !*still).await;
                }
            });
        }
    });
    let (who, _) = url.rsplit_once('@').unwrap();
    let database = options.get_database().unwrap();
    (format!("{who}@{at}/{database}"), still)
}

const SHORT: moose_server::db::line::Patience = moose_server::db::line::Patience {
    every: std::time::Duration::from_millis(200),
    answer: std::time::Duration::from_secs(1),
    times: 3,
};

#[tokio::test]
async fn what_waits_for_a_database_that_is_gone_fails_and_goes_on_once_it_is_back() {
    let (url, still) = between(&empty_database().await).await;
    let pool = moose_server::db::pool(&url, SHORT).await.unwrap();
    let mut held = pool.begin().await.unwrap();
    let one = |wait: &'static str| sqlx::query(wait);
    one("SELECT 1").execute(&mut *held).await.unwrap();
    still.send_replace(true);
    let asked = one("SELECT 1").execute(&mut *held);
    let answer = tokio::time::timeout(std::time::Duration::from_secs(60), asked).await;
    let answer = answer.expect("it fails, and doesn't wait for good");
    assert!(matches!(answer, Err(sqlx::Error::Io(_))), "{answer:?}");
    drop(held);
    still.send_replace(false);
    // Those made while it was gone may take their 5 seconds to be given up.
    let started = std::time::Instant::now();
    while let Err(e) = one("SELECT 1").execute(&pool).await {
        assert!(started.elapsed().as_secs() < 60, "{e}");
    }
}

/// The hold on a connection that ends it must not keep it: the database would
/// go on holding its locks.
#[tokio::test]
async fn a_connection_the_server_lets_go_of_closes() {
    let url = empty_database().await;
    let pool = moose_server::db::pool(&url, SHORT).await.unwrap();
    let mut lost = pool.acquire().await.unwrap().detach();
    let me: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut lost)
        .await
        .unwrap();
    drop(lost);
    let started = std::time::Instant::now();
    let there = || {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM pg_stat_activity WHERE pid = $1")
            .bind(me)
            .fetch_one(&pool)
    };
    while there().await.unwrap() > 0 {
        assert!(started.elapsed().as_secs() < 10, "still open");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// Through a line, the database library can't tell one that starts again,
/// which it waits for, from one that closed the connection.
#[tokio::test]
async fn a_line_waits_for_a_database_that_starts_again() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::{TcpListener, TcpStream};
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = free.local_addr().unwrap();
    drop(free);
    let database = Database {
        host: at.ip().to_string(),
        port: at.port(),
    };
    let line = moose_server::db::line::start(database, SHORT)
        .await
        .unwrap();
    // One waits, and one doesn't.
    let mut asks = TcpStream::connect(("127.0.0.1", line)).await.unwrap();
    asks.write_all(b"?").await.unwrap();
    let mut leaves = TcpStream::connect(("127.0.0.1", line)).await.unwrap();
    leaves.write_all(b"?").await.unwrap();
    drop(leaves);
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let back = TcpListener::bind(at).await.unwrap();
    // Answers each, and tells who asked: the line also asks whether it is there.
    let (tell, mut asked) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut open = Vec::new();
        loop {
            let (mut far, _) = back.accept().await.unwrap();
            let first = far.read_u8().await;
            let _ = far.write_all(b"!").await;
            open.push(far);
            if first.is_ok_and(|first| first == b'?') {
                tell.send(()).unwrap();
            }
        }
    });
    assert_eq!(asks.read_u8().await.unwrap(), b'!');
    asked.recv().await.unwrap();
    let other = tokio::time::timeout(std::time::Duration::from_secs(1), asked.recv()).await;
    assert!(other.is_err(), "nobody waits for a second one");
}

/// An address given beside the host's name is where the database is.
#[tokio::test]
async fn an_address_given_beside_the_name_is_used() {
    let url = empty_database().await;
    let options: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
    let host = (options.get_host(), options.get_port());
    let at = tokio::net::lookup_host(host).await.unwrap().next().unwrap();
    let there = url.replacen(options.get_host(), "nowhere.invalid", 1);
    let there = format!("{there}?hostaddr={}", at.ip());
    let asked = moose_server::db::pool(&there, SHORT);
    let pool = tokio::time::timeout(std::time::Duration::from_secs(20), asked).await;
    let pool = pool.expect("reached at its address").unwrap();
    sqlx::query("SELECT 1").execute(&pool).await.unwrap();
}

/// A pooler between, which refuses who asks for settings as they connect.
#[tokio::test]
async fn a_pooler_that_takes_no_settings_is_connected_through() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::{TcpListener, TcpStream};
    let url = empty_database().await;
    let options: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
    let to = (options.get_host().to_owned(), options.get_port());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let serve = async |mut near: TcpStream, to: (String, u16)| -> std::io::Result<()> {
        let start = loop {
            let mut start = vec![0; near.read_u32().await? as usize - 4];
            near.read_exact(&mut start).await?;
            // Whether it speaks TLS: no.
            if start != [4, 210, 22, 47] {
                break start;
            }
            near.write_all(b"N").await?;
        };
        if start.windows(9).any(|part| part == b"\0options\0") {
            let said = b"SFATAL\0C08P01\0Munsupported startup parameter: options\0\0";
            near.write_all(b"E").await?;
            near.write_u32(said.len() as u32 + 4).await?;
            return near.write_all(said).await;
        }
        let mut far = TcpStream::connect(to).await?;
        far.write_u32(start.len() as u32 + 4).await?;
        far.write_all(&start).await?;
        tokio::io::copy_bidirectional(&mut near, &mut far)
            .await
            .map(|_| ())
    };
    tokio::spawn(async move {
        loop {
            let (near, _) = listener.accept().await.unwrap();
            tokio::spawn(serve(near, to.clone()));
        }
    });
    let (who, _) = url.rsplit_once('@').unwrap();
    let through = format!("{who}@{at}/{}", options.get_database().unwrap());
    let asked = moose_server::db::pool(&through, SHORT);
    let pool = tokio::time::timeout(std::time::Duration::from_secs(20), asked).await;
    let pool = pool.expect("connected").unwrap();
    sqlx::query("SELECT 1").execute(&pool).await.unwrap();
}

#[tokio::test]
async fn a_database_that_is_only_slow_is_waited_for() {
    let straight = empty_database().await;
    let own = moose_server::db::pool(&straight, SHORT).await.unwrap();
    let (url, _still) = between(&straight).await;
    let pool = moose_server::db::pool(&url, SHORT).await.unwrap();
    // Many times as long as one that is gone is waited for.
    let slow = || sqlx::query("SELECT pg_sleep(6)");
    let (straight, through) = tokio::join!(slow().execute(&own), slow().execute(&pool));
    straight.unwrap();
    through.unwrap();
    // And it, for its part, gives up a server that is gone.
    for pool in [own, pool] {
        let waits: String = sqlx::query_scalar("SHOW tcp_keepalives_idle")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(waits, "30");
    }
}

#[tokio::test]
async fn who_changes_something_while_the_disk_is_full_is_told_so() {
    let (server, owner, mut client) = founded().await;
    // As PostgreSQL answers then.
    for full in [
        "CREATE FUNCTION full_disk() RETURNS trigger LANGUAGE plpgsql
         AS $$ BEGIN RAISE EXCEPTION 'no room' USING ERRCODE = 'disk_full'; END $$",
        "CREATE TRIGGER full_disk BEFORE INSERT ON governance_log
         FOR EACH ROW EXECUTE FUNCTION full_disk()",
    ] {
        sqlx::query(full).execute(&server.pool).await.unwrap();
    }
    let entry = client.entry(&owner.identity, invite(b"room")).await;
    let refused = client.submit(entry).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Internal);
    assert!(refused.message.contains("disk is full"), "{refused:?}");
    sqlx::query("DROP TRIGGER full_disk ON governance_log")
        .execute(&server.pool)
        .await
        .unwrap();
    let entry = client.entry(&owner.identity, invite(b"room")).await;
    client.submit(entry).await.unwrap();
}

/// Every column the database has is in the list of what the server knows, and
/// the list names nothing that is gone.
#[tokio::test]
async fn all_that_is_stored_is_in_the_list_of_what_the_server_knows() {
    let server = TestServer::start().await;
    let stored: Vec<(String, String)> = sqlx::query_as(
        "SELECT table_name::text, column_name::text FROM information_schema.columns
         WHERE table_schema = 'public' AND table_name <> '_sqlx_migrations'",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    let list = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/what-the-server-knows.md"
    );
    let list = std::fs::read_to_string(list).unwrap();
    let names = |cell: &str| -> Vec<String> {
        let parts = cell.split('`').skip(1).step_by(2);
        parts.map(String::from).collect()
    };
    let mut listed = Vec::new();
    for line in list.lines().filter(|line| line.starts_with("| `")) {
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        let [table, columns, tells, until] = cells[..] else {
            panic!("not four cells: {line}");
        };
        assert!(!tells.is_empty() && !until.is_empty(), "left empty: {line}");
        for column in names(columns) {
            listed.push((names(table).remove(0), column));
        }
    }
    let all: std::collections::BTreeSet<_> = listed.iter().collect();
    assert_eq!(all.len(), listed.len(), "a column is listed twice");
    let missing: Vec<_> = stored.iter().filter(|c| !all.contains(c)).collect();
    assert!(
        missing.is_empty(),
        "say in docs/what-the-server-knows.md what these tell: {missing:?}"
    );
    let gone: Vec<_> = listed.iter().filter(|c| !stored.contains(c)).collect();
    assert!(gone.is_empty(), "no longer stored: {gone:?}");
}

/// A backup lacks which tokens were spent, so none from before it was put
/// back counts any more; and no app meets a number it was told before.
#[tokio::test]
async fn a_restored_server_ends_the_tokens_of_before() {
    let server = TestServer::start().await;
    let number = || async {
        let number: i64 = sqlx::query_scalar("SELECT number FROM tokens_ended")
            .fetch_one(&server.pool)
            .await
            .unwrap();
        number
    };
    let before = number().await;
    for (made_hours_ago, past) in [(0, 7), (10, 7 + 60)] {
        let before = number().await;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "SELECT set_config('moose.backup_made',
                 floor(extract(epoch FROM now()) - {made_hours_ago} * 3600)::text, false);
             {}
             RESET moose.backup_made;",
            include_str!("../../../deploy/after-restore.sql")
        )))
        .execute(&server.pool)
        .await
        .unwrap();
        assert!(number().await >= before + past, "{made_hours_ago} hours");
    }
    assert!(number().await > before);
}

/// Members with a sign-in and a file each, as both the backup and the server
/// have them.
async fn server_with(pool: &PgPool, names: &[&str]) {
    for name in names {
        let key = bytes_of(name);
        sqlx::query(
            "INSERT INTO identities (identity_key, document, version, recovery_key, address)
             VALUES ($1, '', 1, '', $2)",
        )
        .bind(&key)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
        for (sql, value) in [
            (
                "INSERT INTO home_accounts (identity_key, name) VALUES ($1, $2)",
                &key,
            ),
            (
                "INSERT INTO account_sessions (token_hash, name, expires_at) VALUES ($1, $2, now() + interval '1 day')",
                &key,
            ),
        ] {
            sqlx::query(sql)
                .bind(value)
                .bind(name)
                .execute(pool)
                .await
                .unwrap();
        }
        sqlx::query("INSERT INTO vault_versions (name, version) VALUES ($1, 5)")
            .bind(name)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires, read_hash, complete, created_at)
             VALUES ($1, 0, 1, '', 9, '', 0, $2, true, 0)",
        )
        .bind(&key[..16])
        .bind(&key)
        .execute(pool)
        .await
        .unwrap();
        message(pool).await;
    }
    sqlx::query(
        "INSERT INTO server_key (id, seed) VALUES (1, $1)
         ON CONFLICT (id) DO UPDATE SET seed = excluded.seed",
    )
    .bind(bytes_of("seed"))
    .execute(pool)
    .await
    .unwrap();
}

/// 32 bytes that stand for a name.
fn bytes_of(name: &str) -> Vec<u8> {
    name.bytes().cycle().take(32).collect()
}

async fn message(pool: &PgPool) {
    sqlx::query(
        "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time)
         VALUES (nextval('messages_id_seq'), 0, 1, '', 0, '', 0)",
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn number(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// `moosed after-restore`, as an operator's restore asks for it twice: what
/// ended or was deleted since the backup doesn't come back, and numbers go on
/// past what the server in use gave.
#[tokio::test]
async fn a_backup_beside_the_server_takes_its_place_without_what_ended_since() {
    use sqlx::ConnectOptions as _;
    let (live, beside) = (fresh_database().await, fresh_database().await);
    server_with(&beside, &["ann", "ben"]).await;
    server_with(&live, &["ann", "ben", "cleo"]).await;
    for _ in 0..3 {
        message(&live).await;
    }
    sqlx::raw_sql(
        "INSERT INTO password_requests (name, instead_of, device_key, record, wrapped, due_at)
             VALUES ('ann', '', '', '', '', now());
         UPDATE tokens_ended SET number = 10",
    )
    .execute(&beside)
    .await
    .unwrap();
    sqlx::raw_sql(
        "DELETE FROM account_sessions WHERE name = 'ben';
         UPDATE blobs SET removed = true WHERE id = (SELECT substr(identity_key, 1, 16) FROM home_accounts WHERE name = 'ben');
         UPDATE tokens_ended SET number = 9000",
    )
    .execute(&live)
    .await
    .unwrap();

    let url = live.connect_options().to_url_lossy().to_string();
    let other = beside.connect_options();
    let other = other.get_database().unwrap();
    let now = number(&live, "SELECT extract(epoch FROM now())::bigint").await;
    let ready = async |made| {
        moose_server::db::restored::ready(&url, other, made)
            .await
            .unwrap()
    };
    let lost = ready(Some(now - 60)).await;
    assert_eq!((lost.messages, lost.accounts), (4, 1));
    let bens: String = bytes_of("ben")[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(lost.files, [bens]);
    message(&live).await;
    assert_eq!(ready(Some(now - 60)).await.messages, 5);

    const SESSIONS: &str = "SELECT count(*) FROM account_sessions";
    const LAST: &str = "SELECT last_value FROM messages_id_seq";
    assert_eq!(number(&beside, SESSIONS).await, 1);
    assert_eq!(
        number(&beside, "SELECT count(*) FROM password_requests").await,
        0
    );
    assert!(number(&beside, "SELECT min(version) FROM vault_versions").await > 1 << 32);
    assert!(number(&beside, "SELECT number FROM tokens_ended").await > 9000);
    assert!(number(&beside, LAST).await > number(&live, LAST).await + (1 << 26));
    // The one in use is only read.
    assert_eq!(number(&live, SESSIONS).await, 2);
    assert_eq!(
        number(&live, "SELECT max(version) FROM vault_versions").await,
        5
    );

    // Taken back: what the restored one lacks was left behind, and not ended.
    let url = beside.connect_options().to_url_lossy().to_string();
    let first = live.connect_options();
    let back =
        moose_server::db::restored::ready(&url, first.get_database().unwrap(), Some(now - 30))
            .await
            .unwrap();
    assert!(back.files.is_empty());
    assert_eq!(number(&live, SESSIONS).await, 2);
    // And never the one in use itself.
    assert!(
        moose_server::db::restored::ready(&url, other, None)
            .await
            .is_err()
    );
}

/// Onto a machine whose database is new, nothing is known to have ended.
#[tokio::test]
async fn a_backup_for_an_empty_server_keeps_its_sign_ins() {
    use sqlx::ConnectOptions as _;
    let (empty, beside) = (empty_database().await, fresh_database().await);
    server_with(&beside, &["ann"]).await;
    let options = beside.connect_options();
    let name = options.get_database().unwrap();
    for url in [
        empty,
        options
            .to_url_lossy()
            .to_string()
            .replace(name, "no_such_database"),
    ] {
        let lost = moose_server::db::restored::ready(&url, name, Some(1))
            .await
            .unwrap();
        assert_eq!(lost, moose_server::db::restored::Lost::default());
    }
    assert_eq!(
        number(&beside, "SELECT count(*) FROM account_sessions").await,
        1
    );
}

/// An update copies the database, and the copy's server isn't to take it for
/// one that somebody put in place by hand.
#[tokio::test]
async fn a_copy_for_an_update_is_no_restored_database() {
    let pool = fresh_database().await;
    moose_server::db::after_restore(&pool).await.unwrap();
    // As the copy finds it: with the number of the one it was copied from.
    sqlx::query(
        "UPDATE server_settings SET value = convert_to(
             (SELECT system_identifier FROM pg_control_system()) || '/'
             || (SELECT oid FROM pg_database WHERE datname = 'template1') || '/'
             || 'server_settings'::regclass::oid, 'UTF8')
         WHERE name = 'database_seen'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let sql = include_str!("../../host/src/copied.sql");
    assert!(sql.contains("was.datname = 'moose'"));
    let sql = sql.replace("was.datname = 'moose'", "was.datname = 'template1'");
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&pool)
        .await
        .unwrap();
    message(&pool).await;
    let last = number(&pool, "SELECT last_value FROM messages_id_seq").await;
    moose_server::db::after_restore(&pool).await.unwrap();
    assert_eq!(
        number(&pool, "SELECT last_value FROM messages_id_seq").await,
        last
    );
}
