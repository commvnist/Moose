//! A change to the community on its way as the connection dropped: whether
//! it was made shows only in the log.
//!
//! Once the log is whole again it is there, and done; or nothing came in
//! its place, and the same entry goes again, which the server takes once
//! however often it comes; or others' entries took its place, and it is
//! signed anew on top of them, where none of them touched what it changes
//! and little time went by. Otherwise the person is told that it wasn't
//! made ([`Event::ChangeLost`]) and decides again.

use moose_core::community::sign_entry;
use moose_proto::v1::{self as pb, Signed, community_entry::Change, set_overwrite};

use crate::{Engine, Event, Keep, Pending, change_refused, decode_entry, open_change};

/// How long after it was made a change still goes without asking: servers
/// take an entry for five minutes, by their clock.
const STILL_MEANT_SECONDS: u64 = 4 * 60;

/// An entry sent and not answered.
#[derive(Clone, Debug)]
pub(crate) struct Unanswered {
    entry: Signed,
    /// What it changes, as the person made it.
    change: Change,
    /// It went again already, and was refused.
    again: bool,
}

/// What a change is about. Two changes with none in common don't meddle
/// with each other.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Thing {
    Community,
    Member(Vec<u8>),
    Channel(u64),
    Category(u64),
    Role(u64),
    /// The order of the roles.
    Roles,
    Invite(Vec<u8>),
    Webhook(u64),
    Message(u64, Vec<u8>),
}

/// What `change` by `author` is about; `None`: anything.
fn things(change: &Change, author: &[u8]) -> Option<Vec<Thing>> {
    use Thing::*;
    let member = |m: &[u8]| Member(m.to_vec());
    Some(match change {
        Change::SetCommunity(_) => vec![Community],
        Change::CreateCategory(_) => vec![],
        Change::EditCategory(c) => vec![Category(c.category)],
        Change::DeleteCategory(c) => vec![Category(c.category)],
        Change::CreateChannel(c) => vec![Category(c.category)],
        Change::EditChannel(c) => {
            let into = c.category.map(Category);
            into.into_iter().chain([Channel(c.channel)]).collect()
        }
        Change::DeleteChannel(c) => vec![Channel(c.channel)],
        Change::CreateRole(_) => vec![Roles],
        Change::EditRole(r) => vec![Role(r.role)],
        Change::DeleteRole(r) => vec![Role(r.role), Roles],
        Change::MoveRole(r) => vec![Role(r.role), Roles],
        Change::SetMemberRoles(s) => {
            let roles = s.roles.iter().copied().map(Role);
            roles.chain([member(&s.member)]).collect()
        }
        Change::SetOverwrite(o) => {
            use set_overwrite::{Subject, Target};
            let target = match o.target.as_ref()? {
                Target::Channel(c) => Channel(*c),
                Target::Category(c) => Category(*c),
            };
            let subject = match o.subject.as_ref()? {
                Subject::Role(r) => Role(*r),
                Subject::Member(m) => member(m),
            };
            vec![target, subject]
        }
        Change::CreateInvite(i) => vec![Invite(i.code_hash.clone())],
        Change::RevokeInvite(i) => vec![Invite(i.code_hash.clone())],
        Change::Join(_) | Change::Leave(_) => vec![member(author)],
        // Their devices, which nobody else's change is about.
        Change::UpdateIdentity(_) => vec![],
        Change::Kick(k) => vec![member(&k.member)],
        Change::Ban(b) => vec![member(&b.member)],
        Change::Unban(u) => vec![member(&u.member)],
        Change::Timeout(t) => vec![member(&t.member)],
        Change::SetNickname(n) => vec![member(&n.member)],
        Change::DeleteMessage(d) => vec![Message(d.channel, d.message_id.clone())],
        Change::EditBot(b) => vec![member(&b.bot)],
        Change::RemoveBot(b) => vec![member(&b.bot)],
        Change::CreateWebhook(w) => vec![Channel(w.channel)],
        Change::RotateWebhook(w) => vec![Webhook(w.webhook)],
        Change::DeleteWebhook(w) => vec![Webhook(w.webhook)],
        Change::Found(_)
        | Change::RotateIdentity(_)
        | Change::ChangeRecovery(_)
        | Change::HubMove(_)
        | Change::ReplicaSet(_)
        | Change::LostBranch(_)
        | Change::TakeOver(_)
        | Change::AddBot(_) => return None,
    })
}

