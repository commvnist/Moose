//! The schema: a server goes on starting on a database a newer release
//! migrated, which is its way back.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use common::*;
use moose_server::db::line::{Database, Watch};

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

/// As a 0.13 leaves them, and as it goes on writing them after a rollback.
#[tokio::test]
async fn times_kept_by_0_13_become_days_and_it_can_go_on_writing_its_own() {
    let pool = fresh_database().await;
    sqlx::raw_sql(
        "ALTER TABLE sign_in_places DROP COLUMN sealed;
         ALTER TABLE account_sessions DROP COLUMN made_under;
         ALTER TABLE claimed_key_packages DROP COLUMN call,
             ALTER COLUMN claimed_at SET DEFAULT now();
         DELETE FROM _sqlx_migrations WHERE version = 290;
         INSERT INTO identities (identity_key, document, version, recovery_key, address)
             VALUES (repeat('a', 32)::bytea, '', 1, '', 'ada@localhost');
         INSERT INTO home_accounts (name, identity_key, user_handle) VALUES ('ada', repeat('a', 32)::bytea, 'ada');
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
            "SELECT concat_ws(' ', convert_from(reference, 'UTF8'), call,
                 claimed_at = date_trunc('day', claimed_at, 'UTC'))
             FROM claimed_key_packages ORDER BY claimed_at"
        )
        .await,
        ["before f t", "after f t"]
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
    // Past all a failover may have left free since, and what it gave then.
    let most = 2 * moose_server::moves::FAILOVER_GAP as i64;
    assert!(id >= 2 * most, "{id}");
    start().await;
    assert_eq!(state().await, (id, 1), "done once");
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

/// The steps go by the clock, so a backup put back twice gives none out
/// twice. Space 5 is a conversation hosted here, 6 a replica of one hosted
/// elsewhere.
#[tokio::test]
async fn only_a_database_that_went_back_has_the_steps_of_groups_hosted_here_moved_on() {
    let pool = fresh_database().await;
    moose_server::db::after_restore(&pool).await.unwrap();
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
    moose_server::db::after_restore(&pool).await.unwrap();
    assert_eq!(steps().await, as_they_were);
    let posts = "SELECT count(*) FROM webhook_posts";
    let waiting: i64 = sqlx::query_scalar(posts).fetch_one(&pool).await.unwrap();
    assert_eq!(waiting, 1, "a post nobody delivered is kept");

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
        let lost = moose_server::db::steps_lost(&mut conn, 0).await.unwrap();
        let lost = lost.expect("steps were lost") as i64;
        assert!((before..=minutes()).contains(&(lost >> 20)), "{lost}");
        assert!(moose_server::db::went_back_lately(&pool).await.unwrap());
    }
}

/// Two processes that start on one database at the same moment, as after an
/// install with `MOOSE_PROCESSES`, both start: while one waits for the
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
    let waited = moose_server::db::migrate_within(&pool, within).await;
    let said = waited.unwrap_err().to_string();
    assert!(said.contains("another process is still changing"), "{said}");
    drop(other);
    let within = std::time::Duration::from_secs(10);
    moose_server::db::migrate_within(&pool, within)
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

/// A pool straight to the database, whose connections end once `asked`
/// doesn't answer: a server that stands still as a whole can't be had here.
async fn watched(asked: std::net::SocketAddr) -> PgPool {
    let options: sqlx::postgres::PgConnectOptions = empty_database().await.parse().unwrap();
    let database = Database {
        host: asked.ip().to_string(),
        port: asked.port(),
    };
    let watch = Watch::start(database, options.get_port(), SHORT);
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(3)
        .after_connect(move |connection, _| {
            let watch = watch.clone();
            Box::pin(async move { watch.hold(connection).await })
        })
        .connect_with(options)
        .await
        .unwrap()
}

#[tokio::test]
async fn connections_straight_to_a_database_that_is_gone_end_too() {
    // It takes connections, and nobody ever answers.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pool = watched(silent.local_addr().unwrap()).await;
    let asked = sqlx::query("SELECT pg_sleep(60)").execute(&pool);
    let answer = tokio::time::timeout(std::time::Duration::from_secs(30), asked).await;
    let answer = answer.expect("it fails, and doesn't wait for good");
    assert!(matches!(answer, Err(sqlx::Error::Io(_))), "{answer:?}");
    // And whoever asks next gets a new one.
    sqlx::query("SELECT 1").execute(&pool).await.unwrap();
}

/// The hold on a connection that ends it must not keep it: the database would
/// go on holding its locks.
#[tokio::test]
async fn a_connection_the_server_lets_go_of_closes() {
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = silent.local_addr().unwrap();
    tokio::spawn(async move {
        use tokio::io::AsyncWriteExt as _;
        while let Ok((mut asker, _)) = silent.accept().await {
            let _ = asker.write_all(b"N").await;
        }
    });
    let pool = watched(at).await;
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
    let waits: String = sqlx::query_scalar("SHOW tcp_keepalives_idle")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(waits, "30");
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
