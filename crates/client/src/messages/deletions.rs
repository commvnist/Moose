//! Hearing of deletions: which a channel's messages this device keeps may
//! have missed, asked for so that none of them comes back.

use moose_proto::v1::{self as pb, client_frame::Request, community_entry::Change};

use super::Messages;
use crate::out::Out;
use crate::{DELETIONS_OVERLAP, DELETIONS_PAGE, DELETIONS_STUCK_PAGES, Id, Keep, Pending};

/// A page of deletions, before it is read.
#[must_use]
pub(crate) struct DeletionsPage {
    /// Its newest message.
    last: Option<u64>,
    /// More may follow.
    full: bool,
}

/// Whether those asked for have all come.
#[must_use]
pub(crate) enum Answered {
    /// The last of them came: what waited for them goes.
    All,
    /// Nothing more follows from this page.
    NotThis,
}

/// Whether the deletions that came last were waited for.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Waited {
    ForThem,
    No,
}

/// The message a moderator's `change` deletes, by channel and number.
pub(crate) fn deleted_by(change: &Change) -> Option<(Id, u64)> {
    let Change::DeleteMessage(d) = change else {
        return None;
    };
    let id = <[u8; 8]>::try_from(d.message_id.as_slice()).ok()?;
    Some((d.channel, u64::from_be_bytes(id)))
}

/// Looks at `page`, the deletions after message `after`, which isn't read
/// yet.
pub(crate) fn deletions_page(page: &mut Vec<pb::StoredMessage>, after: u64) -> DeletionsPage {
    // Only those were asked for, whatever the server adds.
    page.retain(|m| m.deletion);
    let last = page.iter().map(|m| m.id).max();
    // Not after one that brings nothing past `after`: a server that
    // gives the same page again would be asked without end.
    let full = page.len() >= DELETIONS_PAGE as usize && last > Some(after);
    DeletionsPage { last, full }
}

impl Messages {
    /// `page` of the deletions in `channel` after message `after` was read,
    /// some of it `unopened`: asks for the next after a full one that went
    /// further, and notes up to where they are heard.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn deletions_read(
        &mut self,
        channel: Id,
        page: DeletionsPage,
        after: u64,
        stuck: u8,
        from: Option<u64>,
        unopened: bool,
        out: &mut Out,
    ) -> Answered {
        let DeletionsPage { last, full } = page;
        let asked_stuck = stuck;
        let stuck = match stuck {
            0 => u8::from(unopened),
            DELETIONS_STUCK_PAGES => 0,
            pages => pages + 1,
        };
        let ch = self.channels.entry(channel).or_default();
        if let Some(from) = from {
            match last {
                Some(last) if full && last < ch.deletions_from => {
                    ask_deletions_after(out, channel, last, stuck, Some(from));
                }
                _ if stuck == 0 => {
                    ch.deletions_from = ch.deletions_from.min(from);
                    out.keep(Keep::Soon);
                }
                // Asked for again when an older message next is.
                _ => {}
            }
            return Answered::NotThis;
        }
        // Asked for before this device had to hear older ones again
        // (`hear_deletions_again`), whose answers are still to come and
        // give these too. One read past what doesn't open is ahead as well.
        if asked_stuck == 0 && ch.heard_deletions.is_some_and(|heard| after > heard) {
            return Answered::NotThis;
        }
        if stuck == 0 {
            ch.heard_deletions = ch.heard_deletions.max(last);
            if last.is_some() {
                out.keep(Keep::Soon);
            }
        }
        match last {
            Some(last) if full => {
                ask_deletions_after(out, channel, last, stuck, None);
                Answered::NotThis
            }
            _ => {
                ch.deletions_caught_up = stuck == 0;
                Answered::All
            }
        }
    }

    /// No more deletions are to come of those asked for in `channel`.
    pub(crate) fn no_more_deletions(&mut self, channel: Id) -> Waited {
        let ch = self.channels.entry(channel).or_default();
        if std::mem::take(&mut ch.asking_deletions) {
            Waited::ForThem
        } else {
            Waited::No
        }
    }

    /// Asks for the deletions in `channel`, in any thread, since the last
    /// this device heard of: what it keeps of older messages, or of a
    /// thread it hasn't opened, is deleted too.
    pub(crate) fn ask_deletions(&mut self, channel: Id, out: &mut Out) {
        let ch = self.channels.entry(channel).or_default();
        ch.deletions_caught_up = false;
        if self.deletions_missed {
            ch.heard_deletions.get_or_insert(0);
        }
        if let Some(heard) = ch.heard_deletions {
            ch.asking_deletions = true;
            let after = heard.saturating_sub(DELETIONS_OVERLAP);
            ask_deletions_after(out, channel, after, 0, None);
        }
    }

    /// Has every deletion in `channel` after message `after` heard once more,
    /// now or as the server next lets this device in.
    pub(crate) fn hear_deletions_again(&mut self, channel: Id, after: u64, out: &mut Out) {
        let ch = self.channels.entry(channel).or_default();
        ch.deletions_from = match ch.heard_deletions {
            Some(_) => ch.deletions_from.min(after),
            None => after,
        };
        ch.heard_deletions = Some(ch.heard_deletions.map_or(after, |heard| heard.min(after)));
        ch.deletions_caught_up = false;
        let ready = ch.ready;
        out.keep(Keep::Soon);
        if ready {
            self.ask_deletions(channel, out);
        }
    }

    /// Asks for the deletions after message `id` of `channel`, about to be
    /// fetched, that this device never heard of: it has read the newest
    /// messages only, and the server may still hold one deleted since.
    pub(crate) fn ask_older_deletions(&mut self, channel: Id, id: u64, out: &mut Out) {
        let ch = self.channels.entry(channel).or_default();
        if ch.heard_deletions.is_none() && self.deletions_missed {
            // It keeps messages from before `id`, so it asks for them all.
            self.ask_deletions(channel, out);
        } else if ch.heard_deletions.is_none() {
            ch.heard_deletions = Some(id);
            ch.deletions_from = id;
            self.ask_deletions(channel, out);
        } else if id < ch.deletions_from {
            ask_deletions_after(out, channel, id, 0, Some(id));
        }
    }
}

