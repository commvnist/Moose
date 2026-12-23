use moose_proto::Message;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::content::Kind;
use moose_proto::v1::event::Event;
use moose_proto::v1::member_status::State;
use moose_proto::v1::response::Result as Answer;
use moose_proto::v1::{self as pb, Signed};

use super::messages::{holding, lasting};
use super::{Seeds, input};
use crate::engine::{
    ACT, ADDED, AGAIN, ANSWER, AUTOMATIC, CALL, CHANGE, CHOSEN, CONTROL, EVENT, FOUNDING, FRAME,
    HIDDEN, INVITED, JOINING, KEPT, KINDS, LATER, LIVE, MEMBER, MESSAGE, OTHER, PATCH, PINS,
    RELAYED, REPORT, SETTLE, STATUS, STORED, TALKING, WITH, WRITE,
};
use crate::log::{COMMUNITY, GROUP, ids, start};
use crate::people::{people, unsigned};
use crate::raw::attestation;

fn answer(result: Answer) -> (u8, Vec<u8>) {
    let answer = pb::Response {
        request_id: 0,
        result: Some(result),
    };
    (ANSWER, answer.encode_to_vec())
}

fn event(event: Event) -> (u8, Vec<u8>) {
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

fn error(code: pb::ErrorCode) -> (u8, Vec<u8>) {
    answer(Answer::Error(pb::Error {
        code: code as i32,
        message: "No.".into(),
        ..Default::default()
    }))
}

fn change(change: Change) -> (u8, Vec<u8>) {
    let entry = pb::CommunityEntry {
        change: Some(change),
        ..Default::default()
    };
    (CHANGE, entry.encode_to_vec())
}

/// What `who` says, sent as `how` says.
fn message(who: u8, how: u8, kind: Kind) -> (u8, Vec<u8>) {
    (MESSAGE + (who + 4 * how) * KINDS, holding(kind))
}

fn text(body: &str) -> Kind {
    Kind::Text(pb::Text {
        body: body.into(),
        ..Default::default()
    })
}

/// The hub's own answer with the fields of `part` added.
fn with(part: Answer) -> (u8, Vec<u8>) {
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
                body: attestation(which, start(which).time),
                signature: vec![],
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
    let moved = change(Change::HubMove(pb::HubMove {
        to_domain: "other.example".into(),
        space: 6,
        reason: pb::MoveReason::Manual as i32,
        ..Default::default()
    }));
    let voice = event(Event::VoiceChanged(pb::VoiceChanged {
        channel: ids().voice,
        participants: vec![pb::VoiceParticipant {
            identity: people()[0].id(),
            device: people()[0].device.public().to_vec(),
        }],
    }));
    let ended = pb::ServerFrame {
        space: 9,
        frame: Some(pb::server_frame::Frame::RelayEnded(pb::RelayEnded {
            reason: "no".into(),
        })),
    };
    let updated = event(Event::IdentityUpdated(unsigned(&people()[0].document(2))));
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
    let measured = Kind::Measurements(pb::Measurements {
        at: 100_000,
        round_trips: vec![pb::RoundTrip {
            domain: "home.example".into(),
            ms: 20,
        }],
        activity_weight: 3,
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
    let timer = change(Change::SetCommunity(pb::SetCommunity {
        message_timer_seconds: Some(86_400),
        ..Default::default()
    }));
    let busy = pb::MemberStatus {
        changed_at: 200_000_000,
        state: State::DoNotDisturb as i32,
        text: "At lunch".into(),
        own_text: true,
        ..Default::default()
    };
    let away = pb::MemberStatus {
        raised: 60_000_000,
        state: State::Away as i32,
        ..busy.clone()
    };
    let said = |who: u8, how: u8, status: &pb::MemberStatus| {
        (STATUS + (who + 4 * how) * KINDS, status.encode_to_vec())
    };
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
            "moved",
            input(
                &[TALKING],
                &[
                    settle(),
                    moved,
                    settle(),
                    later(3),
                    settle(),
                    (AGAIN, vec![]),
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
                    message(0, CONTROL, measured),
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
                    channel.clone(),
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
            "relayed",
            input(
                &[RELAYED],
                &[
                    settle(),
                    channel,
                    message(0, LIVE, text("hi")),
                    settle(),
                    (FRAME, ended.encode_to_vec()),
                    later(3),
                ],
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
            "statuses",
            input(
                &[MEMBER],
                &[
                    settle(),
                    said(0, CHOSEN, &busy),
                    said(1, CHOSEN, &busy),
                    settle(),
                    said(2, CHOSEN, &busy),
                    said(1, AUTOMATIC, &away),
                    later(3),
                    settle(),
                    said(1, KEPT, &busy),
                    (AGAIN, vec![]),
                    said(1, HIDDEN, &busy),
                    settle(),
                    later(3),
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
