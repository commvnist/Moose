//! The gateway: one WebSocket per device, carrying protobuf frames. Here are
//! the places and limits of its connections; [`signed`] runs them, [`line`]
//! those that say no account, [`frames`] reads and writes, [`answers`] does
//! what is asked.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::http::HeaderMap;
use moose_crypto::keys::PublicKey;
use moose_proto::v1 as pb;
use tokio::sync::oneshot;

use crate::App;
use crate::community::{prefix, site};
use crate::limits::{Limiter, Place, Places};

mod answers;
mod frames;
mod line;
mod signed;

pub use frames::Replies;
pub(crate) use frames::To;
#[cfg(feature = "fuzzing")]
pub(crate) use frames::sized;
pub use line::{Lines, upgrade as upgrade_line};
pub(crate) use signed::still_listed;
pub use signed::upgrade;

/// What each connection keeps for reading, for as long as it is open: most
/// frames fit, and a larger one gets room of its own. Unset it is 128 KiB,
/// more than all else a connection holds.
const READ_BUFFER_BYTES: usize = 8 * 1024;
/// A frame's largest size, in both directions: the 16 MiB that WebSocket
/// clients accept by default, which holds a commit with its welcome.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// How long a socket may take to send its sign-in, after the challenge.
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
/// What a socket may read before it signs in: an `Auth` frame holds a
/// signature and the steps of its account that the server lacks, some hundred
/// at most.
pub const SIGNING_IN_BYTES: usize = 64 * 1024;
/// Sockets not yet signed in, per client network, per site (an IPv6
/// /56, else the IPv4 address) and in all: each holds at most
/// `SIGNING_IN_BYTES` and a socket's buffers for `AUTH_TIMEOUT`. Clients
/// sign in at once and retry a refusal later. With all `SIGNING_IN` held,
/// the socket waiting longest is closed for a new one (`SigningIn`).
pub const SIGNING_IN_PER_NETWORK: usize = 16;
pub const SIGNING_IN_PER_SITE: usize = 32;
pub const SIGNING_IN: usize = 512;
/// Sign-ins per client network: as many at once as the network may hold
/// signed-in sockets (`SOCKETS_PER_NETWORK`), so every device behind one
/// NAT reconnects together after a restart or a network change, then one
/// a second. Per site (an IPv6 /56, else the IPv4 address) twice that, so
/// a range of many /64s gets no more than a few sites' worth. A sign-in
/// proves a device key, so these bound work, not guessing (passwords have
/// their own limits, `account`).
pub const SIGN_INS_PER_NETWORK: f64 = SOCKETS_PER_NETWORK as f64;
pub const SIGN_INS_PER_NETWORK_PER_SECOND: f64 = 1.0;
pub const SIGN_INS_PER_SITE: f64 = SOCKETS_PER_SITE as f64;
pub const SIGN_INS_PER_SITE_PER_SECOND: f64 = 2.0;
/// Gateway sign-ins per client network and per site, as
/// `SIGN_INS_PER_NETWORK` and `SIGN_INS_PER_SITE` say.
pub struct SignInLimits {
    by_network: Limiter<String>,
    by_site: Limiter<String>,
}

impl Default for SignInLimits {
    fn default() -> Self {
        Self {
            by_network: Limiter::new(SIGN_INS_PER_NETWORK_PER_SECOND, SIGN_INS_PER_NETWORK),
            by_site: Limiter::new(SIGN_INS_PER_SITE_PER_SECOND, SIGN_INS_PER_SITE),
        }
    }
}

impl SignInLimits {
    /// Spends one sign-in from `ip`'s network and its site at `now`, or
    /// from neither. On refusal, how long until the refusing limit allows
    /// one, in whole seconds.
    fn spend(&self, ip: IpAddr, now: Instant) -> Result<(), u64> {
        let site = self.by_site.charge(&site(ip), now)?;
        self.by_network.take(&prefix(ip), now)?;
        site.keep();
        Ok(())
    }
}

/// Signed-in sockets per identity: each of its devices, in a few tabs or
/// apps, with room to spare. Each may send frames of `MAX_FRAME_BYTES`,
/// and its connection buffers a frame until it has all of it.
pub const SOCKETS_PER_IDENTITY: usize = 32;
/// Signed-in sockets per client network (an IPv4 address or IPv6 /64)
/// and per site (`community::site`: an IPv6 /56), held for each socket's
/// life: room for an office, school or carrier NAT of a hundred people
/// with two devices each behind one address. Only members get these, and
/// a frame arriving on each holds at most 4 GiB per network.
pub const SOCKETS_PER_NETWORK: usize = 256;
pub const SOCKETS_PER_SITE: usize = 512;
/// Of those, sockets of accounts made by open sign-up that aren't a member
/// of this server's community ([`SocketHeld::recount`]). Such an account
/// costs no more than waiting, so these get far fewer: a network's hold at
/// most 128 MiB in frames.
pub const NON_MEMBER_SOCKETS_PER_NETWORK: usize = 8;
pub const NON_MEMBER_SOCKETS_PER_SITE: usize = 16;

