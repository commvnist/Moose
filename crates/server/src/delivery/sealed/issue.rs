//! Giving out tokens: what a member is entitled to, how many a person gets in an
//! hour, whichever device asks, which of them are free and what the rest is
//! charged to; and places, of which each has three a week.

use moose_crypto::keys::PublicKey;
use moose_crypto::tokens::{self as token, Class};
use moose_log::permissions::Permissions;
use moose_proto::v1::{self as pb, ErrorCode};

use sha2::{Digest, Sha256};

use crate::App;
use crate::account::steps::Session;
use crate::allowances::{Allowance, Wait, What};
use crate::community::{CommunityService, Failure};
use crate::delivery::ended::{self, Of};
use crate::delivery::fair_use::{self, Texts};
use crate::error::{ApiError, ServerError};

/// Batches one `GetSendTokens` may ask for.
pub const MAX_BATCHES: usize = 256;
/// Tokens it may ask for in all of them.
pub const MAX_TOKENS: usize = 2048;
/// How often in an hour a person's devices may fetch the amounts that every app
/// fetches by itself before more is charged: two devices, at the hour or as
/// they sign in, and anew after an entry that ends everybody's tokens, with as
/// much again to spare.
pub const FREE_FETCHES: u32 = 8;
/// UPLOAD tokens of such a fetch. Only those of two are free: what is charged
/// for the rest rises as the disk fills.
const UPLOADS_FETCHED: u32 = 8;
/// Passes a member gets free for each channel and class in a period: each entry
/// that narrows what somebody may do ends everybody's, and every app asks for
/// all of its groups' anew.
pub const FREE_PASSES_PER_PERIOD: u32 = 24;
/// Release sets a member may open in an hour, beyond the free ones.
const PUBLICATIONS_PER_HOUR: f64 = 20.0;
/// Ways to ask for the places of one week: by the newest account secrets.
const MAX_PLACE_ASKS: usize = 4;

/// The passes for lines an account gets in a period, for each number that ends
/// them ([`Of::Lines`]): as many as it may have connections, and for the same
/// reason. An app keeps none over a reload.
pub const LINES_PER_PERIOD: u32 = 32;
/// REPORT tokens a member gets in a period, and no more: what bounds the
/// reports they file, as nobody can say afterwards whose one was.
pub const REPORTS_PER_PERIOD: u32 = 10;
/// The same of a period in which tokens ended: those of before are good for
/// nothing, so as many are given anew, up to this.
pub const REPORTS_PER_PERIOD_AT_MOST: u32 = 30;
/// What somebody was given in one period, held until the transaction ends: three
/// numbers for each channel and class, which are those two and how many of
/// them were free; for SEND how many units of text there were in the channel,
/// files and texts sent signed in among them.
struct Given(Vec<i64>);

impl Given {
    /// What `member` was given in `space` and `period`, or nothing yet.
    async fn of(
        tx: &mut sqlx::PgConnection,
        member: &PublicKey,
        space: u64,
        period: u64,
    ) -> Result<Self, sqlx::Error> {
        // A later period's row, which a clock set back leaves, starts anew too.
        sqlx::query_scalar(
            "INSERT INTO free_tokens AS f (member, space, period, given) VALUES ($1, $2, $3, '{}')
             ON CONFLICT (member, space) DO UPDATE SET period = EXCLUDED.period,
                 given = CASE WHEN f.period = EXCLUDED.period THEN f.given ELSE '{}' END
             RETURNING given",
        )
        .bind(crate::allowances::mark(member.as_bytes()))
        .bind(space as i64)
        .bind(period as i64)
        .fetch_one(tx)
        .await
        .map(Self)
    }

    /// How many of `class` for `channel` there were.
    fn count(&mut self, class: Class, channel: u64) -> &mut i64 {
        let of = [channel as i64, i64::from(class.to_u32())];
        let at = match self.0.chunks_exact(3).position(|g| g[..2] == of) {
            Some(at) => at * 3 + 2,
            None => {
                self.0.extend([of[0], of[1], 0]);
                self.0.len() - 1
            }
        };
        &mut self.0[at]
    }

