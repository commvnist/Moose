//! What is wrong with the server for longer: noted with when it began, so
//! that an address of the owner's is told of it (`MOOSE_NOTICE_URL`), and its
//! administrators after a week that the owner is needed. The app tells the
//! owner itself (host.rs).
//!
//! Only who runs the machine names that address, and nobody reads it back.
//! It is told in a sentence for each kind of trouble that says nothing of the
//! server, its members or messages, as whoever runs the service there reads
//! it. The request goes to a public address only, like a push, so it can't be
//! aimed at this server's own network by a name that leads there.

use std::sync::Arc;
use std::time::Duration;

use moose_proto::v1 as pb;

use crate::App;
use crate::config::Config;
use crate::error::ServerError;

const EVERY: Duration = Duration::from_secs(60);
/// What is over sooner isn't told: the call server starts anew, say.
const CONFIRM_SECONDS: i32 = 600;
/// While it lasts, it is told again after this long, and administrators are
/// told that the owner is needed.
const WEEK_SECONDS: i32 = 7 * 86_400;
/// When one that didn't get there is tried again.
const AGAIN_SECONDS: i32 = 3600;
/// So long which versions are out can't be told before it is trouble.
const BLIND_SECONDS: u64 = 3 * 86_400;
/// A disk this full is trouble, until it is below the second.
const DISK_FULL: u32 = 90;
const DISK_WELL: u32 = 85;

/// Told once for each certificate: it lasts for weeks, and the one after it is
/// trouble of its own.
const CERTIFICATE: &str = "certificate";
/// Over by itself, so administrators aren't told that the owner is needed.
const CLOCK: &str = "clock";
/// Each kind, and the sentence the address gets.
const KINDS: [(&str, &str); 13] = [
    (
        "backup",
        "Your Moose server has no fresh backup. To see why, type on the server: sudo moose doctor",
    ),
    (
        "disk",
        "Your Moose server's disk is nearly full. Once it is, nobody can send. To see what helps, type on the server: sudo moose doctor",
    ),
    (
        "update",
        "A new version didn't start on your Moose server, so the one before runs on. To try again and see why, type on the server: sudo moose update",
    ),
    (
        "blind",
        "Your Moose server hasn't been able to see which new versions are out for 3 days, so none is installed. To see why, type on the server: sudo moose update",
    ),
    (
        "late",
        "A new version has been out for more than a week and hasn't installed itself on your Moose server. To install it, type on the server: sudo moose update",
    ),
    (
        "copy",
        "The backups of your Moose server don't get to your other machine. To see why, type on the server: sudo moose doctor",
    ),
    (
        "change",
        "A change of your Moose server is half done. It goes on by itself; to see how the server is now, type on the server: sudo moose doctor",
    ),
    (
        "part",
        "A part of your Moose server isn't well. To see which and what helps, type on the server: sudo moose doctor",
    ),
    (
        "quiet",
        "Nothing looks after your Moose server any more: it makes no backups and installs no new versions. To see why, type on the server: sudo moose doctor",
    ),
    (
        "release",
        "A release of Moose that your server was offered, or the one it runs, isn't what others get. Install none until you know more. To see what was found, type on the server: sudo moose doctor",
    ),
    (
        CERTIFICATE,
        "Your Moose server's certificate should have been renewed by now and wasn't. Once it ends, in some days or weeks, nobody who reaches the server directly can use it, nor anyone through a proxy that checks it. To see why, type on the server: sudo moose doctor",
    ),
    (
        "calls",
        "Calls don't work on your Moose server; messages do. To see why, type on the server: sudo moose doctor",
    ),
    (
        CLOCK,
        "The clock of your Moose server went ahead by more than a day, or the server was off for so long. If the clock is wrong, put it right soon: after an hour messages that disappear are deleted too early, and after 3 days more than those. To check it, type on the server: sudo moose doctor",
    ),
];
const TEST: &str =
    "This is a test from your Moose server. When something is wrong with it, you hear of it here.";

