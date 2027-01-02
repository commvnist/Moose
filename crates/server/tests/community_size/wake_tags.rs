//! What it costs the database to find the devices a text wakes: as the
//! server does it, by a row for each device and community (`push_wakes`), and
//! in a made-up table of tags, numbers that say nothing by themselves and of
//! which each device registers some hundreds, in every layout that could do.
//!
//! 3,000 devices of 1,000 accounts; 40 % follow one busy channel, a fifth is
//! connected. A device has 64, 128, 256 or 512 tags for each of two periods.
//!
//! Only where nothing else runs, and with a database in a container of its
//! own that waits for its disk, do the figures say something:
//!
//! ```sh
//! cargo test -p moose-server --release --test community_size -- \
//!     --ignored --nocapture what_waking_by_tags_costs
//! ```

use super::*;
use futures_util::stream::iter;
use sha2::{Digest, Sha256};
use sqlx::{AssertSqlSafe, Row};

const DEVICES: usize = 3_000;
const CHANNELS: usize = 50;
/// Devices that register, and pushes that are sent, at the same time.
const REGISTER: usize = 16;
const SENDERS: usize = 20;
const ROUNDS: usize = 100;
/// What has to be shown to wake by a tag.
const ANY_TEXT: i16 = 1;
const MENTION: i16 = 2;
const EVERYONE: i16 = 3;

/// A table of tags: its name here, the types of a tag and of a session, the
/// column of `account_sessions` that is one, and what makes it.
type Layout = ([&'static str; 4], [&'static str; 3]);

const ROWS: &str = "CREATE TABLE wake_tags (tag TAG NOT NULL, session SESSION NOT NULL
    REFERENCES account_sessions (COLUMN) ON DELETE CASCADE, needs SMALLINT NOT NULL,
    period INT NOT NULL)";
const LOOSE_ROWS: &str = "CREATE TABLE wake_tags (tag TAG NOT NULL, session SESSION NOT NULL,
    needs SMALLINT NOT NULL, period INT NOT NULL)";
const SESSIONS: &str = "CREATE INDEX ON wake_tags (session)";
const TAG: &str = "CREATE INDEX ON wake_tags (tag)";
const HASH: &str = "CREATE INDEX ON wake_tags USING hash (tag)";
const COVERING: &str = "CREATE UNIQUE INDEX ON wake_tags (tag, session) INCLUDE (needs)";

#[rustfmt::skip]
const LAYOUTS: [Layout; 6] = [
    (["token hash, tag alone", "BYTEA", "BYTEA", "token_hash"], [ROWS, TAG, SESSIONS]),
    (["token hash, covering", "BYTEA", "BYTEA", "token_hash"], [ROWS, COVERING, SESSIONS]),
    (["id, tag alone", "UUID", "BIGINT", "id"], [ROWS, TAG, SESSIONS]),
    (["id, hash index", "UUID", "BIGINT", "id"], [ROWS, HASH, SESSIONS]),
    (["id, covering", "UUID", "BIGINT", "id"], [ROWS, COVERING, SESSIONS]),
    (["id, covering, no reference", "UUID", "BIGINT", "id"], [LOOSE_ROWS, COVERING, SESSIONS]),
];

/// The sessions $1 wakes that take $2, each with its account.
const FIND: &str =
    "SELECT s.id, t.tag, s.token_hash, s.name, coalesce(a.quiet_until > now(), false)
     FROM wake_tags t JOIN account_sessions s ON s.COLUMN = t.session
     JOIN home_accounts a ON a.name = s.name
     WHERE t.tag = ANY($1::text[]::TAG[]) AND t.needs = $2 AND s.expires_at > now()";
/// Without the sessions of $3.
const BUT: &str = " AND s.id <> ALL($3)";
/// With where its pushes go.
const FIND_ADDRESSES: &str = "SELECT s.id, t.tag, s.token_hash, s.name,
         coalesce(a.quiet_until > now(), false), p.endpoint, p.p256dh, p.auth
     FROM wake_tags t JOIN account_sessions s ON s.COLUMN = t.session
     JOIN home_accounts a ON a.name = s.name
     JOIN push_subscriptions p ON p.session = s.token_hash
     WHERE t.tag = ANY($1::text[]::TAG[]) AND t.needs = $2 AND s.expires_at > now()";
const TAGS_ALONE: &str = "EXPLAIN (ANALYZE, BUFFERS, TIMING OFF) SELECT t.tag, t.session
     FROM wake_tags t WHERE t.tag = ANY($1::text[]::TAG[]) AND t.needs = $2";

fn sql(layout: &Layout, text: &str) -> AssertSqlSafe<String> {
    let [_, tag, session, column] = layout.0;
    let text = text.replace("SESSION", session).replace("COLUMN", column);
    AssertSqlSafe(text.replace("TAG", tag))
}

