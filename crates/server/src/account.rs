//! Home accounts: registration and sign-in with a passkey or a password
//! (OPAQUE), account sessions, the encrypted vault, and the public identity
//! documents of this server's users.
//!
//! The server never learns a secret that opens the vault: a passkey's PRF
//! output and OPAQUE's export key stay on the device, and the vault's items
//! arrive encrypted.
//!
//! JSON over HTTPS. Binary fields are unpadded base64url.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Instant;

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use hmac::{Hmac, Mac};
use moose_crypto::keys::PublicKey;
use moose_identity::account::{
    DeviceOrder, RecoveryOrder, Suite, verify_notice_answer, verify_session_proof,
};
use moose_identity::address;
use moose_identity::identity::{self, IdentityError, KnownIdentity};
use moose_log::community::{Hash, invite_code_hash};
use moose_log::wait;
use moose_proto::Message;
use moose_proto::v1::{self as pb, ErrorCode, Signed};
use opaque_ke::{
    CredentialFinalization, CredentialRequest, RegistrationRequest, RegistrationUpload,
    ServerLogin, ServerLoginParameters, ServerRegistration, ServerSetup,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use webauthn_rs::prelude::{
    CreationChallengeResponse, DiscoverableAuthentication, Passkey, PasskeyRegistration,
    PublicKeyCredential, RegisterPublicKeyCredential, RequestChallengeResponse, Url, Uuid,
    Webauthn, WebauthnBuilder,
};
use webauthn_rs_proto::ResidentKeyRequirement;

use crate::community::CommunityService;
use crate::error::{ApiError, ServerError};
use crate::gateway::{client_ip, now_seconds};
use crate::identity::{LoginError, accept_document, holds_account};
use crate::json::Json;
use crate::limits::{Charge, ClientLimiter, Episodes, Limiter};
use crate::spaces::Lookup;
use crate::{App, Outgoing, community, db, random_bytes, told};

type HmacSha256 = Hmac<Sha256>;

pub mod came_back;
pub mod device_lock;
pub mod doors;
pub mod helpers;
pub mod link;
pub mod operator;
pub mod places;
pub(crate) mod records;
pub mod signin;
use signin::{note_removal, way_in_shown};

/// A session's token lasts this long from its making, so one that leaked
/// ends however often it is used. The device's signature gets it a new one
/// (`signin::renew`).
const SESSION_DAYS: i32 = 30;
/// What was done to an account is told for so long: as long as a device may
/// stay away and come back.
const NOTICE_DAYS: i32 = signin::RETURN_DAYS;
/// A device so long on the account is its person's: its own sign-in is no
/// news to the others.
const KNOWN_DAYS: i32 = 90;
const CEREMONY_MINUTES: i32 = 5;
const MAX_ITEM_BYTES: usize = 256 * 1024;
const MAX_ITEMS: i64 = 1000;
/// A vault key wrapped under a password is 72 bytes.
const MAX_WRAPPED_KEY_BYTES: usize = 256;
/// All of a vault's items together: what a key change, which sends the
/// whole vault again, can carry under its request limit.
const MAX_VAULT_BYTES: usize = 4 * 1024 * 1024;
const OPAQUE_SETUP: &str = "opaque_server_setup";
/// Advisory lock key serialising account creation.
const ADMISSION_LOCK: i64 = 0x636f_6d76_6f69_7001;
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

pub struct Accounts {
    webauthn: Webauthn,
    opaque: ServerSetup<Suite>,
    /// Sign-in and registration attempts per client network: 10 a minute.
    by_client: ClientLimiter,
    wrong: WrongPasswords,
    open: OpenSignUps,
    /// The link relay's limits and wake-ups.
    pub(crate) link: link::Relay,
    /// Remote-wipe unlock attempts per client network: 60 an hour.
    pub(crate) device_lock_limits: ClientLimiter,
    /// What friends' apps and new devices ask of `helpers`, per client network.
    pub(crate) helper_limits: ClientLimiter,
}

/// Failed password sign-ins. A site is `community::site`: an IPv6 /56, else
/// the IPv4 address.
struct WrongPasswords {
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
    fn new() -> Self {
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

impl Accounts {
    /// Loads the OPAQUE server key, making it on first start. `origin` is
    /// where the web app runs, e.g. `https://chat.example.org`.
    pub async fn load(pool: &PgPool, origin: &Url) -> Result<Self, ServerError> {
        let rp_id = origin
            .host_str()
            .ok_or_else(|| ServerError::Corrupt("the web origin has no host".into()))?;
        let webauthn = WebauthnBuilder::new(rp_id, origin)
            .and_then(|b| {
                b.rp_name("Moose")
                    .append_allowed_origin(&crate::android::origin())
                    .build()
            })
            .map_err(|e| ServerError::Corrupt(format!("WebAuthn settings: {e}")))?;
        let opaque = match db::setting(pool, OPAQUE_SETUP).await? {
            Some(bytes) => ServerSetup::<Suite>::deserialize(&bytes)
                .map_err(|e| ServerError::Corrupt(format!("OPAQUE server key: {e}")))?,
            None => {
                let setup = ServerSetup::<Suite>::new(&mut rand_core::OsRng);
                // Insert only if absent, so two processes starting together
                // agree on one key.
                let setup = setup.serialize();
                let stored = db::settled(pool, OPAQUE_SETUP, &setup).await?;
                ServerSetup::<Suite>::deserialize(&stored)
                    .map_err(|e| ServerError::Corrupt(format!("OPAQUE server key: {e}")))?
            }
        };
        Ok(Self {
            webauthn,
            opaque,
            by_client: ClientLimiter::new(10.0 / 60.0, 20.0),
            wrong: WrongPasswords::new(),
            open: OpenSignUps::default(),
            link: link::Relay::default(),
            device_lock_limits: ClientLimiter::new(60.0 / 3600.0, 60.0),
            helper_limits: ClientLimiter::new(4.0 / 60.0, 60.0),
        })
    }
}

// -- Errors -----------------------------------------------------------------

/// An error as the account endpoints send it: an HTTP status and the same
/// code, message and reference the gateway uses.
#[derive(Debug)]
pub struct Failure {
    status: StatusCode,
    error: ApiError,
    cause: String,
    /// Whole seconds until a refused request may be made again, sent as
    /// `Retry-After`.
    retry_after: Option<u64>,
}

impl Failure {
    pub(crate) fn new(status: StatusCode, code: ErrorCode, message: &str) -> Self {
        Self {
            status,
            error: ApiError::new(code, message),
            cause: String::new(),
            retry_after: None,
        }
    }

    /// The same failure, logged with `cause`.
    pub(crate) fn because(mut self, cause: &str) -> Self {
        self.cause = cause.into();
        self
    }

    pub(crate) fn bad_request(message: &str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, ErrorCode::Malformed, message)
    }

    pub(crate) fn malformed() -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            error: ApiError::malformed(),
            cause: String::new(),
            retry_after: None,
        }
    }

    fn sign_in_failed() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            ErrorCode::BadSignature,
            "That didn't work. Check your password, or use your passkey, and try again.",
        )
    }

    fn not_signed_in() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            ErrorCode::NotAuthenticated,
            "You're signed out. Sign in again.",
        )
    }

    /// Of an invite: for good, or while a server put back to a backup
    /// collects what changed since.
    fn invite_refused(error: ApiError) -> Self {
        let waits = error.code == ErrorCode::RateLimited;
        Self {
            status: match waits {
                true => StatusCode::TOO_MANY_REQUESTS,
                false => StatusCode::FORBIDDEN,
            },
            error,
            cause: String::new(),
            retry_after: waits.then_some(crate::collecting::ASK_AGAIN),
        }
    }

    pub(crate) fn limited(wait: u64) -> Self {
        Self {
            retry_after: Some(wait),
            ..Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                ErrorCode::RateLimited,
                &format!("Slow down. Try again {}.", wait::after(wait)),
            )
        }
    }
}

impl From<ServerError> for Failure {
    fn from(e: ServerError) -> Self {
        let (status, error) = match &e {
            ServerError::SetAside(_) => (StatusCode::SERVICE_UNAVAILABLE, ApiError::set_aside()),
            e => (StatusCode::INTERNAL_SERVER_ERROR, ApiError::failed(e)),
        };
        Self {
            status,
            error,
            cause: e.to_string(),
            retry_after: None,
        }
    }
}

impl From<sqlx::Error> for Failure {
    fn from(e: sqlx::Error) -> Self {
        ServerError::from(e).into()
    }
}

impl From<LoginError> for Failure {
    fn from(e: LoginError) -> Self {
        match e {
            LoginError::Api(error) => Self {
                status: StatusCode::BAD_REQUEST,
                error,
                cause: String::new(),
                retry_after: None,
            },
            LoginError::Server(e) => e.into(),
        }
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let cause = if self.cause.is_empty() {
            "account request refused"
        } else {
            &self.cause
        };
        let e = self.error.to_proto(cause);
        let body = ErrorBody {
            code: code_name(ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified)),
            message: e.message,
            reference: e.reference,
            moved_to: self.error.moved_to.map(|hub| MovedTo {
                domain: hub.domain.to_string(),
                space: hub.space,
            }),
        };
        let mut response = (self.status, Json(body)).into_response();
        if let Some(wait) = self.retry_after {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(wait));
        }
        response
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    pub reference: String,
    /// With `SPACE_MOVED`: the community's hub now, which takes its invites.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<MovedTo>,
}

/// A server and a space there.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct MovedTo {
    pub domain: String,
    pub space: u64,
}

/// An error code as JSON carries it: the protobuf name without its
/// `ERROR_CODE_` prefix, e.g. `NOT_FOUND`.
fn code_name(code: ErrorCode) -> String {
    let name = code.as_str_name();
    name.strip_prefix("ERROR_CODE_").unwrap_or(name).into()
}

pub(crate) fn decode_b64(text: &str) -> Result<Vec<u8>, Failure> {
    B64.decode(text).map_err(|_| Failure::malformed())
}

// -- Request and response bodies ------------------------------------------

/// What allows creating an account here: an invite to this server's
/// community, the setup link's claim token, or, for an identity moving its
/// home here, proof that it is a member of this server's community.
#[derive(Deserialize, Serialize, Debug, Default, Clone)]
pub struct Admission {
    #[serde(default)]
    pub invite_code: Option<String>,
    #[serde(default)]
    pub claim_token: Option<String>,
    #[serde(default)]
    pub member_proof: Option<MemberProof>,
    /// Open sign-up: no invite, where the server allows it.
    #[serde(default)]
    pub open: bool,
}

/// An identity's proof that it may make this server its home: its current
/// document (protobuf, unpadded base64url), naming the home it has now,
/// and its identity key's move-proof signature over this server, the
/// account name asked for and `time` (seconds since the Unix epoch, within
/// 5 minutes of this server's clock when registration starts).
#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct MemberProof {
    pub document: String,
    pub signature: String,
    pub time: u64,
    /// For a member who took part here under a member key (decision record
    /// 0006): the profile binding the member key to the identity (encoded
    /// `MemberProfile`), and the member key's own signature on the same
    /// move proof, both base64url.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_signature: Option<String>,
}

/// How far a move proof's time may be from this server's clock.
const MOVE_PROOF_SECONDS: u64 = 5 * 60;

