//! Each account's chain of signed steps, as this server holds it, and the
//! device sign-in that goes by it. The newest chain is here, for members and
//! everybody else; a log may be behind. Every step comes in through [`take`],
//! whoever brings it and by whatever way: a request, a sign-in, a log entry,
//! or a device that gives back what a restore lost.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use moose_crypto::keys::PublicKey;
use moose_identity::account::verify_sign_in;
use moose_identity::address::Host;
use moose_identity::chain::{
    AccountState, CLOCK_SLACK, MAX_STEPS, Offer, StepError, StepHash, WayKind, step_hash,
};
use moose_proto::Message;
use moose_proto::v1::{self as pb, ErrorCode, Signed};
use sqlx::{PgConnection, PgPool};

use super::{notices, renew, sessions};
use crate::community::CommunityService;
use crate::delivery::ended::{self, By, Of};
use crate::error::{ApiError, ServerError};
use crate::events::Events;
use crate::{App, db, push, told};

/// How long the chain of someone without an account here, whom no space here
/// lists, is kept after it last changed or signed in: a bot's that was
/// removed, mostly.
const UNLISTED_DAYS: i32 = 90;
/// How long after this server was put back to a backup it takes steps with
/// dates from before: devices come back at any time, and give back what it
/// lost.
pub(crate) const COLLECTS_DAYS: i32 = 30;
/// How far back a new recovery key that the password brings may be dated by
/// the account's own devices alone: by so much they could cut its wait short.
const SHORTENS: u64 = 24 * 60 * 60;
/// Steps of one account a day that no way approved.
const FREE_STEPS: usize = 20;

// -- What is stored ---------------------------------------------------------

/// Chains read lately, by the hash of their newest step, which names all
/// before it. So a chain is checked once, and not at each request.
#[derive(Default)]
struct Read {
    chains: HashMap<StepHash, Arc<AccountState>>,
    steps: usize,
}

/// Steps held in [`Read`] at most, some 30 MB. Past it, it starts anew.
const MOST_READ: usize = 50_000;

static READ: LazyLock<Mutex<Read>> = LazyLock::new(Default::default);

fn remember(chain: &Arc<AccountState>) {
    let mut read = READ.lock().expect("chains read");
    let steps = chain.steps().len();
    if read.steps + steps > MOST_READ {
        *read = Read::default();
    }
    if read.chains.insert(*chain.head(), chain.clone()).is_none() {
        read.steps += steps;
    }
}

/// The chain of `account`, if this server holds one.
pub(crate) async fn of(
    conn: &mut PgConnection,
    account: &PublicKey,
) -> Result<Option<Arc<AccountState>>, ServerError> {
    let newest: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT signed FROM account_steps WHERE account = $1 ORDER BY number DESC LIMIT 1",
    )
    .bind(account.as_bytes().as_slice())
    .fetch_optional(&mut *conn)
    .await?;
    let Some(newest) = newest else {
        return Ok(None);
    };
    let corrupt = |e: String| ServerError::Corrupt(format!("the stored steps of an account: {e}"));
    let head = Signed::decode(newest.as_slice()).map_err(|e| corrupt(e.to_string()))?;
    let held = {
        let read = READ.lock().expect("chains read");
        read.chains.get(&step_hash(&head.body)).cloned()
    };
    if let Some(held) = held.filter(|chain| chain.account() == account) {
        return Ok(Some(held));
    }
    let stored: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT signed FROM account_steps WHERE account = $1 ORDER BY number")
            .bind(account.as_bytes().as_slice())
            .fetch_all(conn)
            .await?;
    let steps = stored
        .iter()
        .map(|step| Signed::decode(step.as_slice()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| corrupt(e.to_string()))?;
    let chain = AccountState::replay(&steps).map_err(|e| corrupt(e.to_string()))?;
    if chain.account() != account {
        return Err(corrupt("they are another's".into()));
    }
    let chain = Arc::new(chain);
    remember(&chain);
    Ok(Some(chain))
}

/// As [`of`], of a pool.
pub(crate) async fn held(
    pool: &PgPool,
    account: &PublicKey,
) -> Result<Option<Arc<AccountState>>, ServerError> {
    of(&mut *pool.acquire().await?, account).await
}

/// The chain of the account here named `name`, which every account has.
pub(crate) async fn named(
    conn: &mut PgConnection,
    name: &str,
) -> Result<Arc<AccountState>, ServerError> {
    let account: Vec<u8> =
        sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
            .bind(name)
            .fetch_one(&mut *conn)
            .await?;
    let account =
        PublicKey::from_bytes(&account).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    of(conn, &account)
        .await?
        .ok_or_else(|| ServerError::Corrupt("an account without steps".into()))
}

