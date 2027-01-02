//! Attachments: sealed files the apps upload over HTTPS and attach to
//! messages. The server never holds a file's key; it stores the sealed bytes
//! under `MOOSE_MEDIA_DIR`, named by the blob id, and serves them to
//! whoever holds the read secret, while the message naming them is stored.
//!
//! Every blob counts against the server-wide media cap (`media_usage`) from
//! `CreateUpload` until it is removed or marked for deletion; that total
//! changes only in the transactions that change whether a blob counts, each
//! under the `media_usage` row's lock, taken before any blob row's.
//!
//! Anyone with an account here may start a conversation, so files outside
//! the community leave a part of the cap to it (`COMMUNITY_PART`), and what
//! one person, or the copies from one other server, may hold of the rest is
//! a multiple of what is still free there: while there is plenty nobody
//! meets it, and nobody can take the last of it.

pub mod library;
pub(crate) mod passes;
pub mod pieces;
pub mod sent;
pub mod sets;
pub mod shares;
pub mod uploaders;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use axum::body::Body;
use axum::extract::{ConnectInfo, Path as UrlPath, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use futures_util::StreamExt;
use moose_crypto::keys::PublicKey;
use moose_log::attachment::{padme, sealed_len};
use moose_log::permissions::Permissions;
use moose_log::wait;
use moose_proto::v1::{self as pb, ErrorCode};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use tokio::io::AsyncWriteExt;

use crate::App;
use crate::allowances::{Allowance, Wait, What};
use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};
use crate::gateway::now_seconds;
use crate::identity::Session;
use crate::limits::Limiter;
use crate::shares::{Holder, NoRoom, Shares, Taken};
use crate::uploaders::{MARK_BYTES, Marks, uploaded_by};
use library::Libraries;
use pieces::PieceRange;

/// Files a message may carry.
pub const MAX_ATTACHMENTS: usize = 10;
/// Uploads one identity may hold that aren't attached yet.
pub const MAX_UNATTACHED: i64 = 20;
/// How long an upload token works.
pub const TOKEN_SECONDS: u64 = 3600;
/// A blob not attached this long after its upload started is deleted.
pub const UNATTACHED_SECONDS: u64 = 24 * 3600;
/// Attaching refuses a blob started this long ago, so no message takes a
/// file the sweep may be deleting.
pub const ATTACH_WITHIN_SECONDS: u64 = 23 * 3600;
/// Uploads an identity may start an hour, in bytes, when the file limit is
/// small: 1 GiB.
const ALLOWANCE_BYTES: f64 = 1024.0 * 1024.0 * 1024.0;

/// The owner is told once the files fill this much of the cap, and again
/// only after they filled less than `QUIET_AGAIN` of it.
const NEARLY_FULL: f64 = 0.8;
const QUIET_AGAIN: f64 = 0.75;

const OUT_OF_SPACE: &str = "This server is out of space for files. Ask its owner for more room.";
const SHARE_USED: &str = "You've used your share of this server's space for files. Files you sent in conversations count for up to 60 days, even if someone else deletes them. Delete some of them yourself, or ask its owner for more room.";
const GONE: &str = "That file is already gone.";

/// An upload its token still opens.
struct Upload {
    size: u64,
    uploader: Vec<u8>,
    /// Bytes counted of one sent in pieces.
    received: u64,
    complete: bool,
}

/// Who starts an upload: a signed-in device, or (decision record 0006) an
/// unnamed member paying with UPLOAD tokens, who attaches or removes it
/// with the attach secret it is given.
#[derive(Clone, Copy)]
pub enum Uploader<'a> {
    Signed(&'a Session),
    Sealed(&'a crate::sealed::Tokens),
}

pub struct Media {
    pool: PgPool,
    dir: PathBuf,
    /// The largest file, sealed.
    max_sealed: u64,
    /// The largest file, in megabytes, as people are told.
    max_file_mb: u64,
    /// The largest library file in force, before padding and sealed.
    max_library_file: u64,
    max_library_sealed: u64,
    /// Bytes of library uploads each identity may start.
    library_allowance: Allowance,
    /// All files together, sealed.
    cap: u64,
    /// Upload bytes each identity may start.
    allowance: Allowance,
    /// What one holds at most, refilled each hour.
    per_hour: f64,
    /// This server's alone, the same in each of its processes
    /// ([`Media::beside`]).
    secret: [u8; 32],
    /// What files outside the community may take of the cap.
    pub shares: Arc<Shares>,
    /// Whether the owner was told that the cap is nearly full.
    nearly_full: AtomicBool,
}

/// Where a file asked for is.
enum Readable {
    /// Kept under this id.
    At(Vec<u8>),
    Nowhere,
    /// Not looked for: the network asked for too many that aren't here, and
    /// may ask again in this many seconds.
    Later(u64),
}

/// What [`Media::note_missing`] did with a file.
#[derive(Debug, PartialEq, Eq)]
pub enum Noted {
    /// Noted: its bytes are still to be fetched.
    Missing,
    /// The copy holds it already, or has it noted.
    Known,
    /// Nowhere to note it until files left here are deleted: tried again.
    Busy,
}

/// What [`Media::store_copy`] did with a file's bytes.
#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub enum CopiedFile {
    Stored,
    /// The copy lacks it no more: stored meanwhile, or its message went.
    NotMissing,
    NoRoom,
}

/// A blob a copy lacks: a message it stored carries the file, and its bytes
/// are still to be fetched. No upload is both, as none is attached once
/// removed. `removed` keeps it out of `media_usage`, and has a version that
/// doesn't know it delete the row.
macro_rules! lacked {
    () => {
        "removed AND message > 0 AND NOT doomed"
    };
}
pub(crate) use lacked;

/// Blob `$1` left behind by an earlier copy, its message gone and its space
/// `$2` or no longer here.
macro_rules! left_behind {
    () => {
        "id = $1 AND message IS NULL AND attached_at IS NOT NULL AND NOT doomed
           AND (space = $2 OR (space <> 0 AND NOT EXISTS (SELECT 1 FROM spaces WHERE id = blobs.space)))"
    };
}

/// How the `token_hash` of a file a copy brought from its hub ends, after
/// the id the file has there: no upload's token hashes to it.
pub(crate) const BROUGHT: &[u8; 16] = b"copied from hub.";
/// A blob id from its hex form in a path.
pub(crate) fn blob_id(hex: &str) -> Option<[u8; 16]> {
    unhex(hex)
}

