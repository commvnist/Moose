//! Edits and reactions one person makes on several devices.
//!
//! What a server took last stands. One that takes over may lack the newest,
//! and no clock tells a device whether its own came after another's. So none
//! goes again by itself after a failover: whoever made one that was lost is
//! told, with the words of an edit, and makes it again if it should stand. A
//! device lets go of its own once it hears a later one of the same message:
//! that one's device tells of that, should it be lost.

use moose_e2ee::encryption::{Opened, message_ref};
use moose_proto::v1 as pb;

use super::Messages;
use super::host::MessagesHost;
use crate::divergence::taken_over::{names, target};
use crate::{Id, Keep, Queued, SentText};

/// Whether two changes, or a text and an edit of it, say the same of a
/// message, whatever number they give it.
pub(crate) fn says_the_same(one: &pb::Content, other: &pb::Content) -> bool {
    let words = |content: &pb::Content| match &content.kind {
        Some(pb::content::Kind::Text(t)) => Some((t.body.clone(), t.emoji.clone())),
        Some(pb::content::Kind::Edit(e)) => Some((e.body.clone(), e.emoji.clone())),
        _ => None,
    };
    match (&one.kind, &other.kind) {
        (Some(pb::content::Kind::Reaction(a)), Some(pb::content::Kind::Reaction(b))) => {
            (a.remove, &a.emoji) == (b.remove, &b.emoji)
        }
        _ => words(one).is_some_and(|said| words(other) == Some(said)),
    }
}

/// What the text `content` says, as an edit says it.
fn words_of(content: &pb::Content) -> Option<pb::Edit> {
    let Some(pb::content::Kind::Text(text)) = &content.kind else {
        return None;
    };
    Some(pb::Edit {
        body: text.body.clone(),
        emoji: text.emoji.clone(),
        previews: text.previews.clone(),
        ..Default::default()
    })
}

/// How many of a text's edits this device can take back should they be lost.
pub(crate) const WORDS_KEPT: usize = 4;

impl SentText {
    /// It says what `edit`, which the hub has as `id`, made of it.
    pub(crate) fn takes(&mut self, id: u64, edit: &pb::Edit) {
        if let Some(words) = words_of(&self.text.content) {
            self.earlier.push((self.text.edited_in, words));
        }
        if self.earlier.len() > WORDS_KEPT {
            self.earlier.remove(0);
        }
        self.text.says(edit);
        self.text.edited_in = id;
    }

    /// It says what it did before those of its edits that the hub hasn't,
    /// newest first. False where that isn't known any more.
    pub(crate) fn takes_back(&mut self, has: impl Fn(u64) -> bool) -> bool {
        while self.text.edited_in != 0 && !has(self.text.edited_in) {
            let Some((edited_in, words)) = self.earlier.pop() else {
                return false;
            };
            self.text.says(&words);
            self.text.edited_in = edited_in;
        }
        true
    }

    /// It says what it did at first, by `there`, the hub's own row of it.
    /// False where that is no text.
    pub(crate) fn begins_again(&mut self, there: &pb::Content) -> bool {
        let Some(words) = words_of(there) else {
            return false;
        };
        self.text.says(&words);
        self.text.edited_in = 0;
        self.earlier.clear();
        true
    }
}

impl Queued {
    /// Has a text say what `edit` made of it.
    fn says(&mut self, edit: &pb::Edit) {
        if let Some(pb::content::Kind::Text(text)) = &mut self.content.kind {
            text.body.clone_from(&edit.body);
            text.emoji.clone_from(&edit.emoji);
            text.previews.clone_from(&edit.previews);
        }
    }

    /// Has a text that goes again say what this device's `edit`, lost with
    /// it, made of it; that is given back should the text be there after all.
    pub(crate) fn takes_edit(&mut self, edit: &pb::Edit) {
        self.says(edit);
        self.edit = Some(Box::new(edit.clone()));
    }
}

