//! The tags devices are woken by (moose-crypto `wake`): what a device leaves,
//! who may wake by it, and whom a text wakes.
//!
//! A device leaves its tags while signed in (`SetTags`), so the server knows
//! whose they are, and not what for. Who wrote a text names the text's tags
//! (`WakeTags`), in the community without saying who they are. What may be
//! woken by what is for the tag to say, which its own device chose: one that
//! asks for less than it should only wakes itself more.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use moose_crypto::keys::PublicKey;
use moose_crypto::tokens::Class;
use moose_crypto::wake::{self, Left, Needs, Tag};
use moose_log::permissions::Permissions;
use moose_log::wait;
use moose_proto::v1::{self as pb, ErrorCode};
use sqlx::{PgConnection, PgPool};

use crate::App;
use crate::account::steps::Session;
use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};
use crate::push::{Address, Due, Kind};
use crate::sealed::{self, Tokens};

/// How long before a device's last tags end it is asked to be opened.
const REMINDED_SECONDS: u64 = 2 * 24 * 3600;
/// How long past a period its tags are still named, by clocks that are behind.
const LATE_SECONDS: u64 = 3600;

// -- The rules, over plain values --------------------------------------------

/// What `asked` adds and drops; None for what no app sends.
fn parsed(asked: &pb::SetTags, now: u64) -> Option<(Vec<Left>, BTreeSet<Tag>)> {
    if asked.before.len() != 32
        || asked.add.len() > wake::MOST_LEFT
        || asked.drop.len() > wake::MOST_LEFT
    {
        return None;
    }
    let this = wake::period(now);
    let add = asked.add.iter().map(|one| {
        let good = this.saturating_sub(1)..=this.saturating_add(2);
        good.contains(&one.period).then_some(Left {
            tag: one.tag.as_slice().try_into().ok()?,
            needs: Needs::of(one.needs)?,
            urgent: one.urgent,
            period: one.period,
        })
    });
    let drop = asked.drop.iter().map(|tag| tag.as_slice().try_into().ok());
    Some((add.collect::<Option<_>>()?, drop.collect::<Option<_>>()?))
}

/// The tags `w` names; None for what no app sends.
fn named(w: &pb::WakeTags) -> Option<(Vec<Tag>, Needs)> {
    let tags: BTreeSet<Tag> = (w.tags.iter())
        .map(|tag| tag.as_slice().try_into().ok())
        .collect::<Option<_>>()?;
    let shows = Needs::of(w.shows).filter(|shows| *shows != Needs::Nothing)?;
    let whole = (1..=wake::MOST_NAMED).contains(&w.tags.len())
        && tags.len() == w.tags.len()
        && (w.channel != 0) == (shows == Needs::Everyone);
    whole.then(|| (tags.into_iter().collect(), shows))
}

/// A tag found at the session it is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Found {
    session: i64,
    tag: Tag,
    needs: Needs,
    urgent: bool,
}

/// By which of the tags `found` each session is woken, where `shown` is what
/// was shown: once, by the one that asks for most, and where the text is of
/// something turned off there, by an urgent one alone.
fn woken(shown: Needs, found: &[Found]) -> Vec<Found> {
    let mut best: BTreeMap<i64, Option<Found>> = BTreeMap::new();
    let off: BTreeSet<i64> = (found.iter())
        .filter(|one| one.needs == Needs::Nothing)
        .map(|one| one.session)
        .collect();
    for one in found.iter().filter(|one| one.needs.met_by(shown)) {
        if off.contains(&one.session) && !kind_of(one).urgent() {
            continue;
        }
        let before = best.entry(one.session).or_default();
        let rank = |of: &Found| (of.needs, of.urgent, of.tag);
        if before.is_none_or(|before| rank(&before) < rank(one)) {
            *before = Some(*one);
        }
    }
    best.into_values().flatten().collect()
}

/// What the push for `one` says it is.
fn kind_of(one: &Found) -> Kind {
    match one.needs {
        Needs::Mention | Needs::Everyone => Kind::Mention,
        Needs::Talk => Kind::Message,
        // A thread the device follows.
        Needs::Text if one.urgent => Kind::Message,
        Needs::Text | Needs::Nothing => Kind::All,
    }
}