/// Whether `account` lists `device`, by the newest chain this server holds.
pub(crate) async fn lists_device(
    pool: &PgPool,
    account: &PublicKey,
    device: &PublicKey,
) -> Result<bool, ServerError> {
    let chain = held(pool, account).await?;
    Ok(chain.is_some_and(|chain| chain.device(device).is_some()))
}

/// Whether an account here has this id.
pub(crate) async fn holds_account(
    db: impl sqlx::PgExecutor<'_>,
    account: &PublicKey,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = $1)")
        .bind(account.as_bytes().as_slice())
        .fetch_one(db)
        .await
}

// -- Steps that come in ---------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error("{0:?}")]
    Api(ApiError),
    #[error(transparent)]
    Server(#[from] ServerError),
}

impl From<sqlx::Error> for LoginError {
    fn from(e: sqlx::Error) -> Self {
        LoginError::Server(e.into())
    }
}

/// What steps that came in are to what this server held.
#[derive(Debug)]
pub(crate) enum Taken {
    /// Nothing new.
    Known(Arc<AccountState>),
    /// Stored, in the transaction that [`take`] was given.
    New(Changed),
    /// The chain goes another way than the one held here, which stays.
    Parted(Arc<AccountState>),
}

impl Taken {
    /// The chain this server holds now.
    pub(crate) fn chain(&self) -> &Arc<AccountState> {
        match self {
            Self::Known(chain) | Self::Parted(chain) => chain,
            Self::New(changed) => &changed.chain,
        }
    }
}

/// A change of a chain, and who is to hear of it once it is stored.
#[derive(Debug)]
#[must_use]
pub(crate) struct Changed {
    pub(crate) chain: Arc<AccountState>,
    /// How many of its steps were here before.
    common: usize,
    /// The devices that left.
    off: Vec<PublicKey>,
    /// Where it is an account here: what to tell its other devices.
    notice: Option<(String, push::Kind, PublicKey)>,
}

