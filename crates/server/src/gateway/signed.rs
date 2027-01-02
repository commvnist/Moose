//! A device's signed-in connection: its sign-in, its requests and events.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use moose_crypto::keys::PublicKey;
use moose_log::wait;
use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request, response::Result as Reply};
use tokio::sync::broadcast;

use super::answers::handle;
use super::frames::*;
use super::*;
use crate::account::steps::{self, LoginError, Session};
use crate::community::CommunityService;
use crate::delivery::ended::Of;
use crate::error::ApiError;
use crate::hearing::Hearing;
use crate::limits::Bucket;
use crate::presence::{Connected, InUse};
use crate::random_bytes;

/// How long an answer to whether an identity is an account's here stands:
/// the account may change its key.
const ACCOUNT_STANDS: Duration = Duration::from_secs(60);

/// How often a device may say whether it is in use: at once, and a second
/// after that.
const SET_IDLE_BURST: f64 = 10.0;

const SET_IDLE_PER_SECOND: f64 = 0.1;

/// What one connection's identity is here, as last read: whether it is a
/// member and a bot of the server's community while that's state is as it is,
/// and of which account, as last asked of the database.
#[derive(Default)]
struct AccountHere {
    member: Option<(u64, bool, bool)>,
    account: Option<(Option<bool>, Instant)>,
}

/// What a signed-in identity is here now.
struct Standing {
    /// Whether it may be signed in at all: it has an account here, or is a
    /// bot that the server's community names.
    belongs: bool,
    /// Whether it cost something to get: a member's of the server's
    /// community, or an account's that an invite or the setup link made. One
    /// made by open sign-up costs no more than waiting.
    vouched: bool,
}

impl AccountHere {
    async fn standing(&mut self, app: &App, identity: &PublicKey) -> Result<Standing, sqlx::Error> {
        // Asked before each frame: read again only once the state changed.
        let written = app.community.written();
        let (member, bot) = match self.member {
            Some((at, member, bot)) if at == written => (member, bot),
            _ => {
                let member = app.community.is_member(identity).await;
                let bot = app.community.is_bot(identity).await;
                self.member = Some((written, member, bot));
                (member, bot)
            }
        };
        let openly = match self.account {
            _ if bot => None,
            Some((openly, asked)) if asked.elapsed() < ACCOUNT_STANDS => openly,
            _ => {
                let openly = crate::account::signed_up_openly(&app.pool, identity).await?;
                self.account = Some((openly, Instant::now()));
                openly
            }
        };
        Ok(Standing {
            belongs: bot || openly.is_some(),
            vouched: member || openly == Some(false),
        })
    }
}

/// The spaces a connection opened (the community from the start), each
/// counted as connected for its device while the connection lasts.
struct Opened {
    events: Arc<crate::events::Events>,
    device: PublicKey,
    spaces: std::collections::HashSet<u64>,
}

impl Opened {
    fn new(events: Arc<crate::events::Events>, device: PublicKey) -> Self {
        let mut opened = Opened {
            events,
            device,
            spaces: std::collections::HashSet::new(),
        };
        opened.open(0);
        opened
    }

    fn open(&mut self, space: u64) {
        if self.spaces.insert(space) {
            self.events.device_opened(space, self.device);
        }
    }

    fn contains(&self, space: &u64) -> bool {
        self.spaces.contains(space)
    }

    fn len(&self) -> usize {
        self.spaces.len()
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        for &space in &self.spaces {
            self.events.device_closed(space, self.device);
        }
    }
}

/// A place among `those` whose connections wait, and what one may read till
/// then, for the connection from `peer`, whose client is at `ip`; or what it is
/// refused with.
pub(super) fn waiting(
    app: &App,
    those: &Arc<SigningIn>,
    peer: &SocketAddr,
    ip: IpAddr,
) -> Result<Unsigned, Box<Response>> {
    let Some(place) = those.take(ip) else {
        let refused = (
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "Too many connections are signing in. Try again in a moment.",
        );
        return Err(Box::new(refused.into_response()));
    };
    let Some(allowance) = app.allowances.of(peer) else {
        tracing::error!(
            "gateway connection has no read allowance: serve the router with moose_server::serve"
        );
        return Err(Box::new(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        ));
    };
    // From here, before the socket is handed over, so bytes sent right
    // after the upgrade count too.
    allowance.limit(SIGNING_IN_BYTES);
    Ok(Unsigned { place, allowance })
}