fn hashed(what: &str, id: usize, period: i32) -> [u8; 32] {
    Sha256::digest(format!("{what} {id} {period}")).into()
}

fn session(device: usize) -> Vec<u8> {
    hashed("session", device, 0).to_vec()
}

/// `bytes` as a value of `kind`, in PostgreSQL's words.
fn text(kind: &str, bytes: &[u8]) -> String {
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}{hex}", if kind == "BYTEA" { "\\x" } else { "" })
}

/// A tag, as everybody who knows the place works it out.
fn tag(layout: &Layout, what: &str, id: usize, period: i32) -> String {
    text(layout.0[1], &hashed(what, id, period)[..16])
}

/// Whether `device` follows `channel`: 40 % the first, of the others fewer.
fn follows(device: usize, channel: usize) -> bool {
    let dice = hashed("follows", device * CHANNELS + channel, 0);
    let dice = usize::from(u16::from_be_bytes([dice[0], dice[1]])) % 1_000;
    dice < 400 * 4 / (channel + 4)
}

fn connected(device: usize) -> bool {
    device.is_multiple_of(5)
}

/// Registered the busy channel's tag as one that only @everyone may use.
fn lies(device: usize) -> bool {
    device % 50 == 7
}

/// The tags `device` wants in `period`, filled up with ones nobody shares.
fn wanted(layout: &Layout, device: usize, period: i32) -> Vec<(String, i16)> {
    let tag = |what, id| tag(layout, what, id, period);
    let account = device / DEVICES_EACH;
    let mut tags = vec![
        (tag("person", account), MENTION),
        (tag("everyone", 0), EVERYONE),
        (tag("role", account % 5), MENTION),
    ];
    tags.extend(
        (0..CHANNELS)
            .filter(|c| follows(device, *c))
            .map(|channel| {
                let lie = channel == 0 && lies(device);
                let needs = if lie { EVERYONE } else { ANY_TEXT };
                (tag("channel", channel), needs)
            }),
    );
    let own = |n| (tag("own", device * 1_000 + n), ANY_TEXT);
    tags.extend((tags.len()..64 << (device % 4)).map(own));
    tags
}

/// The database's work so far: seconds of processor of its container, and
/// bytes of WAL.
async fn work(pool: &PgPool) -> (f64, i64) {
    let sql =
        "SELECT pg_read_file('/sys/fs/cgroup/cpu.stat'), (pg_current_wal_lsn() - '0/0')::bigint";
    let row = sqlx::query(sql).fetch_one(pool).await.unwrap();
    let stat: String = row.get(0);
    let usage = stat.lines().next().unwrap().strip_prefix("usage_usec ");
    (usage.unwrap().parse::<f64>().unwrap() / 1e6, row.get(1))
}

/// Does `one` `times` times, `at_once` of them together, and prints how long
/// each took, and all, and the database's work for `per` of them.
async fn measure<F: Future<Output = ()>>(
    pool: &PgPool,
    name: &str,
    (times, at_once, per): (usize, usize, usize),
    one: impl Fn(usize) -> F,
) {
    let before = work(pool).await;
    let began = Instant::now();
    let one = &one;
    let each = iter(0..times).map(|n| async move {
        let began = Instant::now();
        one(n).await;
        began.elapsed().as_secs_f64() * 1e3
    });
    let mut each: Vec<f64> = each.buffer_unordered(at_once).collect().await;
    let took = began.elapsed();
    let after = work(pool).await;
    each.sort_unstable_by(f64::total_cmp);
    let share = per as f64 / times as f64;
    eprintln!(
        "  {name}: median {:.1} ms, worst {:.1}, all in {took:.1?}; for {per}: {:.1} ms of processor, {:.0} KB of WAL",
        each[times / 2],
        each[times - 1],
        (after.0 - before.0) * 1e3 * share,
        (after.1 - before.1) as f64 / 1e3 * share,
    );
}

