//! A connection's events, taken in also while it waits for something else.
//!
//! All connections share one queue of the last events, and one that falls
//! behind by more is closed to catch up. As thousands sign in at once each
//! waits seconds for the database, while more are told of the others: closed
//! for that, they would come again and make it worse.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

use moose_crypto::keys::PublicKey;
use tokio::sync::broadcast::{self, error::RecvError};

use crate::Outgoing;

/// What waits for one connection beside the shared queue: pointers to
/// events all share. Past either it has fallen behind.
const MOST: usize = 16_384;
const MOST_BYTES: usize = 2 * 1024 * 1024;
/// The bytes that wait for all connections of the process together, each
/// event counted once: past it, whoever is told of one more has fallen
/// behind. A server has 1 GiB for everything.
const MOST_IN_ALL: usize = 256 * 1024 * 1024;

/// The bytes that wait now, in all.
pub(crate) type Waiting = Arc<AtomicUsize>;

/// An event's part of [`Waiting`], for as long as it is there.
#[derive(Debug, Default)]
pub(crate) struct Weighed(OnceLock<Part>);

#[derive(Debug)]
struct Part {
    bytes: usize,
    of: Waiting,
}

impl Drop for Part {
    fn drop(&mut self) {
        self.of.fetch_sub(self.bytes, Relaxed);
    }
}

/// What a pointer to an event takes.
const POINTER: usize = size_of::<Arc<Outgoing>>();

/// Roughly what `out` takes: once as the event and once as its frame, and
/// its part of an audience that others share.
fn weight(out: &Outgoing) -> usize {
    let keys = out.audience.keys();
    size_of::<Outgoing>()
        + 2 * out.frame.len()
        + (out
            .each
            .values()
            .map(|frame| frame.len() + size_of::<PublicKey>()))
        .sum::<usize>()
        + keys.len() * size_of::<PublicKey>() / Arc::strong_count(keys)
}

pub(crate) struct Hearing {
    events: broadcast::Receiver<Arc<Outgoing>>,
    identity: PublicKey,
    device: PublicKey,
    kept: VecDeque<Arc<Outgoing>>,
    bytes: usize,
    waiting: Waiting,
    /// Why nothing more is taken in, told once `kept` is.
    ended: Option<RecvError>,
}

impl Hearing {
    pub fn new(
        (events, waiting): (broadcast::Receiver<Arc<Outgoing>>, Waiting),
        identity: PublicKey,
        device: PublicKey,
    ) -> Self {
        Self {
            events,
            waiting,
            identity,
            device,
            kept: VecDeque::new(),
            bytes: 0,
            ended: None,
        }
    }

    /// The next event for this device, in whichever space. Loses none if
    /// dropped before it is done.
    pub async fn next(&mut self) -> Result<Arc<Outgoing>, RecvError> {
        if let Some(out) = self.kept.pop_front() {
            self.bytes -= out.frame_for(&self.device).len();
            self.waiting.fetch_sub(POINTER, Relaxed);
            if self.kept.is_empty() {
                // Its room goes too: most never need it again.
                self.kept = VecDeque::new();
            }
            return Ok(out);
        }
        if let Some(ended) = &self.ended {
            return Err(ended.clone());
        }
        loop {
            let out = self.events.recv().await?;
            if out.reaches(&self.identity, &self.device) {
                return Ok(out);
            }
        }
    }

    /// Whether nothing waits, be it for another device.
    pub fn is_empty(&self) -> bool {
        self.kept.is_empty() && self.events.is_empty()
    }

    /// What `work` comes to; the events meanwhile are kept for `next`. Only
    /// for work that doesn't wait for the client: one that reads nothing is
    /// to fall behind soon.
    pub async fn during<T>(&mut self, work: impl Future<Output = T>) -> T {
        tokio::pin!(work);
        while self.ended.is_none() {
            tokio::select! {
                biased;
                done = &mut work => return done,
                event = self.events.recv() => match event {
                    Ok(out) if out.reaches(&self.identity, &self.device) => {
                        self.keep(out);
                    }
                    Ok(_) => {}
                    Err(ended) => self.ended = Some(ended),
                },
            }
        }
        work.await
    }

