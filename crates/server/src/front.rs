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

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{ReadHalf, WriteHalf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::Semaphore;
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
/// are still there, and again as often, as Caddy does by itself.
const ASK_EVERY: Duration = Duration::from_secs(15);
const ASK_TIMES: u32 = 9;
/// Once a server has closed a connection and all it sent is passed on, how
/// long whoever made it may keep their own side open. The server counts it as
/// gone by then, so its limits wouldn't hold for more of them.
const LINGER: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });
/// How long whoever connected may take in nothing of what waits for them.
/// The server may have closed long since, which shows only once all it sent
/// is passed on.
const STUCK: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 300 });
/// How many connections there may be at once: what its memory in compose.yaml
/// holds. More are closed as they come.
const MOST: usize = 12_000;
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
    take_most(listener, web, calls, MOST).await;
}

async fn take_most(listener: TcpListener, web: &'static str, calls: &'static str, most: usize) {
    let places = Arc::new(Semaphore::new(most));
    let mut failing = false;
    loop {
        match listener.accept().await {
            Ok((stream, from)) => {
                failing = false;
                let Ok(place) = places.clone().try_acquire_owned() else {
                    continue;
                };
                tokio::spawn(async move {
                    let _place = place;
                    // Whoever left, or a server that is away: nobody to tell.
                    let _ = hand_on(stream, from, web, calls).await;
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

async fn hand_on(mut from: TcpStream, peer: SocketAddr, web: &str, calls: &str) -> io::Result<()> {
    from.set_nodelay(true)?;
    ask_whether_there(&from)?;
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
    let mut to = timeout(REACHED_WITHIN, TcpStream::connect(to)).await??;
    to.set_nodelay(true)?;
    if kind == Kind::Web {
        let line = proxy_line(peer, from.local_addr()?);
        to.write_all(line.as_bytes()).await?;
    }
    to.write_all(&first[..read]).await?;
    pass_on(&mut from, &mut to).await
}

/// Passes on what each side says until both have ended, or `to`, the server's
/// side, has and the other lingers.
async fn pass_on(from: &mut TcpStream, to: &mut TcpStream) -> io::Result<()> {
    let (mut from_read, mut from_write) = from.split();
    let (mut to_read, mut to_write) = to.split();
    let there = async {
        copy(&mut from_read, &mut to_write).await?;
        to_write.shutdown().await
    };
    let back = async {
        copy(&mut to_read, &mut from_write).await?;
        from_write.shutdown().await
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

/// Passes on what `from` says until it ends. What it is read into is there
/// only while there is something to read: most connections are silent.
async fn copy(from: &mut ReadHalf<'_>, to: &mut WriteHalf<'_>) -> io::Result<()> {
    loop {
        from.readable().await?;
        let mut part = vec![0; PART];
        loop {
            match from.try_read(&mut part) {
                Ok(0) => return Ok(()),
                Ok(n) => to.write_all(&part[..n]).await?,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
    }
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
        sockopt::set_tcp_keepcnt(stream, ASK_TIMES)?;
        sockopt::set_tcp_user_timeout(stream, STUCK.as_millis() as u32)?;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (stream, ASK_EVERY, ASK_TIMES, STUCK);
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

    #[tokio::test]
    async fn more_than_there_is_room_for_are_closed_as_they_come() {
        let listener = listen("127.0.0.1:0".parse().unwrap()).unwrap();
        let at = listener.local_addr().unwrap();
        tokio::spawn(take_most(listener, answers("web ").await, "127.0.0.1:1", 2));
        let one = TcpStream::connect(at).await.unwrap();
        let _two = TcpStream::connect(at).await.unwrap();
        let mut three = TcpStream::connect(at).await.unwrap();
        let closed = timeout(Duration::from_secs(1), three.read_u8()).await;
        assert!(closed.expect("still open").is_err());
        // Once one has left there is room again.
        drop(one);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut four = TcpStream::connect(at).await.unwrap();
        four.write_all(b"GET").await.unwrap();
        four.shutdown().await.unwrap();
        let mut answer = Vec::new();
        four.read_to_end(&mut answer).await.unwrap();
        assert!(answer.starts_with(b"web "));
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
