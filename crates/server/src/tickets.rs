//! Redeeming a call ticket another server signed: `POST /v1/calls/ticket`.
//!
//! The ticket says that the server hosting a space (its issuer) admits a
//! device to one call there. This server gives that device a token for its
//! own LiveKit only when all of these hold, in this order, so nothing is
//! fetched for a request that fails steps 1-4, and only for a client
//! network and a person within their rate limits:
//!
//! 1. the device signed the presentation, naming this server, within 5
//!    minutes of now, with a nonce not seen before;
//! 2. the ticket names this server and hasn't expired;
//! 3. its identity's own document, as presented, lists the device, so the
//!    request is that person's;
//! 4. that identity is one this server serves (a home account here or a
//!    member of its community), or its issuer is a network peer of this
//!    server;
//! 5. the issuer's key, from the card at the issuer's own domain, signed
//!    the ticket;
//! 6. the newest document this server knows of that identity lists the
//!    device still.
//!
//! The document is stored only in step 6: step 4 lets a network issuer's
//! tickets through for identities this server knows nothing of, so only a
//! ticket the issuer signed may leave one behind.
//!
//! The token admits to a room named by the issuer, the space and the
//! channel, so a ticket can never reach one of this server's own rooms or
//! another issuer's.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use moose_core::address::Host;
use moose_core::identity::verify_document;
use moose_core::keys::{PublicKey, Purpose};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, ErrorCode};
use serde::Serialize;
use serde_json::json;

use crate::App;
use crate::account::Failure;
use crate::calls::{self, TOKEN_SECONDS};
use crate::doors::Tell;
use crate::gateway::client_ip;
use crate::servers::NoKey;

/// How far a presentation's time may be from this server's clock.
pub const PRESENTED_WITHIN: u64 = 300;
/// The largest request: a ticket, a presentation and an identity
/// document with its device certificates.
pub const MAX_REDEEM_BYTES: usize = 64 * 1024;
/// What a ticket may let a device publish, as LiveKit names track sources.
const SOURCES: [&str; 4] = ["microphone", "camera", "screen_share", "screen_share_audio"];

/// A call held for another server: the room every device its ticket
/// admits shares, named by the issuer's domain, the space and the channel
/// (never this server's own `{space}.{channel}`).
pub fn outside_room(issuer: &Host, space: u64, channel: u64) -> String {
    format!("{issuer}/{space}/{channel}")
}

#[derive(Serialize)]
pub struct Token {
    pub livekit_url: String,
    pub token: String,
    pub room: String,
}

fn refused(status: StatusCode, code: ErrorCode, message: &str, cause: &str) -> Failure {
    Failure::new(status, code, message).because(cause)
}

fn forged(cause: &str) -> Failure {
    refused(
        StatusCode::FORBIDDEN,
        ErrorCode::TicketForged,
        "This call's ticket couldn't be verified. Join the call again.",
        cause,
    )
}

fn expired(cause: &str) -> Failure {
    refused(
        StatusCode::FORBIDDEN,
        ErrorCode::TicketExpired,
        "This call's ticket ran out, or this device's clock is wrong. Check the clock, then join the call again.",
        cause,
    )
}

fn not_served(cause: &str) -> Failure {
    refused(
        StatusCode::FORBIDDEN,
        ErrorCode::TicketNotServed,
        "This server doesn't run calls for this account.",
        cause,
    )
}

fn unavailable(cause: &str) -> Failure {
    refused(
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Unavailable,
        "Voice isn't available on this server right now. Text keeps working.",
        cause,
    )
}

/// A ticket presented to this server, of which steps 1 to 3 hold.
pub(crate) struct Presented {
    presentation: pb::TicketPresentation,
    ticket: pb::CallTicket,
    signed_ticket: pb::Signed,
    pub identity: PublicKey,
    pub device: PublicKey,
    pub issuer: Host,
    sealed: bool,
    document: pb::Signed,
}

/// Reads a `RedeemTicket` sent to `here` at `now`.
pub(crate) fn read_presented(body: &[u8], here: &Host, now: u64) -> Result<Presented, Failure> {
    let malformed =
        || Failure::bad_request("The app sent a ticket this server can't read. Update the app.");
    let redeem = pb::RedeemTicket::decode(body).map_err(|_| malformed())?;
    let presented = redeem.presentation.ok_or_else(malformed)?;
    let presentation =
        pb::TicketPresentation::decode(presented.body.as_slice()).map_err(|_| malformed())?;
    let signed_ticket = presentation.ticket.clone().ok_or_else(malformed)?;
    let ticket = pb::CallTicket::decode(signed_ticket.body.as_slice()).map_err(|_| malformed())?;
    let identity = PublicKey::from_bytes(&ticket.identity).map_err(|_| malformed())?;
    let device = PublicKey::from_bytes(&ticket.device).map_err(|_| malformed())?;
    let issuer = Host::parse(&ticket.issuer).map_err(|_| malformed())?;
    if presentation.nonce.len() != 16 {
        return Err(malformed());
    }

    // 1. The ticket's own device presented it, here, now.
    device
        .verify(Purpose::TicketPresentation, &presented)
        .map_err(|_| forged("a presentation the ticket's device didn't sign"))?;
    let here = here.to_string();
    if presentation.via != here {
        return Err(not_served("a presentation naming another server"));
    }
    if presentation.time.abs_diff(now) > PRESENTED_WITHIN {
        return Err(expired("a presentation more than 5 minutes from now"));
    }
    // 2. For this server, still current.
    if ticket.via != here {
        return Err(not_served("a ticket for another server"));
    }
    if ticket.expires < now {
        return Err(expired("an expired ticket"));
    }
    // 3. Presented by its identity, whose own document lists the device.
    // Read only: nothing is stored yet.
    let document = redeem
        .identity_document
        .ok_or_else(|| forged("no identity document"))?;
    let shown = verify_document(&document)
        .map_err(|_| forged("an identity document that doesn't verify"))?;
    if shown.identity_key != identity || shown.device(&device).is_err() {
        return Err(forged("a device its identity's document doesn't list"));
    }
    Ok(Presented {
        presentation,
        ticket,
        signed_ticket,
        identity,
        device,
        issuer,
        sealed: redeem.sealed,
        document,
    })
}

