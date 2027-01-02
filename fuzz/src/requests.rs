//! What anyone may send a server before it knows who they are, and what an
//! account's app sends it.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_crypto::keys::Purpose;
use moose_mls_wire::encryption::{key_package_owner, key_package_ref};
use moose_proto::Message;
use moose_proto::v1 as pb;
use moose_server::{delivery, fuzzing};

use crate::items::signed_item;
use crate::people::{self, Person, people};
use crate::reach::reached;
use crate::records::Records;
use crate::server::NOW;

/// An `Auth`, the challenge signed by its device.
pub const SIGN_IN: u8 = 0;
/// A `TokenPayment` for as many as the tag says.
pub const PAYMENT: u8 = 1;
/// A request's JSON after a byte that says which.
pub const BODY: u8 = 2;
/// A change of a vault.
pub const VAULT: u8 = 3;
/// An `InboxItem` its sender signs and posts.
pub const ITEM: u8 = 4;
/// A post or a linked device's message as it is.
pub const POSTED: u8 = 5;
/// What OPAQUE seals; which is in the tag.
pub const PASSWORD: u8 = 6;
/// A `PublishKeyPackages`.
pub const PACKAGES: u8 = 7;
pub const KINDS: u8 = 8;

pub const NONCE: [u8; 32] = [1; 32];
pub const HERE: &str = "home.example";

fn by_device(key: &[u8]) -> Option<&'static Person> {
    people()
        .iter()
        .find(|p| p.device.public().as_bytes() == key)
}

pub fn requests(data: &[u8]) {
    for (tag, bytes) in Records(data).take(8) {
        let choice = tag / KINDS;
        match tag % KINDS {
            SIGN_IN => sign_in(bytes),
            PAYMENT => {
                if let Ok(payment) = pb::TokenPayment::decode(bytes)
                    && let Some(shown) = fuzzing::payment(&payment, usize::from(choice))
                {
                    assert_eq!(shown, usize::from(choice));
                    reached("payment");
                }
                if fuzzing::uploader(bytes) {
                    reached("uploader");
                }
            }
            BODY => {
                if let Some((&which, body)) = bytes.split_first() {
                    let (name, read) = fuzzing::BODIES[usize::from(which) % fuzzing::BODIES.len()];
                    if let Some(written) = read(body) {
                        assert!(read(&written).is_some(), "{name} isn't read as written");
                        reached(name);
                    }
                    if name == "Quiet"
                        && let Some(until) = fuzzing::quiet_ends(body)
                    {
                        // PostgreSQL's times end in the year 294276.
                        assert!((0..9_224_318_016_000).contains(&until));
                        reached("quiet until");
                    }
                }
            }
            VAULT => {
                if fuzzing::vault(bytes).is_some() {
                    reached("vault");
                }
            }
            ITEM => {
                let item = B64.encode(signed_item(bytes).encode_to_vec());
                let post = serde_json::json!({ "item": item }).to_string();
                if fuzzing::inbox_post(post.as_bytes(), NOW).is_some() {
                    reached("inbox post");
                }
            }
            POSTED => {
                fuzzing::inbox_post(bytes, NOW);
                if fuzzing::link_message(bytes).is_some() {
                    reached("link message");
                }
            }
            PASSWORD => {
                if fuzzing::password_message(choice, bytes) {
                    reached("password message");
                }
            }
            _ => {
                if let Ok(p) = pb::PublishKeyPackages::decode(bytes)
                    && delivery::check_key_packages(&p.packages, &p.last_resort).is_ok()
                {
                    for package in &p.packages {
                        let _ = (key_package_ref(package), key_package_owner(package));
                    }
                    reached("packages");
                }
            }
        }
    }
}

fn sign_in(bytes: &[u8]) {
    let Ok(mut auth) = pb::Auth::decode(bytes) else {
        return;
    };
    auth.identity_document.iter_mut().for_each(people::document);
    if let (Some(who), Some(challenge)) =
        (by_device(&auth.device_key), &mut auth.challenge_signature)
    {
        let said = std::mem::take(&mut challenge.body);
        *challenge = who.device.sign(Purpose::LoginChallenge, said);
    }
    if let Some((_, device)) = fuzzing::login(HERE, &NONCE, &auth) {
        assert_eq!(device.to_vec(), auth.device_key);
        reached("sign-in");
        for (here, nonce) in [(HERE, [2; 32]), ("other.example", NONCE)] {
            let replayed = fuzzing::login(here, &nonce, &auth);
            assert!(replayed.is_none(), "a sign-in serves twice");
        }
    }
}