/// Places for sockets not yet signed in. A network or site that holds
/// its share is refused. Past `SIGNING_IN` in all, the socket that has
/// waited longest is closed to make room, so sockets opened only to hold
/// places (from many sites) shorten one another's wait instead of keeping
/// everyone else out: a client signs in within moments of connecting.
pub struct SigningIn {
    by_network: Arc<Places<String>>,
    by_site: Arc<Places<String>>,
    /// Each waiting socket's sender, by when it was opened; dropping one
    /// tells its socket to close.
    waiting: std::sync::Mutex<(u64, BTreeMap<u64, oneshot::Sender<()>>)>,
}

impl Default for SigningIn {
    fn default() -> Self {
        Self {
            by_network: Places::new(SIGNING_IN_PER_NETWORK, usize::MAX),
            by_site: Places::new(SIGNING_IN_PER_SITE, usize::MAX),
            waiting: std::sync::Mutex::new((0, BTreeMap::new())),
        }
    }
}

impl SigningIn {
    /// A place for a socket from `ip` to sign in, unless its network or
    /// site holds its share. Closes the socket waiting longest if every
    /// place is held.
    fn take(self: &Arc<Self>, ip: IpAddr) -> Option<WaitingPlace> {
        let network = self.by_network.take(prefix(ip))?;
        let site = self.by_site.take(site(ip))?;
        let (closed, evicted) = oneshot::channel();
        let mut waiting = self.waiting.lock().expect("signing-in lock");
        let (next, by_age) = &mut *waiting;
        let id = *next;
        *next += 1;
        // Dropped here: its socket closes as soon as it is next polled.
        let oldest = if by_age.len() >= SIGNING_IN {
            by_age.pop_first()
        } else {
            None
        };
        by_age.insert(id, closed);
        drop(waiting);
        drop(oldest);
        Some(WaitingPlace {
            _network: network,
            _site: site,
            id,
            places: self.clone(),
            evicted,
        })
    }
}

/// A socket's place among those signing in, given back when dropped.
struct WaitingPlace {
    _network: Place<String>,
    _site: Place<String>,
    id: u64,
    places: Arc<SigningIn>,
    /// Ready once the socket must close for a newer one.
    evicted: oneshot::Receiver<()>,
}

impl Drop for WaitingPlace {
    fn drop(&mut self) {
        let mut waiting = self.places.waiting.lock().expect("signing-in lock");
        let closed = waiting.1.remove(&self.id);
        drop(waiting);
        drop(closed);
    }
}

/// Places for signed-in sockets, each held for a socket's life.
pub struct SocketPlaces {
    by_identity: Arc<Places<PublicKey>>,
    by_network: Arc<Places<String>>,
    by_site: Arc<Places<String>>,
    non_members_by_network: Arc<Places<String>>,
    non_members_by_site: Arc<Places<String>>,
}

impl Default for SocketPlaces {
    fn default() -> Self {
        Self {
            by_identity: Places::new(SOCKETS_PER_IDENTITY, usize::MAX),
            by_network: Places::new(SOCKETS_PER_NETWORK, usize::MAX),
            by_site: Places::new(SOCKETS_PER_SITE, usize::MAX),
            non_members_by_network: Places::new(NON_MEMBER_SOCKETS_PER_NETWORK, usize::MAX),
            non_members_by_site: Places::new(NON_MEMBER_SOCKETS_PER_SITE, usize::MAX),
        }
    }
}

/// The places one signed-in socket holds, given back when dropped.
struct SocketHeld {
    _places: [Place<String>; 2],
    _identity: Place<PublicKey>,
    /// Its places among the non-members, while it is counted as one.
    non_member: Option<[Place<String>; 2]>,
}

impl SocketHeld {
    /// Counts the socket, from `ip`, as a member's or not from now on. One
    /// that becomes a member's gives its place among the others back, so
    /// the next person behind its address gets in; one that stops being
    /// takes a place again, or it would have kept one for nothing.
    fn recount(&mut self, sockets: &SocketPlaces, ip: IpAddr, member: bool) -> Result<(), NoPlace> {
        if member {
            self.non_member = None;
        } else if self.non_member.is_none() {
            self.non_member = Some(sockets.non_member(ip).ok_or(NoPlace::Network)?);
        }
        Ok(())
    }
}

