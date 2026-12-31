//! What the server's owner should know before members notice: a disk that
//! fills up, calls that don't work, a database out of reach. Each is logged
//! once when it starts and once when it ends, and `moosed status` shows
//! it as it is now. Another server's changed key, which has no end, is
//! logged daily for two weeks. `/healthz` answers strangers, and Docker and
//! Caddy act on it, so it only says whether this process can serve.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::error::ServerError;
use crate::{App, servers};

const EVERY: Duration = Duration::from_secs(60);
/// How often the servers that changed their key are named in the log again,
/// which `moose logs` shows two days of.
const CHANGED_KEYS_EVERY: Duration = Duration::from_secs(24 * 3600);
/// How long calls have to be out of reach to be worth a line: longer than
/// the call server takes to restart.
const CONFIRM: Duration = Duration::from_secs(10);
/// Percent of the disk used at which the owner is told, each once.
const NEARLY_FULL: [u8; 2] = [80, 90];

/// Something that works or doesn't. [`Outage::now`] says when that changed,
/// so it's logged once, not each time it's asked.
#[derive(Default)]
pub struct Outage(AtomicBool);

impl Outage {
    /// Whether this is news.
    pub fn now(&self, down: bool) -> bool {
        self.0.swap(down, Ordering::Relaxed) != down
    }

