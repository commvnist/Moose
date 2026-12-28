//! How a device in a call gives its frame keys to another
//! (docs/design/0014-call-keys.md).
//!
//! A listener asks a giver with a signed public key made for that ask alone
//! ([`ask`]); the giver's signed answer ([`set_up`]) sets up a pair key with
//! HPKE's exporter. Every list of frame keys goes in a box under it
//! ([`Giving::seal`], [`Hearing::open`]), and the listener confirms what it
//! holds ([`Hearing::confirms`], [`Giving::is_confirmed`]). One direction, two
//! devices, one call: nothing here is shared with anybody else.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed};
use openmls_libcrux_crypto::Provider;
use openmls_traits::OpenMlsProvider as _;
use openmls_traits::crypto::OpenMlsCrypto as _;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use crate::community::{Hash, Id};
use crate::encryption::{CIPHERSUITE, HPKE_PUBLIC_KEY_BYTES};
use crate::keys::{PublicKey, Purpose, SigningKey, random_bytes};

/// Bytes in a frame key: AES-128-GCM's, the cipher LiveKit uses.
pub const KEY_BYTES: usize = 16;
/// LiveKit's key slots for each participant.
pub const SLOTS: u64 = 16;
/// The most frame keys in one list: the one in use and the next.
pub const KEYS_AT_ONCE: usize = 2;
/// The most bytes of what one device tells another at once.
pub const MESSAGE_MOST: usize = 4096;
/// To how many devices one request goes at most.
pub const REQUEST_MOST: usize = 500;

const SECRET_BYTES: usize = 32;
const INFO: &[u8] = b"moose.v1 call-setup\0";
/// What the exporter's secret is for: the first half seals the giver's boxes, the
/// second what the listener confirms.
const EXPORTED: &[u8] = b"moose.v1 call-key";

/// One stay in a call: made as a device joins it.
pub type Stay = [u8; 16];

/// LiveKit's key slot for frame key `number`.
pub fn slot(number: u64) -> u8 {
    (number % SLOTS) as u8
}

/// A call: the hash of its community's first entry, and the channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub community: Hash,
    pub channel: Id,
}

/// A device in a call, and whose it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Party {
    pub identity: PublicKey,
    pub device: PublicKey,
}

/// Why a message is no use. Nothing changes for whoever got it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("it isn't a message about a call's keys")]
    Malformed,
    #[error("its signature is not the device's")]
    Signature,
    #[error("it is about another call, or other devices")]
    Elsewhere,
    #[error("it answers another ask, which had this number")]
    Unasked(u64),
    #[error("it doesn't open")]
    Unopened,
    #[error("it is not newer than the last")]
    Old,
}

/// One frame key of a sender. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct FrameKey {
    pub number: u64,
    pub key: Zeroizing<[u8; KEY_BYTES]>,
}

impl FrameKey {
    pub fn new(number: u64) -> Self {
        Self {
            number,
            key: Zeroizing::new(random_bytes()),
        }
    }
}

impl std::fmt::Debug for FrameKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FrameKey({})", self.number)
    }
}

/// The frame keys of a sender that a listener may use now, by number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyList {
    pub keys: Vec<FrameKey>,
    /// Keys with lower numbers are void.
    pub void_below: u64,
}

fn provider() -> Provider {
    Provider::new().expect("the operating system's random source works")
}

fn hash_of(bytes: &[u8]) -> Result<Hash, Refused> {
    bytes.try_into().map_err(|_| Refused::Malformed)
}

/// An ask this device sent, until its answer comes.
pub struct Asked {
    /// As it is sent, each time it is.
    pub signed: Signed,
    pub number: u64,
    secret: Zeroizing<Vec<u8>>,
    digest: Hash,
    place: Place,
    listener: Party,
    giver: Party,
}

/// Asks `giver` for its frame keys, for `listener`, this device in its `stay`.
/// `number` is higher than in every ask to it before, and `head` the newest entry
/// of the log that this device holds.
pub fn ask(
    device: &SigningKey,
    place: Place,
    (listener, stay): (Party, Stay),
    giver: Party,
    number: u64,
    head: (Id, Hash),
) -> Asked {
    let seed = Zeroizing::new(random_bytes::<32>());
    let pair = provider()
        .crypto()
        .derive_hpke_keypair(CIPHERSUITE.hpke_config(), seed.as_ref())
        .expect("a pair comes of any 32 bytes");
    let body = pb::CallAsk {
        community: place.community.to_vec(),
        channel: place.channel,
        listener: listener.identity.to_vec(),
        listener_device: listener.device.to_vec(),
        stay: stay.to_vec(),
        giver: giver.identity.to_vec(),
        giver_device: giver.device.to_vec(),
        number,
        public_key: pair.public,
        head: head.0,
        head_hash: head.1.to_vec(),
    };
    let signed = device.sign(Purpose::CallAsk, body.encode_to_vec());
    Asked {
        digest: Sha256::digest(&signed.body).into(),
        signed,
        number,
        secret: Zeroizing::new(pair.private.to_vec()),
        place,
        listener,
        giver,
    }
}

