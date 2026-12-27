//! The line to the database. The database library waits for an answer for as
//! long as it takes, and nothing tells it of a database whose machine went
//! without a word (its power or its network) or whose processes stand still:
//! what asked would wait for good, and with it all that waits for that. So
//! each connection runs through this, which ends it once the database is
//! gone. What asked then fails, as when the database closes a connection
//! itself, and the next ask makes a new one.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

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
        let asked = async {
            let mut stream = self.connect(within).await?;
            stream.write_all(&ASK).await?;
            stream.read_u8().await
        };
        tokio::time::timeout(within, asked).await??;
        Ok(())
    }
}

/// Starts a line to `database`; the port on this machine it is reached at.
/// It lasts as long as the process. Who connects there signs in to the
/// database as they would to itself.
pub async fn start(database: Database, patience: Patience) -> io::Result<u16> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let port = listener.local_addr()?.port();
    let (listener, database) = (Arc::new(listener), Arc::new(database));
    // Told each time the database is taken for gone. Each connection listens.
    let gone = watch::Sender::new(());
    crate::upkeep::keep_running("looking whether the database is there", {
        let (database, gone) = (database.clone(), gone.clone());
        move || look(database.clone(), gone.clone(), patience)
    });
    crate::upkeep::keep_running("the line to the database", move || {
        take(
            listener.clone(),
            database.clone(),
            gone.clone(),
            patience.answer,
        )
    });
    Ok(port)
}

async fn take(
    listener: Arc<TcpListener>,
    database: Arc<Database>,
    gone: watch::Sender<()>,
    within: Duration,
) {
    loop {
        match listener.accept().await {
            Ok((near, _)) => {
                tokio::spawn(carry(near, database.clone(), gone.subscribe(), within));
            }
            Err(e) => {
                tracing::warn!(error = %e, "a connection to the database couldn't be made");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

async fn look(database: Arc<Database>, gone: watch::Sender<()>, patience: Patience) {
    let mut unanswered = 0;
    loop {
        tokio::time::sleep(patience.every).await;
        if gone.receiver_count() == 0 {
            unanswered = 0;
            continue;
        }
        let Err(e) = database.is_there(patience.answer).await else {
            unanswered = 0;
            continue;
        };
        unanswered += 1;
        if unanswered == patience.times {
            tracing::error!(error = %e, "the database has stopped answering; ending the connections to it");
        }
        if unanswered >= patience.times {
            gone.send_replace(());
        }
    }
}

/// Passes on what comes each way, until either end closes or the database is
/// gone; then both ends close.
async fn carry(
    near: TcpStream,
    database: Arc<Database>,
    mut gone: watch::Receiver<()>,
    within: Duration,
) {
    let far = match database.connect(within).await {
        Ok(far) => far,
        // Who asked is only told that its connection closed.
        Err(e) => return tracing::warn!(error = %e, "the database can't be reached"),
    };
    let set = near.set_nodelay(true).and_then(|()| notice_silence(&far));
    if let Err(e) = set {
        tracing::warn!(error = %e, "a connection to the database couldn't be set up");
        return;
    }
    let (from_near, to_near) = near.into_split();
    let (from_far, to_far) = far.into_split();
    tokio::select! {
        () = pass(from_near, to_far) => {}
        () = pass(from_far, to_near) => {}
        _ = gone.changed() => {}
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
fn notice_silence(stream: &TcpStream) -> io::Result<()> {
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
