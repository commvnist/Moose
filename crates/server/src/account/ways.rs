//! The ways into an account besides its devices: the password (OPAQUE) and
//! the recovery key. The server never learns a secret that opens the vault, as
//! OPAQUE's export key stays on the device. A way gives a ticket
//! ([`super::sessions`]), and a device's step does the rest.

use moose_identity::chain::{AccountState, WayKind};
use moose_identity::ways::WayOrder;

use super::*;
use crate::limits::{Charge, Limiter};

type HmacSha256 = Hmac<Sha256>;

/// Wrong passwords one account name takes an hour from all sites
/// together: far past what its owner mistypes, while bounding guesses
/// spread over many networks to 100 an hour. Past it, only the places the
/// account signed in from before may go on.
pub const WRONG_PASSWORDS_PER_NAME: f64 = 100.0;
/// Of those, how many from one site: a fifth, so that no one site, nor any
/// four, uses up what the owner's own sign-in needs.
const WRONG_PASSWORDS_PER_SITE: f64 = 20.0;
/// Places an account is remembered to have signed in from, the latest:
/// what a person uses, while guesses past `WRONG_PASSWORDS_PER_NAME` stay
/// within these many sites' shares.
const PLACES_KEPT: i64 = 10;
/// How long one is remembered after its last sign-in or renewal there. A
/// device that comes back by its key needs none, however long it was away:
/// only whoever types the password does, while others guess at it. So it is
/// kept no longer than before, as it says where somebody was.
const PLACE_DAYS: i32 = 100;

/// Failed password sign-ins. A site is `community::site`: an IPv6 /56, else
/// the IPv4 address.
pub(super) struct WrongPasswords {
    /// Per account name and site, 10 a minute. Keyed by site too, so a few
    /// failures elsewhere never lock the owner out.
    by_site: Limiter<(String, String)>,
    /// The same, `WRONG_PASSWORDS_PER_SITE` an hour, so that one site
    /// guessing steadily leaves most of what the name takes to others, its
    /// owner's among them.
    by_site_hourly: Limiter<(String, String)>,
    /// Per account name from anywhere: `WRONG_PASSWORDS_PER_NAME` an hour,
    /// far past an owner's own mistakes, so guesses spread over many sites
    /// stay bounded.
    by_name: Limiter<String>,
}

/// One attempt charged to each limit, given back unless kept.
struct WrongPassword<'a> {
    by_site: [Charge<'a, (String, String)>; 2],
    /// Seconds to wait where the name's share is used up, which holds back
    /// all but the places its owner signed in from before.
    by_name: Result<Charge<'a, String>, u64>,
}

impl WrongPasswords {
    pub(super) fn new() -> Self {
        let hourly = |wrong: f64| (wrong / 3600.0, wrong);
        let (site, site_burst) = hourly(WRONG_PASSWORDS_PER_SITE);
        let (name, name_burst) = hourly(WRONG_PASSWORDS_PER_NAME);
        Self {
            by_site: Limiter::new(10.0 / 60.0, 10.0),
            by_site_hourly: Limiter::new(site, site_burst),
            by_name: Limiter::new(name, name_burst),
        }
    }

    /// The site's limits first: a site refused by its own takes nothing
    /// from the name's.
    fn charge(&self, name: &str, ip: IpAddr, now: Instant) -> Result<WrongPassword<'_>, u64> {
        let key = (name.to_owned(), community::site(ip));
        Ok(WrongPassword {
            by_site: [
                self.by_site.charge(&key, now)?,
                self.by_site_hourly.charge(&key, now)?,
            ],
            by_name: self.by_name.charge(&key.0, now),
        })
    }
}

impl WrongPassword<'_> {
    fn keep(self) {
        for site in self.by_site {
            site.keep();
        }
        if let Ok(name) = self.by_name {
            name.keep();
        }
    }
}

