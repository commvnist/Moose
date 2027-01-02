//! The numbers that end tokens. Tokens name nobody, so those of a
//! suspended account can't be told from others': every token carries this
//! number, and one with another than the newest pays for nothing. Bans, kicks
//! and lost roles are in the log and end tokens by its `rights`; this is for
//! what the log doesn't say: an account suspended or deleted here, and one of
//! very many devices removed.
//!
//! There are two ([`Of`]): one in the tokens of the community, beside its
//! `rights`, and one in those that are an account's and no space's, with the
//! passes that lines are opened with. What the log says ends nothing of the
//! second kind, so an account that is suspended, banned or deleted raises it,
//! and so does a device taken off.
//!
//! Each rise has everybody's app fetch tokens again, and one that fetches as
//! it is about to send says so by it. So apps tell their people of a server
//! that raises one more often than [`Of::most`] says (moose-client,
//! outbox/ended.rs), and this one doesn't: the rise waits until it may.

use std::time::Duration;

use moose_crypto::keys::PublicKey;
use moose_proto::v1 as pb;
use sqlx::postgres::PgListener;
use sqlx::{PgConnection, PgPool};

use crate::App;
use crate::allowances::{Allowance, What};
use crate::community::CommunityService;

/// Of what tokens a number is. The ids are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Of {
    /// Of the tokens given out for the community.
    Community = 1,
    /// Of those of an account ([`moose_crypto::tokens::Class::by_line`]).
    Lines = 2,
}

impl Of {
    const ALL: [Of; 2] = [Of::Community, Of::Lines];

    fn id(self) -> i16 {
        self as i16
    }

    /// How often it rises at most in [`Of::within`], and how often of those
    /// for what members do by themselves: whoever goes on removing devices
    /// leaves room for a suspension.
    fn most(self) -> (i32, i32) {
        match self {
            Of::Community => (6, 3),
            Of::Lines => (24, 12),
        }
    }

    /// Seconds: an hour or a day, and as much as a clock or a late answer may
    /// take from it.
    fn within(self) -> f64 {
        let over = match self {
            Of::Community => 3600.0,
            Of::Lines => 86_400.0,
        };
        over + 300.0
    }
}

/// How often the community's tokens end for one member in an hour.
const HOURLY_BY_ONE: f64 = 2.0;
/// How often lines end for one account in a day, and as often again where its
/// secrets were renewed: a device somebody else has can take others off, and
/// is to leave its owner room to take it off.
const DAILY_BY_ONE: f64 = 5.0;
/// Notifies every process that one rose.
const CHANNEL: &str = "moose_tokens_ended";
/// How often a rise that waits is tried.
const EVERY: Duration = Duration::from_secs(20);

/// Who has it rise.
#[derive(Debug, Clone, Copy)]
pub(crate) enum By<'a> {
    Operator,
    Member(&'a PublicKey),
    /// A member who renewed their secrets, which takes their password or
    /// recovery key.
    Renewed(&'a PublicKey),
}

impl By<'_> {
    /// Whose allowance a rise of `of` takes from.
    fn allowance(&self, of: Of) -> Option<(Allowance, &PublicKey)> {
        let (what, most, who) = match (self, of) {
            (By::Operator, _) => return None,
            (By::Member(who) | By::Renewed(who), Of::Community) => {
                (What::TokensEnded, HOURLY_BY_ONE, who)
            }
            (By::Member(who), Of::Lines) => (What::LinesEnded, DAILY_BY_ONE, who),
            (By::Renewed(who), Of::Lines) => (What::LinesEndedByRenewal, DAILY_BY_ONE, who),
        };
        Some((Allowance::everywhere(what, most), *who))
    }
}

/// The number now, and whether it is to rise and can't yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ended {
    pub(crate) number: u64,
    pub(crate) owed: bool,
}

/// Asked of the database each time, since a command in another process may
/// have raised it a moment ago.
pub(crate) async fn current(pool: &PgPool, of: Of) -> Result<Ended, sqlx::Error> {
    let (number, owed): (i64, bool) =
        sqlx::query_as("SELECT number, owed_since IS NOT NULL FROM tokens_ended WHERE id = $1")
            .bind(of.id())
            .fetch_one(pool)
            .await?;
    Ok(Ended {
        number: number.unsigned_abs(),
        owed,
    })
}

/// Ends every token of `of` given out before the transaction of `tx` commits.
/// Where it rose as often as it may lately, as soon as it may again. Whoever
/// has both rise does [`Of::Lines`] first, as everywhere.
///
/// Lines end no more for an account that had them end as often as one may: the
/// pass of the device it took off is good to the end of its hour, and it gets
/// no other. Otherwise one account could have everybody's fetched all day.
pub(crate) async fn raise(tx: &mut PgConnection, of: Of, by: By<'_>) -> Result<(), sqlx::Error> {
    if let Some((theirs, who)) = by.allowance(of)
        && theirs.take(tx, who, 1.0).await?.is_err()
    {
        return match of {
            Of::Community => owe(tx, of, true).await,
            Of::Lines => Ok(()),
        };
    }
    let by_member = !matches!(by, By::Operator);
    if rise(tx, of, by_member).await? {
        Ok(())
    } else {
        owe(tx, of, by_member).await
    }
}

