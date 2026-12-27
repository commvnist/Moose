//! `moosed front`: lets calls in through the web's port, for networks that
//! let nothing else out. It takes every connection that comes to TCP port
//! 443 and hands it on unread: what begins as a call does to the call
//! server, everything else to the web server.
//!
//! Which of the two shows in the first bytes. A call's media comes to
//! LiveKit over TCP as packets, each after its length (RFC 4571), and the
//! first is a STUN binding request, which has a fixed number at a fixed
//! place (RFC 8489). TLS, and whatever else a web server is sent, has other
//! bytes there. Both ways lead only to where these packets could go before:
//! LiveKit's port for them is open to everyone anyway.
//!
//! It has no settings, secrets or files, and writes down nothing about who
//! connects.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{ReadHalf, WriteHalf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::Notify;
use tokio::time::timeout;

/// Where it listens, inside its container.
pub const PORT: u16 = 8443;
/// The web server and the call server, by the names Compose gives them. They
/// are looked up for each connection, as each may be replaced by one with
/// another address.
const WEB: &str = "caddy:443";
const CALLS: &str = "livekit:7881";

/// How long a connection has to show what it is, and one of the two servers
/// to take it.
const FIRST_WITHIN: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 60 });
const REACHED_WITHIN: Duration = Duration::from_secs(5);
/// After this long without a word, whoever connected is asked whether they
/// are still there, and again as often. Without an answer for `STUCK` they
/// are taken to be gone.
const ASK_EVERY: Duration = Duration::from_secs(15);
/// Once a server has closed a connection and all it sent is passed on, how
/// long whoever made it may keep their own side open. The server counts it as
/// gone by then, so its limits wouldn't hold for more of them.
const LINGER: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });
/// How long whoever connected may take in nothing of what waits for them.
/// The server may have closed long since, which shows only once all it sent
/// is passed on.
const STUCK: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 300 });
/// How many connections there may be at once. For more, others make room
/// ([`Places`]).
const MOST: usize = 12_000;
/// Nobody who has something to say takes so long to begin.
const SILENT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
/// How many make room at once for others, at most, so that choosing them
/// costs next to nothing for each that comes, and how many for memory.
const TOGETHER: usize = 64;
const TOGETHER_FOR_MEMORY: usize = 512;
/// How many networks the address counts as that stands for many: where Docker
/// has no IPv6, everyone who comes over it seems to come from there.
const GATEWAY: usize = 16;
/// How often the memory in use is looked at, and what part of the most it may
/// be has room made. Past all of it the system ends the program; the web
/// server can't send so much in between that this is reached.
const LOOK_EVERY: Duration = Duration::from_millis(50);
const ENOUGH: (u64, u64) = (2, 3);
/// How often the log says that room was made.
const SAY_EVERY: Duration = Duration::from_secs(600);
/// What a server's answer waits in while whoever asked takes in nothing. It is
/// near by, so that little is enough.
const FROM_SERVER: u32 = 32 * 1024;
/// The most read at once.
const PART: usize = 16 * 1024;
/// How many connections may wait to be taken.
const WAITING: u32 = 4096;
/// How long to wait where taking one failed, as when no more files may be
/// open: at once it would fail again.
const REST: Duration = Duration::from_millis(100);

/// The bytes read before it is settled what a connection is.
const FIRST: usize = 10;
const STUN_HEADER: usize = 20;
/// Longer than any binding request.
const LONGEST: usize = 2048;

/// What a connection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Web,
    Call,
}

/// What a connection that began with `first` is, or None while that could
/// still be a call's: a packet's length, then a binding request, which says
/// how long it is itself, then STUN's fixed number.
fn kind(first: &[u8]) -> Option<Kind> {
    let pair = |at: usize| {
        first
            .get(at..at + 2)
            .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
    };
    let length = pair(0);
    let call = length.is_none_or(|l| (STUN_HEADER..=LONGEST).contains(&l))
        && first.get(2).is_none_or(|b| *b == 0)
        && first.get(3).is_none_or(|b| *b == 1)
        && pair(4).is_none_or(|l| Some(l + STUN_HEADER) == length)
        && first
            .iter()
            .skip(6)
            .zip([0x21, 0x12, 0xa4, 0x42])
            .all(|(b, fixed)| *b == fixed);
    match (call, first.len()) {
        (false, _) => Some(Kind::Web),
        (true, FIRST..) => Some(Kind::Call),
        (true, _) => None,
    }
}

