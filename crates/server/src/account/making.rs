//! Making an account: who may, and what it starts with. The app makes the
//! chain's first step, and the key that signs it is gone before the request.

use moose_identity::chain::AccountState;

use super::*;
use crate::limits::{Episodes, Limiter};
use vault::VaultPiece;

/// Advisory lock key serialising account creation.
const ADMISSION_LOCK: i64 = 0x636f_6d76_6f69_7001;

/// What allows creating an account here: an invite to this server's
/// community, or the setup link's claim token. A member whose account was lost
/// when the server was put back to a backup needs neither ([`again`]).
#[derive(Deserialize, Serialize, Debug, Default, Clone)]
pub struct Admission {
    #[serde(default)]
    pub invite_code: Option<String>,
    #[serde(default)]
    pub claim_token: Option<String>,
    /// Open sign-up: no invite, where the server allows it.
    #[serde(default)]
    pub open: bool,
}

/// What a new account starts with: its chain, whose first step names it
/// `name`, its first vault, and the vault key wrapped for each way in. What the
/// first step says of the password's record and the wraps has to fit them.
#[derive(Deserialize, Serialize, Debug)]
pub struct NewAccount {
    /// An `Account` (protobuf), unpadded base64url.
    pub steps: String,
    #[serde(default)]
    pub vault: Vec<VaultPiece>,
    #[serde(default)]
    pub wraps: Wraps,
    /// The vault key sealed to each device, by its key, where the account is
    /// made again with several.
    #[serde(default)]
    pub devices: std::collections::BTreeMap<String, String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasswordRegisterStart {
    pub name: String,
    pub request: String,
    #[serde(flatten)]
    pub admission: Admission,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasswordRegisterFinish {
    pub ceremony: String,
    pub upload: String,
    pub account: NewAccount,
}

#[derive(Serialize, Deserialize)]
struct PendingPassword {
    name: String,
    admission: Admission,
}

/// Whether the account here of `account` was made by open sign-up; `None`
/// where it has none.
pub(crate) async fn signed_up_openly(
    pool: &PgPool,
    account: &PublicKey,
) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar("SELECT open_signup FROM home_accounts WHERE identity_key = $1")
        .bind(account.as_bytes().as_slice())
        .fetch_optional(pool)
        .await
}

/// Open sign-ups, counted once a name is found free, so trying taken names
/// costs nothing. Invites and the setup link never count.
pub(super) struct OpenSignUps {
    /// Per site, an IPv6 /56 or an IPv4 address: what one home or office
    /// is given, so more /64s make no more accounts.
    by_site: Limiter<String>,
    /// Per hoster's or provider's network, so nobody renting many sites
    /// there uses up what the server takes from everyone.
    by_wide_network: Limiter<String>,
    all: Limiter<()>,
    refused: Episodes<()>,
}

impl Default for OpenSignUps {
    fn default() -> Self {
        Self {
            by_site: Limiter::new(3.0 / 3600.0, 3.0),
            by_wide_network: Limiter::new(50.0 / 3600.0, 100.0),
            // A server just made public may be found by hundreds at once;
            // 6,000 a day after that.
            all: Limiter::new(250.0 / 3600.0, 500.0),
            refused: Episodes::default(),
        }
    }
}

impl OpenSignUps {
    fn take(&self, ip: IpAddr, now: Instant) -> Result<(), u64> {
        self.by_site.take(&community::site(ip), now)?;
        let wide = community::wide(ip);
        let taken = self
            .by_wide_network
            .take(&wide, now)
            .and_then(|()| self.all.take(&(), now));
        if taken.is_err() && self.refused.first((), now) {
            tracing::warn!(
                "open sign-ups come faster than this server takes them; more are asked to wait. Invites still work; if nobody expects this many, turn off MOOSE_OPEN_SIGNUP"
            );
        }
        taken
    }
}

/// Refuses an open sign-up past [`OpenSignUps`]' bounds.
fn limit_open(
    app: &App,
    peer: SocketAddr,
    headers: &HeaderMap,
    admitted: &Admitted,
) -> Result<(), Failure> {
    if !matches!(admitted, Admitted::Open) {
        return Ok(());
    }
    let ip = client_ip(app.config.behind_proxy, peer, headers);
    app.accounts
        .open
        .take(ip, Instant::now())
        .map_err(Failure::limited)
}

/// What let a new account in.
enum Admitted {
    /// The setup link, which makes only the server's first account.
    Claim,
    /// An invite, which makes at most as many accounts as it has uses.
    Invite { code_hash: Vec<u8>, max_uses: u32 },
    /// Open sign-up, which the server's settings allow: an account that
    /// joins no community.
    Open,
    /// A member of this server's community whose account was lost.
    Member,
}

fn not_a_member() -> Failure {
    Failure::new(
        StatusCode::FORBIDDEN,
        ErrorCode::NotPermitted,
        "Your account can be made again only once this server knows you as a member of its community.",
    )
}

/// Refuses somebody whose account here is suspended or was deleted.
pub(crate) async fn not_shut_out(app: &App, account: &PublicKey) -> Result<(), Failure> {
    match crate::operator::shut_out(&app.pool, account).await? {
        None => Ok(()),
        Some(why) => Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            &why.message,
        )),
    }
}