    /// How many of `count` tokens of `class` for `channel` are free; counts
    /// them as given.
    fn free(&mut self, class: Class, channel: u64, count: u32) -> u32 {
        let free = match class {
            // Each is for as much as a library's files take in minutes. Which
            // library they are for is noted nowhere.
            Class::UploadLarge => return 0,
            // Limited by number, all of them.
            Class::Send | Class::SendFiles | Class::Mention => return 0,
            Class::Line => LINES_PER_PERIOD,
            Class::Upload => 2 * UPLOADS_FETCHED,
            // Every app fetches two at a time.
            Class::Pin => 2 * FREE_FETCHES,
            _ if class.is_pass() => FREE_PASSES_PER_PERIOD,
            _ => FREE_FETCHES,
        };
        let given = self.count(class, channel);
        let take = count.min(free.saturating_sub(*given as u32));
        *given += i64::from(take);
        take
    }

    /// Counts `units` of text in `channel`, where `most` has room for them all.
    fn texts(&mut self, channel: u64, units: u32, most: Texts) -> bool {
        let texts = i64::from(Class::Send.to_u32());
        let all: i64 = (self.0.chunks_exact(3))
            .filter(|g| g[1] == texts)
            .map(|g| g[2])
            .sum();
        let units = i64::from(units);
        if all + units > most.in_all.into() {
            return false;
        }
        let here = self.count(Class::Send, channel);
        let fits = *here + units <= most.in_channel.into();
        if fits {
            *here += units;
        }
        fits
    }

    /// Whether `count` REPORT tokens may be given still; counts them as given.
    /// `after` rises each time tokens end.
    fn reports(&mut self, after: u64, count: u32) -> bool {
        let class = i64::from(Class::Report.to_u32());
        let after = i64::try_from(after).unwrap_or(i64::MAX);
        let given = |of: Option<i64>| -> i64 {
            let rows = self.0.chunks_exact(3);
            let rows = rows.filter(|g| g[1] == class && of.is_none_or(|of| g[0] == of));
            rows.map(|g| g[2]).sum()
        };
        let count = i64::from(count);
        if given(Some(after)) + count > i64::from(REPORTS_PER_PERIOD)
            || given(None) + count > i64::from(REPORTS_PER_PERIOD_AT_MOST)
        {
            return false;
        }
        self.0.extend([after, class, count]);
        true
    }

    async fn keep(
        self,
        tx: &mut sqlx::PgConnection,
        member: &PublicKey,
        space: u64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE free_tokens SET given = $3 WHERE member = $1 AND space = $2")
            .bind(crate::allowances::mark(member.as_bytes()))
            .bind(space as i64)
            .bind(self.0)
            .execute(tx)
            .await?;
        Ok(())
    }
}

/// The order in which batches are charged. A text sent signed in takes from
/// the allowance of texts and then from that of bytes, and so does this, or
/// the two could wait for each other.
fn charged_in(class: Class) -> u8 {
    match class {
        Class::Upload => 0,
        Class::Mention | Class::MentionAll => 1,
        Class::Send | Class::SendFiles => 2,
        Class::Control => 3,
        Class::Read | Class::ReadOlder => 4,
        Class::Publish => 5,
        Class::UploadLarge => 6,
        // All in the same order, whatever was asked first.
        Class::Line => 7,
        Class::Talk => 8,
        Class::Begin => 9,
        Class::Inbox => 10,
        Class::Wake => 11,
        Class::ReadTalk => 12,
        Class::Pin => 13,
        Class::Report => 14,
        Class::WakeHere => 15,
    }
}

/// Seconds until the period after the one of `now`, when texts are counted anew.
fn next_period(now: u64) -> Wait {
    Wait(token::PERIOD_SECONDS - now % token::PERIOD_SECONDS)
}

/// Counts `units` of a text that `member`, `new` or not, sends signed in, with
/// those they got tokens for: whether there is room for it, or when.
pub(crate) async fn count_text(
    tx: &mut sqlx::PgConnection,
    member: &PublicKey,
    (space, channel, new): (u64, u64, bool),
    units: u32,
    now: u64,
) -> Result<Result<(), Wait>, sqlx::Error> {
    let mut given = Given::of(tx, member, space, token::period(now)).await?;
    if !given.texts(channel, units, fair_use::texts(new)) {
        return Ok(Err(next_period(now)));
    }
    given.keep(tx, member, space).await?;
    Ok(Ok(()))
}