/// The line that tells the web server whom a connection is from (version 1
/// of the PROXY protocol), which came from `from` to `to`.
fn proxy_line(from: SocketAddr, to: SocketAddr) -> String {
    let (from_ip, to_ip) = (from.ip().to_canonical(), to.ip().to_canonical());
    let family = if from_ip.is_ipv4() { "TCP4" } else { "TCP6" };
    format!(
        "PROXY {family} {from_ip} {to_ip} {} {}\r\n",
        from.port(),
        to.port()
    )
}

/// Runs until `stop`. Connections under way end with it.
pub async fn run(stop: impl Future<Output = ()>) -> io::Result<()> {
    run_at(PORT, WEB, CALLS, stop).await
}

/// As `run`, at a port and with servers of a test's own.
pub async fn run_at(
    port: u16,
    web: &'static str,
    calls: &'static str,
    stop: impl Future<Output = ()>,
) -> io::Result<()> {
    crate::open_files::raise_limit();
    let listener = listen(SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)))
        // A container without IPv6.
        .or_else(|_| listen(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))))?;
    tracing::info!(port, "sharing the web's port between pages and calls");
    tokio::select! {
        () = take(listener, web, calls) => {}
        () = stop => {}
    }
    Ok(())
}

/// Whether one runs on this machine.
pub async fn runs() -> bool {
    let here = TcpStream::connect((Ipv4Addr::LOCALHOST, PORT));
    matches!(timeout(REACHED_WITHIN, here).await, Ok(Ok(_)))
}

fn listen(at: SocketAddr) -> io::Result<TcpListener> {
    let socket = if at.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    socket.set_reuseaddr(true)?;
    socket.bind(at)?;
    socket.listen(WAITING)
}

/// Hands on each connection that comes.
async fn take(listener: TcpListener, web: &'static str, calls: &'static str) {
    let places = Arc::new(Places::new(MOST));
    tokio::join!(
        take_into(listener, web, calls, places.clone()),
        watch_memory(&places)
    );
}

async fn take_into(
    listener: TcpListener,
    web: &'static str,
    calls: &'static str,
    places: Arc<Places>,
) {
    let mut failing = false;
    loop {
        match listener.accept().await {
            Ok((mut stream, from)) => {
                failing = false;
                let place = places.take(from.ip());
                tokio::spawn(async move {
                    let held = &place.held;
                    tokio::select! {
                        // Whoever left, or a server that is away: nobody to
                        // tell.
                        _ = hand_on(&mut stream, from, web, calls, held) => {}
                        () = held.end.notified() => forget(&stream),
                    }
                });
            }
            Err(e) => {
                if !failing {
                    tracing::warn!(error = %e, "connections can't be taken for now");
                }
                failing = true;
                tokio::time::sleep(REST).await;
            }
        }
    }
}

async fn hand_on(
    from: &mut TcpStream,
    peer: SocketAddr,
    web: &str,
    calls: &str,
    held: &Held,
) -> io::Result<()> {
    from.set_nodelay(true)?;
    ask_whether_there(from)?;
    let mut first = [0; FIRST];
    let mut read = 0;
    let kind = timeout(FIRST_WITHIN, async {
        loop {
            match from.read(&mut first[read..]).await? {
                // Nothing said, as by a check whether this runs.
                0 if read == 0 => return Ok(None),
                0 => return Ok(Some(Kind::Web)),
                n => read += n,
            }
            if let Some(kind) = kind(&first[..read]) {
                return io::Result::Ok(Some(kind));
            }
        }
    });
    let Some(kind) = kind.await?? else {
        return Ok(());
    };
    let to = if kind == Kind::Call { calls } else { web };
    held.shown.store(true, Ordering::Relaxed);
    let mut to = timeout(REACHED_WITHIN, reach(to)).await??;
    to.set_nodelay(true)?;
    if kind == Kind::Web {
        let line = proxy_line(peer, from.local_addr()?);
        to.write_all(line.as_bytes()).await?;
    }
    to.write_all(&first[..read]).await?;
    pass_on(from, &mut to, held).await
}

