//! Handing back what a person wrote: which of the queued texts are theirs to
//! see, and what is said and given up where one won't be sent as it is.

use moose_core::community::Id;
use moose_core::keys::PublicKey;
use moose_e2ee::encryption::message_ref;
use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request};

use super::{Around, Outbox};
use crate::out::Out;
use crate::{EDIT_HELD, Event, HIDING, Outgoing, POST_LOST, Pending, Queued, Unsent, UnsentEdit};

impl Outbox {
    /// The texts a person wrote that their servers haven't taken yet, as
    /// [`crate::Engine::queued`] lists them; `me` wrote them.
    pub(crate) fn queued(&self, me: PublicKey) -> Vec<Unsent> {
        self.all()
            .filter_map(|(channel, o)| match o {
                Outgoing::Text(text) => self.as_unsent(me, channel, text),
                Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => None,
            })
            .collect()
    }

    /// Whether [`Outbox::queued`] lists a text sent as `send_id`.
    pub(crate) fn is_queued(&self, me: PublicKey, send_id: &[u8; 16]) -> bool {
        self.all().any(|(channel, o)| match o {
            Outgoing::Text(text) if text.send_id == *send_id => {
                self.as_unsent(me, channel, text).is_some()
            }
            _ => false,
        })
    }

    /// `text` as the person wrote it; `None` for what they see no message
    /// of: a reaction, an edit, a command or a relayed webhook post. Nor of
    /// a call's note: it says what became of a call just now, and tried
    /// again later it could be taken for another's.
    fn as_unsent(&self, me: PublicKey, channel: Id, text: &Queued) -> Option<Unsent> {
        let Some(pb::content::Kind::Text(t)) = &text.content.kind else {
            return None;
        };
        let note = t.call != pb::CallNote::None as i32;
        (!note && t.command.is_none() && !text.is_post()).then(|| Unsent {
            channel,
            reference: message_ref(&me, &text.send_id),
            send_id: text.send_id,
            queued_at: text.queued_at,
            thread: text.thread(),
            text: t.clone(),
            disappears_after: text.lasting.after,
            wait: 0,
            attach_secrets: if text.secrets.is_empty() {
                self.secrets_of(&t.attachments)
            } else {
                text.secrets.clone()
            },
            files_missing: false,
            set: (!text.set.is_empty()).then(|| text.set.clone()),
        })
    }

    /// Whether `e` refuses a text that the person wrote for slow mode alone.
    /// It is given back with the time it says: up to hours, which nothing else
    /// of its group is to wait for.
    pub(crate) fn slowed(&self, pending: &Pending, e: &pb::Error) -> bool {
        let Pending::Send {
            channel, send_id, ..
        } = pending
        else {
            return false;
        };
        let front = self.front(*channel);
        e.code == ErrorCode::RateLimited as i32
            && e.slow_mode_seconds > 0
            && matches!(front, Some(Outgoing::Text(t)) if t.deletes.is_empty())
            && !self.answered_before(*channel, send_id)
    }

    /// Gives back a text for `channel` that slow mode refused. A message
    /// keeps its files.
    pub(crate) fn give_back_slowed(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
        text: &Queued,
        why: impl Into<String>,
    ) {
        let me = around.seen.me;
        let wait = self.slowmode_wait(around, channel, around.clock.now);
        let Some(unsent) = self.as_unsent(me, channel, text) else {
            return self.give_up_text(me, out, channel, text, why);
        };
        self.done_with(out, channel, text);
        self.keep_secrets(text.files(), &text.secrets);
        out.tell(Event::Failed {
            channel: Some(channel),
            message: why.into(),
            unsent: Some(Box::new(Unsent { wait, ..unsent })),
        });
    }

