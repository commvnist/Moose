//! Errors shared by message wire checks, reports and encryption.

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EncryptionError {
    #[error("malformed MLS or envelope data")]
    Malformed,
    #[error("the credential does not name an account and this device's key")]
    BadCredential,
    #[error("a device in the group is not entitled by the log at the commit's head")]
    NotEntitled,
    #[error("the commit names no log head, or one this device has not replayed")]
    UnknownHead,
    #[error("the message was sealed at epoch {0}, before the group's current one")]
    StaleEpoch(u64),
    #[error(
        "the group has not yet been committed at the newest log entry that changes who can view it"
    )]
    BehindLog,
    #[error("no key for epoch {0}")]
    NoEpochKey(u64),
    #[error("the group does not carry channel {0} now")]
    NotCarried(u64),
    #[error("the message does not open or its signature does not verify")]
    BadMessage,
    #[error("the message seals to more than 64 KiB")]
    TooLarge,
    #[error("this device holds no epoch key the keyring request asks for")]
    NothingToShare,
    #[error("this device's part of the welcome lacks keys that the group's tree gives it")]
    KeysWithheld,
    #[error("the welcome is for no key package this device holds")]
    NotWelcomed,
    #[error("a device's key package isn't valid before {0} (Unix seconds)")]
    NotValidYet(u64),
    #[error("a device's key package ran out at {0} (Unix seconds)")]
    RanOut(u64),
    #[error("MLS: {0}")]
    Mls(String),
}