async fn reach(server: &str) -> io::Result<TcpStream> {
    let mut failed = io::Error::from(io::ErrorKind::NotFound);
    for at in tokio::net::lookup_host(server).await? {
        let socket = if at.is_ipv4() {
            TcpSocket::new_v4()?
        } else {
            TcpSocket::new_v6()?
        };
        socket.set_recv_buffer_size(FROM_SERVER)?;
        match socket.connect(at).await {
            Ok(stream) => return Ok(stream),
            Err(e) => failed = e,
        }
    }
    Err(failed)
}

/// Passes on what each side says until both have ended, or `to`, the server's
/// side, has and the other lingers.
async fn pass_on(from: &mut TcpStream, to: &mut TcpStream, held: &Held) -> io::Result<()> {
    let (mut from_read, mut from_write) = from.split();
    let (mut to_read, mut to_write) = to.split();
    let there = async {
        match copy(&mut from_read, &mut to_write, held, &held.there).await {
            Ok(()) => {
                // One that is gone may have answered before.
                let _ = to_write.shutdown().await;
                Ok(())
            }
            Err(Broke::Reading(e)) => Err(e),
            // The server takes no more. What it said before is still passed
            // on, and what is said to it is read all the same: closing a
            // connection with something unread in it drops what is on its
            // way back.
            Err(Broke::Writing(_)) => {
                held.there.store(NOT, Ordering::Relaxed);
                ignore(&mut from_read).await
            }
        }
    };
    let back = async {
        match copy(&mut to_read, &mut from_write, held, &held.back).await {
            Err(Broke::Writing(e)) => Err(e),
            Ok(()) | Err(Broke::Reading(_)) => from_write.shutdown().await,
        }
    };
    tokio::pin!(there, back);
    tokio::select! {
        done = &mut there => {
            done?;
            back.await
        }
        done = &mut back => {
            done?;
            timeout(LINGER, there).await.unwrap_or(Ok(()))
        }
    }
}

/// Which side of a [`copy`] failed.
enum Broke {
    Reading(io::Error),
    Writing(io::Error),
}

/// Reads what `from` says until it ends, for nobody.
async fn ignore(from: &mut ReadHalf<'_>) -> io::Result<()> {
    loop {
        from.readable().await?;
        let mut part = [0; 1024];
        match from.try_read(&mut part) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
    }
}

/// Passes on what `from` says until it ends. What it is read into is there
/// only while there is something to read: most connections are silent. `waits`
/// says since when `to` has taken in nothing.
async fn copy(
    from: &mut ReadHalf<'_>,
    to: &mut WriteHalf<'_>,
    held: &Held,
    waits: &AtomicU64,
) -> Result<(), Broke> {
    loop {
        from.readable().await.map_err(Broke::Reading)?;
        let mut part = vec![0; PART];
        loop {
            match from.try_read(&mut part) {
                Ok(0) => return Ok(()),
                Ok(n) => {
                    let mut rest = &part[..n];
                    while !rest.is_empty() {
                        waits.store(held.now(), Ordering::Relaxed);
                        rest = &rest[to.write(rest).await.map_err(Broke::Writing)?..];
                    }
                    waits.store(NOT, Ordering::Relaxed);
                    held.moved.store(held.now(), Ordering::Relaxed);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(Broke::Reading(e)),
            }
        }
    }
}

/// Whose connection one is, as far as it can be told: an IPv4 address or an
/// IPv6 /56, what one home or office is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Network(IpAddr);

impl Network {
    fn of(ip: IpAddr) -> Self {
        Self(match ip.to_canonical() {
            IpAddr::V6(v6) => Ipv6Addr::from_bits(v6.to_bits() & (u128::MAX << 72)).into(),
            v4 => v4,
        })
    }
}

/// In `Held::there` and `back`: nothing waits.
const NOT: u64 = u64::MAX;

/// What there is to know of a connection for choosing which make room. Times
/// are in ms since the program began.
struct Held {
    network: Network,
    came: u64,
    /// Whether it has shown what it is.
    shown: AtomicBool,
    /// When something last went either way.
    moved: AtomicU64,
    /// Since when something on its way to a server has waited, and to whoever
    /// connected.
    there: AtomicU64,
    back: AtomicU64,
    began: Instant,
    end: Notify,
}

impl Held {
    fn now(&self) -> u64 {
        self.began.elapsed().as_millis() as u64
    }

    fn waits(&self) -> u64 {
        let [there, back] = [&self.there, &self.back].map(|w| w.load(Ordering::Relaxed));
        there.min(back)
    }
}

/// Why some make room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum For {
    /// Those who come.
    Others,
    Memory,
}