/// `N` bytes from their hex form.
pub(crate) fn unhex<const N: usize>(hex: &str) -> Option<[u8; N]> {
    if hex.len() != 2 * N {
        return None;
    }
    let mut id = [0u8; N];
    for (i, b) in id.iter_mut().enumerate() {
        *b = u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(id)
}

pub(crate) fn hex(id: &[u8]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

fn i(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

/// Who was given `token` for an upload to a conversation.
fn uploader_in(token: &str) -> Option<PublicKey> {
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(token);
    PublicKey::from_bytes(token.ok()?.get(32..)?).ok()
}

fn sha256(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

fn status(code: StatusCode, message: &str) -> Response {
    crate::account::Failure::new(
        code,
        match code {
            StatusCode::NOT_FOUND => ErrorCode::NotFound,
            StatusCode::UNAUTHORIZED => ErrorCode::NotAuthenticated,
            StatusCode::FORBIDDEN => ErrorCode::NotPermitted,
            StatusCode::PAYLOAD_TOO_LARGE => ErrorCode::TooLarge,
            StatusCode::INSUFFICIENT_STORAGE => ErrorCode::Unavailable,
            StatusCode::BAD_REQUEST => ErrorCode::Malformed,
            _ => ErrorCode::Internal,
        },
        message,
    )
    .into_response()
}

impl Media {
    /// Checks the settings agree and that files can be written to `dir`,
    /// by writing and removing a probe file there.
    pub async fn open(
        pool: PgPool,
        dir: PathBuf,
        max_file_mb: u64,
        max_library_file_mb: u64,
        cap_gb: u64,
        secret: [u8; 32],
        bus: Option<Arc<crate::bus::Bus>>,
    ) -> Result<Self, ServerError> {
        let (max_sealed, cap) = limits(max_file_mb, cap_gb)?;
        // A name of its own, so processes starting together on one folder
        // never delete each other's probe.
        let probe = dir.join(format!(".probe-{}", hex(&crate::random_bytes::<8>())));
        let written = async {
            tokio::fs::write(&probe, b"probe").await?;
            tokio::fs::remove_file(&probe).await
        }
        .await;
        if let Err(e) = written {
            let owner = owner_of(&dir);
            return Err(ServerError::Config(format!(
                "files can't be written to MOOSE_MEDIA_DIR ({}, {owner}): {e}; \
                 make it writable by the user moosed runs as",
                dir.display()
            )));
        }
        let shares = Shares::new(pool.clone(), &dir, cap, bus).await?;
        let per_hour = ALLOWANCE_BYTES.max(2.0 * max_sealed as f64);
        let max_library_file = Libraries::largest(max_library_file_mb, cap);
        let max_library_sealed = sealed_len(padme(max_library_file));
        let library_per_hour = library::FILES_PER_HOUR * max_library_sealed as f64;
        Ok(Self {
            pool,
            dir,
            max_sealed,
            max_file_mb,
            max_library_file,
            max_library_sealed,
            library_allowance: Allowance::everywhere(What::LibraryUploads, library_per_hour),
            cap,
            secret,
            allowance: Allowance::everywhere(What::Uploads, per_hour),
            per_hour,
            shares,
            nearly_full: AtomicBool::new(false),
        })
    }

    fn path(&self, id: &[u8]) -> PathBuf {
        self.dir.join(hex(id))
    }

    /// The id of the row and the file `space` keeps file `id` under where
    /// another space here holds that id. No one else can tell it, or a hub
    /// could list it too and leave the file no place.
    fn beside(&self, space: i64, id: &[u8]) -> Vec<u8> {
        sha256(&[&self.secret[..], &space.to_be_bytes(), id].concat())[..16].to_vec()
    }

    fn part(&self, id: &[u8]) -> PathBuf {
        self.dir.join(format!("{}.part", hex(id)))
    }

    /// Gives the whole file `part` its name `to`, for good: the folder is
    /// written out too, or a power cut could leave the file under its old
    /// name, though the database says it is here.
    async fn settle(&self, part: &Path, to: &Path) -> std::io::Result<()> {
        tokio::fs::rename(part, to).await?;
        #[cfg(unix)]
        tokio::fs::File::open(&self.dir).await?.sync_all().await?;
        Ok(())
    }

    /// Where `space`'s copier writes a file before it is its copy's: a name
    /// of its own, so copiers given the same id never write over another's.
    pub fn copy_part(&self, id: &[u8], space: i64) -> PathBuf {
        self.dir.join(format!("{}.{space:x}.part", hex(id)))
    }

    /// Charges `bytes` of sealed uploads to `member`'s upload allowance, if
    /// it holds them: as many as signed in ([`Media::costs`]).
    pub(crate) async fn charge(
        &self,
        tx: &mut sqlx::PgConnection,
        member: &PublicKey,
        bytes: u64,
    ) -> Result<bool, sqlx::Error> {
        let used: i64 = sqlx::query_scalar("SELECT bytes FROM media_usage")
            .fetch_one(&mut *tx)
            .await?;
        let amount = self.costs(bytes, used as u64);
        Ok(self.allowance.take(tx, member, amount).await?.is_ok())
    }

    /// Whether `size` more bytes of copies from `from` fit within the share
    /// they may hold; `account` is the member of the community the copy is
    /// charged to, if one is.
    pub async fn takes_copies(
        &self,
        from: &str,
        account: Option<&PublicKey>,
        size: u64,
    ) -> Result<bool, ServerError> {
        let from = Holder::Server(from, account);
        self.shares.fit(&from, size, now_seconds()).await
    }

    /// As [`Media::takes_copies`], and counts them as held there, if they do.
    pub async fn take_copy(
        &self,
        from: &str,
        account: Option<&PublicKey>,
        size: u64,
    ) -> Result<Option<Taken>, ServerError> {
        let from = Holder::Server(from, account);
        Ok(self.shares.take(&from, size, now_seconds()).await?.ok())
    }

    /// Tells the owner, once, that `used` bytes nearly fill the cap.
    fn note_filled(&self, used: u64) {
        let filled = used as f64 / self.cap as f64;
        if filled >= NEARLY_FULL {
            if !self.nearly_full.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    used,
                    cap = self.cap,
                    "files fill four fifths of the media cap; once it is full no file is taken. Raise MOOSE_MEDIA_MAX_GB if the disk has room"
                );
            }
        } else if filled < QUIET_AGAIN {
            self.nearly_full.store(false, Ordering::Relaxed);
        }
    }

    /// Starts an upload: checks the member may attach files in the channel
    /// (a sealed one: its tokens pay for its size), the size, the cap, and
    /// a signed-in member's unattached uploads and allowance and, outside
    /// the community, their share of the space; `member` says whether they
    /// belong to it. A library has a size limit, an allowance and a share of
    /// the cap of its own ([`library`]), and takes uploads signed in alone.
    pub async fn create(
        &self,
        app: &App,
        community: &CommunityService,
        who: Uploader<'_>,
        member: bool,
        c: &pb::CreateUpload,
        now: u64,
    ) -> Result<pb::UploadReady, Failure> {
        if c.read_hash.len() != 32 || c.size == 0 {
            return Err(ApiError::malformed().into());
        }
        // Held until it is stored, as every write is: also a sealed one's
        // community may have moved.
        let _gate = community.write_gate().await?;
        let library = community.is_library(c.channel).await;
        let max_sealed = if library {
            self.max_library_sealed
        } else {
            self.max_sealed
        };
        let paid = match who {
            Uploader::Signed(session) => {
                let may = c.payment.is_none()
                    && app
                        .delivery
                        .may_send(community, session, c.channel, now)
                        .await
                    && community
                        .channel_permissions(&session.identity, c.channel, now)
                        .await
                        .contains(Permissions::ATTACH_FILES);
                if !may {
                    return Err(ApiError::not_permitted().into());
                }
                None
            }
            Uploader::Sealed(tokens) => {
                // A conversation sends signed in; and files beside this
                // server's community count in their sender's share, below,
                // while nobody knows whose a sealed one is.
                if community.space() != 0 {
                    return Err(ApiError::malformed().into());
                }
                // Who publishes is known, and an upload of hundreds of
                // MiB would take as many tokens.
                if library {
                    return Err(crate::sealed::signed_in_only().into());
                }
                if c.size > self.max_sealed {
                    return Err(self.too_large(false).into());
                }
                Some(
                    crate::sealed::check(
                        tokens,
                        community,
                        c.payment.as_ref(),
                        moose_crypto::tokens::Class::Upload,
                        0,
                        moose_crypto::tokens::tokens_for_upload(c.size),
                        now,
                    )
                    .await?,
                )
            }
        };
        if c.size > max_sealed {
            return Err(self.too_large(library).into());
        }
        // A library's files are published a set at a time, and only there.
        if library == c.set.is_empty()
            || !(c.set.is_empty() || c.set.len() == 16)
            || (c.list && c.set.is_empty())
        {
            return Err(ApiError::malformed().into());
        }
        let mut share = None;
        if let Uploader::Signed(session) = who
            && community.space() != 0
        {
            let holder = Holder::Person(&session.identity, member);
            share = match self.shares.take(&holder, c.size, now).await? {
                Ok(taken) => Some(taken),
                Err(no) => {
                    let why = match no {
                        NoRoom::Full => OUT_OF_SPACE,
                        NoRoom::Share => SHARE_USED,
                    };
                    return Err(ApiError::new(ErrorCode::Unavailable, why).into());
                }
            };
        }
        let marks = match who {
            Uploader::Signed(session) => Some(self.shares.uploaders.marks(&session.identity).await),
            Uploader::Sealed(_) => None,
        };
        let libraries = match library {
            true => Some(library::places(app).await?),
            false => None,
        };
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        // Before the total, as the set's locks come first ([`sets`]).
        let set = match who {
            Uploader::Signed(session) if !c.set.is_empty() => {
                let most = app.config.max_release_files;
                Some(sets::admit(&mut tx, community, session, c, most, now).await?)
            }
            _ => None,
        };
        let used: i64 = sqlx::query_scalar("SELECT bytes FROM media_usage FOR UPDATE")
            .fetch_one(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        let mut token = crate::random_bytes::<32>().to_vec();
        // A sealed upload was paid for in full; its uploader is its secret.
        let (uploader, attach_secret) = match (who, &marks) {
            (Uploader::Signed(session), Some(marks)) => {
                // A release's files wait for its set, which has a limit of
                // its own.
                let waiting: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM blobs
                     WHERE uploader = ANY($1) AND attached_at IS NULL AND NOT removed AND NOT doomed
                       AND file_set IS NULL AND (complete OR token_expires > $2)",
                )
                .bind(&marks.theirs)
                .bind(i(now))
                .fetch_one(&mut *tx)
                .await
                .map_err(ServerError::from)?;
                if set.is_none() && waiting >= MAX_UNATTACHED {
                    return Err(ApiError::new(
                        ErrorCode::RateLimited,
                        "Send or remove the files you've added first.",
                    )
                    .into());
                }
                let uploader = if community.is_conversation() {
                    // For `put`, which only has the token: of that, the row
                    // keeps a hash.
                    token.extend_from_slice(session.identity.as_bytes());
                    marks.newest().to_vec()
                } else {
                    session.identity.to_vec()
                };
                (uploader, Vec::new())
            }
            _ => {
                let secret: [u8; 32] = crate::random_bytes();
                (
                    crate::sealed::uploader_of(&secret)?.to_vec(),
                    secret.to_vec(),
                )
            }
        };
        if let Some(libraries) = &libraries {
            let mut held = 0;
            for (space, channels) in libraries {
                held += Libraries::used(&mut tx, *space, channels).await?;
            }
            // Never past three quarters of the cap, so that chat goes on.
            if held.saturating_add(c.size) > Libraries::most(self.cap)
                || (used as u64).saturating_add(c.size) > self.cap / 4 * 3
            {
                tracing::warn!(
                    held,
                    used,
                    cap = self.cap,
                    "a library upload was refused: libraries have their share of the media cap"
                );
                return Err(ApiError::new(ErrorCode::Unavailable, library::FULL).into());
            }
        }
        if (used as u64).saturating_add(c.size) > self.cap {
            tracing::warn!(
                used,
                cap = self.cap,
                "an upload was refused: the media cap is full"
            );
            return Err(ApiError::new(ErrorCode::Unavailable, OUT_OF_SPACE).into());
        }
        if let Uploader::Signed(session) = who {
            let (allowance, costs) = if library {
                (&self.library_allowance, c.size as f64)
            } else {
                (&self.allowance, self.costs(c.size, used as u64))
            };
            allowance
                .take(&mut tx, &session.identity, costs)
                .await?
                .map_err(|Wait(wait)| {
                    ApiError::new(
                        ErrorCode::RateLimited,
                        format!(
                            "That's a lot to upload at once. Try again {}.",
                            wait::after(wait)
                        ),
                    )
                })?;
        }
        let blob: [u8; 16] = crate::random_bytes();
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token);
        let token_expires = set
            .as_ref()
            .map_or(now + TOKEN_SECONDS, |s| s.token_expires);
        sqlx::query(
            "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires, read_hash, created_at, file_set, release, is_list)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(blob.as_slice())
        .bind(i(community.space()))
        .bind(i(c.channel))
        .bind(&uploader)
        .bind(i(c.size))
        .bind(sha256(token.as_bytes()))
        .bind(i(token_expires))
        .bind(&c.read_hash)
        .bind(i(now))
        .bind(set.is_some().then_some(c.set.as_slice()))
        .bind(set.as_ref().map(|s| s.release.as_slice()))
        .bind(c.list)
        .execute(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        sqlx::query("UPDATE media_usage SET bytes = bytes + $1")
            .bind(i(c.size))
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        if let Some(paid) = paid {
            paid.spend(&mut tx).await?;
        }
        tx.commit().await.map_err(ServerError::from)?;
        if let Some(taken) = share {
            taken.keep();
        }
        self.note_filled(used as u64 + c.size);
        Ok(pb::UploadReady {
            blob: blob.to_vec(),
            token,
            attach_secret,
        })
    }

    /// What an upload of `size` takes of an allowance: more as the cap's
    /// last quarter fills, so that no one fills it by themselves in hours,
    /// but never more than a whole one.
    fn costs(&self, size: u64, used: u64) -> f64 {
        let last = self.cap as f64 / 4.0;
        let free = self.cap.saturating_sub(used).max(1) as f64;
        (size as f64 * (last / free).max(1.0)).min(self.per_hour)
    }

    /// The largest file taken, in bytes before padding ([`limits`]).
    pub fn max_file(&self) -> u64 {
        self.max_file_mb.saturating_mul(1_000_000)
    }

    /// The largest library file taken, in bytes before padding.
    pub fn max_library_file(&self) -> u64 {
        self.max_library_file
    }

    fn too_large(&self, library: bool) -> ApiError {
        let mb = if library {
            self.max_library_file / 1_000_000
        } else {
            self.max_file_mb
        };
        ApiError::new(
            ErrorCode::TooLarge,
            format!("Files can be up to {mb} MB here."),
        )
    }

    /// Gives up an upload that isn't attached, of the person with these
    /// `marks`, or a sealed one ([`crate::sealed::uploader_of`]).
    pub async fn remove(&self, marks: &Marks, r: &pb::RemoveUpload) -> Result<(), Failure> {
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        sqlx::query("SELECT bytes FROM media_usage FOR UPDATE")
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        let row = sqlx::query(concat!(
            "SELECT size, removed, doomed, attached_at IS NOT NULL FROM blobs
             WHERE id = $1 AND ",
            uploaded_by!("$2", "$3"),
            " FOR UPDATE"
        ))
        .bind(&r.blob)
        .bind(&marks.theirs)
        .bind(&marks.keys)
        .fetch_optional(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        let Some(row) = row else {
            return Err(ApiError::new(ErrorCode::NotFound, GONE).into());
        };
        let (size, removed, doomed, attached): (i64, bool, bool, bool) =
            (row.get(0), row.get(1), row.get(2), row.get(3));
        if removed {
            return Ok(());
        }
        if attached {
            return Err(ApiError::new(ErrorCode::NotFound, GONE).into());
        }
        sqlx::query("UPDATE blobs SET removed = true WHERE id = $1")
            .bind(&r.blob)
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        if !doomed {
            sqlx::query("UPDATE media_usage SET bytes = bytes - $1")
                .bind(size)
                .execute(&mut *tx)
                .await
                .map_err(ServerError::from)?;
        }
        tx.commit().await.map_err(ServerError::from)?;
        Ok(())
    }

    /// Attaches `blobs` to message `message`, inside the transaction that
    /// stores it, each only if `uploaders` (in the same order) uploaded it,
    /// or in a conversation the person with these `marks`. A conversation's
    /// files no longer say who did, nor do those of a message sent signed in
    /// and stored without its sender (`forget`). Answers with their bytes.
    #[allow(clippy::too_many_arguments)]
    pub async fn attach(
        tx: &mut sqlx::PgConnection,
        space: u64,
        channel: u64,
        uploaders: &[[u8; 32]],
        blobs: &[Vec<u8>],
        message: i64,
        now: u64,
        marks: Option<&Marks>,
        forget: bool,
    ) -> Result<u64, Failure> {
        let uploaders: Vec<&[u8]> = uploaders.iter().map(|u| u.as_slice()).collect();
        let attached: Vec<i64> = sqlx::query_scalar(concat!(
            "UPDATE blobs SET message = $1, attached_at = $2,
               uploader = CASE WHEN $8 OR $11 THEN '' ELSE uploader END
             FROM unnest($3::bytea[], $4::bytea[]) AS a(blob, its)
             WHERE id = a.blob AND CASE WHEN $8 THEN ",
            uploaded_by!("$9", "$10"),
            " ELSE uploader = a.its END
               AND space = $5 AND channel = $6
               AND complete AND attached_at IS NULL AND NOT removed AND NOT doomed
               AND created_at > $7
             RETURNING size"
        ))
        .bind(message)
        .bind(i(now))
        .bind(blobs)
        .bind(&uploaders)
        .bind(i(space))
        .bind(i(channel))
        .bind(i(now.saturating_sub(ATTACH_WITHIN_SECONDS)))
        .bind(marks.is_some())
        .bind(marks.map_or(&[][..], |m| m.theirs.as_slice()))
        .bind(marks.and_then(|m| m.keys.as_deref()))
        .bind(forget)
        .fetch_all(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        if attached.len() != blobs.len() {
            let mut missing = ApiError::new(
                ErrorCode::NotFound,
                "A file didn't finish uploading. Attach it again.",
            );
            missing.files_missing = true;
            return Err(missing.into());
        }
        Ok(attached.iter().map(|size| *size as u64).sum())
    }

    /// The upload of blob `id` that `token` opens.
    async fn upload(
        &self,
        id: [u8; 16],
        token: &str,
        now: u64,
    ) -> Result<Option<Upload>, sqlx::Error> {
        let row = sqlx::query(
            "SELECT size, uploader, received, complete FROM blobs
             WHERE id = $1 AND token_hash = $2 AND token_expires > $3
               AND NOT removed AND NOT doomed",
        )
        .bind(id.as_slice())
        .bind(sha256(token.as_bytes()))
        .bind(i(now))
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|row| Upload {
            size: row.get::<i64, _>(0) as u64,
            uploader: row.get(1),
            received: row.get::<i64, _>(2) as u64,
            complete: row.get(3),
        }))
    }

    /// The refusal of an upload whose account may have been suspended or
    /// deleted since it started. A sealed upload names nobody.
    async fn shut_out(&self, app: &App, uploader: &[u8], token: &str) -> Option<Response> {
        let uploader = if uploader.len() == MARK_BYTES {
            uploader_in(token)
        } else {
            PublicKey::from_bytes(uploader).ok()
        };
        let keys = crate::operator::keys_anywhere(app, &uploader?).await;
        match crate::operator::shut_out(&self.pool, &keys).await {
            Ok(None) => None,
            Ok(Some(why)) => Some(status(StatusCode::FORBIDDEN, &why.message)),
            Err(e) => Some(internal(e)),
        }
    }

    /// Takes an upload's body, if its token is good, into a part file, and
    /// makes it the blob's file only if the blob still counts. One that says
    /// which bytes it carries is a piece ([`pieces`]).
    async fn put(&self, app: &App, id: [u8; 16], headers: &HeaderMap, body: Body) -> Response {
        let Some(token) = bearer(headers) else {
            return status(StatusCode::UNAUTHORIZED, "This upload has no token.");
        };
        if let Some(range) = headers.get(header::CONTENT_RANGE) {
            return match PieceRange::parse(range) {
                Some(range) => self.put_piece(app, id, range, token, body).await,
                None => status(
                    StatusCode::BAD_REQUEST,
                    "That piece doesn't fit this upload.",
                ),
            };
        }
        let size = match self.upload(id, token, now_seconds()).await {
            // One begun in pieces goes on that way.
            Ok(Some(upload)) if !upload.complete && upload.received == 0 => {
                let size = upload.size;
                if let Some(refused) = self.shut_out(app, &upload.uploader, token).await {
                    read_out(&mut body.into_data_stream(), size).await;
                    return refused;
                }
                size
            }
            Ok(_) => return token_refused(),
            Err(e) => return internal(e),
        };
        let mut stream = body.into_data_stream();
        let part = self.part(&id);
        // A second PUT of the same token finds the part file taken.
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
            .await;
        let mut file = match file {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return token_refused();
            }
            Err(e) => {
                read_out(&mut stream, size).await;
                return disk_error(e);
            }
        };
        let mut received: u64 = 0;
        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(c) => c,
                Err(_) => {
                    discard(&part).await;
                    return status(StatusCode::BAD_REQUEST, "The upload was cut off.");
                }
            };
            received += chunk.len() as u64;
            if received > size {
                discard(&part).await;
                return status(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "The upload is longer than the size it was started with.",
                );
            }
            if let Err(e) = file.write_all(&chunk).await {
                discard(&part).await;
                read_out(&mut stream, size - received).await;
                return disk_error(e);
            }
        }
        if received < size {
            discard(&part).await;
            return status(
                StatusCode::BAD_REQUEST,
                "The upload is shorter than the size it was started with.",
            );
        }
        if let Err(e) = file.sync_all().await {
            discard(&part).await;
            return disk_error(e);
        }
        drop(file);
        match self.complete(id, &part).await {
            Ok(true) => StatusCode::NO_CONTENT.into_response(),
            Ok(false) => {
                discard(&part).await;
                status(
                    StatusCode::UNAUTHORIZED,
                    "This upload was removed while it was under way. Attach the file again.",
                )
            }
            Err(e) => {
                discard(&part).await;
                internal(e)
            }
        }
    }

    /// Renames the part file into place and marks the blob complete, under
    /// the blob's row lock, only if it is neither removed nor marked.
    async fn complete(&self, id: [u8; 16], part: &Path) -> Result<bool, ServerError> {
        let mut tx = self.pool.begin().await?;
        let counts: Option<bool> = sqlx::query_scalar(
            "SELECT NOT removed AND NOT doomed AND NOT complete FROM blobs WHERE id = $1 FOR UPDATE",
        )
        .bind(id.as_slice())
        .fetch_optional(&mut *tx)
        .await?;
        if counts != Some(true) {
            return Ok(false);
        }
        let to = self.path(&id);
        self.settle(part, &to).await.map_err(|e| {
            std::io::Error::new(
                e.kind(),
                format!(
                    "moving upload {} into place at {}: {e}",
                    hex(&id),
                    to.display()
                ),
            )
        })?;
        sqlx::query("UPDATE blobs SET complete = true WHERE id = $1")
            .bind(id.as_slice())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        sets::touch(&self.pool, &id, now_seconds()).await?;
        Ok(true)
    }

    /// The id under which the file `id` the holder of `secret` may read is
    /// kept, while a stored message names it. Where several spaces here
    /// hold one of that id ([`Media::note_missing`]), a space hosted here
    /// comes before a replica, and then the one that had the id first;
    /// before all of them, `space`, where the app names the conversation it
    /// reads. A file found nowhere is spent from `misses` for network
    /// `from`, and the search not begun where nothing is left.
    async fn readable(
        &self,
        id: &[u8],
        secret: &[u8],
        space: Option<i64>,
        misses: &Limiter<String>,
        from: &String,
    ) -> Result<Readable, sqlx::Error> {
        let read_hash = moose_log::attachment::read_hash(secret);
        if let Some(space) = space {
            let named: Option<Vec<u8>> = sqlx::query_scalar(
                "SELECT id FROM blobs WHERE id IN ($1, $3) AND space = $4 AND read_hash = $2
                   AND complete AND NOT doomed AND message > 0",
            )
            .bind(id)
            .bind(read_hash.as_slice())
            .bind(self.beside(space, id))
            .bind(space)
            .fetch_optional(&self.pool)
            .await?;
            if let Some(id) = named {
                return Ok(Readable::At(id));
            }
        }
        let first: Option<bool> = sqlx::query_scalar(
            "SELECT b.space = 0 OR coalesce(s.landed, false)
             FROM blobs b LEFT JOIN spaces s ON s.id = b.space
             WHERE b.id = $1 AND b.read_hash = $2
               AND b.complete AND NOT b.doomed AND b.message > 0",
        )
        .bind(id)
        .bind(read_hash.as_slice())
        .fetch_optional(&self.pool)
        .await?;
        if first == Some(true) {
            return Ok(Readable::At(id.to_vec()));
        }
        let charge = match misses.charge(from, Instant::now()) {
            Ok(charge) => charge,
            Err(wait) => return Ok(Readable::Later(wait)),
        };
        // OFFSET 0 keeps it one indexed read a copied space, where a join
        // would be planned as a scan of every file.
        let own: Option<(Vec<u8>, bool)> = sqlx::query_as(
            "SELECT b.id, s.landed FROM spaces s, LATERAL (
                 SELECT id FROM blobs
                 WHERE id = substr(sha256($3 || int8send(s.id) || $1), 1, 16) AND read_hash = $2
                   AND complete AND NOT doomed AND message > 0 OFFSET 0) b
             WHERE s.moved_from IS NOT NULL ORDER BY s.landed DESC LIMIT 1",
        )
        .bind(id)
        .bind(read_hash.as_slice())
        .bind(self.secret.as_slice())
        .fetch_optional(&self.pool)
        .await?;
        Ok(match own {
            Some((own, hosted)) if hosted || first.is_none() => Readable::At(own),
            _ if first.is_some() => Readable::At(id.to_vec()),
            _ => {
                charge.keep();
                Readable::Nowhere
            }
        })
    }

    /// Serves a blob's sealed bytes to the holder of its read secret, while
    /// a stored message names it; 404 otherwise, whatever the reason. One of
    /// this server's community is given for a pass ([`passes`]) alone; 401
    /// says to come back with a new one.
    async fn get(
        &self,
        app: &App,
        id: [u8; 16],
        space: Option<i64>,
        misses: &Limiter<String>,
        from: &String,
        request: Request,
    ) -> Response {
        let not_found = || status(StatusCode::NOT_FOUND, "That file isn't available.");
        let Some(secret) = bearer(request.headers()) else {
            return not_found();
        };
        let Ok(secret) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(secret) else {
            return not_found();
        };
        let found = self.readable(&id, &secret, space, misses, from).await;
        let id = match found {
            Ok(Readable::At(id)) => id,
            Ok(Readable::Nowhere) => return not_found(),
            Ok(Readable::Later(wait)) => {
                return crate::account::Failure::limited(wait).into_response();
            }
            Err(e) => return internal(e),
        };
        let pass = match self.of_the_community(&id).await {
            Ok(false) => None,
            Ok(true) => match passes::shown(app, request.headers()).await {
                Ok(pass) => Some(pass),
                Err(crate::community::Failure::Refused(_)) => return no_pass(),
                Err(crate::community::Failure::Server(e)) => return internal(e),
            },
            Err(e) => return internal(e),
        };
        let (mut parts, body) = request.into_parts();
        // One range or the whole file: several ranges get the whole file.
        if parts
            .headers
            .get(header::RANGE)
            .and_then(|r| r.to_str().ok())
            .is_some_and(|r| r.contains(','))
        {
            parts.headers.remove(header::RANGE);
        }
        parts.headers.remove(header::IF_MODIFIED_SINCE);
        parts.headers.remove(header::IF_UNMODIFIED_SINCE);
        let request = Request::from_parts(parts, body);
        let served = tower_http::services::ServeFile::new(self.path(&id))
            .try_call(request)
            .await;
        match served {
            Ok(response) if response.status() == StatusCode::NOT_FOUND => not_found(),
            Ok(response) => {
                if let Some(pass) = &pass
                    && response.status().is_success()
                {
                    // Before any of it goes, as the rest may never be asked
                    // for.
                    let length = response.headers().get(header::CONTENT_LENGTH);
                    let bytes = length.and_then(|l| l.to_str().ok()?.parse().ok());
                    match passes::charge(&self.pool, pass, bytes.unwrap_or_default()).await {
                        Ok(true) => {}
                        Ok(false) => return no_pass(),
                        Err(e) => return internal(e),
                    }
                }
                let mut response = response.map(Body::new);
                let h = response.headers_mut();
                h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                h.insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                );
                h.remove(header::LAST_MODIFIED);
                response
            }
            Err(e) => internal(e),
        }
    }

    /// Whether the blob is of this server's own community.
    async fn of_the_community(&self, id: &[u8]) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM blobs WHERE id = $1 AND space = 0)")
            .bind(id)
            .fetch_one(&self.pool)
            .await
    }

    /// Serves a blob's sealed bytes to a server copying space `space`: only
    /// a complete blob a stored message of that space names. Whole, or from
    /// where `asked`'s `Range` says, for a copy cut off to go on.
    pub async fn serve_copy(&self, space: u64, id: [u8; 16], asked: &HeaderMap) -> Response {
        let not_found = || status(StatusCode::NOT_FOUND, "That file isn't available.");
        let kept: Result<Option<(Vec<u8>, bool)>, _> = sqlx::query_as(
            "SELECT id, complete FROM blobs WHERE id IN ($1, $3) AND space = $2
               AND (complete OR removed) AND NOT doomed AND message > 0",
        )
        .bind(id.as_slice())
        .bind(i(space))
        .bind(self.beside(i(space), &id))
        .fetch_optional(&self.pool)
        .await;
        let id = match kept {
            Ok(Some((id, true))) => id,
            // Not for good: the asker keeps it noted as missing too.
            Ok(Some((_, false))) => {
                return status(
                    StatusCode::INSUFFICIENT_STORAGE,
                    "This server's copy of the conversation doesn't have that file yet. Try again later.",
                );
            }
            Ok(None) => return not_found(),
            Err(e) => return internal(e),
        };
        let mut request = Request::new(Body::empty());
        if let Some(range) = asked.get(header::RANGE) {
            request.headers_mut().insert(header::RANGE, range.clone());
        }
        let served = tower_http::services::ServeFile::new(self.path(&id))
            .try_call(request)
            .await;
        match served {
            Ok(response)
                if [
                    StatusCode::OK,
                    StatusCode::PARTIAL_CONTENT,
                    StatusCode::RANGE_NOT_SATISFIABLE,
                ]
                .contains(&response.status()) =>
            {
                let mut response = response.map(Body::new);
                let h = response.headers_mut();
                h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                h.insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                );
                h.remove(header::LAST_MODIFIED);
                response
            }
            Ok(_) => not_found(),
            Err(e) => internal(e),
        }
    }

    /// The largest sealed file this server takes.
    pub fn max_sealed(&self) -> u64 {
        self.max_sealed
    }

    /// The largest sealed file a copy takes: a chat's or a library's.
    pub fn max_copied(&self) -> u64 {
        self.max_sealed.max(self.max_library_sealed)
    }

    /// Notes, in the transaction that stores the message of a copy's space
    /// `space` carrying it, that the copy lacks file `blob`, until
    /// [`Media::store_copy`] has its bytes. A file another space here holds
    /// stays that space's, and `space` gets a place of its own beside it
    /// ([`Media::beside`]): which of two hubs listing one id tells the
    /// truth can't be told here.
    pub async fn note_missing(
        &self,
        tx: &mut sqlx::PgConnection,
        space: u64,
        blob: &pb::PeerBlob,
    ) -> Result<Noted, sqlx::Error> {
        let places = [blob.id.clone(), self.beside(i(space), &blob.id)];
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM blobs
             WHERE id = ANY($1) AND space = $2 AND message IS NOT NULL)",
        )
        .bind(places.as_slice())
        .bind(i(space))
        .fetch_one(&mut *tx)
        .await?;
        if known {
            return Ok(Noted::Known);
        }
        for id in places {
            // One left behind gives up its place. The total's row is locked
            // first, as everywhere, and only then.
            let left_behind: bool = sqlx::query_scalar(concat!(
                "SELECT EXISTS (SELECT 1 FROM blobs WHERE ",
                left_behind!(),
                ")"
            ))
            .bind(&id)
            .bind(i(space))
            .fetch_one(&mut *tx)
            .await?;
            if left_behind {
                sqlx::query("SELECT bytes FROM media_usage FOR UPDATE")
                    .execute(&mut *tx)
                    .await?;
                let left: Option<(i64, bool)> = sqlx::query_as(concat!(
                    "DELETE FROM blobs WHERE ",
                    left_behind!(),
                    " RETURNING size, removed"
                ))
                .bind(&id)
                .bind(i(space))
                .fetch_optional(&mut *tx)
                .await?;
                if let Some((size, false)) = left {
                    sqlx::query("UPDATE media_usage SET bytes = bytes - $1")
                        .bind(size)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            // No upload token: a copy's file is never uploaded to.
            let noted = sqlx::query(
                "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                   read_hash, complete, removed, message, attached_at, created_at, release, is_list)
                 VALUES ($1, $2, $3, $4, $5, $6, 0, $7, false, true, $8, $9, $10, $11, $12)
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(&id)
            .bind(i(space))
            .bind(i(blob.channel))
            .bind(&blob.uploader)
            .bind(i(blob.size))
            .bind([&blob.id, BROUGHT.as_slice()].concat())
            .bind(&blob.read_hash)
            .bind(i(blob.message))
            .bind(i(blob.attached_at))
            .bind(i(blob.created_at))
            .bind((!blob.release.is_empty()).then_some(&blob.release))
            .bind(blob.list)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if noted > 0 {
                return Ok(Noted::Missing);
            }
        }
        Ok(Noted::Busy)
    }

    /// How many files `space`'s copy lacks, their bytes in all, and the
    /// largest one's; a release whose files aren't all listed yet counts as
    /// one more, of unknown size.
    pub async fn lacking(&self, space: u64) -> Result<(u64, u64, u64), sqlx::Error> {
        let (files, bytes, largest): (i64, i64, i64) = sqlx::query_as(concat!(
            "SELECT count(*) + (SELECT count(*) FROM messages
                 WHERE space = $1 AND id > 0 AND unlisted IS NOT NULL AND deleted_hash IS NULL),
               coalesce(sum(size), 0)::bigint, coalesce(max(size), 0) FROM blobs
             WHERE space = $1 AND ",
            lacked!()
        ))
        .bind(i(space))
        .fetch_one(&self.pool)
        .await?;
        Ok((files as u64, bytes as u64, largest as u64))
    }

    /// The files `space`'s copy lacks of messages after `after` through
    /// `through`, as its hub listed them, oldest message first: about 1,000
    /// at a time, all of the last one's message.
    pub async fn missing(
        &self,
        space: u64,
        after: u64,
        through: u64,
    ) -> Result<Vec<pb::PeerBlob>, sqlx::Error> {
        type Row = (Vec<u8>, i64, Vec<u8>, i64, Vec<u8>, i64, i64, i64);
        let rows: Vec<Row> = sqlx::query_as(concat!(
            "SELECT substr(token_hash, 1, 16), channel, uploader, size, read_hash, message,
               attached_at, created_at FROM blobs
             WHERE space = $1 AND message > $2 AND message <= $3 AND ",
            lacked!(),
            " ORDER BY message FETCH FIRST 1000 ROWS WITH TIES"
        ))
        .bind(i(space))
        .bind(i(after))
        .bind(i(through))
        .fetch_all(&self.pool)
        .await?;
        let u = |v: i64| u64::try_from(v).unwrap_or(0);
        Ok(rows
            .into_iter()
            .map(
                |(id, channel, uploader, size, read_hash, message, attached_at, created_at)| {
                    pb::PeerBlob {
                        id,
                        channel: u(channel),
                        uploader,
                        size: u(size),
                        read_hash,
                        message: u(message),
                        attached_at: u(attached_at),
                        created_at: u(created_at),
                        release: Vec::new(),
                        list: false,
                    }
                },
            )
            .collect())
    }

    /// The spaces hosted here that still lack files their old hub had.
    pub async fn hosted_lacking(&self) -> Result<Vec<i64>, sqlx::Error> {
        sqlx::query_scalar(concat!(
            "SELECT id FROM spaces WHERE landed AND id IN (SELECT space FROM messages
                 WHERE id > 0 AND unlisted IS NOT NULL AND deleted_hash IS NULL
               UNION SELECT space FROM blobs WHERE ",
            lacked!(),
            ")"
        ))
        .fetch_all(&self.pool)
        .await
    }

    /// Forgets that `space` lacks file `id` of its hub's: the hub has it no
    /// more.
    pub async fn not_missing(&self, space: u64, id: &[u8]) -> Result<(), sqlx::Error> {
        sqlx::query(concat!(
            "UPDATE blobs SET doomed = true WHERE id IN ($1, $2) AND space = $3 AND ",
            lacked!()
        ))
        .bind(id)
        .bind(self.beside(i(space), id))
        .bind(i(space))
        .execute(&self.pool)
        .await
        .map(|_| ())
    }

    /// Whether the cap has room for a file of `size` now;
    /// [`Media::store_copy`] decides.
    pub async fn has_room(&self, size: u64) -> Result<bool, sqlx::Error> {
        let used: i64 = sqlx::query_scalar("SELECT bytes FROM media_usage")
            .fetch_one(&self.pool)
            .await?;
        Ok((used as u64).saturating_add(size) <= self.cap)
    }

    /// Keeps the bytes of a file `space`'s copy lacks, which `part` holds as
    /// its hub sent them,
    /// counted against the media cap. Where `given_way`, the space of the
    /// same conversation that gave way to that hub
    /// ([`crate::moves::given_way_to`]), holds the file, it passes to
    /// `space` as it is.
    pub async fn store_copy(
        &self,
        space: u64,
        blob: &pb::PeerBlob,
        part: &Path,
        given_way: Option<u64>,
    ) -> Result<CopiedFile, ServerError> {
        // On the disk before the database says that it is here: after a
        // power cut it would be empty, and never asked for again.
        let file = tokio::fs::OpenOptions::new().write(true).open(part).await?;
        file.sync_all().await?;
        if file.metadata().await?.len() != blob.size {
            discard(part).await;
            return Err(ServerError::Corrupt(
                "a copied file isn't the size listed".into(),
            ));
        }
        let stored = async {
            let mut tx = self.pool.begin().await?;
            let used: i64 = sqlx::query_scalar("SELECT bytes FROM media_usage FOR UPDATE")
                .fetch_one(&mut *tx)
                .await?;
            let place: Option<Vec<u8>> = sqlx::query_scalar(concat!(
                "SELECT id FROM blobs WHERE id IN ($1, $2) AND space = $3 AND ",
                lacked!(),
                " FOR UPDATE"
            ))
            .bind(&blob.id)
            .bind(self.beside(i(space), &blob.id))
            .bind(i(space))
            .fetch_optional(&mut *tx)
            .await?;
            let Some(place) = place else {
                return Ok(CopiedFile::NotMissing);
            };
            // Its founding entry is the one this copy was asked for.
            let passed = sqlx::query(
                "UPDATE blobs b SET space = n.space, channel = n.channel, message = n.message,
                   attached_at = n.attached_at, release = n.release, is_list = n.is_list
                 FROM blobs n, spaces s, governance_log g
                 WHERE b.id = $1 AND b.space = $3 AND b.complete AND NOT b.removed AND NOT b.doomed
                   AND n.id = $2 AND n.size = b.size AND n.read_hash = b.read_hash
                   AND s.id = n.space AND g.space = b.space AND g.sequence = 0
                   AND g.hash = s.moved_root",
            )
            .bind(&blob.id)
            .bind(&place)
            .bind(given_way.map(i))
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if passed > 0 {
                sqlx::query("UPDATE blobs SET doomed = true WHERE id = $1")
                    .bind(&place)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
                return Ok(CopiedFile::Stored);
            }
            if (used as u64).saturating_add(blob.size) > self.cap {
                return Ok(CopiedFile::NoRoom);
            }
            sqlx::query("UPDATE blobs SET complete = true, removed = false WHERE id = $1")
                .bind(&place)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE media_usage SET bytes = bytes + $1")
                .bind(i(blob.size))
                .execute(&mut *tx)
                .await?;
            self.settle(part, &self.path(&place)).await?;
            tx.commit().await?;
            self.note_filled(used as u64 + blob.size);
            Ok::<_, ServerError>(CopiedFile::Stored)
        }
        .await;
        // After a failure of this server's it is kept, and needn't be fetched
        // again.
        if stored.is_ok() && tokio::fs::try_exists(part).await.unwrap_or(true) {
            discard(part).await;
        }
        stored
    }

    /// Forgets the release sets left alone, then marks for deletion, in one
    /// transaction, the blobs whose message is gone, the removed ones, those
    /// of no set never attached within 24 hours, those of a set that is gone
    /// and those whose token lapsed with no completed upload, taking them off
    /// the total (files a copy lacks, [`Media::note_missing`], are in none
    /// of these while their message is here); then deletes each marked blob's
    /// files and row, and the part files of copies nobody went on with for 24
    /// hours.
    pub async fn sweep(&self, now: u64) -> Result<u64, ServerError> {
        // By itself: a set's row is never taken while the total's is held.
        sqlx::query("DELETE FROM file_sets WHERE touched_at <= $1 OR opened_at <= $2")
            .bind(i(now.saturating_sub(sets::IDLE_SECONDS)))
            .bind(i(now.saturating_sub(sets::MOST_SECONDS)))
            .execute(&self.pool)
            .await?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT bytes FROM media_usage FOR UPDATE")
            .execute(&mut *tx)
            .await?;
        let freed: Option<i64> = sqlx::query_scalar(
            "WITH marked AS (
                 UPDATE blobs SET doomed = true
                 WHERE NOT doomed AND (
                     (attached_at IS NOT NULL AND message IS NULL)
                     OR (removed AND message IS NULL)
                     OR (attached_at IS NULL AND file_set IS NULL AND created_at <= $1)
                     OR (file_set IS NOT NULL
                         AND NOT EXISTS (SELECT 1 FROM file_sets f WHERE f.id = blobs.file_set))
                     OR (NOT complete AND message IS NULL AND token_expires <= $2))
                 RETURNING size, removed)
             SELECT sum(size)::bigint FROM marked WHERE NOT removed",
        )
        .bind(i(now.saturating_sub(UNATTACHED_SECONDS)))
        .bind(i(now))
        .fetch_one(&mut *tx)
        .await?;
        if let Some(freed) = freed {
            sqlx::query("UPDATE media_usage SET bytes = bytes - $1")
                .bind(freed)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        let doomed: Vec<(Vec<u8>, i64)> =
            sqlx::query_as("SELECT id, space FROM blobs WHERE doomed")
                .fetch_all(&self.pool)
                .await?;
        let mut deleted = 0;
        for (id, space) in doomed {
            let mut gone = true;
            for path in [self.path(&id), self.part(&id), self.copy_part(&id, space)] {
                match tokio::fs::remove_file(&path).await {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        tracing::warn!(error = %e, path = %path.display(), "a swept file couldn't be deleted; trying again in an hour");
                        gone = false;
                    }
                }
            }
            if gone {
                sqlx::query("DELETE FROM blobs WHERE id = $1 AND doomed")
                    .bind(&id)
                    .execute(&self.pool)
                    .await?;
                deleted += 1;
            }
        }
        self.sweep_copy_parts(now).await;
        Ok(deleted)
    }

    /// Deletes the part files of copied files that nothing was written to for
    /// 24 hours ([`Media::copy_part`]). An upload's part goes with its row.
    async fn sweep_copy_parts(&self, now: u64) {
        let Ok(mut files) = tokio::fs::read_dir(&self.dir).await else {
            return;
        };
        let before = std::time::UNIX_EPOCH
            + std::time::Duration::from_secs(now.saturating_sub(UNATTACHED_SECONDS));
        while let Ok(Some(file)) = files.next_entry().await {
            let name = file.file_name();
            let copied = name
                .to_str()
                .and_then(|name| name.strip_suffix(".part"))
                .and_then(|name| name.split_once('.'))
                .is_some_and(|(id, space)| {
                    blob_id(id).is_some() && u64::from_str_radix(space, 16).is_ok()
                });
            if !copied {
                continue;
            }
            let written = file.metadata().await.and_then(|m| m.modified());
            if written.is_ok_and(|written| written <= before) {
                discard(&file.path()).await;
            }
        }
    }
}

