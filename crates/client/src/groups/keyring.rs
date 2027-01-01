//! A keyring request or answer from another device: what this one makes of
//! it.

use moose_core::community::Id;
use moose_core::keys::PublicKey;
use moose_proto::v1 as pb;

use super::{Around, Groups};
use crate::{Opened, Readers};

/// What the engine does after a keyring message.
#[must_use]
pub(crate) enum Keyring {
    /// Claims the request, to answer it once the server grants that.
    Claim {
        asker: PublicKey,
        answer: Box<pb::Content>,
        unclaimed: bool,
    },
    /// Whoever answered lacks what was asked for: asks the others.
    AskAgain,
    /// The answer brought keys.
    Came,
}

impl Groups {
    /// Takes in a keyring request or answer of `channel`, by its `readers`
    /// now. `let_in`: the sender gets no keys here.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn keyring_content(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        id: u64,
        opened: &Opened,
        let_in: bool,
        readers: Option<Readers>,
        newest: u64,
    ) -> Option<Keyring> {
        let group = around
            .seen
            .slot_of(channel)
            .and_then(|slot| self.slots.get_mut(&slot))
            .and_then(|s| s.group.as_mut());
        let kept = self.channels.entry(channel).or_default();
        let (Some(group), Some(readers)) = (group, readers) else {
            return None;
        };
        let mine = around.keys.device.public();
        if let Some(pb::content::Kind::KeyringDelivery(d)) = &opened.content.kind {
            kept.groups.late_answers_answered(d, &opened.identity);
        }
        match &opened.content.kind {
            Some(pb::content::Kind::KeyringRequest(_))
                if opened.device != mine && !let_in && !kept.groups.keyring_claimed(id) =>
            {
                // Not entitled, behind the log, or named as a member whose
                // keys failed: another reader answers, or the requester
                // asks again later.
                let answer = around
                    .device
                    .answer_keyring(group, opened, &readers, newest);
                if let Ok(answer) = answer {
                    kept.groups.claim_keyring(id);
                    let unclaimed = around.device.answers_claimed_request(opened, &readers);
                    let reading = |m: &&PublicKey| readers.history.contains(*m);
                    let among = readers.devices.values().filter(reading).count();
                    kept.groups.late_answers_keep(id, opened, among);
                    let (asker, now) = (opened.identity, around.clock.now_ms);
                    if asker != around.keys.identity.public()
                        && let Err(at) = self.answered.count(asker, channel, now)
                    {
                        kept.groups.late_answers_put_off(id, at);
                        return None;
                    }
                    return Some(Keyring::Claim {
                        asker,
                        answer: Box::new(answer),
                        unclaimed,
                    });
                }
            }
            Some(pb::content::Kind::KeyringDelivery(d)) if d.device_key == mine.to_vec() => {
                // One addressed to this device that can't be used brought no
                // key: others take whoever sent it to have answered. An
                // answer to a request forgotten says nothing of anybody.
                let i = kept.groups.keyring_position(d)?;
                let newest_request = i + 1 == kept.groups.keyring_len();
                let taken = around
                    .device
                    .accept_keyring_page(
                        group,
                        kept.groups.keyring_at(i).expect("seen above"),
                        opened,
                        &readers,
                    )
                    .unwrap_or_default();
                kept.groups.missing_answered(
                    opened.identity,
                    newest_request,
                    &taken,
                    group,
                    channel,
                );
                if taken.added > 0 {
                    return Some(Keyring::Came);
                }
                // Whoever answered lacks what was asked for.
                return newest_request.then_some(Keyring::AskAgain);
            }
            _ => {}
        }
        None
    }
}
