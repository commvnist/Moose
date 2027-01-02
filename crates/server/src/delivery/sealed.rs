//! Sealed sending (decision record 0006): members fetch anonymous tokens
//! while signed in (`GetSendTokens`) and spend them on community requests
//! that carry no session (`POST /v1/sealed`), so the server stores a
//! message or an upload knowing only that some entitled member paid for
//! it. The core's tokens module holds the cryptography; this module holds
//! the server's token key, what a member is entitled to, the free batches
//! and charges, and the record of spent tokens.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use moose_crypto::keys::PublicKey;
use moose_crypto::tokens::{self as token, Class, Token, TokenKey};
use moose_log::permissions::Permissions;
use moose_log::wait;
use moose_proto::Message;
use moose_proto::v1::{self as pb, ErrorCode};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::App;
use crate::community::{CommunityService, Failure, MayMention, Mentioner};
use crate::delivery::ended;
use crate::error::{ApiError, ServerError};
use crate::gateway::{To, client_ip, now_seconds};
use crate::identity::Session;
use moose_proto::v1::response::Result as Reply;

/// Batches one `GetSendTokens` may ask for.
pub const MAX_BATCHES: usize = 8;
/// Tokens a member gets free for each channel and class in a period; the
/// rest are charged to the allowances signed-in requests spend.
pub const FREE_PER_PERIOD: u32 = 4;
/// The largest sealed request body: a message at its limit with its
/// tokens and secrets.
pub const MAX_BODY_BYTES: usize = crate::delivery::MAX_ENVELOPE_BYTES + 16 * 1024;
/// Sealed requests per client network: 10 a second, 200 at once. Checking
/// a token costs a PRF evaluation each, before anything is known of who
/// sent it.
const PER_SECOND: f64 = 10.0;
const BURST: f64 = 200.0;

/// How far into an hour apps still spend tokens of the hour before, before
/// they fetch new ones (seconds). Later ones are taken too, for apps whose
/// clocks are slow, unless tokens are to end and can't yet ([`ended`]).
const HOUR_BEFORE_SECONDS: u64 = 5 * 60;

/// The server's token key.
pub struct Tokens {
    pool: PgPool,
    key: Arc<TokenKey>,
    public: [u8; 32],
    /// Sealed requests per client network.
    pub limits: crate::limits::ClientLimiter,
}

impl Tokens {
    /// The token key stored in the database, made on the first start.
    pub async fn load(pool: &PgPool) -> Result<Self, ServerError> {
        // Processes starting together each offer a key; the first stored
        // is everyone's.
        let offered = TokenKey::generate().secret();
        sqlx::query(
            "INSERT INTO token_key (id, secret) VALUES (1, $1) ON CONFLICT (id) DO NOTHING",
        )
        .bind(offered.as_slice())
        .execute(pool)
        .await?;
        let secret: Vec<u8> = sqlx::query_scalar("SELECT secret FROM token_key WHERE id = 1")
            .fetch_one(pool)
            .await?;
        let key = TokenKey::from_secret(&secret)
            .map_err(|_| ServerError::Corrupt("the token key can't be read".into()))?;
        let public = key.public();
        Ok(Self {
            pool: pool.clone(),
            key: Arc::new(key),
            public,
            limits: crate::limits::ClientLimiter::new(PER_SECOND, BURST),
        })
    }
}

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
        let at = match self.0.chunks_exact(3).position(|g| g[..2] == of) {
            Some(at) => at * 3 + 2,
            None => {
                self.0.extend([of[0], of[1], 0]);
                self.0.len() - 1
            }
        };
        let take = count.min(FREE_PER_PERIOD.saturating_sub(self.0[at] as u32));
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

