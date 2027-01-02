//! Entries whose later fields don't decode.
//!
//! A release from before a field skips it whatever it holds, so an entry
//! holding one of the wrong type, or bytes that are no such message, stands
//! in the log for it. Here such a field is given a number no release
//! knows, and the entry is decoded again: it is skipped by the same rules,
//! and the entry stands or falls exactly as it does there.

use moose_proto::Message;
use moose_proto::encoding::{WireType, decode_key, decode_varint, encode_key};
use moose_proto::v1::CommunityEntry;

/// `CommunityEntry.set_community`.
const SET_COMMUNITY: u32 = 11;
/// `CommunityEntry.create_channel`.
const CREATE_CHANNEL: u32 = 15;
/// `CommunityEntry.edit_channel`.
const EDIT_CHANNEL: u32 = 16;
/// The fields added to the log since 0.9.2: the change they are in, or
/// none for the entry's own, and their number. One added later belongs
/// here from the release that first knows it.
const LATER: [(Option<u32>, u32); 6] = [
    (None, 90),                 // names_key
    (None, 91),                 // identity_commitment
    (Some(SET_COMMUNITY), 24),  // message_timer_seconds
    (Some(CREATE_CHANNEL), 60), // library
    (Some(EDIT_CHANNEL), 60),   // tags
    (Some(EDIT_CHANNEL), 70),   // signed_until
];
/// A number no field has.
const UNKNOWN: u32 = 1000;

pub(super) fn decode(body: &[u8]) -> Option<CommunityEntry> {
    if let Ok(entry) = CommunityEntry::decode(body) {
        return Some(entry);
    }
    // Those that decode still count.
    let sets = 1..1u32 << LATER.len();
    let sets = sets.map(|set| {
        let chosen = LATER.iter().enumerate();
        chosen
            .filter(|(n, _)| set >> n & 1 == 1)
            .map(|(_, field)| *field)
            .collect::<Vec<_>>()
    });
    let mut sets: Vec<_> = sets.collect();
    sets.sort_by_key(Vec::len);
    sets.iter().find_map(|fields| {
        let own = fields.iter().filter(|(within, _)| within.is_none());
        let own: Vec<u32> = own.map(|(_, field)| *field).collect();
        let body = rewritten(body, |number, wire, value| {
            if own.contains(&number) {
                return Some((UNKNOWN, None));
            }
            let within = fields.iter().filter(|(w, _)| *w == Some(number));
            let within: Vec<u32> = within.map(|(_, field)| *field).collect();
            if within.is_empty() || wire != WireType::LengthDelimited {
                return Some((number, None));
            }
            let inner = rewritten(value, |number, _, _| {
                let number = if within.contains(&number) {
                    UNKNOWN
                } else {
                    number
                };
                Some((number, None))
            })?;
            Some((number, Some(inner)))
        })?;
        CommunityEntry::decode(body.as_slice()).ok()
    })
}

/// The message `body` with each field under the number `change` gives it,
/// and with the bytes it gives in place of the field's, if any. None where
/// `body` is no message whatever its fields mean.
fn rewritten(
    body: &[u8],
    change: impl Fn(u32, WireType, &[u8]) -> Option<(u32, Option<Vec<u8>>)>,
) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(body.len() + 8);
    let mut rest = body;
    while !rest.is_empty() {
        let (number, wire) = decode_key(&mut rest).ok()?;
        let value = take_value(&mut rest, number, wire)?;
        let (number, instead) = change(number, wire, value)?;
        encode_key(number, wire, &mut out);
        let value = instead.as_deref().unwrap_or(value);
        if wire == WireType::LengthDelimited {
            moose_proto::encoding::encode_varint(value.len() as u64, &mut out);
        }
        out.extend_from_slice(value);
        if wire == WireType::StartGroup {
            encode_key(number, WireType::EndGroup, &mut out);
        }
    }
    Some(out)
}

/// Takes one field's value: without its length where that comes first, and
/// without the end of a group.
fn take_value<'a>(rest: &mut &'a [u8], number: u32, wire: WireType) -> Option<&'a [u8]> {
    let from = *rest;
    let taken = match wire {
        WireType::Varint => {
            decode_varint(rest).ok()?;
            return Some(&from[..from.len() - rest.len()]);
        }
        WireType::SixtyFourBit => 8,
        WireType::ThirtyTwoBit => 4,
        WireType::LengthDelimited => usize::try_from(decode_varint(rest).ok()?).ok()?,
        WireType::StartGroup => {
            // Whether those inside end as they began is left to the
            // decoding after.
            let mut open = 1usize;
            loop {
                let before = from.len() - rest.len();
                let (inside, wire) = decode_key(rest).ok()?;
                match wire {
                    WireType::StartGroup => open += 1,
                    WireType::EndGroup => open -= 1,
                    _ => {
                        take_value(rest, inside, wire)?;
                    }
                }
                if open == 0 {
                    return (inside == number).then(|| &from[..before]);
                }
            }
        }
        WireType::EndGroup => return None,
    };
    let (value, after) = rest.split_at_checked(taken)?;
    *rest = after;
    Some(value)
}
