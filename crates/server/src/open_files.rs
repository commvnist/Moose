//! Room for open files: every connection holds one, so the system's limit
//! on them caps how many people this process can serve.

use std::time::Duration;

/// How often [`watch`] looks.
const WATCH_EVERY: Duration = Duration::from_secs(10);

/// The limit, once [`raise_limit`] has found it.
#[cfg(target_os = "linux")]
static LIMIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

/// Raises this process's limit on open files to the most the system lets
/// it have (container runtimes often start it at 1,024), and logs it. A
/// limit that can't be raised stays as it is.
pub fn raise_limit() {
    #[cfg(target_os = "linux")]
    {
        use rustix::process::{Resource, Rlimit, prlimit};
        // Not by `getrlimit`, which can't say that a container's rules
        // refused the call, and then gives any number.
        let listed = std::fs::read_to_string("/proc/self/limits");
        let Some((was, maximum)) = listed.ok().as_deref().and_then(limits) else {
            tracing::warn!(
                "/proc/self/limits doesn't tell the limit on open files: it stays as it is, and no warning will come before connections fail for want of them"
            );
            return;
        };
        let most = Rlimit {
            current: maximum,
            maximum,
        };
        let limit = match prlimit(None, Resource::Nofile, most) {
            Ok(_) => {
                tracing::info!(
                    ?was,
                    limit = ?maximum,
                    "open files, one for each connection"
                );
                maximum
            }
            Err(e) => {
                tracing::warn!(error = %e, limit = ?was, ?maximum, "could not raise the limit on open files, one for each connection");
                was
            }
        };
        if let Some(limit) = limit {
            let _ = LIMIT.set(limit);
        }
    }
}

/// The limit on open files and the most it may be raised to, as
/// `/proc/self/limits` lists them; each None where there is none.
#[cfg(target_os = "linux")]
fn limits(listed: &str) -> Option<(Option<u64>, Option<u64>)> {
    let line = listed
        .lines()
        .find_map(|l| l.strip_prefix("Max open files"))?;
    let mut limits = line.split_whitespace().map(|limit| match limit {
        "unlimited" => Some(None),
        number => number.parse().ok().map(Some),
    });
    Some((limits.next()??, limits.next()??))
}

/// Warns while there is still room to act: once each time four fifths of
/// the files this process may open are. At the limit nobody else can
/// connect. Returns at once where the system has no limit or doesn't tell.
pub async fn watch() {
    let mut tick = tokio::time::interval(WATCH_EVERY);
    let mut warned = false;
    while let Some((open, limit)) = usage() {
        let short = open >= limit / 5 * 4;
        if short && !warned {
            tracing::warn!(
                open,
                limit,
                "nearly out of open files, and then nobody else can connect: raise the service's nofile limit, or run more server processes (COMVOIP_PROCESSES)"
            );
        }
        warned = short;
        tick.tick().await;
    }
}

/// The files this process has open, and how many it may; None where the
/// system has no limit or doesn't tell.
fn usage() -> Option<(u64, u64)> {
    #[cfg(target_os = "linux")]
    {
        let limit = *LIMIT.get()?;
        // Reading the folder takes a file too: it fails once none is left.
        let open = std::fs::read_dir("/proc/self/fd").map_or(limit, |files| files.count() as u64);
        Some((open, limit))
    }
    #[cfg(not(target_os = "linux"))]
    None
}