/// The largest sealed file and all files together, in bytes, for the two
/// settings; refuses settings that leave no room for one file.
pub fn limits(max_file_mb: u64, cap_gb: u64) -> Result<(u64, u64), ServerError> {
    let max_file = max_file_mb.saturating_mul(1_000_000);
    let cap = cap_gb.saturating_mul(1_000_000_000);
    // Apps pad a file to its Padmé length before sealing, so a file of
    // exactly the limit is allowed at its padded length. The check stays
    // on the unpadded limit, so a configuration that started before still
    // does; a padded file the cap can't hold is refused as out of space.
    if sealed_len(max_file) > cap {
        return Err(ServerError::Config(format!(
            "MOOSE_MAX_FILE_MB ({max_file_mb}) is larger than MOOSE_MEDIA_MAX_GB ({cap_gb}) allows; \
             lower the first or raise the second"
        )));
    }
    Ok((sealed_len(padme(max_file)), cap))
}

/// Who owns a folder, for the message when it can't be written.
fn owner_of(dir: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    match std::fs::metadata(dir) {
        Ok(m) => format!("owned by {}:{}", m.uid(), m.gid()),
        Err(e) => format!("not readable: {e}"),
    }
}

async fn discard(part: &Path) {
    if let Err(e) = tokio::fs::remove_file(part).await {
        tracing::warn!(error = %e, "an upload's part file couldn't be deleted; the sweep will");
    }
}