/// Accounts, sessions and subscriptions, and how each device is woken today.
async fn fill(pool: &PgPool) {
    let devices: Vec<i64> = (0..DEVICES as i64).collect();
    let hashes: Vec<Vec<u8>> = (0..DEVICES).map(session).collect();
    let chosen = |device: usize| {
        let followed = (0..CHANNELS).filter(|c| follows(device, *c));
        let channels = followed.map(|c| pb::ChannelWake {
            channel: c as u64 + 1_000,
            level: pb::WakeLevel::All as i32,
        });
        let channels = channels.collect();
        let wake = pb::SetWake {
            channels,
            ..Default::default()
        };
        wake.encode_to_vec()
    };
    let places: Vec<Vec<u8>> = (0..DEVICES).map(chosen).collect();
    let mut tx = pool.begin().await.unwrap();
    #[rustfmt::skip]
    let tables = [
        ("home_accounts (name, identity_key)", "DISTINCT 'person-' || d / 3, sha256((d / 3)::text::bytea)"),
        ("account_sessions (token_hash, name, expires_at, id)",
            "h, 'person-' || d / 3, now() + interval '60 days', d"),
        ("push_subscriptions (session, endpoint, p256dh, auth, updated_at)",
            "h, 'https://push.example/' || repeat(md5(d::text), 5), h || h || '\\x00', substr(h, 1, 16), now()"),
        ("push_tokens (id, hash, session, created_at)", "substr(h, 1, 8), h, h, now()"),
        ("push_wakes (space, device, home, token, level, places, updated_at)",
            "0, h, 'chat.example', substr(h || h, 1, 40), 1, p, now()"),
    ];
    for (into, select) in tables {
        // Of an account only what a wake reads is there.
        let loose = "SET LOCAL session_replication_role = replica";
        sqlx::query(loose).execute(&mut *tx).await.unwrap();
        let insert = format!(
            "INSERT INTO {into} SELECT {select} FROM unnest($1::bigint[], $2::bytea[], $3::bytea[]) x(d, h, p)"
        );
        let insert = sqlx::query(AssertSqlSafe(insert)).bind(&devices);
        let insert = insert.bind(&hashes).bind(&places);
        insert.execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    sqlx::query("VACUUM ANALYZE").execute(pool).await.unwrap();
}

/// A text in the busy channel as the server handles it, by the same queries.
async fn today(pool: &PgPool, woken: &[usize]) {
    let all = woken.len();
    eprintln!("today, {all} woken");
    let sessions: Vec<Vec<u8>> = woken.iter().map(|d| session(*d)).collect();
    let ids: Vec<Vec<u8>> = sessions.iter().map(|s| s[..8].to_vec()).collect();
    let (sessions, ids) = (&sessions, &ids);
    let find = |_| async move {
        let rows = "SELECT device, home, token, level, places FROM push_wakes WHERE space = 0";
        let rows = sqlx::query(rows).fetch_all(pool).await.unwrap();
        assert_eq!(rows.len(), DEVICES);
        let rows = sqlx::query(
            "SELECT t.id, t.hash, t.session, s.name, coalesce(a.quiet_until > now(), false)
             FROM push_tokens t
             JOIN account_sessions s ON s.token_hash = t.session
             JOIN home_accounts a ON a.name = s.name
             WHERE t.id = ANY($1) AND s.expires_at > now()",
        );
        let rows = rows.bind(ids).fetch_all(pool).await.unwrap();
        assert_eq!(rows.len(), all);
    };
    measure(pool, "find for one text", (ROUNDS, 1, 1), find).await;
    measure(pool, "ten texts at once", (ROUNDS, 10, 1), find).await;
    let send = |n: usize| async move {
        let row = sqlx::query(
            "SELECT p.endpoint, p.p256dh, p.auth, coalesce(a.quiet_until > now(), false)
             FROM push_subscriptions p
             JOIN account_sessions s ON s.token_hash = p.session
             JOIN home_accounts a ON a.name = s.name
             WHERE p.session = $1 AND s.expires_at > now()",
        );
        row.bind(&sessions[n]).fetch_one(pool).await.unwrap();
    };
    measure(pool, "each push's address", (all, SENDERS, all), send).await;
}

/// Registers `device`'s tags for `periods`, in place of those before `until`.
async fn register(pool: &PgPool, layout: &Layout, device: usize, until: i32, periods: &[i32]) {
    let all = periods.iter().flat_map(|&period| {
        let tags = wanted(layout, device, period).into_iter();
        tags.map(move |(tag, needs)| (tag, (needs, period)))
    });
    let (tags, (needs, of)): (Vec<String>, (Vec<i16>, Vec<i32>)) = all.unzip();
    let insert =
        "INSERT INTO wake_tags (tag, session, needs, period) SELECT t, $1::text::SESSION, n, p
         FROM unnest($2::text[]::TAG[], $3::smallint[], $4::int[]) x(t, n, p)";
    let who = match layout.0[2] {
        "BIGINT" => device.to_string(),
        kind => text(kind, &session(device)),
    };
    let mut tx = pool.begin().await.unwrap();
    let delete = "DELETE FROM wake_tags WHERE session = $1::text::SESSION AND period < $2";
    let delete = sqlx::query(sql(layout, delete)).bind(&who).bind(until);
    delete.execute(&mut *tx).await.unwrap();
    let insert = sqlx::query(sql(layout, insert)).bind(&who).bind(tags);
    let insert = insert.bind(needs).bind(of).execute(&mut *tx).await;
    insert.unwrap();
    tx.commit().await.unwrap();
}

/// Who `tags` wake now: whoever takes it and isn't connected.
async fn find(pool: &PgPool, layout: &Layout, query: &str, tags: &[String]) -> usize {
    let but: Vec<i64> = (0..DEVICES)
        .filter(|d| connected(*d))
        .map(|d| d as i64)
        .collect();
    let rows = sqlx::query(sql(layout, query)).bind(tags).bind(ANY_TEXT);
    let rows = if query.contains("$3") {
        rows.bind(but)
    } else {
        rows
    };
    let rows = rows.fetch_all(pool).await.unwrap();
    let ids = rows.iter().map(|row| row.get::<i64, _>(0) as usize);
    ids.filter(|id| !connected(*id)).count()
}

/// The pages and the time it takes to find the tags' rows alone, and the size.
async fn looked_at(pool: &PgPool, layout: &Layout, when: &str, tags: &[String]) {
    let size =
        "SELECT pg_table_size('wake_tags') / 1000000, pg_indexes_size('wake_tags') / 1000000";
    let size = sqlx::query(size).fetch_one(pool).await.unwrap();
    let rows = sqlx::query(sql(layout, TAGS_ALONE))
        .bind(tags)
        .bind(ANY_TEXT);
    let rows = rows.fetch_all(pool).await.unwrap();
    let lines: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
    let line = |what| lines.iter().find(|l| l.contains(what)).unwrap().trim();
    eprintln!(
        "  {when}: table {} MB, indexes {} MB; its rows: {}, {}, {}",
        size.get::<i64, _>(0),
        size.get::<i64, _>(1),
        line("Buffers"),
        line("Execution"),
        line("Scan").split("  (").next().unwrap(),
    );
}

async fn by_tags(pool: &PgPool, layout: &Layout, woken: usize) {
    eprintln!("{}", layout.0[0]);
    for text in layout.1 {
        sqlx::query(sql(layout, text)).execute(pool).await.unwrap();
    }
    let everybody = (DEVICES, REGISTER, 1);
    let first = |d| register(pool, layout, d, 0, &[0, 1]);
    measure(pool, "registering at first", everybody, first).await;
    sqlx::query("VACUUM ANALYZE wake_tags")
        .execute(pool)
        .await
        .unwrap();
    let channel = |n| tag(layout, "channel", n, 1);
    let busy = vec![channel(0)];
    looked_at(pool, layout, "stored", &busy).await;

    let found = |query, tags, count| {
        move |_| async move {
            assert_eq!(find(pool, layout, query, tags).await, count);
        }
    };
    let without = format!("{FIND}{BUT}");
    for (name, query, at_once) in [
        ("find for one text", FIND, 1),
        ("active ones left out by the query", &without, 1),
        ("find with addresses", FIND_ADDRESSES, 1),
        ("ten at once, with addresses", FIND_ADDRESSES, 10),
    ] {
        let one = found(query, &busy, woken);
        measure(pool, name, (ROUNDS, at_once, 1), one).await;
    }
    let own = |n: usize| tag(layout, "own", n * 1_000 + 63, 1);
    let usual: Vec<String> = (0..5).map(channel).chain((5..50).map(own)).collect();
    let most: Vec<String> = (0..50).map(channel).collect();
    for (name, tags) in [
        ("50 tags, 5 of channels", &usual),
        ("50 channels' tags", &most),
    ] {
        let count = find(pool, layout, FIND_ADDRESSES, tags).await;
        let name = format!("{name}, {count} to wake");
        let one = found(FIND_ADDRESSES, tags, count);
        measure(pool, &name, (ROUNDS / 5, 1, 1), one).await;
    }

    let next = |d| register(pool, layout, d, 1, &[2]);
    measure(pool, "a period begins, new ones alone", everybody, next).await;
    looked_at(pool, layout, "before a vacuum", &busy).await;
    let again = |d| register(pool, layout, d, 3, &[1, 2]);
    measure(pool, "a period begins, all anew", everybody, again).await;
    looked_at(pool, layout, "before a vacuum", &busy).await;
    sqlx::query("DROP TABLE wake_tags")
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement: run it by name, in release and alone, when how devices are woken changes"]
async fn what_waking_by_tags_costs() {
    let database = empty_database().await;
    let pool = moose_server::db::connect(&database).await.unwrap();
    fill(&pool).await;
    let woken = |d: &usize| follows(*d, 0) && !connected(*d) && !lies(*d);
    let woken: Vec<usize> = (0..DEVICES).filter(woken).collect();
    today(&pool, &woken).await;
    for layout in &LAYOUTS {
        by_tags(&pool, layout, woken.len()).await;
    }
}
