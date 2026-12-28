//! The line to the database. The database library waits for an answer for as
//! long as it takes, and nothing tells it of a database whose machine went
//! without a word (its power or its network) or whose processes stand still:
//! what asked would wait for good, and with it all that waits for that. So
//! the database is asked beside that whether it is there, at the address each
//! connection goes to (its name may lead to another by now, which took over),
//! and once it is gone the connections to it are ended ([`Watch`]). What asked then fails,
//! as when the database closes a connection itself, and the next ask makes a
//! new one.
//!
//! That takes knowing which of this process's sockets a connection is, which
//! the database tells. Where something in between has connections of its own
//! to the database (a pooler, a router), it tells of those: there each
//! connection runs through this process ([`start`]), which costs every query
//! a little. A pooler that answers whether it speaks TLS itself is all that is
//! asked then: a database that hangs behind one that is well isn't noticed
//! here, so the pooler has to (PgBouncer: `query_timeout`,
//! `server_check_delay`, `tcp_keepalive`).

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::os::fd::{AsFd as _, AsRawFd as _, BorrowedFd};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::PgConnection;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, Interest};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};

/// How often a database with connections open is asked whether it is there,
/// how long it has to answer, and after how many asks in a row without an
/// answer it is taken for gone. One that is only busy answers: this takes
/// neither its tables nor a place among its connections.
#[derive(Clone, Copy)]
pub struct Patience {
    pub every: Duration,
    pub answer: Duration,
    pub times: u32,
}

/// Gone after 40 to 70 seconds.
pub const PATIENCE: Patience = Patience {
    every: Duration::from_secs(10),
    answer: Duration::from_secs(5),
    times: 4,
};

/// How long the system waits for a sign of life on one connection: that the
/// database is there again doesn't mean that it still knows this one.
const SILENT: Duration = Duration::from_secs(10);
const SILENT_TIMES: u32 = 4;

/// How long a connection waits for a database that isn't there, as long as
/// the pool lets one ask wait, and how often it is tried.
const REACHED_WITHIN: Duration = Duration::from_secs(5);
const AGAIN: Duration = Duration::from_millis(100);

/// What is read at once each way.
const PIECE: usize = 32 * 1024;

/// What a client may ask before anything else: whether the database speaks
/// TLS (`SSLRequest`). It answers with one byte.
const ASK: [u8; 8] = [0, 0, 0, 8, 4, 210, 22, 47];

/// Where the database is.
#[derive(Clone)]
pub struct Database {
    pub host: String,
    pub port: u16,
}

impl Database {
    async fn connect(&self, within: Duration) -> io::Result<TcpStream> {
        let connecting = TcpStream::connect((self.host.as_str(), self.port));
        let stream = tokio::time::timeout(within, connecting).await??;
        stream.set_nodelay(true)?;
        Ok(stream)
    }

    /// Whether the database answers.
    pub async fn is_there(&self, within: Duration) -> io::Result<()> {
        is_there((self.host.as_str(), self.port), within).await
    }
}

async fn is_there(at: impl tokio::net::ToSocketAddrs, within: Duration) -> io::Result<()> {
    let asked = async {
        let mut stream = TcpStream::connect(at).await?;
        stream.write_all(&ASK).await?;
        stream.read_u8().await
    };
    tokio::time::timeout(within, asked).await??;
    Ok(())
}

/// The connections to a database, each ended once that is gone.
#[derive(Default)]
pub struct Watch {
    held: Mutex<Vec<Held>>,
}

/// A connection's socket, beside the hold on it of whoever uses it.
struct Held {
    socket: std::net::TcpStream,
    /// Where they hold it.
    at: Socket,
    /// The database it goes to.
    to: SocketAddr,
}

/// A socket of this process.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Socket {
    descriptor: i32,
    inode: u64,
}

impl Socket {
    /// Whether it is still open there.
    fn is_open(self) -> bool {
        socket_at(self.descriptor) == Some(self.inode)
    }
}

/// How often it is looked whether the library let a connection go, which
/// stays open until the hold on it here goes too.
const LET_GO_WITHIN: Duration = Duration::from_secs(1);

