//! Checking the tokens a request shows, and recording them as spent.

use moose_crypto::tokens::{self as token, Class, Token};
use moose_proto::v1::{self as pb, ErrorCode};
use sha2::{Digest, Sha256};

use super::Tokens;
use crate::community::{CommunityService, Failure, MayMention};
use crate::delivery::ended::{self, Ended, Of};
use crate::error::{ApiError, ServerError};

/// How far into an hour apps still spend tokens of the hour before, before
/// they fetch new ones (seconds). Later ones are taken too, for apps whose
/// clocks are slow, unless tokens are to end and can't yet ([`ended`]).
const HOUR_BEFORE_SECONDS: u64 = 5 * 60;

pub(crate) fn stale() -> ApiError {
    ApiError::new(
        ErrorCode::StaleToken,
        "Who may read or send here changed. The app will ask for new tokens and try again.",
    )
}

pub(crate) fn signed_in_only() -> ApiError {
    ApiError::new(
        ErrorCode::SendSignedIn,
        "This is sent signed in here. The app will send it on its connection.",
    )
}

pub(crate) fn not_paid() -> ApiError {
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
    let ended = ended::current(&tokens.pool, Of::Community).await?;
    let newest = (community.rights().await, ended.number);
    if (payment.rights, payment.ended) != newest {
        return Err(stale().into());
    }
    let info = token::info(community.space(), class, channel, newest, payment.period);
    good(tokens, payment, shown, (class, info), ended, now).await
}

/// As [`check`], for tokens of a class that is an account's
/// ([`Class::by_line`]): they end with the lines.
pub(crate) async fn check_by_line(
    tokens: &Tokens,
    payment: Option<&pb::TokenPayment>,
    class: Class,
    count: usize,
    now: u64,
) -> Result<Paid, Failure> {
    let Some(payment) = payment else {
        return Err(ApiError::malformed().into());
    };
    let shown = shown(payment, count).ok_or_else(ApiError::malformed)?;
    let ended = ended::current(&tokens.pool, Of::Lines).await?;
    if (payment.rights, payment.ended) != (0, ended.number) {
        return Err(stale().into());
    }
    let info = token::info_by_line(class, ended.number, payment.period);
    good(tokens, payment, shown, (class, info), ended, now).await
}

/// Whether `shown`, those of `payment`, were issued for `info` in a period that
/// is open, where tokens like them `ended` last as that says.
async fn good(
    tokens: &Tokens,
    payment: &pb::TokenPayment,
    shown: Vec<Token>,
    (class, info): (Class, Vec<u8>),
    ended: Ended,
    now: u64,
) -> Result<Paid, Failure> {
    if !token::period_open(payment.period, now) {
        return Err(stale().into());
    }
    let shown = shown.into_iter().map(|t| (info.clone(), t)).collect();
    if !tokens.issued(shown).await? {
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

impl Tokens {
    /// Whether each token was issued here for what stands beside it.
    pub(crate) async fn issued(&self, shown: Vec<(Vec<u8>, Token)>) -> Result<bool, ServerError> {
        let key = self.key.clone();
        tokio::task::spawn_blocking(move || shown.iter().all(|(info, t)| key.check(info, t)))
            .await
            .map_err(|e| ServerError::Corrupt(format!("checking tokens stopped: {e}")))
    }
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

    /// Whether the first of `payment`'s tokens was spent: what it paid for is
    /// done, and this is a retry of it.
    pub(crate) async fn done(
        pool: &sqlx::PgPool,
        payment: &pb::TokenPayment,
    ) -> Result<bool, sqlx::Error> {
        let Some(first) = payment.tokens.first() else {
            return Ok(false);
        };
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM spent_tokens WHERE hash = $1)")
            .bind(Sha256::digest(&first.input).to_vec())
            .fetch_one(pool)
            .await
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