/// Counts and charges what `member` is given for the batches asked of each
/// `(class, channel, count)`, and says which they get, or how long they wait.
/// `after` rises each time tokens end.
async fn pay(
    app: &App,
    member: &PublicKey,
    (space, now, new): (u64, u64, bool),
    after: u64,
    batches: &[Option<(Class, u64, u32)>],
) -> Result<Vec<Result<(), Wait>>, ServerError> {
    let mut paid = vec![Err(Wait(0)); batches.len()];
    let mut asked: Vec<_> = batches
        .iter()
        .enumerate()
        .filter_map(|(at, b)| b.map(|b| (at, b)))
        .collect();
    if asked.is_empty() {
        return Ok(paid);
    }
    asked.sort_by_key(|(_, (class, ..))| charged_in(*class));
    let mut tx = app.pool.begin().await?;
    let mut given = Given::of(&mut tx, member, space, token::period(now)).await?;
    for (at, (class, channel, count)) in asked {
        if class == Class::Report {
            // Those that end give others: how long it takes isn't known.
            paid[at] = given.reports(after, count).then_some(()).ok_or(Wait(0));
            continue;
        }
        let free = given.free(class, channel, count);
        let charged = count - free;
        if charged == 0 {
            paid[at] = Ok(());
            continue;
        }
        let bytes = f64::from(charged) * token::TOKEN_BYTES as f64;
        let stored = crate::delivery::stored_bytes();
        let amount = f64::from(charged);
        paid[at] = match class {
            Class::Upload => {
                let bytes = u64::from(charged) * token::UPLOAD_TOKEN_BYTES;
                app.media.charge(&mut tx, member, bytes).await?
            }
            // Both kinds of mention come from one allowance.
            Class::Mention | Class::MentionAll => {
                let mentions = fair_use::mentions(space, new);
                mentions.take_or_wait(&mut tx, member, amount).await?
            }
            Class::Send | Class::SendFiles => {
                if given.texts(channel, count, fair_use::texts(new)) {
                    let taken = stored.take_or_wait(&mut tx, member, bytes).await?;
                    if taken.is_err() {
                        *given.count(Class::Send, channel) -= i64::from(count);
                    }
                    taken
                } else {
                    Err(next_period(now))
                }
            }
            Class::Read | Class::ReadOlder => {
                let passes = super::pass::allowance();
                passes.take_or_wait(&mut tx, member, amount).await?
            }
            Class::Publish => {
                let sets = Allowance::everywhere(What::Publications, PUBLICATIONS_PER_HOUR);
                sets.take_or_wait(&mut tx, member, amount).await?
            }
            Class::UploadLarge => {
                let taken = app.media.charge_large(&mut tx, member, charged).await?;
                taken.then_some(()).ok_or(Wait(0))
            }
            Class::WakeHere => {
                let wakes = fair_use::wakes_here(space);
                wakes.take_or_wait(&mut tx, member, amount).await?
            }
            Class::Pin => {
                let pins = fair_use::pins(space);
                pins.take_or_wait(&mut tx, member, amount).await?
            }
            Class::Control => stored.take_or_wait(&mut tx, member, bytes).await?,
            // Never here: counted above, and [`pay_by_line`].
            Class::Report
            | Class::Line
            | Class::Talk
            | Class::Begin
            | Class::Inbox
            | Class::Wake
            | Class::ReadTalk => Err(Wait(0)),
        };
        if free > 0 && paid[at].is_err() {
            // All or nothing: the free ones of it weren't given either.
            *given.count(class, channel) -= i64::from(free);
        }
    }
    given.keep(&mut tx, member, space).await?;
    tx.commit().await?;
    Ok(paid)
}

