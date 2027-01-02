//! The tags closed apps are woken by: 16 bytes that whoever may hear of
//! something works out, and that say nothing to the server, which finds the
//! devices that left one.
//!
//! Each is made of what it is for under a key that only the space's members
//! hold, and is good for a period of 28 days. A device leaves those of this
//! period and the next, so one asleep for weeks is still woken.

use std::collections::BTreeSet;

use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::keys::SigningKey;

/// How long a tag is good for (seconds).
pub const PERIOD_SECONDS: u64 = 28 * 24 * 3600;
pub const TAG_LEN: usize = 16;
/// The most tags one request names.
pub const MOST_NAMED: usize = 50;
/// The most tags one device leaves, of both periods together.
pub const MOST_LEFT: usize = 2048;

const KEY_LABEL: &[u8] = b"moose.v1 wake";
const TAG_LABEL: &[u8] = b"moose.v1 wake-tag";
const OWN_LABEL: &[u8] = b"moose.v1 wake-own";
const SET_LABEL: &[u8] = b"moose.v1 wake-set";

pub type Tag = [u8; TAG_LEN];

/// The period `now` (Unix seconds) is in.
pub fn period(now: u64) -> u32 {
    u32::try_from(now / PERIOD_SECONDS).unwrap_or(u32::MAX)
}

/// When `period` begins (Unix seconds).
pub fn begins(period: u32) -> u64 {
    u64::from(period) * PERIOD_SECONDS
}

/// What is shown to wake a device, and what one of its tags asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Needs {
    /// A tag that wakes nobody, and has a request that names it wake its
    /// device by no other tag, but for urgent ones.
    Nothing,
    /// A member who may write.
    Text,
    /// A member of a conversation.
    Talk,
    /// Who may mention people.
    Mention,
    /// Who may mention everyone.
    Everyone,
}

impl Needs {
    /// Whether what is `shown` is enough for a tag that asks for this.
    pub fn met_by(self, shown: Needs) -> bool {
        match self {
            Needs::Nothing => false,
            Needs::Text => matches!(shown, Needs::Text | Needs::Mention | Needs::Everyone),
            Needs::Talk => shown == Needs::Talk,
            Needs::Mention => matches!(shown, Needs::Mention | Needs::Everyone),
            Needs::Everyone => shown == Needs::Everyone,
        }
    }

    pub fn number(self) -> u8 {
        self as u8
    }

    pub fn of(number: i32) -> Option<Self> {
        Some(match number {
            0 => Needs::Nothing,
            1 => Needs::Text,
            2 => Needs::Talk,
            3 => Needs::Mention,
            4 => Needs::Everyone,
            _ => return None,
        })
    }
}

/// What a device's tags that are nobody else's are made from: they fill up the
/// others, and only it can tell which those are.
pub fn own_root(device: &SigningKey) -> [u8; 32] {
    let mut root = [0u8; 32];
    Hkdf::<Sha256>::new(None, &device.to_seed())
        .expand(OWN_LABEL, &mut root)
        .expect("32 bytes are no more than HKDF gives");
    root
}

/// A tag as a device leaves it with the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Left {
    pub tag: Tag,
    pub needs: Needs,
    /// It wakes though another push went just before.
    pub urgent: bool,
    pub period: u32,
}

/// What names the whole of what a device left.
pub fn digest(left: &BTreeSet<Left>) -> [u8; 32] {
    let mut all = Sha256::new();
    all.update(SET_LABEL);
    for one in left {
        all.update(one.tag);
        all.update([one.needs.number(), u8::from(one.urgent)]);
        all.update(one.period.to_be_bytes());
    }
    all.finalize().into()
}