/// Whether the account here of `account` was made with the invite `code_hash`.
pub(crate) async fn made_by_invite(
    conn: &mut sqlx::PgConnection,
    code_hash: &[u8],
    account: &PublicKey,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM account_admissions JOIN home_accounts USING (name)
                        WHERE code_hash = $1 AND identity_key = $2)",
    )
    .bind(code_hash)
    .bind(account.as_bytes().as_slice())
    .fetch_one(conn)
    .await
}

/// An invite's preview for `asker`, where they are signed in.
pub(crate) async fn preview_invite(
    app: &App,
    code_hash: &[u8],
    asker: Option<&PublicKey>,
    now: u64,
) -> Result<Result<pb::InvitePreview, ApiError>, ServerError> {
    // Who made their account with it counted then.
    let counted = match asker {
        Some(asker) => {
            let mut conn = app.pool.acquire().await?;
            made_by_invite(&mut conn, code_hash, asker).await?
        }
        None => false,
    };
    Ok(app.community.preview_invite(code_hash, counted, now).await)
}

/// Checks that the request may create an account that isn't one made
/// again: a valid invite to this server's community, or the claim
/// token while the server is unclaimed. `create_account` checks the counts,
/// and that a member has no account, again under a lock.
async fn admit(app: &App, admission: &Admission) -> Result<Admitted, Failure> {
    if let Some(token) = &admission.claim_token
        && app.community.claim_token_matches(token).await?
    {
        return Ok(Admitted::Claim);
    }
    // The code itself, never its hash, which every reader of the log holds.
    if let Some(code) = &admission.invite_code {
        let code_hash = invite_code_hash(&decode_b64(code)?).to_vec();
        let now = now_seconds();
        return match app.community.invite_max_uses(&code_hash, now).await {
            Ok(max_uses) => Ok(Admitted::Invite {
                code_hash,
                max_uses,
            }),
            Err(error) => Err(Failure::invite_refused(error)),
        };
    }
    if admission.open && app.config.open_signup {
        // The owner's setup link makes the first account; until it has,
        // nobody else may take the server.
        if !claimed(&app.pool).await? {
            return Err(Failure::new(
                StatusCode::FORBIDDEN,
                ErrorCode::NotPermitted,
                "This server isn't set up yet. Its owner opens it with the setup link first.",
            ));
        }
        return Ok(Admitted::Open);
    }
    Err(Failure::new(
        StatusCode::FORBIDDEN,
        ErrorCode::NotPermitted,
        "You need an invite to make an account on this server.",
    ))
}

/// Whether an account holds `name`, or a deleted one held it.
async fn name_taken(db: impl sqlx::PgExecutor<'_>, name: &str) -> Result<bool, Failure> {
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM home_accounts WHERE name = $1)
             OR EXISTS (SELECT 1 FROM closed_names WHERE name = $1)",
    )
    .bind(name)
    .fetch_one(db)
    .await?;
    Ok(taken)
}