// -- What a device leaves ----------------------------------------------------

fn text_of(tag: &Tag) -> String {
    tag.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn texts_of<'a>(tags: impl IntoIterator<Item = &'a Tag>) -> Vec<String> {
    tags.into_iter().map(text_of).collect()
}

fn corrupt() -> ServerError {
    ServerError::Corrupt("a stored wake tag is none".into())
}

fn refused_for(wait: u64) -> Failure {
    let why = format!("Slow down. Try again {}.", wait::after(wait));
    ApiError::new(ErrorCode::RateLimited, why).into()
}

/// What `session` left.
async fn stands(conn: &mut PgConnection, session: i64) -> Result<BTreeSet<Left>, ServerError> {
    let rows: Vec<(Vec<u8>, i16, bool, i32)> = sqlx::query_as(
        "SELECT uuid_send(tag), needs, urgent, period FROM wake_tags WHERE session = $1",
    )
    .bind(session)
    .fetch_all(conn)
    .await?;
    let left = rows.into_iter().map(|(tag, needs, urgent, period)| {
        Ok(Left {
            tag: tag.try_into().map_err(|_| corrupt())?,
            needs: Needs::of(needs.into()).ok_or_else(corrupt)?,
            urgent,
            period: period.try_into().map_err(|_| corrupt())?,
        })
    });
    left.collect()
}

/// Answers `SetTags`: changes what the device of `session` left, if that is
/// what it takes it to be, and else says what it is.
pub(crate) async fn set(
    app: &App,
    session: &Session,
    asked: &pb::SetTags,
    now: u64,
) -> Result<pb::TagsSet, Failure> {
    let (add, drop) = parsed(asked, now).ok_or_else(ApiError::malformed)?;
    let device = session.device.as_bytes().as_slice();
    let rows = (add.len() + drop.len()).max(1) as f64;
    (app.push.rows)
        .take_amount(&device.to_vec(), Instant::now(), rows)
        .map_err(refused_for)?;
    let mut tx = app.pool.begin().await.map_err(ServerError::from)?;
    // Held, so that two requests of one sign-in go one after the other.
    let id: Option<i64> = sqlx::query_scalar(
        "SELECT s.id FROM account_sessions s
         JOIN home_accounts a ON a.name = s.name
         WHERE a.identity_key = $1 AND s.device_key = $2 AND s.expires_at > now()
         FOR NO KEY UPDATE OF s",
    )
    .bind(session.identity.as_bytes().as_slice())
    .bind(device)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ServerError::from)?;
    let id = id.ok_or_else(ApiError::not_permitted)?;
    let mut left = stands(&mut tx, id).await?;
    if wake::digest(&left).as_slice() != asked.before {
        let stands = left.into_iter().map(|one| pb::WakeTag {
            tag: one.tag.to_vec(),
            needs: one.needs.number().into(),
            urgent: one.urgent,
            period: one.period,
        });
        return Ok(pb::TagsSet {
            kept: false,
            stands: stands.collect(),
        });
    }
    let new: BTreeSet<Tag> = add.iter().map(|one| one.tag).collect();
    if new.len() != add.len() {
        return Err(ApiError::malformed().into());
    }
    left.retain(|one| !drop.contains(&one.tag) && !new.contains(&one.tag));
    if left.len() + add.len() > wake::MOST_LEFT {
        return Err(ApiError::malformed().into());
    }
    if !drop.is_empty() {
        sqlx::query("DELETE FROM wake_tags WHERE session = $1 AND tag = ANY($2::text[]::uuid[])")
            .bind(id)
            .bind(texts_of(&drop))
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
    }
    if !add.is_empty() {
        let number = |period: u32| i32::try_from(period).unwrap_or(i32::MAX);
        sqlx::query(
            "INSERT INTO wake_tags (tag, session, needs, urgent, period)
             SELECT t, $1, n, u, p
             FROM unnest($2::text[]::uuid[], $3::smallint[], $4::boolean[], $5::int[])
                 AS x (t, n, u, p)
             ON CONFLICT (tag, session) DO UPDATE
                 SET needs = excluded.needs, urgent = excluded.urgent, period = excluded.period",
        )
        .bind(id)
        .bind(texts_of(add.iter().map(|one| &one.tag)))
        .bind((add.iter().map(|one| one.needs.number().into())).collect::<Vec<i16>>())
        .bind(add.iter().map(|one| one.urgent).collect::<Vec<_>>())
        .bind((add.iter().map(|one| number(one.period))).collect::<Vec<_>>())
        .execute(&mut *tx)
        .await
        .map_err(ServerError::from)?;
    }
    tx.commit().await.map_err(ServerError::from)?;
    Ok(pb::TagsSet {
        kept: true,
        stands: Vec::new(),
    })
}

