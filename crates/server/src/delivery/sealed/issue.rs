//! Giving out tokens: what a member is entitled to, the free ones of each hour
//! and the charge for the rest.

use moose_crypto::keys::PublicKey;
use moose_crypto::tokens::{self as token, Class};
use moose_log::permissions::Permissions;
use moose_proto::v1::{self as pb, ErrorCode};

use crate::App;
use crate::account::steps::Session;
use crate::community::{CommunityService, Failure};
use crate::delivery::ended::{self, Of};
use crate::error::{ApiError, ServerError};

/// Batches one `GetSendTokens` may ask for.
pub const MAX_BATCHES: usize = 256;
/// Tokens it may ask for in all of them.
pub const MAX_TOKENS: usize = 2048;
/// Tokens a member gets free for each channel and class in a period; the
/// rest are charged to the allowances signed-in requests spend.
pub const FREE_PER_PERIOD: u32 = 4;
/// The same of passes: each entry that narrows what somebody may do ends
/// everybody's, and every app asks for all of its groups' anew.
pub const FREE_PASSES_PER_PERIOD: u32 = 24;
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
/// The free tokens a member was given in one period, held until the
/// transaction ends.
struct Free(Vec<i64>);

impl Free {
    /// Those of `member` in `space` and `period`, or none yet.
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

    /// How many of `count` tokens of `class` for `channel` are free; counts
    /// them as given.
    fn take(&mut self, class: Class, channel: u64, count: u32) -> u32 {
        let of = [channel as i64, i64::from(class.to_u32())];
        let free = if class == Class::Line {
            LINES_PER_PERIOD
        } else if class.is_pass() {
            FREE_PASSES_PER_PERIOD
        } else {
            FREE_PER_PERIOD
        };
        let at = match self.0.chunks_exact(3).position(|g| g[..2] == of) {
            Some(at) => at * 3 + 2,
            None => {
                self.0.extend([of[0], of[1], 0]);
                self.0.len() - 1
            }
        };
        let take = count.min(free.saturating_sub(self.0[at] as u32));
        self.0[at] += i64::from(take);
        take
    }

    /// Whether `count` REPORT tokens may be given still; counts them as given.
    /// `after` rises each time tokens end.
    fn take_reports(&mut self, after: u64, count: u32) -> bool {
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
        // All in the same order, whatever was asked first.
        Class::Line => 5,
        Class::Talk => 6,
        Class::Begin => 7,
        Class::Inbox => 8,
        Class::Wake => 9,
        Class::ReadTalk => 10,
        Class::Pin => 11,
        Class::Report => 12,
    }
}