/// Another device's ask, read and checked.
#[derive(Clone, Debug)]
pub struct Ask {
    pub listener: Party,
    pub stay: Stay,
    pub number: u64,
    /// The newest entry of the log that it holds.
    pub head: (Id, Hash),
    public_key: Vec<u8>,
    digest: Hash,
}

impl Ask {
    /// The ask `signed`, which came from `listener` to `giver`, this device.
    pub fn read(
        signed: &Signed,
        place: Place,
        listener: Party,
        giver: Party,
    ) -> Result<Self, Refused> {
        let body = (listener.device)
            .verify(Purpose::CallAsk, signed)
            .map_err(|_| Refused::Signature)?;
        let ask = pb::CallAsk::decode(body).map_err(|_| Refused::Malformed)?;
        let ours = ask.community == place.community
            && ask.channel == place.channel
            && ask.listener == listener.identity.to_vec()
            && ask.listener_device == listener.device.to_vec()
            && ask.giver == giver.identity.to_vec()
            && ask.giver_device == giver.device.to_vec()
            && listener.device != giver.device;
        if !ours {
            return Err(Refused::Elsewhere);
        }
        if ask.public_key.len() != HPKE_PUBLIC_KEY_BYTES {
            return Err(Refused::Malformed);
        }
        Ok(Self {
            listener,
            stay: (ask.stay.as_slice().try_into()).map_err(|_| Refused::Malformed)?,
            number: ask.number,
            head: (ask.head, hash_of(&ask.head_hash)?),
            public_key: ask.public_key,
            digest: Sha256::digest(body).into(),
        })
    }
}

/// What HPKE's secret is bound to.
fn info(setup: &pb::CallSetup) -> Vec<u8> {
    let bound = pb::CallSetup {
        kem_output: vec![],
        ..setup.clone()
    };
    [INFO, &bound.encode_to_vec()].concat()
}

/// The two ciphers of a pair: for the giver's boxes, and for what is confirmed.
struct Pair {
    boxes: ChaCha20Poly1305,
    confirms: ChaCha20Poly1305,
}

impl Pair {
    fn of(secret: &[u8]) -> Self {
        let (boxes, confirms) = secret.split_at(SECRET_BYTES);
        let cipher = |half| ChaCha20Poly1305::new_from_slice(half).expect("32 bytes of each");
        Self {
            boxes: cipher(boxes),
            confirms: cipher(confirms),
        }
    }

    /// Of one box always the same: its nonce serves for this alone.
    fn proof(&self, number: u64) -> Vec<u8> {
        (self.confirms)
            .encrypt(&nonce(number), [].as_slice())
            .expect("nothing at all seals")
    }
}

/// `number` as the last 8 of 12 bytes, big-endian.
fn nonce(number: u64) -> Nonce {
    let mut nonce = [0; 12];
    nonce[4..].copy_from_slice(&number.to_be_bytes());
    nonce.into()
}

/// The pair key by which this device gives another its frame keys.
pub struct Giving {
    pair: Pair,
    /// The ask it answers.
    pub ask: u64,
    /// The answer, as it is sent.
    pub setup: Signed,
    next: u64,
}

/// Answers `ask` for `giver`, this device in its `stay`.
pub fn set_up(
    device: &SigningKey,
    place: Place,
    (giver, stay): (Party, Stay),
    ask: &Ask,
) -> Result<Giving, Refused> {
    let mut setup = pb::CallSetup {
        community: place.community.to_vec(),
        channel: place.channel,
        listener: ask.listener.identity.to_vec(),
        listener_device: ask.listener.device.to_vec(),
        giver: giver.identity.to_vec(),
        giver_device: giver.device.to_vec(),
        stay: stay.to_vec(),
        number: ask.number,
        ask: ask.digest.to_vec(),
        kem_output: vec![],
    };
    let (sent, secret) = provider()
        .crypto()
        .hpke_setup_sender_and_export(
            CIPHERSUITE.hpke_config(),
            &ask.public_key,
            &info(&setup),
            EXPORTED,
            2 * SECRET_BYTES,
        )
        .map_err(|_| Refused::Malformed)?;
    setup.kem_output = sent;
    Ok(Giving {
        pair: Pair::of(&secret),
        ask: ask.number,
        setup: device.sign(Purpose::CallSetup, setup.encode_to_vec()),
        next: 0,
    })
}