impl Watch {
    /// Asks with `patience`, as long as the process lasts.
    pub fn start(patience: Patience) -> Arc<Self> {
        let watch = Arc::<Self>::default();
        crate::upkeep::keep_running("looking whether the database is there", {
            let watch = watch.clone();
            move || {
                let watch = watch.clone();
                async move { watch.look(patience).await }
            }
        });
        crate::upkeep::keep_running("letting go of the database's connections", {
            let watch = watch.clone();
            move || {
                let watch = watch.clone();
                async move {
                    loop {
                        tokio::time::sleep(LET_GO_WITHIN).await;
                        watch.let_go();
                    }
                }
            }
        });
        watch
    }

    /// Ends `connection`, made to `port`, once its database is gone.
    pub async fn hold(&self, connection: &mut PgConnection, port: u16) -> Result<(), sqlx::Error> {
        let Some(at) = socket_of(connection, port).await? else {
            tracing::warn!(
                "which socket a connection to the database is can't be told any more: should the database stop answering, what asks it waits. A restart of the server mends it"
            );
            return Ok(());
        };
        // SAFETY: the descriptor is that of `connection`'s socket, which stays
        // open for as long as `connection` is borrowed here.
        let socket = unsafe { BorrowedFd::borrow_raw(at.descriptor) };
        self.hold_socket(socket, at)?;
        Ok(())
    }

    fn hold_socket(&self, socket: BorrowedFd<'_>, at: Socket) -> io::Result<()> {
        let socket = std::net::TcpStream::from(socket.try_clone_to_owned()?);
        notice_silence(&socket)?;
        let to = socket.peer_addr()?;
        let mut held = self.held.lock().expect("held lock");
        held.push(Held { socket, at, to });
        Ok(())
    }

    /// Asks each database there are connections to, and ends those to one
    /// that is taken for gone, again each time it still is.
    async fn look(&self, patience: Patience) {
        let mut unanswered: BTreeMap<SocketAddr, u32> = BTreeMap::new();
        loop {
            tokio::time::sleep(patience.every).await;
            let mut asked = tokio::task::JoinSet::new();
            {
                let held = self.held.lock().expect("held lock");
                unanswered.retain(|at, _| held.iter().any(|held| held.to == *at));
                for held in held.iter() {
                    unanswered.entry(held.to).or_default();
                }
            }
            for at in unanswered.keys().copied() {
                asked.spawn(async move { (at, is_there(at, patience.answer).await) });
            }
            while let Some(answer) = asked.join_next().await {
                let Ok((at, answer)) = answer else { continue };
                let times = unanswered.entry(at).or_default();
                let Err(e) = answer else {
                    *times = 0;
                    continue;
                };
                *times += 1;
                if *times == patience.times {
                    tracing::error!(error = %e, "the database has stopped answering; ending the connections to it");
                }
                if *times >= patience.times {
                    self.end(at);
                }
            }
        }
    }

    fn let_go(&self) {
        let mut held = self.held.lock().expect("held lock");
        held.retain(|held| held.at.is_open());
    }

    fn end(&self, database: SocketAddr) {
        self.held.lock().expect("held lock").retain(|held| {
            let gone = held.to == database;
            if gone {
                // One that is closed already is what is wanted.
                let _ = held.socket.shutdown(std::net::Shutdown::Both);
            }
            !gone
        });
    }
}

/// The socket `connection` runs through, by the address the database sees
/// it come from; None where that is none this process has to `port`, which
/// `connection` was made to.
pub async fn socket_of(
    connection: &mut PgConnection,
    port: u16,
) -> Result<Option<Socket>, sqlx::Error> {
    let from: (Option<String>, Option<i32>) =
        sqlx::query_as("SELECT host(inet_client_addr()), inet_client_port()")
            .fetch_one(connection)
            .await?;
    let (Some(address), Some(from)) = from else {
        return Ok(None);
    };
    let (Ok(address), Ok(from)) = (address.parse::<IpAddr>(), u16::try_from(from)) else {
        return Ok(None);
    };
    let near = (address.to_canonical(), from);
    // With thousands of connections, reading them all takes a moment.
    let found = tokio::task::spawn_blocking(move || own_socket(near, port));
    Ok(found.await.map_err(io::Error::other)??)
}