/// Takes the `left` bytes of an upload that is refused, and keeps none: an
/// app still sending when the connection closes is only told that it did,
/// takes that for its own connection, and sends the file again.
async fn read_out(stream: &mut axum::body::BodyDataStream, left: u64) {
    let mut read = 0;
    while read < left
        && let Some(Ok(chunk)) = stream.next().await
    {
        read += chunk.len() as u64;
    }
}

fn disk_error(e: std::io::Error) -> Response {
    if e.raw_os_error() == Some(28) {
        tracing::error!("the media folder's disk is full");
        return status(StatusCode::INSUFFICIENT_STORAGE, OUT_OF_SPACE);
    }
    tracing::error!(error = %e, "writing an upload failed");
    status(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The upload couldn't be stored.",
    )
}

fn token_refused() -> Response {
    status(
        StatusCode::UNAUTHORIZED,
        "This upload's token is wrong, used or too old. Attach the file again.",
    )
}

fn internal(e: impl std::fmt::Display) -> Response {
    tracing::error!(error = %e, "serving a file failed");
    status(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Something went wrong on the server. Try again.",
    )
}

pub async fn put(
    State(app): State<Arc<App>>,
    UrlPath(blob): UrlPath<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    match blob_id(&blob) {
        Some(id) => app.media.put(&app, id, &headers, body).await,
        None => status(StatusCode::NOT_FOUND, "That file isn't available."),
    }
}