#[derive(Deserialize, Serialize, Debug)]
pub struct PasskeyRegisterStart {
    pub name: String,
    pub display_name: String,
    #[serde(flatten)]
    pub admission: Admission,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasskeyRegisterStarted {
    pub ceremony: String,
    pub options: CreationChallengeResponse,
}

/// What a new account starts with: its identity document, naming
/// `{name}@{this server}`, and its first encrypted vault items (the
/// wrapped vault key among them).
#[derive(Deserialize, Serialize, Debug)]
pub struct NewAccount {
    pub identity_document: String,
    #[serde(default)]
    pub vault: Vec<VaultWrite>,
    /// The device making the account, one the document lists. Apps before
    /// 0.7 leave it out: theirs is the last, added for this.
    #[serde(default)]
    pub device_key: Option<String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct VaultWrite {
    pub item: String,
    pub ciphertext: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasskeyRegisterFinish {
    pub ceremony: String,
    pub credential: RegisterPublicKeyCredential,
    pub account: NewAccount,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct SessionBody {
    pub token: String,
    pub name: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasskeyLoginStarted {
    pub ceremony: String,
    pub options: RequestChallengeResponse,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasskeyLoginFinish {
    pub ceremony: String,
    pub credential: PublicKeyCredential,
    /// The signing-in device's public key (unpadded base64url), so the
    /// session names it.
    #[serde(default)]
    pub device_key: Option<String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasswordRegisterStart {
    pub name: String,
    pub request: String,
    #[serde(flatten)]
    pub admission: Admission,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct OpaqueStarted {
    pub ceremony: String,
    pub response: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PasswordRegisterFinish {
    pub ceremony: String,
    pub upload: String,
    pub account: NewAccount,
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
    /// As for a passkey sign-in.
    #[serde(default)]
    pub device_key: Option<String>,
}

/// Starts a change of the signed-in account's password.
#[derive(Deserialize, Serialize, Debug)]
pub struct PasswordChangeStart {
    /// The registration request for the new password.
    pub request: String,
}

/// Finishes it, with a sign-in under the current password begun at
/// `/v1/account/password/login/start`, or else with the recovery key's
/// order for this upload (`RecoveryOrder::Password`).
#[derive(Deserialize, Serialize, Debug)]
pub struct PasswordChangeFinish {
    #[serde(default)]
    pub login_ceremony: String,
    #[serde(default)]
    pub finalization: String,
    #[serde(default)]
    pub recovery: Option<String>,
    /// A passkey of the account, in place of the current password.
    #[serde(default)]
    pub passkey: Option<signin::PasskeyProof>,
    pub ceremony: String,
    pub upload: String,
    /// The vault key wrapped under the new password: the vault item
    /// `wrap/password`.
    pub wrapped: String,
}

/// A new version of the account's own identity document.
#[derive(Deserialize, Serialize, Debug)]
pub struct IdentityPut {
    /// The signed document's protobuf bytes, unpadded base64url.
    pub document: String,
}

/// The stored document a refused `PUT /v1/account/identity` was behind.
#[derive(Deserialize, Serialize, Debug)]
pub struct IdentityConflict {
    pub code: String,
    pub message: String,
    pub current: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct VaultItem {
    pub item: String,
    pub ciphertext: String,
    pub version: i64,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct VaultItems {
    pub items: Vec<VaultItem>,
}

/// Replaces an item. `version` is the version being replaced, 0 for a new
/// item; a mismatch returns 409 with the current item, for the client to
/// merge and retry.
#[derive(Deserialize, Serialize, Debug)]
pub struct VaultPut {
    pub ciphertext: String,
    pub version: i64,
    /// For `wrap/recovery/identity`: the recovery key's order for this
    /// ciphertext (`RecoveryOrder::Account`), unpadded base64url.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct VaultPutResult {
    pub version: i64,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Conflict {
    pub code: String,
    pub message: String,
    pub current: Option<VaultItem>,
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

#[derive(Deserialize, Serialize, Debug)]
pub struct Me {
    pub name: String,
    pub identity_key: String,
    /// While the account's devices get no pushes.
    pub quiet: Option<Quiet>,
}

/// The account's devices get no pushes, but those about its safety.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Quiet {
    /// Until then, Unix seconds; without it until the person ends it.
    pub until: Option<u64>,
}

impl Quiet {
    /// As stored. Past what a moment in the database can be, it is as good
    /// as for ever.
    pub(crate) fn ends(&self) -> Option<i64> {
        let until = self.until.filter(|&until| until < 1 << 40);
        until.map(|until| until as i64)
    }
}

/// Deletes expired sessions and ceremonies; the server runs it hourly.
pub async fn expire(pool: &PgPool) -> Result<(), ServerError> {
    expire_sessions(pool).await?;
    expire_others(pool).await
}

/// Deletes the sessions nobody used for as long as they last: signing the
/// device out for good, so only by a clock that is sure.
pub(crate) async fn expire_sessions(pool: &PgPool) -> Result<(), ServerError> {
    // The row of a device that showed its key is its right to come back.
    sqlx::query(
        "DELETE FROM account_sessions
         WHERE expires_at < now() AND (NOT coalesce(proved_device = device_key, false)
             OR used_at < now() - make_interval(days => $1))",
    )
    .bind(signin::RETURN_DAYS)
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes what else goes by its age, so only by a clock that is sure.
pub(crate) async fn expire_others(pool: &PgPool) -> Result<(), ServerError> {
    sqlx::query("DELETE FROM ceremonies WHERE expires_at < now()")
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM sign_in_places WHERE last_at < now() - make_interval(days => $1)")
        .bind(PLACE_DAYS)
        .execute(pool)
        .await?;
    for lapsed in [
        "DELETE FROM removed_devices WHERE lapses_at < now()",
        "DELETE FROM moves_allowed WHERE until < now()",
        "DELETE FROM announced_moves WHERE lapses_at < now()",
        "UPDATE home_accounts SET quiet_until = NULL WHERE quiet_until <= now()",
    ] {
        sqlx::query(lapsed).execute(pool).await?;
    }
    sqlx::query(
        "DELETE FROM account_notices
         WHERE at < now() - make_interval(days => $1) AND kind <> $2",
    )
    .bind(NOTICE_DAYS)
    .bind(crate::helpers::GIVEN)
    .execute(pool)
    .await?;
    Ok(())
}

// -- Ceremonies -------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct PendingPasskey {
    name: String,
    user_handle: Uuid,
    admission: Admission,
    state: PasskeyRegistration,
}

#[derive(Serialize, Deserialize)]
struct PendingPassword {
    name: String,
    admission: Admission,
}

async fn put_ceremony(
    pool: &PgPool,
    kind: &str,
    name: Option<&str>,
    state: &[u8],
) -> Result<String, Failure> {
    let id: [u8; 16] = random_bytes();
    // Old ceremonies are cleared as new ones begin.
    sqlx::query("DELETE FROM ceremonies WHERE expires_at < now()")
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO ceremonies (id, kind, name, state, expires_at)
         VALUES ($1, $2, $3, $4, now() + make_interval(mins => $5))",
    )
    .bind(id.as_slice())
    .bind(kind)
    .bind(name)
    .bind(state)
    .bind(CEREMONY_MINUTES)
    .execute(pool)
    .await?;
    Ok(B64.encode(id))
}

/// Takes a ceremony's state; each ceremony finishes at most once.
async fn take_ceremony(
    pool: &PgPool,
    kind: &str,
    id: &str,
) -> Result<(Option<String>, Vec<u8>), Failure> {
    let id = decode_b64(id)?;
    let row: Option<(Option<String>, Vec<u8>)> = sqlx::query_as(
        "DELETE FROM ceremonies WHERE id = $1 AND kind = $2 AND expires_at > now() RETURNING name, state",
    )
    .bind(id)
    .bind(kind)
    .fetch_optional(pool)
    .await?;
    row.ok_or_else(|| {
        Failure::new(
            StatusCode::BAD_REQUEST,
            ErrorCode::NotFound,
            "This sign-in took too long. Start again.",
        )
    })
}

// -- Shared steps ---------------------------------------------------------

fn limit(app: &App, peer: SocketAddr, headers: &HeaderMap) -> Result<(), Failure> {
    let ip = client_ip(app.config.behind_proxy, peer, headers);
    app.accounts
        .by_client
        .take(ip, Instant::now())
        .map_err(Failure::limited)
}

/// Whether `identity` is that of an account here that an invite, the
/// setup link or a move made: one made by open sign-up costs no more than
/// waiting, and counts once it is a member, as anyone does.
pub async fn is_here(pool: &PgPool, identity: &PublicKey) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = $1 AND NOT open_signup)",
    )
    .bind(identity.as_bytes().as_slice())
    .fetch_one(pool)
    .await
}

/// Whether `identity` is that of an account at home here, however it was
/// made.
pub(crate) async fn at_home(pool: &PgPool, identity: &PublicKey) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = $1)")
        .bind(identity.as_bytes().as_slice())
        .fetch_one(pool)
        .await
}

/// Open sign-ups, counted once a name is found free, so trying taken names
/// costs nothing. Invites, the setup link and moves never count.
struct OpenSignUps {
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

/// The canonical (lowercase) form of a user name.
pub(crate) fn check_name(name: &str) -> Result<String, Failure> {
    address::parse_name(name).map_err(|_| {
        Failure::bad_request(
            "A user name has 1 to 32 lowercase letters, digits, dots, dashes or underscores, starting and ending with a letter or digit.",
        )
    })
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
    /// A member of this server's community moving its home here: `known`
    /// is what the community's log knows of the identity, with the
    /// document the proof carried offered to it; `member_key` is one the
    /// proof showed to be the identity's here.
    Member {
        known: Box<KnownIdentity>,
        member_key: Option<PublicKey>,
    },
}

fn not_a_member() -> Failure {
    Failure::new(
        StatusCode::FORBIDDEN,
        ErrorCode::NotPermitted,
        "You can only make a server your home if you're a member of its community.",
    )
}

/// Whether a request starts or finishes registering: a move proof's time is
/// judged when it starts, since finishing may take as long again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Start,
    Finish,
}

/// Checks a move proof for `name`: the document verifies, its identity key
/// signed this server, `name` and the time, the time is near this server's
/// clock at the start, and the community's log lists the identity as a
/// member and accepts the document as the identity's.
async fn admit_member(
    app: &App,
    proof: &MemberProof,
    name: &str,
    stage: Stage,
) -> Result<Admitted, Failure> {
    let signed = Signed::decode(decode_b64(&proof.document)?.as_slice())
        .map_err(|_| Failure::malformed())?;
    let document = identity::verify_document(&signed).map_err(|_| Failure::malformed())?;
    let signature = decode_b64(&proof.signature)?;
    moose_identity::account::verify_move_proof(
        &document.identity_key,
        &signature,
        &app.config.domain,
        name,
        proof.time,
    )
    .map_err(|_| not_a_member())?;
    if stage == Stage::Start && now_seconds().abs_diff(proof.time) > MOVE_PROOF_SECONDS {
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            "This device's clock is more than 5 minutes out. Correct it, then try again.",
        ));
    }
    not_shut_out(app, &document.identity_key, None).await?;
    let member_key = shown_member_key(app, proof, &document, name);
    if let Some(member_key) = &member_key {
        not_shut_out(app, member_key, None).await?;
    }
    let mut known = match admitting_member(app, &document.identity_key).await {
        Ok(known) => known,
        // Not a member by its identity: perhaps by a member key the proof
        // binds to it.
        Err(refused) if proof.member_profile.is_some() => {
            // Refused as the identity is unless the proof shows the key.
            let Some(member_key) = member_key else {
                return Err(refused);
            };
            // Then admitted as an identity would be: by this server's
            // community while it is the hub, else by one hosted here, as
            // its operator allows; a refusal says why.
            admitting_member(app, &member_key).await?;
            let known = KnownIdentity::first_seen(&signed).map_err(|_| Failure::malformed())?;
            return Ok(Admitted::Member {
                known: Box::new(known),
                member_key: Some(member_key),
            });
        }
        Err(refused) => return Err(refused),
    };
    match known.offer_document(&signed) {
        Ok(_) | Err(IdentityError::StaleVersion) | Err(IdentityError::VersionConflict) => {}
        // Rotated away, another recovery key, or disputed: the log's member
        // is not this document's holder.
        Err(_) => return Err(not_a_member()),
    }
    Ok(Admitted::Member {
        known: Box::new(known),
        member_key,
    })
}

/// Refuses an identity whose account here is suspended or was deleted, by
/// any key it had as `known` says.
pub(crate) async fn not_shut_out(
    app: &App,
    identity: &PublicKey,
    known: Option<&KnownIdentity>,
) -> Result<(), Failure> {
    let keys = crate::operator::keys_of(identity, known);
    match crate::operator::shut_out(&app.pool, &keys).await? {
        None => Ok(()),
        Some(why) => Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            &why.message,
        )),
    }
}

/// The member key `proof` shows `document`'s identity holds: its profile
/// binds the key to that identity, and the key signed the same move proof
/// for `name` here. Showing the link to this server is what becoming its
/// home does anyway. None where any of it is missing or doesn't hold.
fn shown_member_key(
    app: &App,
    proof: &MemberProof,
    document: &moose_identity::identity::Document,
    name: &str,
) -> Option<PublicKey> {
    let (Some(profile), Some(signature)) = (&proof.member_profile, &proof.member_signature) else {
        return None;
    };
    let (member_key, behind) =
        moose_identity::member::read_profile(&decode_b64(profile).ok()?).ok()?;
    if behind.identity_key != document.identity_key {
        return None;
    }
    moose_identity::account::verify_move_proof(
        &member_key,
        &decode_b64(signature).ok()?,
        &app.config.domain,
        name,
        proof.time,
    )
    .ok()?;
    Some(member_key)
}

/// The communities other than its own whose hub this server is: it shows
/// their invites, and makes accounts and takes home moves by their invites
/// and members as for its own, unless its operator turned that off
/// (`MOOSE_ACCOUNTS_FOR_HOSTED`, [`admits_for_hosted`]). A conversation
/// hosted here, or a copy kept for another hub, admits no one.
async fn hosted_communities(app: &App) -> Result<Vec<Arc<CommunityService>>, ServerError> {
    let ids: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM spaces WHERE landed AND kind = $1 ORDER BY id")
            .bind(pb::SpaceKind::Community as i32 as i16)
            .fetch_all(&app.pool)
            .await?;
    let mut hosted = Vec::new();
    for id in ids {
        if let Lookup::Served(space) = app.spaces.lookup(id as u64).await?
            && space.is_hosted_community().await
        {
            hosted.push(space);
        }
    }
    Ok(hosted)
}

/// Of the answers of this server's own community (`own`) and, where it
/// gave none, of each community it hosts (`hosted`, asked in turn): the
/// first answer, else the first refusal other than not finding what was
/// asked (an expired invite, one for someone else, a community moved
/// away), else `own`'s refusal.
pub(crate) fn first_admitting<T>(
    own: Result<T, ApiError>,
    hosted: Vec<Result<T, ApiError>>,
) -> Result<T, ApiError> {
    let own = match own {
        Ok(answer) => return Ok(answer),
        Err(e) => e,
    };
    let mut refusal = None;
    for answer in hosted {
        match answer {
            Ok(answer) => return Ok(answer),
            Err(e) if e.code != ErrorCode::NotFound && refusal.is_none() => refusal = Some(e),
            Err(_) => {}
        }
    }
    Err(match refusal {
        Some(e) if own.code == ErrorCode::NotFound => e,
        _ => own,
    })
}

/// Whether the account here of whoever has one of `keys` was made with the
/// invite `code_hash`.
pub(crate) async fn made_by_invite(
    conn: &mut sqlx::PgConnection,
    code_hash: &[u8],
    keys: &[Vec<u8>],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM account_admissions JOIN home_accounts USING (name)
                        WHERE code_hash = $1 AND identity_key = ANY($2))",
    )
    .bind(code_hash)
    .bind(keys)
    .fetch_one(conn)
    .await
}

/// An invite's preview for `asker`, where they are signed in, from the
/// community here that holds it ([`first_admitting`]).
pub(crate) async fn preview_admitting(
    app: &App,
    code_hash: &[u8],
    asker: Option<&PublicKey>,
    now: u64,
) -> Result<Result<pb::InvitePreview, ApiError>, ServerError> {
    // Who made their account with it counted then.
    let counted = match asker {
        Some(asker) => {
            let mut conn = app.pool.acquire().await?;
            made_by_invite(&mut conn, code_hash, &[asker.as_bytes().to_vec()]).await?
        }
        None => false,
    };
    let own = app.community.preview_invite(code_hash, counted, now).await;
    let mut hosted = Vec::new();
    if own.is_err() {
        for space in hosted_communities(app).await? {
            hosted.push(space.preview_invite(code_hash, false, now).await);
        }
    }
    Ok(first_admitting(own, hosted))
}

/// The use limit of an invite for making an account, from the community
/// here that holds it ([`first_admitting`]).
async fn invite_admitting(
    app: &App,
    code_hash: &[u8],
    now: u64,
) -> Result<Result<u32, ApiError>, ServerError> {
    let own = app.community.invite_max_uses(code_hash, now).await;
    let mut hosted = Vec::new();
    if own.is_err() {
        for space in hosted_communities(app).await? {
            hosted.push(admits_for_hosted(
                app,
                space.invite_max_uses(code_hash, now).await,
            ));
        }
    }
    Ok(first_admitting(own, hosted))
}

/// `answer`, from a community this server hosts besides its own: refused
/// where its operator makes no accounts for such communities.
fn admits_for_hosted<T>(app: &App, answer: Result<T, ApiError>) -> Result<T, ApiError> {
    match answer {
        Ok(_) if !app.config.accounts_for_hosted => Err(ApiError::new(
            ErrorCode::NotPermitted,
            "This server makes no accounts for communities that moved to it. Make an account on another server, then join with this invite there.",
        )),
        answer => answer,
    }
}

/// What `c` knows of `identity`, as a community admitting its members
/// here: one that moved away answers with where it went.
async fn member_admitting(
    c: &CommunityService,
    identity: &PublicKey,
) -> Result<KnownIdentity, ApiError> {
    let known = c
        .member_identity(identity)
        .await
        .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "not a member"))?;
    match c.community_moved().await {
        Some(moved) => Err(moved),
        None => Ok(known),
    }
}

/// What a community admitting members here knows of `identity`, a member
/// of it: this server's own community while it is the hub, else one it
/// hosts. A member only of this server's community once it moved away is
/// told where it went, whose hub takes the move.
async fn admitting_member(app: &App, identity: &PublicKey) -> Result<KnownIdentity, Failure> {
    let own = member_admitting(&app.community, identity).await;
    let mut hosted = Vec::new();
    if own.is_err() {
        for space in hosted_communities(app).await? {
            hosted.push(admits_for_hosted(
                app,
                member_admitting(&space, identity).await,
            ));
        }
    }
    first_admitting(own, hosted).map_err(|e| match e.code {
        ErrorCode::SpaceMoved | ErrorCode::NotPermitted => Failure {
            status: StatusCode::FORBIDDEN,
            error: e,
            cause: String::new(),
            retry_after: None,
        },
        _ => not_a_member(),
    })
}