/// The kinds of trouble in `state`, and whether the clock went `far_ahead`.
/// `before`: those there were.
fn kinds(state: &pb::HostState, far_ahead: bool, before: &[String]) -> Vec<&'static str> {
    let full = if before.iter().any(|k| k == "disk") {
        DISK_WELL
    } else {
        DISK_FULL
    };
    // Who turned the nightly backup off has none on purpose.
    let missing = state.stale && state.nightly != Some(false);
    let there = |kind: &str| match kind {
        "backup" => state.backup_failed.is_some() || missing,
        "disk" => state.disk_used_percent >= full,
        "update" => state.update_failed_at > 0 || state.update_stuck > 0,
        "blind" => state.blind_since != 0 && state.blind_since + BLIND_SECONDS <= state.now,
        // Where versions install themselves, a newer one is named only then.
        "late" => state.updates_at_night && !state.held && !state.newer.is_empty(),
        // A machine that copies each night tries again only the next one.
        "copy" => state.copy_every > 0 && state.copy_failed.is_some(),
        "change" => state.changing_since != 0,
        // Of calls the server says it itself.
        "part" => state.ill_since != 0 && state.ill != "calls",
        "quiet" => state.quiet_since != 0,
        "release" => !state.release_hides.is_empty() || !state.release_missing.is_empty(),
        CERTIFICATE => state.certificate_ends != 0,
        CLOCK => far_ahead,
        _ => state.calls == "down",
    };
    let all = KINDS.iter().map(|(kind, _)| *kind);
    all.filter(|kind| there(kind)).collect()
}

/// Looks each minute until the server stops, first once it is known whether
/// calls work.
pub(crate) async fn watch(app: Arc<App>) {
    tokio::time::sleep(2 * EVERY).await;
    let mut tick = tokio::time::interval(EVERY);
    let failing = crate::health::Outage::default();
    loop {
        tick.tick().await;
        let looked = look(&app).await;
        if failing.now(looked.is_err())
            && let Err(e) = looked
        {
            tracing::warn!(error = %e, "noting what is wrong with the server failed; retrying each minute");
        }
    }
}

/// Notes what is wrong now, and tells the owner's address of what is due.
pub async fn look(app: &App) -> Result<(), ServerError> {
    let before: Vec<String> = sqlx::query_scalar("SELECT kind FROM host_troubles")
        .fetch_all(&app.pool)
        .await?;
    let far_ahead = (app.delivery.clock).is_far_ahead(crate::gateway::now_seconds());
    let now = kinds(&crate::host::machine(app).await, far_ahead, &before);
    sqlx::query("DELETE FROM host_troubles WHERE NOT kind = ANY($1)")
        .bind(&now)
        .execute(&app.pool)
        .await?;
    sqlx::query(
        "INSERT INTO host_troubles (kind) SELECT unnest($1::text[]) ON CONFLICT DO NOTHING",
    )
    .bind(&now)
    .execute(&app.pool)
    .await?;
    // A time to come is of a clock that was wrong: nothing would be told until
    // then.
    sqlx::query(
        "UPDATE host_troubles
         SET since = least(since, now()), told_at = CASE WHEN told_at <= now() THEN told_at END
         WHERE since > now() OR told_at > now()",
    )
    .execute(&app.pool)
    .await?;
    let Some(address) = &app.config.notice_url else {
        return Ok(());
    };
    // Several processes look, and one tells.
    let to_tell: Vec<String> = sqlx::query_scalar(
        "UPDATE host_troubles SET told_at = now()
         WHERE since <= now() - make_interval(secs => $1)
           AND (told_at IS NULL
                OR (told_at <= now() - make_interval(secs => $2) AND told_at > '-infinity'))
         RETURNING kind",
    )
    .bind(f64::from(CONFIRM_SECONDS))
    .bind(f64::from(WEEK_SECONDS))
    .fetch_all(&app.pool)
    .await?;
    if to_tell.is_empty() {
        return Ok(());
    }
    let sender = crate::push::outward(app.config.push_any_endpoint);
    for (kind, text) in KINDS
        .iter()
        .filter(|(kind, _)| to_tell.iter().any(|t| t == kind))
    {
        let Err(why) = send(&sender, address, text).await else {
            if *kind == CERTIFICATE {
                // Told for good: this is before any time at which it is due.
                sqlx::query("UPDATE host_troubles SET told_at = '-infinity' WHERE kind = $1")
                    .bind(kind)
                    .execute(&app.pool)
                    .await?;
            }
            continue;
        };
        tracing::warn!(
            kind,
            why,
            "the owner's address (MOOSE_NOTICE_URL) wasn't told; trying again in an hour"
        );
        sqlx::query(
            "UPDATE host_troubles SET told_at = now() - make_interval(secs => $2) WHERE kind = $1",
        )
        .bind(kind)
        .bind(f64::from(WEEK_SECONDS - AGAIN_SECONDS))
        .execute(&app.pool)
        .await?;
    }
    Ok(())
}

