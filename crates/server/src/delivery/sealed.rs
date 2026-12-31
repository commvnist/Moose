//! Sealed sending (decision record 0006): members fetch anonymous tokens
//! while signed in (`GetSendTokens`) and spend them on community requests
//! that carry no session (`POST /v1/sealed`), so the server stores a
//! message or an upload knowing only that some entitled member paid for
//! it. The core's tokens module holds the cryptography; this module holds
//! the server's token key, what a member is entitled to, the free batches
//! and charges, and the record of spent tokens.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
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
use crate::error::{ApiError, ServerError};
use crate::gateway::{To, client_ip, now_seconds};
use crate::identity::Session;
use crate::limits::Limiter;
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
/// Mention tokens a member gets an hour beyond the free ones. A sealed
/// message that wakes people names nobody the server could stop, so this
/// bounds how many one member can send.
const MENTIONS_PER_HOUR: f64 = 30.0;

/// How far into an hour apps still spend tokens of the hour before, before
/// they fetch new ones (seconds). Later ones are taken too, for apps whose
/// clocks are slow, unless somebody lost the right to send meanwhile and may
/// hold some: which are whose can't be told.
pub(crate) const HOUR_BEFORE_SECONDS: u64 = 5 * 60;

/// A member, space, channel and class whose free tokens are counted.
type FreeKey = (PublicKey, u64, u64, Class);

/// The server's token key and the free batches given out this period.
pub struct Tokens {
    key: Arc<TokenKey>,
    public: [u8; 32],
    /// Free tokens given per member, channel and class, with the period
    /// they were given in. In memory, as the allowances are: a restart or
    /// another process gives the free batches again.
    free: Mutex<HashMap<FreeKey, (u64, u32)>>,
    /// Sealed requests per client network.
    pub limits: crate::limits::ClientLimiter,
    /// Mention tokens each member may still have, of both classes.
    mentions: Limiter<PublicKey>,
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
            key: Arc::new(key),
            public,
            free: Mutex::new(HashMap::new()),
            limits: crate::limits::ClientLimiter::new(PER_SECOND, BURST),
            mentions: Limiter::new(MENTIONS_PER_HOUR / 3600.0, MENTIONS_PER_HOUR),
        })
    }

    /// Charges `count` mention tokens to `member`, if they may have them.
    fn charge_mentions(&self, member: &PublicKey, count: u32) -> bool {
        let count = f64::from(count);
        count <= MENTIONS_PER_HOUR
            && self
                .mentions
                .take_amount(member, Instant::now(), count)
                .is_ok()
    }

    /// How many of `count` tokens for `member`, `channel` and `class` in
    /// `period` are free; counts them as given.
    fn take_free(
        &self,
        member: PublicKey,
        (space, channel): (u64, u64),
        class: Class,
        period: u64,
        count: u32,
    ) -> u32 {
        let mut free = self.free.lock().expect("free tokens lock");
        if free.len() > 200_000 {
            free.retain(|_, (p, _)| *p == period);
        }
        let given = free
            .entry((member, space, channel, class))
            .or_insert((period, 0));
        if given.0 != period {
            *given = (period, 0);
        }
        let take = count.min(FREE_PER_PERIOD.saturating_sub(given.1));
        given.1 += take;
        take
    }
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

/// Answers `GetSendTokens` for a signed-in member of the community: each
/// batch evaluated where the member is entitled and its charge, beyond the
/// free tokens, is allowed; empty otherwise.
pub async fn issue(
    app: &App,
    community: &CommunityService,
    session: &Session,
    g: &pb::GetSendTokens,
    now: u64,
) -> Result<pb::SendTokens, Failure> {
    if community.is_conversation() {
        return Err(ApiError::malformed().into());
    }
    let space = community.space();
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
    community.catch_up().await?;
    // Read before judging entitlement: an entry that narrows rights after
    // this read makes these tokens stale, never ones judged before it.
    let rights = community.rights().await;
    let period = token::period(now);
    let mut evaluate = Vec::with_capacity(g.batches.len());
    for (b, &class) in g.batches.iter().zip(&asked) {
        if !entitled(app, community, session, class, b.channel, now).await {
            evaluate.push(None);
            continue;
        }
        let count = b.blinded.len() as u32;
        let charged = count
            - app
                .tokens
                .take_free(session.identity, (space, b.channel), class, period, count);
        let paid = charged == 0
            || match class {
                Class::Upload => {
                    let bytes = u64::from(charged) * token::UPLOAD_TOKEN_BYTES;
                    app.media.charge(&session.identity, bytes).await?
                }
                Class::Mention | Class::MentionAll => {
                    app.tokens.charge_mentions(&session.identity, charged)
                }
                _ => app
                    .delivery
                    .charge_bytes(&session.identity, charged as usize * token::TOKEN_BYTES),
            };
        evaluate.push(paid.then(|| token::info(space, class, b.channel, rights, period)));
    }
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
/// period: `STALE_TOKEN` when rights narrowed since or the period passed,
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
    if payment.rights != community.rights().await || !token::period_open(payment.period, now) {
        return Err(stale().into());
    }
    let info = token::info(
        community.space(),
        class,
        channel,
        payment.rights,
        payment.period,
    );
    let key = tokens.key.clone();
    let valid = tokio::task::spawn_blocking(move || shown.iter().all(|t| key.check(&info, t)))
        .await
        .map_err(|e| ServerError::Corrupt(format!("checking tokens stopped: {e}")))?;
    if !valid {
        return Err(not_paid().into());
    }
    let started = payment.period.saturating_mul(token::PERIOD_SECONDS);
    if payment.period < token::period(now)
        && now % token::PERIOD_SECONDS >= HOUR_BEFORE_SECONDS
        && community.lost_unsaid_since(started).await?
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

/// Forgets spent tokens whose period closed: they can't be spent again.
pub async fn expire(pool: &PgPool, now: u64) -> Result<(), sqlx::Error> {
    let open_from = token::period(now).saturating_sub(1);
    sqlx::query("DELETE FROM spent_tokens WHERE period < $1")
        .bind(i64::try_from(open_from).unwrap_or(i64::MAX))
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
    let community = match app.spaces.community(&app, frame.space).await {
        Ok(Some(community)) => community,
        // Nobody signed in asks: whether a conversation is here isn't told.
        Ok(None) => {
            return answer(to.error(id, &ApiError::malformed(), "sealed outside a community"));
        }
        Err(e) => return answer(to.error(id, &ApiError::failed(&e), &e.to_string())),
    };
    let community = &*community;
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
                    &app.delivery,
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
