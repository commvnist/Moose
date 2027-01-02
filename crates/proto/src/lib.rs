//! Generated Protocol Buffers types for Moose's `moose.v1` package.

pub mod v1 {
    include!(concat!(env!("OUT_DIR"), "/moose.v1.rs"));
}

/// An event that no names go with.
impl From<v1::event::Event> for v1::Event {
    fn from(event: v1::event::Event) -> Self {
        Self {
            event: Some(event),
            names: Vec::new(),
        }
    }
}

pub use prost::Message;
/// The parts of the wire format, for what reads it field by field.
pub use prost::encoding;

/// The size of every part of a `SubmitCommitPart` upload but the last:
/// the server refuses any other, so clients split at exactly this.
pub const COMMIT_PART_BYTES: usize = 8 * 1024 * 1024;

/// The highest number (of a step, an entry or a message, a time) an app takes
/// from a server. Apps and servers count on from there, by far less than what
/// is left above it.
pub const MAX_NUMBER: u64 = 1 << 61;

enum Holds {
    Number,
    /// By its place in [`numbers::MESSAGES`].
    Message(usize),
}

mod numbers {
    use super::Holds;
    include!(concat!(env!("OUT_DIR"), "/numbers.rs"));
}

/// Whether `frame`, an encoded `ServerFrame`, names no number above
/// [`MAX_NUMBER`] anywhere, whichever field it stands in; what it carries as
/// bytes (signed or sealed) isn't looked into.
pub fn within_bounds(frame: &[u8]) -> bool {
    let all = numbers::MESSAGES.iter();
    let at = all.clone().position(|(name, _)| *name == "ServerFrame");
    at.is_some_and(|at| holds_no_more(at, frame).unwrap_or(false))
}

fn holds_no_more(message: usize, mut bytes: &[u8]) -> Result<bool, prost::DecodeError> {
    use prost::encoding::{DecodeContext, WireType, decode_key, decode_varint, skip_field};
    let fields = numbers::MESSAGES[message].1;
    while !bytes.is_empty() {
        let (tag, wire) = decode_key(&mut bytes)?;
        let field = fields.iter().find(|(number, _)| *number == tag);
        let Some((_, holds)) = field.filter(|_| wire != WireType::SixtyFourBit) else {
            skip_field(wire, tag, &mut bytes, DecodeContext::default())?;
            continue;
        };
        let value = decode_varint(&mut bytes)?;
        let within = match (wire, holds) {
            (WireType::Varint, _) => value <= MAX_NUMBER,
            _ => {
                let length = usize::try_from(value).unwrap_or(usize::MAX);
                let Some((mut inner, rest)) = bytes.split_at_checked(length) else {
                    return Ok(false);
                };
                bytes = rest;
                match holds {
                    Holds::Message(of) => holds_no_more(*of, inner)?,
                    // Several in one.
                    Holds::Number => loop {
                        if inner.is_empty() {
                            break true;
                        }
                        if decode_varint(&mut inner)? > MAX_NUMBER {
                            break false;
                        }
                    },
                }
            }
        };
        if !within {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use v1::{response::Result as Reply, server_frame::Frame};

    fn answer(result: Reply) -> Vec<u8> {
        let response = v1::Response {
            request_id: 7,
            result: Some(result),
        };
        let frame = v1::ServerFrame {
            space: (1 << 53) - 1,
            frame: Some(Frame::Response(response)),
        };
        frame.encode_to_vec()
    }

    #[test]
    fn a_number_too_high_is_found_wherever_it_stands() {
        for (n, within) in [
            (MAX_NUMBER, true),
            (MAX_NUMBER + 1, false),
            (u64::MAX, false),
        ] {
            let commit = v1::GroupCommit {
                epoch: n,
                ..Default::default()
            };
            let message = v1::StoredMessage {
                server_time: n,
                ..Default::default()
            };
            let frames = [
                Reply::Commits(v1::Commits {
                    epoch: n,
                    ..Default::default()
                }),
                Reply::Commits(v1::Commits {
                    commits: vec![v1::GroupCommit::default(), commit],
                    ..Default::default()
                }),
                Reply::Messages(v1::Messages {
                    messages: vec![message],
                    ..Default::default()
                }),
                Reply::Groups(v1::Groups {
                    groups: vec![v1::GroupChannels {
                        group: 1,
                        channels: vec![1, 300, n],
                    }],
                }),
            ];
            for (i, frame) in frames.into_iter().enumerate() {
                assert_eq!(within_bounds(&answer(frame)), within, "{i} {n}");
            }
        }
        assert!(!within_bounds(
            &answer(Reply::Commits(v1::Commits::default()))[..5]
        ));
    }
}