/// Why a socket got no place.
enum NoPlace {
    Identity,
    Network,
}

impl SocketPlaces {
    /// Places for a socket of `identity` from `ip`, a member or not.
    fn take(&self, identity: PublicKey, ip: IpAddr, member: bool) -> Result<SocketHeld, NoPlace> {
        let mut held = SocketHeld {
            _identity: self.by_identity.take(identity).ok_or(NoPlace::Identity)?,
            _places: [
                self.by_network.take(prefix(ip)).ok_or(NoPlace::Network)?,
                self.by_site.take(site(ip)).ok_or(NoPlace::Network)?,
            ],
            non_member: None,
        };
        held.recount(self, ip, member)?;
        Ok(held)
    }

    /// The places of its network alone, for a connection that says nobody's
    /// name.
    fn of_network(&self, ip: IpAddr) -> Option<[Place<String>; 2]> {
        Some([
            self.by_network.take(prefix(ip))?,
            self.by_site.take(site(ip))?,
        ])
    }

    fn non_member(&self, ip: IpAddr) -> Option<[Place<String>; 2]> {
        Some([
            self.non_members_by_network.take(prefix(ip))?,
            self.non_members_by_site.take(site(ip))?,
        ])
    }
}

/// Spaces one connection may have open.
const MAX_OPEN_SPACES: usize = 1_000;

pub fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The client's address: the TCP peer, or the proxy's last
/// `X-Forwarded-For` entry when the server runs behind one.
pub fn client_ip(behind_proxy: bool, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
    if behind_proxy {
        let forwarded = headers
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .last()
            .and_then(|v| v.trim().parse().ok());
        if let Some(ip) = forwarded {
            return ip;
        }
    }
    peer.ip()
}

/// Sends `event` about `identity` to the members of each space it belongs
/// to: the community and every conversation.
pub(crate) async fn announce_where_member(app: &App, identity: PublicKey, event: pb::event::Event) {
    if app.community.is_member(&identity).await {
        app.community.announce(event.clone()).await;
    }
    for space in app.spaces.all().await {
        if space.is_member(&identity).await {
            app.events.room().await;
            space.announce(event.clone()).await;
        }
    }
}

/// Why a socket is closed to sign in again later. The app says its own
/// network's crowd keeps it out only where a reason says "from your
/// network" (web/src/worker.ts, `OWN_NETWORK`), as the test below holds.
const SIGN_INS_FROM_NETWORK: &str = "Too many sign-ins from your network.";
const OPEN_FROM_NETWORK: &str = "Too many connections are open from your network.";
const SIGNING_IN_EVERYWHERE: &str = "Too many connections are signing in.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_network_s_own_crowd_is_said_to_come_from_it() {
        for reason in [SIGN_INS_FROM_NETWORK, OPEN_FROM_NETWORK] {
            assert!(reason.contains("from your network"), "{reason}");
        }
        assert!(!SIGNING_IN_EVERYWHERE.contains("from your network"));
    }

    #[test]
    fn the_client_address_comes_from_the_proxy_only_when_configured() {
        let peer: SocketAddr = "10.0.0.2:5000".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            "198.51.100.1, 203.0.113.9".parse().unwrap(),
        );
        assert_eq!(client_ip(false, peer, &headers), peer.ip());
        // The proxy appends the address it saw; earlier entries are the client's own claims.
        assert_eq!(
            client_ip(true, peer, &headers),
            "203.0.113.9".parse::<IpAddr>().unwrap()
        );
        assert_eq!(client_ip(true, peer, &HeaderMap::new()), peer.ip());
    }

    #[test]
    fn sign_ins_from_many_networks_of_one_site_are_limited_by_the_site() {
        let limits = SignInLimits::default();
        let now = Instant::now();
        let per_network = SIGN_INS_PER_NETWORK as usize;
        // Each /64 of 2001:db8:0:100::/56 signs in as often as its own
        // limit allows at once, until the site's limit refuses.
        let mut spent = 0;
        let refused = (0..=0xffu16).find_map(|network| {
            let ip: IpAddr = format!("2001:db8:0:1{network:02x}::1").parse().unwrap();
            for _ in 0..per_network {
                match limits.spend(ip, now) {
                    Ok(()) => spent += 1,
                    Err(wait) => return Some(wait),
                }
            }
            None
        });
        assert_eq!(
            spent, SIGN_INS_PER_SITE as usize,
            "sign-ins before the site's refusal"
        );
        let wait = refused.expect("no sign-in refused by the site");
        assert!(wait >= 1, "a refusal without a wait");
        // Another site is not held back.
        limits
            .spend("2001:db8:0:200::1".parse().unwrap(), now)
            .unwrap();
    }
}
