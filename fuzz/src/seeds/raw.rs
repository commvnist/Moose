use moose_proto::Message;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, Signed};

use super::{Seeds, input};
use crate::log::{COMMUNITY, GROUP, SPLIT, failover, ids, start};
use crate::people::{people, unsigned};
use crate::raw::{
    ATTESTATION, ENTRY, LATER_FIELD, LOST, PASSED_ON, REPORT, SIGNED, VOUCH, attestation, tag,
};

fn entry(who: usize, which: u8, change: Change) -> Vec<u8> {
    pb::CommunityEntry {
        author: people()[who].id(),
        created_at: start(which).time + 5,
        change: Some(change),
        ..Default::default()
    }
    .encode_to_vec()
}

fn named(name: &str) -> Change {
    Change::CreateChannel(pb::CreateChannel {
        name: name.into(),
        ..Default::default()
    })
}

fn edited(channel: u64, slowmode: u32) -> Change {
    Change::EditChannel(pb::EditChannel {
        channel,
        slowmode_seconds: Some(slowmode),
        ..Default::default()
    })
}

fn report(which: u8, who: usize) -> Vec<u8> {
    let log = start(which);
    pb::Reachability {
        member: people()[who].id(),
        root_hash: log.state.root_hash.to_vec(),
        hub: "home.example".into(),
        since: log.time - 1_000,
        at: log.time,
    }
    .encode_to_vec()
}

/// `change` by the owner with a later field of wire type `wire`, in the
/// settings it makes if `timer`.
fn later(change: Change, timer: bool, wire: u8, value: &[u8]) -> (u8, Vec<u8>) {
    let both = Signed {
        body: entry(0, COMMUNITY, change),
        signature: [&[u8::from(timer) | wire << 2], value].concat(),
        second: Vec::new(),
    };
    (tag(LATER_FIELD, 0), both.encode_to_vec())
}

pub fn log() -> Seeds {
    let general = ids().general;
    let made = |name| entry(0, COMMUNITY, named(name));
    let head = |which| attestation(which, start(which).time);
    let signed: Signed = unsigned(&pb::Attestation::default());
    let passed = |n: usize| (tag(PASSED_ON, 0), made(["one", "two", "three"][n]));
    let moved = |which| {
        let log = start(which);
        entry(0, which, failover(&log.state, &[0, 1, 2], log.time + 5))
    };
    let lost = pb::Entries {
        entries: start(SPLIT).entries[1..3].to_vec(),
        head: None,
    };
    let settings = || {
        Change::SetCommunity(pb::SetCommunity {
            name: Some("Moose".into()),
            ..Default::default()
        })
    };
    let step = pb::NamesKeyStep {
        key_id: vec![8; 16],
        older: vec![],
    };
    vec![
        (
            "later fields",
            input(
                &[COMMUNITY],
                &[
                    later(named("one"), false, 2, &step.encode_to_vec()),
                    later(named("two"), false, 2, &[0xff; 9]),
                    later(named("three"), false, 0, &[5]),
                    later(settings(), true, 0, &[0x80, 0x51, 1]),
                    later(settings(), true, 2, &[7; 5]),
                    later(settings(), true, 3, &[8, 1]),
                ],
            ),
        ),
        (
            "entries",
            input(
                &[COMMUNITY],
                &[
                    (tag(ENTRY, 0), made("one")),
                    (tag(ENTRY, 0), entry(1, COMMUNITY, edited(general, 60))),
                ],
            ),
        ),
        (
            "told",
            input(
                &[COMMUNITY],
                &[
                    (tag(ATTESTATION, 0), head(COMMUNITY)),
                    (tag(ATTESTATION, 1), head(COMMUNITY)),
                    (tag(VOUCH, 1), head(COMMUNITY)),
                    (tag(REPORT, 2), report(COMMUNITY, 2)),
                ],
            ),
        ),
        (
            "signed",
            input(&[COMMUNITY], &[(tag(SIGNED, 0), signed.encode_to_vec())]),
        ),
        (
            "passed on",
            input(&[COMMUNITY], &[passed(0), passed(1), passed(2)]),
        ),
        (
            "two sides",
            input(
                &[COMMUNITY],
                &[
                    (tag(ENTRY, 0), made("one")),
                    passed(1),
                    (tag(ATTESTATION, 0), head(COMMUNITY)),
                ],
            ),
        ),
        (
            "failover",
            input(
                &[GROUP],
                &[
                    (tag(PASSED_ON, 0), moved(GROUP)),
                    (tag(ENTRY, 0), entry(1, GROUP, named("more"))),
                    (tag(REPORT, 0), report(GROUP, 0)),
                ],
            ),
        ),
        (
            "left side",
            input(
                &[SPLIT],
                &[
                    (tag(LOST, 0), lost.encode_to_vec()),
                    (tag(ENTRY, 0), entry(0, SPLIT, named("more"))),
                ],
            ),
        ),
    ]
}
