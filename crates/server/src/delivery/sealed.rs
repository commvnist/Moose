//! Sealed sending (decision record 0006): members fetch anonymous tokens
//! while signed in (`GetSendTokens`) and spend them on community requests
//! that carry no session (`POST /v1/sealed`), so the server stores a
//! message, an upload or a release knowing only that some entitled member paid for
//! it. The core's tokens module holds the cryptography; this module holds
//! the server's token key, what a member is entitled to, the free batches
//! and charges, and the record of spent tokens.

mod issue;
pub(crate) mod pass;
mod post;
pub(crate) mod spend;

use std::sync::Arc;

use moose_crypto::tokens::{self as token, TokenKey};
use sqlx::PgPool;

use crate::error::ServerError;

pub use issue::{FREE_FETCHES, FREE_PASSES_PER_PERIOD, LINES_PER_PERIOD, MAX_BATCHES, MAX_TOKENS};
pub(crate) use issue::{count_text, issue};
pub use pass::{BYTES as PASS_BYTES, RECENT_SECONDS};
pub use post::{MAX_BODY_BYTES, post};
pub(crate) use spend::{
    Paid, check, check_by_line, check_mentions, not_paid, signed_in_only, stale, uploader_of,
};

/// Sealed requests per client network: 10 a second, 200 at once. Checking
/// a token costs a PRF evaluation each, before anything is known of who
/// sent it.
const PER_SECOND: f64 = 10.0;
const BURST: f64 = 200.0;
/// The same for requests that read, as many people behind one address read
/// far more than they write, and all at once as a server comes back. Each pass
/// has a limit of its own ([`pass`]).
const READS_PER_SECOND: f64 = 200.0;
const READS_BURST: f64 = 4000.0;

/// The server's token key.
pub struct Tokens {
    pool: PgPool,
    key: Arc<TokenKey>,
    public: [u8; 32],
    /// Sealed requests per client network, but for those that read.
    pub limits: crate::limits::ClientLimiter,
    /// Those that read, per client network.
    pub reading: crate::limits::ClientLimiter,
    /// And by the pass they show, known by its hash.
    by_pass: crate::limits::Limiter<Vec<u8>>,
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
            reading: crate::limits::ClientLimiter::new(READS_PER_SECOND, READS_BURST),
            by_pass: crate::limits::Limiter::new(pass::PER_SECOND, pass::BURST),
        })
    }
}

/// Forgets spent tokens and passes whose period closed, which are good for
/// nothing any more, the free ones given in an hour that is over, and who
/// was given places of weeks whose sets are all gone.
pub async fn expire(pool: &PgPool, now: u64) -> Result<(), sqlx::Error> {
    let open_from = token::period(now).saturating_sub(1);
    let open_from = i64::try_from(open_from).unwrap_or(i64::MAX);
    sqlx::query("DELETE FROM spent_tokens WHERE period < $1")
        .bind(open_from)
        .execute(pool)
        .await?;
    pass::expire(pool, open_from).await?;
    let weeks_from = token::week(now).saturating_sub(1);
    sqlx::query("DELETE FROM places_given WHERE week < $1")
        .bind(i64::try_from(weeks_from).unwrap_or(i64::MAX))
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM free_tokens WHERE period < $1")
        .bind(i64::try_from(token::period(now)).unwrap_or(i64::MAX))
        .execute(pool)
        .await?;
    Ok(())
}
