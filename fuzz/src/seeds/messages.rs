use moose_crypto::keys::Purpose;
use moose_proto::Message;
use moose_proto::v1::content::Kind;
use moose_proto::v1::{self as pb, Signed};

use super::{Seeds, input};
use crate::group::{self, COMMIT, PACKAGE, RAW, TREE, WELCOME, older_key, text};
use crate::log::{COMMUNITY, start};
use crate::messages::{
    BOX, DELIVERY, ENVELOPE, HISTORY, KEYRING_KINDS, KINDS, LIVE, PAGE, PLAIN, REQUEST, STORED,
};
use crate::people::{binding, people, unsigned};

pub fn handed() -> Seeds {
    // The commit and readers that fit are the first of each.
    let tag = |kind: u8, choice: u8| kind + group::KINDS * choice;
    let one = |tag: u8, patch: &[u8]| input(&[], &[(tag, patch)]);
    vec![
        ("add", one(tag(COMMIT, 0), &[])),
        ("remove", one(tag(COMMIT, 3), &[])),
        ("add said to be another", one(tag(COMMIT, 4), &[])),
        ("commit", one(tag(COMMIT, 0), &[90, 0, 0, 1])),
        ("commit cut", one(tag(COMMIT, 2), &[60, 1, 2, 0])),
        ("join", one(tag(WELCOME, 0), &[])),
        ("welcome", one(tag(WELCOME, 0), &[20, 0, 0, 1])),
        ("tree", one(tag(TREE, 0), &[200, 1, 0, 4])),
        ("join as another", one(tag(WELCOME, 4), &[])),
        ("package", one(tag(PACKAGE, 0), &[])),
        (
            "package changed",
            one(tag(PACKAGE, 0), &[10, 0, 0, 1, 9, 1, 3, 7]),
        ),
        ("raw", one(tag(RAW, 0), &[0, 1, 0, 2, 0, 1, 0, 3, 5, 5, 5])),
    ]
}

/// `profile` as a message has it: its length, itself and what is left over.
fn in_room(profile: pb::MemberProfile) -> Vec<u8> {
    let profile = profile.encode_to_vec();
    let length = (profile.len() as u16).to_be_bytes();
    [&length[..], &profile, &[0; 8]].concat()
}

/// A `Sealed` around `body`, for the target to sign.
fn sealed(body: pb::SealedBody) -> Vec<u8> {
    pb::Sealed {
        body: Some(unsigned(&body)),
        padding: vec![0; 40],
        ..Default::default()
    }
    .encode_to_vec()
}

pub fn holding(kind: Kind) -> Vec<u8> {
    lasting(kind, 0)
}

/// One that goes `after` as many seconds.
pub fn lasting(kind: Kind, after: u32) -> Vec<u8> {
    sealed(pb::SealedBody {
        disappears_after: after,
        sent_at: 100_000,
        content: Some(pb::Content { kind: Some(kind) }),
        nonce: vec![1; 16],
        key_commitment: vec![1],
        ..Default::default()
    })
}

