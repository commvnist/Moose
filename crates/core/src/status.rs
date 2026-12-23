//! Members' statuses: a state and a few words, which the server of a
//! community or conversation keeps and can't read.
//!
//! One is signed by a device of the member's, then sealed under the names
//! key; it counts where that device is the member's as the log says now, so
//! one a removed device set goes with it. All are of one size.

use moose_proto::Message as _;
use moose_proto::v1::member_status::State;
use moose_proto::v1::{self as pb, Signed};

use crate::community::Community;
use crate::keys::{PublicKey, Purpose, SigningKey};
use crate::names::{self, Field, NamesKey, NamesKeys};

/// The size of every sealed status.
pub const SEALED_BYTES: usize = 560;
/// The most bytes a status's words hold.
pub const MAX_TEXT_BYTES: usize = 300;
/// The most bytes its emoji holds.
pub const MAX_EMOJI_BYTES: usize = 34;

/// What a member says of themselves in one place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// Unix milliseconds; of two the newer counts.
    pub changed_at: u64,
    /// How much later that is than when the person chose it: a device that
    /// changes a status by itself puts it above the one there.
    pub raised: u64,
    pub state: State,
    /// Until when the state holds, Unix seconds; 0: until changed.
    pub state_until: u64,
    pub emoji: String,
    pub text: String,
    /// Until when the words hold, Unix seconds; 0: until changed.
    pub text_until: u64,
    /// The words here count, empty or not; else those of the profile do.
    pub own_text: bool,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            changed_at: 0,
            raised: 0,
            state: State::Online,
            state_until: 0,
            emoji: String::new(),
            text: String::new(),
            text_until: 0,
            own_text: false,
        }
    }
}

impl Status {
    /// Whether its words are within what a status holds: one line, legible
    /// everywhere.
    pub fn fits(&self) -> bool {
        let one_line = |text: &str| !text.chars().any(char::is_control);
        self.text.len() <= MAX_TEXT_BYTES
            && self.emoji.len() <= MAX_EMOJI_BYTES
            && one_line(&self.text)
            && one_line(&self.emoji)
    }

    /// Whether it says what `other` does, whenever each was set.
    pub fn says(&self, other: &Self) -> bool {
        *self
            == Self {
                changed_at: self.changed_at,
                raised: self.raised,
                ..other.clone()
            }
    }

    /// When the person chose it, Unix milliseconds.
    pub fn chosen_at(&self) -> u64 {
        self.changed_at.saturating_sub(self.raised)
    }

    /// Its state at `now` (Unix seconds).
    pub fn state_at(&self, now: u64) -> State {
        if self.state_until != 0 && now >= self.state_until {
            State::Online
        } else {
            self.state
        }
    }

    /// Its emoji and words at `now`; `None` where the profile's count.
    pub fn words_at(&self, now: u64) -> Option<(&str, &str)> {
        let over = self.text_until != 0 && now >= self.text_until;
        let words = if over {
            ("", "")
        } else {
            (self.emoji.as_str(), self.text.as_str())
        };
        self.own_text.then_some(words)
    }
}

fn place(log: &Community) -> &[u8] {
    &log.root_hash[..16]
}

/// Seals `status` for `log` under its names key, signed by `device`; `None`
/// where it doesn't fit.
pub fn seal(
    log: &Community,
    key: &NamesKey,
    device: &SigningKey,
    status: &Status,
) -> Option<Vec<u8>> {
    let body = pb::MemberStatus {
        place: place(log).to_vec(),
        device: device.public().to_vec(),
        changed_at: status.changed_at,
        state: status.state.into(),
        state_until: status.state_until,
        emoji: status.emoji.clone(),
        text: status.text.clone(),
        text_until: status.text_until,
        own_text: status.own_text,
        raised: status.raised,
    };
    let signed = device.sign(Purpose::MemberStatus, body.encode_to_vec());
    let sealed = names::seal(key, Field::Status, &signed.encode_to_vec());
    (status.fits() && sealed.len() == SEALED_BYTES).then_some(sealed)
}

/// `member`'s status in `log`, from what its server gave: `None` where the
/// keys held don't open it, or it isn't one `member` set there.
pub fn open(
    log: &Community,
    keys: &NamesKeys,
    member: &PublicKey,
    sealed: &[u8],
) -> Option<Status> {
    Some(open_signed(log, keys, member, sealed)?.0)
}

/// As [`open`], with the device that signed it.
pub fn open_signed(
    log: &Community,
    keys: &NamesKeys,
    member: &PublicKey,
    sealed: &[u8],
) -> Option<(Status, PublicKey)> {
    if sealed.len() != SEALED_BYTES {
        return None;
    }
    let signed = keys.open(Field::Status, sealed)?;
    let signed = Signed::decode(signed.as_slice()).ok()?;
    let said = pb::MemberStatus::decode(signed.body.as_slice()).ok()?;
    let device = PublicKey::from_bytes(&said.device).ok()?;
    let document = log.members.get(member)?.identity.document();
    document.device(&device).ok()?;
    device.verify(Purpose::MemberStatus, &signed).ok()?;
    if said.place != place(log) {
        return None;
    }
    let status = Status {
        changed_at: said.changed_at,
        raised: said.raised,
        state: State::try_from(said.state).ok()?,
        state_until: said.state_until,
        emoji: said.emoji,
        text: said.text,
        text_until: said.text_until,
        own_text: said.own_text,
    };
    status.fits().then_some((status, device))
}

#[cfg(test)]
mod tests;
