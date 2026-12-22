use moose_proto::Message;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::event::Event;
use moose_proto::v1::response::Result as Answer;
use moose_proto::v1::{self as pb, Signed};

use super::messages::holding;
use super::{Seeds, input};
use crate::engine::{
    AGAIN, ANSWER, CHANGE, EVENT, FOUNDING, FRAME, JOINING, KINDS, LATER, MEMBER, MESSAGE, RELAYED,
    TALKING, WRITE,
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

fn head(which: u8) -> pb::Head {
    let state = &start(which).state;
    pb::Head {
        root_hash: state.root_hash.to_vec(),
        sequence: state.head_sequence,
        hash: state.head_hash.to_vec(),
        ..Default::default()
    }
}

fn ready(which: Option<u8>) -> (u8, Vec<u8>) {
    answer(Answer::Ready(pb::Ready {
        session: vec![1; 8],
        member: which.is_some(),
        head: which.map(head),
        needs_founding: which.is_none(),
        shared_groups: which == Some(COMMUNITY),
        ..Default::default()
    }))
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

fn message(body: &str) -> (u8, Vec<u8>) {
    let text = pb::content::Kind::Text(pb::Text {
        body: body.into(),
        ..Default::default()
    });
    (MESSAGE + 2 * KINDS, holding(text))
}

pub fn engine() -> Seeds {
    let general = ids().general;
    let later = |n: u8| (LATER + n * KINDS, vec![]);
    let commits = |channel, group| {
        answer(Answer::Commits(pb::Commits {
            commits: vec![pb::GroupCommit {
                channel,
                epoch: 1,
                commit: vec![0, 1, 0, 2, 9],
                head_sequence: 3,
                has_welcome: true,
                group,
                ..Default::default()
            }],
            epoch: 1,
            head_sequence: 3,
            newest_change: 3,
            start: 0,
        }))
    };
    let groups = answer(Answer::Groups(pb::Groups {
        groups: vec![pb::GroupChannels {
            group: general,
            channels: vec![general],
        }],
    }));
    let segments = answer(Answer::Segments(pb::Segments {
        segments: vec![pb::Segment {
            channel_start: 0,
            group: general,
            group_start: 0,
            ended_at_head: 0,
            channel: general,
        }],
    }));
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
        name: "more".into(),
        ..Default::default()
    }));
    let entries = |which| {
        answer(Answer::Entries(pb::Entries {
            entries: start(which).entries[..3].to_vec(),
            head: Some(head(which)),
        }))
    };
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
    vec![
        (
            "signed in",
            input(
                &[MEMBER],
                &[
                    ready(Some(COMMUNITY)),
                    groups,
                    segments,
                    commits(general, general),
                    told(COMMUNITY),
                ],
            ),
        ),
        (
            "written",
            input(
                &[MEMBER],
                &[
                    ready(Some(COMMUNITY)),
                    message("hi @everyone"),
                    (WRITE, b"hello".to_vec()),
                    later(3),
                ],
            ),
        ),
        (
            "changed",
            input(
                &[MEMBER],
                &[
                    ready(Some(COMMUNITY)),
                    renamed.clone(),
                    channel.clone(),
                    voice,
                    updated,
                ],
            ),
        ),
        (
            "refused",
            input(
                &[MEMBER],
                &[
                    ready(Some(COMMUNITY)),
                    error(pb::ErrorCode::NotFound),
                    error(pb::ErrorCode::RateLimited),
                    error(pb::ErrorCode::StaleHead),
                    later(4),
                ],
            ),
        ),
        (
            "talking",
            input(
                &[TALKING],
                &[
                    ready(Some(GROUP)),
                    error(pb::ErrorCode::NotFound),
                    answer(Answer::Ok(pb::Empty {})),
                    answer(Answer::CommitAccepted(pb::CommitAccepted { epoch: 1 })),
                    message("hi"),
                    (WRITE, b"hello".to_vec()),
                ],
            ),
        ),
        (
            "history",
            input(
                &[TALKING],
                &[
                    ready(Some(GROUP)),
                    commits(1, 0),
                    answer(Answer::Messages(pb::Messages {
                        messages: vec![pb::StoredMessage {
                            id: 3,
                            channel: 1,
                            sender_device: vec![1; 32],
                            epoch: 1,
                            envelope: vec![1; 40],
                            ..Default::default()
                        }],
                    })),
                ],
            ),
        ),
        (
            "relayed",
            input(
                &[RELAYED],
                &[
                    ready(Some(GROUP)),
                    channel,
                    message("hi"),
                    (FRAME, ended.encode_to_vec()),
                    later(3),
                ],
            ),
        ),
        (
            "joining",
            input(&[JOINING], &[ready(None), entries(COMMUNITY), later(2)]),
        ),
        (
            "founding",
            input(
                &[FOUNDING],
                &[
                    ready(None),
                    answer(Answer::EntryAccepted(pb::EntryAccepted {
                        sequence: 0,
                        hash: vec![1; 32],
                    })),
                    entries(COMMUNITY),
                ],
            ),
        ),
        (
            "again",
            input(
                &[MEMBER],
                &[
                    ready(Some(COMMUNITY)),
                    (AGAIN, vec![]),
                    ready(Some(COMMUNITY)),
                    renamed,
                ],
            ),
        ),
    ]
}