/// Sends `text`, and says why it didn't get there without naming the address.
async fn send(
    sender: &reqwest::Client,
    to: &reqwest::Url,
    text: &'static str,
) -> Result<(), String> {
    let answer = sender
        .post(to.clone())
        .header("Content-Type", "text/plain; charset=utf-8")
        .body(text)
        .send()
        .await
        .map_err(|e| why_not(&e.without_url(), to))?;
    let status = answer.status();
    if status.is_success() {
        Ok(())
    } else {
        Err(format!("it answered {status}"))
    }
}

/// What is at the bottom of `e`, in its own words but without the address.
fn why_not(e: &reqwest::Error, to: &reqwest::Url) -> String {
    let mut cause: &dyn std::error::Error = e;
    let mut said = vec![cause.to_string()];
    while let Some(next) = cause.source() {
        cause = next;
        said.push(cause.to_string());
    }
    // Some say again what the one inside them says.
    said.dedup();
    let said = said.join(": ");
    match to.host_str() {
        Some(host) => said.replace(host, "the address"),
        None => said,
    }
}

/// Sends the owner's address a test. None if there is no address.
pub async fn test(config: &Config) -> Option<Result<(), String>> {
    let address = config.notice_url.as_ref()?;
    Some(
        send(
            &crate::push::outward(config.push_any_endpoint),
            address,
            TEST,
        )
        .await,
    )
}

/// What administrators are told: only that the owner is needed, once
/// something was wrong for a week.
pub(crate) async fn needs_owner(app: &App) -> pb::HostState {
    let needs = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM host_troubles
                        WHERE since <= now() - make_interval(secs => $1) AND kind <> $2)",
    )
    .bind(f64::from(WEEK_SECONDS))
    .bind(CLOCK)
    .fetch_one(&app.pool)
    .await;
    pb::HostState {
        now: crate::gateway::now_seconds(),
        needs_owner: needs.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "whether the owner is needed couldn't be read");
            false
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_thing_wrong_with_a_machine_looked_after_each_minute_has_its_words() {
        let fine = || pb::HostState {
            copy_every: 1,
            ..Default::default()
        };
        let failed = Some(pb::HostFailure::default());
        let ill = |what: &str| pb::HostState {
            ill_since: 1,
            ill: what.into(),
            ..fine()
        };
        for (state, told) in [
            (fine(), vec![]),
            (
                pb::HostState {
                    copy_failed: failed.clone(),
                    ..fine()
                },
                vec!["copy"],
            ),
            (
                pb::HostState {
                    copy_failed: failed,
                    copy_every: 0,
                    ..fine()
                },
                vec![],
            ),
            (
                pb::HostState {
                    changing_since: 1,
                    ..fine()
                },
                vec!["change"],
            ),
            (ill("database"), vec!["part"]),
            (ill("calls"), vec![]),
            (
                pb::HostState {
                    quiet_since: 1,
                    release_missing: "1.0.0".into(),
                    ..fine()
                },
                vec!["quiet", "release"],
            ),
        ] {
            assert_eq!(kinds(&state, false, &[]), told, "{state:?}");
        }
    }
}
