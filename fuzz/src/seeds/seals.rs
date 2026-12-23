use moose_proto::Message;
use moose_proto::v1 as pb;

use super::{Seeds, input};
use crate::people::{people, unsigned};
use crate::seals::{
    FILE, ITEM, KINDS, LINK, LOCK, MEMBER_RECOVERY, NAME, PROFILE, SEALED, SIZES, VAULT_RECOVERY,
};

pub fn sealed() -> Seeds {
    let name = |text: &str| {
        let mut plain = (text.len() as u32).to_be_bytes().to_vec();
        plain.extend(text.as_bytes());
        plain.resize(64, 0);
        plain
    };
    let profile = pb::MemberProfile {
        identity_document: Some(unsigned(&people()[0].document(1))),
        binding: Some(unsigned(&pb::MemberBinding {
            identity_key: people()[0].id(),
            member_key: people()[1].id(),
        })),
    };
    let sizes = [1000, moose_core::attachment::padme(1000)].map(u64::to_le_bytes);
    let lock = [&8u32.to_le_bytes()[..], &[1, 0, 0, 0, 1, 0, 0, 0], &[7; 16]].concat();
    let all = |fields: &[u8]| {
        let records = fields.iter().map(|f| (NAME + f * KINDS, name("one")));
        input(&[30, 0, 1], &records.collect::<Vec<_>>())
    };
    let one = |tag: u8, bytes: Vec<u8>| input(&[30, 0, 1], &[(tag, bytes)]);
    vec![
        ("channel name", one(NAME + 2 * KINDS, name("general"))),
        ("nickname", one(NAME + 5 * KINDS, name("Ada"))),
        ("other names", all(&[0, 1, 3, 4])),
        ("reasons and keys", all(&[6, 7, 8, 9])),
        ("name too long", one(NAME, name("a")[..4].to_vec())),
        ("profile", one(PROFILE, profile.encode_to_vec())),
        ("vault item", one(ITEM, b"{}".to_vec())),
        ("vault key", one(VAULT_RECOVERY, vec![1; 32])),
        ("member key", one(MEMBER_RECOVERY, vec![1; 32])),
        ("link", one(LINK, vec![1; 40])),
        ("file", one(FILE, vec![1; 100])),
        ("sizes", one(SIZES, sizes.concat())),
        ("lock", one(LOCK, lock)),
        ("sealed", one(SEALED, vec![1; 100])),
    ]
}