/// Checks that the request may create an account named `name`: a member's
/// move proof, a valid invite to this server's community, or the claim
/// token while the server is unclaimed. `create_account` checks the counts,
/// and a move's existing account, again under a lock.
async fn admit(
    app: &App,
    admission: &Admission,
    name: &str,
    stage: Stage,
) -> Result<Admitted, Failure> {
    if let Some(proof) = &admission.member_proof {
        return admit_member(app, proof, name, stage).await;
    }
    if let Some(token) = &admission.claim_token
        && app.community.claim_token_matches(token).await?
    {
        return Ok(Admitted::Claim);
    }
    // The code itself, never its hash, which every reader of the log holds.
    if let Some(code) = &admission.invite_code {
        let code_hash = invite_code_hash(&decode_b64(code)?).to_vec();
        let now = now_seconds();
        return match invite_admitting(app, &code_hash, now).await? {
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

/// Whether an account other than `replacing`, which a move replaces, holds
/// `name`, or a deleted one held it.
async fn name_taken(
    db: impl sqlx::PgExecutor<'_>,
    name: &str,
    replacing: Option<&str>,
) -> Result<bool, Failure> {
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM home_accounts
                        WHERE name = $1 AND name IS DISTINCT FROM $2)
             OR EXISTS (SELECT 1 FROM closed_names WHERE name = $1)",
    )
    .bind(name)
    .bind(replacing)
    .fetch_one(db)
    .await?;
    Ok(taken)
}

/// For a move: the account here that the newest of the identity's earlier
/// keys holds, if the move replaces it, which it does only once that key
/// itself signed a document naming another home. An account still at home
/// here stays as it is, whoever asks: "Change keys", signed in to it, is
/// what replaces its ways in. Someone who moved away and changed keys
/// before this server heard of the move still gets in, with an account
/// beside the old one under another name. That happens once: an identity
/// with two accounts left behind is refused a third.
///
/// An account counts as the identity's only if the recovery key its own
/// document names signed the change away from its key. Any other is passed
/// over, as a stranger's.
///
/// An account the identity's current key holds is refused, whatever
/// document anyone presents: the identity key alone never replaces an
/// account's way in (a stolen device holds it), so moving back there is
/// signing in to that account.
async fn moving_from(
    app: &App,
    conn: &mut sqlx::PgConnection,
    known: &KnownIdentity,
) -> Result<Option<String>, Failure> {
    let refused = |message| Failure::new(StatusCode::FORBIDDEN, ErrorCode::NotPermitted, message);
    let current = known.document().identity_key.to_vec();
    let keys: Vec<Vec<u8>> = known.key_history().iter().map(|k| k.to_vec()).collect();
    // The account is locked before its document, as `identity_put` does.
    let held: Vec<(String, Vec<u8>)> = sqlx::query_as(
        "SELECT name, identity_key FROM home_accounts WHERE identity_key = ANY($1)
         ORDER BY array_position($1, identity_key) DESC FOR UPDATE",
    )
    .bind(&keys)
    .fetch_all(&mut *conn)
    .await?;
    if held.iter().any(|(_, key)| *key == current) {
        return Err(refused(HAS_ACCOUNT));
    }
    // The log pins the recovery key a member joined with, which only the
    // identity key vouched for. The account's own document says whose
    // recovery key may move it.
    let mut earlier = Vec::new();
    for (name, key) in held {
        let stored: Vec<u8> = sqlx::query_scalar(
            "SELECT document FROM identities WHERE identity_key = $1 FOR UPDATE",
        )
        .bind(&key)
        .fetch_one(&mut *conn)
        .await?;
        let corrupt = |e: &dyn std::fmt::Display| ServerError::Corrupt(e.to_string());
        let stored = Signed::decode(stored.as_slice()).map_err(|e| corrupt(&e))?;
        let stored = identity::verify_document(&stored).map_err(|e| corrupt(&e))?;
        if known.follows_from(&stored) {
            earlier.push((name, stored));
        }
    }
    let Some((name, document)) = earlier.first() else {
        return Ok(None);
    };
    if *document.address.host() != app.config.domain {
        return Ok(Some(name.clone()));
    }
    if earlier.len() > 1 {
        return Err(refused(
            "You already have two accounts here from before your keys changed. Sign in to one of them instead.",
        ));
    }
    Ok(None)
}

/// Refuses a name another account holds, and a move to a server where the
/// identity's current key holds an account. Registration start runs it early; account
/// creation runs it again under the admission lock.
async fn check_free(app: &App, name: &str, admitted: &Admitted) -> Result<(), Failure> {
    let mut replacing = None;
    if let Admitted::Member { known, .. } = admitted {
        let mut conn = app.pool.acquire().await?;
        replacing = moving_from(app, &mut conn, known).await?;
    }
    if name_taken(&app.pool, name, replacing.as_deref()).await? {
        return Err(name_taken_failure());
    }
    Ok(())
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

/// Verifies a new account's document (it must name `{name}@{this server}`)
/// and stores the account, its first vault items and the given way in, in
/// one transaction. Returns a session.
async fn create_account(
    app: &App,
    name: &str,
    user_handle: Uuid,
    account: &NewAccount,
    way_in: WayIn<'_>,
    admitted: Admitted,
) -> Result<SessionBody, Failure> {
    let signed = Signed::decode(decode_b64(&account.identity_document)?.as_slice())
        .map_err(|_| Failure::malformed())?;
    let document = identity::verify_document(&signed).map_err(|_| Failure::malformed())?;
    let expected = format!("{name}@{}", app.config.domain);
    if document.address.to_string() != expected {
        return Err(Failure::bad_request(&format!(
            "The identity document must name {expected}."
        )));
    }
    let known = match &admitted {
        Admitted::Member { known, .. } => Some(known.as_ref()),
        _ => None,
    };
    not_shut_out(app, &document.identity_key, known).await?;
    let items = parse_vault(&account.vault)?;
    let device = match device_key(account.device_key.as_deref())? {
        Some(key) if document.device(&key).is_err() => {
            return Err(Failure::bad_request(
                "The identity document must list the device that makes the account.",
            ));
        }
        Some(key) => Some(key),
        // Added to the document last, after those that an account moving
        // here had at its old home.
        None => document.devices.last().map(|d| d.device_key),
    };
    if !matches!(admitted, Admitted::Member { .. }) {
        // Storing a verified identity document is harmless even if the
        // account is then refused: the gateway stores the documents of
        // everyone who signs in. A move's is stored below, only once its
        // checks pass, since it names this server as the identity's home.
        // What the community's log knows of the identity counts too: its
        // member may have no document here, after a move of the community.
        // Someone who has an account here hears so first, whatever name
        // and document they came with; the insert below checks it again.
        if holds_account(&app.pool, &document.identity_key).await? {
            return Err(Failure::new(
                StatusCode::FORBIDDEN,
                ErrorCode::NotPermitted,
                HAS_ACCOUNT,
            ));
        }
        let known = app.community.member_identity(&document.identity_key).await;
        let (newest, _) = accept_document(&app.pool, &app.events, &signed, known, None).await?;
        if newest.digest != document.digest {
            return Err(Failure::bad_request(
                "This server knows a newer version of this identity. Sign in on the device that has it.",
            ));
        }
    }
    let mut tx = app.pool.begin().await?;
    // One account creation at a time, so the counts below cannot race.
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(ADMISSION_LOCK)
        .execute(&mut *tx)
        .await?;
    let mut replacing = None;
    match &admitted {
        Admitted::Member { known, .. } => {
            replacing = moving_from(app, &mut tx, known).await?;
            if name_taken(&mut *tx, name, replacing.as_deref()).await? {
                return Err(name_taken_failure());
            }
            store_moved(&mut tx, known, &signed).await?;
        }
        // Checked at admission: a claimed server stays claimed.
        Admitted::Open => {}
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
    let opaque_record = match &way_in {
        WayIn::Password(record) => Some(record.as_slice()),
        WayIn::Passkey(_) => None,
    };
    if let Some(old) = &replacing {
        // A move back after a key change: the account left behind takes
        // the current key, the new name and way in, and loses its other
        // ways in, its vault (sealed under a vault key the change replaced),
        // its sessions and its devices' remote-wipe shares. Its inbox and contacts follow the rename.
        sqlx::query(
            "UPDATE home_accounts SET name = $2, user_handle = $3, opaque_record = $4, identity_key = $5
             WHERE name = $1",
        )
        .bind(old)
        .bind(name)
        .bind(user_handle.as_bytes().as_slice())
        .bind(opaque_record)
        .bind(document.identity_key.as_bytes().as_slice())
        .execute(&mut *tx)
        .await?;
        for delete in [
            "DELETE FROM passkeys WHERE name = $1",
            "DELETE FROM vault_items WHERE name = $1",
            "DELETE FROM account_sessions WHERE name = $1",
            // Remote-wipe shares of devices the key change retired.
            "DELETE FROM device_locks WHERE name = $1",
            "DELETE FROM password_requests WHERE name = $1",
            "UPDATE home_accounts SET device_removed_at = now() WHERE name = $1",
        ] {
            sqlx::query(delete).bind(name).execute(&mut *tx).await?;
        }
        crate::helpers::forget(&mut tx, name).await?;
        // Of passwords the key change ended; not of who may have the
        // recovery key, which it kept.
        sqlx::query("DELETE FROM account_notices WHERE name = $1 AND kind <> $2")
            .bind(name)
            .bind(crate::helpers::GIVEN)
            .execute(&mut *tx)
            .await?;
    }
    let inserted = if replacing.is_some() {
        1
    } else {
        sqlx::query(
        "INSERT INTO home_accounts (name, identity_key, user_handle, opaque_record, open_signup)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT DO NOTHING",
    )
    .bind(name)
    .bind(document.identity_key.as_bytes().as_slice())
    .bind(user_handle.as_bytes().as_slice())
    .bind(opaque_record)
    .bind(matches!(admitted, Admitted::Open))
    .execute(&mut *tx)
    .await?
    .rows_affected()
    };
    if inserted == 0 {
        let held: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = $1)",
        )
        .bind(document.identity_key.as_bytes().as_slice())
        .fetch_one(&mut *tx)
        .await?;
        return Err(if held {
            Failure::new(StatusCode::FORBIDDEN, ErrorCode::NotPermitted, HAS_ACCOUNT)
        } else {
            name_taken_failure()
        });
    }
    if let WayIn::Passkey(passkey) = way_in {
        insert_passkey(&mut tx, name, passkey).await?;
    }
    if let Admitted::Member {
        member_key: Some(member_key),
        ..
    } = &admitted
    {
        sqlx::query(
            "INSERT INTO account_member_keys (member_key, name) VALUES ($1, $2)
             ON CONFLICT (member_key) DO UPDATE SET name = excluded.name",
        )
        .bind(member_key.as_bytes().as_slice())
        .bind(name)
        .execute(&mut *tx)
        .await?;
    }
    if let Admitted::Invite { code_hash, .. } = &admitted {
        sqlx::query("INSERT INTO account_admissions (code_hash, name) VALUES ($1, $2)")
            .bind(code_hash)
            .bind(name)
            .execute(&mut *tx)
            .await?;
    }
    for (item, ciphertext) in items {
        sqlx::query(
            "INSERT INTO vault_items (name, item, ciphertext, version) VALUES ($1, $2, $3, 1)",
        )
        .bind(name)
        .bind(item)
        .bind(ciphertext)
        .execute(&mut *tx)
        .await?;
    }
    crate::identity::note_listed(&mut tx, &document).await?;
    // What an account they left behind here had said stands with this one.
    for table in ["removed_devices", "announced_moves"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET lapses_at = NULL WHERE identity_key = $1"
        )))
        .bind(document.identity_key.as_bytes().as_slice())
        .execute(&mut *tx)
        .await?;
    }
    let token = new_session(&mut tx, name, device).await?;
    tx.commit().await?;
    Ok(SessionBody {
        token,
        name: name.into(),
    })
}

/// Stores a moving identity's new document, which must verify as the
/// identity's next document after every one this server knows: the log's,
/// the proof's and the stored one.
async fn store_moved(
    conn: &mut sqlx::PgConnection,
    known: &KnownIdentity,
    signed: &Signed,
) -> Result<(), Failure> {
    let document = identity::verify_document(signed).map_err(|_| Failure::malformed())?;
    let mut known = known.clone();
    let stored: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT document FROM identities WHERE identity_key = $1 FOR UPDATE")
            .bind(document.identity_key.as_bytes().as_slice())
            .fetch_optional(&mut *conn)
            .await?;
    if let Some(stored) = stored {
        let stored =
            Signed::decode(stored.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string()))?;
        let _ = known.offer_document(&stored);
    }
    let before = known.document().version;
    if identity::version_leaps(document.version, now_seconds()) {
        return Err(Failure::bad_request(crate::community::CLOCK_MAY_BE_WRONG));
    }
    match known.offer_document(signed) {
        Ok(_) if document.version > before => {}
        Err(IdentityError::NotCurrentIdentity | IdentityError::RecoveryMismatch) => {
            return Err(Failure::bad_request(
                "The identity document must be the moving identity's, with its recovery key.",
            ));
        }
        _ => {
            return Err(Failure::new(
                StatusCode::CONFLICT,
                ErrorCode::StaleHead,
                "Your account changed on another device while moving. Start again.",
            ));
        }
    }
    crate::identity::store(&mut *conn, &document, signed, None).await?;
    Ok(())
}

enum WayIn<'a> {
    Passkey(&'a Passkey),
    Password(Vec<u8>),
}

/// Sessions an account keeps: far more than anyone's browsers and devices.
const MAX_SESSIONS: i64 = 50;

/// Makes a session for `name`, naming the device that signed in when the
/// client said which. Past `MAX_SESSIONS` those of devices the account
/// doesn't list end first, then those that only named a listed one, then
/// those that would lapse first, which went unused longest: so someone who
/// only knows the password ends no session that showed its device's key.
async fn new_session(
    conn: &mut sqlx::PgConnection,
    name: &str,
    device: Option<PublicKey>,
) -> Result<String, Failure> {
    // Locked, so a suspension commits wholly before or after this session;
    // as every sign-in locks it, since one may write to the account below.
    let suspended: bool = sqlx::query_scalar(
        "SELECT suspended_at IS NOT NULL FROM home_accounts WHERE name = $1 FOR NO KEY UPDATE",
    )
    .bind(name)
    .fetch_one(&mut *conn)
    .await?;
    if suspended {
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            crate::operator::SUSPENDED,
        ));
    }
    let token: [u8; 32] = random_bytes();
    sqlx::query(
        "INSERT INTO account_sessions (token_hash, name, expires_at, device_key)
         VALUES ($1, $2, now() + make_interval(days => $3), $4)",
    )
    .bind(Sha256::digest(token).as_slice())
    .bind(name)
    .bind(SESSION_DAYS)
    .bind(device.map(|d| d.to_vec()))
    .execute(&mut *conn)
    .await?;
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM account_sessions WHERE name = $1")
        .bind(name)
        .fetch_one(&mut *conn)
        .await?;
    if sessions > MAX_SESSIONS {
        let listed = listed_devices(conn, name).await?;
        // Of those used on the same day, one made earlier has been come back
        // to, so many sign-ins at once push out each other.
        let ended: Vec<Option<Vec<u8>>> = sqlx::query_scalar(
            "DELETE FROM account_sessions WHERE token_hash IN (
                 SELECT token_hash FROM account_sessions WHERE name = $1
                 ORDER BY token_hash = $3 DESC, coalesce(device_key = ANY($4), false) DESC,
                          coalesce(proved_device = device_key, false) DESC,
                          date_trunc('day', expires_at, 'UTC') DESC, signed_in_at OFFSET $2)
             RETURNING device_key",
        )
        .bind(name)
        .bind(MAX_SESSIONS)
        .bind(Sha256::digest(token).as_slice())
        .bind(&listed)
        .fetch_all(&mut *conn)
        .await?;
        if ended.iter().flatten().any(|d| listed.contains(d)) {
            note_removal(conn, name).await?;
        }
        static TOLD: std::sync::LazyLock<Episodes<String>> =
            std::sync::LazyLock::new(Default::default);
        if TOLD.first(name.to_owned(), Instant::now()) {
            tracing::warn!(
                "an account signed in on more than 50 devices and browsers; those unused longest are signed out"
            );
        }
    }
    Ok(B64.encode(token))
}

/// The keys of the devices `name`'s identity document lists.
async fn listed_devices(
    conn: &mut sqlx::PgConnection,
    name: &str,
) -> Result<Vec<Vec<u8>>, Failure> {
    Ok(account_document(conn, name)
        .await?
        .map_or_else(Vec::new, |document| listed_in(&document)))
}

/// The keys of the devices `document` lists.
fn listed_in(document: &identity::Document) -> Vec<Vec<u8>> {
    document
        .devices
        .iter()
        .map(|d| d.device_key)
        .filter(|d| !document.revoked.contains(d))
        .map(|d| d.to_vec())
        .collect()
}

/// The stored identity document of the account `name`.
async fn account_document(
    conn: &mut sqlx::PgConnection,
    name: &str,
) -> Result<Option<identity::Document>, Failure> {
    let stored: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT i.document FROM home_accounts a JOIN identities i USING (identity_key)
         WHERE a.name = $1",
    )
    .bind(name)
    .fetch_optional(conn)
    .await?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    let stored =
        Signed::decode(stored.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let known =
        KnownIdentity::first_seen(&stored).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    Ok(Some(known.document().clone()))
}

/// The account a bearer token signs in. None that is suspended, though its
/// sessions end with the suspension and none is made after ([`new_session`]).
///
/// Its first use of a day (UTC) is kept as that day's start, so what is
/// stored says on which day it was used and not when.
pub(crate) async fn signed_in(pool: &PgPool, headers: &HeaderMap) -> Result<String, Failure> {
    let name: Option<String> = sqlx::query_scalar(
        "WITH live AS (
             SELECT token_hash, name FROM account_sessions s
             WHERE token_hash = $1 AND expires_at > now()
               AND NOT EXISTS (SELECT 1 FROM home_accounts a
                               WHERE a.name = s.name AND a.suspended_at IS NOT NULL)),
         used AS (
             UPDATE account_sessions s SET used_at = date_trunc('day', now(), 'UTC')
             FROM live WHERE s.token_hash = live.token_hash
               AND s.used_at NOT BETWEEN date_trunc('day', now(), 'UTC') AND now())
         SELECT name FROM live",
    )
    .bind(bearer_hash(headers)?)
    .fetch_optional(pool)
    .await?;
    name.ok_or_else(Failure::not_signed_in)
}

/// Whether `device` holds a live session of the account here whose identity
/// key is `identity_key`: its way in (a passkey, a password, or a link from
/// a signed-in device) made that session.
pub(crate) async fn device_signed_in(
    pool: &PgPool,
    identity_key: &PublicKey,
    device: &PublicKey,
) -> Result<bool, ServerError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM account_sessions s JOIN home_accounts a USING (name)
             WHERE a.identity_key = $1 AND a.suspended_at IS NULL
               AND s.device_key = $2 AND s.expires_at > now())",
    )
    .bind(identity_key.as_bytes().as_slice())
    .bind(device.as_bytes().as_slice())
    .fetch_one(pool)
    .await?)
}

/// Locks the account's row for a write, and checks again under the lock
/// that the session asking still exists: a key change or removal that
/// committed while the write waited has ended it.
pub(crate) async fn lock_account(
    tx: &mut sqlx::PgConnection,
    name: &str,
    headers: &HeaderMap,
) -> Result<(), Failure> {
    sqlx::query("SELECT 1 FROM home_accounts WHERE name = $1 FOR UPDATE")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    let live: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM account_sessions WHERE token_hash = $1 AND name = $2)",
    )
    .bind(bearer_hash(headers)?)
    .bind(name)
    .fetch_one(&mut *tx)
    .await?;
    if live {
        Ok(())
    } else {
        Err(Failure::not_signed_in())
    }
}

/// The stored hash of the bearer token `headers` carry.
pub(crate) fn bearer_hash(headers: &HeaderMap) -> Result<Vec<u8>, Failure> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(Failure::not_signed_in)?;
    token_hash(token)
}

/// What the store keeps of a session's token.
fn token_hash(token: &str) -> Result<Vec<u8>, Failure> {
    let token = B64.decode(token).map_err(|_| Failure::not_signed_in())?;
    Ok(Sha256::digest(&token).to_vec())
}

/// Parses a sign-in's optional device key.
fn device_key(text: Option<&str>) -> Result<Option<PublicKey>, Failure> {
    text.map(|t| PublicKey::from_bytes(&decode_b64(t)?).map_err(|_| Failure::malformed()))
        .transpose()
}

