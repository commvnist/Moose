//! Edits, reactions and votes one person makes on several devices.
//!
//! What a server took last stands. One that takes over may lack the newest,
//! and no clock tells a device whether its own came after another's. So none
//! goes again by itself after a failover: whoever made one that was lost is
//! told, with the words of an edit, and makes it again if it should stand. A
//! device lets go of its own once it hears a later one of the same message:
//! that one's device tells of that, should it be lost.

use moose_core::keys::PublicKey;
use moose_e2ee::encryption::{Opened, message_ref};
use moose_proto::v1::{self as pb, Stay};

use super::Messages;
use crate::out::Out;
use crate::{Id, Keep, Queued, SentText};

/// Stands for the emoji of a vote, so that it counts as a reaction does and
/// never as an edit. No emoji is like it.
pub(crate) const VOTE: &str = "\u{1}vote";

/// The message an edit or reaction is of, by its ref, and the emoji.
pub(crate) type Named = ([u8; 16], String);

/// The message an edit, reaction or vote is of, by its ref, and the emoji.
pub(crate) fn names(content: &pb::Content) -> Option<Named> {
    let (of, emoji) = match content.kind.as_ref()? {
        pb::content::Kind::Edit(e) if !e.deleted => (&e.target_ref, String::new()),
        pb::content::Kind::Reaction(r) => (&r.target_ref, r.emoji.clone()),
        pb::content::Kind::PollVote(v) => (&v.target_ref, VOTE.into()),
        _ => return None,
    };
    Some((of.as_slice().try_into().ok()?, emoji))
}

/// The number of the message an edit or reaction is of.
pub(crate) fn target(content: &pb::Content) -> Option<u64> {
    match &content.kind {
        Some(pb::content::Kind::Edit(e)) => Some(e.target),
        Some(pb::content::Kind::Reaction(r)) => Some(r.target),
        Some(pb::content::Kind::PollVote(v)) => Some(v.target),
        _ => None,
    }
}

/// Whether two changes, or a text and an edit of it, say the same of a
/// message, whatever number they give it.
pub(crate) fn says_the_same(one: &pb::Content, other: &pb::Content) -> bool {
    let words = |content: &pb::Content| match &content.kind {
        Some(pb::content::Kind::Text(t)) => Some((
            t.title.clone(),
            t.tags.clone(),
            t.body.clone(),
            t.emoji.clone(),
            t.library_version.as_ref().map(state_of),
        )),
        Some(pb::content::Kind::Edit(e)) => Some((
            e.title.clone(),
            e.tags.as_ref().map(|t| t.ids.clone()).unwrap_or_default(),
            e.body.clone(),
            e.emoji.clone(),
            e.library.clone(),
        )),
        _ => None,
    };
    match (&one.kind, &other.kind) {
        (Some(pb::content::Kind::Reaction(a)), Some(pb::content::Kind::Reaction(b))) => {
            (a.remove, &a.emoji) == (b.remove, &b.emoji)
        }
        (Some(pb::content::Kind::PollVote(a)), Some(pb::content::Kind::PollVote(b))) => {
            a.choices == b.choices
        }
        _ => words(one).is_some_and(|said| words(other) == Some(said)),
    }
}

/// What a version says of itself, as an edit says it.
fn state_of(version: &pb::LibraryVersion) -> pb::LibraryEdit {
    pb::LibraryEdit {
        pre_release: version.pre_release,
        withdrawn: version.withdrawn,
        reason: version.reason.clone(),
    }
}

/// The message `o`, stored as `m`, changes, where it is an edit or a reaction
/// of `me`, this member.
pub(crate) fn own_change(m: &pb::StoredMessage, o: &Opened, me: &PublicKey) -> Option<Named> {
    names(&o.content).filter(|_| o.identity == *me && m.id != 0)
}

/// Whether the hub's row of `text` may say other than `text` does, so that it
/// is to be compared.
pub(crate) fn is_compared(text: &Queued) -> bool {
    let edited = text.edit.is_some() || text.edited_in != 0;
    text.deletes.is_empty() && (edited || names(&text.content).is_some())
}

/// Whether the rows of texts still to be compared are to be fetched.
#[must_use]
pub(crate) enum Late {
    Nothing,
    /// The channel's late rows are to be asked for.
    Ask,
}