#[derive(Deserialize, Serialize, Debug)]
pub struct OpaqueStarted {
    pub ceremony: String,
    pub response: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasswordLoginStart {
    pub name: String,
    pub request: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasswordLoginFinish {
    pub ceremony: String,
    pub finalization: String,
}

/// What a way gives: for ten minutes, the right to read the vault's wraps and
/// to send one step.
#[derive(Deserialize, Serialize, Debug)]
pub struct Ticket {
    pub ticket: String,
    pub name: String,
    /// The account's id, unpadded base64url.
    pub account: String,
}

/// Starts a password sign-in. An unknown name gets a response that looks
/// like a real one, so the reply does not reveal which names exist.
pub async fn password_login_start(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasswordLoginStart>,
) -> Result<Json<OpaqueStarted>, Failure> {
    limit(&app, peer, &headers)?;
    let name = check_name(&body.name)?;
    let request = CredentialRequest::<Suite>::deserialize(&decode_b64(&body.request)?)
        .map_err(|_| Failure::malformed())?;
    let record: Option<Option<Vec<u8>>> =
        sqlx::query_scalar("SELECT opaque_record FROM home_accounts WHERE name = $1")
            .bind(&name)
            .fetch_optional(&app.pool)
            .await?;
    let record = record.flatten();
    // The sign-in finishes only while this record is the account's: a key
    // change in between makes it refuse.
    let record_hash = Sha256::digest(record.as_deref().unwrap_or_default());
    let password_file = match record {
        Some(bytes) => Some(
            ServerRegistration::<Suite>::deserialize(&bytes)
                .map_err(|e| ServerError::Corrupt(format!("OPAQUE record: {e}")))?,
        ),
        None => None,
    };
    let started = ServerLogin::start(
        &mut rand_core::OsRng,
        &app.accounts.opaque,
        password_file,
        request,
        name.as_bytes(),
        ServerLoginParameters::default(),
    )
    .map_err(|_| Failure::malformed())?;
    let mut state = record_hash.to_vec();
    state.extend_from_slice(&started.state.serialize());
    let ceremony = put_ceremony(&app.pool, "password-login", Some(&name), &state).await?;
    Ok(Json(OpaqueStarted {
        ceremony,
        response: B64.encode(started.message.serialize()),
    }))
}

pub async fn password_login_finish(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasswordLoginFinish>,
) -> Result<Json<Ticket>, Failure> {
    let (name, state) = take_ceremony(&app.pool, "password-login", &body.ceremony).await?;
    let name =
        name.ok_or_else(|| ServerError::Corrupt("password ceremony without a name".into()))?;
    let finished = password_finish(&app, &name, &state, &body.finalization);
    let ticket = limit_guesses(&app, peer, &headers, &name, finished).await?;
    remember_place(&app, peer, &headers, &name).await;
    Ok(ticket)
}

/// The place `ip` is for the account `name`, as it is stored: its site, so
/// hashed with the name and a secret of this server that a row names no
/// address, nor shows that two accounts signed in from one place; and hashed
/// again with a key that isn't in the database (places.rs).
pub(super) fn place(app: &App, name: &str, ip: IpAddr) -> Vec<u8> {
    network_hash(app, name, &community::site(ip))
}

/// `network` as it is kept for the account `name`, for no copy of the
/// database to tell.
pub(crate) fn network_hash(app: &App, name: &str, network: &str) -> Vec<u8> {
    let key = app.server.secret(b"sign-in places");
    let mut mac = HmacSha256::new_from_slice(&key).expect("any key length");
    mac.update(name.as_bytes());
    // Ends the name, which can't hold it.
    mac.update(&[0]);
    mac.update(network.as_bytes());
    app.places.sealed(&mac.finalize().into_bytes())
}

/// Notes where `name` just signed in from. The sign-in stands without it, so
/// a failure is only logged.
pub(super) async fn remember_place(app: &App, peer: SocketAddr, headers: &HeaderMap, name: &str) {
    let ip = client_ip(app.config.behind_proxy, peer, headers);
    let place = place(app, name, ip);
    let noted = async {
        sqlx::query(
            "INSERT INTO sign_in_places (name, place, last_at, sealed)
             VALUES ($1, $2, date_trunc('day', now(), 'UTC'), true)
             ON CONFLICT (name, place) DO UPDATE SET last_at = EXCLUDED.last_at",
        )
        .bind(name)
        .bind(&place)
        .execute(&app.pool)
        .await?;
        // This one stays, whichever others are of the same day.
        sqlx::query(
            "DELETE FROM sign_in_places WHERE name = $1 AND place IN (
                 SELECT place FROM sign_in_places WHERE name = $1
                 ORDER BY place = $3 DESC, last_at DESC OFFSET $2)",
        )
        .bind(name)
        .bind(PLACES_KEPT)
        .bind(&place)
        .execute(&app.pool)
        .await
    };
    if let Err(e) = noted.await {
        tracing::warn!(error = %e, "where an account signed in from wasn't noted");
    }
}

/// Runs `attempt`, which checks a password of `name`, within the limits on
/// wrong ones. Once the name's share is used up, only the places it signed
/// in from before may go on, each within its site's share. A wrong password
/// there is answered and charged as any place is then, so that nobody
/// learns from an answer which places those are, nor which names have any.
async fn limit_guesses<T>(
    app: &App,
    peer: SocketAddr,
    headers: &HeaderMap,
    name: &str,
    attempt: impl Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    // Wrong passwords on one name are limited per site and in all;
    // starts aren't, since anyone may start a sign-in for any name. Each
    // finish is charged before it runs, so finishes sent together can't
    // all pass, and is given back unless it fails.
    let ip = client_ip(app.config.behind_proxy, peer, headers);
    let wrong = app
        .accounts
        .wrong
        .charge(name, ip, Instant::now())
        .map_err(Failure::limited)?;
    let used_up = wrong.by_name.as_ref().err().copied();
    if let Some(wait) = used_up {
        let before: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sign_in_places WHERE name = $1 AND place = $2)",
        )
        .bind(name)
        .bind(place(app, name, ip))
        .fetch_one(&app.pool)
        .await?;
        if !before {
            wrong.keep();
            return Err(Failure::limited(wait));
        }
    }
    let finished = attempt.await;
    if let Err(e) = &finished
        && matches!(e.status, StatusCode::UNAUTHORIZED | StatusCode::BAD_REQUEST)
    {
        wrong.keep();
        if let Some(wait) = used_up {
            return Err(Failure::limited(wait));
        }
    }
    finished
}

