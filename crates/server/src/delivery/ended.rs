//! The number that ends sending tokens. Tokens name nobody, so those of a
//! suspended account can't be told from others': every token carries this
//! number, and one with another than the newest pays for nothing. Bans, kicks
//! and lost roles are in the log and end tokens by its `rights`; this is for
//! what the log doesn't say: an account suspended or deleted here, and one of
//! very many devices removed.
//!
//! Each rise has everybody's app fetch tokens again, and one that fetches as
//! it is about to send says so by it. So apps tell their people of a server
//! that raises it more than [`HOURLY`] times an hour (moose-client,
//! outbox/ended.rs), and this one doesn't: the rise waits until it may.

use std::time::Duration;

use moose_crypto::keys::PublicKey;
use moose_proto::v1 as pb;
use sqlx::postgres::PgListener;
use sqlx::{PgConnection, PgPool};

use crate::App;
use crate::allowances::{Allowance, What};
use crate::community::CommunityService;

/// How often it rises in an hour at most.
const HOURLY: i32 = 6;
/// Of those, how often for what members do by themselves: whoever goes on
/// removing devices leaves room for a suspension.
const HOURLY_BY_MEMBERS: i32 = 3;
/// How often for one member.
const HOURLY_BY_ONE: f64 = 2.0;
/// The hour, and as much as a clock or a late answer may take from it.
const WITHIN_SECONDS: f64 = 3600.0 + 300.0;
/// Notifies every process that it rose.
const CHANNEL: &str = "moose_tokens_ended";
/// How often a rise that waits is tried.
const EVERY: Duration = Duration::from_secs(20);

/// Who has it rise.
#[derive(Debug, Clone, Copy)]
pub(crate) enum By<'a> {
    Operator,
    Member(&'a PublicKey),
}

/// The number now, and whether it is to rise and can't yet.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ended {
    pub(crate) number: u64,
    pub(crate) owed: bool,
}

/// Asked of the database each time, since a command in another process may
/// have raised it a moment ago.
pub(crate) async fn current(pool: &PgPool) -> Result<Ended, sqlx::Error> {
    let (number, owed): (i64, bool) =
        sqlx::query_as("SELECT number, owed_since IS NOT NULL FROM tokens_ended WHERE id = 1")
            .fetch_one(pool)
            .await?;
    Ok(Ended {
        number: number.unsigned_abs(),
        owed,
    })
}

/// Ends every token given out before the transaction of `tx` commits. Where
/// it rose as often as it may lately, as soon as it may again.
pub(crate) async fn raise(tx: &mut PgConnection, by: By<'_>) -> Result<(), sqlx::Error> {
    if let By::Member(member) = by {
        let theirs = Allowance::everywhere(What::TokensEnded, HOURLY_BY_ONE);
        if theirs.take(tx, member, 1.0).await?.is_err() {
            return owe(tx, true).await;
        }
    }
    let by_member = matches!(by, By::Member(_));
    if rise(tx, by_member).await? {
        Ok(())
    } else {
        owe(tx, by_member).await
    }
}

/// Owed for a suspension as well as for what members did, it is owed as for a
/// suspension.
async fn owe(tx: &mut PgConnection, by_member: bool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE tokens_ended SET owed_since = CASE
                 WHEN owed_since IS NULL OR (owed_by_members AND NOT $1) THEN now()
                 ELSE owed_since END,
             owed_by_members = $1 AND (owed_since IS NULL OR owed_by_members)
         WHERE id = 1",
    )
    .bind(by_member)
    .execute(tx)
    .await?;
    Ok(())
}

/// Raises it, if it may rise now.
async fn rise(tx: &mut PgConnection, by_member: bool) -> Result<bool, sqlx::Error> {
    let risen = sqlx::query(
        "WITH lately AS (
             SELECT ARRAY(SELECT t FROM unnest(raised_at) t
                          WHERE t > now() - make_interval(secs => $1)) AS risen,
                    ARRAY(SELECT t FROM unnest(raised_by_members_at) t
                          WHERE t > now() - make_interval(secs => $1)) AS by_members
             FROM tokens_ended WHERE id = 1 FOR UPDATE)
         UPDATE tokens_ended SET number = number + 1, owed_since = NULL,
             raised_at = lately.risen || now(),
             raised_by_members_at = CASE WHEN $3 THEN lately.by_members || now()
                                         ELSE lately.by_members END
         FROM lately
         WHERE id = 1 AND cardinality(lately.risen) < $2
           AND NOT ($3 AND cardinality(lately.by_members) >= $4)",
    )
    .bind(WITHIN_SECONDS)
    .bind(HOURLY)
    .bind(by_member)
    .bind(HOURLY_BY_MEMBERS)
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

/// Raises it where that is owed. Owed longer than tokens last, it is owed no
/// more.
pub async fn raise_owed(pool: &PgPool) -> Result<(), sqlx::Error> {
    if !current(pool).await?.owed {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    let over = sqlx::query(
        "UPDATE tokens_ended SET owed_since = NULL
         WHERE id = 1 AND owed_since < now() - make_interval(secs => $1)",
    )
    .bind(2.0 * moose_crypto::tokens::PERIOD_SECONDS as f64)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if over == 0 {
        let by_members =
            sqlx::query_scalar("SELECT owed_by_members FROM tokens_ended WHERE id = 1 FOR UPDATE")
                .fetch_one(&mut *tx)
                .await?;
        rise(&mut tx, by_members).await?;
    }
    tx.commit().await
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
    let mut told = None;
    loop {
        match listen(app, &mut told).await {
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
) -> Result<std::convert::Infallible, sqlx::Error> {
    let mut listener = PgListener::connect_with(&app.pool).await?;
    listener.listen(CHANNEL).await?;
    let mut tick = tokio::time::interval(EVERY);
    loop {
        let number = current(&app.pool).await?.number;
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
