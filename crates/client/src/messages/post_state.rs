//! Closing a forum post and marking it solved. It is a sealed message in the
//! post's thread, marked as a headline so the list knows it without opening
//! the thread, and quiet. Which one counts is the apps' to judge: the newest
//! from the post's author or from someone with Manage Messages.

use moose_core::community::Community;
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_proto::v1 as pb;

use crate::Id;

/// What says that the post `target`, with ref `reference`, is now `closed`
/// and `solved`: both, each time.
pub(crate) fn content(
    target: u64,
    reference: &[u8; 16],
    closed: bool,
    solved: bool,
) -> pb::Content {
    pb::Content {
        kind: Some(pb::content::Kind::PostState(pb::PostState {
            target,
            target_ref: reference.to_vec(),
            closed,
            solved,
        })),
    }
}

/// Whether `sender` has Manage Messages in `channel` at `now`, judged as pin
/// lists are: as what they wrote arrives.
pub(crate) fn by_moderator(
    community: Option<&Community>,
    sender: &PublicKey,
    channel: Id,
    now: u64,
) -> bool {
    community.is_some_and(|c| {
        c.channel_permissions(sender, channel, now)
            .contains(Permissions::MANAGE_MESSAGES)
    })
}