/// What comparing a row with what was sent found.
#[must_use]
pub(crate) enum Compared {
    Stands,
    /// What the row lacks is lost, and is to be told.
    Lost(Box<Queued>),
}

/// What the text `content` says, as an edit says it.
fn words_of(content: &pb::Content) -> Option<pb::Edit> {
    let Some(pb::content::Kind::Text(text)) = &content.kind else {
        return None;
    };
    Some(pb::Edit {
        title: text.title.clone(),
        // Also where there are none: taken back, it takes any off.
        tags: Some(pb::PostTags {
            ids: text.tags.clone(),
        }),
        body: text.body.clone(),
        emoji: text.emoji.clone(),
        previews: text.previews.clone(),
        library: text.library_version.as_ref().map(state_of),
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
            // An edit that names no title leaves the one there is.
            if !edit.title.is_empty() {
                text.title.clone_from(&edit.title);
            }
            // Likewise tags: one that names none of them takes them off.
            if let Some(tags) = &edit.tags {
                text.tags.clone_from(&tags.ids);
            }
            // What it says of a version, on a version alone.
            if let (Some(said), Some(version)) = (&edit.library, &mut text.library_version) {
                version.pre_release = said.pre_release;
                version.withdrawn = said.withdrawn;
                version.reason.clone_from(&said.reason);
            }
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
    /// `o`, stored as `m`, is a change of `named` by this member, from this
    /// device or another, in the stay `here`.
    pub(crate) fn own_change_heard(
        &mut self,
        m: &pb::StoredMessage,
        o: &Opened,
        named: &Named,
        here: &Stay,
        out: &mut Out,
    ) {
        let there = |t: &SentText| t.channel == m.channel && t.stay() == *here;
        let known = self.sent.len();
        self.sent.retain(|t| {
            !(there(t) && t.id < m.id && names(&t.text.content).as_ref() == Some(named))
        });
        let mut changed = self.sent.len() < known;
        // A text that goes again says its newest words.
        if let Some(pb::content::Kind::Edit(edit)) = &o.content.kind {
            for t in self.sent.iter_mut().filter(|t| there(t)) {
                let edits = message_ref(&o.identity, &t.text.send_id) == named.0;
                if edits && m.id > t.text.edited_in {
                    t.takes(m.id, edit);
                    changed = true;
                }
            }
        }
        if changed {
            out.keep(Keep::Soon);
        }
    }

    /// The hub has `text`, one that [`is_compared`], as message `id` from an
    /// earlier try, whose answer never came. A failover may have come between:
    /// what was tried then may name a number that is another's here, or say
    /// the words of before an edit. The message shows it, and no server's word
    /// or clock.
    pub(crate) fn was_there(
        &mut self,
        channel: Id,
        id: u64,
        text: &Queued,
        here: &Stay,
        out: &mut Out,
    ) -> Late {
        let noted = |t: &&mut SentText| (t.channel, t.id) == (channel, id) && t.stay() == *here;
        let Some(t) = self.sent.iter_mut().find(noted) else {
            return Late::Nothing;
        };
        (t.unread, t.text.edit) = (true, text.edit.clone());
        out.keep(Keep::State);
        self.read_what_was_there(channel, here)
    }

    /// Notes those of `channel` that are still to be compared among the rows
    /// to be read late.
    pub(crate) fn read_what_was_there(&mut self, channel: Id, here: &Stay) -> Late {
        let unread = self.sent.iter();
        let unread = unread.filter(|t| t.unread && t.channel == channel && t.stay() == *here);
        let ids: Vec<u64> = unread.map(|t| t.id).collect();
        if ids.is_empty() {
            return Late::Nothing;
        }
        self.channels.entry(channel).or_default().late.extend(ids);
        Late::Ask
    }

    /// `o`, stored as `m` and written by this member, may be one of those:
    /// what it lacks is lost.
    pub(crate) fn is_what_was_there(
        &mut self,
        m: &pb::StoredMessage,
        o: &Opened,
        here: &Stay,
        out: &mut Out,
    ) -> Compared {
        let Ok(nonce) = <[u8; 16]>::try_from(o.nonce.as_slice()) else {
            return Compared::Stands;
        };
        let is_it = |t: &SentText| {
            t.unread && (t.channel, t.id, t.text.send_id) == (m.channel, m.id, nonce)
        };
        let Some(at) = { self.sent.iter() }.position(|t| is_it(t) && t.stay() == *here) else {
            return Compared::Stands;
        };
        out.keep(Keep::State);
        self.sent[at].unread = false;
        let edit = self.sent[at].text.edit.take();
        if names(&self.sent[at].text.content).is_some() {
            if target(&o.content) != target(&self.sent[at].text.content)
                && let Some(t) = self.sent.remove(at)
            {
                return Compared::Lost(Box::new(t.text));
            }
            return Compared::Stands;
        }
        if says_the_same(&o.content, &self.sent[at].text.content) {
            return Compared::Stands;
        }
        let Some(words) = words_of(&o.content) else {
            return Compared::Stands;
        };
        // One heard since stands, and says so.
        if self.sent[at].text.edited_in != 0 {
            return Compared::Stands;
        }
        self.sent[at].text.says(&words);
        // One made with another device is that one's to tell of.
        let Some(edit) = edit else {
            return Compared::Stands;
        };
        let edit = pb::Edit {
            target: m.id,
            ..*edit
        };
        let kind = Some(pb::content::Kind::Edit(edit));
        let (thread, lasting, queued_at) = {
            let t = &self.sent[at].text;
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
                && t.stay() == *here
                && names(&t.text.content).as_ref() == Some(&itself)
        };
        if self.sent.iter().any(later) {
            return Compared::Stands;
        }
        Compared::Lost(Box::new(lost))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is taken back after a failover keeps the title a post had then.
    #[test]
    fn a_texts_words_keep_the_title_an_edit_gave_it() {
        let mut post = Queued::text("body");
        if let Some(pb::content::Kind::Text(t)) = &mut post.content.kind {
            t.title = "First".into();
        }
        let first = words_of(&post.content).unwrap();
        assert_eq!(first.title, "First");
        let retitled = pb::Edit {
            title: "Second".into(),
            body: "body".into(),
            ..Default::default()
        };
        let edit = pb::Content {
            kind: Some(pb::content::Kind::Edit(retitled.clone())),
        };
        assert!(!says_the_same(&edit, &post.content));
        post.says(&retitled);
        assert!(says_the_same(&edit, &post.content));
        // One that names no title leaves it.
        post.says(&pb::Edit {
            body: "other".into(),
            ..Default::default()
        });
        assert_eq!(words_of(&post.content).unwrap().title, "Second");
    }

    /// A version keeps its notes, its mark and its withdrawal.
    #[test]
    fn a_versions_words_keep_what_an_edit_said_of_it() {
        let mut version = Queued::text("notes");
        if let Some(pb::content::Kind::Text(t)) = &mut version.content.kind {
            t.library_version = Some(pb::LibraryVersion::default());
        }
        let withdrawn = pb::Edit {
            library: Some(pb::LibraryEdit {
                pre_release: true,
                withdrawn: true,
                reason: "crashes".into(),
            }),
            ..Default::default()
        };
        let edit = pb::Content {
            kind: Some(pb::content::Kind::Edit(withdrawn.clone())),
        };
        assert!(!says_the_same(&edit, &version.content));
        version.says(&withdrawn);
        assert!(says_the_same(&edit, &version.content));
        let words = words_of(&version.content).unwrap();
        assert_eq!(words.library, withdrawn.library);
        // Notes that were cleared stay so.
        assert_eq!(words.body, "");
    }

    /// Tags go as the title does; only an edit that names them changes them.
    #[test]
    fn a_texts_words_keep_the_tags_an_edit_gave_it() {
        let mut post = Queued::text("body");
        let tagged = |tags| pb::Edit {
            body: "body".into(),
            tags,
            ..Default::default()
        };
        post.says(&tagged(Some(pb::PostTags { ids: vec![2, 7] })));
        let words = words_of(&post.content).unwrap();
        assert_eq!(words.tags, Some(pb::PostTags { ids: vec![2, 7] }));
        post.says(&tagged(None));
        assert_eq!(words_of(&post.content).unwrap().tags, words.tags);
        let none = tagged(Some(pb::PostTags { ids: Vec::new() }));
        let edit = pb::Content {
            kind: Some(pb::content::Kind::Edit(none.clone())),
        };
        assert!(!says_the_same(&edit, &post.content));
        post.says(&none);
        assert!(says_the_same(&edit, &post.content));
    }
}
