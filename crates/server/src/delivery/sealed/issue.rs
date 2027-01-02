//! Giving out tokens: what a member is entitled to, the free ones of each hour
//! and the charge for the rest; and places, of which each has three a week.

use moose_crypto::keys::PublicKey;
use moose_crypto::tokens::{self as token, Class};
use moose_log::permissions::Permissions;
use moose_proto::v1 as pb;

use sha2::{Digest, Sha256};

use crate::App;
use crate::account::steps::Session;
use crate::allowances::{Allowance, What};
use crate::community::{CommunityService, Failure};
use crate::delivery::ended;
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
/// Release sets a member may open in an hour, beyond the free ones.
const PUBLICATIONS_PER_HOUR: f64 = 20.0;
/// Ways to ask for the places of one week: by the newest account secrets.
const MAX_PLACE_ASKS: usize = 4;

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
        let free = match class {
            _ if class.is_pass() => FREE_PASSES_PER_PERIOD,
            // Each is for as much as a library's files take in minutes. Which
            // library they are for is noted nowhere.
            Class::UploadLarge => return 0,
            _ => FREE_PER_PERIOD,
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
    }
}

/// Charges `member` for the batches asked of each `(class, channel, count)`,
/// beyond the free tokens, and says which are paid.
async fn pay(
    app: &App,
    member: &PublicKey,
    (space, period, new): (u64, u64, bool),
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
                Class::Publish => {
                    let sets = Allowance::everywhere(What::Publications, PUBLICATIONS_PER_HOUR);
                    sets.take(&mut tx, member, charged.into()).await?.is_ok()
                }
                Class::UploadLarge => app.media.charge_large(&mut tx, member, charged).await?,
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
        // The message's own token says that they may send in its channel.
        Class::Mention => {
            channel == 0
                && community
                    .is_member_device_of(&session.identity, &session.device)
                    .await
                && !community.timed_out(&session.identity, now).await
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

/// Answers `GetSendTokens` for a signed-in member: each batch evaluated where
/// the member is entitled and its charge, beyond the free tokens, is allowed;
/// empty otherwise. In a conversation, where everything is sent signed in, only
/// the one pass that all its members share is given ([`super::pass`]):
/// it costs nothing, and that somebody asked is noted nowhere.
pub(crate) async fn issue(
    app: &App,
    community: &CommunityService,
    session: &Session,
    g: &pb::GetSendTokens,
    now: u64,
) -> Result<pb::SendTokens, Failure> {
    let space = community.space();
    let shared = community.is_conversation();
    let one_pass =
        matches!(&g.batches[..], [b] if b.class == Class::Read.to_u32() && b.blinded.len() == 1);
    if shared && !(one_pass && g.places.is_empty()) {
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
        let Some(class) = Class::from_u32(b.class) else {
            return Err(ApiError::malformed().into());
        };
        if class.is_for_space(space) != (b.channel == 0) {
            return Err(ApiError::malformed().into());
        }
        asked.push(class);
    }
    // Read before judging entitlement: an entry that narrows rights after
    // this read makes these tokens stale, never ones judged before it.
    let rights = community.rights().await;
    let ended = ended::current(&app.pool).await?.number;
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
        pay(app, &session.identity, (space, period, new), &entitled_to).await?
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
    let evaluate: Vec<_> = entitled_to
        .iter()
        .zip(paid)
        .map(|(of, paid)| {
            let (class, channel, _) = of.filter(|_| paid)?;
            Some(token::info(space, class, channel, (rights, ended), period))
        })
        .collect();
    let key = app.tokens.key.clone();
    let batches: Vec<Vec<Vec<u8>>> = g.batches.iter().map(|b| b.blinded.clone()).collect();
    let (issued, places) = tokio::task::spawn_blocking(move || {
        let of = |info: &[u8], blinded: &[Vec<u8>]| {
            key.issue(info, blinded).map(|i| pb::IssuedTokens {
                evaluated: i.evaluated,
                proof: i.proof,
            })
        };
        let issued = batches
            .iter()
            .zip(evaluate)
            .map(|(blinded, info)| {
                info.map_or_else(|| Ok(pb::IssuedTokens::default()), |i| of(&i, blinded))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let places = of_weeks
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