/// Refuses a second account of `account`.
async fn has_none(db: impl sqlx::PgExecutor<'_>, account: &PublicKey) -> Result<(), Failure> {
    match steps::holds_account(db, account).await? {
        true => Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            HAS_ACCOUNT,
        )),
        false => Ok(()),
    }
}

fn name_taken_failure() -> Failure {
    Failure::new(
        StatusCode::CONFLICT,
        ErrorCode::EntryRefused,
        "That name is taken here. Try another.",
    )
}

/// What someone hears who makes a second account here; the app knows it by
/// these words.
const HAS_ACCOUNT: &str = "You already have an account here. Sign in to it instead.";

/// Stores the account `name` with its chain, its first vault and its
/// password's OPAQUE record, in one transaction. Returns a session for
/// `device`, or for the device that made the account.
async fn create_account(
    app: &App,
    name: &str,
    account: &NewAccount,
    record: &[u8],
    admitted: Admitted,
    device: Option<PublicKey>,
) -> Result<sessions::SessionBody, Failure> {
    let given = read_account(&account.steps)?;
    let id = PublicKey::from_bytes(&given.account).map_err(|_| Failure::malformed())?;
    not_shut_out(app, &id).await?;
    let whole = vault::parse_whole(&account.vault, &account.wraps)?;
    let sealed = vault::parse_devices(&account.devices)?;
    let known = app.community.account_of(&id).await;
    let now = now_seconds();
    let mut tx = app.pool.begin().await?;
    // One account creation at a time, so the counts below cannot race.
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(ADMISSION_LOCK)
        .execute(&mut *tx)
        .await?;
    // Someone who has an account here hears so first, whatever name they came
    // with.
    has_none(&mut *tx, &id).await?;
    if name_taken(&mut *tx, name).await? {
        return Err(name_taken_failure());
    }
    let taken = steps::take(&mut tx, &given, known.as_deref(), false, now).await?;
    if matches!(taken, steps::Taken::Parted(_)) {
        return Err(Failure::new(
            StatusCode::CONFLICT,
            ErrorCode::StaleHead,
            "This server knows your account as it was changed on another device. Sign in on that one.",
        ));
    }
    let chain = taken.chain().clone();
    if chain.is_bot() {
        return Err(Failure::bad_request(
            "A bot has no account of its own here.",
        ));
    }
    let device = match device {
        Some(device) => device,
        None if chain.steps().len() == 1 => match chain.devices().keys().next() {
            Some(device) => *device,
            None => return Err(Failure::malformed()),
        },
        None => return Err(Failure::malformed()),
    };
    if chain.device(&device).is_none() {
        return Err(Failure::not_signed_in());
    }
    whole.fits(&chain, record, now)?;
    // The one device of a new account has the key.
    if chain.devices().len() > 1 {
        vault::check_sealed(&chain, &sealed)?;
    }
    match &admitted {
        // Checked at admission: a claimed server stays claimed.
        Admitted::Open | Admitted::Member => {}
        Admitted::Claim => {
            let any: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM home_accounts)")
                .fetch_one(&mut *tx)
                .await?;
            if any {
                return Err(Failure::new(
                    StatusCode::FORBIDDEN,
                    ErrorCode::NotPermitted,
                    "The setup link makes only the server's first account. Ask its owner for an invite.",
                ));
            }
        }
        Admitted::Invite {
            code_hash,
            max_uses,
        } => {
            let made: i64 =
                sqlx::query_scalar("SELECT count(*) FROM account_admissions WHERE code_hash = $1")
                    .bind(code_hash)
                    .fetch_one(&mut *tx)
                    .await?;
            if *max_uses != 0 && made >= i64::from(*max_uses) {
                return Err(Failure::new(
                    StatusCode::FORBIDDEN,
                    ErrorCode::NotPermitted,
                    "This invite has been used up. Ask for a new one.",
                ));
            }
            app.community
                .count_account_by(&mut tx, code_hash)
                .await?
                .map_err(Failure::invite_refused)?;
        }
    }
    let inserted = sqlx::query(
        "INSERT INTO home_accounts (name, identity_key, opaque_record, open_signup)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT DO NOTHING",
    )
    .bind(name)
    .bind(chain.account().as_bytes().as_slice())
    .bind(record)
    .bind(matches!(admitted, Admitted::Open))
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted == 0 {
        let held = steps::holds_account(&mut *tx, chain.account()).await?;
        return Err(if held {
            Failure::new(StatusCode::FORBIDDEN, ErrorCode::NotPermitted, HAS_ACCOUNT)
        } else {
            name_taken_failure()
        });
    }
    if let Admitted::Invite { code_hash, .. } = &admitted {
        sqlx::query("INSERT INTO account_admissions (code_hash, name) VALUES ($1, $2)")
            .bind(code_hash)
            .bind(name)
            .execute(&mut *tx)
            .await?;
    }
    vault::replace(&mut tx, name, whole, &sealed).await?;
    let token = sessions::begin(&mut tx, name, &device).await?;
    match taken {
        steps::Taken::New(changed) => steps::commit(app, tx, changed).await?,
        _ => tx.commit().await?,
    }
    Ok(sessions::SessionBody {
        token,
        name: name.into(),
    })
}