/// This process's socket at `near` that is connected to `port`.
fn own_socket(near: (IpAddr, u16), port: u16) -> io::Result<Option<Socket>> {
    let mut inode = None;
    for table in ["/proc/self/net/tcp", "/proc/self/net/tcp6"] {
        // The second is missing where the system has no IPv6.
        let Ok(table) = std::fs::read_to_string(table) else {
            continue;
        };
        let mut rows = table.lines().filter_map(row);
        inode = inode.or_else(|| rows.find(|r| (r.0, r.1) == (near, port)).map(|r| r.2));
    }
    let Some(inode) = inode else {
        return Ok(None);
    };
    for entry in std::fs::read_dir("/proc/self/fd")? {
        let name = entry?.file_name();
        if let Some(descriptor) = name.to_str().and_then(|name| name.parse().ok())
            && socket_at(descriptor) == Some(inode)
        {
            return Ok(Some(Socket { descriptor, inode }));
        }
    }
    Ok(None)
}

/// The number of the socket this process has at `descriptor`, if it is one.
fn socket_at(descriptor: i32) -> Option<u64> {
    let names = std::fs::read_link(format!("/proc/self/fd/{descriptor}")).ok()?;
    let inode = names.to_str()?.strip_prefix("socket:[")?;
    inode.strip_suffix(']')?.parse().ok()
}

/// The near end, the far end's port and the number of a connection, as the
/// system lists them.
fn row(line: &str) -> Option<((IpAddr, u16), u16, u64)> {
    let mut columns = line.split_whitespace().skip(1);
    let near = end(columns.next()?)?;
    let (_, far) = end(columns.next()?)?;
    let inode = columns.nth(6)?.parse().ok()?;
    Some((near, far, inode))
}

/// An address and port as the system writes them: each four bytes as a
/// number of this machine's own order.
fn end(written: &str) -> Option<(IpAddr, u16)> {
    let (address, port) = written.split_once(':')?;
    let mut bytes = Vec::with_capacity(16);
    for at in (0..address.len()).step_by(8) {
        let four = u32::from_str_radix(address.get(at..at + 8)?, 16).ok()?;
        bytes.extend(four.to_ne_bytes());
    }
    let address = match <[u8; 4]>::try_from(bytes.as_slice()) {
        Ok(four) => IpAddr::from(four),
        Err(_) => IpAddr::from(<[u8; 16]>::try_from(bytes).ok()?).to_canonical(),
    };
    Some((address, u16::from_str_radix(port, 16).ok()?))
}

/// Starts a line to `database`; the port on this machine it is reached at.
/// It lasts as long as the process. Who connects there signs in to the
/// database as they would to itself.
pub async fn start(database: Database, patience: Patience) -> io::Result<u16> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let port = listener.local_addr()?.port();
    let (listener, database) = (Arc::new(listener), Arc::new(database));
    let watch = Watch::start(patience);
    crate::upkeep::keep_running("the line to the database", move || {
        take(
            listener.clone(),
            database.clone(),
            watch.clone(),
            REACHED_WITHIN,
        )
    });
    Ok(port)
}

