//! A connection's events, taken in also while it waits for something else.
//!
//! All connections share one queue of the last events, and one that falls
//! behind by more is closed to catch up. As thousands sign in at once each
//! waits seconds for the database, while more are told of the others: closed
//! for that, they would come again and make it worse.

use std::collections::VecDeque;
use std::sync::Arc;

use moose_core::keys::PublicKey;
use tokio::sync::broadcast::{self, error::RecvError};

use crate::Outgoing;

/// What waits for one connection beside the shared queue: pointers to
/// events all share. Past either it has fallen behind.
const MOST: usize = 16_384;
const MOST_BYTES: usize = 2 * 1024 * 1024;

pub(crate) struct Hearing {
    events: broadcast::Receiver<Arc<Outgoing>>,
    identity: PublicKey,
    device: PublicKey,
    kept: VecDeque<Arc<Outgoing>>,
    bytes: usize,
    /// Why nothing more is taken in, told once `kept` is.
    ended: Option<RecvError>,
}

impl Hearing {
    pub fn new(
        events: broadcast::Receiver<Arc<Outgoing>>,
        identity: PublicKey,
        device: PublicKey,
    ) -> Self {
        Self {
            events,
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
            self.bytes -= out.frame.len();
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
                        self.bytes += out.frame.len();
                        self.kept.push_back(out);
                        if self.kept.len() > MOST || self.bytes > MOST_BYTES {
                            self.ended = Some(RecvError::Lagged(1));
                        }
                    }
                    Ok(_) => {}
                    Err(ended) => self.ended = Some(ended),
                },
            }
        }
        work.await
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
        let me = moose_core::keys::SigningKey::generate().public();
        let other = moose_core::keys::SigningKey::generate().public();
        let (tx, rx) = broadcast::channel(4);
        let mut hearing = Hearing::new(rx, me, me);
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
        // Past its bound it has fallen behind, once it was given the rest.
        hearing.during(send(10, MOST_BYTES / 3)).await;
        for _ in 0..3 {
            hearing.next().await.unwrap();
        }
        assert!(matches!(hearing.next().await, Err(RecvError::Lagged(_))));
    }
}