impl Giving {
    /// `list` in the next box.
    pub fn seal(&mut self, list: &KeyList) -> pb::CallKeyBox {
        let number = self.next;
        // Never the same nonce twice: 2^64 boxes are never sent.
        self.next += 1;
        let list = pb::CallKeyList {
            keys: (list.keys.iter())
                .map(|k| pb::CallFrameKey {
                    number: k.number,
                    key: k.key.to_vec(),
                })
                .collect(),
            void_below: list.void_below,
        };
        let plain = Zeroizing::new(list.encode_to_vec());
        let sealed = (self.pair.boxes)
            .encrypt(&nonce(number), plain.as_slice())
            .expect("a short text in memory seals");
        pb::CallKeyBox {
            ask: self.ask,
            number,
            sealed,
        }
    }

    /// Whether the listener says so that it opened box `said.number`.
    pub fn is_confirmed(&self, said: &pb::CallKeyConfirmed) -> bool {
        said.ask == self.ask
            && (self.pair.confirms)
                .decrypt(&nonce(said.number), said.proof.as_slice())
                .is_ok()
    }
}

/// The pair key by which this device gets another's frame keys.
pub struct Hearing {
    pair: Pair,
    /// The ask it was the answer to.
    pub ask: u64,
    /// The number of the newest box opened.
    newest: Option<u64>,
    /// The giver's stay in the call.
    pub stay: Stay,
}

impl Asked {
    /// The pair key that the answer `setup` sets up. Only one answer counts:
    /// the caller drops the ask with it.
    pub fn answered(&self, setup: &Signed) -> Result<Hearing, Refused> {
        let body = (self.giver.device)
            .verify(Purpose::CallSetup, setup)
            .map_err(|_| Refused::Signature)?;
        let setup = pb::CallSetup::decode(body).map_err(|_| Refused::Malformed)?;
        let ours = setup.community == self.place.community
            && setup.channel == self.place.channel
            && setup.listener == self.listener.identity.to_vec()
            && setup.listener_device == self.listener.device.to_vec()
            && setup.giver == self.giver.identity.to_vec()
            && setup.giver_device == self.giver.device.to_vec();
        if !ours {
            return Err(Refused::Elsewhere);
        }
        if setup.ask != self.digest || setup.number != self.number {
            return Err(Refused::Unasked(setup.number));
        }
        let stay = (setup.stay.as_slice().try_into()).map_err(|_| Refused::Malformed)?;
        let secret = provider()
            .crypto()
            .hpke_setup_receiver_and_export(
                CIPHERSUITE.hpke_config(),
                &setup.kem_output,
                &self.secret,
                &info(&setup),
                EXPORTED,
                2 * SECRET_BYTES,
            )
            .map_err(|_| Refused::Unopened)?;
        Ok(Hearing {
            pair: Pair::of(&secret),
            ask: self.number,
            newest: None,
            stay,
        })
    }
}

impl Hearing {
    /// The frame keys in `sent`, where it is newer than all opened before.
    pub fn open(&mut self, sent: &pb::CallKeyBox) -> Result<KeyList, Refused> {
        if sent.ask != self.ask {
            return Err(Refused::Unasked(sent.ask));
        }
        if self.newest.is_some_and(|newest| sent.number <= newest) {
            return Err(Refused::Old);
        }
        let plain = (self.pair.boxes)
            .decrypt(&nonce(sent.number), sent.sealed.as_slice())
            .map_err(|_| Refused::Unopened)?;
        let plain = Zeroizing::new(plain);
        let list = pb::CallKeyList::decode(plain.as_slice()).map_err(|_| Refused::Malformed)?;
        let keys: Option<Vec<FrameKey>> = (list.keys.iter())
            .map(|k| {
                Some(FrameKey {
                    number: k.number,
                    key: Zeroizing::new(k.key.as_slice().try_into().ok()?),
                })
            })
            .collect();
        let keys = keys
            .filter(|keys| !keys.is_empty() && keys.len() <= KEYS_AT_ONCE)
            .filter(|keys| keys.windows(2).all(|two| two[0].number < two[1].number))
            .filter(|keys| keys[0].number >= list.void_below)
            .ok_or(Refused::Malformed)?;
        self.newest = Some(sent.number);
        Ok(KeyList {
            keys,
            void_below: list.void_below,
        })
    }

    /// Tells the giver which box is the newest opened here.
    pub fn confirms(&self) -> Option<pb::CallKeyConfirmed> {
        let number = self.newest?;
        Some(pb::CallKeyConfirmed {
            ask: self.ask,
            number,
            proof: self.pair.proof(number),
        })
    }
}

#[cfg(test)]
mod tests;
