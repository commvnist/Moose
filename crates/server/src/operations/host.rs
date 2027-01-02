//! What the machine this server runs on notes for its owner: backups,
//! updates, its disk. The installer, or `moose-host` in its place, writes it
//! into a file (`MOOSE_HOST_STATE`) that this process may read and nothing more: `name:
//! value` lines, times in UTC. No file is no news, as with an installer
//! that writes none; a file that can't be read as one is the same, so it
//! never keeps the server from running.
//!
//! The two write different formats: 1 once a night, and 2 each minute
//! (`crates/host/src/told.rs`, with an example both are tested with).

use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

use moose_proto::v1 as pb;

use crate::App;
use crate::config::Config;

/// No file is longer, and no more of one is read.
const MAX_BYTES: u64 = 4096;
/// A machine that made no backup, or noted nothing, for this long is
/// trouble of its own: its nightly job doesn't run.
const STALE_SECONDS: u64 = 48 * 3600;
/// The same for a machine that looks after its server each minute, and tells
/// itself when a backup is late.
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
    state.goes_on_at = crate::failover::goes_on_at(app)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "which servers go on with what was taken over here couldn't be read; the owner isn't told of them now");
            Vec::new()
        });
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
    let each_minute = match value("format") {
        Some("1") => false,
        Some("2") => true,
        _ => return pb::HostState::default(),
    };
    let (written, backup) = (time("written"), time("backup"));
    let limit = if each_minute {
        QUIET_SECONDS
    } else {
        STALE_SECONDS
    };
    let old = |at: u64| at != 0 && now.saturating_sub(at) > limit;
    let fresh = written != 0 && !old(written);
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
    let (gap_from, gap_until) = match words("gap").as_deref() {
        Some([from, until]) => seconds(from).zip(seconds(until)).unwrap_or_default(),
        _ => Default::default(),
    };
    let yes = |name: &str| match value(name) {
        Some("yes") => Some(true),
        Some("no") => Some(false),
        _ => None,
    };
    let updates_at_night = value("updates") == Some("on");
    let number = |name: &str| value(name).and_then(|v| v.parse::<u32>().ok());
    // Where they are installed at night, the owner needn't do anything about
    // one until it could have been for a week.
    let newer =
        value("newer") == Some("yes") && (!updates_at_night || yes("overdue") == Some(true));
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
        stale: if each_minute {
            yes("backup-late") == Some(true)
        } else {
            old(written) || old(backup)
        },
        backup_failed: failure("backup-failed"),
        copy_failed: failure("copy-failed"),
        runs: version("runs"),
        newer: if each_minute {
            version("newer")
        } else if newer {
            version("newest")
        } else {
            String::new()
        },
        updates_at_night,
        update_failed_at,
        update_failed,
        undone: time("undone"),
        goes_on_at: Vec::new(),
        gap_from,
        gap_until,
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
        away: yes("away") == Some(true),
        nightly: if each_minute {
            value("backup-every").map(|said| said != "off")
        } else {
            yes("nightly")
        },
        // It makes no other.
        encrypted: if each_minute {
            Some(true)
        } else {
            yes("encrypted")
        },
        backup_at: value("backup-at")
            .filter(|at| is_time_of_day(at))
            .unwrap_or_default()
            .into(),
        backup_weeks: number("backup-weeks")
            .filter(|weeks| (1..=104).contains(weeks))
            .unwrap_or_default(),
        calls: String::new(),
        held: yes("held") == Some(true),
        notice: false,
        needs_owner: false,
        blind_since: time("no-look"),
        offer: version("offer"),
        offer_due: time("offer-due"),
        update_days: number("update-days").unwrap_or_default(),
        call_nights: number("call-nights").unwrap_or_default(),
        // A machine that no longer notes anything no longer looks either.
        hears: fresh && (each_minute || value("buttons") == Some("on")),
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
        quiet_since: if each_minute && old(written) {
            written
        } else {
            0
        },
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

    #[test]
    fn a_whole_file_is_told_and_nothing_beside_it() {
        let told = parse(
            "format: 1\nwritten: 2026-12-23T03:41:07Z\nruns: 0.11.0\nnewest: 0.11.1\n\
             newest-date: 2026-12-13\nnewer: yes\nasked: 2026-12-23T03:41:05Z\n\
             backup: 2026-12-23T03:40:55Z\nbackup-failed: 2026-12-23T03:40:58Z disk-full\n\
             copy-failed: 2026-12-23T03:52:44Z /home/ann@203.0.113.9\nupdates: on\n\
             update-failed: 2026-12-23T03:49:00Z 0.11.1\nupdate-stuck: 2026-12-23T03:50:00Z\n\
             undone: 2026-12-23T03:10:00Z\ngap: 2026-12-18T04:00:00Z 2026-12-23T03:00:00Z\ndisk-used-percent: 91\n\
             disk-free-mb: 1830\ncopied: 2026-12-22T04:00:00Z\naway: no\nnightly: yes\n\
             encrypted: no\nbackup-at: 02:15\nbackup-weeks: 8\nheld: yes\noverdue: yes\n\
             no-look: 2026-12-20T04:00:00Z\noffer: 0.11.2\noffer-due: 2026-12-24T04:00:00Z\nupdate-days: 3\n\
             call-nights: 2\nbuttons: on\nasked-nothing: 2026-12-22T04:00:00Z\n\
             certificate-ends: 2026-12-24T04:00:00Z\nlater: something new\n\n\n",
            NOW,
        );
        let expected = pb::HostState {
            now: NOW,
            written: NOW - 1133,
            backup: NOW - 1145,
            stale: false,
            backup_failed: Some(pb::HostFailure {
                at: NOW - 1142,
                reason: "disk-full".into(),
            }),
            copy_failed: Some(pb::HostFailure {
                at: NOW - 436,
                reason: "other".into(),
            }),
            runs: "0.11.0".into(),
            newer: "0.11.1".into(),
            updates_at_night: true,
            update_failed_at: NOW - 660,
            update_failed: "0.11.1".into(),
            undone: NOW - 3000,
            goes_on_at: Vec::new(),
            gap_from: NOW - 5 * 86_400,
            gap_until: NOW - 3600,
            disk_used_percent: 91,
            update_stuck: NOW - 600,
            copied: NOW - 86_400,
            away: false,
            nightly: Some(true),
            encrypted: Some(false),
            backup_at: "02:15".into(),
            backup_weeks: 8,
            held: true,
            blind_since: NOW - 3 * 86_400,
            offer: "0.11.2".into(),
            offer_due: NOW + 86_400,
            update_days: 3,
            call_nights: 2,
            hears: true,
            asked_nothing: NOW - 86_400,
            certificate_ends: NOW + 86_400,
            ..Default::default()
        };
        assert_eq!(told, expected);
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
            "goesOnAt": [], "gap": null, "diskUsed": told.disk_used_percent,
            "libraryUsed": told.library_used, "libraryMost": told.library_most,
            "copied": told.copied, "away": told.away, "nightly": told.nightly,
            "encrypted": told.encrypted, "backupAt": told.backup_at,
            "backupWeeks": told.backup_weeks, "calls": told.calls, "held": told.held,
            "notice": told.notice, "blindSince": told.blind_since, "offer": told.offer,
            "offerDue": told.offer_due, "updateDays": told.update_days,
            "callNights": told.call_nights, "hears": told.hears,
            "backupAsked": told.backup_asked, "updateAsked": told.update_asked,
            "askedNothing": told.asked_nothing, "certificateEnds": told.certificate_ends,
        });
        let each_minute = serde_json::json!({
            "backupEvery": told.backup_every, "backupRests": told.backup_rests,
            "copyEvery": told.copy_every, "updateAt": told.update_at, "moved": told.moved,
            "changing": null, "ill": {"since": told.ill_since, "what": told.ill},
            "quietSince": told.quiet_since, "releaseHides": told.release_hides,
            "releaseMissing": told.release_missing,
        });
        let more = each_minute.as_object().unwrap().clone();
        read.as_object_mut().unwrap().extend(more);
        assert_eq!(read, app);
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
            "release-hides: you",
        ] {
            let plain = pb::HostState {
                nightly: told(odd).nightly,
                ..told("")
            };
            assert_eq!(told(odd), plain, "{odd}");
        }
        assert_eq!(told("backup-every: off").nightly, Some(false));
        assert!(told("wanted: moved").moved);
    }

    #[test]
    fn a_machine_that_went_quiet_is_trouble_itself() {
        let stale = |written: &str, backup: &str| {
            parse(
                &format!("format: 1\nwritten: {written}\nbackup: {backup}\n"),
                NOW,
            )
            .stale
        };
        let (fresh, old) = ("2026-12-22T04:00:00Z", "2026-12-21T03:59:59Z");
        assert!(!stale(fresh, fresh));
        assert!(stale(old, old));
        // The job runs, and has made no backup.
        assert!(stale(fresh, old));
        // None was ever made: the first is yet to come.
        assert!(!stale(fresh, ""));
    }

    #[test]
    fn a_version_that_comes_at_night_is_told_only_once_it_did_not() {
        let newer = |rest: &str| {
            let text = format!("format: 1\nnewest: 0.11.1\nnewer: yes\n{rest}");
            parse(&text, NOW).newer
        };
        assert_eq!(newer("updates: on\noverdue: yes"), "0.11.1");
        // The date it came out says nothing of how long this server waited.
        for early in ["\nnewest-date: 2020-01-01", "\noverdue: soon", ""] {
            assert_eq!(newer(&format!("updates: on{early}")), "", "{early}");
        }
        assert_eq!(newer("updates: off"), "0.11.1");
    }

    #[test]
    fn a_machine_that_notes_nothing_any_more_hears_nothing() {
        let hears = |rest: &str| parse(&format!("format: 1\n{rest}"), NOW).hears;
        assert!(hears("written: 2026-12-22T04:00:00Z\nbuttons: on"));
        assert!(!hears("written: 2026-12-21T03:59:59Z\nbuttons: on"));
        assert!(!hears("buttons: on"));
        assert!(!hears("written: 2026-12-22T04:00:00Z"));
    }

    #[test]
    fn an_update_that_got_stuck_is_told_only_while_they_come_at_night() {
        let stuck =
            |rest: &str| parse(&format!("format: 1\nupdate-stuck: {rest}"), NOW).update_stuck;
        assert_eq!(stuck("2026-12-23T03:50:00Z\nupdates: on"), NOW - 600);
        assert_eq!(stuck("2026-12-23T03:50:00Z\nupdates: off"), 0);
        assert_eq!(stuck("last night\nupdates: on"), 0);
    }

    #[test]
    fn a_disk_noted_long_ago_is_not_told() {
        let disk = |written: &str| {
            let text = format!("format: 1\nwritten: {written}\ndisk-used-percent: 97");
            parse(&text, NOW).disk_used_percent
        };
        assert_eq!(disk("2026-12-22T04:00:00Z"), 97);
        assert_eq!(disk("2026-12-21T03:59:59Z"), 0);
        assert_eq!(disk("yesterday"), 0);
    }

    #[test]
    fn what_cannot_be_read_counts_as_not_there() {
        let empty = pb::HostState::default();
        for text in [
            "",
            "\0\0\0",
            "format: 3\nnewer: yes\nnewest: 9.0.0",
            "backup: x",
        ] {
            assert_eq!(parse(text, NOW), empty, "{text:?}");
        }
        let told = parse(
            "format: 1\nwritten: yesterday\nbackup-failed: disk-full\ngap: 2026-12-18T04:00:00Z\n\
             newer: yes\nnewest: <b>1</b>\nupdate-failed: 2026-12-23T03:49:00Z ../..\n\
             disk-used-percent: 900\nbackup-at: 24:00\nbackup-weeks: 0\nnightly: 1\n\
             encrypted: perhaps\noffer: ../x\noffer-due: soon\nupdate-days: -1\nbuttons: yes\ncopied: now\nno colon here\nupdates: perhaps",
            NOW,
        );
        assert_eq!(told, pb::HostState { now: NOW, ..empty });
    }
}
