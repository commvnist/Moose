use moose_proto::Message;
use moose_proto::v1 as pb;
use moose_proto::v1::community_entry::Change;

use super::{Seeds, input};
use crate::masks::{ENTRY, KINDS, PROOF, join, keys, listing};
use crate::people::{people, unsigned};

type Record = (u8, Vec<u8>);

fn by(who: u8, change: Change) -> Record {
    signed(who, None, change)
}

/// The same, by the key `device`.
fn signed(who: u8, device: Option<usize>, change: Change) -> Record {
    let entry = pb::CommunityEntry {
        device: device.map_or(vec![], |n| keys()[n].public().to_vec()),
        change: Some(change),
        ..Default::default()
    };
    (ENTRY + who * KINDS, entry.encode_to_vec())
}

fn devices(add: &[usize], remove: &[usize], new_root: Option<usize>) -> Change {
    let key = |n: usize| keys()[n].public().to_vec();
    Change::MaskDevices(pb::MaskDevices {
        add: add.iter().map(|n| listing(*n)).collect(),
        remove: remove.iter().map(|n| key(*n)).collect(),
        new_root: new_root.map_or(vec![], key),
    })
}

/// A proof by the device of the person `by` for the account of `of`.
fn proof(of: usize, by: usize) -> Record {
    let claim = pb::MaskClaim {
        account: people()[of].id(),
        device: people()[by].device.public().to_vec(),
        name: "Someone".into(),
        made_at: 100_000,
        ..Default::default()
    };
    let proof = pb::MaskProof {
        claim: Some(unsigned(&claim)),
        steps: vec![unsigned(&people()[of].first_step())],
    };
    (PROOF, proof.encode_to_vec())
}

pub fn entries() -> Seeds {
    let kick = Change::Kick(pb::Kick {
        member: keys()[2].public().to_vec(),
        ..Default::default()
    });
    let all: Vec<(&'static str, Vec<Record>)> = vec![
        (
            "a key added and taken off",
            vec![
                by(1, devices(&[6], &[], None)),
                by(1, devices(&[], &[6], Some(7))),
                by(1, devices(&[8], &[], None)),
                // It is used, and so is the root.
                by(1, devices(&[6], &[], None)),
                by(1, devices(&[], &[], Some(2))),
            ],
        ),
        (
            "signed out and back",
            vec![
                by(1, devices(&[], &[3], None)),
                signed(1, Some(6), devices(&[6], &[], None)),
                signed(1, Some(6), Change::Leave(pb::Leave {})),
            ],
        ),
        ("a join", vec![by(2, join(2)), by(0, kick), by(1, join(1))]),
        ("proofs", vec![proof(0, 0), proof(0, 1)]),
    ];
    let inputs = all.into_iter();
    inputs
        .map(|(name, records)| (name, input(&[], &records)))
        .collect()
}
