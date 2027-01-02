use moose_proto::Message;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::content::Kind;
use moose_proto::v1::event::Event;
use moose_proto::v1::response::Result as Answer;
use moose_proto::v1::{self as pb, AccountStep, DeviceKind, Signed};

use super::messages::{holding, lasting};
use super::{Seeds, input};
use crate::engine::{
    ACT, ADDED, AGAIN, ANSWER, CALL, CHANGE, CONTROL, EVENT, FOUNDING, INVITED, JOINING, KINDS,
    LATER, LIVE, MEMBER, MESSAGE, OTHER, OWN, PATCH, PINS, REPORT, SETTLE, STEPS, STORED, TALKING,
    UNTOLD, WITH, WRITE,
};
use crate::log::{COMMUNITY, GROUP, ids, start};
use crate::people::{SPARE, adding, people, traces, unsigned, way};
use crate::raw::attestation;

pub(super) fn answer(result: Answer) -> (u8, Vec<u8>) {
    let answer = pb::Response {
        request_id: 0,
        result: Some(result),
    };
    (ANSWER, answer.encode_to_vec())
}

pub(super) fn event(event: Event) -> (u8, Vec<u8>) {
    (EVENT, pb::Event { event: Some(event) }.encode_to_vec())
}

/// The fixed log's head, which the engine's own log went past.
fn head(which: u8) -> pb::Head {
    let state = &start(which).state;
    pb::Head {
        root_hash: state.root_hash.to_vec(),
        sequence: state.head_sequence,
        hash: state.head_hash.to_vec(),
        ..Default::default()
    }
}

pub(super) fn error(code: pb::ErrorCode) -> (u8, Vec<u8>) {
    answer(Answer::Error(pb::Error {
        code: code as i32,
        message: "No.".into(),
        ..Default::default()
    }))
}

pub(super) fn change(change: Change) -> (u8, Vec<u8>) {
    let entry = pb::CommunityEntry {
        change: Some(change),
        ..Default::default()
    };
    (CHANGE, entry.encode_to_vec())
}

/// What `who` says, sent as `how` says.
pub(super) fn message(who: u8, how: u8, kind: Kind) -> (u8, Vec<u8>) {
    (MESSAGE + (who + 4 * how) * KINDS, holding(kind))
}

pub(super) fn text(body: &str) -> Kind {
    Kind::Text(pb::Text {
        body: body.into(),
        ..Default::default()
    })
}

/// The account of `who` goes on by `all`, told as `how` says.
pub(super) fn steps(who: u8, how: u8, all: &[AccountStep]) -> (u8, Vec<u8>) {
    let account = pb::Account {
        account: vec![],
        steps: all.iter().map(unsigned).collect(),
    };
    (how + who * KINDS, account.encode_to_vec())
}

/// The hub's own answer with the fields of `part` added.
pub(super) fn with(part: Answer) -> (u8, Vec<u8>) {
    (WITH, answer(part).1)
}