/// Asks for a page of deletions in `channel` after message `after`.
fn ask_deletions_after(out: &mut Out, channel: Id, after: u64, stuck: u8, from: Option<u64>) {
    out.ask(
        Pending::Deletions {
            channel,
            after,
            stuck,
            from,
        },
        Request::GetHistory(pb::GetHistory {
            channel,
            after,
            deletions: true,
            limit: DELETIONS_PAGE,
            ..Default::default()
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The questions for deletions that wait: after which message, and
    /// from which older one.
    fn asked(out: &mut Out) -> Vec<(u64, Option<u64>)> {
        let queued = out.requests.take_queued_requests().into_iter();
        queued
            .filter_map(|(_, pending, _)| match pending {
                Pending::Deletions { after, from, .. } => Some((after, from)),
                _ => None,
            })
            .collect()
    }

    fn heard(messages: &Messages) -> (Option<u64>, u64, bool) {
        let ch = &messages.channels[&1];
        (
            ch.heard_deletions,
            ch.deletions_from,
            ch.deletions_caught_up,
        )
    }

    fn page(id: u64, after: u64) -> DeletionsPage {
        let mut page = vec![pb::StoredMessage {
            id,
            deletion: true,
            ..Default::default()
        }];
        deletions_page(&mut page, after)
    }

    /// Nothing is noted as heard that wasn't: not past what doesn't open,
    /// and not by an answer to what was asked before older ones had to be
    /// heard again.
    #[test]
    fn deletions_are_noted_as_heard_only_where_they_were() {
        let (mut messages, mut out) = (Messages::default(), Out::default());
        messages.ask_older_deletions(1, 9_000, &mut out);
        assert_eq!(asked(&mut out), [(8_000, None)]);
        assert!(messages.asking_deletions(1));
        messages.ask_older_deletions(1, 5_000, &mut out);
        assert_eq!(asked(&mut out), [(5_000, Some(5_000))]);
        messages.ask_older_deletions(1, 9_500, &mut out);
        assert_eq!(asked(&mut out), []);

        // One that doesn't open: it is asked for again.
        let read = page(6_000, 5_000);
        let answered = messages.deletions_read(1, read, 5_000, 0, Some(5_000), true, &mut out);
        assert!(matches!(answered, Answered::NotThis));
        assert_eq!(heard(&messages), (Some(9_000), 9_000, false));

        messages.hear_deletions_again(1, 2_000, &mut out);
        assert_eq!(asked(&mut out), []);
        assert_eq!(heard(&messages), (Some(2_000), 2_000, false));
        let read = page(9_900, 8_000);
        let answered = messages.deletions_read(1, read, 8_000, 0, None, false, &mut out);
        assert!(matches!(answered, Answered::NotThis));
        assert_eq!(heard(&messages), (Some(2_000), 2_000, false));

        messages.ask_deletions(1, &mut out);
        assert_eq!(asked(&mut out), [(1_000, None)]);
        let read = page(9_900, 1_000);
        let answered = messages.deletions_read(1, read, 1_000, 0, None, false, &mut out);
        assert!(matches!(answered, Answered::All));
        assert_eq!(heard(&messages), (Some(9_900), 2_000, true));
        assert!(messages.no_more_deletions(1) == Waited::ForThem);
        assert!(messages.no_more_deletions(1) == Waited::No);
    }
}