/// Deletes what the sign-ins of the account `name` left, of `devices` alone
/// where that says some: before they end.
pub(crate) async fn forget(
    conn: &mut PgConnection,
    name: &str,
    devices: Option<&[Vec<u8>]>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM wake_tags WHERE session IN (
             SELECT id FROM account_sessions
             WHERE name = $1 AND ($2::bytea[] IS NULL OR device_key = ANY($2)))",
    )
    .bind(name)
    .bind(devices)
    .execute(conn)
    .await?;
    Ok(())
}

/// Deletes the tags of periods that are over, and of sign-ins that ended.
pub async fn sweep(pool: &PgPool, now: u64) -> Result<(), ServerError> {
    let open = wake::period(now.saturating_sub(LATE_SECONDS));
    let over = sqlx::query("DELETE FROM wake_tags WHERE period < $1")
        .bind(i32::try_from(open).unwrap_or(i32::MAX))
        .execute(pool)
        .await?
        .rows_affected();
    sqlx::query(
        "DELETE FROM wake_tags t
         WHERE NOT EXISTS (SELECT FROM account_sessions s WHERE s.id = t.session)",
    )
    .execute(pool)
    .await?;
    // Half of all at once, every four weeks: the table is to be as quick to
    // look through on the day after.
    if over > 0 {
        sqlx::query("VACUUM wake_tags").execute(pool).await?;
    }
    Ok(())
}

// -- Waking ------------------------------------------------------------------