/// `change`, as a sentence names it.
fn named(change: &Change) -> &'static str {
    match change {
        Change::SetCommunity(_) => "your change to the settings",
        Change::CreateCategory(_) => "the new category",
        Change::EditCategory(_) => "your change to a category",
        Change::DeleteCategory(_) => "the deletion of a category",
        Change::CreateChannel(_) => "the new channel",
        Change::EditChannel(_) => "your change to a channel",
        Change::DeleteChannel(_) => "the deletion of a channel",
        Change::CreateRole(_) => "the new role",
        Change::EditRole(_) | Change::MoveRole(_) => "your change to a role",
        Change::DeleteRole(_) => "the deletion of a role",
        Change::SetMemberRoles(_) => "your change to a member's roles",
        Change::SetOverwrite(_) => "your change to who may do what",
        Change::CreateInvite(_) => "the new invite",
        Change::RevokeInvite(_) => "the end of an invite",
        Change::Kick(_) => "the removal of a member",
        Change::Ban(_) => "a ban",
        Change::Unban(_) => "the end of a ban",
        Change::Timeout(_) => "your change to a member's timeout",
        Change::SetNickname(_) => "a nickname",
        Change::DeleteMessage(_) => "the deletion of a message",
        _ => "your last change",
    }
}

impl Engine {
    /// The change sent and not answered, where a person made it: what this
    /// device does by itself it does again where the log lacks it, and
    /// joining, leaving and a conversation's invites are the app's to repeat.
    pub(crate) fn unanswered(&self) -> Option<Unanswered> {
        if let Some(waiting) = &self.unanswered {
            return Some(waiting.clone());
        }
        let queued = self.queue.iter().map(|(_, pending, _)| pending);
        let sent = self.requests.values().map(|(pending, _)| pending);
        let entry = queued.chain(sent).find_map(|pending| match pending {
            Pending::Submit(entry) => Some(entry),
            _ => None,
        })?;
        let change = self.submitted.as_ref().filter(|_| self.member)?;
        let conversation = self.community.as_ref()?.is_conversation();
        let by_itself = self.renews_names_key(change)
            || match change {
                Change::Found(_)
                | Change::Join(_)
                | Change::Leave(_)
                | Change::RotateIdentity(_)
                | Change::UpdateIdentity(_)
                | Change::LostBranch(_) => true,
                Change::CreateInvite(_) => conversation,
                // A community's first names key.
                Change::SetCommunity(s) => s.names_key_id.is_some(),
                _ => false,
            };
        (!by_itself).then(|| Unanswered {
            entry: entry.clone(),
            change: change.clone(),
            again: self.sent_again,
        })
    }

    /// The server found something else in the place of the entry sent
    /// again: the log says what.
    pub(crate) fn unanswered_refused(&mut self, entry: &Signed, change: Change) {
        self.unanswered = Some(Unanswered {
            entry: entry.clone(),
            change,
            again: true,
        });
        self.fetch_entries();
    }

    /// Settles what is unanswered, the log being whole.
    pub(crate) fn settle_unanswered(&mut self) {
        if !self.signed_in || self.fetching_entries || self.submitting || self.is_reading() {
            return;
        }
        let Some(Unanswered {
            entry,
            change,
            again,
        }) = self.unanswered.take()
        else {
            return;
        };
        let (Some(c), Some(sent)) = (&self.community, decode_entry(&entry)) else {
            return;
        };
        let place = usize::try_from(sent.sequence).unwrap_or(usize::MAX);
        if self.log.get(place) == Some(&entry) {
            return self.named_names_key(&entry, Some(&change));
        }
        let soon = self.now.abs_diff(sent.created_at) <= STILL_MEANT_SECONDS;
        let next = sent.sequence == c.head_sequence + 1 && sent.previous_hash == c.head_hash;
        if next && soon && !again {
            self.submit(entry, String::new());
            self.submitted = Some(change);
            self.sent_again = true;
            return;
        }
        let since = self.log.get(place..).unwrap_or_default();
        let mine = things(&change, &sent.author);
        let meddled = since.iter().any(|other| {
            let theirs = decode_entry(other).and_then(|e| things(e.change.as_ref()?, &e.author));
            match (&mine, &theirs) {
                (Some(mine), Some(theirs)) => mine.iter().any(|t| theirs.contains(t)),
                _ => true,
            }
        });
        let why = if meddled {
            " Someone has changed the same thing since.".into()
        } else if !soon || next {
            String::new()
        } else {
            let anew = sign_entry(
                &self.keys.identity,
                c.head_sequence + 1,
                Some(c.head_hash),
                self.now,
                change.clone(),
            );
            let mut c = c.clone();
            let taken = c.check_new(&anew).and_then(|()| c.apply(&anew).map(|_| ()));
            match taken {
                Ok(()) => return self.changes.push_front(change),
                Err(e) => format!(" {}", change_refused(&e)),
            }
        };
        if let Change::HubMove(_) = change {
            return self.events.push(Event::MoveRefused {
                message: "The connection dropped before the move began. Try again.".into(),
                again: true,
            });
        }
        let what = named(&change);
        let message = format!(
            "The connection dropped before {what} was saved, so it wasn't made.{why} Check how things are now, then try again."
        );
        self.keep(Keep::Soon);
        self.events.push(Event::ChangeLost { message });
    }

