//! Errors a client meets. Each carries a code, a message that says what to
//! do next, and a reference that matches the server's log line, so a person
//! reporting a problem can quote it.

use moose_log::community::Hub;
use moose_proto::v1::{self as pb, ErrorCode, Signed};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    /// With `SpaceMoved`: where the space's log names its hub now.
    pub moved_to: Option<Box<Hub>>,
    /// With `DeviceRevoked` at sign-in: the document that leaves it out.
    pub newest_document: Option<Box<Signed>>,
    /// With `RateLimited` to a change of a group: when to come back.
    pub wait_ms: u32,
    /// With `RateLimited` to a text slow mode holds back: when it may go.
    pub slow_mode_seconds: u32,
    /// With `NotFound` to a message: its files can't be attached.
    pub files_missing: bool,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            moved_to: None,
            newest_document: None,
            wait_ms: 0,
            slow_mode_seconds: 0,
            files_missing: false,
        }
    }

    pub fn malformed() -> Self {
        Self::new(
            ErrorCode::Malformed,
            "The app sent something this server can't read. Update the app and try again.",
        )
    }

    pub fn not_a_member() -> Self {
        Self::new(
            ErrorCode::NotAMember,
            "You're not a member of this server yet. Join with an invite first.",
        )
    }

    pub fn not_permitted() -> Self {
        Self::new(
            ErrorCode::NotPermitted,
            "You don't have permission to do that. Ask a server admin.",
        )
    }

    pub fn banned() -> Self {
        Self::new(ErrorCode::Banned, "You're banned from this server.")
    }

    pub fn internal() -> Self {
        Self::new(
            ErrorCode::Internal,
            "Something went wrong on this server. Try again in a moment.",
        )
    }

    /// What someone is told whose request failed with `e`.
    pub fn failed(e: &ServerError) -> Self {
        // PostgreSQL's code for a disk without room.
        let full = |e: &sqlx::Error| {
            e.as_database_error()
                .is_some_and(|e| e.code().as_deref() == Some("53100"))
        };
        match e {
            ServerError::Database(e) if full(e) => Self::new(
                ErrorCode::Internal,
                "This server's disk is full, so nothing new can be stored. Ask its owner to make room.",
            ),
            _ => Self::internal(),
        }
    }

    /// A write to, or the opening of, a conversation still moving here.
    pub fn landing() -> Self {
        Self::new(
            ErrorCode::SpaceMoving,
            "This conversation is moving to this server. The app will open it here in a moment.",
        )
    }

    /// A conversation set aside here (`ServerError::SetAside`).
    pub fn set_aside() -> Self {
        Self::new(
            ErrorCode::Unavailable,
            "This server can't read this conversation's history right now. Ask the server's owner to look at its log.",
        )
    }

    /// The error as sent, with a fresh reference that is logged beside the
    /// cause.
    pub fn to_proto(&self, cause: &str) -> pb::Error {
        let reference = format!("{:08x}", u32::from_le_bytes(crate::random_bytes()));
        if self.code == ErrorCode::Internal {
            tracing::error!(reference, code = ?self.code, cause, "request failed");
        } else {
            tracing::info!(reference, code = ?self.code, cause, "request refused");
        }
        self.referred(reference)
    }

    /// The error of another server, passed on: whatever failed did so there.
    pub fn passed_on(&self, cause: &str) -> pb::Error {
        let reference = format!("{:08x}", u32::from_le_bytes(crate::random_bytes()));
        tracing::info!(reference, code = ?self.code, cause, "request refused by another server");
        self.referred(reference)
    }

    fn referred(&self, reference: String) -> pb::Error {
        pb::Error {
            code: self.code as i32,
            message: self.message.clone(),
            reference,
            moved_domain: self
                .moved_to
                .as_ref()
                .map(|h| h.domain.to_string())
                .unwrap_or_default(),
            moved_space: self.moved_to.as_ref().map_or(0, |h| h.space),
            newest_document: self.newest_document.as_deref().cloned(),
            wait_ms: self.wait_ms,
            slow_mode_seconds: self.slow_mode_seconds,
            files_missing: self.files_missing,
        }
    }
}

/// A failure inside the server (database, invariant). It is logged with its
/// cause and reaches the client as [`ApiError::failed`].
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("database: {0}")]
    Database(#[from] sqlx::Error),
    #[error("stored data is corrupt: {0}")]
    Corrupt(String),
    /// A conversation whose stored log doesn't replay (spaces.rs).
    #[error("space {0} is set aside, since its stored log doesn't replay")]
    SetAside(u64),
    #[error("Valkey at MOOSE_VALKEY_URL: {0}")]
    Valkey(String),
    #[error(
        "another moosed serves this database, and only one may. Stop the other one, or give this one a database of its own"
    )]
    Served,
    /// Attachments' files on disk.
    #[error("file storage: {0}")]
    Files(#[from] std::io::Error),
    /// Settings that can't work together, or a folder that can't be used.
    #[error("{0}")]
    Config(String),
}