/// An account that this server lost when it was put back to a backup, as one
/// of its devices gives it back: the whole chain, and what the last renewal
/// put here. `record` is the password's OPAQUE record. Nobody types anything,
/// as the chain says that all of it is the account's, and the device knows the
/// login name, which only this server and the account's devices are told.
#[derive(Deserialize, Serialize, Debug)]
pub struct Again {
    /// The login name, as at the sign-up.
    pub name: String,
    pub record: String,
    pub made: NewAccount,
    /// Where the log here doesn't list the person: how they came.
    #[serde(flatten)]
    pub admission: Admission,
    /// The device, as it would sign in.
    #[serde(flatten)]
    pub device: sessions::DeviceSignIn,
}

/// `POST /v1/account/again`.
pub async fn again(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Again>,
) -> Result<Json<sessions::SessionBody>, Failure> {
    limit(&app, peer, &headers)?;
    let (id, device) = (key(&body.device.account)?, key(&body.device.device_key)?);
    let challenge = sessions::take_challenge(&app, &body.device.ceremony).await?;
    let given = read_account(&body.made.steps)?;
    let chain = AccountState::replay(&given.steps).map_err(|e| steps::wrong(&e))?;
    let signature = decode_b64(&body.device.signature)?;
    let here = &app.config.domain;
    if *chain.account() != id || !steps::signed_by(&chain, &device, &signature, here, &challenge) {
        return Err(Failure::not_signed_in());
    }
    let name = check_name(&body.name)?;
    let admitted = match app.community.is_member(&id).await {
        true => Admitted::Member,
        false => match admit(&app, &body.admission).await? {
            // The first account of a server lost nothing here.
            Admitted::Claim => return Err(not_a_member()),
            other => other,
        },
    };
    limit_open(&app, peer, &headers, &admitted)?;
    let upload = RegistrationUpload::<Suite>::deserialize(&decode_b64(&body.record)?)
        .map_err(|_| Failure::malformed())?;
    let record = ServerRegistration::<Suite>::finish(upload).serialize();
    let made = create_account(&app, &name, &body.made, &record, admitted, Some(device));
    made.await.map(Json)
}

pub async fn password_register_start(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasswordRegisterStart>,
) -> Result<Json<OpaqueStarted>, Failure> {
    limit(&app, peer, &headers)?;
    let name = check_name(&body.name)?;
    let admitted = admit(&app, &body.admission).await?;
    if name_taken(&app.pool, &name).await? {
        return Err(name_taken_failure());
    }
    limit_open(&app, peer, &headers, &admitted)?;
    let request = RegistrationRequest::<Suite>::deserialize(&decode_b64(&body.request)?)
        .map_err(|_| Failure::malformed())?;
    let started =
        ServerRegistration::<Suite>::start(&app.accounts.opaque, request, name.as_bytes())
            .map_err(|_| Failure::malformed())?;
    let pending = PendingPassword {
        name: name.clone(),
        admission: body.admission,
    };
    let state = serde_json::to_vec(&pending).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let ceremony = put_ceremony(&app.pool, "password-register", Some(&name), &state).await?;
    Ok(Json(OpaqueStarted {
        ceremony,
        response: B64.encode(started.message.serialize()),
    }))
}

