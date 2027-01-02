//! Messages, and the keys members hand each other for older ones.

use std::cell::RefCell;

use moose_client::{library, mentions, rich};
use moose_crypto::keys::Purpose;
use moose_e2ee::encryption::{EncryptionError, Opened, key_commitment, verify_sealed};
use moose_identity::member::read_profile;
use moose_log::gossip::Heard;
use moose_proto::Message;
use moose_proto::v1::{self as pb};

use crate::group::{CHANNEL, HISTORY_START, OLDER, Small, older_key};
use crate::people::{self, PEOPLE, Person, people};
use crate::reach::{reached, read, variant};
use crate::records::Records;
use crate::sealing::{NONCE, boxed, sealed};

fn small<R>(use_it: impl FnOnce(&mut Small) -> R) -> R {
    thread_local! {
        static SMALL: RefCell<Small> = RefCell::new(Small::new());
    }
    SMALL.with_borrow_mut(use_it)
}

/// A `Sealed` with what `who` leaves out: where it was sent, the certificate
/// and the signatures. A commitment of one byte stands for that of `key`.
pub fn signed(who: &Person, place: (u64, u64), key: &[u8; 32], bytes: &[u8]) -> Vec<u8> {
    let Ok(mut all) = pb::Sealed::decode(bytes) else {
        return bytes.to_vec();
    };
    let certificate = all
        .device_certificate
        .get_or_insert_with(|| who.certificate());
    people::by_identity(
        certificate,
        Purpose::DeviceCertificate,
        |c: &pb::DeviceCertificate| &c.identity_key,
    );
    if let Some(body) = &mut all.body
        && body.signature.is_empty()
    {
        if let Ok(mut inner) = pb::SealedBody::decode(body.body.as_slice()) {
            if inner.group_id.is_empty() {
                (inner.group_id, inner.epoch) = (place.0.to_be_bytes().to_vec(), place.1);
            }
            if inner.key_commitment.len() == 1 {
                inner.key_commitment = key_commitment(key).to_vec();
            }
            body.body = inner.encode_to_vec();
        }
        *body = who
            .device
            .sign(Purpose::Message, std::mem::take(&mut body.body));
    }
    all.encode_to_vec()
}

/// `plain` sealed as a message of a channel at an epoch.
pub fn envelope((channel, epoch): (u64, u64), key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    let group_id = channel.to_be_bytes().to_vec();
    let aad = [b"moose.v1 envelope", &group_id[..], &epoch.to_be_bytes()].concat();
    pb::Envelope {
        ciphertext: sealed(key, &aad, plain),
        group_id,
        epoch,
        nonce: NONCE.to_vec(),
        key_mark: moose_e2ee::encryption::key_mark(key, &NONCE).to_vec(),
    }
    .encode_to_vec()
}

/// What a message record holds; who sends it is in the rest of its tag.
pub const LIVE: u8 = 0;
pub const HISTORY: u8 = 1;
/// The envelope's plaintext as it is.
pub const PLAIN: u8 = 2;
/// The envelope as it is.
pub const ENVELOPE: u8 = 3;
pub const KINDS: u8 = 4;

pub fn message(data: &[u8]) {
    small(|small| {
        small.reset_older(&[1, 2, 3]);
        let now = small.seconds.channel_epoch(CHANNEL).expect("it is carried");
        let held = small.seconds.channel_keys(CHANNEL);
        let live = held.iter().find(|k| k.epoch == now).expect("it is derived");
        for (tag, bytes) in Records(data).take(8) {
            let who = &people()[usize::from(tag / KINDS) % PEOPLE];
            let (place, key) = match tag % KINDS {
                HISTORY => ((OLDER, 2), older_key(2)),
                _ => ((CHANNEL, now), live.key),
            };
            let bytes = match tag % KINDS {
                LIVE | HISTORY => envelope(place, &key, &signed(who, place, &key, bytes)),
                PLAIN => envelope(place, &key, bytes),
                _ => bytes.to_vec(),
            };
            // A release's list of files, as it is fetched.
            let _ = library::read_list(&bytes);
            let opened = small.seconds.open_live(&bytes, 1);
            if let Ok(live) = &opened {
                assert_eq!((live.channel, live.epoch), place);
                reached("opened live");
            }
            for opened in [
                opened,
                read("opened", small.seconds.open(&bytes)),
                read("opened older", small.seconds.open_history(&bytes, place.1)),
            ]
            .into_iter()
            .flatten()
            {
                shows(&opened);
            }
            if let Ok(plain) = small.seconds.sealed_plaintext(&bytes) {
                let _ = read("verified", verify_sealed(&plain));
            }
        }
    });
}

