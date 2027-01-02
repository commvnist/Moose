//! Deletions: what a deleted message takes along, and that it never comes
//! back, whatever server holds it again ([`crate::messages::deleted`]).

use moose_core::permissions::Permissions;
use moose_e2ee::encryption::message_ref;

use crate::messages::deletions::deleted_by;
use crate::*;

impl Engine {
    /// [`messages::deleted::Deleted::heard`].
    pub(crate) fn heard_deletion(
        &mut self,
        channel: Id,
        at: u64,
        named: (u64, [u8; 16]),
        by: &PublicKey,
    ) {
        let me = self.identity();
        self.messages
            .deleted_mut()
            .heard(channel, at, named, by, &me);
    }

    pub(crate) fn is_gone(&self, m: &pb::StoredMessage, o: &Opened) -> bool {
        self.messages.deleted().is_gone(m, o)
    }

    /// The server lost messages: it may hold again what this member deleted by
    /// one of them. Each such is read once more, and so deleted
    /// ([`Engine::delete_gone`]).
    pub(crate) fn look_for_undeleted(&mut self) {
        let me = self.identity();
        let lost = self.messages.numbers_lost();
        let undeleted = self.messages.deleted().undeleted(&me, lost);
        for (channel, ids) in undeleted {
            for ids in ids.chunks(MAX_PINS) {
                self.load_messages(channel, ids.to_vec());
            }
        }
    }

    /// [`Engine::is_gone`] said so of `m`, which the server has: its sender and
    /// whoever moderated it have it deleted once more.
    pub(crate) fn delete_gone(&mut self, m: &pb::StoredMessage, o: &Opened) {
        let me = self.identity();
        let again = self.messages.deleted_mut().came_again(m, o, &me);
        if again.renumbered {
            self.keep(Keep::State);
        }
        if again.moderated {
            self.delete_again();
            return self.submit_next();
        }
        if o.identity != me {
            return;
        }
        let of = message_ref(&o.identity, &o.nonce);
        let thread = match &o.content.kind {
            Some(pb::content::Kind::Text(t)) if t.thread != 0 => {
                let hash = t.thread_hash.as_slice().try_into().ok();
                hash.map(|hash| ThreadRef { id: t.thread, hash })
            }
            _ => None,
        };
        let asked =
            |o: &Outgoing| matches!(o, Outgoing::Text(t) if t.deletes.contains(&(m.id, of)));
        if self.outbox.in_channel(m.channel).any(asked) {
            return;
        }
        let now = self.out.clock.now_ms;
        self.delete_message(m.channel, &[(m.id, of)], thread, Signing::Never, now);
    }

    /// The server won't delete message `id` of `channel`, which had been
    /// deleted before. Whether it was such a one.
    pub(crate) fn stays_undeleted(&mut self, channel: Id, id: u64) -> bool {
        let stays = self.messages.deleted_mut().stays(channel, id);
        if stays {
            self.keep(Keep::State);
            self.load_messages(channel, vec![id]);
        }
        stays
    }

    /// A moderator deleted message `id` of `channel`, by the log: with it goes
    /// what waits here to change it or to answer in its thread, and its own
    /// text, should no answer have come for it yet.
    pub(crate) fn deletion_landed(&mut self, channel: Id, id: u64) {
        self.drop_edits(channel, |t| {
            t.edits().is_some_and(|(of, _)| of == id) || t.thread.is_some_and(|t| t.id == id)
        });
        let me = self.identity();
        let of = self.messages.reference_at(channel, id, &me);
        self.messages.forget_sent_deleted(channel, id);
        self.messages.deleted_mut().landed(channel, id);
        if let Some(of) = of {
            let is_it = |t: &Queued| t.deletes.is_empty() && message_ref(&me, &t.send_id) == of;
            self.drop_queued(channel, is_it);
            let is_it = |o: &Outgoing| matches!(o, Outgoing::Text(t) if is_it(t));
            if self.outbox.in_channel(channel).any(is_it) {
                // It is with the server already.
                let gone = pb::GoneMessage {
                    channel,
                    id,
                    message_ref: of.to_vec(),
                    ..Default::default()
                };
                self.messages.deleted_mut().is_lost(gone, &me);
            }
        }
        // Another member's app was first.
        self.changes_mut()
            .retain(|a| a.made.is_some() || deleted_by(&a.change) != Some((channel, id)));
    }