/// What a tag is for, in a channel, or in the whole space (channel 0).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum About<'a> {
    /// A mention of this person.
    Person(&'a [u8; 32]),
    /// A mention of a role's members.
    Role(u64),
    /// A mention of everyone.
    Everyone,
    /// Any text.
    Text,
    /// Any text in the thread under this message.
    Thread(u64),
    /// Anything for this device, in a conversation.
    Device(&'a [u8; 32]),
    /// Nothing: what fills a device's tags up, each by its number.
    Filler(u64),
}

impl About<'_> {
    fn write(&self, into: &mut Vec<u8>) {
        match self {
            About::Person(id) => {
                into.push(1);
                into.extend(*id);
            }
            About::Role(id) => {
                into.push(2);
                into.extend(id.to_be_bytes());
            }
            About::Everyone => into.push(3),
            About::Text => into.push(4),
            About::Thread(id) => {
                into.push(5);
                into.extend(id.to_be_bytes());
            }
            About::Device(id) => {
                into.push(6);
                into.extend(*id);
            }
            About::Filler(number) => {
                into.push(7);
                into.extend(number.to_be_bytes());
            }
        }
    }
}

/// What the tags of one space and period are made with.
pub struct WakeKey(Hkdf<Sha256>);

impl WakeKey {
    /// From `root`, which those hold who may hear of something there.
    pub fn new(root: &[u8; 32], period: u32) -> Self {
        let mut key = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(None, root)
            .expand(&[KEY_LABEL, &period.to_be_bytes()].concat(), &mut *key)
            .expect("32 bytes are no more than HKDF gives");
        Self(Hkdf::from_prk(&*key).expect("32 bytes are a whole key"))
    }

    pub fn tag(&self, channel: u64, about: About<'_>) -> Tag {
        let mut info = TAG_LABEL.to_vec();
        info.extend(channel.to_be_bytes());
        about.write(&mut info);
        let mut tag = [0u8; TAG_LEN];
        self.0
            .expand(&info, &mut tag)
            .expect("16 bytes are no more than HKDF gives");
        tag
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tag is another for each thing, channel, period and key, so none says
    /// what it is for, nor that two periods' are of the same.
    #[test]
    fn tags_say_nothing_alone() {
        let person = [7; 32];
        let about = [
            About::Person(&person),
            About::Device(&person),
            About::Role(7),
            About::Thread(7),
            About::Filler(7),
            About::Everyone,
            About::Text,
        ];
        let mut seen = BTreeSet::new();
        for root in [[1; 32], [2; 32]] {
            for period in [0, 1, u32::MAX] {
                let key = WakeKey::new(&root, period);
                for channel in [0, 7] {
                    seen.extend(about.map(|about| key.tag(channel, about)));
                }
            }
        }
        assert_eq!(seen.len(), 2 * 3 * 2 * about.len());
        let again = WakeKey::new(&[1; 32], 1).tag(7, About::Text);
        assert!(
            seen.contains(&again),
            "whoever holds the key makes the same"
        );
    }

    #[test]
    fn a_small_right_opens_no_larger_tag() {
        use Needs::{Everyone, Mention, Nothing, Talk, Text};
        let opened = |shown| [Nothing, Text, Talk, Mention, Everyone].map(|n| n.met_by(shown));
        assert_eq!(opened(Nothing), [false; 5]);
        assert_eq!(opened(Text), [false, true, false, false, false]);
        assert_eq!(opened(Talk), [false, false, true, false, false]);
        assert_eq!(opened(Mention), [false, true, false, true, false]);
        assert_eq!(opened(Everyone), [false, true, false, true, true]);
        for number in 0..5 {
            assert_eq!(
                Needs::of(number).map(|n| i32::from(n.number())),
                Some(number)
            );
        }
        assert_eq!(Needs::of(5), None);
    }

    #[test]
    fn a_period_is_four_weeks() {
        let now = 1_800_000_000;
        let this = period(now);
        assert!(begins(this) <= now && now < begins(this + 1));
        assert_eq!(begins(this + 1) - begins(this), 28 * 24 * 3600);
    }

    #[test]
    fn a_digest_names_all_of_each_tag() {
        let one = Left {
            tag: [1; 16],
            needs: Needs::Text,
            urgent: false,
            period: 3,
        };
        let others = [
            vec![],
            vec![one],
            vec![Left {
                urgent: true,
                ..one
            }],
            vec![Left { period: 4, ..one }],
            vec![Left {
                needs: Needs::Mention,
                ..one
            }],
            vec![
                one,
                Left {
                    tag: [2; 16],
                    ..one
                },
            ],
        ];
        let all: BTreeSet<_> = others
            .iter()
            .map(|o| digest(&o.iter().copied().collect()))
            .collect();
        assert_eq!(all.len(), others.len());
    }
}
