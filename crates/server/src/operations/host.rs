//! What the machine this server runs on notes for its owner: backups,
//! updates, its disk. `moose-host` writes it each minute into a file
//! (`MOOSE_HOST_STATE`) that this process may read and nothing more: `name:
//! value` lines, times in UTC (`crates/host/src/told.rs`, with an example both
//! are tested with). No file is no news; a file that can't be read as one is the
//! same, so it never keeps the server from running.

use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

use moose_proto::v1 as pb;

use crate::App;
use crate::config::Config;

/// No file is longer, and no more of one is read.
const MAX_BYTES: u64 = 4096;
/// A machine that noted nothing for this long is trouble of its own: nothing
/// looks after it.
const QUIET_SECONDS: u64 = 3600;
/// What lasts no longer than this is no news: a change may be at work, or a part
/// of the server starting.
const SOON_OVER: u64 = 600;
/// What a change can be, and what can be ill. Any other word counts as not there.
const CHANGES: [&str; 5] = ["install", "update", "rollback", "settings", "restore"];
const PARTS: [&str; 5] = ["database", "calls", "server", "https", "docker"];
/// Why a backup or its copy failed. Any other word is told as `other`, so
/// nothing the file might hold beside them reaches an app.
const REASONS: [&str; 8] = [
    "disk-full",
    "key-damaged",
    "database",
    "files",
    "docker",
    "busy",
    "unreachable",
    "refused",
];

/// What the owner is told now.
pub async fn state(app: &App) -> pb::HostState {
    let mut state = machine(app).await;
    match crate::media::library::usage(app).await {
        Ok((used, most)) => (state.library_used, state.library_most) = (used, most),
        Err(e) => {
            tracing::warn!(error = %e, "what libraries hold couldn't be read; the owner isn't told of it now")
        }
    }
    state
}

/// The same without what the database knows.
pub(crate) async fn machine(app: &App) -> pb::HostState {
    let now = crate::gateway::now_seconds();
    let mut state = match noted(&app.config).await {
        Some(noted) => parse(&noted, now),
        None => pb::HostState::default(),
    };
    state.now = now;
    // After a start of the machine its first look is still to come.
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    if BEGAN.get_or_init(Instant::now).elapsed().as_secs() < SOON_OVER {
        state.quiet_since = 0;
    }
    state.calls = match (app.calls.available(), app.calls.outage.is_on()) {
        (false, _) => "off",
        (true, true) => "down",
        (true, false) => "ok",
    }
    .into();
    state.notice = app.config.notice_url.is_some();
    state.backup_asked = crate::asks::is_open(&app.config, pb::HostWish::Backup);
    state.update_asked = crate::asks::is_open(&app.config, pb::HostWish::Update);
    if let Some(disk) = crate::health::disk_of(&app.config).await {
        // The backups' disk may be another, and only the machine sees that.
        state.disk_used_percent = state.disk_used_percent.max(disk.used_percent.into());
    }
    state
}

/// The file's text, opened anew each time, since the machine puts another
/// in its place.
async fn noted(config: &Config) -> Option<String> {
    let path = config.host_state.clone()?;
    tokio::task::spawn_blocking(move || read(&path))
        .await
        .ok()?
}

