//! What else tells of a log: whole signed entries, attestations, vouches,
//! reports of a hub out of reach, and what members and servers pass on.

use moose_core::community::{
    Attested, Community, entry_hash, equivocation, open_entry, sign_attestation,
    verify_attestation, verify_reachability, verify_vouch, winning_side,
};
use moose_core::gossip::{
    Heard, MemberChain, answer, catch_up, moderator_last_seen, need, sending_paused, trust,
};
use moose_core::keys::{PublicKey, Purpose};
use moose_proto::Message;
use moose_proto::encoding::{WireType, encode_key, encode_varint};
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, Signed};

use crate::log::{Log, replays_the_same, same, start, take};
use crate::people::{self, PEOPLE, people};
use crate::reach::{reached, read};
use crate::records::Records;

/// What a record holds, by its tag's low bits; the person who signs it where
/// it holds no signature is in the rest.
pub const ENTRY: u8 = 0;
pub const ATTESTATION: u8 = 1;
pub const VOUCH: u8 = 2;
pub const REPORT: u8 = 3;
/// A `Signed` as it is.
pub const SIGNED: u8 = 4;
/// An entry a member or the other side passes on.
pub const PASSED_ON: u8 = 5;
/// Entries of the side a failover left.
pub const LOST: u8 = 6;
/// An entry, and in its signature's place a field of a later release: how
/// it is added, then its bytes.
pub const LATER_FIELD: u8 = 7;
pub const KINDS: u8 = 8;

pub fn tag(kind: u8, who: usize) -> u8 {
    kind + KINDS * who as u8
}

/// An input's records on the fixed log its first byte names.
pub fn log(data: &[u8]) {
    let Some((&which, rest)) = data.split_first() else {
        return;
    };
    let fixed = start(which);
    let mut log = fixed.clone();
    let mut passed_on: Vec<Signed> = vec![];
    let mut lost: Vec<Signed> = vec![];
    let mut attested: Vec<(PublicKey, Attested)> = vec![];
    for (tag, bytes) in Records(rest).take(16) {
        let who = &people()[usize::from(tag / KINDS) % PEOPLE];
        let signer = who.key.public();
        let signed = |purpose| who.key.sign(purpose, bytes.to_vec());
        match tag % KINDS {
            ENTRY => {
                let entry = entry(&log.state.head_hash, log.state.head_sequence, bytes);
                let _ = take(&mut log, entry);
            }
            ATTESTATION => {
                if let Ok(a) =
                    verify_attestation(&log.state, &signer, &signed(Purpose::Attestation))
                {
                    attested.push((signer, a));
                    reached("attestation");
                }
            }
            VOUCH => {
                let vouch = signed(Purpose::Vouch);
                let _ = read("vouch", verify_vouch(&log.state, &signer, &vouch));
            }
            REPORT => {
                let report = signed(Purpose::Reachability);
                let _ = read("report", verify_reachability(&log.state, &report));
            }
            SIGNED => {
                if let Ok(any) = Signed::decode(bytes) {
                    let _ = verify_attestation(&log.state, &signer, &any);
                    let _ = verify_reachability(&log.state, &any);
                    let _ = take(&mut log, any);
                    reached("signed");
                }
            }
            LATER_FIELD => {
                if let Ok(both) = Signed::decode(bytes) {
                    later_field(&mut log, &both);
                }
            }
            PASSED_ON => {
                let last = passed_on.last().and_then(|e| open_entry(e).ok());
                let (hash, sequence) = match (&last, passed_on.last()) {
                    (Some((e, _)), Some(signed)) => (entry_hash(signed), e.sequence),
                    _ => (fixed.state.head_hash, fixed.state.head_sequence),
                };
                passed_on.push(entry(&hash, sequence, bytes));
            }
            _ => {
                if let Ok(all) = pb::Entries::decode(bytes) {
                    lost.extend(all.entries.into_iter().take(8));
                }
            }
        }
    }
    replays_the_same(fixed, &log);
    let now = log.time;
    let me = people()[1].key.public();
    let ours = &log.entries[fixed.entries.len()..];
    for (_, a) in &attested {
        let heard = Heard::attested(a);
        let _ = need(&log.state, &log.entries, &heard);
        hear(fixed, &heard, &passed_on, ours);
    }
    let seen = moderator_last_seen(&log.state, &log.entries, &attested, &me, now);
    let trust = trust(log.state.kind, now, seen, 0);
    for channel in log.state.channels.keys() {
        let _ = sending_paused(&log.state, *channel, trust);
    }
    for entry in &passed_on {
        if let Ok(heard) = Heard::gossiped(entry) {
            let _ = need(&log.state, &log.entries, &heard);
            hear(fixed, &heard, ours, &passed_on);
        }
        for other in ours {
            let both = equivocation(entry, other);
            if both.is_some() {
                reached("two sides");
            }
            assert_eq!(both, equivocation(other, entry));
        }
    }
    let _ = winning_side(&fixed.state, ours, &passed_on);
    let _ = fixed.state.narrowed_by_lost(&lost);
    let _ = answer(&log.entries, u64::from(which), now);
}

