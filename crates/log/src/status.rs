//! Members' statuses: the state and its limits, shared with the server.
//! Sealing and opening live in moose-e2ee.

use moose_proto::v1::member_status::State;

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