fn read(path: &Path) -> Option<String> {
    // Opening anything else, a pipe say, could wait for ever.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(MAX_BYTES).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Reads `text` as noted by `now`. A line or value that isn't as it should
/// be counts as not there, and a file of another format as empty.
fn parse(text: &str, now: u64) -> pb::HostState {
    let value = |name: &str| {
        text.lines()
            .filter_map(|line| line.split_once(": "))
            .find(|(n, _)| *n == name)
            .map(|(_, value)| value.trim_end())
    };
    let words = |name: &str| value(name).map(|v| v.split(' ').collect::<Vec<_>>());
    let time = |name: &str| value(name).and_then(seconds).unwrap_or_default();
    let failure = |name: &str| match words(name)?[..] {
        [at, why] => Some(pb::HostFailure {
            at: seconds(at)?,
            reason: REASONS
                .into_iter()
                .find(|r| *r == why)
                .unwrap_or("other")
                .into(),
        }),
        _ => None,
    };
    let version = |name: &str| value(name).and_then(version).unwrap_or_default();
    if value("format") != Some("2") {
        return pb::HostState::default();
    }
    let (written, backup) = (time("written"), time("backup"));
    let old = written != 0 && now.saturating_sub(written) > QUIET_SECONDS;
    let fresh = written != 0 && !old;
    // What has been so for a while: when it began, and a word of `known`.
    let lasts = |name: &str, known: &[&'static str]| {
        let words = words(name).filter(|_| fresh)?;
        let [at, said] = words[..] else { return None };
        let since = seconds(at).filter(|at| now.saturating_sub(*at) >= SOON_OVER)?;
        let word = known.iter().find(|word| **word == said)?;
        Some((since, (*word).to_owned()))
    };
    let (changing_since, changing) = lasts("change", &CHANGES).unwrap_or_default();
    let no_https = time("no-https");
    let (ill_since, ill) = lasts("ill", &PARTS)
        .or_else(|| {
            let lasts = fresh && no_https != 0 && now.saturating_sub(no_https) >= SOON_OVER;
            lasts.then(|| (no_https, "https".to_owned()))
        })
        .unwrap_or_default();
    let (update_failed_at, update_failed) = match words("update-failed").as_deref() {
        Some([at, v]) => seconds(at).zip(self::version(v)).unwrap_or_default(),
        _ => Default::default(),
    };
    let yes = |name: &str| value(name) == Some("yes");
    let updates_at_night = value("updates") == Some("on");
    let number = |name: &str| value(name).and_then(|v| v.parse::<u32>().ok());
    let hours = |name: &str, most: u32| {
        number(name)
            .filter(|hours| (1..=most).contains(hours))
            .unwrap_or_default()
    };
    let backup_every = hours("backup-every", 24);
    pb::HostState {
        now,
        written,
        backup,
        stale: yes("backup-late"),
        backup_failed: failure("backup-failed"),
        copy_failed: failure("copy-failed"),
        runs: version("runs"),
        newer: version("newer"),
        updates_at_night,
        update_failed_at,
        update_failed,
        undone: time("undone"),
        disk_used_percent: value("disk-used-percent")
            .and_then(|v| v.parse().ok())
            .filter(|percent| *percent <= 100 && fresh)
            .unwrap_or_default(),
        // Turned off since, there is no next night to mend it.
        update_stuck: if updates_at_night {
            time("update-stuck")
        } else {
            0
        },
        copied: time("copied"),
        backup_weeks: number("backup-weeks")
            .filter(|weeks| (1..=104).contains(weeks))
            .unwrap_or_default(),
        calls: String::new(),
        held: yes("held"),
        notice: false,
        needs_owner: false,
        blind_since: time("no-look"),
        offer: version("offer"),
        offer_due: time("offer-due"),
        update_days: number("update-days").unwrap_or_default(),
        call_nights: number("call-nights").unwrap_or_default(),
        // A machine that no longer notes anything no longer looks either.
        hears: fresh,
        backup_asked: false,
        update_asked: false,
        asked_nothing: time("asked-nothing"),
        certificate_ends: time("certificate-ends"),
        library_used: 0,
        library_most: 0,
        backup_every,
        backup_rests: number("backup-rests").unwrap_or_default(),
        copy_every: hours("copy-every", 168),
        update_at: value("update-at")
            .filter(|at| is_time_of_day(at))
            .unwrap_or_default()
            .into(),
        moved: value("wanted") == Some("moved"),
        changing_since,
        changing,
        ill_since,
        ill,
        quiet_since: if old { written } else { 0 },
        release_hides: version("release-hides"),
        release_missing: version("release-missing"),
    }
}

/// `03:30`, say.
fn is_time_of_day(said: &str) -> bool {
    let number = |s: &str| (s.len() == 2 && all_digits(s)).then(|| s.parse::<u8>().ok())?;
    said.split_once(':').is_some_and(|(hour, minute)| {
        number(hour).is_some_and(|h| h < 24) && number(minute).is_some_and(|m| m < 60)
    })
}

/// A version, digits and dots.
fn version(said: &str) -> Option<String> {
    let digits = |part: &str| (1..=5).contains(&part.len()) && all_digits(part);
    (said.split('.').count() <= 4 && said.split('.').all(digits)).then(|| said.to_owned())
}

fn all_digits(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit())
}