/// `POST /v1/calls/ticket`: a `RedeemTicket`, answered with a LiveKit
/// token for the ticket's call, as JSON.
pub async fn redeem(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Token>, Failure> {
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    app.ticket_limits
        .take(ip, Instant::now())
        .map_err(Failure::limited)?;
    let Some(livekit) = app
        .calls
        .livekit_config()
        .filter(|_| app.config.federated_calls)
    else {
        return Err(unavailable(
            "tickets redeemed with federated calls off or no LiveKit",
        ));
    };
    let now = crate::gateway::now_seconds();
    let Presented {
        presentation,
        ticket,
        signed_ticket,
        identity,
        device,
        issuer,
        sealed,
        document,
    } = read_presented(&body, &app.config.domain, now)?;
    // 4. An identity this server serves, or an issuer in its network.
    let home: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = $1)")
            .bind(identity.as_bytes().as_slice())
            .fetch_one(&app.pool)
            .await?;
    let known = app.community.member_identity(&identity).await;
    if app.network.lists(&issuer)
        && let Err(NoKey::Limited(wait)) = app.peers.key_known(&issuer, false).await
    {
        return Err(Failure::limited(wait));
    }
    let served = home || known.is_some();
    if !served && app.network.shares(&app, &issuer).await != crate::network::Shared::Yes {
        return Err(not_served(
            "a ticket for an identity neither at home nor a member here, from an issuer outside this server's network",
        ));
    }
    // 5. Signed by the issuer, as its card says.
    let issuers_key = async |again| -> Result<PublicKey, Failure> {
        let read = if served && !app.network.lists(&issuer) {
            app.peers.key_for_person(&issuer, again, &identity).await
        } else {
            crate::peer::key_of(&app, &issuer, again, ip).await?
        };
        read.map_err(|e| match e {
            NoKey::Limited(wait) => Failure::limited(wait),
            NoKey::Unread(e) => unavailable(&e.to_string()),
        })
    };
    let key = issuers_key(false).await?;
    if key.verify(Purpose::CallTicket, &signed_ticket).is_err() {
        // Its key may have changed since its card was read.
        issuers_key(true)
            .await?
            .verify(Purpose::CallTicket, &signed_ticket)
            .map_err(|_| forged("a ticket its issuer's key didn't sign"))?;
    }
    // 6. Not suspended or deleted here.
    let keys = crate::operator::keys_of(&identity, known.as_ref());
    if crate::operator::shut_out(&app.pool, &keys).await?.is_some() {
        return Err(not_served("a ticket for a suspended or deleted account"));
    }
    // 7. Not removed since, by a newer document known here.
    let (document, _) =
        crate::identity::accept_document(&app.pool, &app.events, &document, known, None)
            .await
            .map_err(|_| forged("an identity document that doesn't verify"))?;
    if document.identity_key != identity || document.device(&device).is_err() {
        return Err(forged("a device its identity's document doesn't list"));
    }
    // Someone who is nobody's here goes on by the door they came through.
    let tell = if served {
        crate::doors::tell_for(&app, &identity).await
    } else {
        Tell::Nothing
    };
    let way = crate::doors::way(&headers);
    let livekit_url =
        crate::doors::address_for(&app.config, &livekit.public_url, tell, way.as_ref())
            .ok_or_else(|| {
                refused(
                    StatusCode::FORBIDDEN,
                    ErrorCode::NotPermitted,
                    calls::NO_WAY,
                    "a ticket redeemed without a door that works",
                )
            })?;
    // Each presentation once: kept past the time it could be accepted.
    let fresh = sqlx::query(
        "INSERT INTO ticket_nonces (nonce, until)
         VALUES ($1, now() + make_interval(secs => $2)) ON CONFLICT (nonce) DO NOTHING",
    )
    .bind(presentation.nonce.as_slice())
    .bind((2 * PRESENTED_WITHIN) as f64)
    .execute(&app.pool)
    .await?
    .rows_affected()
        == 1;
    if !fresh {
        return Err(forged("a presentation already redeemed"));
    }

    let publish: Vec<&str> = SOURCES
        .into_iter()
        .filter(|s| ticket.publish.iter().any(|p| p == s))
        .collect();
    let room = outside_room(&issuer, ticket.space, ticket.channel);
    let token = calls::sign(
        &livekit.api_secret,
        &json!({
            "iss": livekit.api_key,
            "sub": calls::b64(device.as_bytes()),
            "name": calls::b64(identity.as_bytes()),
            "nbf": now.saturating_sub(60),
            "exp": now + TOKEN_SECONDS,
            "attributes": calls::attributes(sealed),
            "video": {
                "room": room,
                "roomJoin": true,
                "canSubscribe": true,
                "canPublish": !publish.is_empty(),
                "canPublishData": false,
                "canPublishSources": publish,
            },
        }),
    );
    Ok(Json(Token {
        livekit_url,
        token,
        room,
    }))
}

/// Forgets nonces whose presentations could no longer be accepted.
pub async fn expire(pool: &sqlx::PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM ticket_nonces WHERE until < now()")
        .execute(pool)
        .await
        .map(|_| ())
}