/// Checks a whole vault sent at once (a new account's, or a key change's):
/// valid item names, each once, within the item, count and total caps.
pub(crate) fn parse_vault(vault: &[VaultWrite]) -> Result<Vec<(String, Vec<u8>)>, Failure> {
    let items = vault
        .iter()
        .map(|w| Ok((check_item(&w.item)?, decode_b64(&w.ciphertext)?)))
        .collect::<Result<Vec<_>, Failure>>()?;
    let total: usize = items.iter().map(|(_, c)| c.len()).sum();
    if items.len() as i64 > MAX_ITEMS
        || items.iter().any(|(_, c)| c.len() > MAX_ITEM_BYTES)
        || total > MAX_VAULT_BYTES
    {
        return Err(Failure::bad_request("The vault is too large."));
    }
    let names: std::collections::BTreeSet<_> = items.iter().map(|(item, _)| item).collect();
    if names.len() != items.len() {
        return Err(Failure::bad_request("Each vault item is named once."));
    }
    Ok(items)
}

/// Starts registering a discoverable passkey for `name`, so signing in
/// needs no user name.
fn start_discoverable_registration(
    app: &App,
    user_handle: Uuid,
    name: &str,
    display_name: &str,
) -> Result<(CreationChallengeResponse, PasskeyRegistration), Failure> {
    let display_name = display_name.trim();
    if display_name.is_empty() || display_name.chars().count() > 64 {
        return Err(Failure::bad_request(
            "A display name has 1 to 64 characters.",
        ));
    }
    let (mut options, state) = app
        .accounts
        .webauthn
        .start_passkey_registration(user_handle, name, display_name, None)
        .map_err(|e| ServerError::Corrupt(format!("passkey registration: {e}")))?;
    if let Some(selection) = options.public_key.authenticator_selection.as_mut() {
        selection.resident_key = Some(ResidentKeyRequirement::Required);
        selection.require_resident_key = true;
    }
    Ok((options, state))
}

async fn insert_passkey(
    tx: &mut sqlx::PgConnection,
    name: &str,
    passkey: &Passkey,
) -> Result<(), Failure> {
    sqlx::query("INSERT INTO passkeys (credential_id, name, passkey) VALUES ($1, $2, $3)")
        .bind(AsRef::<[u8]>::as_ref(passkey.cred_id()))
        .bind(name)
        .bind(serde_json::to_value(passkey).map_err(|e| ServerError::Corrupt(e.to_string()))?)
        .execute(tx)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(why) if why.is_unique_violation() => Failure::new(
                StatusCode::CONFLICT,
                ErrorCode::AlreadyDone,
                "That passkey is in use already. Make another one.",
            ),
            _ => e.into(),
        })?;
    Ok(())
}

fn check_item(item: &str) -> Result<String, Failure> {
    let valid = (1..=128).contains(&item.len())
        && item
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"/_.-".contains(&b));
    if valid {
        Ok(item.to_string())
    } else {
        Err(Failure::bad_request(
            "A vault item name has 1 to 128 lowercase letters, digits or / _ . -",
        ))
    }
}

// -- Passkeys -------------------------------------------------------------

pub async fn passkey_register_start(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasskeyRegisterStart>,
) -> Result<Json<PasskeyRegisterStarted>, Failure> {
    limit(&app, peer, &headers)?;
    let name = check_name(&body.name)?;
    let admitted = admit(&app, &body.admission, &name, Stage::Start).await?;
    check_free(&app, &name, &admitted).await?;
    limit_open(&app, peer, &headers, &admitted)?;
    let user_handle = Uuid::from_bytes(random_bytes());
    let (options, state) =
        start_discoverable_registration(&app, user_handle, &name, &body.display_name)?;
    let pending = PendingPasskey {
        name: name.clone(),
        user_handle,
        admission: body.admission,
        state,
    };
    let state = serde_json::to_vec(&pending).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let ceremony = put_ceremony(&app.pool, "passkey-register", Some(&name), &state).await?;
    Ok(Json(PasskeyRegisterStarted { ceremony, options }))
}

pub async fn passkey_register_finish(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasskeyRegisterFinish>,
) -> Result<Json<SessionBody>, Failure> {
    let (_, state) = take_ceremony(&app.pool, "passkey-register", &body.ceremony).await?;
    let pending: PendingPasskey =
        serde_json::from_slice(&state).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    // The invite may have run out meanwhile, or the member left.
    let admitted = admit(&app, &pending.admission, &pending.name, Stage::Finish).await?;
    let passkey = app
        .accounts
        .webauthn
        .finish_passkey_registration(&body.credential, &pending.state)
        .map_err(|_| Failure::sign_in_failed())?;
    let session = create_account(
        &app,
        &pending.name,
        pending.user_handle,
        &body.account,
        WayIn::Passkey(&passkey),
        admitted,
    )
    .await?;
    remember_place(&app, peer, &headers, &session.name).await;
    Ok(Json(session))
}

