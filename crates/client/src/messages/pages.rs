//! Asking for what the server keeps of a channel: its newest messages and
//! further back, a thread, a forum's posts, messages by id, and those that
//! came late.

use moose_proto::v1::{self as pb, client_frame::Request};

use super::{Messages, pins};
use crate::out::Out;
use crate::{
    BACK_PAGE, BACK_PAGES, Back, Event, HEADLINE_ROOTS, HISTORY_PAGE, Id, Keep, MAX_PINS, PIN_PAGE,
    PIN_PAGES, PageRead, Pending, PostRead,
};

/// What a page of a thread says of itself, found before it is read, as
/// reading it changes what was seen.
#[must_use]
pub(crate) struct ThreadPage {
    pub(crate) ids: Vec<u64>,
    /// Those of them that were shown before this page came.
    pub(crate) had: Vec<u64>,
    /// Before which message the next page is (0: there is none).
    pub(crate) next: u64,
}

/// What a page of a forum's posts says.
#[must_use]
pub(crate) struct PostsPage {
    pub(crate) posts: Vec<PostRead>,
    /// Its oldest message, whose deletions and those after it are to be
    /// heard.
    pub(crate) oldest: Option<u64>,
    /// Before which message the next page is (0: there is none).
    pub(crate) next: u64,
}

/// A page on the way back from a channel's newest message, before it is
/// read.
#[must_use]
pub(crate) struct BackPage {
    back: Back,
    /// Only of these is it sure that they show nothing, whatever this device
    /// knows by now.
    empty: bool,
    full: bool,
    oldest: Option<u64>,
    newest: Option<u64>,
}

/// Where the way back from a channel's newest message stands.
#[must_use]
pub(crate) enum ReadBack {
    /// The next page further back is asked for.
    Further,
    /// The newest messages are read; `whole` where they are all there is.
    Newest { whole: bool },
}

/// A page of pin lists, before it is read.
#[must_use]
pub(crate) struct PinPage {
    full: bool,
    oldest: Option<u64>,
}

impl Messages {
    /// Looks at `messages`, a page of a thread of `channel` before message
    /// `before`, which isn't read yet.
    pub(crate) fn thread_page(
        &self,
        channel: Id,
        before: u64,
        messages: &[pb::StoredMessage],
    ) -> ThreadPage {
        let ids: Vec<u64> = messages.iter().map(|m| m.id).collect();
        let seen = self.channels.get(&channel).map(|ch| &ch.seen);
        let had = ids
            .iter()
            .copied()
            .filter(|id| seen.is_some_and(|seen| seen.contains(id)))
            .collect();
        // Not the same page again and again, whatever the server says.
        let next = match ids.iter().min() {
            Some(&oldest)
                if ids.len() >= BACK_PAGE as usize && (before == 0 || oldest < before) =>
            {
                oldest
            }
            _ => 0,
        };
        ThreadPage { ids, had, next }
    }

    /// A page of `channel` was read, whose newest message is `newest` and
    /// was stored last at `written`.
    pub(crate) fn page_taken(&mut self, channel: Id, newest: Option<u64>, written: Option<u64>) {
        // What this device reads from here on, it hears the deletion of.
        let ch = self.channels.entry(channel).or_default();
        ch.written_at = ch.written_at.max(written.unwrap_or(0));
        if ch.heard_deletions.is_none() {
            ch.heard_deletions = Some(newest.unwrap_or(0));
            ch.deletions_from = newest.unwrap_or(0);
            ch.deletions_caught_up = true;
        }
    }

    /// `page` of `channel` was read and shows `shown` messages: asks further
    /// back while what came shows less than a page, and notes where nothing
    /// shows, to go past that at once from then on.
    pub(crate) fn back_page_read(
        &mut self,
        channel: Id,
        page: BackPage,
        shown: usize,
        out: &mut Out,
    ) -> ReadBack {
        let BackPage {
            mut back,
            empty,
            full,
            oldest,
            newest,
        } = page;
        back.shown += shown;
        back.pages += 1;
        if let (Some(newest), Some(oldest)) = (newest, oldest) {
            back.empty = match back.empty {
                _ if shown > 0 || !empty => None,
                None => Some((newest.saturating_add(1), oldest)),
                Some((before, _)) => Some((before, oldest)),
            };
        }
        let mut next = oldest;
        let known = self.channels.entry(channel).or_default().empty;
        if let (Some(before), Some((top, end))) = (&mut next, known)
            && (end.saturating_add(1)..=top).contains(before)
        {
            back.empty = Some((back.empty.map_or(top, |(b, _)| b.max(top)), end));
            *before = end;
        }
        if let Some((before, oldest)) = back.empty
            && known.is_none_or(|(b, o)| before.saturating_sub(oldest) > b.saturating_sub(o))
        {
            self.channels.entry(channel).or_default().empty = back.empty;
            out.keep(Keep::Soon);
        }
        let short = back.shown < HISTORY_PAGE as usize && back.pages < BACK_PAGES;
        match next {
            Some(before) if full && short => {
                ask_back(out, channel, before, BACK_PAGE, back);
                ReadBack::Further
            }
            _ => {
                self.channels.entry(channel).or_default().newest_read = true;
                out.tell(Event::HistoryRead {
                    channel,
                    newest: back.newest,
                });
                ReadBack::Newest { whole: !full }
            }
        }
    }