/// The connections there are. There is always room for one more, so that
/// nobody keeps others out by holding many open: first those go that say
/// nothing, then those of whichever network has the most.
struct Places {
    most: usize,
    began: Instant,
    gateway: Option<Network>,
    held: Mutex<HashMap<u64, Arc<Held>>>,
    next: AtomicU64,
    said: Mutex<Option<Instant>>,
}

struct Place {
    places: Arc<Places>,
    id: u64,
    held: Arc<Held>,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut held = self.places.held.lock().expect("held lock");
        held.remove(&self.id);
    }
}

impl Places {
    fn new(most: usize) -> Self {
        Self {
            most,
            began: Instant::now(),
            gateway: gateway().map(Network::of),
            held: Mutex::default(),
            next: AtomicU64::new(0),
            said: Mutex::default(),
        }
    }

    /// A place for a connection from `ip`.
    fn take(self: &Arc<Self>, ip: IpAddr) -> Place {
        if self.held.lock().expect("held lock").len() >= self.most {
            self.make_room(For::Others);
        }
        let now = self.began.elapsed().as_millis() as u64;
        let held = Arc::new(Held {
            network: Network::of(ip),
            came: now,
            shown: AtomicBool::new(false),
            moved: AtomicU64::new(now),
            there: AtomicU64::new(NOT),
            back: AtomicU64::new(NOT),
            began: self.began,
            end: Notify::new(),
        });
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.held
            .lock()
            .expect("held lock")
            .insert(id, held.clone());
        Place {
            places: self.clone(),
            id,
            held,
        }
    }

    fn make_room(&self, why: For) {
        let mut held = self.held.lock().expect("held lock");
        let now = self.began.elapsed().as_millis() as u64;
        for id in choose(&held, now, why, self.gateway) {
            if let Some(gone) = held.remove(&id) {
                gone.end.notify_one();
            }
        }
        drop(held);
        let mut said = self.said.lock().expect("said lock");
        if said.is_none_or(|at| at.elapsed() >= SAY_EVERY) {
            *said = Some(Instant::now());
            // `moose doctor` looks for the words up to the colon.
            tracing::warn!(
                "port 443 is as full as it may be: connections that are idle, or of whoever has the most, are closed for others"
            );
        }
    }
}

/// Which of `held` make room.
fn choose(
    held: &HashMap<u64, Arc<Held>>,
    now: u64,
    why: For,
    gateway: Option<Network>,
) -> Vec<u64> {
    let long = SILENT.as_millis() as u64;
    let silent = |h: &Held| !h.shown.load(Ordering::Relaxed) && now.saturating_sub(h.came) >= long;
    let mut from: Vec<_> = held.iter().map(|(id, h)| (h.came, *id, &**h)).collect();
    if why == For::Others && from.iter().any(|(.., h)| silent(h)) {
        from.retain(|(.., h)| silent(h));
        from.sort_unstable_by_key(|(came, id, _)| (*came, *id));
        return from.iter().take(TOGETHER).map(|(_, id, _)| *id).collect();
    }
    // What waits is what takes memory.
    let some_wait = why == For::Memory && from.iter().any(|(.., h)| h.waits() != NOT);
    if some_wait {
        from.retain(|(.., h)| h.waits() != NOT);
    }
    for (since, _, h) in &mut from {
        *since = if some_wait {
            h.waits()
        } else {
            h.moved.load(Ordering::Relaxed)
        };
    }
    let most = match why {
        For::Others => TOGETHER,
        For::Memory => TOGETHER_FOR_MEMORY,
    };
    let most = most.min(from.len().div_ceil(8));
    // One after the other, each time of the network that has the most then:
    // each stands for as many as its network has without those before it.
    from.sort_unstable_by_key(|(since, id, h)| (h.network, std::cmp::Reverse((*since, *id))));
    let mut place = 0;
    let mut before = None;
    let mut ranked: Vec<_> = from
        .iter()
        .map(|(since, id, h)| {
            place = if before == Some(h.network) {
                place + 1
            } else {
                1
            };
            before = Some(h.network);
            let counts = if before == gateway {
                usize::div_ceil(place, GATEWAY)
            } else {
                place
            };
            (std::cmp::Reverse(counts), *since, *id)
        })
        .collect();
    ranked.sort_unstable();
    ranked.iter().take(most).map(|(.., id)| *id).collect()
}