/// Charges `member` for the batches asked of each `(class, channel, count)`,
/// beyond the free tokens, and says which are paid. `after` rises each time
/// tokens end.
async fn pay(
    app: &App,
    member: &PublicKey,
    (space, period, new): (u64, u64, bool),
    after: u64,
    batches: &[Option<(Class, u64, u32)>],
) -> Result<Vec<bool>, ServerError> {
    let mut paid = vec![false; batches.len()];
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
    let mut free = Free::of(&mut tx, member, space, period).await?;
    for (at, (class, channel, count)) in asked {
        if class == Class::Report {
            paid[at] = free.take_reports(after, count);
            continue;
        }
        let charged = count - free.take(class, channel, count);
        paid[at] = charged == 0
            || match class {
                Class::Upload => {
                    let bytes = u64::from(charged) * token::UPLOAD_TOKEN_BYTES;
                    app.media.charge(&mut tx, member, bytes).await?
                }
                // Both kinds of mention come from one allowance.
                Class::Mention | Class::MentionAll => {
                    let mentions = crate::delivery::fair_use::mentions(space, new);
                    mentions
                        .take(&mut tx, member, charged.into())
                        .await?
                        .is_ok()
                }
                Class::Send | Class::SendFiles => {
                    crate::delivery::charge_texts(&mut tx, space, member, new, charged).await?
                }
                Class::Read | Class::ReadOlder => {
                    let passes = super::pass::allowance();
                    passes.take(&mut tx, member, charged.into()).await?.is_ok()
                }
                Class::Pin => {
                    let pins = crate::delivery::fair_use::pins(space);
                    pins.take(&mut tx, member, charged.into()).await?.is_ok()
                }
                // Never here: taken above, and [`pay_by_line`].
                Class::Report
                | Class::Line
                | Class::Talk
                | Class::Begin
                | Class::Inbox
                | Class::Wake
                | Class::ReadTalk => false,
                Class::Control => {
                    let bytes = charged as usize * token::TOKEN_BYTES;
                    let stored = crate::delivery::stored_bytes();
                    stored.take(&mut tx, member, bytes as f64).await?.is_ok()
                }
            };
    }
    free.keep(&mut tx, member, space).await?;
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
    // allowance; it has no sender to hide. It reads as everybody does.
    if !class.is_pass() && community.is_bot(&session.identity).await {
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
        Class::SendFiles => {
            app.delivery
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
        // The message's own token says that they may send in its channel.
        Class::Mention => {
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
    let mut free = Free::of(&mut tx, who, 0, period).await?;
    for (at, &(class, count)) in asked {
        paid[at] = if class == Class::Line {
            free.take(class, line, count) == count
        } else {
            let theirs = crate::delivery::fair_use::by_line(class, new);
            theirs.take(&mut tx, who, count.into()).await?.is_ok()
        };
    }
    free.keep(&mut tx, who, 0).await?;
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
    evaluated(app, batches, infos.collect(), (0, line), period).await
}

/// Answers `GetSendTokens` for a signed-in member: each batch evaluated where
/// the member is entitled and its charge, beyond the free tokens, is allowed;
/// empty otherwise. In a conversation, where everything is sent signed in, only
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
        && !matches!(&g.batches[..], [b] if b.class == Class::Read.to_u32() && b.blinded.len() == 1)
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
        if space != 0 || !g.batches.iter().all(accounts) {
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
        vec![true; entitled_to.len()]
    } else {
        let new = community.is_new(&session.identity, now).await;
        let after = rights.saturating_add(ended);
        let of = (space, period, new);
        pay(app, &session.identity, of, after, &entitled_to).await?
    };
    let evaluate = entitled_to
        .iter()
        .zip(paid)
        .map(|(of, paid)| {
            let (class, channel, _) = of.filter(|_| paid)?;
            Some(token::info(space, class, channel, (rights, ended), period))
        })
        .collect();
    evaluated(app, &g.batches, evaluate, (rights, ended), period).await
}

/// The answer to a request for `batches`: each evaluated for the one of `infos`
/// in its place, and empty where there is none.
async fn evaluated(
    app: &App,
    batches: &[pb::TokenBatch],
    infos: Vec<Option<Vec<u8>>>,
    (rights, ended): (u64, u64),
    period: u64,
) -> Result<pb::SendTokens, Failure> {
    let key = app.tokens.key.clone();
    let batches: Vec<Vec<Vec<u8>>> = batches.iter().map(|b| b.blinded.clone()).collect();
    let issued = tokio::task::spawn_blocking(move || {
        batches
            .iter()
            .zip(infos)
            .map(|(blinded, info)| match info {
                None => Ok(pb::IssuedTokens::default()),
                Some(info) => key.issue(&info, blinded).map(|i| pb::IssuedTokens {
                    evaluated: i.evaluated,
                    proof: i.proof,
                }),
            })
            .collect::<Result<Vec<_>, _>>()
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eleventh_report_is_refused() {
        let mut free = Free(vec![]);
        assert!(!free.take_reports(5, 64), "more than there are is none");
        for _ in 0..REPORTS_PER_PERIOD {
            assert!(free.take_reports(5, 1));
        }
        assert!(!free.take_reports(5, 1));
        // What else they are given is counted apart.
        assert_eq!(free.take(Class::Send, 5, 9), FREE_PER_PERIOD);
        assert!(!free.take_reports(5, 1));
    }

    #[test]
    fn reports_start_anew_where_tokens_ended_but_not_for_ever() {
        let mut free = Free(vec![]);
        // More at once than there are is none at all.
        assert!(!free.take_reports(5, REPORTS_PER_PERIOD + 1));
        for after in 5..8 {
            assert!(free.take_reports(after, REPORTS_PER_PERIOD), "{after}");
            assert!(!free.take_reports(after, 1), "{after}");
        }
        assert!(!free.take_reports(8, 1), "as many as there are in an hour");
    }
}