/// Unix seconds of a time written `2026-12-23T03:41:07Z`.
fn seconds(said: &str) -> Option<u64> {
    let shape = said.len() == 20
        && said.bytes().zip(*b"0000-00-00T00:00:00Z").all(|(b, like)| {
            if like == b'0' {
                b.is_ascii_digit()
            } else {
                b == like
            }
        });
    if !shape {
        return None;
    }
    let number = |from: usize, to: usize| said[from..to].parse::<u64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    let real = (1970..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60
        && second < 61;
    if !real {
        return None;
    }
    // Years counted from March, so the leap day is a year's last.
    let (y, m) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + day - 1 - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-23T04:00:00Z.
    const NOW: u64 = 1_797_998_400;

    #[test]
    fn times_are_read_as_utc() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2000-02-29T12:00:00Z"), Some(951_825_600));
        assert_eq!(seconds("2026-12-23T04:00:00Z"), Some(NOW));
        for wrong in [
            "",
            "2026-12-23",
            "2026-12-23T04:00:00+01",
            "2026-13-23T04:00:00Z",
            "+026-12-23T04:00:00Z",
            "1969-12-31T23:59:59Z",
            "2026-12-23T04:00:0éZ",
        ] {
            assert_eq!(seconds(wrong), None, "{wrong}");
        }
    }

    /// What `moose-host` writes, and what the owner's app makes of it: both
    /// have the same two files in their tests.
    #[test]
    fn what_moose_host_writes_is_read_as_it_is_meant() {
        // 2027-01-02T12:00:30Z.
        let now = 1_798_891_230;
        let told = parse(include_str!("../../../host/src/told_example.txt"), now);
        let app: serde_json::Value =
            serde_json::from_str(include_str!("../../../../web/tests/data/host-told.json"))
                .unwrap();
        let failure = |f: Option<pb::HostFailure>| {
            f.map(|f| serde_json::json!({"at": f.at, "reason": f.reason}))
        };
        let mut read = serde_json::json!({
            "now": told.now, "written": told.written, "backup": told.backup,
            "stale": told.stale, "backupFailed": failure(told.backup_failed),
            "copyFailed": failure(told.copy_failed), "runs": told.runs,
            "newer": told.newer, "updatesAtNight": told.updates_at_night,
            "updateFailed": {"at": told.update_failed_at, "version": told.update_failed},
            "updateStuck": told.update_stuck, "undone": told.undone,
            "diskUsed": told.disk_used_percent,
            "libraryUsed": told.library_used, "libraryMost": told.library_most,
            "copied": told.copied,
            "backupWeeks": told.backup_weeks, "calls": told.calls, "held": told.held,
            "notice": told.notice, "blindSince": told.blind_since, "offer": told.offer,
            "offerDue": told.offer_due, "updateDays": told.update_days,
            "callNights": told.call_nights, "hears": told.hears,
            "backupAsked": told.backup_asked, "updateAsked": told.update_asked,
            "askedNothing": told.asked_nothing, "certificateEnds": told.certificate_ends,
        });
        let rest = serde_json::json!({
            "backupEvery": told.backup_every, "backupRests": told.backup_rests,
            "copyEvery": told.copy_every, "updateAt": told.update_at, "moved": told.moved,
            "changing": null, "ill": {"since": told.ill_since, "what": told.ill},
            "quietSince": told.quiet_since, "releaseHides": told.release_hides,
            "releaseMissing": told.release_missing,
        });
        let more = rest.as_object().unwrap().clone();
        read.as_object_mut().unwrap().extend(more);
        assert_eq!(read, app);
    }

    #[test]
    fn a_reason_that_is_not_known_is_told_as_other() {
        let failed = "format: 2\ncopy-failed: 2026-12-23T03:52:44Z /home/ann@203.0.113.9";
        let told = parse(failed, NOW).copy_failed.unwrap();
        assert_eq!((told.at, told.reason.as_str()), (NOW - 436, "other"));
    }

    #[test]
    fn what_was_noted_each_minute_is_old_after_an_hour_and_news_after_minutes() {
        let at = |rest: &str| parse(&format!("format: 2\n{rest}"), NOW);
        let (fresh, old) = ("2026-12-23T03:59:00Z", "2026-12-23T02:59:59Z");
        let quiet = at(&format!(
            "written: {old}\nill: {old} https\ndisk-used-percent: 99"
        ));
        assert_eq!(quiet.quiet_since, NOW - 3601);
        assert!(!quiet.hears && !quiet.stale && quiet.ill.is_empty());
        assert_eq!(quiet.disk_used_percent, 0);

        let told = |rest: &str| at(&format!("written: {fresh}\n{rest}"));
        assert!(told("").hears && told("").quiet_since == 0);
        let change = |since: &str| told(&format!("change: {since} restore")).changing;
        assert_eq!(change("2026-12-23T03:50:00Z"), "restore");
        assert_eq!(change("2026-12-23T03:50:01Z"), "", "it may be at work");
        assert_eq!(told("no-https: 2026-12-23T03:00:00Z").ill, "https");
        for odd in [
            "ill: 2026-12-23T03:00:00Z <b>",
            "change: 2026-12-23T03:00:00Z rm",
            "ill: https",
            "backup-every: 25",
            "copy-every: 0",
            "update-at: 24:00",
            "newer: yes",
            "backup-late: perhaps",
            "backup-failed: disk-full",
            "update-failed: 2026-12-23T03:49:00Z ../..",
            "disk-used-percent: 900",
            "backup-weeks: 0",
            "offer: ../x",
            "offer-due: soon",
            "update-days: -1",
            "copied: now",
            "no colon here",
            "updates: perhaps",
            "release-hides: you",
        ] {
            assert_eq!(told(odd), told(""), "{odd}");
        }
        assert_eq!(told("backup-every: off").backup_every, 0);
        assert!(told("backup-late: yes").stale && !told("backup: 2020-01-01T00:00:00Z").stale);
        assert!(told("wanted: moved").moved);
    }

    #[test]
    fn an_update_that_got_stuck_is_told_only_while_they_come_at_night() {
        let stuck =
            |rest: &str| parse(&format!("format: 2\nupdate-stuck: {rest}"), NOW).update_stuck;
        assert_eq!(stuck("2026-12-23T03:50:00Z\nupdates: on"), NOW - 600);
        assert_eq!(stuck("2026-12-23T03:50:00Z\nupdates: off"), 0);
        assert_eq!(stuck("last night\nupdates: on"), 0);
    }

    #[test]
    fn what_cannot_be_read_counts_as_not_there() {
        let empty = pb::HostState::default();
        for text in [
            "",
            "\0\0\0",
            "format: 1\nnewer: 9.0.0",
            "format: 3\nnewer: 9.0.0",
            "backup: x",
        ] {
            assert_eq!(parse(text, NOW), empty, "{text:?}");
        }
    }
}