/// Finishes an OPAQUE exchange: the device knew the password of the record
/// whose hash this returns, which the caller checks is still the account's.
fn password_proved<'a>(state: &'a [u8], finalization: &str) -> Result<&'a [u8], Failure> {
    let (record_hash, state) = state
        .split_at_checked(32)
        .ok_or_else(|| ServerError::Corrupt("password ceremony too short".into()))?;
    let state = ServerLogin::<Suite>::deserialize(state)
        .map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let finalization = CredentialFinalization::<Suite>::deserialize(&decode_b64(finalization)?)
        .map_err(|_| Failure::malformed())?;
    state
        .finish(finalization, ServerLoginParameters::default())
        .map_err(|_| Failure::sign_in_failed())?;
    Ok(record_hash)
}

/// Finishes the OPAQUE exchange begun for `name` and gives a ticket.
async fn password_finish(
    app: &App,
    name: &str,
    state: &[u8],
    finalization: &str,
) -> Result<Json<Ticket>, Failure> {
    let record_hash = password_proved(state, finalization)?;
    // The record the exchange ran against must still be the account's (a
    // dummy exchange for an unknown name cannot finish, but check anyway);
    // locked, so a renewal commits wholly before or after this.
    let mut tx = app.pool.begin().await?;
    let record: Option<Option<Vec<u8>>> = sqlx::query_scalar(
        "SELECT opaque_record FROM home_accounts WHERE name = $1 FOR NO KEY UPDATE",
    )
    .bind(name)
    .fetch_optional(&mut *tx)
    .await?;
    match record {
        Some(Some(r)) if Sha256::digest(&r).as_slice() == record_hash => {}
        _ => return Err(Failure::sign_in_failed()),
    }
    let chain = steps::named(&mut tx, name).await?;
    // After a restore the password's record may be older than the chain that
    // the devices gave back. It opens an old vault key, if any.
    if !vault::keeps(&mut tx, name, &chain).await? {
        return Err(Failure::new(
            StatusCode::CONFLICT,
            ErrorCode::StaleHead,
            "This server was put back to a backup and doesn't have your newest password yet. Open the app on a device that is signed in, then try again, or use your recovery key.",
        ));
    }
    give_ticket(tx, name, &chain).await
}

