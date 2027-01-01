//! Asking for what the server keeps of a channel: its newest messages and
//! further back, a thread, a forum's posts, messages by id, and those that
//! came late.

use moose_proto::v1::{self as pb, client_frame::Request};

use super::Messages;
use crate::out::Out;
use crate::{BACK_PAGE, Back, HISTORY_PAGE, Id, MAX_PINS, Pending};

impl Messages {
    /// Asks for a page of the thread message `root` of `channel` roots,
    /// before message `before` (0: the newest).
    pub(crate) fn load_thread(&mut self, channel: Id, root: u64, before: u64, out: &mut Out) {
        self.ask_older_deletions(channel, root, out);
        out.ask(
            Pending::Thread {
                channel,
                root,
                before,
            },
            Request::GetHistory(pb::GetHistory {
                channel,
                thread: root,
                before,
                limit: BACK_PAGE,
                deleted_roots: true,
                ..Default::default()
            }),
        );
    }

    /// Fetches messages `ids` of `channel` once more, which the app lost
    /// since they were shown.
    pub(crate) fn load_again(&mut self, channel: Id, ids: Vec<u64>, out: &mut Out) {
        if let Some(ch) = self.channels.get_mut(&channel) {
            for id in &ids {
                ch.seen.remove(id);
            }
        }
        for ids in ids.chunks(MAX_PINS) {
            self.load_messages(channel, ids.to_vec(), out);
        }
    }

    /// Fetches messages of `channel` by id, at most [`MAX_PINS`].
    pub(crate) fn load_messages(&mut self, channel: Id, ids: Vec<u64>, out: &mut Out) {
        let ids: Vec<u64> = ids.into_iter().take(MAX_PINS).collect();
        let Some(&oldest) = ids.iter().min() else {
            return;
        };
        self.ask_older_deletions(channel, oldest, out);
        out.ask(
            Pending::History {
                channel,
                back: None,
            },
            Request::GetHistory(pb::GetHistory {
                channel,
                ids,
                deleted_roots: true,
                ..Default::default()
            }),
        );
    }

    /// Whether `channel`'s newest messages were read since this connection let
    /// this device in.
    pub(crate) fn has_newest(&self, channel: Id) -> bool {
        let channel = self.channels.get(&channel);
        channel.is_some_and(|c| c.ready && c.newest_read)
    }

    /// Reads the messages of `channel` that came late from the server's
    /// history, each once and as many together as it gives.
    pub(crate) fn ask_late(&mut self, channel: Id, out: &mut Out) {
        let Some(ch) = self.channels.get_mut(&channel) else {
            return;
        };
        let mut late = std::mem::take(&mut ch.late);
        if late.is_empty() {
            return;
        }
        for (pending, request) in out.requests.outstanding_requests() {
            // What only settles a failover shows nobody a message.
            if let Request::GetHistory(h) = request
                && h.channel == channel
                && !matches!(pending, Pending::Numbers { .. })
            {
                h.ids.iter().for_each(|id| {
                    late.remove(id);
                });
            }
        }
        for ids in late.into_iter().collect::<Vec<_>>().chunks(MAX_PINS) {
            self.load_messages(channel, ids.to_vec(), out);
        }
    }
}

/// Asks for a page of the posts of forum `channel` last answered before
/// message `before` (0: the first).
pub(crate) fn load_posts(out: &mut Out, channel: Id, before: u64) {
    out.ask(
        Pending::Posts { channel, before },
        Request::GetHistory(pb::GetHistory {
            channel,
            before,
            limit: HISTORY_PAGE,
            deleted_roots: true,
            by_activity: true,
            ..Default::default()
        }),
    );
}

/// Asks for the rows a page without them left out.
pub(crate) fn ask_control_rows(out: &mut Out, channel: Id) {
    out.ask(
        Pending::ControlRows { channel },
        Request::GetHistory(pb::GetHistory {
            channel,
            limit: BACK_PAGE,
            control: pb::ControlRows::Only.into(),
            ..Default::default()
        }),
    );
}

/// Asks for a page on the way back from `channel`'s newest message.
pub(crate) fn ask_back(out: &mut Out, channel: Id, before: u64, limit: u32, back: Back) {
    out.ask(
        Pending::History {
            channel,
            back: Some(back),
        },
        Request::GetHistory(pb::GetHistory {
            channel,
            before,
            limit,
            deleted_roots: true,
            control: pb::ControlRows::Without.into(),
            ..Default::default()
        }),
    );
}
