//! Identity documents, device certificates, rotations and recovery changes.

use moose_crypto::keys::Purpose;
use moose_identity::identity::{
    Compared, Held, KnownIdentity, compare, device_starts, fork_winner, merge_fork,
    verify_device_certificate, verify_document, verify_rotation,
};
use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed};

use crate::people::{self, SPARE, people, person};
use crate::reach::{reached, read};
use crate::records::Records;

pub const DOCUMENT: u8 = 0;
pub const CERTIFICATE: u8 = 1;
pub const ROTATION: u8 = 2;
pub const RECOVERY: u8 = 3;
/// A `Signed` as it is, taken as each of these.
pub const SIGNED: u8 = 4;
const KINDS: u8 = 5;

/// Each record is something about one identity, in the order it is heard.
pub fn identity(data: &[u8]) {
    let mut known: Option<KnownIdentity> = None;
    let mut documents: Vec<Signed> = vec![];
    let (mut statements, mut changes): (Vec<Signed>, Vec<Signed>) = (vec![], vec![]);
    for (tag, bytes) in Records(data).take(16) {
        let mut signed = match tag % KINDS {
            SIGNED => Signed::decode(bytes).unwrap_or_default(),
            // The next recovery key signs where the tag says so.
            kind => Signed {
                body: bytes.to_vec(),
                signature: if kind >= ROTATION && tag / KINDS % 2 == 1 {
                    vec![0]
                } else {
                    vec![]
                },
                second: Vec::new(),
            },
        };
        match tag % KINDS {
            DOCUMENT => people::document(&mut signed),
            CERTIFICATE => people::by_identity(
                &mut signed,
                Purpose::DeviceCertificate,
                |c: &pb::DeviceCertificate| &c.identity_key,
            ),
            ROTATION => people::rotation(&mut signed),
            RECOVERY => people::recovery_change(&mut signed),
            _ => {}
        }
        match tag % KINDS {
            ROTATION => statements.push(signed.clone()),
            RECOVERY => changes.push(signed.clone()),
            SIGNED => {
                statements.push(signed.clone());
                changes.push(signed.clone());
            }
            _ => {}
        }
        if let Ok(document) = verify_document(&signed) {
            let starts = device_starts(&signed).expect("it verified before");
            for (device, _) in &starts {
                assert!(document.device(device).is_ok(), "of a device it lists");
                reached("device start");
            }
            let mut encoded_again = signed.clone();
            encoded_again.body = pb::IdentityDocument::decode(signed.body.as_slice())
                .expect("it was read")
                .encode_to_vec();
            if let Some(owner) = person(document.identity_key.as_bytes()) {
                encoded_again = owner
                    .key
                    .sign(Purpose::IdentityDocument, encoded_again.body);
                let again = verify_document(&encoded_again).expect("it verified before");
                assert_eq!(again.devices, document.devices);
                assert_eq!(again.revoked, document.revoked);
                assert_eq!(again.address, document.address);
            }
            match &mut known {
                Some(known) => {
                    let _ = read("next document", known.offer_document(&signed));
                    let _ = known.follows_from(&document);
                }
                None => known = read("document", KnownIdentity::first_seen(&signed)).ok(),
            }
            documents.push(signed.clone());
        }
        let owner = people()[0].key.public();
        let _ = read("certificate", verify_device_certificate(&owner, &signed));
        if let Some(known) = &mut known {
            let _ = read("rotation", verify_rotation(&known.recovery(), &signed));
            let _ = known.offer_rotation(&signed);
            let _ = read("recovery change", known.offer_recovery_change(&signed));
            let _ = (known.key_history(), known.document_is_current());
        }
    }
    whose(&statements, &changes);
    for pair in documents.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let winner = fork_winner(a, b);
        assert_eq!(winner, fork_winner(b, a), "each side keeps another");
        let owner = verify_document(a).expect("it verified before").identity_key;
        if let Some(owner) = person(owner.as_bytes())
            && let Ok(merged) = merge_fork(&owner.key, a, b)
        {
            verify_document(&merged).expect("a merged document verifies");
            reached("merged");
        }
    }
}

/// Whether a key seen is taken for that of someone known, by what a home and
/// others say of it: never without a statement that moves the one to the
/// other.
fn whose(statements: &[Signed], changes: &[Signed]) {
    let me = &people()[0];
    let held = Held {
        key: me.key.public(),
        recovery: me.recovery.signing_key().public(),
        changes: vec![],
    };
    for (n, by) in [
        (0, &me.recovery),
        (SPARE, &me.next_recovery),
        (SPARE, &me.recovery),
    ] {
        let seen = Held {
            key: people()[n].key.public(),
            recovery: by.signing_key().public(),
            changes: changes.to_vec(),
        };
        match compare(&held, &seen, statements, &[]) {
            Compared::Same | Compared::Moved => {
                let moves = statements.iter().any(|s| {
                    pb::RotationStatement::decode(s.body.as_slice())
                        .is_ok_and(|s| s.old_identity_key == held.key.to_vec())
                });
                assert!(n == 0 || moves, "another's key is taken for theirs");
                reached(if n == 0 { "same person" } else { "moved on" });
            }
            Compared::Unsettled(keys) => assert!(!keys.is_empty()),
            Compared::Differs => {}
        }
        let nobody = compare(&held, &seen, &[], &[held.key, seen.key]);
        assert!(!matches!(nobody, Compared::Unsettled(_)), "asked for again");
    }
}