impl Messages {
    /// `o`, stored as `m`, may be an edit or a reaction of this member's, of
    /// this device or another.
    pub(super) fn own_change_heard(
        &self,
        host: &mut MessagesHost<'_>,
        m: &pb::StoredMessage,
        o: &Opened,
    ) {
        self.is_what_was_there(host, m, o);
        let me = host.identity();
        let Some(named) = names(&o.content).filter(|_| o.identity == me && m.id != 0) else {
            return;
        };
        let here = host.here();
        let there = |t: &SentText| t.channel == m.channel && t.stay() == here;
        let known = host.sent().len();
        host.sent_mut().retain(|t| {
            !(there(t) && t.id < m.id && names(&t.text.content).as_ref() == Some(&named))
        });
        let mut changed = host.sent().len() < known;
        // A text that goes again says its newest words.
        if let Some(pb::content::Kind::Edit(edit)) = &o.content.kind {
            for t in host.sent_mut().iter_mut().filter(|t| there(t)) {
                let edits = message_ref(&me, &t.text.send_id) == named.0;
                if edits && m.id > t.text.edited_in {
                    t.takes(m.id, edit);
                    changed = true;
                }
            }
        }
        if changed {
            host.keep(Keep::Soon);
        }
    }

    /// The hub has `text` as message `id` from an earlier try, whose answer
    /// never came. A failover may have come between: what was tried then may
    /// name a number that is another's here, or say the words of before an
    /// edit. The message shows it, and no server's word or clock.
    pub(super) fn was_there(
        &self,
        host: &mut MessagesHost<'_>,
        channel: Id,
        id: u64,
        text: &Queued,
    ) {
        let edited = text.edit.is_some() || text.edited_in != 0;
        if !text.deletes.is_empty() || !edited && names(&text.content).is_none() {
            return;
        }
        let here = host.here();
        let noted = |t: &&mut SentText| (t.channel, t.id) == (channel, id) && t.stay() == here;
        let Some(t) = host.sent_mut().iter_mut().find(noted) else {
            return;
        };
        (t.unread, t.text.edit) = (true, text.edit.clone());
        host.keep(Keep::State);
        self.read_what_was_there(host, channel);
    }

    /// Reads those of `channel` that are still to be compared.
    pub(super) fn read_what_was_there(&self, host: &mut MessagesHost<'_>, channel: Id) {
        let here = host.here();
        let unread = host.sent().iter();
        let unread = unread.filter(|t| t.unread && t.channel == channel && t.stay() == here);
        let ids: Vec<u64> = unread.map(|t| t.id).collect();
        if !ids.is_empty() {
            host.channels_mut()
                .entry(channel)
                .or_default()
                .late
                .extend(ids);
            host.ask_late(channel);
        }
    }

    /// `o`, stored as `m`, may be one of those: what it lacks is lost.
    pub(super) fn is_what_was_there(
        &self,
        host: &mut MessagesHost<'_>,
        m: &pb::StoredMessage,
        o: &Opened,
    ) {
        if o.identity != host.identity() {
            return;
        }
        let here = host.here();
        let Ok(nonce) = <[u8; 16]>::try_from(o.nonce.as_slice()) else {
            return;
        };
        let is_it = |t: &SentText| {
            t.unread && (t.channel, t.id, t.text.send_id) == (m.channel, m.id, nonce)
        };
        let Some(at) = { host.sent().iter() }.position(|t| is_it(t) && t.stay() == here) else {
            return;
        };
        host.keep(Keep::State);
        host.sent_mut()[at].unread = false;
        let edit = host.sent_mut()[at].text.edit.take();
        if names(&host.sent()[at].text.content).is_some() {
            if target(&o.content) != target(&host.sent()[at].text.content)
                && let Some(t) = host.sent_mut().remove(at)
            {
                host.change_was_lost(m.channel, &t.text);
            }
            return;
        }
        if says_the_same(&o.content, &host.sent()[at].text.content) {
            return;
        }
        let Some(words) = words_of(&o.content) else {
            return;
        };
        // One heard since stands, and says so.
        if host.sent()[at].text.edited_in != 0 {
            return;
        }
        host.sent_mut()[at].text.says(&words);
        // One made with another device is that one's to tell of.
        let Some(edit) = edit else {
            return;
        };
        let edit = pb::Edit {
            target: m.id,
            ..*edit
        };
        let kind = Some(pb::content::Kind::Edit(edit));
        let (thread, lasting, queued_at) = {
            let t = &host.sent()[at].text;
            (t.thread, t.lasting, t.queued_at)
        };
        let mut lost = Queued::placed(pb::Content { kind }, thread);
        lost.lasting = crate::Lasting {
            since: m.server_time,
            ..lasting
        };
        lost.queued_at = queued_at;
        let itself = (message_ref(&o.identity, &o.nonce), String::new());
        let later = |t: &SentText| {
            t.channel == m.channel
                && t.stay() == here
                && names(&t.text.content).as_ref() == Some(&itself)
        };
        if !host.sent().iter().any(later) {
            host.change_was_lost(m.channel, &lost);
        }
    }
}