/// Who asks to have devices woken.
pub(crate) enum Asker<'a> {
    Signed(&'a Session),
    Sealed(&'a Tokens),
}

/// Answers `WakeTags`: who it names is woken after the answer.
pub(crate) async fn wake(
    app: &Arc<App>,
    community: &CommunityService,
    asker: Asker<'_>,
    w: &pb::WakeTags,
    now: u64,
) -> Result<(), Failure> {
    let (tags, shown) = named(w).ok_or_else(ApiError::malformed)?;
    // A conversation's devices are woken by its members, and nobody else's.
    if community.is_conversation() != (shown == Needs::Talk) {
        return Err(ApiError::malformed().into());
    }
    let mut tx = app.pool.begin().await.map_err(ServerError::from)?;
    match asker {
        Asker::Sealed(tokens) => {
            let class = match shown {
                Needs::Text => Class::WakeHere,
                Needs::Mention => Class::Mention,
                Needs::Everyone => Class::MentionAll,
                Needs::Nothing | Needs::Talk => return Err(ApiError::malformed().into()),
            };
            let payment = w.payment.as_ref();
            let paid = sealed::check(tokens, community, payment, class, w.channel, 1, now).await?;
            paid.spend(&mut tx).await?;
        }
        Asker::Signed(session) => {
            if w.payment.is_some() {
                return Err(ApiError::malformed().into());
            }
            if !may_wake(community, session, shown, w.channel, now).await {
                return Err(ApiError::not_permitted().into());
            }
            let allowance = match shown {
                Needs::Talk => crate::delivery::fair_use::by_line(Class::Wake, false),
                _ => crate::delivery::fair_use::wakes_here(community.space()),
            };
            let taken = allowance.take(&mut tx, &session.identity, 1.0).await;
            if let Err(wait) = taken.map_err(ServerError::from)? {
                return Err(refused_for(wait.0));
            }
        }
    }
    tx.commit().await.map_err(ServerError::from)?;
    let but = match asker {
        Asker::Signed(session) => Some(session.identity),
        Asker::Sealed(_) => None,
    };
    let (app, space, at) = (app.clone(), community.space(), w.at);
    tokio::spawn(async move {
        let stored = app.missed.when(at, now);
        if let Err(e) = wake_all(&app, space, &tags, shown, but.as_ref(), stored).await {
            tracing::warn!(error = %e, "finding devices to wake failed; nobody is woken for this text");
        }
    });
    Ok(())
}

/// Whether `session`'s member may wake here what asks for `shown`, as a token
/// for it would be given.
async fn may_wake(
    community: &CommunityService,
    session: &Session,
    shown: Needs,
    channel: u64,
    now: u64,
) -> bool {
    let (who, device) = (&session.identity, &session.device);
    let may = |right| async move {
        let all = community.channel_permissions(who, channel, now).await;
        all.contains(right)
    };
    community.is_member_device_of(who, device).await
        && !community.timed_out(who, now).await
        && (shown != Needs::Everyone || may(Permissions::MENTION_EVERYONE).await)
}

/// A session whose tags were found, and where its pushes go.
#[derive(sqlx::FromRow)]
struct Row {
    tag: Vec<u8>,
    needs: i16,
    urgent: bool,
    id: i64,
    session: Vec<u8>,
    name: String,
    device_key: Vec<u8>,
    identity_key: Vec<u8>,
    quiet: bool,
    endpoint: String,
    p256dh: Vec<u8>,
    auth: Vec<u8>,
}

/// The sessions that left one of `tags`, and get pushes: of `device` alone,
/// where that says one.
async fn found(
    pool: &PgPool,
    tags: &[Tag],
    device: Option<&PublicKey>,
) -> Result<(Vec<Found>, BTreeMap<i64, Row>), ServerError> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT uuid_send(t.tag) AS tag, t.needs, t.urgent, s.id, s.token_hash AS session,
             s.name, s.device_key, a.identity_key,
             coalesce(a.quiet_until > now(), false) AS quiet, p.endpoint, p.p256dh, p.auth
         FROM wake_tags t
         JOIN account_sessions s ON s.id = t.session
         JOIN home_accounts a ON a.name = s.name
         JOIN push_subscriptions p ON p.session = s.token_hash
         WHERE t.tag = ANY($1::text[]::uuid[]) AND s.expires_at > now()
           AND a.suspended_at IS NULL
           AND ($2::bytea IS NULL OR s.device_key = $2)",
    )
    .bind(texts_of(tags))
    .bind(device.map(|device| device.as_bytes().as_slice()))
    .fetch_all(pool)
    .await?;
    let found = rows.iter().map(|row| {
        Ok(Found {
            session: row.id,
            tag: row.tag.as_slice().try_into().map_err(|_| corrupt())?,
            needs: Needs::of(row.needs.into()).ok_or_else(corrupt)?,
            urgent: row.urgent,
        })
    });
    let found = found.collect::<Result<_, ServerError>>()?;
    Ok((found, rows.into_iter().map(|row| (row.id, row)).collect()))
}

/// The push that wakes the session of `row` by `one`.
fn due(row: &Row, one: &Found) -> Due {
    Due {
        account: row.name.clone(),
        session: row.session.clone(),
        to: Address {
            endpoint: row.endpoint.clone(),
            p256dh: row.p256dh.clone(),
            auth: row.auth.clone(),
        },
        kind: kind_of(one),
        tag: Some(one.tag),
    }
}

/// Whether the device of `row` is a member's in `community`: who was removed
/// is woken by nothing there, whatever it left.
async fn belongs(community: &CommunityService, row: &Row) -> Option<PublicKey> {
    let identity = PublicKey::from_bytes(&row.identity_key).ok()?;
    let device = PublicKey::from_bytes(&row.device_key).ok()?;
    let is = community.is_member_device_of(&identity, &device).await;
    is.then_some(device)
}