pub async fn upgrade(
    ws: WebSocketUpgrade,
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    let way = crate::doors::way(&headers);
    let unsigned = match waiting(&app, &app.signing_in, &peer, ip) {
        Ok(unsigned) => unsigned,
        Err(refused) => return *refused,
    };
    ws.read_buffer_size(READ_BUFFER_BYTES)
        .max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            if let Err(reason) = run(app, socket, ip, unsigned, way).await {
                tracing::debug!(reason, "gateway connection closed");
            }
        })
}

/// The `Ready` answering `session`'s opening of the conversation
/// `community`.
async fn opened_ready(
    app: &App,
    community: &CommunityService,
    session: &Session,
    id: Vec<u8>,
) -> pb::Ready {
    let member = community.is_member(&session.identity).await;
    let (last_resort_held, key_packages_held) =
        crate::delivery::key_packages_held(&app.pool, community.space(), &session.device).await;
    pb::Ready {
        session: id,
        member,
        head: community.head().await,
        needs_founding: !community.is_founded().await,
        shared_groups: app.events.group_mode() == moose_log::encryption::GroupMode::Shared,
        last_resort_held,
        key_packages_held,
        message_timer: true,
        server_time: now_seconds(),
        door: door_for(app, member, &session.identity).await,
        statuses: true,
        hidden: crate::status::opened(app, community, &session.identity).await,
        max_file: app.media.max_file(),
        // Those of the community alone.
        max_library_file: 0,
        max_release_files: 0,
        tokens_ended: ended(app, Of::Community).await,
        numbers_lost: numbers_lost(app, member),
        lost_given: member && community.holds_lost().await,
        // At the sign-in alone.
        account_number: 0,
        account_head: Vec::new(),
        names_lacked: community.names_lacked(&session.identity).await,
        lines_ended: 0,
    }
}

/// The numbers of the messages this server lost, for a member.
pub(super) fn numbers_lost(app: &App, member: bool) -> Vec<pb::NumbersLost> {
    let lost = app.numbers_lost.iter().filter(|_| member);
    lost.map(|&(after, through)| pb::NumbersLost { after, through })
        .collect()
}

/// The number that ends the tokens of before; 0 where it can't be read: then the
/// next fetch says it.
async fn ended(app: &App, of: Of) -> u64 {
    match crate::delivery::ended::current(&app.pool, of).await {
        Ok(ended) => ended.number,
        Err(e) => {
            tracing::warn!(error = %e, "reading which tokens ended failed");
            0
        }
    }
}

/// This server's door, for a member: also where it isn't private, so that
/// apps have it before they need it. None for someone banned from this
/// server's community, in any conversation.
async fn door_for(app: &App, member: bool, identity: &PublicKey) -> String {
    let Some(door) = app.config.door.as_ref().filter(|_| member) else {
        return String::new();
    };
    match crate::doors::tell_for(app, identity).await {
        crate::doors::Tell::Door => door.as_str().to_owned(),
        crate::doors::Tell::Nothing => String::new(),
    }
}

pub(super) fn not_open() -> ApiError {
    ApiError::new(
        ErrorCode::NotFound,
        "That conversation isn't open on this connection, or no longer exists.",
    )
}

/// It may have been deleted long ago, or have begun after the backup that
/// this server was put back to. Nothing here tells which.
pub(super) fn not_known() -> ApiError {
    ApiError::new(
        ErrorCode::NotFound,
        "This server doesn't know this conversation: it was deleted, or the server was put back to a backup from before it began. What this device has of it stays here.",
    )
}

/// A socket not yet signed in: it holds a place among those signing in,
/// and reads no more than a sign-in needs.
pub(super) struct Unsigned {
    pub(super) place: WaitingPlace,
    pub(super) allowance: Arc<crate::metered::Allowance>,
}