/// Whether `session`'s member (and device) is entitled now to tokens of
/// `class` for `channel`, as a signed-in request of that class is judged.
async fn entitled(
    app: &App,
    community: &CommunityService,
    session: &Session,
    class: Class,
    channel: u64,
    now: u64,
) -> bool {
    // A bot sends signed in, so its texts count against its own
    // allowance; it has no sender to hide. It reads as everybody does, and
    // opens release sets, for which there is no other way.
    let of_sets = matches!(class, Class::Publish | Class::UploadLarge);
    if !(class.is_pass() || of_sets) && community.is_bot(&session.identity).await {
        return false;
    }
    // Where slow mode is on texts go signed in, and no token pays for one.
    let texts = matches!(class, Class::Send | Class::SendFiles | Class::MentionAll);
    if texts && community.slowmode_on(channel).await {
        return false;
    }
    match class {
        // An account's, not a member's ([`issue_by_line`]).
        Class::Line | Class::Talk | Class::Begin | Class::Inbox | Class::Wake | Class::ReadTalk => {
            false
        }
        Class::Send => {
            app.delivery
                .may_send(community, session, channel, now)
                .await
        }
        Class::SendFiles | Class::Publish | Class::UploadLarge => {
            (!of_sets || community.is_library(channel).await)
                && app
                    .delivery
                    .may_send(community, session, channel, now)
                    .await
                && community
                    .channel_permissions(&session.identity, channel, now)
                    .await
                    .contains(Permissions::ATTACH_FILES)
        }
        // Signed in while timed out, so what they store is counted.
        Class::Control => {
            community.is_reader(channel, &session.device)
                && !community.timed_out(&session.identity, now).await
        }
        // Beside this server's own community a file goes signed in
        // ([`crate::media::Media::create`]).
        Class::Upload => {
            channel == 0
                && community.space() == 0
                && community
                    .is_member_device_of(&session.identity, &session.device)
                    .await
                && community.may_attach_somewhere(&session.identity, now).await
        }
        // In a conversation, for files alone: each one's secret says that they
        // could read its message.
        Class::Read if community.is_conversation() => {
            channel == 0
                && community
                    .is_member_device_of(&session.identity, &session.device)
                    .await
        }
        Class::Read => community.is_reader(channel, &session.device),
        Class::ReadOlder => {
            !community.is_conversation() && community.reads_older(channel, &session.device)
        }
        Class::Mention | Class::WakeHere => {
            channel == 0
                && community
                    .is_member_device_of(&session.identity, &session.device)
                    .await
                && !community.timed_out(&session.identity, now).await
        }
        Class::Pin => {
            app.delivery
                .may_send(community, session, channel, now)
                .await
                && community
                    .channel_permissions(&session.identity, channel, now)
                    .await
                    .contains(Permissions::MANAGE_MESSAGES)
        }
        // Also of who is timed out: they may be the one who is harassed.
        Class::Report => {
            channel == 0
                && community
                    .is_member_device_of(&session.identity, &session.device)
                    .await
        }
        Class::MentionAll => {
            app.delivery
                .may_send(community, session, channel, now)
                .await
                && community
                    .channel_permissions(&session.identity, channel, now)
                    .await
                    .contains(Permissions::MENTION_EVERYONE)
        }
    }
}

