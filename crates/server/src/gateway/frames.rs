//! The frames of a connection: reading and writing them, a commit in parts,
//! and what a process holds of large ones.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message as WsMessage, WebSocket};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use moose_crypto::keys::PublicKey;
use moose_proto::Message;
use moose_proto::v1::{self as pb, ErrorCode, response::Result as Reply};

use crate::App;
use crate::community::Failure;
use crate::error::ApiError;

/// Large replies at once: 16 of up to 16 MiB each.
const LARGE_REPLIES: usize = 16;

/// Commits a process assembles from parts at once.
const ASSEMBLING: usize = 4;

/// What a process holds at once of large replies and of commits sent in
/// parts (`App::replies`).
pub struct Replies {
    /// Replies that may each approach the 16 MiB frame limit (commits,
    /// welcomes) being built or sent at once, server-wide.
    large_replies: Arc<tokio::sync::Semaphore>,
    /// Places for assembling a commit sent in parts: each holds up to
    /// `delivery::MAX_COMMIT_BYTES`, so parts never make a process buffer
    /// more than 128 MiB.
    assembling: Arc<tokio::sync::Semaphore>,
    /// The identities assembling a commit now: one each.
    assembling_by: std::sync::Mutex<std::collections::HashSet<PublicKey>>,
    /// Large replies each identity has waiting or in flight.
    large_by_member: std::sync::Mutex<std::collections::HashMap<PublicKey, usize>>,
}

impl Default for Replies {
    fn default() -> Self {
        Self {
            large_replies: Arc::new(tokio::sync::Semaphore::new(LARGE_REPLIES)),
            assembling: Arc::new(tokio::sync::Semaphore::new(ASSEMBLING)),
            assembling_by: std::sync::Mutex::new(std::collections::HashSet::new()),
            large_by_member: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }
}

impl Replies {
    /// Takes `count` places for large replies, once they are free.
    #[doc(hidden)]
    pub async fn hold_large_replies(&self, count: u32) -> tokio::sync::OwnedSemaphorePermit {
        let places = self.large_replies.clone().acquire_many_owned(count).await;
        places.expect("never closed")
    }

    /// How many places for large replies are free.
    #[doc(hidden)]
    pub fn free_large_replies(&self) -> usize {
        self.large_replies.available_permits()
    }

    /// Whether no member has a large reply waiting or in flight.
    #[doc(hidden)]
    pub fn no_member_awaits_a_large_reply(&self) -> bool {
        let counts = self.large_by_member.lock().expect("large replies lock");
        counts.is_empty()
    }