/// Makes room before the memory this program may use runs out, to which the
/// system counts what waits in connections. Where it doesn't say how much
/// there may be, it doesn't end the program for it either.
async fn watch_memory(places: &Places) {
    let text = |name: &str| std::fs::read_to_string(format!("/sys/fs/cgroup/memory.{name}")).ok();
    let read = |name: &str| -> Option<u64> { text(name)?.trim().parse().ok() };
    let Some(most) = read("max") else {
        return;
    };
    let enough = most / ENOUGH.1 * ENOUGH.0;
    loop {
        tokio::time::sleep(LOOK_EVERY).await;
        let Some(now) = read("current").filter(|now| *now > enough) else {
            continue;
        };
        let files = text("stat").map_or(0, |stat| of_files(&stat));
        if now.saturating_sub(files) > enough {
            places.make_room(For::Memory);
        }
    }
}

/// What of the memory in use, as `stat` lists it, holds files read before.
/// The system takes that back by itself before it ends anything.
fn of_files(stat: &str) -> u64 {
    stat.lines()
        .filter_map(|line| line.split_once(' '))
        .filter(|(name, _)| matches!(*name, "active_file" | "inactive_file"))
        .filter_map(|(_, bytes)| bytes.parse::<u64>().ok())
        .sum()
}

/// The address this container reaches others through.
fn gateway() -> Option<IpAddr> {
    let routes = std::fs::read_to_string("/proc/net/route").ok()?;
    routes.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace().skip(1);
        let (to, by) = (fields.next()?, fields.next()?);
        let by = u32::from_str_radix(by, 16).ok()?;
        (to == "00000000" && by != 0).then(|| Ipv4Addr::from(by.to_ne_bytes()).into())
    })
}

/// Closes `stream` at once, without waiting for whoever it is to take in what
/// was sent: that would go on taking memory.
fn forget(stream: &TcpStream) {
    #[cfg(target_os = "linux")]
    let _ = rustix::net::sockopt::set_socket_linger(stream, Some(Duration::ZERO));
    #[cfg(not(target_os = "linux"))]
    let _ = stream;
}