async fn take(
    listener: Arc<TcpListener>,
    database: Arc<Database>,
    watch: Arc<Watch>,
    within: Duration,
) {
    loop {
        match listener.accept().await {
            Ok((near, _)) => {
                tokio::spawn(carry(near, database.clone(), watch.clone(), within));
            }
            Err(e) => {
                tracing::warn!(error = %e, "a connection to the database couldn't be made");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// Passes on what comes each way, until either end closes or the database is
/// gone; then both ends close.
async fn carry(near: TcpStream, database: Arc<Database>, watch: Arc<Watch>, within: Duration) {
    let mut near = near;
    let far = tokio::select! {
        far = reach(&database, within) => match far {
            Ok(far) => far,
            // Who asked is only told that its connection closed.
            Err(e) => return tracing::warn!(error = %e, "the database can't be reached"),
        },
        // It speaks first, and is only answered through `far`.
        () = given_up(&mut near) => return,
    };
    let set = near.set_nodelay(true).and_then(|()| {
        let at = socket_at(far.as_raw_fd()).map(|inode| Socket {
            descriptor: far.as_raw_fd(),
            inode,
        });
        let at = at.ok_or_else(|| io::Error::other("its socket can't be told"))?;
        watch.hold_socket(far.as_fd(), at)
    });
    if let Err(e) = set {
        tracing::warn!(error = %e, "a connection to the database couldn't be set up");
        return;
    }
    let (from_near, to_near) = near.into_split();
    let (from_far, to_far) = far.into_split();
    tokio::select! {
        () = pass(from_near, to_far) => {}
        () = pass(from_far, to_near) => {}
    }
}

/// Tries on while nothing takes connections there, as the database library
/// does by itself where it is told so: a database that starts again is there
/// in a moment.
async fn reach(database: &Database, within: Duration) -> io::Result<TcpStream> {
    let until = tokio::time::Instant::now() + within;
    loop {
        let left = until.saturating_duration_since(tokio::time::Instant::now());
        match database.connect(left).await {
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused && !left.is_zero() => {
                tokio::time::sleep(AGAIN.min(left)).await;
            }
            done => return done,
        }
    }
}

/// Once the other end of `near` closes, what it sent before left unread.
async fn given_up(near: &mut TcpStream) {
    let mut first = [0; 1];
    loop {
        match near.peek(&mut first).await {
            Ok(1..) => {}
            Ok(0) | Err(_) => return,
        }
        // What it sent hides its end.
        if near
            .ready(Interest::READABLE)
            .await
            .is_ok_and(|now| now.is_read_closed())
        {
            return;
        }
        tokio::time::sleep(AGAIN).await;
    }
}

async fn pass(mut from: OwnedReadHalf, mut to: OwnedWriteHalf) {
    let mut piece = vec![0; PIECE];
    while let Ok(n @ 1..) = from.read(&mut piece).await {
        if to.write_all(&piece[..n]).await.is_err() {
            return;
        }
    }
}

/// Has the system close `stream` once its other end is silent.
fn notice_silence<S: std::os::fd::AsFd>(stream: &S) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use rustix::net::sockopt;
        sockopt::set_socket_keepalive(stream, true)?;
        sockopt::set_tcp_keepidle(stream, SILENT)?;
        sockopt::set_tcp_keepintvl(stream, SILENT)?;
        sockopt::set_tcp_keepcnt(stream, SILENT_TIMES)?;
        sockopt::set_tcp_user_timeout(stream, (SILENT * SILENT_TIMES).as_millis() as u32)?;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (stream, SILENT, SILENT_TIMES);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A database at an address of its own, and a connection to it that
    /// `watch` holds. It takes connections; only a `there` one answers.
    async fn database(watch: &Watch, there: bool) -> TcpStream {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut open = Vec::new();
            loop {
                let (mut asker, _) = listener.accept().await.unwrap();
                if there {
                    let _ = asker.write_all(b"N").await;
                }
                open.push(asker);
            }
        });
        let mut connection = TcpStream::connect(at).await.unwrap();
        if there {
            connection.read_u8().await.unwrap();
        }
        let descriptor = connection.as_raw_fd();
        let inode = socket_at(descriptor).unwrap();
        let socket = Socket { descriptor, inode };
        watch.hold_socket(connection.as_fd(), socket).unwrap();
        connection
    }

    /// One that took over from it answers for itself alone.
    #[tokio::test]
    async fn only_the_connections_to_the_database_that_is_gone_end() {
        let watch = Watch::start(Patience {
            every: Duration::from_millis(100),
            answer: Duration::from_millis(300),
            times: 3,
        });
        let mut old = database(&watch, false).await;
        let mut new = database(&watch, true).await;
        let ended = tokio::time::timeout(Duration::from_secs(20), old.read_u8()).await;
        assert!(ended.expect("it ends").is_err());
        let waits = tokio::time::timeout(Duration::from_secs(2), new.read_u8()).await;
        assert!(waits.is_err(), "the new one's goes on");
    }
}
