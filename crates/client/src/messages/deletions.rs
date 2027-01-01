//! Hearing of deletions: which a channel's messages this device keeps may
//! have missed, asked for so that none of them comes back.

use moose_proto::v1::{self as pb, client_frame::Request};

use super::Messages;
use crate::out::Out;
use crate::{DELETIONS_OVERLAP, DELETIONS_PAGE, Id, Keep, Pending};

impl Messages {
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
pub(crate) fn ask_deletions_after(
    out: &mut Out,
    channel: Id,
    after: u64,
    stuck: u8,
    from: Option<u64>,
) {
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
