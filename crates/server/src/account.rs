//! Home accounts: the chain of signed steps that says which devices an
//! account has (`steps`), how one is made (`making`), the ways into it (`ways`),
//! its devices' sessions, its renewal, the encrypted vault and what its
//! devices are told.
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
use moose_identity::account::Suite;
use moose_identity::address;
use moose_log::community::{Hash, invite_code_hash};
use moose_log::wait;
use moose_proto::Message;
use moose_proto::v1::{self as pb, ErrorCode};
use opaque_ke::{
    CredentialFinalization, CredentialRequest, RegistrationRequest, RegistrationUpload,
    ServerLogin, ServerLoginParameters, ServerRegistration, ServerSetup,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::error::{ApiError, ServerError};
use crate::gateway::{client_ip, now_seconds};
use crate::json::Json;
use crate::limits::ClientLimiter;
use crate::{App, Outgoing, community, db, random_bytes, told};

pub mod changes;
pub mod device_lock;
pub mod doors;
pub mod link;
pub mod making;
pub mod notices;
pub mod operator;
pub mod places;
pub mod renew;
pub mod sessions;
pub mod steps;
pub mod vault;
pub mod ways;
use changes::read_account;
pub(crate) use making::{made_by_invite, not_shut_out, preview_invite, signed_up_openly};
pub(crate) use sessions::{bearer_hash, device_of, lock_account, signed_in};
use steps::LoginError;
use vault::Wraps;
use ways::OpaqueStarted;
pub use ways::WRONG_PASSWORDS_PER_NAME;

const CEREMONY_MINUTES: i32 = 5;
const OPAQUE_SETUP: &str = "opaque_server_setup";

pub struct Accounts {
    opaque: ServerSetup<Suite>,
    /// Sign-in and registration attempts per client network: 10 a minute.
    by_client: ClientLimiter,
    /// Challenges per client network, as many again: each sign-in takes one.
    challenges: ClientLimiter,
    wrong: ways::WrongPasswords,
    open: making::OpenSignUps,
    /// The link relay's limits and wake-ups.
    pub(crate) link: link::Relay,
    /// Remote-wipe unlock attempts per client network: 60 an hour.
    pub(crate) device_lock_limits: ClientLimiter,
}

impl Accounts {
    /// Loads the OPAQUE server key, making it on first start.
    pub async fn load(pool: &PgPool) -> Result<Self, ServerError> {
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
            opaque,
            by_client: ClientLimiter::new(10.0 / 60.0, 20.0),
            challenges: ClientLimiter::new(10.0 / 60.0, 20.0),
            wrong: ways::WrongPasswords::new(),
            open: making::OpenSignUps::default(),
            link: link::Relay::default(),
            device_lock_limits: ClientLimiter::new(60.0 / 3600.0, 60.0),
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
            "That didn't work. Check your name, password and account code, and try again.",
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
                status: match error.code {
                    ErrorCode::NotPermitted | ErrorCode::DeviceRevoked => StatusCode::FORBIDDEN,
                    ErrorCode::StaleHead => StatusCode::CONFLICT,
                    ErrorCode::RateLimited => StatusCode::TOO_MANY_REQUESTS,
                    _ => StatusCode::BAD_REQUEST,
                },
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

/// A public key, unpadded base64url.
pub(crate) fn key(text: &str) -> Result<PublicKey, Failure> {
    PublicKey::from_bytes(&decode_b64(text)?).map_err(|_| Failure::malformed())
}

// -- Ceremonies -------------------------------------------------------------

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

/// A ceremony's state, which goes on.
async fn look_at_ceremony(pool: &PgPool, kind: &str, id: &str) -> Result<Vec<u8>, Failure> {
    let state: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT state FROM ceremonies WHERE id = $1 AND kind = $2 AND expires_at > now()",
    )
    .bind(decode_b64(id)?)
    .bind(kind)
    .fetch_optional(pool)
    .await?;
    state.ok_or_else(too_long)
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
    row.ok_or_else(too_long)
}

fn too_long() -> Failure {
    Failure::new(
        StatusCode::BAD_REQUEST,
        ErrorCode::NotFound,
        "This sign-in took too long. Start again.",
    )
}

// -- Shared steps ---------------------------------------------------------

pub(crate) fn limit(app: &App, peer: SocketAddr, headers: &HeaderMap) -> Result<(), Failure> {
    let ip = client_ip(app.config.behind_proxy, peer, headers);
    app.accounts
        .by_client
        .take(ip, Instant::now())
        .map_err(Failure::limited)
}

/// The canonical (lowercase) form of a login name.
pub(crate) fn check_name(name: &str) -> Result<String, Failure> {
    address::parse_name(name).map_err(|_| {
        Failure::bad_request(
            "A sign-in name has 1 to 32 lowercase letters, digits, dots, dashes or underscores, starting and ending with a letter or digit.",
        )
    })
}

/// An API path this server doesn't serve.
pub async fn unknown_path() -> Failure {
    Failure::new(
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "This server has no such API. Update the app and try again.",
    )
}

/// Tells the account's connected devices to read it again, so what one
/// changes shows on all of them while they are open.
pub(crate) fn account_changed(app: &App, identity: PublicKey) {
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

/// The answer where there is nothing, in words: a private server's Caddy
/// answers 404 with none to who comes without its door, and an app that gets
/// one asks about the door again.
pub(crate) fn no_such_thing() -> Response {
    let nothing = "There is nothing here by that name.";
    Failure::new(StatusCode::NOT_FOUND, ErrorCode::NotFound, nothing).into_response()
}
