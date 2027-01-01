//! A channel's pin list: asked for, and taken in.

use moose_core::keys::PublicKey;
use moose_proto::v1::{self as pb, client_frame::Request};

use super::Messages;
use crate::layout::Seen;
use crate::out::Out;
use crate::{Event, Id, MAX_PINS, PIN_PAGE, Pending, Permissions, ThreadRef};

impl Messages {
    /// Takes in pin list `id` from `sender`: shown when its sender may
    /// manage messages in the channel by the log as replayed now, it is
    /// well formed, and it is newer than the list shown. True when it
    /// counted (shown, or older than the one shown).
    pub(crate) fn pins_seen(
        &mut self,
        seen: &Seen<'_>,
        out: &mut Out,
        channel: Id,
        id: u64,
        sender: PublicKey,
        list: &pb::PinList,
    ) -> bool {
        let may = seen.replay.community.as_ref().is_some_and(|c| {
            c.channel_permissions(&sender, channel, seen.now)
                .contains(Permissions::MANAGE_MESSAGES)
        });
        let pins: Option<Vec<ThreadRef>> = list
            .messages
            .iter()
            .map(|p| {
                Some(ThreadRef {
                    id: p.id,
                    hash: p.hash.as_slice().try_into().ok()?,
                })
            })
            .collect();
        let (true, Some(pins)) = (may && list.messages.len() <= MAX_PINS, pins) else {
            return false;
        };
        let ch = self.channels.entry(channel).or_default();
        if ch.pins.as_ref().is_some_and(|(shown, _)| *shown >= id) {
            return true;
        }
        ch.pins = Some((id, pins.clone()));
        out.tell(Event::Pins {
            channel,
            pins,
            by: Some(sender),
            id,
        });
        true
    }
}

/// Asks for a page of `channel`'s pin lists before message `before`
/// (0 for the newest).
pub(crate) fn ask_pins(out: &mut Out, channel: Id, before: u64, page: u8) {
    out.ask(
        Pending::PinLists { channel, page },
        Request::GetHistory(pb::GetHistory {
            channel,
            before,
            limit: PIN_PAGE,
            pins: true,
            ..Default::default()
        }),
    );
}
