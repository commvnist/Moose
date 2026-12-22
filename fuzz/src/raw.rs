//! What else tells of a log: whole signed entries, attestations, vouches,
//! reports of a hub out of reach, and what members and servers pass on.

use moose_core::community::{
    Attested, entry_hash, equivocation, open_entry, sign_attestation, verify_attestation,
    verify_reachability, verify_vouch, winning_side,
};
use moose_core::gossip::{
    Heard, MemberChain, answer, catch_up, moderator_last_seen, need, sending_paused, trust,
};
use moose_core::keys::{PublicKey, Purpose};
use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed};

use crate::log::{Log, replays_the_same, same, start, take};
use crate::people::{PEOPLE, people};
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
pub const KINDS: u8 = 7;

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
                }
            }
            VOUCH => {
                let _ = verify_vouch(&log.state, &signer, &signed(Purpose::Vouch));
            }
            REPORT => {
                let _ = verify_reachability(&log.state, &signed(Purpose::Reachability));
            }
            SIGNED => {
                if let Ok(any) = Signed::decode(bytes) {
                    let _ = verify_attestation(&log.state, &signer, &any);
                    let _ = verify_reachability(&log.state, &any);
                    let _ = take(&mut log, any);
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
            assert_eq!(equivocation(entry, other), equivocation(other, entry));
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

/// Catches up with what was heard, from a server and from a member.
fn hear(from: &Log, heard: &Heard, server: &[Signed], member: &[Signed]) {
    let caught = catch_up(&from.state, heard, server, member);
    let mut again = from.state.clone();
    for signed in &caught.appended {
        again.apply(signed).expect("what was appended stands");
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
        again.apply(signed).expect("a chain's entries stand");
    }
}

/// A head's attestation or vouch by the fixed log's own words, for a seed.
pub fn attestation(which: u8, at: u64) -> Vec<u8> {
    sign_attestation(&people()[0].key, &start(which).state, at).body
}