/// Starts a sign-in with whichever passkey the device offers.
pub async fn passkey_login_start(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<PasskeyLoginStarted>, Failure> {
    limit(&app, peer, &headers)?;
    let (options, state) = app
        .accounts
        .webauthn
        .start_discoverable_authentication()
        .map_err(|e| ServerError::Corrupt(format!("passkey sign-in: {e}")))?;
    let state = serde_json::to_vec(&state).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let ceremony = put_ceremony(&app.pool, "passkey-login", None, &state).await?;
    Ok(Json(PasskeyLoginStarted { ceremony, options }))
}

pub async fn passkey_login_finish(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasskeyLoginFinish>,
) -> Result<Json<SessionBody>, Failure> {
    let device = device_key(body.device_key.as_deref())?;
    let (_, state) = take_ceremony(&app.pool, "passkey-login", &body.ceremony).await?;
    let state: DiscoverableAuthentication =
        serde_json::from_slice(&state).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let (user_handle, credential_id) = app
        .accounts
        .webauthn
        .identify_discoverable_authentication(&body.credential)
        .map_err(|_| Failure::sign_in_failed())?;
    let row: Option<(String, serde_json::Value)> = sqlx::query_as(
        "SELECT p.name, p.passkey FROM passkeys p JOIN home_accounts a ON a.name = p.name
         WHERE p.credential_id = $1 AND a.user_handle = $2",
    )
    .bind(credential_id)
    .bind(user_handle.as_bytes().as_slice())
    .fetch_optional(&app.pool)
    .await?;
    let (name, stored) = row.ok_or_else(Failure::sign_in_failed)?;
    let mut passkey: Passkey =
        serde_json::from_value(stored).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let result = app
        .accounts
        .webauthn
        .finish_discoverable_authentication_v2(&body.credential, state, &passkey)
        .map_err(|_| Failure::sign_in_failed())?;
    let mut tx = app.pool.begin().await?;
    // Still the account's: the account is locked first, as a key change
    // locks it, so the change commits wholly before or after this session
    // and the two never deadlock.
    sqlx::query("SELECT 1 FROM home_accounts WHERE name = $1 FOR NO KEY UPDATE")
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    let kept: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM passkeys WHERE credential_id = $1 AND name = $2")
            .bind(AsRef::<[u8]>::as_ref(passkey.cred_id()))
            .bind(&name)
            .fetch_optional(&mut *tx)
            .await?;
    if kept.is_none() {
        return Err(Failure::sign_in_failed());
    }
    if passkey.update_credential(&result) == Some(true) {
        sqlx::query("UPDATE passkeys SET passkey = $2 WHERE credential_id = $1")
            .bind(AsRef::<[u8]>::as_ref(passkey.cred_id()))
            .bind(serde_json::to_value(&passkey).map_err(|e| ServerError::Corrupt(e.to_string()))?)
            .execute(&mut *tx)
            .await?;
    }
    let token = new_session(&mut tx, &name, device).await?;
    let session = token_hash(&token)?;
    way_in_shown(&mut tx, &name).await?;
    note_sign_in(&mut tx, &name, &session, device).await?;
    commit_sign_in(&app, tx, &name, &session).await?;
    remember_place(&app, peer, &headers, &name).await;
    Ok(Json(SessionBody { token, name }))
}

// -- Passwords (OPAQUE) -------------------------------------------------

pub async fn password_register_start(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasswordRegisterStart>,
) -> Result<Json<OpaqueStarted>, Failure> {
    limit(&app, peer, &headers)?;
    let name = check_name(&body.name)?;
    let admitted = admit(&app, &body.admission, &name, Stage::Start).await?;
    check_free(&app, &name, &admitted).await?;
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
) -> Result<Json<SessionBody>, Failure> {
    let (_, state) = take_ceremony(&app.pool, "password-register", &body.ceremony).await?;
    let pending: PendingPassword =
        serde_json::from_slice(&state).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let admitted = admit(&app, &pending.admission, &pending.name, Stage::Finish).await?;
    let upload = RegistrationUpload::<Suite>::deserialize(&decode_b64(&body.upload)?)
        .map_err(|_| Failure::malformed())?;
    let record = ServerRegistration::<Suite>::finish(upload)
        .serialize()
        .to_vec();
    let user_handle = Uuid::from_bytes(random_bytes());
    let session = create_account(
        &app,
        &pending.name,
        user_handle,
        &body.account,
        WayIn::Password(record),
        admitted,
    )
    .await?;
    remember_place(&app, peer, &headers, &session.name).await;
    Ok(Json(session))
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
    // One whose wait ended within the hour counts already.
    signin::passwords_due(&app, Some(&name)).await?;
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
) -> Result<Json<SessionBody>, Failure> {
    let device = device_key(body.device_key.as_deref())?;
    let (name, state) = take_ceremony(&app.pool, "password-login", &body.ceremony).await?;
    let name =
        name.ok_or_else(|| ServerError::Corrupt("password ceremony without a name".into()))?;
    let finished = password_finish(&app, &name, &state, &body.finalization, device);
    let session = limit_guesses(&app, peer, &headers, &name, finished).await?;
    remember_place(&app, peer, &headers, &name).await;
    Ok(session)
}

/// The place `ip` is for the account `name`, as it is stored: its site, so
/// hashed with the name and a secret of this server that a row names no
/// address, nor shows that two accounts signed in from one place; and hashed
/// again with a key that isn't in the database (places.rs).
fn place(app: &App, name: &str, ip: IpAddr) -> Vec<u8> {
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
async fn remember_place(app: &App, peer: SocketAddr, headers: &HeaderMap, name: &str) {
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

/// Finishes the OPAQUE exchange begun for `name` and makes a session.
async fn password_finish(
    app: &App,
    name: &str,
    state: &[u8],
    finalization: &str,
    device: Option<PublicKey>,
) -> Result<Json<SessionBody>, Failure> {
    let record_hash = password_proved(state, finalization)?;
    // The record the exchange ran against must still be the account's (a
    // dummy exchange for an unknown name cannot finish, but check anyway);
    // locked, so a key change commits wholly before or after this session.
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
    let token = new_session(&mut tx, name, device).await?;
    let session = token_hash(&token)?;
    way_in_shown(&mut tx, name).await?;
    note_sign_in(&mut tx, name, &session, device).await?;
    commit_sign_in(app, tx, name, &session).await?;
    Ok(Json(SessionBody {
        token,
        name: name.to_owned(),
    }))
}

/// `POST /v1/account/password/change/start`: the registration response for
/// a new password of the signed-in account.
pub async fn password_change_start(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasswordChangeStart>,
) -> Result<Json<OpaqueStarted>, Failure> {
    limit(&app, peer, &headers)?;
    let name = signed_in(&app.pool, &headers).await?;
    let request = RegistrationRequest::<Suite>::deserialize(&decode_b64(&body.request)?)
        .map_err(|_| Failure::malformed())?;
    let started =
        ServerRegistration::<Suite>::start(&app.accounts.opaque, request, name.as_bytes())
            .map_err(|_| Failure::malformed())?;
    let ceremony = put_ceremony(&app.pool, "password-change", Some(&name), &[]).await?;
    Ok(Json(OpaqueStarted {
        ceremony,
        response: B64.encode(started.message.serialize()),
    }))
}

/// `POST /v1/account/password/change/finish`: puts a new password in place
/// of the account's current one, which the request proves, or by a passkey
/// or the recovery key's order, with the vault key wrapped under it, both or
/// neither. A session alone isn't enough, so
/// whoever holds one can't take the account over. Every other session ends
/// but those that showed they hold the key of a listed device: one that the
/// old password alone made is what the change is to be rid of. Those that
/// stay are told, since whoever learned the password can do this too.
pub async fn password_change_finish(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PasswordChangeFinish>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let session = bearer_hash(&headers)?;
    let wrapped = decode_b64(&body.wrapped)?;
    if wrapped.is_empty() || wrapped.len() > MAX_WRAPPED_KEY_BYTES {
        return Err(Failure::malformed());
    }
    let sent = decode_b64(&body.upload)?;
    let upload =
        RegistrationUpload::<Suite>::deserialize(&sent).map_err(|_| Failure::malformed())?;
    let record = ServerRegistration::<Suite>::finish(upload).serialize();
    let (changing, _) = take_ceremony(&app.pool, "password-change", &body.ceremony).await?;
    if changing.as_ref() != Some(&name) {
        return Err(Failure::malformed());
    }
    let proof = signin::Proof {
        password: body.passkey.is_none().then_some(signin::PasswordProof {
            ceremony: body.login_ceremony,
            finalization: body.finalization,
        }),
        passkey: body.passkey,
        recovery: body.recovery,
    };
    let changed = async {
        let shown = proof.take(&app, &name).await?;
        let mut tx = app.pool.begin().await?;
        lock_account(&mut tx, &name, &headers).await?;
        let order = RecoveryOrder::Password(&sent);
        shown.check(&app, &mut tx, &name, order, &session).await?;
        way_in_shown(&mut tx, &name).await?;
        signin::set_password(&mut tx, &name, &record, &wrapped).await?;
        note_password_change(&mut tx, &name, &session).await?;
        signin::end_unproved(&mut tx, &name, &session).await?;
        let kind = crate::push::Kind::Account;
        commit_telling(&app, tx, &name, kind, &session).await?;
        Ok(())
    };
    signin::guessed(&app, peer, &headers, &name, &proof, changed).await?;
    Ok(StatusCode::NO_CONTENT)
}

// -- The recovery key ------------------------------------------------------

#[derive(Deserialize, Serialize, Debug)]
pub struct RecoveryLoginStart {
    pub name: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct RecoveryLoginStarted {
    pub ceremony: String,
    /// 32 bytes, unpadded base64url.
    pub challenge: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct RecoveryLoginFinish {
    pub ceremony: String,
    /// The recovery key's order (`RecoveryOrder::SignIn`), unpadded
    /// base64url.
    pub signature: String,
    #[serde(default)]
    pub device_key: Option<String>,
}

/// `POST /v1/account/recovery/login/start`: a challenge for the recovery
/// key of the account `name`, whether or not there is one.
pub async fn recovery_login_start(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<RecoveryLoginStart>,
) -> Result<Json<RecoveryLoginStarted>, Failure> {
    limit(&app, peer, &headers)?;
    let name = check_name(&body.name)?;
    let challenge: [u8; 32] = random_bytes();
    let ceremony = put_ceremony(&app.pool, "recovery-login", Some(&name), &challenge).await?;
    Ok(Json(RecoveryLoginStarted {
        ceremony,
        challenge: B64.encode(challenge),
    }))
}

/// `POST /v1/account/recovery/login/finish`: a session for whoever holds
/// the recovery key that the account's document pins, for someone who lost
/// every other way in. The vault's `wrap/recovery` opens with the same key.
/// It gives nothing the key can't take already by changing the account's
/// keys, and the other sessions are told as of any sign-in.
pub async fn recovery_login_finish(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<RecoveryLoginFinish>,
) -> Result<Json<SessionBody>, Failure> {
    let device = device_key(body.device_key.as_deref())?;
    let (name, challenge) = take_ceremony(&app.pool, "recovery-login", &body.ceremony).await?;
    let name =
        name.ok_or_else(|| ServerError::Corrupt("recovery ceremony without a name".into()))?;
    let challenge: [u8; 32] = challenge
        .try_into()
        .map_err(|_| ServerError::Corrupt("recovery challenge of another length".into()))?;
    let wrong = || {
        Failure::new(
            StatusCode::UNAUTHORIZED,
            ErrorCode::NotAuthenticated,
            "That name and recovery key don't match an account here.",
        )
    };
    let mut tx = app.pool.begin().await?;
    // Locked, so a key change commits wholly before or after this session.
    let here: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM home_accounts WHERE name = $1 FOR NO KEY UPDATE")
            .bind(&name)
            .fetch_optional(&mut *tx)
            .await?;
    if here.is_none() {
        return Err(wrong());
    }
    let order = RecoveryOrder::SignIn(&challenge);
    let named = Sha256::digest(name.as_bytes());
    check_order(&app, &mut tx, &name, order, &body.signature, &named)
        .await
        .map_err(|e| {
            if e.status == StatusCode::FORBIDDEN {
                wrong()
            } else {
                e
            }
        })?;
    let token = new_session(&mut tx, &name, device).await?;
    let session = token_hash(&token)?;
    way_in_shown(&mut tx, &name).await?;
    note_sign_in(&mut tx, &name, &session, device).await?;
    commit_sign_in(&app, tx, &name, &session).await?;
    remember_place(&app, peer, &headers, &name).await;
    Ok(Json(SessionBody { token, name }))
}

/// The recovery key's order that the account is deleted
/// (`RecoveryOrder::Delete`), unpadded base64url.
#[derive(Deserialize, Serialize, Debug)]
pub struct AccountDeletion {
    pub recovery: String,
    /// Only says whether the order would be carried out, so that the app
    /// leaves communities for no order that isn't.
    #[serde(default)]
    pub check: bool,
}

/// `POST /v1/account/delete` (session required): deletes the account by the
/// recovery key's order, so that nobody can who only signed in. Its devices
/// are told to delete what they kept. The owner of a community here is
/// refused: nobody could manage it afterwards.
pub async fn delete(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<AccountDeletion>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let identity: Vec<u8> =
        sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
            .bind(&name)
            .fetch_one(&mut *tx)
            .await?;
    let identity =
        PublicKey::from_bytes(&identity).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let order = RecoveryOrder::Delete(&identity);
    let session = bearer_hash(&headers)?;
    check_order(&app, &mut tx, &name, order, &body.recovery, &session).await?;
    let keys = crate::operator::keys_here(&mut tx, &name).await?;
    let mut owns = crate::operator::owns(&app.community, &keys).await;
    for hosted in hosted_communities(&app).await? {
        owns = owns || crate::operator::owns(&hosted, &keys).await;
    }
    if owns {
        return Err(Failure::new(
            StatusCode::CONFLICT,
            ErrorCode::NotPermitted,
            "You own a community on this server. Hand it over to another member first, or ask whoever runs the server to delete your account: without an owner, nobody could manage it.",
        ));
    }
    if body.check {
        return Ok(StatusCode::NO_CONTENT);
    }
    crate::operator::erase(&mut tx, &app.config.domain, &name, true).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// -- Notices ---------------------------------------------------------------

/// Notices of one kind that one answer lists, the newest first, and
/// sign-ins kept: so many sign-ins never hide a changed password.
const NOTICES_LISTED: i64 = 20;

/// Something done to the account that its other sessions are told of.
#[derive(Serialize, Deserialize, Debug)]
pub struct AccountNotice {
    pub id: i64,
    /// `password`: it was changed. `sign-in`: someone signed in, or a
    /// device was linked. `passkey-added`, `passkey-removed`: a passkey was.
    /// `friends`: they were asked to give the account to a new device.
    /// `friends-changed`: who can do that was changed. An app leaves out a
    /// kind it doesn't know.
    pub kind: String,
    /// The device that did it, as its sign-in named itself: a claim, which
    /// nothing proved.
    pub device_key: Option<String>,
    /// Seconds since 1970.
    pub at: i64,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct AccountNotices {
    pub notices: Vec<AccountNotice>,
    /// A new password that waits.
    #[serde(default)]
    pub request: Option<signin::PasswordRequest>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct NoticesSeen {
    pub ids: Vec<i64>,
    /// The device's signature over `ids`
    /// (`moose_identity::account::sign_notice_answer`), unpadded base64url:
    /// answers for the account's other devices too. Apps up to 0.15 send none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

/// Tells every other session of `name`, now and at later sign-ins, that
/// `session` changed the password, though that session may have ended since
/// it asked. Fails, and the change with it, where no notice was written.
/// Kept as long as a device that was signed in then may come back.
async fn note_password_change(
    tx: &mut sqlx::PgConnection,
    name: &str,
    session: &[u8],
) -> Result<(), Failure> {
    let written = sqlx::query(
        "INSERT INTO account_notices (name, kind, session, device_key)
         VALUES ($1, 'password', $2,
                 (SELECT device_key FROM account_sessions WHERE token_hash = $2))",
    )
    .bind(name)
    .bind(session)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if written != 1 {
        return Err(ServerError::Corrupt(format!(
            "account_notices took {written} rows for a changed password, which wasn't changed"
        ))
        .into());
    }
    Ok(())
}

/// Tells the sessions `name` has now that `device` signed in, or was
/// linked, as `session` had it done. That one isn't told, nor is a later
/// one, whose person would be told of what was there before.
async fn note_sign_in(
    tx: &mut sqlx::PgConnection,
    name: &str,
    session: &[u8],
    device: Option<PublicKey>,
) -> Result<(), Failure> {
    sqlx::query(
        "INSERT INTO account_notices (name, kind, session, device_key)
         VALUES ($1, 'sign-in', $2, $3)",
    )
    .bind(name)
    .bind(session)
    .bind(device.map(|d| d.to_vec()))
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM account_notices WHERE id IN (
             SELECT id FROM account_notices WHERE name = $1 AND kind = 'sign-in'
             ORDER BY id DESC OFFSET $2)",
    )
    .bind(name)
    .bind(NOTICES_LISTED)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

async fn commit_sign_in(
    app: &App,
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    name: &str,
    session: &[u8],
) -> Result<(), sqlx::Error> {
    commit_telling(app, tx, name, crate::push::Kind::SignIn, session).await
}

/// Commits `tx`, which stores a notice for the account, and has
/// [`tell_account`] run once it is stored.
pub(crate) async fn commit_telling(
    app: &App,
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    name: &str,
    kind: crate::push::Kind,
    session: &[u8],
) -> Result<(), sqlx::Error> {
    let (owner, name, session) = (app.peers.owner(), name.to_owned(), session.to_vec());
    let tell = async move {
        if let Some(app) = owner {
            tell_account(&app, &name, kind, &session).await;
        }
    };
    told::commit_and_tell(&app.pool, tx, tell).await
}

/// Has the devices of the account but the one of `session` read its notices
/// again: those connected now, and those closed through a notification.
async fn tell_account(app: &App, name: &str, kind: crate::push::Kind, session: &[u8]) {
    let identity: Result<Option<Vec<u8>>, _> =
        sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
            .bind(name)
            .fetch_optional(&app.pool)
            .await;
    match identity {
        Ok(identity) => {
            if let Some(identity) = identity.and_then(|k| PublicKey::from_bytes(&k).ok()) {
                account_changed(app, identity);
            }
        }
        // It is done all the same; the others read it when they next look.
        Err(e) => tracing::warn!(error = %e, "reading whom to tell of an account's notice failed"),
    }
    app.push
        .wake_account_but(&app.pool, name, kind, session)
        .await;
}

/// `GET /v1/account/notices`: what this session has yet to answer. Of
/// sign-ins, those since it began, and once it showed the key of a device
/// also those since that one was listed: someone who had to sign in again
/// hears of whoever did so meanwhile. None that is `asked`, which 0.17.2 wrote
/// of a new password that only waits.
pub async fn notices(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<AccountNotices>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    type Row = (i64, String, Option<Vec<u8>>, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, kind, device_key, at FROM (
             SELECT n.id, n.kind, n.device_key, extract(epoch FROM n.at)::bigint AS at,
                    row_number() OVER (PARTITION BY n.kind ORDER BY n.id DESC) AS nth
             FROM account_notices n JOIN account_sessions own ON own.token_hash = $2
             WHERE n.name = $1 AND n.session <> $2 AND NOT n.asked
               AND (n.at > now() - make_interval(days => $3) OR n.kind = $5)
               AND n.answered_by IS NULL
               AND (n.kind <> 'sign-in' OR n.at > own.signed_in_at OR EXISTS (
                   SELECT 1 FROM listed_devices l JOIN home_accounts a USING (identity_key)
                   WHERE a.name = n.name AND l.device_key = own.proved_device
                     AND l.listed_at < n.at))
               AND NOT EXISTS (SELECT 1 FROM account_notices_seen s
                               WHERE s.notice = n.id
                                 AND (s.session = $2 OR s.device_key = own.proved_device))
         ) unanswered
         WHERE nth <= $4 ORDER BY id DESC",
    )
    .bind(&name)
    .bind(bearer_hash(&headers)?)
    .bind(NOTICE_DAYS)
    .bind(NOTICES_LISTED)
    // Until the recovery key is replaced.
    .bind(crate::helpers::GIVEN)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(AccountNotices {
        notices: rows
            .into_iter()
            .map(|(id, kind, device, at)| AccountNotice {
                id,
                kind,
                device_key: device.map(|d| B64.encode(d)),
                at,
            })
            .collect(),
        request: signin::request_of(&mut *app.pool.acquire().await?, &name).await?,
    }))
}

/// `POST /v1/account/notices/seen`: this session answered `ids`, for good
/// where it showed the key of its device; the account's others are still
/// told. But a sign-in is answered for all of them by one that was on the
/// account before it and signs its answer.
pub async fn notices_seen(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<NoticesSeen>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    if body.ids.len() > 2 * NOTICES_LISTED as usize {
        return Err(Failure::malformed());
    }
    sqlx::query(
        "INSERT INTO account_notices_seen (notice, session, device_key)
         SELECT n.id, $2, s.proved_device
         FROM account_notices n JOIN account_sessions s ON s.token_hash = $2
         WHERE n.name = $1 AND n.id = ANY($3)
         ON CONFLICT DO NOTHING",
    )
    .bind(&name)
    .bind(bearer_hash(&headers)?)
    .bind(&body.ids)
    .execute(&app.pool)
    .await?;
    if let Some(signature) = &body.signature {
        answer_for_all(&app, &name, &headers, &body.ids, &decode_b64(signature)?).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Has the sign-ins among `ids` answered for every device of `name`, as the
/// asking session's device signed: only those of devices listed after it, or
/// not at all, as whoever signed in could otherwise answer for the person. One that isn't on
/// the account any more answers nothing. The others are told where that
/// changed something.
async fn answer_for_all(
    app: &Arc<App>,
    name: &str,
    headers: &HeaderMap,
    ids: &[i64],
    signature: &[u8],
) -> Result<(), Failure> {
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, name, headers).await?;
    let Some(device) = proved_device(&mut tx, name, headers).await? else {
        return Ok(());
    };
    let key = PublicKey::from_bytes(&device).map_err(|_| Failure::malformed())?;
    verify_notice_answer(&key, signature, &app.config.domain, ids)
        .map_err(|_| Failure::malformed())?;
    let Some(document) = account_document(&mut tx, name).await? else {
        return Ok(());
    };
    let answered = sqlx::query(
        "UPDATE account_notices n SET answered_by = $2 FROM listed_devices l
         WHERE n.name = $1 AND n.kind = 'sign-in' AND n.id = ANY($3) AND n.answered_by IS NULL
           AND l.identity_key = $4 AND l.device_key = $2
           AND l.listed_at < LEAST(n.at, (
               SELECT t.listed_at FROM listed_devices t
               WHERE t.identity_key = $4 AND t.device_key = n.device_key))",
    )
    .bind(name)
    .bind(&device)
    .bind(ids)
    .bind(document.identity_key.as_bytes().as_slice())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if answered > 0 {
        commit_changed(app, tx, document.identity_key).await?;
    }
    Ok(())
}

// -- Signed-in account -----------------------------------------------------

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
    match preview_admitting(&app, &code_hash, None, now).await? {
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

/// The browser's check before another origin posts here (an invite code,
/// an inbox item, a call ticket): any origin may, with a body and no
/// credentials.
pub async fn invite_preflight() -> impl IntoResponse {
    (
        StatusCode::NO_CONTENT,
        [
            (header::ACCESS_CONTROL_ALLOW_METHODS, "POST"),
            (header::ACCESS_CONTROL_ALLOW_HEADERS, "content-type"),
            (header::ACCESS_CONTROL_MAX_AGE, "86400"),
        ],
    )
}

/// Lets a page on any origin read the response. Only for answers that
/// carry nothing about the caller: no cookie or token reaches them.
pub async fn any_origin(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    response
}

/// An API path this server doesn't serve.
pub async fn unknown_path() -> Failure {
    Failure::new(
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "This server has no such API. Update the app and try again.",
    )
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

pub async fn me(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Me>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let (key, quiet, until): (Vec<u8>, bool, Option<i64>) = sqlx::query_as(
        "SELECT identity_key, coalesce(quiet_until > now(), false),
                CASE WHEN isfinite(quiet_until) THEN extract(epoch FROM quiet_until)::bigint END
         FROM home_accounts WHERE name = $1",
    )
    .bind(&name)
    .fetch_one(&app.pool)
    .await?;
    let until = until.and_then(|until| u64::try_from(until).ok());
    Ok(Json(Me {
        name,
        identity_key: B64.encode(key),
        quiet: quiet.then_some(Quiet { until }),
    }))
}

/// `PUT /v1/account/quiet {until}`: the account's devices get no pushes
/// until then, from this server or any that asks it; this server compares
/// the time itself, so they start again with no device open. New sign-ins
/// and a changed password are still told.
pub async fn quiet(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(q): Json<Quiet>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    sqlx::query(
        "UPDATE home_accounts SET quiet_until =
             CASE WHEN $2::bigint IS NULL THEN 'infinity' ELSE to_timestamp($2) END
         WHERE name = $1",
    )
    .bind(&name)
    .bind(q.ends())
    .execute(&app.pool)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/account/quiet`: pushes go again.
pub async fn quiet_over(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    sqlx::query("UPDATE home_accounts SET quiet_until = NULL WHERE name = $1")
        .bind(&name)
        .execute(&app.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The device a session is of, by its public key (unpadded base64url).
#[derive(Deserialize, Serialize, Debug)]
pub struct SessionDevice {
    pub device_key: String,
}

/// Whether the session showed that it holds its device's key.
#[derive(Deserialize, Serialize, Debug)]
pub struct SessionProved {
    pub proved: bool,
}

/// `PUT /v1/account/session`: names the device the asking session is of,
/// which the account's document must list, and answers whether the session
/// showed that it holds that device's key. A server up to 0.6.2 named
/// another for an account that moved here.
pub async fn session_put(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<SessionDevice>,
) -> Result<Json<SessionProved>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let device = device_key(Some(&body.device_key))?.ok_or_else(Failure::malformed)?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let stored: Vec<u8> = sqlx::query_scalar(
        "SELECT i.document FROM home_accounts a JOIN identities i USING (identity_key)
         WHERE a.name = $1",
    )
    .bind(&name)
    .fetch_one(&mut *tx)
    .await?;
    let stored =
        Signed::decode(stored.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let listed = identity::verify_document(&stored).is_ok_and(|d| d.device(&device).is_ok());
    if !listed {
        return Err(Failure::bad_request(
            "Your account doesn't list this device. Sign in again on it.",
        ));
    }
    // A sign-in that showed a device's key stays that device's.
    let other: bool = sqlx::query_scalar(
        "SELECT coalesce(proved_device = device_key AND proved_device <> $2, false)
         FROM account_sessions WHERE token_hash = $1",
    )
    .bind(bearer_hash(&headers)?)
    .bind(device.to_vec())
    .fetch_one(&mut *tx)
    .await?;
    if other {
        return Err(Failure::bad_request(
            "This sign-in is another device's. Sign in again on this one.",
        ));
    }
    // A proof was of the key named before.
    let proved = sqlx::query_scalar(
        "UPDATE account_sessions
         SET device_key = $2,
             made_under = coalesce(made_under, device_key),
             proved_device = CASE WHEN proved_device = $2 AND device_key = $2 THEN $2 END
         WHERE token_hash = $1 RETURNING proved_device IS NOT NULL",
    )
    .bind(bearer_hash(&headers)?)
    .bind(device.to_vec())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(SessionProved { proved }))
}

/// The device's signature for its session
/// (`moose_identity::account::sign_session_proof`), unpadded base64url.
#[derive(Deserialize, Serialize, Debug)]
pub struct SessionProof {
    pub signature: String,
}

/// `PUT /v1/account/session/proof`: shows that the asking session holds the
/// key of the device it names. That key is public, so a sign-in naming it
/// shows nothing. Sending it again changes nothing.
pub async fn session_prove(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<SessionProof>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let session = bearer_hash(&headers)?;
    let signature = decode_b64(&body.signature)?;
    let not_shown = || {
        Failure::bad_request(
            "This device couldn't show that it's the one signed in. Sign in again on it.",
        )
    };
    let named: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT device_key FROM account_sessions WHERE token_hash = $1")
            .bind(&session)
            .fetch_optional(&app.pool)
            .await?
            .flatten();
    let device = named
        .and_then(|k| PublicKey::from_bytes(&k).ok())
        .ok_or_else(not_shown)?;
    verify_session_proof(&device, &signature, &app.config.domain, &session)
        .map_err(|_| not_shown())?;
    // All of it or nothing: a session that has shown its key isn't asked to
    // again, so what follows from it would never be done. And only while the
    // session still names that device. The account's row comes first, as where
    // a device is removed, or each could wait for the other.
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let proved = sqlx::query(
        "UPDATE account_sessions SET proved_device = $2 WHERE token_hash = $1 AND device_key = $2",
    )
    .bind(&session)
    .bind(device.to_vec())
    .execute(&mut *tx)
    .await?;
    if proved.rows_affected() == 0 {
        return Err(not_shown());
    }
    // A sign-in cut short leaves a session of this device's that never
    // showed its key and that the device forgot, which would look like
    // someone else's. Ended, not hidden: it may be theirs. Only the holder
    // of the device's key ends one so, or an older one of the device's, so
    // someone who learned the password ends or hides nothing of the
    // person's; what they made is still told (`settle_own_sign_in`).
    sqlx::query(
        "DELETE FROM account_sessions
         WHERE name = $1 AND device_key = $2
           AND id < (SELECT id FROM account_sessions WHERE token_hash = $3)",
    )
    .bind(&name)
    .bind(device.to_vec())
    .bind(&session)
    .execute(&mut *tx)
    .await?;
    let changed = settle_own_sign_in(&mut tx, &name, &session, &device).await?;
    match changed {
        Some(identity) => commit_changed(&app, tx, identity).await?,
        None => tx.commit().await?,
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Has `session`'s sign-in never told to its own device, which showed its
/// key; names that device in the notice of one that named none, or that a
/// link made under a key only for that; and takes the notice back where that
/// device is on the account, was never taken off it by the person, and has
/// been for as long as a notice is kept: the person's own, signing in again.
/// A newer one is still told, or someone who added theirs by a sign-in could
/// sign in until the notice of the first was pushed out, and take back the
/// rest.
/// Gives the account's key where its devices are to be told of a change.
async fn settle_own_sign_in(
    conn: &mut sqlx::PgConnection,
    name: &str,
    session: &[u8],
    device: &PublicKey,
) -> Result<Option<PublicKey>, Failure> {
    sqlx::query(
        "INSERT INTO account_notices_seen (notice, session, device_key)
         SELECT id, $2, $3 FROM account_notices
         WHERE name = $1 AND kind = 'sign-in' AND session = $2
         ON CONFLICT DO NOTHING",
    )
    .bind(name)
    .bind(session)
    .bind(device.to_vec())
    .execute(&mut *conn)
    .await?;
    let Some(document) = account_document(conn, name).await? else {
        return Ok(None);
    };
    if !on_account(conn, &document, &device.to_vec()).await? {
        return Ok(None);
    }
    // Of a link's, only the notice written with this very session, at one
    // time: whoever signs in later can name the same key, and is told as
    // before. And only a key no device of the account has.
    let named = sqlx::query(
        "WITH named AS (
             UPDATE account_notices n SET device_key = $3
             FROM account_sessions s
             WHERE s.token_hash = $2 AND n.name = $1 AND n.kind = 'sign-in'
               AND (n.session = $2 AND n.device_key IS NULL
                    OR n.device_key = s.made_under AND n.at = s.signed_in_at AND NOT EXISTS (
                        SELECT 1 FROM listed_devices l
                        WHERE l.identity_key = $4 AND l.device_key = n.device_key))
             RETURNING n.id)
         INSERT INTO account_notices_seen (notice, session, device_key)
         SELECT id, $2, $3 FROM named
         ON CONFLICT (notice, session) DO UPDATE SET device_key = EXCLUDED.device_key",
    )
    .bind(name)
    .bind(session)
    .bind(device.to_vec())
    .bind(document.identity_key.as_bytes().as_slice())
    .execute(&mut *conn)
    .await?
    .rows_affected();
    let settled = sqlx::query(
        "DELETE FROM account_notices n USING listed_devices l
         WHERE n.name = $1 AND n.kind = 'sign-in' AND n.session = $2 AND n.device_key = $3
           AND l.identity_key = $4 AND l.device_key = $3
           AND l.listed_at < n.at - make_interval(days => $5)
           AND NOT EXISTS (SELECT 1 FROM signed_out_devices s
                           WHERE s.identity_key = $4 AND s.device_key = $3)",
    )
    .bind(name)
    .bind(session)
    .bind(device.to_vec())
    .bind(document.identity_key.as_bytes().as_slice())
    .bind(KNOWN_DAYS)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    Ok((named + settled > 0).then_some(document.identity_key))
}

/// The device of the asking session, where the session showed that it holds
/// that device's key, the stored document lists it and nobody removed it.
async fn proved_device(
    conn: &mut sqlx::PgConnection,
    name: &str,
    headers: &HeaderMap,
) -> Result<Option<Vec<u8>>, Failure> {
    let device: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT proved_device FROM account_sessions
         WHERE token_hash = $1 AND proved_device = device_key",
    )
    .bind(bearer_hash(headers)?)
    .fetch_optional(&mut *conn)
    .await?;
    let (Some(device), Some(document)) = (device, account_document(conn, name).await?) else {
        return Ok(None);
    };
    Ok(on_account(conn, &document, &device)
        .await?
        .then_some(device))
}

/// Whether `document`, an account's stored one, lists `device` and nobody
/// removed it. Notes the document's listing, so the order is known after:
/// an account from before the table may have no document noted yet.
async fn on_account(
    conn: &mut sqlx::PgConnection,
    document: &identity::Document,
    device: &[u8],
) -> Result<bool, ServerError> {
    if !listed_in(document).iter().any(|d| d == device) {
        return Ok(false);
    }
    crate::identity::note_listed(conn, document).await?;
    let removed: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM removed_devices WHERE identity_key = $1 AND device_key = $2)",
    )
    .bind(document.identity_key.as_bytes().as_slice())
    .bind(device)
    .fetch_one(conn)
    .await?;
    Ok(!removed)
}

/// Of `targets`, those that `asking`, a listed device of this account, may
/// have delete what they keep: the ones listed no earlier than it. Whoever
/// learns the password can add a device of their own, which so erases none
/// of the person's. One this server never saw listed counts as the first.
async fn erasable(
    conn: &mut sqlx::PgConnection,
    identity: &[u8],
    asking: &[u8],
    targets: &[Vec<u8>],
) -> Result<Vec<Vec<u8>>, Failure> {
    Ok(sqlx::query_scalar(
        "SELECT target FROM unnest($3::bytea[]) target
         JOIN listed_devices a ON a.identity_key = $1 AND a.device_key = $2
         LEFT JOIN listed_devices t ON t.identity_key = $1 AND t.device_key = target
         WHERE target <> $2 AND a.turn <= coalesce(t.turn, 0)",
    )
    .bind(identity)
    .bind(asking)
    .bind(targets)
    .fetch_all(conn)
    .await?)
}

/// Whether `asking`, a listed device of this account, may name another
/// server as its home: the account's devices follow there, and then delete
/// what they keep on that server's word. So the rule is the one for that,
/// over every device listed before it: also one taken off the account since,
/// which a later document could list again, but not one that was told to
/// delete what it kept or that signed itself out.
async fn may_move(
    conn: &mut sqlx::PgConnection,
    identity: &[u8],
    asking: &[u8],
) -> Result<bool, ServerError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM listed_devices a
             WHERE a.identity_key = $1 AND a.device_key = $2 AND NOT EXISTS (
                 SELECT 1 FROM listed_devices d
                 WHERE d.identity_key = $1 AND d.turn < a.turn AND NOT d.left_itself
                   AND NOT EXISTS (SELECT 1 FROM removed_devices r
                                   WHERE r.identity_key = $1 AND r.device_key = d.device_key)))",
    )
    .bind(identity)
    .bind(asking)
    .fetch_one(conn)
    .await?)
}

/// Whether `device`, which showed its key, is on the account whose stored
/// document is `document` and may name the server of `to` as its home.
pub(crate) async fn device_may_move(
    pool: &PgPool,
    document: &identity::Document,
    device: &PublicKey,
    to: &address::Address,
) -> Result<bool, ServerError> {
    let mut conn = pool.acquire().await?;
    let device = device.as_bytes().as_slice();
    Ok(on_account(&mut conn, document, device).await?
        && may_move(
            &mut conn,
            document.identity_key.as_bytes().as_slice(),
            device,
        )
        .await?
        && signin::move_allowed(
            &mut conn,
            document.identity_key.as_bytes().as_slice(),
            device,
            to,
        )
        .await?)
}

/// Refuses naming the server of `to` as the account's home unless the asking
/// session's device `may_move_now` and its person showed a way in for that.
async fn check_move(
    conn: &mut sqlx::PgConnection,
    name: &str,
    headers: &HeaderMap,
    to: &address::Address,
) -> Result<(), Failure> {
    let device = may_move_now(conn, name, headers).await?;
    let identity: Vec<u8> =
        sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
            .bind(name)
            .fetch_one(&mut *conn)
            .await?;
    if !signin::move_allowed(conn, &identity, &device, to).await? {
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            "Moving your account needs your password, a passkey or your recovery key. Update the app, then move it again.",
        ));
    }
    Ok(())
}

/// The asking session's device, which showed its key and `may_move`; refused
/// for any other, and while a new password waits.
async fn may_move_now(
    conn: &mut sqlx::PgConnection,
    name: &str,
    headers: &HeaderMap,
) -> Result<Vec<u8>, Failure> {
    signin::none_waits(conn, name, "move your account").await?;
    let asking = proved_device(conn, name, headers)
        .await?
        .ok_or_else(|| not_a_proved_device("move it"))?;
    let identity: Vec<u8> =
        sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
            .bind(name)
            .fetch_one(&mut *conn)
            .await?;
    if !may_move(conn, &identity, &asking).await? {
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            "Another device was on this account before this one, so this one can't move it. Move it from the one you've had longest, or change your keys first.",
        ));
    }
    Ok(asking)
}

/// The refusal of what only a device of the account may ask.
fn not_a_proved_device(what: &str) -> Failure {
    Failure::new(
        StatusCode::FORBIDDEN,
        ErrorCode::NotPermitted,
        &format!(
            "Only a device on this account can {what}. Update the app and open it again, or sign in again on this device."
        ),
    )
}

/// The most devices of one account kept as removed.
const MAX_REMOVED: i64 = 1000;

/// What `POST /v1/account/remove-device` did.
#[derive(Deserialize, Serialize, Debug)]
pub struct DeviceRemoved {
    /// Whether the device deletes what it kept; else it's only signed out.
    pub erases: bool,
}

/// The device to remove, and the recovery key's order that it deletes what
/// it kept (`moose_identity::account::RecoveryOrder`), unpadded base64url. A
/// server up to 0.8.1 passes over the order.
#[derive(Deserialize, Serialize, Debug)]
pub struct DeviceRemoval {
    pub device_key: String,
    #[serde(default)]
    pub recovery: Option<String>,
}

/// `POST /v1/account/remove-device`: the person removes a device, as
/// another one says that is on the account and showed it holds its key.
/// The device is signed out, and deletes what it kept if it was listed no
/// earlier than the one asking (`erasable`) or the account's recovery key
/// orders it, which no one has who only signed in; else it also keeps its
/// remote-wipe share, without which it couldn't open that. It deletes on this word alone:
/// a document that leaves it out, whoever stored it, only signs it out. The
/// account's document changes separately, and may leave the device out
/// already. A server up to 0.8.0 answers 204, and has every one delete.
pub async fn remove_device(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<DeviceRemoval>,
) -> Result<Json<DeviceRemoved>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let device = device_key(Some(&body.device_key))?.ok_or_else(Failure::malformed)?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    // The password alone, or another device's public key, asks for nothing
    // that can't be undone.
    let asking = proved_device(&mut tx, &name, &headers)
        .await?
        .ok_or_else(|| not_a_proved_device("remove another"))?;
    if asking == device.to_vec() {
        return Err(Failure::bad_request("This is the device you're using."));
    }
    signin::take_off(&mut tx, &name, &[device.to_vec()], Some(&asking)).await?;
    let (identity, kept): (Vec<u8>, i64) = sqlx::query_as(
        "SELECT a.identity_key,
                (SELECT count(*) FROM removed_devices r WHERE r.identity_key = a.identity_key)
         FROM home_accounts a WHERE a.name = $1",
    )
    .bind(&name)
    .fetch_one(&mut *tx)
    .await?;
    let ordered = match &body.recovery {
        Some(order) => {
            let session = bearer_hash(&headers)?;
            check_order(
                &app,
                &mut tx,
                &name,
                RecoveryOrder::Erase(&device),
                order,
                &session,
            )
            .await?;
            true
        }
        None => false,
    };
    let erases = ordered
        || !erasable(&mut tx, &identity, &asking, &[device.to_vec()])
            .await?
            .is_empty();
    if erases {
        if kept >= MAX_REMOVED {
            return Err(Failure::bad_request(
                "This account removed too many devices. Change your keys instead.",
            ));
        }
        sqlx::query(
            "INSERT INTO removed_devices (identity_key, device_key) VALUES ($1, $2)
             ON CONFLICT DO NOTHING",
        )
        .bind(&identity)
        .bind(device.to_vec())
        .execute(&mut *tx)
        .await?;
    }
    if erases {
        sqlx::query("DELETE FROM device_locks WHERE name = $1 AND device_key = $2")
            .bind(&name)
            .bind(device.to_vec())
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM account_sessions WHERE name = $1 AND device_key = $2")
        .bind(&name)
        .bind(device.to_vec())
        .execute(&mut *tx)
        .await?;
    let identity =
        PublicKey::from_bytes(&identity).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let events = app.events.clone();
    told::commit_and_tell(&app.pool, tx, async move {
        events.devices_revoked(identity, vec![device]);
    })
    .await?;
    Ok(Json(DeviceRemoved { erases }))
}

/// Devices of an account, by their public keys (unpadded base64url).
#[derive(Deserialize, Serialize, Debug)]
pub struct AccountDevices {
    /// Those that came in by a passkey, a password or a link, and whose
    /// sign-in holds or that keep a remote-wipe share here and weren't
    /// signed out. The identity key alone makes a device neither, though it
    /// can list any.
    pub signed_in: Vec<String>,
    /// Those the person removed.
    pub removed: Vec<String>,
    /// Those that a document stored by a device signed in to the account
    /// left out, never one that a document only brought here did.
    pub signed_out: Vec<String>,
    /// Of all these and the listed ones, those that the asking device may
    /// have delete what they kept (`remove_device`).
    pub erasable: Vec<String>,
    /// Whether the asking device may move the account (`move_put`).
    pub may_move: bool,
}

/// `GET /v1/account/devices` (session required).
pub async fn devices(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<AccountDevices>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let encoded = |keys: Vec<Vec<u8>>| keys.iter().map(|k| B64.encode(k)).collect();
    let signed_in: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT device_key FROM account_sessions
         WHERE name = $1 AND device_key IS NOT NULL
           AND (expires_at > now() OR proved_device = device_key)
         UNION SELECT l.device_key FROM device_locks l JOIN home_accounts a USING (name)
         WHERE l.name = $1 AND NOT EXISTS (
             SELECT 1 FROM signed_out_devices s
             WHERE s.identity_key = a.identity_key AND s.device_key = l.device_key)",
    )
    .bind(&name)
    .fetch_all(&app.pool)
    .await?;
    let removed = sqlx::query_scalar(
        "SELECT device_key FROM removed_devices JOIN home_accounts USING (identity_key)
         WHERE name = $1",
    )
    .bind(&name)
    .fetch_all(&app.pool)
    .await?;
    let signed_out: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT device_key FROM signed_out_devices JOIN home_accounts USING (identity_key)
         WHERE name = $1",
    )
    .bind(&name)
    .fetch_all(&app.pool)
    .await?;
    let mut conn = app.pool.acquire().await?;
    let (mut can_erase, mut can_move) = (Vec::new(), false);
    if let Some(asking) = proved_device(&mut conn, &name, &headers).await?
        && let Some(document) = account_document(&mut conn, &name).await?
    {
        let identity = document.identity_key.as_bytes().as_slice();
        let mut all = listed_in(&document);
        all.extend(signed_in.iter().chain(&signed_out).cloned());
        all.sort();
        all.dedup();
        can_erase = erasable(&mut conn, identity, &asking, &all).await?;
        can_move = may_move(&mut conn, identity, &asking).await?;
    }
    Ok(Json(AccountDevices {
        signed_in: encoded(signed_in),
        removed: encoded(removed),
        signed_out: encoded(signed_out),
        erasable: encoded(can_erase),
        may_move: can_move,
    }))
}

/// A session of the account, as its person sees it.
#[derive(Deserialize, Serialize, Debug)]
pub struct AccountSession {
    pub id: i64,
    /// The device its sign-in named, if any: a claim, unless `proved`.
    pub device_key: Option<String>,
    /// Whether it showed that it holds that device's key. Apps up to 0.8.0
    /// never do.
    pub proved: bool,
    /// Whether it is the one asking.
    pub current: bool,
    /// When it signed in and was last used, in seconds since 1970. Of the
    /// use only the day is known: this is its midday (UTC), the same day
    /// nearly everywhere, or its start while that is still to come. The one
    /// asking is used now.
    pub created: i64,
    pub used: i64,
    /// The device that signed it in, where one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_by: Option<String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct AccountSessions {
    pub sessions: Vec<AccountSession>,
}

/// `GET /v1/account/sessions`: the account's sessions, the last used first,
/// and those of devices that may still come back (`signin::renew`).
pub async fn sessions(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<AccountSessions>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    type Row = (i64, Option<Vec<u8>>, bool, bool, i64, i64, Option<Vec<u8>>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, device_key, coalesce(proved_device = device_key, false), token_hash = $2,
                extract(epoch FROM signed_in_at)::bigint,
                extract(epoch FROM CASE
                    WHEN token_hash = $2 THEN now()
                    WHEN used_at = signed_in_at THEN signed_in_at
                    ELSE GREATEST(signed_in_at, date_trunc('day', used_at, 'UTC') + CASE
                        WHEN now() - date_trunc('day', used_at, 'UTC') < interval '12 hours'
                        THEN interval '0' ELSE interval '12 hours' END)
                END)::bigint AS used, linked_by
         FROM account_sessions
         WHERE name = $1 AND (expires_at > now() OR proved_device = device_key)
         ORDER BY used DESC, id DESC",
    )
    .bind(&name)
    .bind(bearer_hash(&headers)?)
    .fetch_all(&app.pool)
    .await?;
    let sessions = rows
        .into_iter()
        .map(
            |(id, device, proved, current, created, used, linked_by)| AccountSession {
                id,
                device_key: device.map(|d| B64.encode(d)),
                proved,
                current,
                created,
                used,
                linked_by: linked_by.map(|d| B64.encode(d)),
            },
        )
        .collect();
    Ok(Json(AccountSessions { sessions }))
}

/// `DELETE /v1/account/sessions/{id}`: ends one, as a device says that is on
/// the account and showed it holds its key. A sign-in that showed the key of
/// a device on the account since before the asking one stays: whoever learned
/// the password can add a device, which so doesn't sign the person's out. Ending
/// it again changes nothing. It takes no device off the account
/// (`remove_device`).
pub async fn session_end(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let Some(asking) = proved_device(&mut tx, &name, &headers).await? else {
        return Err(not_a_proved_device("end another sign-in"));
    };
    let proved: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT proved_device FROM account_sessions WHERE id = $1 AND name = $2",
    )
    .bind(id)
    .bind(&name)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    if let (Some(device), Some(document)) = (proved, account_document(&mut tx, &name).await?)
        && device != asking
        && on_account(&mut tx, &document, &device).await?
    {
        let identity = document.identity_key.as_bytes().as_slice();
        if erasable(&mut tx, identity, &asking, &[device])
            .await?
            .is_empty()
        {
            return Err(Failure::new(
                StatusCode::FORBIDDEN,
                ErrorCode::NotPermitted,
                "That device was on your account before this one. Remove it in Settings › Privacy and security instead.",
            ));
        }
    }
    // With every other one of a device that showed its key there: it would
    // come back by any of them.
    let ended: Vec<(bool, Option<Vec<u8>>)> = sqlx::query_as(
        "DELETE FROM account_sessions WHERE name = $2 AND (id = $1 OR proved_device = (
             SELECT proved_device FROM account_sessions
             WHERE id = $1 AND name = $2 AND proved_device = device_key))
         RETURNING token_hash = $3, device_key",
    )
    .bind(id)
    .bind(&name)
    .bind(bearer_hash(&headers)?)
    .fetch_all(&mut *tx)
    .await?;
    // Of a listed device also where it never showed its key: it may be the
    // only sign-in that one has.
    let listed = listed_devices(&mut tx, &name).await?;
    let off = ended.iter().filter_map(|(_, device)| device.clone());
    let off: Vec<_> = off.filter(|d| listed.contains(d)).collect();
    signin::take_off(&mut tx, &name, &off, Some(&asking)).await?;
    if ended.iter().any(|(own, _)| *own) {
        return Err(Failure::bad_request("This is the device you're using."));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Where an account's home is, by its document of this version.
#[derive(Deserialize, Serialize, Debug)]
pub struct Move {
    pub address: String,
    pub version: u64,
}

/// `PUT /v1/account/move`: the person moves their account to `address`, or
/// keeps it here, as a device signed in to it says. The account's other
/// devices take another address only once this is said, so another server is
/// named only by a device that `may_move`.
pub async fn move_put(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Move>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let address = address::Address::parse(&body.address).map_err(|_| Failure::malformed())?;
    let version = i64::try_from(body.version).map_err(|_| Failure::malformed())?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let own = format!("{name}@{}", app.config.domain);
    if address.to_string() != own {
        if *address.host() == app.config.domain {
            return Err(Failure::bad_request(&format!(
                "Your account here is {own}."
            )));
        }
        check_move(&mut tx, &name, &headers, &address).await?;
        note_removal(&mut tx, &name).await?;
    }
    announce(&mut *tx, &name, &address, version).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Keeps that the account `name` is at `address`, by a document of
/// `version`, as a device signed in to it says.
async fn announce(
    db: impl sqlx::PgExecutor<'_>,
    name: &str,
    address: &address::Address,
    version: i64,
) -> Result<(), ServerError> {
    sqlx::query(
        "INSERT INTO announced_moves (identity_key, address, version)
         SELECT identity_key, $2, $3 FROM home_accounts WHERE name = $1
         ON CONFLICT (identity_key) DO UPDATE
           SET address = excluded.address, version = excluded.version",
    )
    .bind(name)
    .bind(address.to_string())
    .bind(version)
    .execute(db)
    .await?;
    Ok(())
}

/// What devices signed in to an account said of it here.
#[derive(Deserialize, Serialize, Debug, PartialEq)]
pub struct AccountWord {
    /// Whether one of them removed the device asked about.
    pub removed: bool,
    /// Where the person moved the account, or kept it.
    pub moved_to: Option<String>,
    /// The version of the document that did: an older word than a device's
    /// own document says nothing of what came after.
    pub version: Option<i64>,
    /// Whether the account was deleted here, so that it can't be made again.
    #[serde(default)]
    pub closed: bool,
}

/// `GET /.well-known/moose/word/{identity}/{device}`: what devices signed
/// in to the account with this identity key said of it and of that device
/// (both keys unpadded base64url). A document alone doesn't show it: the
/// identity key signs any. Any site may read it.
pub async fn account_word(
    State(app): State<Arc<App>>,
    Path((identity, device)): Path<(String, String)>,
) -> Result<Json<AccountWord>, Failure> {
    let (identity, device) = (decode_b64(&identity)?, decode_b64(&device)?);
    let (removed, moved_to, version, closed) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM removed_devices WHERE identity_key = $1 AND device_key = $2),
                m.address, m.version,
                EXISTS (SELECT 1 FROM closed_identities WHERE key_hash = sha256($1))
         FROM (SELECT 1) one LEFT JOIN announced_moves m ON m.identity_key = $1",
    )
    .bind(identity)
    .bind(device)
    .fetch_one(&app.pool)
    .await?;
    Ok(Json(AccountWord {
        removed,
        moved_to,
        version,
        closed,
    }))
}

/// `POST /v1/account/sign-out`: ends the asking session. With the device's
/// signature the device leaves: every session of its goes, and its right to
/// come back. Without, only this token ends where the session showed a
/// device's key, as somebody may have copied it.
pub async fn sign_out(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Option<Json<signin::Ordered>>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let session = bearer_hash(&headers)?;
    let answer = match &body {
        Some(Json(ordered)) => Some(ordered.take(&app).await?),
        None => None,
    };
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    if let Some(answer) = answer {
        let device = answer
            .by_asking(&app, &mut tx, &name, &headers, DeviceOrder::SignOut)
            .await?;
        let off = std::slice::from_ref(&device);
        signin::take_off(&mut tx, &name, off, Some(&device)).await?;
        // Every one of the device's, or it would come back by another.
        sqlx::query("DELETE FROM account_sessions WHERE name = $1 AND proved_device = $2")
            .bind(&name)
            .bind(&device)
            .execute(&mut *tx)
            .await?;
    } else if proved_device(&mut tx, &name, &headers).await?.is_some() {
        sqlx::query("UPDATE account_sessions SET expires_at = now() WHERE token_hash = $1")
            .bind(&session)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("DELETE FROM account_sessions WHERE token_hash = $1")
            .bind(&session)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn vault_list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<VaultItems>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let rows: Vec<(String, Vec<u8>, i64)> = sqlx::query_as(
        "SELECT item, ciphertext, version FROM vault_items WHERE name = $1 ORDER BY item",
    )
    .bind(&name)
    .fetch_all(&app.pool)
    .await?;
    let items = rows
        .into_iter()
        .map(|(item, ciphertext, version)| VaultItem {
            item,
            ciphertext: B64.encode(ciphertext),
            version,
        })
        .collect();
    Ok(Json(VaultItems { items }))
}

/// Tells the account's connected devices to read it again, so what one
/// changes shows on all of them while they are open.
fn account_changed(app: &App, identity: PublicKey) {
    app.events.send(Outgoing::to_identity(
        identity,
        pb::event::Event::InboxChanged(pb::InboxChanged {}),
    ));
}

/// Commits `tx`, and has [`account_changed`] run once it is stored.
async fn commit_changed(
    app: &Arc<App>,
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    identity: PublicKey,
) -> Result<(), sqlx::Error> {
    let owner = app.clone();
    told::commit_and_tell(&app.pool, tx, async move {
        account_changed(&owner, identity);
    })
    .await
}

pub async fn vault_put(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(item): Path<String>,
    Json(body): Json<VaultPut>,
) -> Result<Response, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let item = check_item(&item)?;
    // Set with the password or passkey they open with, and only with proof
    // of who does: a session alone may not change them.
    if item == "wrap/password" || item.starts_with("wrap/passkey/") {
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            "That changes only with the password or passkey it belongs to.",
        ));
    }
    let ciphertext = decode_b64(&body.ciphertext)?;
    if ciphertext.len() > MAX_ITEM_BYTES {
        return Err(Failure::bad_request("A vault item holds at most 256 KiB."));
    }
    let mut tx = app.pool.begin().await?;
    // The account's row is locked, so concurrent creates cannot pass the cap.
    lock_account(&mut tx, &name, &headers).await?;
    // The recovery key's own word, which nobody without the key changes.
    if item == "wrap/recovery/identity" {
        let order = RecoveryOrder::Account(&ciphertext);
        let signature = body.recovery.as_deref().unwrap_or_default();
        let session = bearer_hash(&headers)?;
        check_order(&app, &mut tx, &name, order, signature, &session).await?;
    }
    let others: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(length(ciphertext)), 0)::bigint FROM vault_items
         WHERE name = $1 AND item <> $2",
    )
    .bind(&name)
    .bind(&item)
    .fetch_one(&mut *tx)
    .await?;
    let total: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(length(ciphertext)), 0)::bigint FROM vault_items WHERE name = $1",
    )
    .bind(&name)
    .fetch_one(&mut *tx)
    .await?;
    // A write that doesn't grow the vault is taken even past the cap.
    let after = others as usize + ciphertext.len();
    if after > MAX_VAULT_BYTES && after > total as usize {
        return Err(Failure::bad_request("The vault is full."));
    }
    let written: Option<i64> = if body.version == 0 {
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM vault_items WHERE name = $1")
            .bind(&name)
            .fetch_one(&mut *tx)
            .await?;
        if count >= MAX_ITEMS {
            return Err(Failure::bad_request("The vault is full."));
        }
        sqlx::query_scalar(
            "INSERT INTO vault_items (name, item, ciphertext, version) VALUES ($1, $2, $3, 1)
             ON CONFLICT DO NOTHING RETURNING version",
        )
        .bind(&name)
        .bind(&item)
        .bind(&ciphertext)
        .fetch_optional(&mut *tx)
        .await?
    } else {
        sqlx::query_scalar(
            "UPDATE vault_items SET ciphertext = $3, version = version + 1
             WHERE name = $1 AND item = $2 AND version = $4 RETURNING version",
        )
        .bind(&name)
        .bind(&item)
        .bind(&ciphertext)
        .bind(body.version)
        .fetch_optional(&mut *tx)
        .await?
    };
    if let Some(version) = written {
        let identity: Vec<u8> =
            sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
                .bind(&name)
                .fetch_one(&mut *tx)
                .await?;
        match PublicKey::from_bytes(&identity) {
            Ok(identity) => commit_changed(&app, tx, identity).await?,
            Err(_) => tx.commit().await?,
        }
        return Ok(Json(VaultPutResult { version }).into_response());
    }
    let current: Option<(Vec<u8>, i64)> =
        sqlx::query_as("SELECT ciphertext, version FROM vault_items WHERE name = $1 AND item = $2")
            .bind(&name)
            .bind(&item)
            .fetch_optional(&mut *tx)
            .await?;
    let conflict = Conflict {
        code: code_name(ErrorCode::StaleHead),
        message: "This changed on another device. The app will merge and save again.".into(),
        current: current.map(|(c, version)| VaultItem {
            item: item.clone(),
            ciphertext: B64.encode(c),
            version,
        }),
    };
    Ok((StatusCode::CONFLICT, Json(conflict)).into_response())
}

#[derive(Deserialize, Serialize, Debug)]
pub struct SessionRequest {
    /// The linked device's public key, base64url.
    pub device_key: String,
    /// The asking device's order for it (`DeviceOrder::Link`). An app up to
    /// 0.15.2 sends none, and is asked to update.
    #[serde(flatten)]
    pub ordered: Option<signin::Ordered>,
}

/// `POST /v1/account/sessions`: a device on the account asks, by a fresh
/// signature, for a session for a device it is linking, naming that device
/// so removing it ends the session. The token goes to the new device sealed,
/// through the link relay.
pub async fn session_for_device(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<SessionRequest>,
) -> Result<Json<SessionBody>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let device = device_key(Some(&body.device_key))?.ok_or_else(Failure::malformed)?;
    let Some(ordered) = &body.ordered else {
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            "Update the app on this device to link another.",
        ));
    };
    let answer = ordered.take(&app).await?;
    let mut tx = app.pool.begin().await?;
    // Under the account's lock, so a key change or removal that ended the
    // asking session meanwhile refuses this.
    lock_account(&mut tx, &name, &headers).await?;
    let stored: Vec<u8> = sqlx::query_scalar(
        "SELECT i.document FROM home_accounts a JOIN identities i USING (identity_key)
         WHERE a.name = $1",
    )
    .bind(&name)
    .fetch_one(&mut *tx)
    .await?;
    let stored =
        Signed::decode(stored.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let known =
        KnownIdentity::first_seen(&stored).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    signin::none_waits(&mut tx, &name, "link the device").await?;
    // Only a device on the account links another, by its key: a sign-in
    // alone, which someone may have copied, makes no other.
    let order = moose_identity::account::DeviceOrder::Link(&device);
    let asking = answer
        .by_asking(&app, &mut tx, &name, &headers, order)
        .await?;
    if known.document().revoked.contains(&device) {
        return Err(Failure::bad_request(
            "That device was removed from this account.",
        ));
    }
    // A device being linked is new: a session naming a listed device would
    // outlive the removal of the device that asked for it.
    if known.document().device(&device).is_ok() {
        return Err(Failure::bad_request(
            "That device is already on this account.",
        ));
    }
    let token = new_session(&mut tx, &name, Some(device)).await?;
    sqlx::query("UPDATE account_sessions SET linked_by = $2 WHERE token_hash = $1")
        .bind(token_hash(&token)?)
        .bind(&asking)
        .execute(&mut *tx)
        .await?;
    let session = bearer_hash(&headers)?;
    note_sign_in(&mut tx, &name, &session, Some(device)).await?;
    commit_sign_in(&app, tx, &name, &session).await?;
    Ok(Json(SessionBody { token, name }))
}

/// The most characters in the name of a device newly listed through
/// `PUT /v1/account/identity`. A document that comes with a sign-in isn't
/// checked, so apps cut the names they show.
const MAX_DEVICE_NAME: usize = 64;

fn nameable(name: &str) -> bool {
    name.chars().count() <= MAX_DEVICE_NAME && !name.chars().any(char::is_control)
}

/// `PUT /v1/account/identity`: stores a new version of the account's own
/// identity document. It must verify and keep the stored identity key and
/// recovery key (else 403), name this account or a server it moves to, as
/// a device that `may_move` says (else 403), and be exactly one version
/// above the stored document (else 409 with the stored one, for the device
/// to apply its change to and send again).
pub async fn identity_put(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<IdentityPut>,
) -> Result<Response, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let presented =
        Signed::decode(decode_b64(&body.document)?.as_slice()).map_err(|_| Failure::malformed())?;
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let stored: Vec<u8> = sqlx::query_scalar(
        "SELECT i.document FROM home_accounts a JOIN identities i USING (identity_key)
         WHERE a.name = $1 FOR UPDATE OF i",
    )
    .bind(&name)
    .fetch_one(&mut *tx)
    .await?;
    let stored_signed =
        Signed::decode(stored.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let mut known = KnownIdentity::first_seen(&stored_signed)
        .map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let current = known.document().clone();
    match known.offer_document(&presented) {
        Ok(_) | Err(IdentityError::StaleVersion) | Err(IdentityError::VersionConflict) => {}
        Err(
            IdentityError::NotCurrentIdentity
            | IdentityError::RecoveryMismatch
            | IdentityError::Disputed,
        ) => {
            return Err(Failure::new(
                StatusCode::FORBIDDEN,
                ErrorCode::NotPermitted,
                "This document isn't this account's identity, or changes its recovery key without the current recovery key's signature.",
            ));
        }
        Err(_) => return Err(Failure::malformed()),
    }
    let document = identity::verify_document(&presented).map_err(|_| Failure::malformed())?;
    // A document may name another server: the identity moved its home
    // there, and its devices here send the moved document so this server
    // serves it. One naming this server names this account.
    let own = format!("{name}@{}", app.config.domain);
    if *document.address.host() == app.config.domain && document.address.to_string() != own {
        return Err(Failure::bad_request(&format!(
            "The identity document must name {own}, or the server your account moved to."
        )));
    }
    if document.version != current.version + 1 {
        let conflict = IdentityConflict {
            code: code_name(ErrorCode::StaleHead),
            message:
                "Your account changed on another device. The app will apply this change again."
                    .into(),
            current: B64.encode(&stored),
        };
        return Ok((StatusCode::CONFLICT, Json(conflict)).into_response());
    }
    if *document.address.host() != app.config.domain && document.address != current.address {
        check_move(&mut tx, &name, &headers, &document.address).await?;
    }
    // A device names itself, and the account's others show that name. Those
    // listed before stay as they are.
    if document.devices.iter().any(|d| {
        let listed = |c: &identity::Device| c.device_key == d.device_key && c.label == d.label;
        !nameable(&d.label) && !current.devices.iter().any(listed)
    }) {
        return Err(Failure::bad_request(&format!(
            "A device's name holds at most {MAX_DEVICE_NAME} characters, on one line."
        )));
    }
    // While the stored document still lists it.
    let asking = proved_device(&mut tx, &name, &headers).await?;
    let revoked = signin::taken_off(&current, &document);
    // A new recovery key is taken only with the change its predecessor
    // signed, which `offer_document` followed above.
    crate::identity::update_stored_document(&mut tx, &document, &presented).await?;
    if document.recovery != current.recovery || document.address != current.address {
        crate::helpers::forget(&mut tx, &name).await?;
    }
    if document.recovery != current.recovery {
        crate::helpers::replaced(&mut tx, &name).await?;
    }
    for listing in [&current, &document] {
        crate::identity::note_listed(&mut tx, listing).await?;
    }
    crate::identity::forget_other_move(&mut *tx, &document).await?;
    if document.address.to_string() == own {
        // Its devices that followed it elsewhere come back on this word.
        announce(&mut *tx, &name, &document.address, document.version as i64).await?;
    }
    // A removal ends the removed devices' sessions here, and every other
    // session that names no device the document lists (none, or one
    // being linked or signing in), since any of them could have come
    // from the removed one's, except the one asking: a device removing
    // another is not it. A link or sign-in under way starts again.
    signin::take_off(&mut tx, &name, &revoked, asking.as_deref()).await?;
    if document.recovery != current.recovery {
        way_in_shown(&mut tx, &name).await?;
    }
    let listed: Vec<Vec<u8>> = document
        .devices
        .iter()
        .map(|d| d.device_key.to_vec())
        .collect();
    if !revoked.is_empty() {
        sqlx::query(
            "DELETE FROM account_sessions
             WHERE name = $1
               AND (device_key = ANY($2)
                    OR (token_hash <> $3 AND (device_key IS NULL OR NOT device_key = ANY($4))))",
        )
        .bind(&name)
        .bind(&revoked)
        .bind(bearer_hash(&headers)?)
        .bind(&listed)
        .execute(&mut *tx)
        .await?;
        // A device that signs itself out no longer stands before the others.
        crate::identity::mark_left_itself(
            &mut tx,
            document.identity_key.as_bytes().as_slice(),
            asking.as_deref(),
            &revoked,
        )
        .await?;
        // A device signed in to the account left these out.
        sqlx::query(
            "INSERT INTO signed_out_devices (identity_key, device_key)
             SELECT $1, unnest($2::bytea[]) ON CONFLICT DO NOTHING",
        )
        .bind(document.identity_key.as_bytes().as_slice())
        .bind(&revoked)
        .execute(&mut *tx)
        .await?;
        // A removed device's shares go, so neither it nor a copy of what
        // it stores opens again where remote wipe was on: only for one the
        // asking device may have delete that, and for itself.
        if let Some(asking) = &asking {
            let identity = document.identity_key.as_bytes().as_slice();
            let mut shut = erasable(&mut tx, identity, asking, &revoked).await?;
            shut.extend(revoked.iter().filter(|d| *d == asking).cloned());
            sqlx::query("DELETE FROM device_locks WHERE name = $1 AND device_key = ANY($2)")
                .bind(&name)
                .bind(&shut)
                .execute(&mut *tx)
                .await?;
        }
    }
    let (identity, owner) = (document.identity_key, app.clone());
    let removed = document.revoked.difference(&current.revoked);
    let removed: Vec<PublicKey> = removed.copied().collect();
    told::commit_and_tell(&app.pool, tx, async move {
        owner.events.devices_revoked(identity, removed);
        account_changed(&owner, identity);
    })
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// -- Changing keys -----------------------------------------------------------

/// Starts a key change: the new passkey's creation options when
/// `display_name` is given, and OPAQUE's registration response when
/// `password_request` is. At least one is needed, since the change
/// replaces every way into the account with these.
#[derive(Deserialize, Serialize, Debug, Default)]
pub struct RotateStart {
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub password_request: Option<String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct RotateStarted {
    pub ceremony: String,
    #[serde(default)]
    pub passkey: Option<CreationChallengeResponse>,
    #[serde(default)]
    pub password_response: Option<String>,
}

/// Finishes a key change. `statement` is the `RotationStatement` signed
/// by the account's recovery key, `document` the new identity's first
/// document (listing only the device making the change), and `vault` every
/// vault item again, under the new vault key: it replaces the whole vault.
/// The credentials are those the start asked for, each one present exactly
/// when it was asked for.
#[derive(Deserialize, Serialize, Debug)]
pub struct RotateFinish {
    pub ceremony: String,
    #[serde(default)]
    pub credential: Option<RegisterPublicKeyCredential>,
    #[serde(default)]
    pub upload: Option<String>,
    pub statement: String,
    pub document: String,
    pub vault: Vec<VaultWrite>,
}

#[derive(Serialize, Deserialize)]
struct PendingRotation {
    name: String,
    user_handle: Uuid,
    passkey: Option<PasskeyRegistration>,
    password: bool,
}

/// The largest key-change request: the whole vault travels in it.
pub const MAX_ROTATE_BYTES: usize = 8 * 1024 * 1024;

/// `POST /v1/account/rotate/start` (session required).
pub async fn rotate_start(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<RotateStart>,
) -> Result<Json<RotateStarted>, Failure> {
    limit(&app, peer, &headers)?;
    let name = signed_in(&app.pool, &headers).await?;
    if body.display_name.is_none() && body.password_request.is_none() {
        return Err(Failure::bad_request(
            "Make a new passkey or a new password to change keys.",
        ));
    }
    // A new user handle, so the old passkeys name no account here even
    // where a provider still offers them.
    let user_handle = Uuid::from_bytes(random_bytes());
    let mut options = None;
    let mut state = None;
    if let Some(display_name) = &body.display_name {
        let (started, registration) =
            start_discoverable_registration(&app, user_handle, &name, display_name)?;
        options = Some(started);
        state = Some(registration);
    }
    let password_response = match &body.password_request {
        Some(request) => {
            let request = RegistrationRequest::<Suite>::deserialize(&decode_b64(request)?)
                .map_err(|_| Failure::malformed())?;
            let started =
                ServerRegistration::<Suite>::start(&app.accounts.opaque, request, name.as_bytes())
                    .map_err(|_| Failure::malformed())?;
            Some(B64.encode(started.message.serialize()))
        }
        None => None,
    };
    let pending = PendingRotation {
        name: name.clone(),
        user_handle,
        passkey: state,
        password: password_response.is_some(),
    };
    let pending = serde_json::to_vec(&pending).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let ceremony = put_ceremony(&app.pool, "rotate", Some(&name), &pending).await?;
    Ok(Json(RotateStarted {
        ceremony,
        passkey: options,
        password_response,
    }))
}

/// Checks that `signature` (unpadded base64url) is `order` by the recovery
/// key that `name`'s document pins, for the session that is kept here as
/// `session`.
pub(crate) async fn check_order(
    app: &App,
    conn: &mut sqlx::PgConnection,
    name: &str,
    order: RecoveryOrder<'_>,
    signature: &str,
    session: &[u8],
) -> Result<(), Failure> {
    let document = account_document(conn, name)
        .await?
        .ok_or_else(|| ServerError::Corrupt("an account without a document".into()))?;
    order
        .verify(
            &document.recovery.sign_key,
            &decode_b64(signature)?,
            &app.config.domain,
            session,
        )
        .map_err(|_| not_recovery_key())
}

fn not_recovery_key() -> Failure {
    Failure::new(
        StatusCode::FORBIDDEN,
        ErrorCode::NotPermitted,
        "That isn't this account's recovery key.",
    )
}

/// `POST /v1/account/rotate/finish` (session required, by the account that
/// started the ceremony). In one transaction: stores the new identity's
/// document and moves the account to it, replaces every passkey and the
/// password with the new credentials, replaces the vault, and deletes
/// every other session. The asking session stays, naming the new device.
pub async fn rotate_finish(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<RotateFinish>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let asking = bearer_hash(&headers)?;
    let statement = Signed::decode(decode_b64(&body.statement)?.as_slice())
        .map_err(|_| Failure::malformed())?;
    let presented =
        Signed::decode(decode_b64(&body.document)?.as_slice()).map_err(|_| Failure::malformed())?;
    let items = parse_vault(&body.vault)?;
    let (owner, state) = take_ceremony(&app.pool, "rotate", &body.ceremony).await?;
    if owner.as_deref() != Some(name.as_str()) {
        return Err(Failure::new(
            StatusCode::BAD_REQUEST,
            ErrorCode::NotFound,
            "This sign-in took too long. Start again.",
        ));
    }
    let pending: PendingRotation =
        serde_json::from_slice(&state).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let passkey = match (&pending.passkey, &body.credential) {
        (Some(state), Some(credential)) => Some(
            app.accounts
                .webauthn
                .finish_passkey_registration(credential, state)
                .map_err(|_| Failure::sign_in_failed())?,
        ),
        (None, None) => None,
        _ => {
            return Err(Failure::bad_request(
                "Send the credentials the change began with.",
            ));
        }
    };
    let record = match (pending.password, &body.upload) {
        (true, Some(upload)) => {
            let upload = RegistrationUpload::<Suite>::deserialize(&decode_b64(upload)?)
                .map_err(|_| Failure::malformed())?;
            Some(
                ServerRegistration::<Suite>::finish(upload)
                    .serialize()
                    .to_vec(),
            )
        }
        (false, None) => None,
        _ => {
            return Err(Failure::bad_request(
                "Send the credentials the change began with.",
            ));
        }
    };

    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let stored: Vec<u8> = sqlx::query_scalar(
        "SELECT i.document FROM home_accounts a JOIN identities i USING (identity_key)
         WHERE a.name = $1 FOR UPDATE OF i",
    )
    .bind(&name)
    .fetch_one(&mut *tx)
    .await?;
    let stored =
        Signed::decode(stored.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let mut known =
        KnownIdentity::first_seen(&stored).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    let current = known.document().clone();
    // Only the recovery key the stored document pins can move the identity,
    // and only away from the key the account has now (`offer_rotation`
    // refuses any other old key).
    match known.offer_rotation(&statement) {
        Ok(identity::Change::Rotated { .. }) => {}
        _ => return Err(not_recovery_key()),
    }
    if known.offer_document(&presented).is_err() {
        return Err(Failure::bad_request(
            "The new document must be signed by the new key and keep the recovery key.",
        ));
    }
    let document = known.document().clone();
    if identity::version_leaps(document.version, now_seconds()) {
        return Err(Failure::bad_request(crate::community::CLOCK_MAY_BE_WRONG));
    }
    if document.address != current.address {
        return Err(Failure::bad_request(&format!(
            "The identity document must name {}.",
            current.address
        )));
    }
    let [device] = document.devices.as_slice() else {
        return Err(Failure::bad_request(
            "The new document lists only the device changing keys.",
        ));
    };
    let device = device.device_key;
    let taken: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = $1)")
            .bind(document.identity_key.as_bytes().as_slice())
            .fetch_one(&mut *tx)
            .await?;
    if taken {
        return Err(Failure::bad_request("Make new keys and try again."));
    }
    crate::identity::store(&mut *tx, &document, &presented, None).await?;
    crate::identity::note_listed(&mut tx, &document).await?;
    sqlx::query("INSERT INTO identity_rotations (old_identity_key, statement) VALUES ($1, $2)")
        .bind(current.identity_key.as_bytes().as_slice())
        .bind(statement.encode_to_vec())
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE home_accounts SET identity_key = $2, user_handle = $3, opaque_record = $4
         WHERE name = $1",
    )
    .bind(&name)
    .bind(document.identity_key.as_bytes().as_slice())
    .bind(pending.user_handle.as_bytes().as_slice())
    .bind(record)
    .execute(&mut *tx)
    .await?;
    crate::helpers::forget(&mut tx, &name).await?;
    // New keys answer whatever was done with the old ones, but not who has
    // the recovery key, which stays.
    sqlx::query("DELETE FROM account_notices WHERE name = $1 AND kind <> $2")
        .bind(&name)
        .bind(crate::helpers::GIVEN)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM passkeys WHERE name = $1")
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    if let Some(passkey) = &passkey {
        insert_passkey(&mut tx, &name, passkey).await?;
    }
    sqlx::query("DELETE FROM vault_items WHERE name = $1")
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    for (item, ciphertext) in items {
        sqlx::query(
            "INSERT INTO vault_items (name, item, ciphertext, version) VALUES ($1, $2, $3, 1)",
        )
        .bind(&name)
        .bind(item)
        .bind(ciphertext)
        .execute(&mut *tx)
        .await?;
    }
    // Sign-ins and key changes under way began with the old credentials.
    sqlx::query("DELETE FROM ceremonies WHERE name = $1")
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    // Every other device's remote-wipe shares go with its sessions; the
    // asking device's follow it to its new device key.
    let old_device: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT device_key FROM account_sessions WHERE token_hash = $1")
            .bind(&asking)
            .fetch_one(&mut *tx)
            .await?;
    sqlx::query("DELETE FROM device_locks WHERE name = $1 AND device_key IS DISTINCT FROM $2")
        .bind(&name)
        .bind(&old_device)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE device_locks SET device_key = $2 WHERE name = $1")
        .bind(&name)
        .bind(device.to_vec())
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM account_sessions WHERE name = $1 AND token_hash <> $2")
        .bind(&name)
        .bind(&asking)
        .execute(&mut *tx)
        .await?;
    way_in_shown(&mut tx, &name).await?;
    note_removal(&mut tx, &name).await?;
    // Its new key is still to be shown.
    sqlx::query(
        "UPDATE account_sessions SET device_key = $2, proved_device = NULL WHERE token_hash = $1",
    )
    .bind(&asking)
    .bind(device.to_vec())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// -- Public identity documents --------------------------------------------

/// The answer where there is nothing, in words: a private server's Caddy
/// answers 404 with none to who comes without its door, and an app that gets
/// one asks about the door again.
pub(crate) fn no_such_thing() -> Response {
    let nothing = "There is nothing here by that name.";
    Failure::new(StatusCode::NOT_FOUND, ErrorCode::NotFound, nothing).into_response()
}

/// `GET /.well-known/moose/rotation/{key}`: the statement that moved the
/// identity key `key` (unpadded base64url) of an account here to another,
/// as protobuf bytes, signed by that identity's recovery key. A device of
/// the old key checks it against the recovery key its own document pins.
/// Any site may read it.
pub async fn rotation_statement(State(app): State<Arc<App>>, Path(key): Path<String>) -> Response {
    let Ok(key) = B64.decode(&key) else {
        return no_such_thing();
    };
    let statement: Result<Option<Vec<u8>>, sqlx::Error> =
        sqlx::query_scalar("SELECT statement FROM identity_rotations WHERE old_identity_key = $1")
            .bind(key)
            .fetch_optional(&app.pool)
            .await;
    match statement {
        Ok(Some(bytes)) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/x-protobuf")],
            bytes,
        )
            .into_response(),
        Ok(None) => no_such_thing(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// `GET /.well-known/moose/id/{name}`: the newest identity document of a
/// user whose home is this server, as protobuf bytes. Any site may read it.
pub async fn identity_document(State(app): State<Arc<App>>, Path(name): Path<String>) -> Response {
    // Names are stored lowercase; one that cannot exist is simply not found.
    let name = address::parse_name(&name).unwrap_or_default();
    let document: Result<Option<Vec<u8>>, sqlx::Error> = sqlx::query_scalar(
        "SELECT i.document FROM home_accounts a JOIN identities i ON i.identity_key = a.identity_key
         WHERE a.name = $1",
    )
    .bind(&name)
    .fetch_optional(&app.pool)
    .await;
    match document {
        Ok(Some(bytes)) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/x-protobuf"),
                (header::CACHE_CONTROL, "max-age=300"),
            ],
            bytes,
        )
            .into_response(),
        Ok(None) => no_such_thing(),
        Err(e) => Failure::from(e).into_response(),
    }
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