/// What the app makes of an opened message.
fn shows(opened: &Opened) {
    if let Some(kind) = &opened.content.kind {
        reached(variant(kind));
    }
    let _ = read("checked", rich::check(&opened.content));
    if let Some(shown) = rich::shown(&opened.content) {
        let _ = mentions::wake_hints(&shown.text);
        reached("shown");
    }
    if let Some(gossip) = &opened.gossip {
        let _ = read("gossip", Heard::gossiped(gossip));
    }
    if read_profile(&opened.profile).is_ok() {
        reached("profile");
    }
}

/// What a keyring record holds.
pub const PAGE: u8 = 0;
/// A page's seal and all.
pub const BOX: u8 = 1;
pub const DELIVERY: u8 = 2;
/// A `Sealed` stored at one of the older epochs; its first two bytes are the
/// epoch and the key's.
pub const STORED: u8 = 3;
pub const REQUEST: u8 = 4;
pub const KEYRING_KINDS: u8 = 5;

pub fn keyring(data: &[u8]) {
    small(|small| {
        small.reset_older(&[1, 2, 3]);
        let mine = people()[1].device.public().to_vec();
        let (secret, asked) = small.second.keyring_request();
        let Some(pb::content::Kind::KeyringRequest(ask)) = asked.kind else {
            unreachable!("a request is one");
        };
        let to: [u8; 32] = ask.seal_key.as_slice().try_into().expect("32 bytes");
        for (tag, bytes) in Records(data).take(8) {
            let who = &people()[usize::from(tag / KEYRING_KINDS) % PEOPLE];
            let delivery = |sealed_keyring| pb::KeyringDelivery {
                device_key: mine.clone(),
                request_seal_key: to.to_vec(),
                sealed_keyring,
            };
            let deliver = |small: &mut Small, delivery| {
                let held = confirmed(small);
                let content = pb::content::Kind::KeyringDelivery(delivery);
                let taken = small.second.accept_keyring_page(
                    &mut small.seconds,
                    &secret,
                    &opened(who, content),
                    &small.readers,
                );
                let entitled = small.readers.history.contains(&who.key.public());
                assert!(taken.is_err() || entitled, "a stranger's keys were taken");
                still_held(small, &held);
                if taken.is_ok_and(|taken| taken.added > 0) {
                    reached("page taken");
                }
            };
            match tag % KEYRING_KINDS {
                PAGE => deliver(small, delivery(boxed(b"moose.v1 keyring", &to, bytes))),
                BOX => deliver(small, delivery(bytes.to_vec())),
                DELIVERY => {
                    if let Ok(whole) = pb::KeyringDelivery::decode(bytes) {
                        deliver(small, whole);
                    }
                }
                STORED => {
                    let Some((&[epoch, key], bytes)) = bytes.split_first_chunk() else {
                        continue;
                    };
                    let place = (OLDER, u64::from(epoch) % HISTORY_START);
                    let key = [key; 32];
                    let stored = envelope(place, &key, &signed(who, place, &key, bytes));
                    let held = confirmed(small);
                    let _ = read("opened older", small.seconds.open_history(&stored, place.1));
                    still_held(small, &held);
                    let _ = small.seconds.vouchers(OLDER, place.1);
                }
                _ => {
                    if let Ok(ask) = pb::KeyringRequest::decode(bytes) {
                        let request = opened(who, pb::content::Kind::KeyringRequest(ask));
                        let _ = small
                            .second
                            .answers_claimed_request(&request, &small.readers);
                        let answer: Result<_, EncryptionError> = small.second.answer_keyring(
                            &small.seconds,
                            &request,
                            &small.readers,
                            1,
                        );
                        let answer = read("answered", answer);
                        assert!(
                            answer.is_err() || small.readers.history.contains(&who.key.public())
                        );
                    }
                }
            }
        }
    });
}

/// The confirmed keys of the older channel.
fn confirmed(small: &Small) -> Vec<(u64, [u8; 32])> {
    let held = small.seconds.channel_keys(OLDER);
    let confirmed = held.iter().filter(|k| k.is_confirmed());
    confirmed.map(|k| (k.epoch, k.key)).collect()
}

fn still_held(small: &Small, before: &[(u64, [u8; 32])]) {
    let now = confirmed(small);
    assert!(
        before.iter().all(|key| now.contains(key)),
        "a confirmed key was replaced"
    );
}

fn opened(who: &Person, kind: pb::content::Kind) -> Opened {
    Opened {
        channel: OLDER,
        identity: who.key.public(),
        device: who.device.public(),
        epoch: HISTORY_START,
        sent_at: 0,
        content: pb::Content { kind: Some(kind) },
        gossip: None,
        id: [0; 32],
        body_id: [0; 32],
        nonce: vec![0; 16],
        names_key: None,
        newest_names_key: None,
        profile: vec![],
        sealed_profile: vec![],
        token_key: None,
        tokens_ended: None,
        secret: 0,
        disappears_after: 0,
    }
}