/// Has the system find out when whoever is at the other end is gone without
/// a word, as with a phone that lost its network. The server behind would
/// never learn it: its connection is with this program. The same for who is
/// there and takes in nothing.
fn ask_whether_there(stream: &TcpStream) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use rustix::net::sockopt;
        sockopt::set_socket_keepalive(stream, true)?;
        sockopt::set_tcp_keepidle(stream, ASK_EVERY)?;
        sockopt::set_tcp_keepintvl(stream, ASK_EVERY)?;
        sockopt::set_tcp_user_timeout(stream, STUCK.as_millis() as u32)?;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (stream, ASK_EVERY, STUCK);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A binding request as a browser sends it to a call server's TCP port:
    /// 88 bytes after the packet's length.
    fn call() -> Vec<u8> {
        let mut packet = vec![0, 88, 0, 1, 0, 68, 0x21, 0x12, 0xa4, 0x42];
        packet.resize(90, 7);
        packet
    }

    #[test]
    fn a_call_is_told_from_everything_else_by_its_first_bytes() {
        let call = call();
        for n in 0..FIRST {
            assert_eq!(kind(&call[..n]), None, "after {n} bytes");
        }
        assert_eq!(kind(&call[..FIRST]), Some(Kind::Call));
        // One bit off anywhere, but for where only the lengths would differ
        // together.
        for bit in 0..FIRST * 8 {
            let mut other = call[..FIRST].to_vec();
            other[bit / 8] ^= 1 << (bit % 8);
            assert_eq!(kind(&other), Some(Kind::Web), "bit {bit}");
        }
        for web in [
            &[0x16, 3, 1, 2, 0][..],
            b"GET / HTTP/1.1\r\n",
            b"PRI * HTTP/2.0",
            b"PROXY TCP4 1.2.3.4",
            &[0; 10],
            &[0xff; 10],
            // A STUN request without the length before it, as over UDP.
            &call[2..12],
        ] {
            assert_eq!(kind(web), Some(Kind::Web), "{web:?}");
        }
        assert_eq!(kind(&[0x16, 3]), Some(Kind::Web), "TLS by its first two");
    }

    #[test]
    fn the_web_server_is_told_whom_a_connection_is_from() {
        let line = |from: &str, to: &str| proxy_line(from.parse().unwrap(), to.parse().unwrap());
        assert_eq!(
            line("203.0.113.7:50000", "172.18.0.5:8443"),
            "PROXY TCP4 203.0.113.7 172.18.0.5 50000 8443\r\n"
        );
        // What a socket for both kinds of address says of an IPv4 one.
        assert_eq!(
            line("[::ffff:203.0.113.7]:50000", "[::ffff:172.18.0.5]:8443"),
            "PROXY TCP4 203.0.113.7 172.18.0.5 50000 8443\r\n"
        );
        assert_eq!(
            line("[2001:db8::7]:50000", "[2001:db8::1]:8443"),
            "PROXY TCP6 2001:db8::7 2001:db8::1 50000 8443\r\n"
        );
    }

    /// A server that answers each connection with `name`, once the client
    /// has said all it had to, and what that was.
    async fn answers(name: &'static str) -> &'static str {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut said = Vec::new();
                    stream.read_to_end(&mut said).await.unwrap();
                    stream.write_all(name.as_bytes()).await.unwrap();
                    stream.write_all(&said).await.unwrap();
                });
            }
        });
        at.leak()
    }

    async fn front() -> SocketAddr {
        let listener = listen("127.0.0.1:0".parse().unwrap()).unwrap();
        let at = listener.local_addr().unwrap();
        tokio::spawn(take(
            listener,
            answers("web ").await,
            answers("call ").await,
        ));
        at
    }

    #[tokio::test]
    async fn each_connection_reaches_its_server_whole_and_gets_the_answer() {
        let front = front().await;
        let mut tls = vec![0x16, 3, 1];
        tls.resize(200_000, 9);
        // One that begins as a call does and isn't, and one that ends early.
        let mut almost = call();
        almost[9] = 0;
        for (sent, name) in [
            (call(), "call "),
            (tls, "web "),
            (almost, "web "),
            (vec![0, 88], "web "),
            (
                b"PROXY TCP4 9.9.9.9 9.9.9.9 1 2\r\n\x16\x03\x01".to_vec(),
                "web ",
            ),
        ] {
            for slowly in [false, true] {
                let mut stream = TcpStream::connect(front).await.unwrap();
                let me = stream.local_addr().unwrap();
                let split = if slowly { sent.len().min(12) } else { 0 };
                stream.set_nodelay(true).unwrap();
                for byte in &sent[..split] {
                    stream.write_all(&[*byte]).await.unwrap();
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                stream.write_all(&sent[split..]).await.unwrap();
                stream.shutdown().await.unwrap();
                let mut answer = Vec::new();
                stream.read_to_end(&mut answer).await.unwrap();
                let mut expected = name.as_bytes().to_vec();
                if name == "web " {
                    // Its own line first; one the client made up is only
                    // what it said.
                    expected.extend(proxy_line(me, front).bytes());
                }
                expected.extend(&sent);
                assert!(answer == expected, "{name}, {} bytes", sent.len());
            }
        }
    }

    /// `front` before a server that takes one request, sends `size` bytes and
    /// closes, or, with `stays`, keeps the connection.
    async fn sends(size: usize, stays: bool) -> SocketAddr {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let web = server.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = server.accept().await {
                tokio::spawn(async move {
                    let mut said = [0; 1024];
                    // The line about whom it is from, and the request.
                    let mut read = 0;
                    while !said[..read].ends_with(b"please") {
                        read += stream.read(&mut said[read..]).await.unwrap();
                    }
                    stream.write_all(&vec![7; size]).await.unwrap();
                    if stays {
                        std::future::pending::<()>().await;
                    }
                });
            }
        });
        let listener = listen("127.0.0.1:0".parse().unwrap()).unwrap();
        let at = listener.local_addr().unwrap();
        tokio::spawn(take(listener, web.leak(), "127.0.0.1:1"));
        at
    }

    async fn asks(front: SocketAddr) -> TcpStream {
        let mut stream = TcpStream::connect(front).await.unwrap();
        stream.write_all(b"please").await.unwrap();
        stream
    }

    #[tokio::test]
    async fn a_connection_its_server_closed_ends_for_whoever_lingers() {
        let mut stream = asks(sends(5, false).await).await;
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.unwrap();
        assert_eq!(answer, [7; 5]);
        tokio::time::sleep(LINGER + Duration::from_secs(1)).await;
        let _ = stream.write_all(b"more").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(stream.write_all(b"more").await.is_err(), "still open");
    }

    /// As an app that goes on talking on a connection its server closed.
    #[tokio::test]
    async fn an_answer_comes_whole_though_more_was_said_after_its_server_closed() {
        let size = 1_000_000;
        let mut stream = asks(sends(size, false).await).await;
        for _ in 0..5 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = stream.write_all(b"more").await;
        }
        let mut answer = Vec::new();
        let ended = stream.read_to_end(&mut answer).await;
        assert_eq!(answer.len(), size, "{ended:?}");
    }

    #[tokio::test]
    async fn a_connection_still_in_use_stays_however_long() {
        // Slowly, with the server gone early.
        let size = 4_000_000;
        let mut stream = asks(sends(size, false).await).await;
        let mut part = vec![0; size / 16];
        for i in 0..16 {
            stream
                .read_exact(&mut part)
                .await
                .unwrap_or_else(|e| panic!("part {i}: {e}"));
            tokio::time::sleep(LINGER / 4).await;
        }
        assert_eq!(stream.read(&mut part).await.unwrap(), 0);

        // Silent on both sides, as an app that waits for messages.
        let mut stream = asks(sends(5, true).await).await;
        stream.read_exact(&mut part[..5]).await.unwrap();
        tokio::time::sleep(LINGER * 3).await;
        for _ in 0..3 {
            stream.write_all(b"more").await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    #[tokio::test]
    async fn whoever_takes_in_nothing_is_let_go() {
        // More than the system keeps for either side.
        let mut stream = asks(sends(40_000_000, false).await).await;
        tokio::time::sleep(STUCK * 4).await;
        let mut taken = 0;
        let mut part = vec![0; 1 << 20];
        while let Ok(n @ 1..) = stream.read(&mut part).await {
            taken += n;
        }
        assert!(taken < 40_000_000, "all of it still came");
    }

    /// Connects from `127.0.0.<n>`, and says `first`.
    async fn from(n: u8, front: SocketAddr, first: &[u8]) -> TcpStream {
        let socket = TcpSocket::new_v4().unwrap();
        socket.bind(SocketAddr::from(([127, 0, 0, n], 0))).unwrap();
        let mut stream = socket.connect(front).await.unwrap();
        stream.write_all(first).await.unwrap();
        stream
    }

    async fn is_open(stream: &mut TcpStream) -> bool {
        timeout(Duration::from_millis(1), stream.read_u8())
            .await
            .is_err()
    }

    #[tokio::test]
    async fn whoever_holds_many_open_keeps_nobody_out() {
        for first in [&b""[..], b"GET"] {
            let listener = listen("127.0.0.1:0".parse().unwrap()).unwrap();
            let at = listener.local_addr().unwrap();
            let places = Arc::new(Places::new(20));
            tokio::spawn(take_into(
                listener,
                answers("web ").await,
                "127.0.0.1:1",
                places.clone(),
            ));
            // Someone who was there before, and one network that takes all
            // the rest and more.
            let mut before = from(2, at, b"GET").await;
            let mut many = Vec::new();
            for _ in 0..50 {
                many.push(from(3, at, first).await);
            }
            tokio::time::sleep(SILENT + Duration::from_millis(200)).await;
            for n in 4..14 {
                let mut stream = from(n, at, b"GET").await;
                stream.shutdown().await.unwrap();
                let mut answer = Vec::new();
                stream.read_to_end(&mut answer).await.unwrap();
                assert!(answer.starts_with(b"web "), "{n}");
            }
            assert!(is_open(&mut before).await);
            let mut open = 0;
            for stream in &mut many {
                open += usize::from(is_open(stream).await);
            }
            assert!((1..20).contains(&open), "{open}");
        }
    }

    /// Connections, each from an address, whether it has shown what it is,
    /// when it last moved and since when what it asked for has waited.
    fn held(all: &[(&str, bool, u64, u64)]) -> HashMap<u64, Arc<Held>> {
        let each = all.iter().enumerate();
        each.map(|(id, &(ip, shown, moved, back))| {
            let held = Held {
                network: Network::of(ip.parse().unwrap()),
                came: moved,
                shown: shown.into(),
                moved: moved.into(),
                there: NOT.into(),
                back: back.into(),
                began: Instant::now(),
                end: Notify::new(),
            };
            (id as u64, Arc::new(held))
        })
        .collect()
    }

    #[test]
    fn those_make_room_that_others_miss_least() {
        let now = SILENT.as_millis() as u64 + 10;
        let others = |all: &[_], gateway| choose(&held(all), now, For::Others, gateway);
        // Who said nothing for long, the longest first, whoever they are.
        let all = [
            ("10.0.0.1", true, 0, NOT),
            ("10.0.0.2", false, 9, NOT),
            ("10.0.0.3", false, 3, NOT),
            ("10.0.0.4", false, now, NOT),
        ];
        assert_eq!(others(&all, None), [2, 1]);
        // Else those of the network with the most, as long as it has, and of
        // those the ones that moved least lately. An IPv6 /56 is one.
        let mut all = vec![
            ("10.0.0.1", true, 0, NOT),
            ("10.0.0.1", true, 1, NOT),
            ("2001:db8:0:200::1", true, 1, NOT),
        ];
        all.extend([("2001:db8:0:100::1", true, 5, NOT); 10]);
        all.extend([("2001:db8:0:1ff::1", true, 4, NOT); 10]);
        assert_eq!(others(&all, None), [13, 14, 15]);
        // Many people may come from the gateway, but no more than that.
        let mut all = vec![("172.18.0.1", true, 0, NOT); 3 * GATEWAY];
        all.extend([("10.0.0.1", true, 1, NOT); 9]);
        let gateway = Some(Network::of("172.18.0.1".parse().unwrap()));
        let from = 3 * GATEWAY as u64;
        assert!(others(&all, gateway).iter().take(6).all(|id| *id >= from));
        assert!(others(&all[..50], gateway).iter().all(|id| *id < from));
        // For memory, of those that take in nothing.
        let all = [
            ("10.0.0.1", true, 0, NOT),
            ("10.0.0.1", true, 0, NOT),
            ("10.0.0.1", true, 0, NOT),
            ("10.0.0.2", true, 9, 1),
            ("10.0.0.3", true, 9, 8),
            ("10.0.0.3", true, 9, 7),
        ];
        assert_eq!(choose(&held(&all), now, For::Memory, None), [5]);
        assert_eq!(choose(&held(&all[..3]), now, For::Memory, None), [0]);
        assert!(choose(&held(&[]), now, For::Memory, None).is_empty());
    }

    #[test]
    fn files_read_before_count_for_nothing() {
        let stat = "anon 4096\nfile 9000\nshmem 1000\ninactive_file 5000\nactive_file 3000\n";
        assert_eq!(of_files(stat), 8000);
        assert_eq!(of_files(""), 0);
    }

    #[test]
    fn choosing_costs_little_for_each_that_comes() {
        // As many as there may be, from 50 networks and each from its own.
        for networks in [50, MOST] {
            let ips: Vec<_> = (0..MOST)
                .map(|i| Ipv4Addr::from_bits(0x0a00_0000 + (i % networks) as u32).to_string())
                .collect();
            let all: Vec<_> = ips.iter().map(|ip| (&**ip, true, 0, NOT)).collect();
            let gone = choose(&held(&all), 1, For::Others, None);
            assert_eq!(gone.len(), TOGETHER, "of {networks}");
        }
    }

    #[tokio::test]
    async fn a_connection_that_says_nothing_is_let_go() {
        let front = front().await;
        for first in [&[][..], &[0, 88]] {
            let mut stream = TcpStream::connect(front).await.unwrap();
            stream.write_all(first).await.unwrap();
            let began = std::time::Instant::now();
            let ended = stream.read_u8().await;
            assert!(ended.is_err());
            let took = began.elapsed();
            assert!(took >= FIRST_WITHIN - Duration::from_secs(1), "{took:?}");
            assert!(took < FIRST_WITHIN + Duration::from_secs(5), "{took:?}");
        }
    }
}