    /// How many places to assemble a commit in are free.
    #[doc(hidden)]
    pub fn free_assembly_places(&self) -> usize {
        self.assembling.available_permits()
    }
}

/// A place for assembling a commit from parts, held by one identity
/// (one each), given back when dropped.
struct AssemblySlot {
    app: Arc<App>,
    member: PublicKey,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl AssemblySlot {
    fn take(app: &Arc<App>, member: PublicKey) -> Option<Self> {
        let mut by = app.replies.assembling_by.lock().expect("assembling lock");
        if by.contains(&member) {
            return None;
        }
        let permit = app.replies.assembling.clone().try_acquire_owned().ok()?;
        by.insert(member);
        Some(Self {
            app: app.clone(),
            member,
            _permit: permit,
        })
    }
}

impl Drop for AssemblySlot {
    fn drop(&mut self) {
        self.app
            .replies
            .assembling_by
            .lock()
            .expect("assembling lock")
            .remove(&self.member);
    }
}

/// A commit arriving in parts on one connection (`SubmitCommitPart`).
pub(super) struct Assembly {
    space: u64,
    next: u32,
    bytes: Vec<u8>,
    /// When the whole upload is due, set by its first part and never
    /// moved: past it the assembly lapses and its place goes back, so a
    /// sender that stops or trickles can't hold it.
    pub(super) due: tokio::time::Instant,
    /// No place was free when it began: every later part, the last
    /// included, is refused the same way.
    slot: Option<AssemblySlot>,
}

pub(super) enum Part {
    /// Answer this and wait for the next part.
    Answer(WsMessage),
    /// The commit the parts make, to handle as if sent whole.
    Whole(pb::SubmitCommit),
}

/// How long a whole upload in parts of at most `bytes` may take: as for a
/// large reply, the allowance plus that much on the slowest link.
fn upload_bound(app: &App, bytes: usize) -> Duration {
    app.config.large_reply_timeout
        + Duration::from_secs((bytes as u64) / app.config.slowest_link_bytes_per_second.max(1))
}

fn assembling_too_many() -> ApiError {
    ApiError::new(
        ErrorCode::RateLimited,
        "The server is taking in other large changes. The app will try again in a moment.",
    )
}

/// The most an upload in parts may hold: a little over the commit limit,
/// for the encoding around the commit's fields.
const MAX_PARTS_BYTES: usize = crate::delivery::MAX_COMMIT_BYTES + 64 * 1024;

/// Whether `part` is as large as one in its place is, where each but the last
/// holds `each` bytes.
pub(crate) fn sized(part: &pb::SubmitCommitPart, each: usize) -> bool {
    if part.last {
        part.bytes.len() <= each
    } else {
        part.bytes.len() == each
    }
}

/// Takes one part into the connection's assembly.
pub(super) fn take_part(
    app: &Arc<App>,
    member: PublicKey,
    assembly: &mut Option<Assembly>,
    to: To,
    id: u64,
    part: pb::SubmitCommitPart,
) -> Part {
    if part.index == 0 {
        // A new start gives back any place the last one held first.
        *assembly = None;
        *assembly = Some(Assembly {
            space: to.0,
            next: 0,
            bytes: Vec::new(),
            due: tokio::time::Instant::now() + upload_bound(app, MAX_PARTS_BYTES),
            slot: AssemblySlot::take(app, member),
        });
    }
    // Every part but the last is full size, so an upload can't be
    // stretched out a few bytes at a time.
    let sized = sized(&part, app.config.commit_part_bytes);
    let Some(a) = assembly
        .as_mut()
        .filter(|a| sized && a.space == to.0 && a.next == part.index)
    else {
        *assembly = None;
        return Part::Answer(to.error(id, &ApiError::malformed(), "commit part out of order"));
    };
    a.next += 1;
    if a.slot.is_none() {
        if part.last {
            *assembly = None;
        }
        return Part::Answer(to.error(id, &assembling_too_many(), "assembling too many commits"));
    }
    if a.bytes.len() + part.bytes.len() > MAX_PARTS_BYTES {
        *assembly = None;
        let e = ApiError::new(ErrorCode::TooLarge, "That's too large to send.");
        return Part::Answer(to.error(id, &e, "commit parts too large"));
    }
    a.bytes.extend_from_slice(&part.bytes);
    if !part.last {
        return Part::Answer(to.reply(id, Reply::Ok(pb::Empty {})));
    }
    let bytes = std::mem::take(&mut a.bytes);
    *assembly = None;
    match pb::SubmitCommit::decode(bytes.as_slice()) {
        Ok(commit) => Part::Whole(commit),
        Err(_) => Part::Answer(to.error(id, &ApiError::malformed(), "commit parts undecodable")),
    }
}

/// One member's claim on the server's allowance of large replies: counted
/// against the member at once, holding a server-wide permit once acquired.
pub(super) struct LargeReply {
    app: Arc<App>,
    member: PublicKey,
    _permit: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl LargeReply {
    /// Counts one more large reply for `member`, unless it has its share.
    pub(super) fn reserve(app: &Arc<App>, member: PublicKey) -> Option<Self> {
        let mut counts = app
            .replies
            .large_by_member
            .lock()
            .expect("large replies lock");
        let count = counts.entry(member).or_insert(0);
        if *count >= crate::LARGE_REPLIES_PER_MEMBER {
            return None;
        }
        *count += 1;
        Some(Self {
            app: app.clone(),
            member,
            _permit: None,
        })
    }

    /// Waits for a server-wide permit, in the order they were asked for.
    pub(super) async fn acquire(mut self) -> Result<Self, &'static str> {
        let large = self.app.replies.large_replies.clone();
        let permit = large.acquire_owned().await;
        self._permit = Some(permit.map_err(|_| "server stopping")?);
        Ok(self)
    }
}

impl Drop for LargeReply {
    fn drop(&mut self) {
        let mut counts = self
            .app
            .replies
            .large_by_member
            .lock()
            .expect("large replies lock");
        if let Some(count) = counts.get_mut(&self.member) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.member);
            }
        }
    }
}