pub fn messages() -> Seeds {
    let emoji = pb::CustomEmoji {
        name: "moose".into(),
        r#type: "image/png".into(),
        image: b"\x89PNG\r\n\x1a\n".to_vec(),
    };
    let preview = pb::LinkPreview {
        url: "https://home.example/a".into(),
        title: "A page".into(),
        description: "About it".into(),
        site: "Home".into(),
        ..Default::default()
    };
    let full = Kind::Text(pb::Text {
        body: "see https://home.example/a :moose:".into(),
        reply_to: vec![0, 0, 0, 0, 0, 0, 0, 5],
        reply_ref: vec![6; 16],
        attachments: vec![pb::Attachment {
            blob: vec![1; 16],
            read_secret: vec![2; 32],
            key: vec![3; 32],
            name: "a.png".into(),
            r#type: "image/png".into(),
            size: 1000,
            padded_size: moose_e2ee::attachment::padme(1000),
            width: 40,
            height: 30,
        }],
        emoji: vec![emoji.clone()],
        previews: vec![preview.clone()],
        ..Default::default()
    });
    let thread = Kind::Text(pb::Text {
        body: "in a thread".into(),
        thread: 9,
        thread_hash: vec![4; 32],
        webhook: Some(pb::WebhookMark { webhook: 3 }),
        call: pb::CallNote::Missed as i32,
        ..Default::default()
    });
    let reaction = Kind::Reaction(pb::Reaction {
        target: 5,
        emoji: ":moose:".into(),
        custom: Some(emoji),
        target_ref: vec![6; 16],
        ..Default::default()
    });
    let edit = Kind::Edit(pb::Edit {
        target: 5,
        body: "see https://home.example/a now".into(),
        previews: vec![preview],
        target_ref: vec![6; 16],
        ..Default::default()
    });
    let pins = Kind::Pins(pb::PinList {
        messages: vec![pb::PinnedMessage {
            id: 5,
            hash: vec![7; 32],
        }],
    });
    let command = Kind::Text(pb::Text {
        body: "/roll".into(),
        command: Some(pb::Command {
            bot: people()[5].id(),
            sealed: vec![8; 90],
        }),
        ..Default::default()
    });
    let newest: Signed = start(COMMUNITY).entries.last().expect("a log").clone();
    let carrying = sealed(pb::SealedBody {
        content: Some(text("hello")),
        key_commitment: vec![1],
        gossip: Some(newest),
        names_key: vec![5; 32],
        newest_names_key: vec![7; 32],
        profile: in_room(pb::MemberProfile {
            identity_document: None,
            binding: Some(
                people()[1]
                    .key
                    .sign(Purpose::MemberBinding, binding(1, 1).encode_to_vec()),
            ),
        }),
        token_key: vec![6; 32],
        tokens_ended: Some(3),
        ..Default::default()
    });
    let measured = Kind::Measurements(pb::Measurements {
        at: 100_000,
        round_trips: vec![pb::RoundTrip {
            domain: "home.example".into(),
            ms: 20,
        }],
        activity_weight: 3,
    });
    let file = pb::LibraryFile {
        file: Some(pb::Attachment {
            blob: vec![1; 16],
            read_secret: vec![2; 32],
            key: vec![3; 32],
            name: "app.bin".into(),
            size: 1000,
            ..Default::default()
        }),
        sha256: vec![4; 32],
    };
    let item = Kind::Text(pb::Text {
        title: "Builds".into(),
        body: "what it is".into(),
        library_item: Some(pb::LibraryItem {
            kind: pb::LibraryKind::Releases.into(),
        }),
        ..Default::default()
    });
    let version = Kind::Text(pb::Text {
        title: "1.0".into(),
        thread: 9,
        thread_hash: vec![4; 32],
        library_version: Some(pb::LibraryVersion {
            files: Some(pb::LibraryFiles {
                files: vec![file.clone()],
                list: None,
            }),
            ..Default::default()
        }),
        ..Default::default()
    });
    let addition = Kind::Text(pb::Text {
        thread: 9,
        thread_hash: vec![4; 32],
        library_addition: Some(pb::LibraryAddition {
            version: 5,
            version_ref: vec![6; 16],
            files: Some(pb::LibraryFiles {
                files: vec![],
                list: file.file,
            }),
        }),
        ..Default::default()
    });
    let withdrawal = Kind::Edit(pb::Edit {
        target: 5,
        title: "1.0".into(),
        target_ref: vec![6; 16],
        library: Some(pb::LibraryEdit {
            pre_release: true,
            withdrawn: true,
            reason: "crashes".into(),
        }),
        ..Default::default()
    });
    let poll = Kind::Text(pb::Text {
        body: "where to?".into(),
        poll: Some(pb::Poll {
            options: vec!["north".into(), "south".into()],
            several: true,
            ends_at: 200_000,
        }),
        ..Default::default()
    });
    let vote = Kind::PollVote(pb::PollVote {
        target: 5,
        target_ref: vec![6; 16],
        choices: vec![1],
    });
    let one = |tag: u8, bytes: Vec<u8>| input(&[], &[(tag, bytes)]);
    vec![
        ("item", one(LIVE, holding(item))),
        ("version", one(LIVE, holding(version))),
        ("addition", one(LIVE, holding(addition))),
        ("withdrawal", one(LIVE, holding(withdrawal))),
        ("text", one(LIVE, holding(full.clone()))),
        ("thread", one(LIVE + KINDS, holding(thread))),
        ("reaction", one(LIVE + KINDS, holding(reaction))),
        ("edit", one(LIVE, holding(edit))),
        ("poll", one(LIVE, holding(poll))),
        ("vote", one(LIVE + KINDS, holding(vote))),
        ("pins", one(LIVE, holding(pins))),
        ("command", one(LIVE, holding(command))),
        ("carrying", one(LIVE + KINDS, carrying)),
        ("measurements", one(LIVE + KINDS, holding(measured))),
        ("history", one(HISTORY, holding(full))),
        ("plain", one(PLAIN, vec![10, 2, 10, 0])),
        (
            "envelope",
            one(
                ENVELOPE,
                pb::Envelope {
                    group_id: 7u64.to_be_bytes().to_vec(),
                    epoch: 1,
                    nonce: vec![0; 24],
                    ciphertext: vec![0; 64],
                    key_mark: vec![1; 32],
                }
                .encode_to_vec(),
            ),
        ),
    ]
}