async fn give_ticket(
    mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
    name: &str,
    chain: &AccountState,
) -> Result<Json<Ticket>, Failure> {
    let ticket = sessions::ticket(&mut tx, name).await?;
    tx.commit().await?;
    Ok(Json(Ticket {
        ticket,
        name: name.to_owned(),
        account: B64.encode(chain.account().as_bytes()),
    }))
}

// -- The recovery key ------------------------------------------------------

/// The recovery key's order to sign in (`moose_identity::ways::WayOrder`), in
/// answer to a challenge. In the account's place it names the key.
#[derive(Deserialize, Serialize, Debug)]
pub struct RecoveryLogin {
    pub name: String,
    pub ceremony: String,
    pub signature: String,
}

/// `POST /v1/account/recovery/login`: a ticket for whoever holds the recovery
/// key that counts now by the account's chain, for someone who lost every
/// other way in. The vault key's wrap for it opens with the same key.
pub async fn recovery_login(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<RecoveryLogin>,
) -> Result<Json<Ticket>, Failure> {
    limit(&app, peer, &headers)?;
    let name = check_name(&body.name)?;
    let challenge = sessions::take_challenge(&app, &body.ceremony).await?;
    let signature = decode_b64(&body.signature)?;
    let wrong = || {
        Failure::new(
            StatusCode::UNAUTHORIZED,
            ErrorCode::NotAuthenticated,
            "That name and recovery key don't match an account here.",
        )
    };
    let mut tx = app.pool.begin().await?;
    // Locked, so a renewal commits wholly before or after this.
    let here: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM home_accounts WHERE name = $1 FOR NO KEY UPDATE")
            .bind(&name)
            .fetch_optional(&mut *tx)
            .await?;
    if here.is_none() {
        return Err(wrong());
    }
    let chain = steps::named(&mut tx, &name).await?;
    // It names the key itself and no account: nobody is told here whose id goes
    // with a login name.
    let way = chain.way(WayKind::Recovery, now_seconds());
    let here = &app.config.domain;
    if !way.is_some_and(|way| {
        let by = WayOrder::SignIn.verify(&way, &signature, here, &way, &challenge);
        by.is_ok()
    }) {
        return Err(wrong());
    }
    let ticket = give_ticket(tx, &name, &chain).await?;
    remember_place(&app, peer, &headers, &name).await;
    Ok(ticket)
}

/// Whether one of the ways into the account that count now ordered that it is
/// deleted.
pub(super) fn orders_deletion(
    app: &App,
    chain: &AccountState,
    signature: &[u8],
    challenge: &[u8; 32],
) -> bool {
    let (here, now) = (&app.config.domain, now_seconds());
    let ways = [WayKind::Password, WayKind::Recovery];
    let mut keys = ways.iter().filter_map(|way| chain.way(*way, now));
    keys.any(|way| {
        let by = WayOrder::Delete.verify(&way, signature, here, chain.account(), challenge);
        by.is_ok()
    })
}

pub(super) async fn expire_places(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM sign_in_places WHERE last_at < now() - make_interval(days => $1)")
        .bind(PLACE_DAYS)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_site_that_guesses_steadily_leaves_the_name_room_for_its_owner() {
        let wrong = WrongPasswords::new();
        let (guessing, owners) = ([192, 0, 2, 1].into(), [198, 51, 100, 1].into());
        let start = Instant::now();
        // As fast as the limit by the minute lets it, for two hours.
        let mut now = start;
        for attempt in 0..1200 {
            now = start + Duration::from_secs(6 * attempt);
            if let Ok(charge) = wrong.charge("owner", guessing, now) {
                charge.keep();
            }
        }
        let owners = wrong.charge("owner", owners, now);
        let refused = owners.and_then(|w| w.by_name.map(|_| ())).err();
        assert_eq!(refused, None, "seconds the owner is told to wait");
    }
}