#[derive(serde::Deserialize)]
pub struct ReadFrom {
    /// The conversation's space here; older apps don't say.
    space: Option<u64>,
}

pub async fn get(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    UrlPath(blob): UrlPath<String>,
    Query(q): Query<ReadFrom>,
    request: Request,
) -> Response {
    let ip = crate::gateway::client_ip(app.config.behind_proxy, peer, request.headers());
    let from = crate::community::prefix(ip);
    let space = q.space.and_then(|s| i64::try_from(s).ok());
    match blob_id(&blob) {
        Some(id) => {
            let misses = &app.missing_files;
            app.media.get(&app, id, space, misses, &from, request).await
        }
        None => status(StatusCode::NOT_FOUND, "That file isn't available."),
    }
}

fn no_pass() -> Response {
    status(
        StatusCode::UNAUTHORIZED,
        "Only members read files here. The app will ask for a new pass and try again.",
    )
}

pub async fn preflight() -> impl IntoResponse {
    (
        StatusCode::NO_CONTENT,
        [
            (header::ACCESS_CONTROL_ALLOW_METHODS, "GET, PUT"),
            (
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                "authorization, range, content-type, content-range, moose-pass",
            ),
            (header::ACCESS_CONTROL_MAX_AGE, "86400"),
        ],
    )
}

/// Lets the app at any origin read the answer, and its range.
pub async fn any_origin(mut response: Response) -> Response {
    let h = response.headers_mut();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    h.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("content-range, content-length"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blob_id_is_32_hex_digits() {
        assert_eq!(blob_id(&"0a".repeat(16)), Some([10; 16]));
        assert_eq!(blob_id(&"0a".repeat(15)), None);
        assert_eq!(blob_id(&"zz".repeat(16)), None);
        assert_eq!(blob_id(&format!("é{}", "0".repeat(30))), None);
    }
}