/// A signed entry as the input has it: what it leaves out of its place in the
/// log is filled in, and its author signs it.
fn entry(previous: &[u8; 32], sequence: u64, bytes: &[u8]) -> Signed {
    let mut body = bytes.to_vec();
    let mut author = 0;
    if let Ok(mut entry) = pb::CommunityEntry::decode(bytes) {
        if entry.sequence == 0 && entry.previous_hash.is_empty() {
            entry.sequence = sequence + 1;
            entry.previous_hash = previous.to_vec();
            body = entry.encode_to_vec();
        }
        author = (0..PEOPLE)
            .find(|&n| people()[n].id() == entry.author)
            .unwrap_or(0);
    }
    people()[author].key.sign(Purpose::CommunityEntry, body)
}

/// `CommunityEntry.names_key`.
const NAMES_KEY: u32 = 90;
/// `CommunityEntry.set_community`, and its `message_timer_seconds`.
const SET_COMMUNITY: u32 = 11;
const MESSAGE_TIMER: u32 = 24;
/// A number no release knows, as long as those above.
const UNKNOWN: u32 = 1000;

/// An entry stands or falls with a field that releases before it skip, and
/// leaves the state it leaves there, whatever the field holds.
fn later_field(log: &mut Log, both: &Signed) {
    let Some((&how, bytes)) = both.signature.split_first() else {
        return;
    };
    let plain = entry(&log.state.head_hash, log.state.head_sequence, &both.body);
    let Ok(plain) = pb::CommunityEntry::decode(plain.body.as_slice()) else {
        return;
    };
    let Some(author) = people::person(&plain.author) else {
        return;
    };
    let timer = how & 1 != 0 && matches!(plain.change, Some(Change::SetCommunity(_)));
    let sign = |body| author.key.sign(Purpose::CommunityEntry, body);
    let with = |number| sign(with_field(&plain, timer, number, how >> 1, bytes));
    let known = with(if timer { MESSAGE_TIMER } else { NAMES_KEY });
    let skipped = with(UNKNOWN);
    reached("later field");
    let after = |signed: &Signed| {
        let mut state = log.state.clone();
        let stands = state.apply(signed).is_ok();
        state.head_hash = [0; 32];
        (stands, state)
    };
    let [with_known, with_skipped, without] =
        [&known, &skipped, &sign(plain.encode_to_vec())].map(after);
    let decodes = |signed: &Signed| pb::CommunityEntry::decode(signed.body.as_slice()).is_ok();
    if decodes(&skipped) {
        alike(&with_skipped, &without, true);
    } else {
        assert!(!with_skipped.0, "a broken entry stands");
    }
    let counts = decodes(&known);
    if !counts {
        assert!(log.state.check_new(&known).is_err(), "taken as a new entry");
    }
    // One that counts may change what it is for, and nothing else.
    let all = !counts && plain.names_key.is_none();
    if counts && timer {
        assert_eq!(with_known.0, with_skipped.0);
    } else {
        alike(&with_known, &with_skipped, all);
    }
    let _ = take(log, known);
}

