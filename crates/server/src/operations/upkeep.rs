//! Work beside the requests that goes on for as long as the server runs, so
//! that a fault in it ends neither it nor what comes after it.

use std::fmt::Display;
use std::panic::AssertUnwindSafe;
use std::time::Duration;

use futures_util::FutureExt as _;
use sqlx::PgPool;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::error::ServerError;

/// Pulls back what a clock that was ahead set to times which are yet to come,
/// now that it is right: until then nobody would follow a copy, take it over
/// from a server that is gone, tell of a failover or ask a server again. Each
/// service repairs its own tables; what is ahead by no more than it may
/// rightly be, and an hour, stays.
pub(crate) async fn pull_back(pool: &PgPool) -> Result<(), ServerError> {
    crate::doors::pull_back(pool).await?;
    crate::spaces::pull_back(pool).await?;
    crate::webhooks::pull_back(pool).await?;
    crate::failover::pull_back(pool).await?;
    Ok(())
}

/// How long a task that failed waits to start again: the first time, and
/// doubled at most to.
const AGAIN_AFTER: Duration = Duration::from_secs(5);
const AGAIN_AT_MOST: Duration = Duration::from_secs(1800);

/// Runs what `start` makes until it ends or is aborted, and starts it again
/// should it panic. The panic itself is in the log too, with its place.
pub(crate) fn keep_running<F>(
    what: &'static str,
    start: impl Fn() -> F + Send + 'static,
) -> JoinHandle<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    tokio::spawn(async move {
        let mut wait = AGAIN_AFTER;
        loop {
            let began = Instant::now();
            if AssertUnwindSafe(start()).catch_unwind().await.is_ok() {
                return;
            }
            if began.elapsed() > AGAIN_AT_MOST {
                wait = AGAIN_AFTER;
            }
            tracing::error!(what, again_in = ?wait, "a background task failed; starting it again");
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(AGAIN_AT_MOST);
        }
    })
}

/// One step of the hourly upkeep: whatever goes wrong in it is logged, and
/// the steps after it are taken all the same.
pub(crate) async fn step<T, E: Display>(what: &str, work: impl Future<Output = Result<T, E>>) {
    match AssertUnwindSafe(work).catch_unwind().await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => tracing::warn!(error = %e, "{what} failed; retrying in an hour"),
        Err(_) => tracing::error!("{what} failed; retrying in an hour"),
    }
}

/// Ends the process once something asks for a lock that a panic left
/// behind: from then on everything that needs it would fail, while the
/// server seems well. Started again (Docker does), it reads all anew from
/// the database.
pub fn end_with_a_lost_lock() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        report(panic);
        let said = panic.payload();
        let said = said.downcast_ref::<String>().map_or("", |s| s);
        if said.contains("PoisonError") {
            eprintln!(
                "moosed: an earlier fault left a part of the server unusable; stopping, to be started anew"
            );
            std::process::exit(1);
        }
    }));
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::{Arc, Mutex};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_background_task_that_panics_is_started_again_and_one_that_ends_is_not() {
        let runs = Arc::new(AtomicUsize::new(0));
        let counted = runs.clone();
        let task = keep_running("a test", move || {
            let runs = counted.clone();
            async move { assert!(runs.fetch_add(1, SeqCst) >= 3, "one of three faults") }
        });
        tokio::time::timeout(Duration::from_secs(60), task)
            .await
            .expect("ended")
            .unwrap();
        assert_eq!(runs.load(SeqCst), 4);
    }

    #[tokio::test]
    async fn a_step_that_panics_or_fails_leaves_the_next_to_be_taken() {
        let mut taken = 0;
        step("a test", async { panic!("a fault") as Result<(), String> }).await;
        step("a test", async { Err::<(), _>("no") }).await;
        step("a test", async {
            taken += 1;
            Ok::<_, String>(())
        })
        .await;
        assert_eq!(taken, 1);
    }

    /// Runs itself anew as a process of its own, which is to end.
    #[test]
    fn a_process_that_lost_a_lock_to_a_panic_ends_to_be_started_anew() {
        const CHILD: &str = "MOOSE_TEST_LOSES_A_LOCK";
        if std::env::var_os(CHILD).is_some() {
            end_with_a_lost_lock();
            let lock = Arc::new(Mutex::new(()));
            for fault in [true, false] {
                let lock = lock.clone();
                let _ = std::thread::spawn(move || {
                    let _held = lock.lock().expect("a test's lock");
                    assert!(!fault, "a fault while it is held");
                })
                .join();
            }
            return;
        }
        let name = "a_process_that_lost_a_lock_to_a_panic_ends_to_be_started_anew";
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ran.stderr);
        assert!(!ran.status.success(), "{said}");
        assert!(said.contains("to be started anew"), "{said}");
    }
}
