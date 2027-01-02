//! Messages that are deleted and may come once more: a server put back to an
//! older backup holds again what was deleted since. What this device knows to
//! be deleted it never shows, and whoever deleted it has the server do so
//! again.

use std::collections::{BTreeMap, VecDeque};

use moose_core::keys::PublicKey;
use moose_e2ee::encryption::{Opened, message_ref};
use moose_proto::v1::{self as pb, DeletedByAuthor, GoneMessage};

use crate::Id;

/// How many of its members' own deletions are kept, and of others.
const LATELY_KEPT: usize = 200;
const GONE_KEPT: usize = 1_000;

#[derive(Default)]
pub(crate) struct Deleted {
    /// The deletions of members' own messages heard lately.
    lately: VecDeque<DeletedByAuthor>,
    /// Messages moderators deleted in a part of the log that the server lost,
    /// and this device's own that was deleted while it was on its way.
    gone: Vec<GoneMessage>,
}

/// What a deleted message that came once more asks for.
#[must_use]
pub(crate) struct CameAgain {
    /// It has another number, which is to be saved.
    pub(crate) renumbered: bool,
    /// This member deleted it as a moderator.
    pub(crate) moderated: bool,
}

/// Whoever made most of `all`; of two, rather another than `me`.
fn has_most<'a>(all: impl Iterator<Item = &'a Vec<u8>>, me: &PublicKey) -> Vec<u8> {
    let mut times = BTreeMap::<&Vec<u8>, usize>::new();
    all.for_each(|by| *times.entry(by).or_default() += 1);
    let most = times
        .into_iter()
        .max_by_key(|(by, n)| (*n, *by != me.as_bytes()));
    most.map_or_else(Vec::new, |(by, _)| by.clone())
}

impl Deleted {
    /// Nothing is known to be deleted.
    pub(crate) fn is_empty(&self) -> bool {
        self.lately.is_empty() && self.gone.is_empty()
    }

    /// The sender `by` deleted message `id` with ref `reference`, by message
    /// `at` in `channel`. Anybody can say so of any message, and only its
    /// sender's word counts: whose it is shows once it is there
    /// ([`Deleted::is_gone`]).
    pub(crate) fn heard(
        &mut self,
        channel: Id,
        at: u64,
        (id, reference): (u64, [u8; 16]),
        by: &PublicKey,
        me: &PublicKey,
    ) {
        let same =
            |d: &DeletedByAuthor| d.message_ref == reference && d.by.as_slice() == by.as_bytes();
        // Read once more, it says nothing of what came after it.
        if self.lately.iter().any(|d| same(d) && d.at > at) {
            return;
        }
        self.lately.retain(|d| !same(d));
        self.lately.push_back(DeletedByAuthor {
            channel,
            at,
            message_ref: reference.to_vec(),
            by: by.to_vec(),
            message_id: id,
        });
        if self.lately.len() > LATELY_KEPT {
            // Reading back brings old ones after newer ones.
            let most = has_most(self.lately.iter().map(|d| &d.by), me);
            let theirs = self.lately.iter().enumerate().filter(|(_, d)| d.by == most);
            let oldest = theirs.min_by_key(|(_, d)| d.at).map_or(0, |(i, _)| i);
            self.lately.remove(oldest);
        }
    }

    /// `gone` is deleted, and the log doesn't say so.
    pub(crate) fn is_lost(&mut self, gone: GoneMessage, me: &PublicKey) {
        let same = |g: &GoneMessage| (g.channel, g.id) == (gone.channel, gone.id);
        self.gone.retain(|g| !same(g));
        self.gone.push(gone);
        if self.gone.len() > GONE_KEPT {
            let most = has_most(self.gone.iter().map(|g| &g.by), me);
            let oldest = self.gone.iter().position(|g| g.by == most);
            self.gone.remove(oldest.unwrap_or(0));
        }
    }

    /// Whether message `m`, opened as `o`, is deleted.
    pub(crate) fn is_gone(&self, m: &pb::StoredMessage, o: &Opened) -> bool {
        if self.is_empty() {
            return false;
        }
        let of = message_ref(&o.identity, &o.nonce);
        let numbered =
            |g: &GoneMessage| g.message_ref.is_empty() && (g.channel, g.id) == (m.channel, m.id);
        self.gone.iter().any(|g| g.message_ref == of || numbered(g)) || { self.lately.iter() }
            .any(|d| d.message_ref == of && d.by.as_slice() == o.identity.as_bytes())
    }

    /// [`Deleted::is_gone`] said so of `m`.
    pub(crate) fn came_again(
        &mut self,
        m: &pb::StoredMessage,
        o: &Opened,
        me: &PublicKey,
    ) -> CameAgain {
        let of = message_ref(&o.identity, &o.nonce);
        let mut found = CameAgain {
            renumbered: false,
            moderated: false,
        };
        for g in self.gone.iter_mut().filter(|g| g.message_ref == of) {
            let mine = g.by.as_slice() == me.as_bytes();
            if g.id != m.id {
                (g.id, g.again) = (m.id, mine);
                found.renumbered = true;
            }
            found.moderated |= g.again;
        }
        found
    }

