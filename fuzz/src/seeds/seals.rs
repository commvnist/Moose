use moose_proto::Message;
use moose_proto::v1::member_status::State;
use moose_proto::v1::{self as pb};
use sha2::{Digest, Sha256};

use super::{Seeds, input};
use crate::seals::{
    DETAILS, FILE, ITEM, KINDS, LINK, LOCK, NAME, PIECE, RENEWED, SEALED, SIZES, STATUS, STEPS,
    VAULT_RECOVERY, padded,
};

pub fn sealed() -> Seeds {
    let name = |text: &str| padded(text.as_bytes(), 64);
    // Form, lengths, part, parts, counter and hash, as a vault's pieces have
    // them (`moose_identity::pieces`).
    let piece = [
        &[1, 7, 0, 0, 1, 0][..],
        &3u64.to_le_bytes(),
        &Sha256::digest(b"[]"),
        &[2, 0],
        b"friends[]",
    ]
    .concat();
    let status = pb::MemberStatus {
        changed_at: 100_000_000,
        raised: 40_000_000,
        state: State::DoNotDisturb as i32,
        state_until: 200_000,
        emoji: "\u{1f98c}".into(),
        text: "At lunch".into(),
        text_until: 150_000,
        own_text: true,
        ..Default::default()
    };
    // The name is under the first key; the link has the third.
    let step = |to: u8, from: u8| pb::NamesKeyStep {
        key_id: vec![to],
        older: vec![pb::OlderKey {
            key_id: vec![from],
            sealed: vec![],
        }],
    };
    let preview = pb::InvitePreview {
        sealed_name: b"\0Friends".to_vec(),
        names_steps: vec![step(2, 1), step(1, 0)],
        ..Default::default()
    };
    let sizes = [1000, moose_e2ee::attachment::padme(1000)].map(u64::to_le_bytes);
    let lock = [&8u32.to_le_bytes()[..], &[1, 0, 0, 0, 1, 0, 0, 0], &[7; 16]].concat();
    // When, from which lists, and a name with its length before it.
    let mut details = [
        &100_000u64.to_le_bytes()[..],
        &3u64.to_le_bytes(),
        &[6],
        b"Laptop",
    ]
    .concat();
    details.resize(41, 0);
    let secret = |n: u64| [&n.to_be_bytes()[..], &[n as u8; 32]].concat();
    let secrets = [secret(2), secret(1)].concat();
    let all = |fields: &[u8]| {
        let records = fields.iter().map(|f| (NAME + f * KINDS, name("one")));
        input(&[30, 0, 1], &records.collect::<Vec<_>>())
    };
    let one = |tag: u8, bytes: Vec<u8>| input(&[30, 0, 1], &[(tag, bytes)]);
    vec![
        ("channel name", one(NAME + 2 * KINDS, name("general"))),
        ("nickname", one(NAME + 5 * KINDS, name("Ada"))),
        ("other names", all(&[0, 1, 3, 4])),
        ("automod", all(&[11])),
        ("reasons and keys", all(&[6, 7, 8])),
        ("status", one(STATUS + KINDS, status.encode_to_vec())),
        (
            "name over steps",
            one(STEPS + 2 * KINDS, preview.encode_to_vec()),
        ),
        ("name too long", one(NAME, name("a")[..4].to_vec())),
        ("vault item", one(ITEM, b"{}".to_vec())),
        ("vault piece", one(PIECE, piece)),
        ("vault key", one(VAULT_RECOVERY, vec![1; 32])),
        (
            "vault renewed",
            one(
                RENEWED + KINDS,
                [&[1; 32][..], &[0, 0, 0, 0, 0, 0, 0, 2]].concat(),
            ),
        ),
        ("details", one(DETAILS + KINDS, details)),
        ("secrets", one(SEALED, secrets)),
        ("link", one(LINK, vec![1; 40])),
        ("file", one(FILE, vec![1; 100])),
        ("sizes", one(SIZES, sizes.concat())),
        ("lock", one(LOCK, lock)),
        ("sealed", one(SEALED, vec![1; 100])),
    ]
}