async fn run(
    app: Arc<App>,
    socket: WebSocket,
    ip: IpAddr,
    unsigned: Unsigned,
    way: Option<crate::doors::Door>,
) -> Result<(), &'static str> {
    // The frame limit is the socket's, set at upgrade: until it signs in,
    // the connection under it reads only what an `Auth` frame needs (its
    // allowance, also set at upgrade).
    let Unsigned {
        mut place,
        allowance,
    } = unsigned;
    let (tx, mut rx) = socket.split();
    let mut tx = ToClient::new(tx, &app.config);
    let nonce: [u8; 32] = random_bytes();
    let challenge = pb::Challenge {
        nonce: nonce.to_vec(),
        server_name: app.config.domain.to_string(),
    };
    tx.send(frame(0, pb::server_frame::Frame::Challenge(challenge)))
        .await?;

    // Authentication.
    let first = tokio::select! {
        first = tokio::time::timeout(AUTH_TIMEOUT, next_frame(&mut rx)) => {
            first.map_err(|_| "no auth in time")??
        }
        _ = &mut place.evicted => {
            let _ = tx.send(try_again(1, SIGNING_IN_EVERYWHERE)).await;
            return Err("closed for a newer socket signing in");
        }
    };
    let request_id = first.request_id;
    let Some(Request::Auth(auth)) = first.request else {
        let e = ApiError::new(ErrorCode::NotAuthenticated, "Sign in first.");
        let _ = tx
            .send(COMMUNITY.error(request_id, &e, "request before auth"))
            .await;
        return Err("request before auth");
    };
    let says_got = auth.says_got;
    let now = Instant::now();
    if let Err(wait) = app.sign_ins.spend(ip, now) {
        let e = ApiError::new(
            ErrorCode::RateLimited,
            format!("Slow down. Try again {}.", wait::after(wait)),
        );
        let _ = tx.send(COMMUNITY.error(request_id, &e, "auth rate")).await;
        let _ = tx.send(try_again(wait, SIGN_INS_FROM_NETWORK)).await;
        return Err("auth rate limited");
    }
    // Before the device is checked, so a removal stored from then on
    // closes this connection.
    let mut revocations = app.events.revocations();
    let said = auth.hidden();
    let (mut session, chain) = match steps::login(&app, &nonce, &auth).await {
        Ok(session) => session,
        Err(LoginError::Api(e)) => {
            let _ = tx
                .send(COMMUNITY.error(request_id, &e, "login refused"))
                .await;
            return Err("login refused");
        }
        Err(LoginError::Server(e)) => {
            let _ = tx
                .send(COMMUNITY.error(request_id, &ApiError::failed(&e), &e.to_string()))
                .await;
            return Err("login failed");
        }
    };
    session.way = way;
    let through_door = crate::doors::newest(&app, session.way.as_ref());
    let mut account = AccountHere::default();
    let vouched = match account.standing(&app, &session.identity).await {
        Ok(standing) => standing.vouched,
        Err(e) => {
            let _ = tx
                .send(COMMUNITY.error(request_id, &ApiError::internal(), &e.to_string()))
                .await;
            return Err("login failed");
        }
    };
    let mut socket = match app.sockets.take(session.identity, ip, vouched) {
        Ok(held) => held,
        Err(NoPlace::Identity) => {
            let e = ApiError::new(
                ErrorCode::RateLimited,
                "This account has too many connections open. Close some tabs or apps and try again.",
            );
            let _ = tx
                .send(COMMUNITY.error(request_id, &e, "sockets per identity"))
                .await;
            return Err("too many sockets for the identity");
        }
        Err(NoPlace::Network) => {
            let e = ApiError::new(
                ErrorCode::RateLimited,
                "Too many connections are open from your network. Try again in a moment.",
            );
            let _ = tx
                .send(COMMUNITY.error(request_id, &e, "sockets per network"))
                .await;
            return Err("too many sockets for the network");
        }
    };
    drop(place);
    allowance.lift();
    if app.config.network_bans
        && let Err(e) = app.community.seen(&session.identity, ip).await
    {
        tracing::warn!(error = %e, "could not record presence");
    }
    let session_id: [u8; 16] = random_bytes();
    // Subscribed before the head is read, so no entry falls between them; an
    // entry seen both in the head and as an event is harmless.
    let mut events = Hearing::new(app.events.subscribe(), session.identity, session.device);
    let mut returns = app.events.returns();
    let bot = app.community.is_bot(&session.identity).await;
    let greeted = async {
        let connected = Connected::new(&app, session.identity, said).await;
        let in_use = (!bot).then(|| InUse::new(&app, session.identity));
        let member = app.community.is_member(&session.identity).await;
        let (last_resort_held, key_packages_held) =
            crate::delivery::key_packages_held(&app.pool, 0, &session.device).await;
        let ready = pb::Ready {
            session: session_id.to_vec(),
            member,
            head: app.community.head().await,
            needs_founding: !app.community.is_founded().await,
            shared_groups: app.events.group_mode() == moose_log::encryption::GroupMode::Shared,
            last_resort_held,
            key_packages_held,
            message_timer: true,
            server_time: now_seconds(),
            door: door_for(&app, member, &session.identity).await,
            statuses: true,
            hidden: crate::status::opened(&app, &app.community, &session.identity).await,
            max_file: app.media.max_file(),
            max_library_file: app.media.max_library_file(),
            max_release_files: app.config.max_release_files,
            tokens_ended: ended(&app, Of::Community).await,
            lines_ended: ended(&app, Of::Lines).await,
            numbers_lost: numbers_lost(&app, member),
            lost_given: member && app.community.holds_lost().await,
            account_number: chain.number(),
            account_head: chain.head().to_vec(),
            names_lacked: app.community.names_lacked(&session.identity).await,
        };
        if through_door
            && member
            && let Err(e) = crate::doors::let_in(&app, &session.identity).await
        {
            tracing::warn!(error = %e, "that a member's app came through the door couldn't be stored");
        }
        (connected, in_use, ready)
    };
    let (_connected, mut in_use, ready) = events.during(greeted).await;
    tx.send(COMMUNITY.reply(request_id, Reply::Ready(ready)))
        .await?;

    // Requests and events. Any frame from the client, a ping included,
    // keeps the connection open for another idle timeout (120 seconds;
    // browsers, which cannot send pings, send GetHead every 60 seconds).
    let idle_timeout = app.config.idle_timeout;
    let mut limit = Bucket::new(20.0, 60.0);
    let mut idle_limit = Bucket::new(SET_IDLE_PER_SECOND, SET_IDLE_BURST);
    let idle = tokio::time::sleep(idle_timeout);
    tokio::pin!(idle);
    let mut line = crate::missed::Held::new(&app, session.device, says_got);
    // The spaces whose events this connection gets: the community, and
    // each conversation opened since.
    let mut opened = Opened::new(app.events.clone(), session.device);
    let mut assembly: Option<Assembly> = None;
    loop {
        let due = assembly.as_ref().map(|a| a.due);
        tokio::select! {
            incoming = next_message(&mut rx) => {
                let incoming = match incoming {
                    // The browser's answer, which it gives for a page asleep.
                    Ok(Said::Pong(answer)) if line.answered(&answer) => continue,
                    Ok(incoming) => incoming,
                    Err(why) => {
                        if why == CLOSED {
                            line.end = crate::missed::End::Closed;
                        }
                        return Err(why);
                    }
                };
                idle.as_mut().reset(tokio::time::Instant::now() + idle_timeout);
                line.heard();
                // Before each frame, a ping too, so nobody keeps a member's
                // place long after leaving or being removed.
                match events.during(account.standing(&app, &session.identity)).await {
                    // It reconnects, and hears at sign-in why it may not.
                    Ok(Standing { belongs: false, .. }) => {
                        let _ = tx.send(WsMessage::Close(None)).await;
                        return Err("no account here any more");
                    }
                    Ok(Standing { vouched, .. }) if socket.recount(&app.sockets, ip, vouched).is_err() => {
                        // First what is on its way, as that it was removed.
                        let told = async {
                            while let Ok(out) = events.next().await {
                                if opened.contains(&out.space) {
                                    let frame = out.frame_for(&session.device).clone();
                                    tx.send(WsMessage::Binary(frame)).await?;
                                }
                            }
                            Ok::<_, &str>(())
                        };
                        let _ = tokio::time::timeout(Duration::from_secs(1), told).await;
                        let _ = tx.send(try_again(5, OPEN_FROM_NETWORK)).await;
                        return Err("too many sockets for the network");
                    }
                    Ok(_) => {}
                    // Counted as before until the database answers again.
                    Err(e) => tracing::warn!(error = %e, "asking whether a connection's account is here failed"),
                }
                let Said::Frame(request) = incoming else { continue };
                let request = *request;
                let to = To(request.space);
                // Every frame counts against the allowance, whatever space
                // it names or whether that space exists.
                if let Err(wait) = limit.take(tokio::time::Instant::now().into_std()) {
                    let e = ApiError::new(ErrorCode::RateLimited, format!("Slow down. Try again {}.", wait::after(wait)));
                    tx.send(to.error(request.request_id, &e, "request rate")).await?;
                    continue;
                }
                // Whether the person is at this device: nothing of any
                // community's, and kept nowhere.
                if request.space == 0 && let Some(Request::SetIdle(set)) = request.request {
                    let now = tokio::time::Instant::now().into_std();
                    if let Err(wait) = idle_limit.take(now) {
                        let e = ApiError::new(ErrorCode::RateLimited, format!("Slow down. Try again {}.", wait::after(wait)));
                        tx.send(to.error(request.request_id, &e, "set idle rate")).await?;
                        continue;
                    }
                    tx.send(to.reply(request.request_id, Reply::Ok(pb::Empty {}))).await?;
                    if let Some(in_use) = &mut in_use {
                        in_use.set(!set.idle);
                        // One that just came hears how it is, not only of
                        // changes.
                        let used = crate::presence::is_used(&app, &session.identity);
                        let out = crate::presence::use_event(session.identity, used);
                        tx.send(WsMessage::Binary(out.frame.clone())).await?;
                    }
                    continue;
                }
                let opening = matches!(request.request, Some(Request::OpenSpace(_)));
                let space = if request.space == 0 {
                    None
                } else if opening || opened.contains(&request.space) {
                    match events.during(app.spaces.get(request.space)).await {
                        Ok(Some(space)) => Some(space),
                        Ok(None) => {
                            tx.send(to.error(request.request_id, &not_known(), "no such space")).await?;
                            continue;
                        }
                        Err(e @ crate::error::ServerError::SetAside(_)) => {
                            tx.send(to.error(request.request_id, &ApiError::set_aside(), &e.to_string())).await?;
                            continue;
                        }
                        Err(e) => {
                            tx.send(to.error(request.request_id, &ApiError::failed(&e), &e.to_string())).await?;
                            continue;
                        }
                    }
                } else {
                    tx.send(to.error(request.request_id, &not_open(), "space not opened")).await?;
                    continue;
                };
                let community: &CommunityService = space.as_deref().unwrap_or(&app.community);
                // A community ban shuts its identity out of the community
                // alone: the server's conversations depend on no community.
                // Starting one is the account's, not the community's.
                if !opening
                    && !matches!(request.request, Some(Request::CreateSpace(_)))
                    && community.is_banned(&session.identity).await
                {
                    tx.send(to.error(request.request_id, &ApiError::banned(), "banned")).await?;
                    continue;
                }
                let request = match request.request {
                    // Only members send commits; anyone else is refused
                    // before holding any of the process's places.
                    Some(Request::SubmitCommitPart(_))
                        if !community.is_member(&session.identity).await =>
                    {
                        assembly = None;
                        let reply = to.error(request.request_id, &ApiError::not_a_member(), "commit part");
                        tx.send(reply).await?;
                        continue;
                    }
                    Some(Request::SubmitCommitPart(part)) => {
                        match take_part(&app, session.identity, &mut assembly, to, request.request_id, part) {
                            Part::Answer(reply) => {
                                tx.send(reply).await?;
                                continue;
                            }
                            Part::Whole(commit) => pb::ClientFrame {
                                request: Some(Request::SubmitCommit(commit)),
                                ..request
                            },
                        }
                    }
                    _ => request,
                };
                if opening {
                    let response = if request.space == 0 {
                        to.error(request.request_id, &ApiError::malformed(), "open space 0")
                    } else if opened.len() >= MAX_OPEN_SPACES {
                        let e = ApiError::new(ErrorCode::Unavailable, "Too many conversations open at once on this connection.");
                        to.error(request.request_id, &e, "open spaces")
                    } else {
                        opened.open(request.space);
                        if through_door
                            && community.is_member(&session.identity).await
                            && let Err(e) = crate::doors::let_in(&app, &session.identity).await
                        {
                            tracing::warn!(error = %e, "that a member's app came through the door couldn't be stored");
                        }
                        let ready =
                            events.during(opened_ready(&app, community, &session, session_id.to_vec()))
                                .await;
                        to.reply(request.request_id, Reply::Ready(ready))
                    };
                    tx.send(response).await?;
                    continue;
                }
                // Replies that can reach the frame limit wait their turn, so
                // the server holds at most a bounded number at once however
                // many readers ask together.
                let large = match request.request {
                    // Only members reach the large-reply path; anyone else
                    // is refused below without holding any of it.
                    Some(Request::GetCommits(_) | Request::GetWelcome(_))
                        if community.is_member(&session.identity).await =>
                    {
                        match LargeReply::reserve(&app, session.identity) {
                            Some(slot) => Some(events.during(slot.acquire()).await?),
                            None => {
                                let busy = ApiError::new(
                                    ErrorCode::RateLimited,
                                    TOO_MANY_DOWNLOADS,
                                );
                                let reply = to.error(request.request_id, &busy, "large replies per member");
                                tx.send(reply).await?;
                                continue;
                            }
                        }
                    }
                    _ => None,
                };
                let joins = request.space == 0 && matches!(request.request, Some(Request::SubmitEntry(_)));
                let response = events.during(respond(&app, community, &session, ip, request)).await;
                // A join this connection made is stored: others behind its
                // address may be waiting for the place.
                if joins && app.community.is_member(&session.identity).await {
                    let _ = socket.recount(&app.sockets, ip, true);
                }
                tx.send(response).await?;
                drop(large);
            }
            event = events.next() => {
                match event {
                    Ok(out) => {
                        if opened.contains(&out.space) {
                            let frame = out.frame_for(&session.device).clone();
                            tx.send(WsMessage::Binary(frame)).await?;
                        }
                    }
                    // A client that fell behind reconnects and catches up from the log.
                    Err(broadcast::error::RecvError::Lagged(_)) => return Err("fell behind"),
                    Err(broadcast::error::RecvError::Closed) => return Err("server stopping"),
                }
            }
            // This device was removed from its identity: it signs in no
            // more, so it acts no more on the connection it has open.
            revoked = revocations.recv() => {
                let removed = match revoked {
                    // It reconnects, and hears at sign-in why it may not.
                    Ok(r) if r.shut_out && r.identity == session.identity => {
                        let _ = tx.send(WsMessage::Close(None)).await;
                        return Err("its account here ended");
                    }
                    Ok(revoked) => revoked.names(&session.identity, &session.device),
                    Err(broadcast::error::RecvError::Lagged(_)) => !still_listed(&app, &session).await,
                    Err(broadcast::error::RecvError::Closed) => return Err("server stopping"),
                };
                if removed {
                    let close = axum::extract::ws::CloseFrame {
                        code: axum::extract::ws::close_code::POLICY,
                        reason: "This device was removed from your account.".into(),
                    };
                    let _ = tx.send(WsMessage::Close(Some(close))).await;
                    return Err("device removed");
                }
            }
            // A space this device has open dropped its key packages, as its
            // member joined again from another device or after it left: it
            // reconnects and, as a member, publishes new ones.
            returned = returns.recv() => {
                let named = match returned {
                    Ok(r) => r.names(|space| opened.contains(space), &session.identity, &session.device),
                    Err(broadcast::error::RecvError::Lagged(_)) => true,
                    Err(broadcast::error::RecvError::Closed) => return Err("server stopping"),
                };
                if named {
                    let _ = tx.send(WsMessage::Close(None)).await;
                    return Err("its key packages here were dropped");
                }
            }
            () = async {
                match &in_use {
                    Some(in_use) => in_use.settled().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some(in_use) = &mut in_use {
                    in_use.set(true);
                }
            }
            // An upload in parts not finished in time lapses.
            () = async {
                match due {
                    Some(due) => tokio::time::sleep_until(due).await,
                    None => std::future::pending().await,
                }
            } => {
                assembly = None;
            }
            // Behind the event it is to follow.
            () = line.due(), if events.is_empty() => {
                tx.send(WsMessage::Ping(line.ask())).await?;
            }
            () = &mut idle => {
                line.end = crate::missed::End::Idle;
                let _ = tx.send(WsMessage::Close(None)).await;
                return Err("idle");
            }
        }
    }
}

/// Whether `session` may stay connected, for a connection that missed
/// removals: its account here isn't suspended or deleted, and the newest
/// chain of its account still lists its device. Unknown (the database
/// failing) counts as removed: the client reconnects and signs in again.
pub(crate) async fn still_listed(app: &App, session: &Session) -> bool {
    let ended = crate::operator::shut_out(&app.pool, &session.identity).await;
    if !ended.is_ok_and(|why| why.is_none()) {
        return false;
    }
    let held = steps::held(&app.pool, &session.identity).await;
    let chain = match held {
        Ok(None) => Ok(app.community.account_of(&session.identity).await),
        held => held,
    };
    match chain {
        Ok(chain) => chain.is_some_and(|chain| chain.device(&session.device).is_some()),
        Err(e) => {
            tracing::warn!(error = %e, "checking a device after missed removals failed; closing its connection");
            false
        }
    }
}

async fn respond(
    app: &Arc<App>,
    community: &CommunityService,
    session: &Session,
    ip: IpAddr,
    request: pb::ClientFrame,
) -> WsMessage {
    let id = request.request_id;
    let to = To(request.space);
    handle(app, community, to, session, Some(ip), id, request.request).await
}