/// The free tokens given under the key `old` in `space` count as given under
/// `new`, which replaces it.
pub(crate) async fn pass_on_free(
    tx: &mut sqlx::PgConnection,
    space: u64,
    old: &[u8],
    new: &[u8],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO free_tokens (member, space, period, given)
         SELECT $2, space, period, given FROM free_tokens
         WHERE member = $1 AND space = $3 AND $1 <> $2
         ON CONFLICT (member, space) DO UPDATE
             SET period = EXCLUDED.period, given = EXCLUDED.given",
    )
    .bind(crate::allowances::mark(old))
    .bind(crate::allowances::mark(new))
    .bind(space as i64)
    .execute(tx)
    .await?;
    Ok(())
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
        Class::Read => 4,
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
                Class::Read => {
                    let passes = crate::media::passes::allowance();
                    passes.take(&mut tx, member, charged.into()).await?.is_ok()
                }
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
    // allowance; it has no sender to hide.
    if community.is_bot(&session.identity).await {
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
        // Each file's secret says that they could read its message.
        Class::Read => {
            channel == 0
                && community
                    .is_member_device_of(&session.identity, &session.device)
                    .await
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

/// Answers `GetSendTokens` for a signed-in member: each batch evaluated where
/// the member is entitled and its charge, beyond the free tokens, is allowed;
/// empty otherwise. In a conversation, where everything is sent signed in, only
/// the one pass that all its members share is given ([`crate::media::passes`]):
/// it costs nothing, and that somebody asked is noted nowhere.
pub async fn issue(
    app: &App,
    community: &CommunityService,
    session: &Session,
    g: &pb::GetSendTokens,
    now: u64,
) -> Result<pb::SendTokens, Failure> {
    let space = community.space();
    let shared = community.is_conversation();
    if shared
        && !matches!(&g.batches[..], [b] if b.class == Class::Read.to_u32() && b.blinded.len() == 1)
    {
        return Err(ApiError::malformed().into());
    }
    if g.batches.len() > MAX_BATCHES
        || g.batches
            .iter()
            .any(|b| b.blinded.is_empty() || b.blinded.len() > token::MAX_BATCH)
    {
        return Err(ApiError::malformed().into());
    }
    let mut asked = Vec::with_capacity(g.batches.len());
    for b in &g.batches {
        let Some(class) = Class::from_u32(b.class) else {
            return Err(ApiError::malformed().into());
        };
        if class.is_for_space() != (b.channel == 0) {
            return Err(ApiError::malformed().into());
        }
        asked.push(class);
    }
    // Read before judging entitlement: an entry that narrows rights after
    // this read makes these tokens stale, never ones judged before it.
    let rights = community.rights().await;
    let ended = ended::current(&app.pool).await?.number;
    // Its connection closes a moment after the account ended.
    let keys = crate::operator::keys_anywhere(app, &session.identity).await;
    if let Some(why) = crate::operator::shut_out(&app.pool, &keys).await? {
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
    let issued = tokio::task::spawn_blocking(move || {
        batches
            .iter()
            .zip(evaluate)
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

fn stale() -> ApiError {
    ApiError::new(
        ErrorCode::StaleToken,
        "Who may send here changed. The app will fetch new tokens and send again.",
    )
}

pub(crate) fn signed_in_only() -> ApiError {
    ApiError::new(
        ErrorCode::SendSignedIn,
        "This is sent signed in here. The app will send it on its connection.",
    )
}

fn not_paid() -> ApiError {
    ApiError::new(
        ErrorCode::NotPermitted,
        "Those tokens don't pay for this, or were spent. The app will fetch new ones.",
    )
}

/// Tokens checked for a sealed request, to spend in the transaction that
/// stores it.
pub(crate) struct Paid {
    hashes: Vec<Vec<u8>>,
    /// The period each was issued in.
    periods: Vec<i64>,
    pub(crate) class: Class,
    /// Whom the message may wake by naming them.
    pub(crate) mentions: MayMention,
}

/// The tokens of `payment`, if they are `count` distinct ones and whole.
pub(crate) fn shown(payment: &pb::TokenPayment, count: usize) -> Option<Vec<Token>> {
    let inputs: std::collections::BTreeSet<&[u8]> =
        payment.tokens.iter().map(|t| t.input.as_slice()).collect();
    if payment.tokens.len() != count || inputs.len() != count {
        return None;
    }
    let token = |t: &pb::SendToken| {
        let input = t.input.as_slice().try_into().ok()?;
        (t.output.len() == 64).then(|| Token {
            input,
            output: t.output.clone(),
        })
    };
    payment.tokens.iter().map(token).collect()
}

/// Checks that `payment` holds exactly `count` distinct tokens of `class`
/// for `channel`, issued for the community's current rights in an open
/// period: `STALE_TOKEN` when rights narrowed or tokens ended since, or the
/// period passed,
/// `NOT_PERMITTED` when a token is not one issued for this.
pub(crate) async fn check(
    tokens: &Tokens,
    community: &CommunityService,
    payment: Option<&pb::TokenPayment>,
    class: Class,
    channel: u64,
    count: usize,
    now: u64,
) -> Result<Paid, Failure> {
    let Some(payment) = payment else {
        return Err(ApiError::malformed().into());
    };
    let shown = shown(payment, count).ok_or_else(ApiError::malformed)?;
    let ended = ended::current(&tokens.pool).await?;
    let newest = (community.rights().await, ended.number);
    if (payment.rights, payment.ended) != newest || !token::period_open(payment.period, now) {
        return Err(stale().into());
    }
    let info = token::info(community.space(), class, channel, newest, payment.period);
    let key = tokens.key.clone();
    let valid = tokio::task::spawn_blocking(move || shown.iter().all(|t| key.check(&info, t)))
        .await
        .map_err(|e| ServerError::Corrupt(format!("checking tokens stopped: {e}")))?;
    if !valid {
        return Err(not_paid().into());
    }
    if payment.period < token::period(now)
        && now % token::PERIOD_SECONDS >= HOUR_BEFORE_SECONDS
        && ended.owed
    {
        return Err(stale().into());
    }
    let period = i64::try_from(payment.period).unwrap_or(i64::MAX);
    Ok(Paid {
        hashes: payment
            .tokens
            .iter()
            .map(|t| Sha256::digest(&t.input).to_vec())
            .collect(),
        periods: vec![period; payment.tokens.len()],
        class,
        mentions: MayMention::NoOne,
    })
}

/// Checks the mention token of the sealed message `m`, if it shows one, and
/// adds it to `paid`. One of members and open roles is taken too where the
/// message names more, which it then doesn't wake.
pub(crate) async fn check_mentions(
    tokens: &Tokens,
    community: &CommunityService,
    m: &pb::SendMessage,
    paid: Paid,
    now: u64,
) -> Result<Paid, Failure> {
    let Some(payment) = &m.mention_payment else {
        return Ok(paid);
    };
    let Some(wake) = m.wake.as_ref().filter(|_| !m.control) else {
        return Err(ApiError::malformed().into());
    };
    let of = |class, channel| check(tokens, community, Some(payment), class, channel, 1, now);
    if community.needs_mention_all(wake).await {
        match of(Class::MentionAll, m.channel).await {
            Ok(all) => return Ok(paid.with(all, MayMention::Everyone)),
            Err(Failure::Refused(e)) if e.code == ErrorCode::NotPermitted => {}
            Err(e) => return Err(e),
        }
    }
    let named = of(Class::Mention, 0).await?;
    Ok(paid.with(named, MayMention::Named))
}

impl Paid {
    /// The hash and period of the first token.
    pub(crate) fn only(&self) -> (&[u8], i64) {
        (&self.hashes[0], self.periods[0])
    }

    /// These tokens and `more`, which pays for `mentions`.
    fn with(mut self, more: Paid, mentions: MayMention) -> Self {
        self.hashes.extend(more.hashes);
        self.periods.extend(more.periods);
        self.mentions = mentions;
        self
    }

    /// Records the tokens as spent in `tx`, the transaction that stores
    /// what they pay for; refused when any was spent before.
    pub(crate) async fn spend(&self, tx: &mut sqlx::PgConnection) -> Result<(), Failure> {
        let spent = sqlx::query(
            "INSERT INTO spent_tokens (hash, period)
             SELECT h, p FROM unnest($1::bytea[], $2::bigint[]) AS t(h, p)
             ON CONFLICT (hash) DO NOTHING",
        )
        .bind(&self.hashes)
        .bind(&self.periods)
        .execute(&mut *tx)
        .await
        .map_err(ServerError::from)?
        .rows_affected();
        if spent as usize != self.hashes.len() {
            return Err(not_paid().into());
        }
        Ok(())
    }
}

/// What a sealed upload's attach secret makes its uploader: no identity
/// key, so only the secret's holder attaches or removes it.
pub(crate) fn uploader_of(secret: &[u8]) -> Result<[u8; 32], ApiError> {
    if secret.len() != 32 {
        return Err(ApiError::malformed());
    }
    let mut h = Sha256::new();
    h.update(b"moose.v1 attach-secret");
    h.update(secret);
    Ok(h.finalize().into())
}

/// Forgets spent tokens and passes whose period closed, which are good for
/// nothing any more, and the free ones given in an hour that is over.
pub async fn expire(pool: &PgPool, now: u64) -> Result<(), sqlx::Error> {
    let open_from = token::period(now).saturating_sub(1);
    let open_from = i64::try_from(open_from).unwrap_or(i64::MAX);
    sqlx::query("DELETE FROM spent_tokens WHERE period < $1")
        .bind(open_from)
        .execute(pool)
        .await?;
    crate::media::passes::expire(pool, open_from).await?;
    sqlx::query("DELETE FROM free_tokens WHERE period < $1")
        .bind(i64::try_from(token::period(now)).unwrap_or(i64::MAX))
        .execute(pool)
        .await?;
    Ok(())
}

/// `POST /v1/sealed`: one encoded `ClientFrame` in a community (`SendMessage`,
/// `CreateUpload` or `RemoveUpload`) paid with tokens, answered with an
/// encoded `ServerFrame` holding its `Response`, from the app at any
/// origin.
pub async fn post(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    let mut to = To(0);
    if let Err(wait) = app.tokens.limits.take(ip, Instant::now()) {
        return answer(to.error(
            0,
            &ApiError::new(
                ErrorCode::RateLimited,
                format!("Slow down. Try again {}.", wait::after(wait)),
            ),
            "sealed requests",
        ));
    }
    let Ok(frame) = pb::ClientFrame::decode(body) else {
        return answer(to.error(0, &ApiError::malformed(), "sealed frame"));
    };
    let id = frame.request_id;
    to = To(frame.space);
    // Nobody signed in asks: whether a conversation is here isn't told.
    if frame.space != 0 {
        return answer(to.error(id, &ApiError::malformed(), "sealed outside the community"));
    }
    let community = &*app.community;
    let now = now_seconds();
    use pb::client_frame::Request;
    let reply = match frame.request {
        Some(Request::SendMessage(m)) => {
            match app
                .delivery
                .send(
                    community,
                    crate::delivery::Sender::Sealed(&app.tokens),
                    &m,
                    now,
                )
                .await
            {
                Ok((accepted, mentions)) => {
                    let sender = Mentioner::Sealed(mentions);
                    crate::push::after_message(&app, community, sender, &m, now).await;
                    to.reply(id, Reply::MessageAccepted(accepted))
                }
                Err(f) => to.failure(id, f),
            }
        }
        Some(Request::CreateUpload(c)) => {
            match app
                .media
                .create(
                    &app,
                    community,
                    crate::media::Uploader::Sealed(&app.tokens),
                    true,
                    &c,
                    now,
                )
                .await
            {
                Ok(ready) => to.reply(id, Reply::UploadReady(ready)),
                Err(f) => to.failure(id, f),
            }
        }
        Some(Request::RemoveUpload(r)) => match uploader_of(&r.attach_secret) {
            Err(e) => to.error(id, &e, "attach secret"),
            Ok(uploader) => match app
                .media
                .remove(&crate::uploaders::Marks::sealed(uploader), &r)
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            },
        },
        _ => to.error(id, &ApiError::malformed(), "not a sealed request"),
    };
    answer(reply)
}

fn answer(message: axum::extract::ws::Message) -> Response {
    let axum::extract::ws::Message::Binary(bytes) = message else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/x-protobuf"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        bytes,
    )
        .into_response()
}