/// Wakes those who left one of `tags` in `space`, but for the devices of `but`
/// and those that are connected, which are if they turn out to have missed what
/// was `stored` then.
async fn wake_all(
    app: &App,
    space: u64,
    tags: &[Tag],
    shown: Needs,
    but: Option<&PublicKey>,
    stored: tokio::time::Instant,
) -> Result<(), ServerError> {
    let Some(held) = app.held(space).await else {
        return Ok(());
    };
    let (found, rows) = found(&app.pool, tags, None).await?;
    let mut all = Vec::new();
    for one in woken(shown, &found) {
        let row = &rows[&one.session];
        if but.is_some_and(|but| but.as_bytes().as_slice() == row.identity_key) {
            continue;
        }
        let Some(device) = belongs(&held, row).await else {
            continue;
        };
        if app.events.is_connected(space, &device) {
            app.missed.waits(space, &device, stored, (one.tag, shown));
        } else if !row.quiet {
            all.push(due(row, &one));
        }
    }
    app.push.go(app, all).await;
    Ok(())
}

/// Wakes `device`, which seemed connected, for what it missed in `space`, each
/// a tag and what was shown for it, having had everything until `since`: by the
/// tags it has left there now. Until when to wait, where it was woken for
/// something it has just before that.
pub(crate) async fn wake_missed(
    app: &App,
    space: u64,
    device: &PublicKey,
    missed: &[(Tag, Needs)],
    since: Instant,
) -> Option<Instant> {
    let community = app.held(space).await?;
    let tags: BTreeSet<Tag> = missed.iter().map(|(tag, _)| *tag).collect();
    let tags: Vec<Tag> = tags.into_iter().collect();
    let (found, rows) = match found(&app.pool, &tags, Some(device)).await {
        Ok(found) => found,
        Err(e) => {
            tracing::warn!(error = %e, space, "reading a device to wake late failed; no wake for it");
            return None;
        }
    };
    let shown = |one: &Found| {
        missed
            .iter()
            .any(|(t, s)| *t == one.tag && one.needs.met_by(*s))
    };
    let best = (found.iter())
        .filter(|one| shown(one))
        .max_by_key(|one| (one.needs, one.urgent))?;
    let row = &rows[&best.session];
    belongs(&community, row).await?;
    if row.quiet {
        return None;
    }
    let last = app.push.go(app, vec![due(row, best)]).await?;
    // Woken since it vanished, it was told that there is something.
    (last < since).then(|| last + crate::push::PUSH_EVERY)
}