pub fn engine() -> Seeds {
    let later = |n: u8| (LATER + n * KINDS, vec![]);
    let settle = || (SETTLE, vec![]);
    let other = |body: &str| (OTHER, body.as_bytes().to_vec());
    let call = |choice: u8| (CALL + choice * KINDS, vec![]);
    let told = |which| {
        event(Event::Attestation(pb::AttestationEvent {
            signer: people()[0].id(),
            attestation: Some(Signed {
                body: attestation(0, which, start(which).time),
                signature: vec![],
                second: Vec::new(),
            }),
        }))
    };
    let renamed = change(Change::SetCommunity(pb::SetCommunity {
        name: Some("Else".into()),
        ..Default::default()
    }));
    let channel = change(Change::CreateChannel(pb::CreateChannel {
        name: "another".into(),
        ..Default::default()
    }));
    let left = change(Change::Kick(pb::Kick {
        member: people()[2].id(),
        ..Default::default()
    }));
    let voice = event(Event::VoiceChanged(pb::VoiceChanged {
        channel: ids().voice,
        participants: vec![pb::VoiceParticipant {
            identity: people()[0].id(),
            device: people()[0].device.public().to_vec(),
        }],
    }));
    let renamed_by = |who: usize, name: &str| AccountStep {
        display_name: name.into(),
        ..people()[who].next_step(&people()[who].device)
    };
    let updated = steps(0, STEPS, &[renamed_by(0, "Else")]);
    let adds = |who: usize, device: usize| AccountStep {
        add: vec![adding(&people()[device].device.public(), DeviceKind::App)],
        ..people()[who].next_step(&people()[who].device)
    };
    // By a device that comes by the password and takes the first one's place.
    let taken_over = |who: usize, by: usize| {
        let device = &people()[by].device;
        AccountStep {
            add: vec![adding(&device.public(), DeviceKind::App)],
            remove: vec![people()[who].device.public().to_vec()],
            approver: people()[who].password.public().to_vec(),
            password: Some(way(&people()[who].next_password.public())),
            secrets: Some(traces(&people()[by].secrets, 9)),
            ..people()[who].next_step(device)
        }
    };
    let wants_keys = Kind::KeyringRequest(pb::KeyringRequest {
        seal_key: vec![9; 32],
        ..Default::default()
    });
    let wants_entries = Kind::EntriesRequest(pb::EntriesRequest {
        after: 2,
        through: 5,
        device: people()[1].device.public().to_vec(),
    });
    let brings_entries = Kind::EntriesDelivery(pb::EntriesDelivery {
        entries: start(COMMUNITY).entries[2..4].to_vec(),
    });
    let pins = Kind::Pins(pb::PinList {
        messages: vec![pb::PinnedMessage {
            id: 1,
            hash: vec![7; 32],
        }],
    });
    let report = pb::ReportBody {
        sealed_message: holding(text("spam")),
        reason: pb::ReportReason::Spam as i32,
        ..Default::default()
    };
    let more_entries = pb::Entries {
        entries: start(GROUP).entries[..1].to_vec(),
        head: None,
    };
    let stored = pb::StoredMessage {
        id: 90,
        channel: ids().general,
        sender_device: vec![1; 32],
        epoch: 1,
        envelope: vec![1; 40],
        ..Default::default()
    };
    let more_commits = Answer::Commits(pb::Commits {
        commits: vec![pb::GroupCommit {
            channel: ids().general,
            epoch: 2,
            commit: vec![0, 1, 0, 2, 9],
            head_sequence: 3,
            has_welcome: true,
            group: ids().general,
            ..Default::default()
        }],
        epoch: 9,
        ..Default::default()
    });
    let other_groups = Answer::Groups(pb::Groups {
        groups: vec![pb::GroupChannels {
            group: 1 << 50,
            channels: vec![ids().general, 77],
        }],
    });
    let timer = change(Change::SetCommunity(pb::SetCommunity {
        message_timer_seconds: Some(86_400),
        ..Default::default()
    }));
    let act = |choice: u8, bytes: &[u8]| (ACT + choice * KINDS, bytes.to_vec());
    let went = change(Change::Kick(pb::Kick {
        member: people()[2].id(),
        ..Default::default()
    }))
    .1;
    // A new key is due once someone who holds the last one went.
    let gone = change(Change::Leave(pb::Leave {}));
    let added = change(Change::CreateChannel(pb::CreateChannel {
        name: "ours".into(),
        ..Default::default()
    }));
    // What an engine that was away asks first: entries, then commits, then
    // history, one step after another.
    let away_first = |n: usize| std::iter::repeat_n((WITH, vec![]), n);
    vec![
        (
            "signed in",
            input(
                &[MEMBER],
                &[
                    settle(),
                    later(3),
                    settle(),
                    told(COMMUNITY),
                    later(5),
                    settle(),
                ],
            ),
        ),
        (
            "added",
            input(
                &[ADDED],
                &[
                    settle(),
                    later(3),
                    settle(),
                    other("hi"),
                    settle(),
                    later(3),
                    settle(),
                ],
            ),
        ),
        (
            "other groups",
            input(
                &[ADDED],
                &[with(other_groups), settle(), later(3), settle()],
            ),
        ),
        (
            "written",
            input(
                &[MEMBER],
                &[
                    message(0, STORED, text("before")),
                    message(1, PINS, pins),
                    settle(),
                    message(0, LIVE, text("hi @everyone")),
                    message(2, LIVE, text("hello")),
                    (WRITE, b"hello".to_vec()),
                    settle(),
                    other("answer"),
                    settle(),
                ],
            ),
        ),
        (
            "control",
            input(
                &[MEMBER],
                &[
                    settle(),
                    message(0, CONTROL, wants_keys),
                    message(0, CONTROL, wants_entries),
                    message(0, CONTROL, brings_entries),
                    settle(),
                    later(3),
                    settle(),
                ],
            ),
        ),
        (
            "reported",
            input(
                &[MEMBER],
                &[
                    settle(),
                    later(5),
                    settle(),
                    message(0, LIVE, text("spam")),
                    message(2, LIVE, text("spam")),
                    (REPORT, vec![]),
                    settle(),
                    later(3),
                    settle(),
                    later(3),
                    settle(),
                    (REPORT, report.encode_to_vec()),
                    settle(),
                    later(3),
                    settle(),
                ],
            ),
        ),
        (
            "changed",
            input(
                &[MEMBER],
                &[
                    settle(),
                    renamed.clone(),
                    channel,
                    left,
                    voice,
                    updated,
                    settle(),
                    later(3),
                    settle(),
                    (AGAIN, vec![]),
                    later(3),
                    settle(),
                ],
            ),
        ),
        (
            "refused",
            input(
                &[MEMBER],
                &[
                    (WITH, vec![]),
                    error(pb::ErrorCode::NotFound),
                    error(pb::ErrorCode::RateLimited),
                    error(pb::ErrorCode::StaleHead),
                    later(4),
                    settle(),
                    (WRITE, b"hello".to_vec()),
                    error(pb::ErrorCode::StaleEpoch),
                    later(4),
                    settle(),
                ],
            ),
        ),
        (
            "talking",
            input(
                &[TALKING],
                &[
                    settle(),
                    message(0, LIVE, text("hi")),
                    (WRITE, b"hello".to_vec()),
                    settle(),
                    other("hi"),
                    settle(),
                    (OTHER + KINDS, went),
                    settle(),
                    later(3),
                    other("hello"),
                    settle(),
                    later(4),
                    settle(),
                ],
            ),
        ),
        (
            "invited",
            input(
                &[INVITED],
                &[settle(), later(3), settle(), other("hi"), settle()],
            ),
        ),
        (
            "joining",
            input(
                &[JOINING],
                &[
                    settle(),
                    other("hi"),
                    later(3),
                    other("hello"),
                    settle(),
                    later(3),
                    settle(),
                ],
            ),
        ),
        (
            "founding",
            input(
                &[FOUNDING],
                &[
                    settle(),
                    later(3),
                    settle(),
                    (WRITE, b"first".to_vec()),
                    settle(),
                ],
            ),
        ),
        (
            "in a call",
            input(
                &[MEMBER],
                &[
                    settle(),
                    call(0),
                    settle(),
                    later(3),
                    settle(),
                    call(2),
                    later(3),
                    settle(),
                    call(3),
                ],
            ),
        ),
        (
            "more entries",
            input(
                &[MEMBER],
                &[
                    with(Answer::Ready(pb::Ready {
                        head: Some(head(COMMUNITY)),
                        door: "0123456789abcdef0123456789abcdef".into(),
                        ..Default::default()
                    })),
                    with(Answer::Entries(more_entries)),
                    settle(),
                    later(3),
                    settle(),
                ],
            ),
        ),
        (
            "more commits",
            input(
                &[MEMBER],
                &[
                    with(more_commits),
                    with(Answer::Messages(pb::Messages {
                        messages: vec![stored],
                        ..Default::default()
                    })),
                    settle(),
                    later(3),
                    settle(),
                ],
            ),
        ),
        (
            "disappearing",
            input(
                &[MEMBER],
                &[
                    settle(),
                    timer,
                    settle(),
                    (MESSAGE, lasting(text("soon gone"), 86_400)),
                    act(0, "\u{1f44d}".as_bytes()),
                    (WRITE, b"hello".to_vec()),
                    settle(),
                    act(1, b"hallo"),
                    settle(),
                    (WRITE, b"too late".to_vec()),
                    later(5),
                    act(1, b"hello"),
                    settle(),
                    // The clock is set ten minutes on.
                    later(10),
                    settle(),
                    // The server's says the end of time.
                    later(12),
                    (MESSAGE, lasting(text("the last"), 86_400)),
                    act(0, "\u{1f44d}".as_bytes()),
                    act(1, b"the very last"),
                    settle(),
                ],
            ),
        ),
        (
            "new names key",
            input(
                &[MEMBER],
                &[
                    settle(),
                    later(3),
                    settle(),
                    (CHANGE + 2 * KINDS, gone.1),
                    act(2, &added.1),
                    settle(),
                    later(3),
                    settle(),
                    later(4),
                    settle(),
                ],
            ),
        ),
        (
            "accounts",
            input(
                &[MEMBER],
                &[
                    settle(),
                    later(3),
                    settle(),
                    steps(0, STEPS, &[adds(0, SPARE)]),
                    steps(2, STEPS, &[taken_over(2, SPARE + 1)]),
                    message(2, LIVE, text("gone")),
                    settle(),
                    // The app hands in the person's own steps, for the log.
                    steps(0, OWN, &[renamed_by(1, "More")]),
                    // The server is given them as it signs in again.
                    (AGAIN, vec![]),
                    (WRITE, b"hello".to_vec()),
                    settle(),
                    later(3),
                    settle(),
                    steps(0, UNTOLD, &[renamed_by(1, "Most")]),
                    (AGAIN, vec![]),
                    later(3),
                    settle(),
                ],
            ),
        ),
        (
            "taken off",
            input(
                &[MEMBER],
                &[
                    settle(),
                    steps(1, STEPS, &[taken_over(1, SPARE)]),
                    (WRITE, b"hello".to_vec()),
                    settle(),
                    (AGAIN, vec![]),
                    settle(),
                ],
            ),
        ),
        (
            "changed on the way",
            input(
                &[ADDED],
                &away_first(6)
                    .chain([
                        (PATCH, vec![60, 0, 0, 1, 200, 0, 0, 4]),
                        settle(),
                        later(3),
                        settle(),
                    ])
                    .collect::<Vec<_>>(),
            ),
        ),
    ]
}