fn reply_len(message: &WsMessage) -> usize {
    match message {
        WsMessage::Binary(bytes) => bytes.len(),
        _ => 0,
    }
}

pub(super) fn frame(space: u64, f: pb::server_frame::Frame) -> WsMessage {
    WsMessage::Binary(
        pb::ServerFrame {
            frame: Some(f),
            space,
        }
        .encode_to_vec()
        .into(),
    )
}

/// Replies to requests in one space.
#[derive(Clone, Copy)]
pub(crate) struct To(pub(crate) u64);

impl To {
    pub(crate) fn reply(self, request_id: u64, result: Reply) -> WsMessage {
        frame(
            self.0,
            pb::server_frame::Frame::Response(pb::Response {
                request_id,
                result: Some(result),
            }),
        )
    }

    pub(crate) fn error(self, request_id: u64, error: &ApiError, cause: &str) -> WsMessage {
        self.reply(request_id, Reply::Error(error.to_proto(cause)))
    }

    pub(crate) fn failure(self, request_id: u64, failure: Failure) -> WsMessage {
        match failure {
            Failure::Refused(e) => self.error(request_id, &e, "refused"),
            Failure::Server(e) => self.error(request_id, &ApiError::failed(&e), &e.to_string()),
        }
    }
}

pub(super) const COMMUNITY: To = To(0);

/// Closes a socket whose client should sign in again in `seconds`: code
/// 1013 (try again later), its reason the whole seconds to wait first,
/// then a space and `message`, which clients wait for at least.
pub(super) fn try_again(seconds: u64, message: &str) -> WsMessage {
    WsMessage::Close(Some(axum::extract::ws::CloseFrame {
        code: axum::extract::ws::close_code::AGAIN,
        reason: format!("{seconds} {message}").into(),
    }))
}

/// What one is told who has as many large replies waiting as they may.
pub(super) const TOO_MANY_DOWNLOADS: &str =
    "Too many downloads at once. The app will try again in a moment.";

/// A connection's way to its client. One that stops reading, as an app its
/// phone put to sleep, is closed, and gives back what is held for it: each
/// frame has an allowance and the time its size takes on the slowest link.
pub(super) struct ToClient {
    socket: SplitSink<WebSocket, WsMessage>,
    allowance: Duration,
    slowest_link: u64,
}

impl ToClient {
    pub(super) fn new(socket: SplitSink<WebSocket, WsMessage>, config: &crate::Config) -> Self {
        Self {
            socket,
            allowance: config.large_reply_timeout,
            slowest_link: config.slowest_link_bytes_per_second.max(1),
        }
    }

    pub(super) async fn send(&mut self, message: WsMessage) -> Result<(), &'static str> {
        let size = reply_len(&message) as u64;
        let bound = self.allowance + Duration::from_secs(size / self.slowest_link);
        match tokio::time::timeout(bound, self.socket.send(message)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err("send failed"),
            Err(_) => Err("not taken in time"),
        }
    }
}

/// What a client sent.
pub(super) enum Said {
    Frame(Box<pb::ClientFrame>),
    /// Which axum answers itself.
    Ping,
    Pong(axum::body::Bytes),
}

/// Why a connection ended that its client closed.
pub(super) const CLOSED: &str = "closed by the client";

/// The next client message.
pub(super) async fn next_message(
    rx: &mut futures_util::stream::SplitStream<WebSocket>,
) -> Result<Said, &'static str> {
    match rx.next().await {
        None => Err("closed"),
        Some(Err(_)) => Err("read failed"),
        Some(Ok(WsMessage::Binary(bytes))) => pb::ClientFrame::decode(bytes.as_ref())
            .map(|frame| Said::Frame(Box::new(frame)))
            .map_err(|_| "undecodable frame"),
        Some(Ok(WsMessage::Close(_))) => Err(CLOSED),
        Some(Ok(WsMessage::Ping(_))) => Ok(Said::Ping),
        Some(Ok(WsMessage::Pong(answer))) => Ok(Said::Pong(answer)),
        Some(Ok(WsMessage::Text(_))) => Err("text frame"),
    }
}

/// The next client frame, skipping pings and pongs.
pub(super) async fn next_frame(
    rx: &mut futures_util::stream::SplitStream<WebSocket>,
) -> Result<pb::ClientFrame, &'static str> {
    loop {
        if let Said::Frame(frame) = next_message(rx).await? {
            return Ok(*frame);
        }
    }
}