    pub(crate) fn unanswered_saved(&self) -> Option<pb::UnansweredChange> {
        let waiting = self.unanswered()?;
        Some(pb::UnansweredChange {
            entry: Some(waiting.entry),
            change: Some(pb::CommunityEntry {
                change: Some(waiting.change),
                ..Default::default()
            }),
            again: waiting.again,
        })
    }

    pub(crate) fn unanswered_restored(saved: Option<pb::UnansweredChange>) -> Option<Unanswered> {
        let saved = saved?;
        let entry = saved.entry?;
        open_change(&entry)?;
        Some(Unanswered {
            entry,
            change: saved.change?.change?,
            again: saved.again,
        })
    }
}

#[cfg(test)]
mod tests {
    use moose_core::keys::SigningKey;

    use super::*;
    use crate::Request;
    use crate::names_keys::Read;

    /// A change made here, and gone out as the connection dropped.
    fn on_its_way(change: Change) -> (Read, Signed) {
        let mut r = Read::owned();
        r.requests();
        let now = r.e.now_ms;
        assert!(r.e.change(change, now));
        let sent = submitted(&mut r).expect("it went out");
        r.e.disconnected();
        assert_eq!(r.e.changes_waiting(), 1);
        (r, sent)
    }

    fn submitted(r: &mut Read) -> Option<Signed> {
        r.requests().into_iter().find_map(|(_, q)| match q {
            Request::SubmitEntry(s) => s.entry,
            _ => None,
        })
    }

    /// Signed in again, with the whole log: what goes out, and what the
    /// person is told.
    fn back(r: &mut Read) -> (Option<Signed>, Option<String>) {
        r.e.signed_in = true;
        r.e.fetching_entries = false;
        r.e.caught_up();
        r.e.pump();
        let told = r.e.events.iter().find_map(|e| match e {
            Event::ChangeLost { message } => Some(message.clone()),
            _ => None,
        });
        (submitted(r), told)
    }

    fn slow(channel: u64, seconds: u32) -> Change {
        Change::EditChannel(pb::EditChannel {
            channel,
            slowmode_seconds: Some(seconds),
            ..Default::default()
        })
    }

    #[test]
    fn a_change_goes_again_as_it_was_for_a_few_minutes() {
        let channel = Read::owned().channel;
        for (minutes, goes) in [(1, true), (5, false)] {
            let (mut r, sent) = on_its_way(slow(channel, 5));
            r.e.set_time(r.e.now_ms + minutes * 60_000);
            let (again, told) = back(&mut r);
            assert_eq!(again, goes.then_some(sent));
            assert_eq!(told.is_some(), !goes, "after {minutes} minutes");
            assert_eq!(r.e.changes_waiting(), usize::from(goes));
        }
    }

    #[test]
    fn a_change_that_landed_as_it_went_again_is_made_once() {
        let channel = Read::owned().channel;
        let (mut r, sent) = on_its_way(slow(channel, 5));
        assert_eq!(back(&mut r), (Some(sent.clone()), None));
        // The server took the first try, and another's entry after it.
        r.e.submitting = false;
        let change = r.e.submitted.take().unwrap();
        r.e.requests.clear();
        r.e.unanswered_refused(&sent, change);
        r.e.take_entry(&sent);
        assert_eq!(back(&mut r), (None, None));
        assert_eq!(r.e.changes_waiting(), 0);
    }

    #[test]
    fn a_change_is_signed_anew_only_where_nobody_touched_the_same() {
        let member = SigningKey::generate();
        let kick = Change::Kick(pb::Kick {
            member: member.public().to_vec(),
            ..Default::default()
        });
        let channel = Read::owned().channel;
        for (mine, theirs, made) in [
            (slow(channel, 5), slow(channel, 9), false),
            (slow(channel, 5), kick, true),
        ] {
            let mut r = Read::owned();
            r.admit(&member);
            r.requests();
            let now = r.e.now_ms;
            assert!(r.e.change(mine.clone(), now));
            let sent = submitted(&mut r).expect("it went out");
            r.e.disconnected();
            let owner = r.owner_key();
            r.write(&owner, theirs, None);
            let (again, told) = back(&mut r);
            assert_eq!(again.is_some(), made, "{mine:?}");
            assert_ne!(again.as_ref(), Some(&sent));
            assert_eq!(told.is_some(), !made, "{mine:?}");
        }
    }

    #[test]
    fn what_was_on_its_way_outlasts_the_app() {
        let channel = Read::owned().channel;
        let mut r = Read::owned();
        r.requests();
        let now = r.e.now_ms;
        assert!(r.e.change(slow(channel, 5), now));
        let sent = submitted(&mut r).expect("it went out");
        let e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        let mut closed = r.beside(e);
        closed.e.set_time(now);
        assert_eq!(back(&mut closed), (Some(sent), None));
    }
}