    pub fn is_on(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The disk a folder is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Disk {
    pub free_kb: u64,
    pub used_percent: u8,
}

impl Disk {
    /// The disk `folder` is on, as `df` tells it; none where it can't be
    /// read.
    fn of(folder: &Path) -> Option<Self> {
        let said = std::process::Command::new("df")
            .arg("-Pk")
            .arg(folder)
            .output()
            .ok()?;
        Self::parse(&String::from_utf8_lossy(&said.stdout))
    }

    /// `df -P`'s second line: device, size, used, available, percent.
    fn parse(said: &str) -> Option<Self> {
        let line = said.lines().nth(1)?;
        let mut fields = line.split_whitespace().skip(3);
        Some(Self {
            free_kb: fields.next()?.parse().ok()?,
            used_percent: fields.next()?.strip_suffix('%')?.parse().ok()?,
        })
    }

    /// How many of [`NEARLY_FULL`] are reached, where `before` were. One is
    /// left again only 2 points below, so a disk right at it isn't news
    /// each minute.
    fn level(self, before: usize) -> usize {
        NEARLY_FULL
            .iter()
            .enumerate()
            .filter(|(i, mark)| self.used_percent + if *i < before { 2 } else { 0 } >= **mark)
            .count()
    }
}

pub(crate) async fn disk_of(config: &Config) -> Option<Disk> {
    let folder = config.media_dir.clone();
    tokio::task::spawn_blocking(move || Disk::of(&folder))
        .await
        .ok()?
}

/// Looks each minute until the server stops.
pub async fn watch(app: Arc<App>) {
    let mut tick = tokio::time::interval(EVERY);
    let mut level = 0;
    // The servers that changed their key, as last told, and when all were.
    let (mut told, mut told_at) = (Vec::new(), None::<Instant>);
    let unread = Outage::default();
    loop {
        tick.tick().await;
        if let Some(disk) = disk_of(&app.config).await {
            let now = disk.level(level);
            let (used, free_mb) = (disk.used_percent, disk.free_kb / 1024);
            if now > level {
                tracing::warn!(
                    used_percent = used,
                    free_mb,
                    "the server's disk is nearly full; once it is full, nobody can send. Free some space or add a disk"
                );
            } else if now < level {
                tracing::info!(
                    used_percent = used,
                    free_mb,
                    "the server's disk has more room again"
                );
            }
            level = now;
        }
        match changed(&app).await {
            Ok(changed) => {
                if unread.now(false) {
                    tracing::info!("looking for other servers' changed keys works again");
                }
                let again = told_at.is_none_or(|at| at.elapsed() >= CHANGED_KEYS_EVERY);
                for server in &changed {
                    if again || !told.contains(server) {
                        tracing::warn!(
                            server,
                            "another server changed its key, as one that was set up anew does. Ask its owner, in another way than through that server, whether they did. If not, someone else may be answering under its name: tell the people here who write with people there, and take it out of MOOSE_NETWORK_SERVERS if you list it"
                        );
                    }
                }
                if again {
                    told_at = Some(Instant::now());
                }
                told = changed;
            }
            Err(e) => {
                if unread.now(true) {
                    tracing::warn!(error = %e, "looking for other servers' changed keys failed; retrying each minute");
                }
            }
        }
        if app.calls.available() {
            let mut answer = app.calls.check().await;
            if answer.is_err() && !app.calls.outage.is_on() {
                tokio::time::sleep(CONFIRM).await;
                answer = app.calls.check().await;
            }
            if app.calls.outage.now(answer.is_err()) {
                match answer {
                    Ok(()) => tracing::info!("calls work again"),
                    Err(e) => {
                        tracing::error!(error = %e, "calls don't work: the call server (LiveKit) doesn't answer. Messages still work")
                    }
                }
            }
        }
    }
}

/// Notes the keys of other servers in the cards held, and names those whose
/// key changed lately.
async fn changed(app: &App) -> Result<Vec<String>, ServerError> {
    servers::note_keys(app).await?;
    Ok(sqlx::query_scalar(servers::CHANGED_KEYS)
        .fetch_one(&app.pool)
        .await?)
}

/// Prints how the server stands, one `name: value` line per part, for its
/// owner and `moose doctor`. No names, addresses or secrets, so it can be
/// shown to someone who helps. Returns whether everything works.
pub async fn status(config: &Config) -> bool {
    println!("version: {}", env!("CARGO_PKG_VERSION"));
    let mut works = true;
    let mut part = |name: &str, answer: Result<String, String>| {
        works &= answer.is_ok();
        println!(
            "{name}: {}",
            answer.unwrap_or_else(|e| format!("failed: {}", e.lines().next().unwrap_or_default()))
        );
    };
    part("database", counts(config).await);
    part("conversations", conversations(config).await);
    part(
        "valkey",
        match &config.valkey_url {
            None => Ok("off".into()),
            Some(url) => crate::bus::ping(url).await.map(|()| "ok".into()),
        },
    );
    part("calls", {
        let calls = crate::calls::Calls::new(config.livekit.clone(), config.federated_calls);
        if calls.available() {
            calls
                .check()
                .await
                .map(|()| "ok".into())
                .map_err(|e| e.to_string())
        } else {
            Ok("off".into())
        }
    });
    part(
        "disk",
        Ok(disk_of(config).await.map_or("unknown".into(), |d| {
            format!("{}% used, {} MB free", d.used_percent, d.free_kb / 1024)
        })),
    );
    part("servers", changed_keys(config).await);
    part("clock", clock(config).await);
    part("indexes", indexes(config).await);
    works
}

/// How many other servers changed their key lately: nothing that fails, but
/// their owners should be asked.
async fn changed_keys(config: &Config) -> Result<String, String> {
    let (changed,): (Vec<String>,) = read(config, servers::CHANGED_KEYS).await?;
    Ok(match changed.len() {
        0 => "ok".into(),
        n => format!("{n} changed their key in the last 14 days"),
    })
}

/// Whether the clock jumped and what goes by its age waits for that.
async fn clock(config: &Config) -> Result<String, String> {
    let (said,): (String,) = read(config, crate::expiry::STATUS).await?;
    Ok(said)
}

/// Whether an index waits for a later start (`db::migrate`): the server runs
/// without it.
async fn indexes(config: &Config) -> Result<String, String> {
    let (built,): (Vec<i64>,) = read(
        config,
        "SELECT coalesce(array_agg(version), '{}') FROM _sqlx_migrations WHERE success",
    )
    .await?;
    Ok(match crate::db::indexes_left(&built) {
        0 => "ok".into(),
        n => format!(
            "{n} not built yet: the disk had too little room, or the database stopped meanwhile"
        ),
    })
}

async fn counts(config: &Config) -> Result<String, String> {
    let (accounts, messages, bytes): (i64, i64, i64) = read(
        config,
        "SELECT (SELECT count(*) FROM home_accounts), \
                (SELECT count(*) FROM messages), \
                pg_database_size(current_database())",
    )
    .await?;
    Ok(format!(
        "ok, {accounts} accounts, {messages} messages, {} MB",
        bytes / 1_048_576
    ))
}

/// Whether entries are missing from a stored log, which keeps its
/// conversation closed (spaces.rs).
async fn conversations(config: &Config) -> Result<String, String> {
    let (broken,): (i64,) = read(
        config,
        "SELECT count(*) FROM (SELECT 1 FROM governance_log \
             GROUP BY space HAVING count(*) <> max(sequence) + 1) broken",
    )
    .await?;
    match broken {
        0 => Ok("ok".into()),
        n => Err(format!(
            "{n} can't be opened, since entries of their history are missing; the server's log names them at its start"
        )),
    }
}

/// The one row `query` reads.
async fn read<T>(config: &Config, query: &'static str) -> Result<T, String>
where
    T: for<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> + Send + Unpin,
{
    use sqlx::Connection;
    let read = async {
        // Without `db::connect`, which waits for a database and changes its
        // tables.
        let mut db = sqlx::PgConnection::connect(&config.database_url).await?;
        sqlx::query_as(query).fetch_one(&mut db).await
    };
    match tokio::time::timeout(Duration::from_secs(10), read).await {
        Ok(Ok(row)) => Ok(row),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("no answer within 10 seconds".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nearly_full_disk_is_news_once_at_each_mark() {
        let said = |percent: u8| {
            let df = format!(
                "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
                 /dev/sda1 100 {percent} 2048 {percent}% /var/lib/moose\n"
            );
            Disk::parse(&df).expect("df's answer")
        };
        assert_eq!(said(79).free_kb, 2048);
        let mut level = 0;
        let levels = [79, 80, 79, 80, 90, 89, 95, 87, 79, 77].map(|percent| {
            level = said(percent).level(level);
            level
        });
        assert_eq!(levels, [0, 1, 1, 1, 2, 2, 2, 1, 1, 0]);
    }
}