/// Asks the devices whose last tags end soon to be opened, each once.
pub(crate) async fn remind(app: &App, now: u64) -> Result<(), ServerError> {
    let this = wake::period(now);
    if wake::begins(this.saturating_add(1)).saturating_sub(now) > REMINDED_SECONDS {
        return Ok(());
    }
    type Reminded = (String, Vec<u8>, String, Vec<u8>, Vec<u8>);
    let all: Vec<Reminded> = sqlx::query_as(
        "UPDATE push_subscriptions p SET reminded = $1
         FROM account_sessions s, home_accounts a
         WHERE s.token_hash = p.session AND a.name = s.name AND s.expires_at > now()
           AND a.suspended_at IS NULL AND NOT coalesce(a.quiet_until > now(), false)
           AND p.reminded < $1
           AND EXISTS (SELECT FROM wake_tags t WHERE t.session = s.id)
           AND NOT EXISTS (SELECT FROM wake_tags t WHERE t.session = s.id AND t.period > $1)
         RETURNING s.name, p.session, p.endpoint, p.p256dh, p.auth",
    )
    .bind(i32::try_from(this).unwrap_or(i32::MAX))
    .fetch_all(&app.pool)
    .await?;
    let all = all
        .into_iter()
        .map(|(account, session, endpoint, p256dh, auth)| Due {
            account,
            session,
            to: Address {
                endpoint,
                p256dh,
                auth,
            },
            kind: Kind::Ending,
            tag: None,
        });
    app.push.go(app, all.collect()).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(session: i64, tag: u8, needs: Needs, urgent: bool) -> Found {
        Found {
            session,
            tag: [tag; 16],
            needs,
            urgent,
        }
    }

    fn by(shown: Needs, found: &[Found]) -> Vec<(i64, u8, Kind)> {
        let all = woken(shown, found);
        all.iter()
            .map(|one| (one.session, one.tag[0], kind_of(one)))
            .collect()
    }

    #[test]
    fn small_token_wakes_not_everyone() {
        let found = [
            left(1, 1, Needs::Everyone, true),
            left(2, 1, Needs::Mention, true),
            left(3, 1, Needs::Text, false),
            left(4, 1, Needs::Talk, true),
        ];
        let sessions = |shown| by(shown, &found).iter().map(|w| w.0).collect::<Vec<_>>();
        assert_eq!(sessions(Needs::Text), [3]);
        assert_eq!(sessions(Needs::Mention), [2, 3]);
        assert_eq!(sessions(Needs::Everyone), [1, 2, 3]);
        assert_eq!(sessions(Needs::Talk), [4]);
    }

    /// One that says it needs less than it should is woken more, and nobody
    /// else is.
    #[test]
    fn a_device_that_lies_wakes_only_itself() {
        let found = [
            left(1, 1, Needs::Text, false),
            left(2, 1, Needs::Everyone, true),
        ];
        assert_eq!(by(Needs::Text, &found), [(1, 1, Kind::All)]);
    }

    #[test]
    fn a_device_is_woken_once_by_what_asks_for_most() {
        let found = [
            left(1, 1, Needs::Text, false),
            left(1, 2, Needs::Mention, true),
            left(1, 3, Needs::Text, true),
        ];
        assert_eq!(by(Needs::Mention, &found), [(1, 2, Kind::Mention)]);
        assert_eq!(by(Needs::Text, &found), [(1, 3, Kind::Message)]);
    }

    #[test]
    fn a_thread_turned_off_is_heard_of_by_mentions_alone() {
        let found = [
            left(1, 1, Needs::Text, false),
            left(1, 2, Needs::Nothing, false),
            left(1, 3, Needs::Mention, true),
            left(2, 1, Needs::Text, false),
        ];
        assert_eq!(by(Needs::Text, &found), [(2, 1, Kind::All)]);
        let mentioned = [(1, 3, Kind::Mention), (2, 1, Kind::All)];
        assert_eq!(by(Needs::Mention, &found), mentioned);
    }

    #[test]
    fn only_whole_requests_are_taken() {
        let good = pb::WakeTags {
            tags: vec![vec![1; 16], vec![2; 16]],
            at: 5,
            shows: pb::WakeNeed::Text as i32,
            ..Default::default()
        };
        assert_eq!(named(&good), Some((vec![[1; 16], [2; 16]], Needs::Text)));
        let change = |change: fn(&mut pb::WakeTags)| {
            let mut w = good.clone();
            change(&mut w);
            named(&w)
        };
        assert_eq!(change(|w| w.tags.clear()), None);
        assert_eq!(change(|w| w.tags[1] = vec![1; 16]), None);
        assert_eq!(change(|w| w.tags[1] = vec![1; 15]), None);
        assert_eq!(
            change(|w| w.tags = (0..51).map(|n| vec![n; 16]).collect()),
            None
        );
        assert_eq!(change(|w| w.shows = 0), None);
        assert_eq!(change(|w| w.shows = 9), None);
        assert_eq!(change(|w| w.channel = 4), None);
        assert_eq!(change(|w| w.shows = pb::WakeNeed::Everyone as i32), None);

        let now = 1_800_000_000;
        let one = |period| pb::SetTags {
            before: vec![0; 32],
            add: vec![pb::WakeTag {
                tag: vec![1; 16],
                needs: 0,
                urgent: false,
                period,
            }],
            drop: vec![vec![2; 16]],
        };
        let this = wake::period(now);
        assert!(parsed(&one(this), now).is_some() && parsed(&one(this + 1), now).is_some());
        assert!(parsed(&one(this + 3), now).is_none() && parsed(&one(this - 2), now).is_none());
        let short = pb::SetTags {
            before: vec![0; 31],
            ..one(this)
        };
        assert!(parsed(&short, now).is_none());
    }
}
