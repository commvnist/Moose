//! Room for open files: every connection holds one, so the system's limit
//! on them caps how many people this process can serve.

use std::time::Duration;

/// How often [`watch`] looks.
const WATCH_EVERY: Duration = Duration::from_secs(10);

/// Raises this process's limit on open files to the most the system lets
/// it have (container runtimes often start it at 1,024), and logs it. A
/// limit that can't be raised stays as it is.
pub fn raise_limit() {
    #[cfg(unix)]
    {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        let was = getrlimit(Resource::Nofile);
        let most = Rlimit {
            current: was.maximum,
            ..was
        };
        if let Err(e) = setrlimit(Resource::Nofile, most) {
            tracing::warn!(error = %e, limit = ?was.current, "could not raise the limit on open files");
        }
        let limit = getrlimit(Resource::Nofile).current;
        tracing::info!(was = ?was.current, ?limit, "open files, one for each connection");
    }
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
        use rustix::process::{Resource, getrlimit};
        let limit = getrlimit(Resource::Nofile).current?;
        // Reading the folder takes a file too: it fails once none is left.
        let open = std::fs::read_dir("/proc/self/fd").map_or(limit, |files| files.count() as u64);
        Some((open, limit))
    }
    #[cfg(not(target_os = "linux"))]
    None
}