/// Both stand or fall and leave one state, names keys too if `names`.
fn alike(a: &(bool, Community), b: &(bool, Community), names: bool) {
    assert_eq!(a.0, b.0, "a later field decides whether an entry stands");
    let but_names = |state: &Community| {
        let mut state = state.clone();
        if !names {
            state.names_key_newest = None;
            state.names_steps.clear();
            state.names_ids.clear();
            state.names_key_due = false;
        }
        state
    };
    assert!(
        same(&but_names(&a.1), &but_names(&b.1)),
        "a later field leaves another state"
    );
}

/// `entry`'s body with one field more, in its settings or its own, before or
/// after the others and of any wire type. Its value is `bytes` as far as
/// that type can hold them.
fn with_field(
    entry: &pb::CommunityEntry,
    in_settings: bool,
    number: u32,
    how: u8,
    bytes: &[u8],
) -> Vec<u8> {
    let mut field = vec![];
    let wire = how >> 1 & 7;
    encode_varint(u64::from(number << 3 | u32::from(wire)), &mut field);
    let fixed = |n: usize| {
        let mut value = bytes[..bytes.len().min(n)].to_vec();
        value.resize(n, 0);
        value
    };
    match wire {
        0 => {
            let value = fixed(8).try_into().expect("8 bytes");
            encode_varint(u64::from_le_bytes(value), &mut field);
        }
        1 => field.extend(fixed(8)),
        2 => {
            encode_varint(bytes.len() as u64, &mut field);
            field.extend(bytes);
        }
        3 => {
            // Its end must be its own.
            if <()>::decode(bytes).is_ok() {
                field.extend(bytes);
            }
            encode_key(number, WireType::EndGroup, &mut field);
        }
        5 => field.extend(fixed(4)),
        // An end with no beginning, and the two that mean nothing.
        _ => {}
    }
    let place = |own: Vec<u8>| {
        if how & 1 == 0 {
            [own, field].concat()
        } else {
            [field, own].concat()
        }
    };
    if !in_settings {
        return place(entry.encode_to_vec());
    }
    let mut entry = entry.clone();
    let Some(Change::SetCommunity(settings)) = entry.change.take() else {
        unreachable!("the caller looked");
    };
    let settings = place(settings.encode_to_vec());
    let mut body = entry.encode_to_vec();
    encode_key(SET_COMMUNITY, WireType::LengthDelimited, &mut body);
    encode_varint(settings.len() as u64, &mut body);
    body.extend(settings);
    body
}

/// Catches up with what was heard, from a server and from a member.
fn hear(from: &Log, heard: &Heard, server: &[Signed], member: &[Signed]) {
    let caught = catch_up(&from.state, heard, server, member);
    let mut again = from.state.clone();
    for signed in &caught.appended {
        again.apply(signed).expect("what was appended stands");
    }
    if !caught.appended.is_empty() {
        reached("caught up");
    }
    assert!(
        same(&again, &caught.community),
        "caught up to another state"
    );
    let mut chain = MemberChain::new(&from.state);
    chain.extend(heard, member);
    let _ = chain.reaches(heard);
    let mut again = from.state.clone();
    for signed in chain.entries() {
        reached("chain");
        again.apply(signed).expect("a chain's entries stand");
    }
}

/// A head's attestation or vouch by the fixed log's own words, for a seed.
pub fn attestation(which: u8, at: u64) -> Vec<u8> {
    sign_attestation(&people()[0].key, &start(which).state, at).body
}