    fn keep(&mut self, out: Arc<Outgoing>) {
        out.weighed.0.get_or_init(|| {
            let (bytes, of) = (weight(&out), self.waiting.clone());
            of.fetch_add(bytes, Relaxed);
            Part { bytes, of }
        });
        self.bytes += out.frame_for(&self.device).len();
        let in_all = self.waiting.fetch_add(POINTER, Relaxed);
        if self.kept.len() == self.kept.capacity() {
            // Not twice as much each time: thousands may keep thousands.
            self.kept.reserve_exact(self.kept.len().clamp(16, 1024));
        }
        self.kept.push_back(out);
        if self.kept.len() > MOST || self.bytes > MOST_BYTES || in_all > MOST_IN_ALL {
            self.ended = Some(RecvError::Lagged(1));
        }
    }
}

impl Drop for Hearing {
    fn drop(&mut self) {
        self.waiting.fetch_sub(self.kept.len() * POINTER, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_proto::v1 as pb;

    fn event(to: PublicKey, bytes: usize) -> Arc<Outgoing> {
        let event = pb::StoredMessage {
            envelope: vec![0; bytes],
            ..Default::default()
        };
        Outgoing::to_identity(to, pb::event::Event::Message(event))
    }

    #[tokio::test]
    async fn events_while_a_connection_waits_are_kept_in_order_up_to_a_bound() {
        let me = moose_crypto::keys::SigningKey::generate().public();
        let other = moose_crypto::keys::SigningKey::generate().public();
        let (tx, rx) = broadcast::channel(4);
        let waiting = Waiting::default();
        let mut hearing = Hearing::new((rx, waiting.clone()), me, me);
        let send = async |n: usize, bytes: usize| {
            for k in 0..n {
                let _ = tx.send(event(if k % 2 == 0 { me } else { other }, bytes + k));
                tokio::task::yield_now().await;
            }
        };
        hearing.during(send(100, 10)).await;
        let _ = tx.send(event(me, 500));
        let mut last = 0;
        for _ in 0..51 {
            let len = hearing.next().await.unwrap().frame.len();
            assert!(len > last);
            last = len;
        }
        assert_eq!(hearing.bytes, 0);
        assert_eq!(waiting.load(Relaxed), 0);
        // Past its bound it has fallen behind, once it was given the rest.
        hearing.during(send(10, MOST_BYTES / 3)).await;
        for _ in 0..3 {
            hearing.next().await.unwrap();
        }
        assert!(matches!(hearing.next().await, Err(RecvError::Lagged(_))));
    }

    /// A server that runs out of memory loses every connection at once.
    #[tokio::test]
    async fn what_waits_for_all_connections_is_bounded_and_each_event_counts_once() {
        let me = moose_crypto::keys::SigningKey::generate().public();
        let (tx, _) = broadcast::channel(4);
        let waiting = Waiting::default();
        let new = || Hearing::new((tx.subscribe(), waiting.clone()), me, me);
        let mut all: Vec<_> = (0..400).map(|_| new()).collect();
        let shared = event(me, 1_000_000);
        for hearing in &mut all {
            hearing.keep(shared.clone());
            assert!(hearing.ended.is_none());
        }
        assert!(waiting.load(Relaxed) < 3 * 1024 * 1024);
        for hearing in &mut all {
            hearing.keep(event(me, 1_000_000));
        }
        let behind = all.iter().filter(|h| h.ended.is_some()).count();
        assert!((200..300).contains(&behind), "{behind}");
        drop((all, shared));
        assert_eq!(waiting.load(Relaxed), 0);
    }
}