/// Takes `given`, steps of an account's chain, into what this server holds,
/// in the transaction `tx`. Of an account it holds nothing of, `known` is what
/// a log here says. What follows from them is done with them: a device that
/// left loses its sign-in and all that waits for it here.
///
/// A step has the date of its making, give or take [`CLOCK_SLACK`]. Dated
/// ahead, it would have a recovery key that waits count at once, and would
/// keep every honest step out after it. Dated back, somebody with a recovery
/// key that counts no more would sign as if it did, and a new one that the
/// password brings would have waited already. So steps from before are
/// taken only for [`COLLECTS_DAYS`] after a restore, where they go on from
/// the chain held or take its place by a renewal; and one that gains by its
/// date only where the restore can have lost it and it is `backed`: somebody
/// other than the account brings it, whose word counts (`Community` log
/// entries go by the same).
/// A bot that wasn't here before has nothing that hangs on a date.
pub(crate) async fn take(
    tx: &mut PgConnection,
    given: &pb::Account,
    known: Option<&AccountState>,
    backed: bool,
    now: u64,
) -> Result<Taken, LoginError> {
    let account = PublicKey::from_bytes(&given.account).map_err(|_| malformed())?;
    if given.steps.is_empty() || given.steps.len() > MAX_STEPS {
        return Err(malformed());
    }
    // The account's row before its chain's, as everywhere.
    let name: Option<String> =
        sqlx::query_scalar("SELECT name FROM home_accounts WHERE identity_key = $1 FOR UPDATE")
            .bind(account.as_bytes().as_slice())
            .fetch_optional(&mut *tx)
            .await?;
    sqlx::query("INSERT INTO account_chains (account) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(account.as_bytes().as_slice())
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT 1 FROM account_chains WHERE account = $1 FOR UPDATE")
        .bind(account.as_bytes().as_slice())
        .execute(&mut *tx)
        .await?;
    let held = of(&mut *tx, &account).await?;
    let stored = held.as_ref().map_or(0, |chain| chain.steps().len());
    let before = held.or_else(|| known.cloned().map(Arc::new));
    let after = match &before {
        None => {
            let chain = AccountState::replay(&given.steps).map_err(|e| wrong(&e))?;
            if *chain.account() != account {
                return Err(malformed());
            }
            chain
        }
        Some(before) => match before.offer(&given.steps).map_err(|e| wrong(&e))? {
            Offer::Known if stored == 0 => AccountState::clone(before),
            Offer::Known => return Ok(Taken::Known(before.clone())),
            Offer::Parted => return Ok(Taken::Parted(before.clone())),
            Offer::Newer(after) | Offer::Replaces(after) => after,
        },
    };
    let common = before.as_ref().map_or(0, |before| common(before, &after));
    if after.ahead_of(now) {
        return Err(refused(crate::community::CLOCK_MAY_BE_WRONG));
    }
    let given_back = dated_back(&after, common, now)?;
    if given_back && !(before.is_none() && after.is_bot()) {
        let Some(lost) = db::lost_within(&mut *tx, COLLECTS_DAYS).await? else {
            return Err(refused(crate::community::CLOCK_MAY_BE_WRONG));
        };
        let hanging = hang_on_dates(&after, common, now)?;
        if !hanging.iter().all(|at| backed && lost.has(*at)) {
            return Err(refused(
                "This change of a recovery key, or by an old one, is from before. Somebody else who knows of it has to confirm it: try again once another member has opened the app.",
            ));
        }
    }
    if !given_back {
        check_pace(&after, common, now)?;
    }
    let after = Arc::new(after);
    store(&mut *tx, &after, common.min(stored)).await?;
    remember(&after);

    let off: Vec<PublicKey> = before
        .iter()
        .flat_map(|b| b.devices().keys())
        .copied()
        .collect();
    let off = off.into_iter().filter(|d| after.device(d).is_none());
    let off: Vec<PublicKey> = off.collect();
    let renewed = before
        .as_ref()
        .is_some_and(|b| b.secrets() != after.secrets());
    // Only an account here has passes that could go on.
    if name.is_some() && (renewed || !off.is_empty()) {
        let by = match renewed {
            true => By::Renewed(&account),
            false => By::Member(&account),
        };
        ended::raise(&mut *tx, Of::Lines, by).await?;
    }
    if let Some(name) = name.as_ref().filter(|_| renewed) {
        sessions::end_tickets(&mut *tx, name).await?;
    }
    if renewed {
        ended::raise(&mut *tx, Of::Community, By::Member(&account)).await?;
    }
    let mut changed = Changed {
        off,
        chain: after,
        common,
        notice: None,
    };
    if let Some(name) = name {
        renew::forget_devices(&mut *tx, &name, &changed.off).await?;
        notices::forget_from(&mut *tx, &name, common).await?;
        // What was done long ago is given back, and was told then.
        if !given_back {
            changed.notice = notices::note_steps(&mut *tx, &name, &changed.chain, common)
                .await?
                .map(|(kind, by)| (name, kind, by));
        }
    } else {
        renew::forget_keys(&mut *tx, &changed.off).await?;
    }
    Ok(Taken::New(changed))
}

/// How many steps both begin with.
fn common(one: &AccountState, other: &AccountState) -> usize {
    let same = one.steps().iter().zip(other.steps());
    same.take_while(|(a, b)| a.body == b.body).count()
}

fn step(signed: &Signed) -> Result<pb::AccountStep, LoginError> {
    pb::AccountStep::decode(signed.body.as_slice()).map_err(|_| malformed())
}

/// Whether a step of `chain` after the first `common` is dated longer ago
/// than clocks differ.
fn dated_back(chain: &AccountState, common: usize, now: u64) -> Result<bool, LoginError> {
    // Dates never go back within a chain.
    let first = chain.steps().get(common).map(|s| step(s)).transpose()?;
    Ok(first.is_some_and(|first| first.made_at.saturating_add(CLOCK_SLACK) < now))
}

/// The dates of those of these steps that gain by them: approved by a recovery
/// key that counted then and wouldn't now, or bringing one that has to wait to
/// an account that is here.
fn hang_on_dates(chain: &AccountState, common: usize, now: u64) -> Result<Vec<u64>, LoginError> {
    let from = common.max(1);
    let steps = chain.signed();
    let Some(first) = steps.get(..from) else {
        return Ok(vec![]);
    };
    let mut hanging = vec![];
    let mut before = AccountState::replay(first).map_err(|e| wrong(&e))?;
    for signed in &steps[from..] {
        let step = step(signed)?;
        if let Ok(approver) = PublicKey::from_bytes(&step.approver) {
            let way = |at| before.which_way(&approver, at);
            let gains = match way(step.made_at) {
                Some(WayKind::Recovery) => way(now.max(step.made_at)).is_none(),
                Some(WayKind::Password) => {
                    common > 0
                        && step.recovery.is_some()
                        && step.made_at.saturating_add(SHORTENS) < now
                }
                None => false,
            };
            if gains {
                hanging.push(step.made_at);
            }
        }
        before = before.apply(signed).map_err(|e| wrong(&e))?;
    }
    Ok(hanging)
}

/// Refuses more than [`FREE_STEPS`] steps a day that no way approved, so
/// that a stolen device doesn't use the chain up.
fn check_pace(chain: &AccountState, common: usize, now: u64) -> Result<(), LoginError> {
    let day = now.saturating_sub(24 * 60 * 60);
    let (mut free, mut new) = (0, false);
    for (number, signed) in chain.steps().iter().enumerate().skip(1) {
        if signed.second.is_empty() && step(signed)?.made_at > day {
            free += 1;
            new |= number >= common;
        }
    }
    if new && free > FREE_STEPS {
        return Err(LoginError::Api(ApiError::new(
            ErrorCode::RateLimited,
            "Your devices changed too often today. Try again tomorrow, or use your password.",
        )));
    }
    Ok(())
}

/// Stores `chain` where the first `same` of its steps are stored already.
async fn store(
    tx: &mut PgConnection,
    chain: &AccountState,
    same: usize,
) -> Result<(), sqlx::Error> {
    let account = chain.account().as_bytes().as_slice();
    sqlx::query("DELETE FROM account_steps WHERE account = $1 AND number >= $2")
        .bind(account)
        .bind(same as i32)
        .execute(&mut *tx)
        .await?;
    let steps: Vec<Vec<u8>> = (chain.steps().iter().skip(same))
        .map(|step| step.encode_to_vec())
        .collect();
    sqlx::query(
        "INSERT INTO account_steps (account, number, signed)
         SELECT $1, $2 + nth - 1, signed
         FROM unnest($3::bytea[]) WITH ORDINALITY AS step (signed, nth)",
    )
    .bind(account)
    .bind(same as i64)
    .bind(steps)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE account_chains SET seen_at = now() WHERE account = $1")
        .bind(account)
        .execute(tx)
        .await?;
    Ok(())
}

impl Changed {
    /// Closes the connections of the devices that left. Called once it is
    /// stored.
    pub(crate) fn close(&self, events: &Events) {
        events.devices_revoked(*self.chain.account(), self.off.clone());
    }

    /// The new steps, as they are told.
    pub(crate) fn event(&self) -> pb::event::Event {
        pb::event::Event::AccountSteps(self.chain.to_proto(self.common))
    }

    /// Tells whoever is to hear of it: the account's devices, and everybody
    /// who shares a space with them.
    pub(crate) async fn tell(&self, app: &App) {
        self.close(&app.events);
        super::account_changed(app, *self.chain.account());
        if let Some((name, kind, by)) = &self.notice {
            let by = by.as_bytes().as_slice();
            app.push.wake_account_but(&app.pool, name, *kind, by).await;
        }
        crate::gateway::announce_where_member(app, *self.chain.account(), self.event()).await;
    }
}

/// Commits `tx`, and has those told of `changed` once it is stored.
pub(crate) async fn commit(
    app: &App,
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    changed: Changed,
) -> Result<(), sqlx::Error> {
    let owner = app.owned();
    told::commit_and_tell(&app.pool, tx, async move {
        if let Some(app) = owner {
            changed.tell(&app).await;
        }
    })
    .await
}

fn malformed() -> LoginError {
    LoginError::Api(ApiError::malformed())
}

fn refused(message: &str) -> LoginError {
    LoginError::Api(ApiError::new(ErrorCode::EntryRefused, message))
}

/// What whoever brought steps hears that don't hold.
pub(crate) fn wrong(e: &StepError) -> LoginError {
    LoginError::Api(match e {
        // They begin after what is held here, or before there was anything.
        StepError::Order => ApiError::new(
            ErrorCode::StaleHead,
            "Your account changed on another device. The app will apply this change again.",
        ),
        StepError::NeedsWay | StepError::NeedsRenewal | StepError::UnknownWay => ApiError::new(
            ErrorCode::NotPermitted,
            "Only your password or your recovery key takes another device off your account, or changes them. Do it in Settings › Privacy and security.",
        ),
        StepError::UnknownDevice => ApiError::new(
            ErrorCode::NotPermitted,
            "This device isn't on your account any more. Sign in again on it.",
        ),
        StepError::UsedBefore => ApiError::new(
            ErrorCode::NotPermitted,
            "A device that left your account can't come back as it was. Sign in again on it.",
        ),
        StepError::TooManyDevices => ApiError::new(
            ErrorCode::EntryRefused,
            "Your account has as many devices as it can hold. Take one off first.",
        ),
        StepError::TooLong => ApiError::new(
            ErrorCode::EntryRefused,
            "Your account has changed as often as an account can, or this change is too long.",
        ),
        StepError::Waits => ApiError::new(
            ErrorCode::EntryRefused,
            "A new recovery key waits already. Use the recovery key you have, or take off the device that brought the other one.",
        ),
        StepError::Signature(_) => ApiError::new(
            ErrorCode::BadSignature,
            "This change of your account could not be verified.",
        ),
        _ => ApiError::malformed(),
    })
}

/// Takes steps that somebody signed in here hands in, of their own account or
/// of another's, which the server may have lost (`GiveSteps`). Answers with
/// the steps of the chain held here that the giver lacks.
pub(crate) async fn give(
    app: &App,
    giver: &PublicKey,
    given: &pb::Account,
    now: u64,
) -> Result<pb::Account, LoginError> {
    let account = PublicKey::from_bytes(&given.account).map_err(|_| malformed())?;
    let here = app.community.is_bot(&account).await || holds_account(&app.pool, &account).await?;
    if !here {
        return Err(LoginError::Api(ApiError::new(
            ErrorCode::NotFound,
            "That account isn't on this server.",
        )));
    }
    let known = app.community.account_of(&account).await;
    let backed = giver != &account && app.community.backs(giver, &account).await;
    let mut tx = app.pool.begin().await?;
    let taken = take(&mut tx, given, known.as_deref(), backed, now).await?;
    let theirs = given.steps.iter().map(|step| step_hash(&step.body));
    let theirs: HashSet<StepHash> = theirs.collect();
    let chain = taken.chain().clone();
    let has = chain
        .steps()
        .iter()
        .rposition(|step| theirs.contains(&step_hash(&step.body)));
    if let Taken::New(changed) = taken {
        commit(app, tx, changed).await?;
    }
    Ok(chain.to_proto(has.map_or(0, |last| last + 1)))
}

// -- A device signs in -----------------------------------------------------------

/// A device that proved it holds a key its account lists.
#[derive(Clone, Debug)]
pub struct Session {
    pub identity: PublicKey,
    pub device: PublicKey,
    /// The door its own connection came through, where one is known.
    pub way: Option<crate::doors::Door>,
}

fn bad_signature() -> ApiError {
    ApiError::new(
        ErrorCode::BadSignature,
        "This device's sign-in could not be verified. Sign in again on this device.",
    )
}

/// The account and the device `auth` signs in with, if that device signed
/// `nonce` as this server's challenge. Whether it is the account's is for the
/// chain to say.
pub(crate) fn read_login(
    server_name: &str,
    nonce: &[u8],
    auth: &pb::Auth,
) -> Result<(PublicKey, PublicKey), ApiError> {
    use moose_crypto::keys::Purpose;
    let key = |bytes: &[u8]| PublicKey::from_bytes(bytes).map_err(|_| ApiError::malformed());
    let (account, device) = (key(&auth.account)?, key(&auth.device_key)?);
    let signed = auth
        .challenge_signature
        .as_ref()
        .ok_or(ApiError::malformed())?;
    let body = device
        .verify(Purpose::LoginChallenge, signed)
        .map_err(|_| bad_signature())?;
    let challenge = pb::LoginChallenge::decode(body).map_err(|_| ApiError::malformed())?;
    if challenge.nonce != nonce || challenge.server_name != server_name {
        return Err(bad_signature());
    }
    Ok((account, device))
}

/// What someone hears who signs in without an account here.
const NO_ACCOUNT: &str = "You have no account on this server. Make one here first.";

/// Checks a login: the account is here or is a bot's that this server's
/// community names, the device signed this server's challenge, and the newest
/// chain this server knows lists it, after the steps that came with it.
///
/// Whoever is in a log here without an account, as after a restore, is no
/// exception.
pub async fn login(
    app: &App,
    nonce: &[u8],
    auth: &pb::Auth,
) -> Result<(Session, Arc<AccountState>), LoginError> {
    let here = app.config.domain.to_string();
    let (account, device) = read_login(&here, nonce, auth).map_err(LoginError::Api)?;
    // Before anything is stored.
    if let Some(why) = crate::operator::shut_out(&app.pool, &account).await? {
        return Err(LoginError::Api(why));
    }
    let bot = app.community.is_bot(&account).await;
    if !bot && !holds_account(&app.pool, &account).await? {
        return Err(LoginError::Api(ApiError::new(
            ErrorCode::NotAuthenticated,
            NO_ACCOUNT,
        )));
    }
    let chain = match auth.steps.is_empty() {
        true => held(&app.pool, &account).await?,
        false => {
            let given = pb::Account {
                account: account.to_vec(),
                steps: auth.steps.clone(),
            };
            let known = app.community.account_of(&account).await;
            let mut tx = app.pool.begin().await?;
            let now = crate::gateway::now_seconds();
            let taken = take(&mut tx, &given, known.as_deref(), false, now).await?;
            let chain = taken.chain().clone();
            if let Taken::New(changed) = taken {
                commit(app, tx, changed).await?;
            }
            Some(chain)
        }
    };
    let chain = match chain {
        Some(chain) => Some(chain),
        // Kept for a bot by the community's log alone.
        None => app.community.account_of(&account).await,
    };
    let listed = |chain: &Arc<AccountState>| chain.device(&device).is_some();
    let chain = match chain {
        Some(chain) if listed(&chain) => chain,
        chain => {
            return Err(LoginError::Api(ApiError {
                account: chain.map(|chain| Box::new(chain.to_proto(0))),
                ..ApiError::new(
                    ErrorCode::DeviceRevoked,
                    "This device isn't on your account. Sign in again to add it back.",
                )
            }));
        }
    };
    // Seen today, for [`expire`].
    sqlx::query(
        "UPDATE account_chains SET seen_at = now()
         WHERE account = $1 AND seen_at < now() - interval '1 day'",
    )
    .bind(account.as_bytes().as_slice())
    .execute(&app.pool)
    .await?;
    let session = Session {
        identity: account,
        device,
        way: None,
    };
    Ok((session, chain))
}

/// Checks a device's signature for a sign-in to its account over HTTPS, and
/// that the account lists it.
pub(crate) fn signed_by(
    chain: &AccountState,
    device: &PublicKey,
    signature: &[u8],
    here: &Host,
    challenge: &[u8; 32],
) -> bool {
    chain.device(device).is_some()
        && verify_sign_in(device, signature, here, chain.account(), challenge).is_ok()
}

// -- Upkeep ------------------------------------------------------------------------

/// Deletes the chains of people not seen for [`UNLISTED_DAYS`] days who have
/// no account here and are in none of `spaces`.
pub async fn expire(pool: &PgPool, spaces: &[&CommunityService]) -> Result<(), sqlx::Error> {
    const OLD: &str = "seen_at < now() - make_interval(days => $1)
        AND NOT EXISTS (SELECT 1 FROM home_accounts a WHERE a.identity_key = account_chains.account)";
    let old: Vec<Vec<u8>> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT account FROM account_chains WHERE {OLD}"
    )))
    .bind(UNLISTED_DAYS)
    .fetch_all(pool)
    .await?;
    let mut old: HashSet<Vec<u8>> = old.into_iter().collect();
    for space in spaces {
        if old.is_empty() {
            return Ok(());
        }
        space
            .inspect(|c| {
                for member in c.members.keys() {
                    old.remove(member.as_bytes().as_slice());
                }
            })
            .await;
    }
    // Someone who signed in or made an account since is kept.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM account_chains WHERE {OLD} AND account = ANY($2)"
    )))
    .bind(UNLISTED_DAYS)
    .bind(old.into_iter().collect::<Vec<_>>())
    .execute(pool)
    .await
    .map(|_| ())
}

/// Records that `member`'s app connected through this server's door.
pub(crate) async fn set_door_known(
    db: impl sqlx::PgExecutor<'_>,
    member: &[u8],
    door: Option<Vec<u8>>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE account_chains SET door_known = $2
         WHERE account = $1 AND door_known IS DISTINCT FROM $2",
    )
    .bind(member)
    .bind(door)
    .execute(db)
    .await?;
    Ok(())
}

/// Marks the chain of a deleted account, which stays as anyone's until no
/// space here lists them.
pub(crate) async fn mark_erased(tx: &mut PgConnection, account: &[u8]) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE account_chains SET seen_at = '-infinity' WHERE account = $1")
        .bind(account)
        .execute(tx)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests;