/// Owed for a suspension as well as for what members did, it is owed as for a
/// suspension.
async fn owe(tx: &mut PgConnection, of: Of, by_member: bool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE tokens_ended SET owed_since = CASE
                 WHEN owed_since IS NULL OR (owed_by_members AND NOT $1) THEN now()
                 ELSE owed_since END,
             owed_by_members = $1 AND (owed_since IS NULL OR owed_by_members)
         WHERE id = $2",
    )
    .bind(by_member)
    .bind(of.id())
    .execute(tx)
    .await?;
    Ok(())
}

/// Raises it, if it may rise now.
async fn rise(tx: &mut PgConnection, of: Of, by_member: bool) -> Result<bool, sqlx::Error> {
    let (most, by_members) = of.most();
    let risen = sqlx::query(
        "WITH lately AS (
             SELECT ARRAY(SELECT t FROM unnest(raised_at) t
                          WHERE t > now() - make_interval(secs => $1)) AS risen,
                    ARRAY(SELECT t FROM unnest(raised_by_members_at) t
                          WHERE t > now() - make_interval(secs => $1)) AS by_members
             FROM tokens_ended WHERE id = $5 FOR UPDATE)
         UPDATE tokens_ended SET number = number + 1, owed_since = NULL,
             raised_at = lately.risen || now(),
             raised_by_members_at = CASE WHEN $3 THEN lately.by_members || now()
                                         ELSE lately.by_members END
         FROM lately
         WHERE id = $5 AND cardinality(lately.risen) < $2
           AND NOT ($3 AND cardinality(lately.by_members) >= $4)",
    )
    .bind(of.within())
    .bind(most)
    .bind(by_member)
    .bind(by_members)
    .bind(of.id())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if risen == 1 {
        sqlx::query("SELECT pg_notify($1, '')")
            .bind(CHANNEL)
            .execute(tx)
            .await?;
    }
    Ok(risen == 1)
}

/// Raises what is owed. Owed longer than tokens last, it is owed no more.
pub async fn raise_owed(pool: &PgPool) -> Result<(), sqlx::Error> {
    for of in Of::ALL {
        raise_one_owed(pool, of).await?;
    }
    Ok(())
}

async fn raise_one_owed(pool: &PgPool, of: Of) -> Result<(), sqlx::Error> {
    if !current(pool, of).await?.owed {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    let over = sqlx::query(
        "UPDATE tokens_ended SET owed_since = NULL
         WHERE id = $2 AND owed_since < now() - make_interval(secs => $1)",
    )
    .bind(2.0 * moose_crypto::tokens::PERIOD_SECONDS as f64)
    .bind(of.id())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if over == 0 {
        let by_members =
            sqlx::query_scalar("SELECT owed_by_members FROM tokens_ended WHERE id = $1 FOR UPDATE")
                .bind(of.id())
                .fetch_one(&mut *tx)
                .await?;
        rise(&mut tx, of, by_members).await?;
    }
    tx.commit().await
}

/// Tells everybody connected here that lines opened before are to show a new
/// pass. The lines themselves hear it from [`App::line`].
fn tell_of_lines(app: &App, number: u64) {
    let connected = app.presence.lock().expect("presence lock");
    let all = connected.keys().copied().collect();
    drop(connected);
    let event = pb::event::Event::LinesEnded(pb::LinesEnded { number });
    app.events.send(crate::Outgoing::to_these(0, all, event));
}

/// Tells the members connected here, of the community and of each conversation
/// that somebody has open.
async fn tell(app: &App, number: u64) {
    tell_in(app, &app.community, number).await;
    for space in app.spaces.all().await {
        if app.events.is_open(space.space()) {
            app.events.room().await;
            tell_in(app, &space, number).await;
        }
    }
}

async fn tell_in(app: &App, space: &CommunityService, number: u64) {
    let members = space.inspect(|c| c.members.keys().copied().collect());
    let members = members.await.unwrap_or_default();
    let event = pb::event::Event::TokensEnded(pb::TokensEnded { number });
    app.events
        .send(crate::Outgoing::to_these(space.space(), members, event));
}

/// Tells apps of each rise, and makes those that waited, for as long as the
/// server runs.
pub(crate) async fn watch(app: &App) {
    let (mut told, mut lines) = (None, None);
    loop {
        match listen(app, &mut told, &mut lines).await {
            Ok(never) => match never {},
            Err(e) => {
                tracing::warn!(error = %e, "listening for ended tokens failed; trying again in 5 s");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

async fn listen(
    app: &App,
    told: &mut Option<u64>,
    lines: &mut Option<u64>,
) -> Result<std::convert::Infallible, sqlx::Error> {
    let mut listener = PgListener::connect_with(&app.pool).await?;
    listener.listen(CHANNEL).await?;
    let mut tick = tokio::time::interval(EVERY);
    loop {
        let of_lines = current(&app.pool, Of::Lines).await?;
        app.line.ended(of_lines);
        let number = of_lines.number;
        if lines.replace(number).is_some_and(|before| before != number) {
            tell_of_lines(app, number);
        }
        let number = current(&app.pool, Of::Community).await?.number;
        // Who connects is told the number then.
        if told.replace(number).is_some_and(|before| before != number) {
            tell(app, number).await;
        }
        tokio::select! {
            heard = listener.try_recv() => { heard?; }
            _ = tick.tick() => raise_owed(&app.pool).await?,
        }
    }
}