/// The places of `week` that `member` asks for in `asked`, if one of its asks
/// is the one the server knows or the first there is, and which that is.
async fn places(
    app: &App,
    member: &PublicKey,
    asked: &pb::PlacesAsked,
) -> Result<Option<usize>, ServerError> {
    let hash = |ask: &pb::BlindedPlaces| Sha256::digest(ask.blinded.concat()).to_vec();
    let asks: Vec<Vec<u8>> = asked.asks.iter().map(hash).collect();
    let mark = crate::allowances::mark(member.as_bytes());
    let week = i64::try_from(asked.week).unwrap_or(i64::MAX);
    sqlx::query(
        "INSERT INTO places_given (member, week, asked) VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(&mark)
    .bind(week)
    .bind(&asks[0])
    .execute(&app.pool)
    .await?;
    let given: Vec<u8> =
        sqlx::query_scalar("SELECT asked FROM places_given WHERE member = $1 AND week = $2")
            .bind(&mark)
            .bind(week)
            .fetch_one(&app.pool)
            .await?;
    Ok(asks.iter().position(|ask| *ask == given))
}

/// Whether `g` asks for places as it may: of this week and the last, each once.
fn asks_places_well(g: &pb::GetSendTokens, now: u64) -> bool {
    let this = token::week(now);
    let weeks: std::collections::BTreeSet<u64> = g.places.iter().map(|p| p.week).collect();
    weeks.len() == g.places.len()
        && weeks.iter().all(|w| *w == this || w + 1 == this)
        && g.places.iter().all(|p| {
            (1..=MAX_PLACE_ASKS).contains(&p.asks.len())
                && p.asks.iter().all(|a| {
                    a.blinded.len() == token::PLACES && a.blinded.iter().all(|b| b.len() == 32)
                })
        })
}

/// Charges the account `who` for the batches asked of each `(class, count)`,
/// whose classes are its own, and says which are paid. `line` is the number the
/// tokens are for.
async fn pay_by_line(
    app: &App,
    who: &PublicKey,
    (line, period, new): (u64, u64, bool),
    batches: &[(Class, u32)],
) -> Result<Vec<bool>, ServerError> {
    let mut paid = vec![false; batches.len()];
    let mut asked: Vec<_> = batches.iter().enumerate().collect();
    asked.sort_by_key(|(_, (class, _))| charged_in(*class));
    let mut tx = app.pool.begin().await?;
    let mut given = Given::of(&mut tx, who, 0, period).await?;
    for (at, &(class, count)) in asked {
        paid[at] = if class == Class::Line {
            given.free(class, line, count) == count
        } else {
            let theirs = fair_use::by_line(class, new);
            theirs.take_within(&mut tx, who, count.into()).await?
        };
    }
    given.keep(&mut tx, who, 0).await?;
    tx.commit().await?;
    Ok(paid)
}

/// Answers a `GetSendTokens` for classes that are an account's
/// ([`Class::by_line`]): to any account here that stands well, by one of its
/// devices, but to no bot.
async fn issue_by_line(
    app: &App,
    session: &Session,
    batches: &[pb::TokenBatch],
    classes: &[Class],
    now: u64,
) -> Result<pb::SendTokens, Failure> {
    let of: Vec<_> = classes
        .iter()
        .zip(batches)
        .map(|(&class, b)| (class, b.blinded.len() as u32))
        .collect();
    if of.iter().any(|&(class, n)| class == Class::Line && n != 1) {
        return Err(ApiError::malformed().into());
    }
    // Read before judging: an account or device that goes after this read makes
    // these stale.
    let line = ended::current(&app.pool, Of::Lines).await?.number;
    if let Some(why) = crate::operator::shut_out(&app.pool, &session.identity).await? {
        return Err(why.into());
    }
    if app.community.is_bot(&session.identity).await {
        return Err(ApiError::new(ErrorCode::NotPermitted, "Bots have no conversations.").into());
    }
    if !crate::gateway::still_listed(app, session).await {
        let gone = "This device was removed from your account.";
        return Err(ApiError::new(ErrorCode::DeviceRevoked, gone).into());
    }
    let period = token::period(now);
    // Who is no member of the community has nothing else to vouch for them.
    let new = app.community.is_new(&session.identity, now).await
        || !app.community.is_member(&session.identity).await;
    let paid = pay_by_line(app, &session.identity, (line, period, new), &of).await?;
    let infos = of
        .iter()
        .zip(paid)
        .map(|(&(class, _), paid)| paid.then(|| token::info_by_line(class, line, period)));
    evaluated(app, batches, infos.collect(), Vec::new(), (0, line), period).await
}

/// Answers `GetSendTokens` for a signed-in member: each batch evaluated where
/// the member is entitled and has that many left of what one person gets;
/// empty otherwise, with how long until they have more. In a conversation, where everything is sent signed in, only
/// the one pass that all its members share is given ([`super::pass`]):
/// it costs nothing, and that somebody asked is noted nowhere. Tokens that are
/// an account's ask for no membership ([`issue_by_line`]).
pub(crate) async fn issue(
    app: &App,
    community: &CommunityService,
    session: &Session,
    g: &pb::GetSendTokens,
    now: u64,
) -> Result<pb::SendTokens, Failure> {
    let space = community.space();
    let shared = community.is_conversation();
    let class_of = |b: &pb::TokenBatch| Class::from_u32(b.class);
    let accounts = |b: &pb::TokenBatch| class_of(b).is_some_and(Class::by_line);
    if !g.batches.iter().any(accounts) && !community.is_member(&session.identity).await {
        return Err(ApiError::not_a_member().into());
    }
    if shared
        && !(g.places.is_empty()
            && matches!(&g.batches[..], [b] if b.class == Class::Read.to_u32() && b.blinded.len() == 1))
    {
        return Err(ApiError::malformed().into());
    }
    if g.batches.len() > MAX_BATCHES
        || g.batches
            .iter()
            .any(|b| b.blinded.is_empty() || b.blinded.len() > token::MAX_BATCH)
        || g.batches.iter().map(|b| b.blinded.len()).sum::<usize>() > MAX_TOKENS
    {
        return Err(ApiError::malformed().into());
    }
    let mut asked = Vec::with_capacity(g.batches.len());
    for b in &g.batches {
        let Some(class) = class_of(b) else {
            return Err(ApiError::malformed().into());
        };
        if class.is_for_space(space) != (b.channel == 0) {
            return Err(ApiError::malformed().into());
        }
        asked.push(class);
    }
    if g.batches.iter().any(accounts) {
        // Each kind has a number of its own in the answer.
        if space != 0 || !g.batches.iter().all(accounts) || !g.places.is_empty() {
            return Err(ApiError::malformed().into());
        }
        return issue_by_line(app, session, &g.batches, &asked, now).await;
    }
    // Read before judging entitlement: an entry that narrows rights after
    // this read makes these tokens stale, never ones judged before it.
    let rights = community.rights().await;
    let ended = ended::current(&app.pool, Of::Community).await?.number;
    // Its connection closes a moment after the account ended.
    if let Some(why) = crate::operator::shut_out(&app.pool, &session.identity).await? {
        return Err(why.into());
    }
    let period = token::period(now);
    let mut entitled_to = Vec::with_capacity(g.batches.len());
    for (b, &class) in g.batches.iter().zip(&asked) {
        let is = entitled(app, community, session, class, b.channel, now).await;
        entitled_to.push(is.then_some((class, b.channel, b.blinded.len() as u32)));
    }
    let paid = if shared {
        vec![Ok(()); entitled_to.len()]
    } else {
        let new = community.is_new(&session.identity, now).await;
        let after = rights.saturating_add(ended);
        let of = (space, now, new);
        pay(app, &session.identity, of, after, &entitled_to).await?
    };
    let publishes = !g.places.is_empty()
        && community
            .is_member_device_of(&session.identity, &session.device)
            .await
        && community
            .may_publish_somewhere(&session.identity, now)
            .await;
    // An app whose clock is off, or a week that just turned, gets none.
    let mut of_weeks = vec![None; g.places.len()];
    if publishes && asks_places_well(g, now) {
        for (asked, of) in g.places.iter().zip(&mut of_weeks) {
            *of = places(app, &session.identity, asked).await?;
        }
    }
    let of_weeks: Vec<_> = (g.places.iter().zip(of_weeks))
        .map(|(asked, which)| {
            let which = which?;
            let info = token::place_info(space, asked.week);
            Some((which, info, asked.asks[which].blinded.clone()))
        })
        .collect();
    let evaluate = entitled_to
        .iter()
        .zip(&paid)
        .map(|(of, paid)| {
            let (class, channel, _) = of.filter(|_| paid.is_ok())?;
            Some(token::info(space, class, channel, (rights, ended), period))
        })
        .collect();
    let numbers = (rights, ended);
    let mut answer = evaluated(app, &g.batches, evaluate, of_weeks, numbers, period).await?;
    for (batch, paid) in answer.batches.iter_mut().zip(paid) {
        if let Err(Wait(seconds)) = paid {
            batch.wait_seconds = u32::try_from(seconds).unwrap_or(u32::MAX);
        }
    }
    Ok(answer)
}

/// Which of a member's asks for a week's places is answered, for what, and its
/// blinded elements.
type PlacesGiven = (usize, Vec<u8>, Vec<Vec<u8>>);

/// The answer to a request for `batches`: each evaluated for the one of `infos`
/// in its place, and empty where there is none. So are the `places`.
async fn evaluated(
    app: &App,
    batches: &[pb::TokenBatch],
    infos: Vec<Option<Vec<u8>>>,
    places: Vec<Option<PlacesGiven>>,
    (rights, ended): (u64, u64),
    period: u64,
) -> Result<pb::SendTokens, Failure> {
    let key = app.tokens.key.clone();
    let batches: Vec<Vec<Vec<u8>>> = batches.iter().map(|b| b.blinded.clone()).collect();
    let (issued, places) = tokio::task::spawn_blocking(move || {
        let of = |info: &[u8], blinded: &[Vec<u8>]| {
            key.issue(info, blinded).map(|i| pb::IssuedTokens {
                evaluated: i.evaluated,
                proof: i.proof,
                ..Default::default()
            })
        };
        let issued = batches
            .iter()
            .zip(infos)
            .map(|(blinded, info)| {
                info.map_or_else(|| Ok(pb::IssuedTokens::default()), |i| of(&i, blinded))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let places = places
            .into_iter()
            .map(|given| {
                let Some((which, info, blinded)) = given else {
                    return Ok(pb::IssuedPlaces::default());
                };
                Ok(pb::IssuedPlaces {
                    ask: which as u32,
                    tokens: Some(of(&info, &blinded)?),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok::<_, token::TokenError>((issued, places))
    })
    .await
    .map_err(|e| ServerError::Corrupt(format!("issuing tokens stopped: {e}")))?
    .map_err(|_| ApiError::malformed())?;
    Ok(pb::SendTokens {
        key: app.tokens.public.to_vec(),
        rights,
        ended,
        period,
        batches: issued,
        places,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOST: Texts = Texts {
        in_channel: 300,
        in_all: 2400,
    };

    #[test]
    fn a_person_gets_300_units_in_a_channel_and_2400_in_all() {
        let mut given = Given(Vec::new());
        assert!(!given.texts(1, 301, MOST), "more at once than there is");
        assert!(given.texts(1, 299, MOST));
        assert!(!given.texts(1, 2, MOST) && given.texts(1, 1, MOST));
        assert!(!given.texts(1, 1, MOST));
        for channel in 2..=8 {
            assert!(given.texts(channel, 300, MOST), "{channel}");
        }
        assert!(!given.texts(9, 1, MOST), "another channel has none left");
    }

    /// Of what an app fetches by itself nothing is charged for two devices, each
    /// of which fetches anew three times after entries that end tokens.
    #[test]
    fn what_every_app_fetches_is_free_for_a_second_device_and_after_bans() {
        let mut given = Given(Vec::new());
        for _ in 0..8 {
            for (class, count) in [
                (Class::Control, 1),
                (Class::MentionAll, 1),
                (Class::Read, 1),
            ] {
                assert_eq!(given.free(class, 1, count), count, "{class:?}");
            }
        }
        assert_eq!(given.free(Class::Control, 1, 1), 0);
        assert_eq!(given.free(Class::Upload, 0, 64), 16);
        assert_eq!(given.free(Class::Send, 1, 8), 0, "counted, never free");
    }

    #[test]
    fn eleventh_report_is_refused() {
        let mut given = Given(vec![]);
        assert!(!given.reports(5, 64), "more than there are is none");
        for _ in 0..REPORTS_PER_PERIOD {
            assert!(given.reports(5, 1));
        }
        assert!(!given.reports(5, 1));
        // What else they are given is counted apart.
        assert_eq!(given.free(Class::Control, 5, 9), FREE_FETCHES);
        assert!(!given.reports(5, 1));
    }

    #[test]
    fn reports_start_anew_where_tokens_ended_but_not_for_ever() {
        let mut given = Given(vec![]);
        // More at once than there are is none at all.
        assert!(!given.reports(5, REPORTS_PER_PERIOD + 1));
        for after in 5..8 {
            assert!(given.reports(after, REPORTS_PER_PERIOD), "{after}");
            assert!(!given.reports(after, 1), "{after}");
        }
        assert!(!given.reports(8, 1), "as many as there are in an hour");
    }
}