    /// A page of `channel`'s pin lists, the `page`th back, was read, which
    /// did `read`: asks further back where none counted.
    pub(crate) fn pin_page_read(
        &mut self,
        channel: Id,
        page: u8,
        asked: PinPage,
        read: &PageRead,
        out: &mut Out,
    ) {
        let PinPage { full, oldest } = asked;
        if read.pins_counted || read.unopened {
            // Shown, or older than the list shown; or a list this
            // device can't open yet, read again once a keyring
            // opens it.
        } else if full
            && page < PIN_PAGES
            && let Some(before) = oldest
        {
            pins::ask_pins(out, channel, before, page + 1);
        } else {
            // Read back as far as lists are read, and none counts:
            // the channel pins nothing yet.
            let ch = self.channels.entry(channel).or_default();
            if ch.pins.is_none() {
                ch.pins = Some((0, Vec::new()));
                out.tell(Event::Pins {
                    channel,
                    pins: Vec::new(),
                    by: None,
                    id: 0,
                });
            }
        }
    }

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

    /// Asks for the headlines in the threads the messages `roots` of
    /// `channel` root, as many together as the server takes.
    pub(crate) fn load_headlines(&mut self, channel: Id, roots: Vec<u64>, out: &mut Out) {
        let Some(&oldest) = roots.iter().min() else {
            out.tell(Event::HeadlinesRead {
                channel,
                roots,
                whole: true,
            });
            return;
        };
        self.ask_older_deletions(channel, oldest, out);
        for roots in roots.chunks(HEADLINE_ROOTS) {
            ask_headlines(out, channel, roots.to_vec(), 0, 1);
        }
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

/// Looks at `page`, a page of a forum's posts before message `before`, which
/// isn't read yet.
pub(crate) fn posts_page(before: u64, newest: bool, page: &pb::Messages) -> PostsPage {
    let posts = page
        .messages
        .iter()
        .map(|m| PostRead {
            id: m.id,
            at: m.server_time.max(m.last_reply_at),
            replies: m.replies,
            last_reply_at: m.last_reply_at,
            last_reply: m.last_reply,
        })
        .collect();
    let oldest = page.messages.iter().map(|m| m.id).min();
    // A plain page says nothing of where to go on: before its oldest, until
    // one is empty.
    let next = if newest {
        oldest.unwrap_or(0)
    } else {
        page.next
    };
    // Not the same page again and again, whatever the server says.
    let next = if before == 0 || next < before {
        next
    } else {
        0
    };
    PostsPage {
        posts,
        oldest,
        next,
    }
}

/// Looks at `messages`, the next page on the way `back` from `channel`'s
/// newest message, which isn't read yet. Messages that show nothing (keys
/// told, keyrings asked for) are stored among the others and must not stand
/// for them: a server from 0.10 on leaves them out (`control_apart`), and
/// they are then asked for apart.
pub(crate) fn back_page(
    out: &mut Out,
    channel: Id,
    messages: &[pb::StoredMessage],
    control_apart: bool,
    mut back: Back,
) -> BackPage {
    let empty = messages.iter().all(|m| m.control || m.deletion);
    if control_apart && back.pages == 0 {
        ask_control_rows(out, channel);
    }
    let limit = if back.pages == 0 {
        HISTORY_PAGE
    } else {
        BACK_PAGE
    };
    let full = messages.len() >= limit as usize;
    let ids: Vec<u64> = messages.iter().map(|m| m.id).collect();
    let (oldest, newest) = (ids.iter().min().copied(), ids.iter().max().copied());
    back.newest = back.newest.max(newest);
    BackPage {
        back,
        empty,
        full,
        oldest,
        newest,
    }
}

/// Looks at `messages`, a page of pin lists, which isn't read yet.
pub(crate) fn pin_page(messages: &[pb::StoredMessage]) -> PinPage {
    PinPage {
        full: messages.len() >= PIN_PAGE as usize,
        oldest: messages.iter().map(|m| m.id).min(),
    }
}

/// Asks for a page of the posts of forum `channel` last answered before
/// message `before` (0: the first), or with `newest` of those sent before it:
/// a plain page of the messages outside threads.
pub(crate) fn load_posts(out: &mut Out, channel: Id, before: u64, newest: bool) {
    let mut history = pb::GetHistory {
        channel,
        before,
        limit: HISTORY_PAGE,
        deleted_roots: true,
        by_activity: !newest,
        ..Default::default()
    };
    // The rows that carry keys are read with the channel, and are no posts.
    if newest {
        history.set_control(pb::ControlRows::Without);
    }
    let pending = Pending::Posts {
        channel,
        before,
        newest,
    };
    out.ask(pending, Request::GetHistory(history));
}

/// Asks for the `page`th page of the headlines in the threads of `roots`,
/// those before message `before` (0: the newest).
pub(crate) fn ask_headlines(out: &mut Out, channel: Id, roots: Vec<u64>, before: u64, page: u8) {
    let request = Request::GetHistory(pb::GetHistory {
        channel,
        headlines_of: roots.clone(),
        before,
        limit: BACK_PAGE,
        ..Default::default()
    });
    let pending = Pending::Headlines {
        channel,
        roots,
        before,
        page,
    };
    out.ask(pending, request);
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