pub async fn password_register_finish(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasswordRegisterFinish>,
) -> Result<Json<sessions::SessionBody>, Failure> {
    let (_, state) = take_ceremony(&app.pool, "password-register", &body.ceremony).await?;
    let pending: PendingPassword =
        serde_json::from_slice(&state).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let admitted = admit(&app, &pending.admission).await?;
    let upload = RegistrationUpload::<Suite>::deserialize(&decode_b64(&body.upload)?)
        .map_err(|_| Failure::malformed())?;
    let record = ServerRegistration::<Suite>::finish(upload)
        .serialize()
        .to_vec();
    let session =
        create_account(&app, &pending.name, &body.account, &record, admitted, None).await?;
    ways::remember_place(&app, peer, &headers, &session.name).await;
    Ok(Json(session))
}

/// An invite, named by its code or, so this server never learns the code,
/// by the code's hash; one of the two.
#[derive(Deserialize, Serialize, Debug)]
pub struct InviteCode {
    #[serde(default)]
    pub invite_code: Option<String>,
    #[serde(default)]
    pub invite_code_hash: Option<String>,
}

/// The code hash an invite is named by: `hash` (unpadded base64url of 32
/// bytes) when given, else the SHA-256 of `code`; `None` with neither.
fn named_invite(code: Option<&str>, hash: Option<&str>) -> Result<Option<Hash>, Failure> {
    match (hash, code) {
        (Some(hash), _) => decode_b64(hash)?
            .try_into()
            .map(Some)
            .map_err(|_| Failure::malformed()),
        (None, Some(code)) => Ok(Some(invite_code_hash(&decode_b64(code)?))),
        (None, None) => Ok(None),
    }
}

/// What an invite page shows before anyone signs up.
#[derive(Deserialize, Serialize, Debug)]
pub struct InvitePreview {
    pub name: String,
    pub member_count: u32,
    /// The name sealed under the community's names key, base64url; empty
    /// when not sealed (`name` is then a placeholder).
    #[serde(default)]
    pub sealed_name: String,
    /// The steps from the newest names key to the one that seals the name,
    /// each a `NamesKeyStep`, base64url.
    #[serde(default)]
    pub names_steps: Vec<String>,
}

/// The community an invite leads to, for the invite page. The code goes
/// in the body, never the URL, so access logs don't hold it.
pub async fn invite_preview(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<InviteCode>,
) -> Result<Json<InvitePreview>, Failure> {
    limit(&app, peer, &headers)?;
    let code_hash = named_invite(
        body.invite_code.as_deref(),
        body.invite_code_hash.as_deref(),
    )?
    .ok_or_else(Failure::malformed)?;
    let now = now_seconds();
    match preview_invite(&app, &code_hash, None, now).await? {
        Ok(p) => Ok(Json(InvitePreview {
            name: p.name,
            member_count: p.member_count,
            sealed_name: B64.encode(&p.sealed_name),
            names_steps: p
                .names_steps
                .iter()
                .map(|step| B64.encode(step.encode_to_vec()))
                .collect(),
        })),
        Err(error) => Err(Failure::invite_refused(error)),
    }
}

/// Whether this server takes open sign-ups now.
#[derive(Serialize, Deserialize, Debug)]
pub struct SignUp {
    pub open: bool,
}

/// `GET /v1/signup`: whether anyone may make an account here without an
/// invite: the settings allow it and the owner has claimed the server.
pub async fn signup(State(app): State<Arc<App>>) -> Result<Json<SignUp>, Failure> {
    let open = app.config.open_signup && claimed(&app.pool).await?;
    Ok(Json(SignUp { open }))
}

/// Whether the server's owner has made its first account.
async fn claimed(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM home_accounts)")
        .fetch_one(pool)
        .await
}