    /// The server won't delete message `id` of `channel`: it shows here too, as
    /// the others see it. Whether it was deleted here.
    pub(crate) fn stays(&mut self, channel: Id, id: u64) -> bool {
        let known = self.gone.len() + self.lately.len();
        self.gone
            .retain(|g| !g.again || (g.channel, g.id) != (channel, id));
        self.lately
            .retain(|d| (d.channel, d.message_id) != (channel, id));
        self.gone.len() + self.lately.len() < known
    }

    /// The log says that message `id` of `channel` is deleted.
    pub(crate) fn landed(&mut self, channel: Id, id: u64) {
        self.gone.retain(|g| (g.channel, g.id) != (channel, id));
    }

    /// The server has no message `id` in `channel`: it is asked no more, and
    /// what is known by its ref stays gone.
    pub(crate) fn is_not_there(&mut self, channel: Id, id: u64) {
        self.gone.retain_mut(|g| {
            let same = (g.channel, g.id) == (channel, id);
            g.again &= !same;
            !same || !g.message_ref.is_empty()
        });
    }

    /// This member's own messages, by channel, whose deletion has a number of
    /// `lost`, which the message itself hasn't.
    pub(crate) fn undeleted(
        &self,
        me: &PublicKey,
        lost: &[pb::NumbersLost],
    ) -> BTreeMap<Id, Vec<u64>> {
        let is_lost = |id| lost.iter().any(|l| l.after < id && id <= l.through);
        let mut undeleted = BTreeMap::<Id, Vec<u64>>::new();
        for d in &self.lately {
            if d.by.as_slice() == me.as_bytes() && is_lost(d.at) && !is_lost(d.message_id) {
                undeleted.entry(d.channel).or_default().push(d.message_id);
            }
        }
        undeleted
    }

    /// The messages this member is to delete again as a moderator.
    pub(crate) fn to_delete(&self) -> Vec<(Id, u64)> {
        let again = self.gone.iter().filter(|g| g.again);
        again.map(|g| (g.channel, g.id)).collect()
    }

    /// The messages moderators deleted in a part of the log that is lost.
    pub(crate) fn moderated(&self) -> impl Iterator<Item = (Id, u64)> {
        let moderated = self.gone.iter().filter(|g| !g.by.is_empty());
        moderated.map(|g| (g.channel, g.id))
    }

    pub(crate) fn restore(&mut self, state: &mut pb::ClientState) {
        self.lately = std::mem::take(&mut state.deleted_lately).into();
        self.gone = std::mem::take(&mut state.gone);
    }

    pub(crate) fn save(&self, state: &mut pb::ClientState) {
        state.deleted_lately = self.lately.iter().cloned().collect();
        state.gone.clone_from(&self.gone);
    }
}

#[cfg(test)]
mod tests {
    use moose_core::keys::SigningKey;

    use super::*;

    fn sent_by(who: &PublicKey, nonce: [u8; 16]) -> Opened {
        Opened {
            channel: 1,
            identity: *who,
            device: *who,
            epoch: 0,
            sent_at: 0,
            content: pb::Content::default(),
            gossip: None,
            id: [0; 32],
            body_id: [0; 32],
            nonce: nonce.to_vec(),
            names_key: None,
            newest_names_key: None,
            profile: Vec::new(),
            sealed_profile: Vec::new(),
            token_key: None,
            tokens_ended: None,
            secret: 0,
            disappears_after: 0,
        }
    }

    fn stored(id: u64) -> pb::StoredMessage {
        pb::StoredMessage {
            id,
            channel: 1,
            ..Default::default()
        }
    }

    #[test]
    fn what_its_sender_deleted_stays_gone_under_every_number_and_by_nobody_elses_word() {
        let [me, sender, other] = std::array::from_fn(|_| SigningKey::generate().public());
        let of = message_ref(&sender, &[1; 16]);
        let (m, o) = (stored(9), sent_by(&sender, [1; 16]));
        let mut deleted = Deleted::default();
        deleted.heard(1, 20, (5, of), &other, &me);
        assert!(!deleted.is_gone(&m, &o));
        deleted.heard(1, 20, (5, of), &sender, &me);
        assert!(deleted.is_gone(&m, &o));
        assert!(!deleted.is_gone(&m, &sent_by(&sender, [2; 16])));

        let mut state = pb::ClientState::default();
        deleted.save(&mut state);
        let mut kept = Deleted::default();
        kept.restore(&mut state);
        assert!(kept.is_gone(&m, &o));
    }

    #[test]
    fn what_a_moderator_deleted_goes_again_by_their_own_app_alone() {
        let [me, sender, other] = std::array::from_fn(|_| SigningKey::generate().public());
        for (by, mine) in [(me, true), (other, false)] {
            let mut deleted = Deleted::default();
            let gone = GoneMessage {
                channel: 1,
                id: 5,
                message_ref: message_ref(&sender, &[1; 16]).to_vec(),
                again: mine,
                by: by.to_vec(),
            };
            deleted.is_lost(gone, &me);
            let o = sent_by(&sender, [1; 16]);
            assert!(deleted.is_gone(&stored(9), &o));
            let again = deleted.came_again(&stored(9), &o, &me);
            assert_eq!((again.renumbered, again.moderated), (true, mine));
            let asks = if mine { vec![(1, 9)] } else { vec![] };
            assert_eq!(deleted.to_delete(), asks);
            deleted.is_not_there(1, 9);
            assert_eq!(deleted.to_delete(), []);
            assert!(deleted.is_gone(&stored(9), &o));
        }
    }
}