pub fn keyring() -> Seeds {
    let page = |keys: &[(u64, [u8; 32])]| {
        let keys = keys.iter().map(|&(epoch, key)| pb::EpochKey {
            epoch,
            key: key.to_vec(),
        });
        pb::Keyring {
            keys: keys.collect(),
        }
        .encode_to_vec()
    };
    let stored = |epoch: u8, key: u8| {
        [
            vec![epoch, key],
            holding(Kind::Text(pb::Text {
                body: "older".into(),
                ..Default::default()
            })),
        ]
        .concat()
    };
    let ask = pb::KeyringRequest {
        seal_key: vec![9; 32],
        before_epoch: Some(3),
        not_from: vec![people()[2].id()],
        for_names: false,
        epochs: vec![],
    };
    let by = |who: u8, kind: u8| kind + KEYRING_KINDS * who;
    vec![
        (
            "page",
            input(&[], &[(by(0, PAGE), page(&[(5, [50; 32]), (6, [60; 32])]))]),
        ),
        (
            "held already",
            input(
                &[],
                &[(by(0, PAGE), page(&[(2, [1; 32]), (3, older_key(3))]))],
            ),
        ),
        (
            "two offers",
            input(
                &[],
                &[
                    (by(0, PAGE), page(&[(5, [50; 32])])),
                    (by(2, PAGE), page(&[(5, [51; 32])])),
                    (by(2, STORED), stored(5, 50)),
                    (by(0, STORED), stored(5, 51)),
                ],
            ),
        ),
        (
            "of now",
            input(&[], &[(by(0, PAGE), page(&[(10, [1; 32]), (11, [2; 32])]))]),
        ),
        (
            "by a stranger",
            input(&[], &[(by(3, PAGE), page(&[(5, [50; 32])]))]),
        ),
        ("box", input(&[], &[(by(0, BOX), vec![1; 90])])),
        (
            "delivery",
            input(
                &[],
                &[(
                    by(0, DELIVERY),
                    pb::KeyringDelivery {
                        device_key: people()[1].device.public().to_vec(),
                        request_seal_key: vec![1; 32],
                        sealed_keyring: vec![2; 80],
                    }
                    .encode_to_vec(),
                )],
            ),
        ),
        (
            "request",
            input(&[], &[(by(0, REQUEST), ask.encode_to_vec())]),
        ),
    ]
}
