use moose_crypto::keys::verification_code;
use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed};

use super::{Seeds, input};
use crate::identities::{CERTIFICATE, DOCUMENT, RECOVERY, ROTATION, SIGNED};
use crate::people::{people, unsigned};

/// Has the next recovery key sign.
const NEXT: u8 = 5;

pub fn identity() -> Seeds {
    let me = &people()[0];
    let document = |version, change: &dyn Fn(&mut pb::IdentityDocument)| {
        let mut document = me.document(version);
        change(&mut document);
        document.encode_to_vec()
    };
    let first = (DOCUMENT, document(1, &|_| {}));
    let rotation = |to: usize| {
        pb::RotationStatement {
            old_identity_key: me.id(),
            new_identity_key: people()[to].id(),
            issued_at: 5,
        }
        .encode_to_vec()
    };
    let recovery = pb::RecoveryChange {
        identity_key: me.id(),
        new_recovery: Some(me.next_recovery.public()),
        issued_at: 6,
    };
    let other = unsigned(&pb::DeviceCertificate {
        identity_key: me.id(),
        device_key: people()[1].device.public().to_vec(),
        label: "Phone".into(),
        issued_at: 2,
    });
    // A field of its own in what else is a certificate.
    let start = pb::DeviceStart {
        saved_lists: Some(vec![7; 48]),
        details: Some(vec![7; 73]),
    };
    let started = Signed {
        body: [other.body.clone(), start.encode_to_vec()].concat(),
        signature: vec![],
    };
    vec![
        (
            "device start",
            input(
                &[],
                &[(DOCUMENT, document(1, &|d| d.devices.push(started.clone())))],
            ),
        ),
        (
            "highest version",
            input(
                &[],
                &[
                    (DOCUMENT, document(u64::MAX, &|_| {})),
                    (
                        DOCUMENT,
                        document(u64::MAX, &|d| d.display_name = "Else".into()),
                    ),
                ],
            ),
        ),
        (
            "versions",
            input(
                &[],
                &[
                    first.clone(),
                    (DOCUMENT, document(2, &|d| d.display_name = "Else".into())),
                    (
                        DOCUMENT,
                        document(2, &|d| {
                            d.revoked_devices = vec![vec![9; 32]];
                            d.devices.push(other.clone());
                        }),
                    ),
                ],
            ),
        ),
        (
            "moved",
            input(
                &[],
                &[
                    first.clone(),
                    (
                        DOCUMENT,
                        document(2, &|d| {
                            d.moved_from =
                                std::mem::replace(&mut d.address, "me@other.example".into());
                        }),
                    ),
                    (DOCUMENT, document(2, &|_| {})),
                ],
            ),
        ),
        (
            "certificate",
            input(&[], &[(CERTIFICATE, other.body.clone())]),
        ),
        (
            "rotated",
            input(
                &[],
                &[
                    first.clone(),
                    (ROTATION, rotation(6)),
                    (DOCUMENT, people()[6].document(1).encode_to_vec()),
                ],
            ),
        ),
        (
            "two rotations",
            input(
                &[],
                &[
                    first.clone(),
                    (ROTATION, rotation(6)),
                    (ROTATION, rotation(7)),
                ],
            ),
        ),
        (
            "recovery",
            input(
                &[],
                &[
                    first.clone(),
                    (RECOVERY, recovery.encode_to_vec()),
                    (
                        DOCUMENT,
                        document(2, &|d| {
                            d.recovery = recovery.new_recovery.clone();
                            d.recovery_changes = vec![unsigned(&recovery)];
                        }),
                    ),
                    (ROTATION + NEXT, rotation(6)),
                    (ROTATION, rotation(6)),
                ],
            ),
        ),
        (
            "signed",
            input(&[], &[(SIGNED, me.signed_document(1).encode_to_vec())]),
        ),
    ]
}

pub fn texts() -> Seeds {
    let [a, b] = [0, 1].map(|n: usize| people()[n].key.public());
    let hex: String = a.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    let text = |t: &str| t.as_bytes().to_vec();
    vec![
        ("address", text(" Ada.L-1@Chat.example.org:8443")),
        ("host", text("xn--bcher-kva.example:443")),
        ("name", text("Ada Lovelace \u{e9}\u{4e2d}")),
        ("account name", text("ada.l-1")),
        ("recovery key", text(&people()[0].recovery.to_display())),
        ("friends' code", text("0abc-DEFG hijk-Lmno pqrs-TVWX")),
        ("safety code", text(&verification_code(&a, &b))),
        (
            "mentions",
            text(&format!("hi <@{hex}> and <@&12> @everyone, @here!")),
        ),
        ("hex", text(&hex)),
        (
            "invite",
            text("https://home.example/join#AQEBAQEBAQEBAQEBAQEBAQE"),
        ),
    ]
}