    /// Done with a text that won't be sent as it is. The files of a message
    /// that the person is told of stay at the server, for them to try it
    /// again or put it away; all others are given up.
    fn hand_back(&mut self, me: PublicKey, out: &mut Out, channel: Id, text: &Queued) {
        let told = text.relay.is_none() && !self.deletion_waits(channel, text);
        if told && self.as_unsent(me, channel, text).is_some() {
            self.done_with(out, channel, text);
            self.keep_secrets(text.files(), &text.secrets);
        } else {
            self.give_up(out, channel, text);
        }
    }

    /// Drops a queued text that won't be sent, and tells the person why,
    /// unless it relays a webhook post (which the person didn't write;
    /// another relayer may send it).
    pub(crate) fn give_up_text(
        &mut self,
        me: PublicKey,
        out: &mut Out,
        channel: Id,
        text: &Queued,
        why: impl Into<String>,
    ) {
        self.hand_back(me, out, channel, text);
        if text.relay.is_none() {
            self.unsent(me, out, channel, text, why);
        }
    }

    /// Says that a text won't be sent, with the text where it is a message
    /// of its own or an edit; for a deletion, which message stands.
    pub(crate) fn unsent(
        &self,
        me: PublicKey,
        out: &mut Out,
        channel: Id,
        text: &Queued,
        why: impl Into<String>,
    ) {
        if !text.deletes.is_empty() {
            return Self::undeleted(out, channel, text, why, false);
        }
        // An edit of a message deleted since: its words went with it.
        if text.content.kind.is_none() || self.deletion_waits(channel, text) {
            return;
        }
        if let Some(edit) = text.as_edit(channel) {
            return out.tell(Event::EditRefused {
                edit: Box::new(edit),
                message: why.into(),
            });
        }
        if text.is_post() {
            return out.fail(Some(channel), POST_LOST);
        }
        let unsent = self.as_unsent(me, channel, text).map(Box::new);
        out.tell(Event::Failed {
            channel: Some(channel),
            message: why.into(),
            unsent,
        });
    }

    /// Says that `deletion` didn't go through, and gives back the edit it
    /// kept from going out.
    pub(crate) fn undeleted(
        out: &mut Out,
        channel: Id,
        deletion: &Queued,
        why: impl Into<String>,
        ask: bool,
    ) {
        if let Some(edit) = &deletion.edit {
            let edit = UnsentEdit {
                channel,
                edit: pb::Edit::clone(edit),
                lasting: deletion.lasting,
                send_id: deletion.send_id,
                queued_at: deletion.queued_at,
            };
            out.tell(Event::EditRefused {
                edit: Box::new(edit),
                message: EDIT_HELD.into(),
            });
        }
        out.tell(Event::DeletionRefused {
            channel,
            id: deletion.deletes[0].0,
            message: why.into(),
            ask,
        });
    }

    /// Done with a text that won't be sent. The uploads it carried are given
    /// up, so they stop counting against this member's waiting files at once.
    pub(crate) fn give_up(&mut self, out: &mut Out, channel: Id, text: &Queued) {
        self.done_with(out, channel, text);
        for (i, a) in text.files().iter().enumerate() {
            let known = self.secret_done(&a.blob);
            let kept = text.secrets.get(i).cloned();
            Self::drop_upload(out, a.blob.clone(), kept.or(known).unwrap_or_default());
        }
    }

    /// Gives up the upload `blob`; `attach_secret` is empty for one uploaded
    /// signed in.
    pub(crate) fn drop_upload(out: &mut Out, blob: Vec<u8>, attach_secret: Vec<u8>) {
        out.ask(
            Pending::RemoveUpload,
            Request::RemoveUpload(pb::RemoveUpload {
                blob,
                attach_secret,
            }),
        );
    }

    /// The server is hiding changes: every queued text fails, except one
    /// the server is already answering, and nothing else goes.
    pub(crate) fn stop_sending(&mut self, me: PublicKey, out: &mut Out) {
        let failed = self.take_all_unsent(out);
        for (id, text) in failed {
            self.hand_back(me, out, id, &text);
            self.unsent(me, out, id, &text, HIDING);
        }
    }
}