    /// The server has no message `id` in `channel` to delete: it is gone.
    pub(crate) fn nothing_to_delete(&mut self, channel: Id, id: u64) {
        self.messages.deleted_mut().is_not_there(channel, id);
        self.messages.forget_sent_deleted(channel, id);
        self.out.tell(Event::MessageDeleted { channel, id });
        self.keep(Keep::State);
    }

    /// The server has not all of the messages the deletion `text` names, and
    /// deleted none: each goes alone, and what isn't there alone is gone.
    pub(crate) fn nothing_deleted(&mut self, channel: Id, text: &Queued) {
        self.done_with(channel, text);
        if let [(id, _)] = text.deletes[..] {
            return self.nothing_to_delete(channel, id);
        }
        for named in &text.deletes {
            let now = self.out.clock.now_ms;
            self.delete_message(channel, &[*named], text.thread, text.signing, now);
        }
    }

    /// The log lost `entries`, as the server went back to an older state: the
    /// messages that moderators deleted in them stay deleted here. Each
    /// moderator's own app has the server delete them again.
    pub(crate) fn deletions_were_lost(&mut self, entries: &[Signed]) {
        let me = self.identity();
        let deletion = |entry: &Signed| {
            let entry = decode_entry(entry)?;
            Some((deleted_by(&entry.change?)?, entry.author))
        };
        let there: Vec<_> = self.replay.log.iter().filter_map(deletion).collect();
        for ((channel, id), by) in entries.iter().filter_map(deletion) {
            if there.iter().any(|(named, _)| *named == (channel, id)) {
                continue;
            }
            let of = self.messages.reference_at(channel, id, &me);
            self.messages.forget_sent_deleted(channel, id);
            let gone = pb::GoneMessage {
                channel,
                id,
                message_ref: of.map_or_else(Vec::new, |of| of.to_vec()),
                again: by.as_slice() == me.as_bytes(),
                by,
            };
            self.messages.deleted_mut().is_lost(gone, &me);
        }
    }

    /// Submits this member's deletions that the log lost, where they may still
    /// make them, until the log shows them.
    pub(crate) fn delete_again(&mut self) {
        let (me, now) = (self.identity(), self.out.clock.now);
        for (channel, id) in self.messages.deleted().to_delete() {
            let change = Change::DeleteMessage(pb::DeleteMessage {
                channel,
                message_id: id.to_be_bytes().to_vec(),
            });
            let may = self.replay.community.as_ref().is_some_and(|c| {
                c.channel_permissions(&me, channel, now)
                    .contains(Permissions::MANAGE_MESSAGES)
            });
            let mut asked = self.changes().iter().chain(self.submitted());
            if may && !asked.any(|a| a.change == change) {
                self.changes_mut().push_back(change.into());
            }
        }
    }

    /// Every message that moderators deleted, by channel and id: as the log
    /// says, and where the server lost that part of it.
    pub fn deleted_by_log(&self) -> Vec<(Id, u64)> {
        let deleted = self.replay.log.iter().filter_map(|entry| {
            let entry = decode_entry(entry)?;
            deleted_by(entry.change.as_ref()?)
        });
        deleted.chain(self.messages.deleted().moderated()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::names_keys::{Read, channel};
    use crate::restoring::lacking::Chosen;

    fn deletion(channel: Id, id: u64) -> Change {
        Change::DeleteMessage(pb::DeleteMessage {
            channel,
            message_id: id.to_be_bytes().to_vec(),
        })
    }

    /// The server went back to before the deletion, and the log went on.
    #[test]
    fn what_a_moderator_deleted_stays_gone_and_goes_again_where_the_server_lost_it() {
        let mut r = Read::owned();
        let (general, by) = (r.channel, r.owner_key());
        let there = r.signed(&by, channel("plans"), None);
        r.write(&by, deletion(general, 7), None);
        assert!(r.e.go_on_with(vec![there], Chosen::default()));
        assert_eq!(r.e.deleted_by_log(), [(general, 7)]);
        let kept = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        assert_eq!(kept.deleted_by_log(), [(general, 7)]);

        r.e.delete_again();
        r.e.delete_again();
        let asked: Vec<_> = r.e.changes().iter().map(|a| a.change.clone()).collect();
        assert_eq!(asked, [deletion(general, 7)]);
        r.write(&by, deletion(general, 7), None);
        assert_eq!(r.e.messages.deleted().to_delete(), []);
        assert_eq!(r.e.deleted_by_log(), [(general, 7)]);
    }
}
