//! Connections that can be held to a few more bytes read: a WebSocket
//! keeps its connection, so the gateway holds one to what a sign-in needs
//! until its client signs in, whatever frame size the socket allows after.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};

use futures_util::task::AtomicWaker;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};

/// No limit: what every connection starts with.
const UNLIMITED: usize = usize::MAX;

/// The bytes one connection may still read, and whether it was cut.
pub struct Allowance {
    left: AtomicUsize,
    cut: AtomicBool,
    /// The task that serves the connection.
    served: AtomicWaker,
}

impl Allowance {
    /// From now, at most `bytes` more; past them every read fails.
    pub fn limit(&self, bytes: usize) {
        self.left.store(bytes, Ordering::Relaxed);
    }

    /// Ends the connection, though its peer may not be reading: what is
    /// read or written next fails.
    pub fn cut(&self) {
        self.cut.store(true, Ordering::Release);
        self.served.wake();
    }

    /// Fails once the connection was cut; else its task is woken when it is.
    fn check(&self, cx: &Context<'_>) -> io::Result<()> {
        self.served.register(cx.waker());
        if self.cut.load(Ordering::Acquire) {
            return Err(io::Error::other("ended to make room for others"));
        }
        Ok(())
    }

    /// No limit from now.
    pub fn lift(&self) {
        self.left.store(UNLIMITED, Ordering::Relaxed);
    }
}

/// The allowance of each open connection, by its peer's address.
#[derive(Default)]
pub struct Allowances(Mutex<HashMap<SocketAddr, Arc<Allowance>>>);

impl Allowances {
    /// The allowance of the open connection from `peer`, if it came
    /// through a [`Listener`] sharing these.
    pub fn of(&self, peer: &SocketAddr) -> Option<Arc<Allowance>> {
        self.0.lock().expect("allowances lock").get(peer).cloned()
    }
}

/// Accepts TCP connections, each with an allowance in `allowances`.
pub struct Listener {
    inner: TcpListener,
    allowances: Arc<Allowances>,
}

impl Listener {
    pub fn new(inner: TcpListener, allowances: Arc<Allowances>) -> Self {
        Self { inner, allowances }
    }
}

impl axum::serve::Listener for Listener {
    type Io = Metered;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Metered, SocketAddr) {
        let (io, peer) = axum::serve::Listener::accept(&mut self.inner).await;
        // By default TCP holds a small frame back until the other end has
        // acknowledged the last, up to 40 ms.
        if let Err(e) = io.set_nodelay(true) {
            tracing::debug!(error = %e, "could not turn off TCP's delay on a connection");
        }
        let allowance = Arc::new(Allowance {
            left: AtomicUsize::new(UNLIMITED),
            cut: AtomicBool::new(false),
            served: AtomicWaker::new(),
        });
        self.allowances
            .0
            .lock()
            .expect("allowances lock")
            .insert(peer, allowance.clone());
        let metered = Metered {
            io,
            allowance,
            peer,
            allowances: self.allowances.clone(),
        };
        (metered, peer)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }
}

/// A TCP connection that reads no more than its allowance.
pub struct Metered {
    io: TcpStream,
    allowance: Arc<Allowance>,
    peer: SocketAddr,
    allowances: Arc<Allowances>,
}

impl Drop for Metered {
    fn drop(&mut self) {
        let mut all = self.allowances.0.lock().expect("allowances lock");
        if all
            .get(&self.peer)
            .is_some_and(|a| Arc::ptr_eq(a, &self.allowance))
        {
            all.remove(&self.peer);
        }
    }
}

impl AsyncRead for Metered {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.allowance.check(cx)?;
        let left = this.allowance.left.load(Ordering::Relaxed);
        if left == UNLIMITED {
            return Pin::new(&mut this.io).poll_read(cx, buf);
        }
        if left == 0 {
            return Poll::Ready(Err(io::Error::other("read allowance spent")));
        }
        let room = left.min(buf.remaining());
        let mut limited = ReadBuf::new(buf.initialize_unfilled_to(room));
        ready!(Pin::new(&mut this.io).poll_read(cx, &mut limited))?;
        let n = limited.filled().len();
        buf.advance(n);
        // Spent from what is left, unless lifted meanwhile.
        let _ = this
            .allowance
            .left
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |l| {
                (l != UNLIMITED).then(|| l.saturating_sub(n))
            });
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Metered {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.allowance.check(cx)?;
        Pin::new(&mut this.io).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.allowance.check(cx)?;
        Pin::new(&mut this.io).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::serve::Listener as _;

    #[tokio::test]
    async fn an_accepted_connection_sends_small_frames_at_once() {
        let inner = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = inner.local_addr().unwrap();
        let mut listener = Listener::new(inner, Arc::default());
        let (_client, (accepted, _)) = tokio::join!(TcpStream::connect(address), listener.accept());
        assert!(accepted.io.nodelay().unwrap());
    }
}
