//! Anonymous send tokens (decision record 0006, sealed sender): a member
//! fetches tokens while signed in and spends them on requests that carry
//! no session, so the server learns that some entitled member sent, not
//! which one.
//!
//! Tokens are outputs of a partially-oblivious PRF (RFC 9497, POPRF mode,
//! ristretto255 with SHA-512). The member blinds random inputs; the server
//! evaluates them under its token key with a public input naming what the
//! token pays for ([`info`]: space, class, channel, rights and period),
//! with a proof that it used its published key; the member unblinds them.
//! A token is its input and output. The server recomputes the output from
//! the input and the public input a request implies, so it can check a
//! token without having seen it unblinded, and two tokens it issued look
//! alike.

use crate::chance::OsRng;
use rand_core::{CryptoRng, RngCore};
use voprf::{BlindedElement, EvaluationElement, Group, PoprfClient, PoprfServer, Proof};
use zeroize::Zeroizing;

use crate::keys::random_bytes;

type Suite = voprf::Ristretto255;

/// The bytes of message a SEND, SEND_FILES or CONTROL token pays for.
pub const TOKEN_BYTES: usize = 4096;
/// The bytes of upload an UPLOAD token pays for.
pub const UPLOAD_TOKEN_BYTES: u64 = 1 << 20;
/// How long a token's period lasts (seconds); a token is accepted in its
/// period and the next.
pub const PERIOD_SECONDS: u64 = 3600;
/// The most inputs one batch may hold.
pub const MAX_BATCH: usize = 64;

/// The bytes of library files an UPLOAD_LARGE token pays for.
pub const LARGE_TOKEN_BYTES: u64 = 64 << 20;
/// How long a place ([`place_info`]) is one's own, seconds: as long as a
/// release set can stay open.
pub const WEEK_SECONDS: u64 = 7 * 24 * 3600;
/// Places a member gets for a week: the release sets they may have open.
pub const PLACES: usize = 3;

const INFO_LABEL: &[u8] = b"moose.v1 send-token";
const PLACE_LABEL: &[u8] = b"moose.v1 set-place";
const DRAWN_LABEL: &[u8] = b"moose.v1 drawn-tokens";
const SHARED_LABEL: &[u8] = b"moose.v1 shared-pass";

/// What a token pays for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    /// A message in one channel.
    Send,
    /// A message carrying attachments in one channel.
    SendFiles,
    /// A control message (keys, entries) in one channel.
    Control,
    /// An upload in the space (channel 0).
    Upload,
    /// Waking those a text names (channel 0): members, and roles anyone may
    /// mention.
    Mention,
    /// As [`Class::Mention`], in one channel, for who may mention everyone
    /// there: also @everyone and any role.
    MentionAll,
    /// A pass to read a channel's messages of the last weeks, and files of the
    /// space. It isn't spent: it is shown with each request until it ends or
    /// was used for so many bytes. In a conversation it is for files alone
    /// (channel 0), and all members are given the same ([`shared_input`]).
    Read,
    /// As [`Class::Read`], for all of a channel's messages and not for files:
    /// for who may read its history.
    ReadOlder,
    /// The list of a channel's pinned messages, for who may manage its messages.
    Pin,
    /// Opening a release set in one library channel.
    Publish,
    /// [`LARGE_TOKEN_BYTES`] of files for the release sets of one library
    /// channel.
    UploadLarge,
    /// A report to the moderators (channel 0).
    Report,
    /// A pass to open a line with. This one and those after it are an
    /// account's, for no space ([`Class::by_line`]).
    Line,
    /// A text in a conversation.
    Talk,
    /// Starting a conversation.
    Begin,
    /// An item to somebody's inbox.
    Inbox,
    /// Having devices woken.
    Wake,
    /// A pass for files of conversations.
    ReadTalk,
    /// Having devices woken that hear of every text, in the space (channel 0):
    /// a member's, where [`Class::Wake`] is anybody's.
    WakeHere,
}

impl Class {
    /// Whether a token of this class in `space` is for the whole of it, not for
    /// one channel: it names channel 0.
    pub fn is_for_space(self, space: u64) -> bool {
        match self {
            _ if self.by_line() => true,
            Class::Upload | Class::Mention | Class::Report | Class::WakeHere => true,
            Class::Read => space != 0,
            _ => false,
        }
    }

    /// Whether a token of this class is a pass: shown with many requests, not
    /// spent on one.
    pub fn is_pass(self) -> bool {
        matches!(
            self,
            Class::Read | Class::ReadOlder | Class::Line | Class::ReadTalk
        )
    }

    /// Whether a token of this class is an account's, for no space: it is given
    /// out in space 0 and ends with the lines, whatever the log says
    /// ([`info_by_line`]).
    pub fn by_line(self) -> bool {
        matches!(
            self,
            Class::Line | Class::Talk | Class::Begin | Class::Inbox | Class::Wake | Class::ReadTalk
        )
    }

    pub fn to_u32(self) -> u32 {
        match self {
            Class::Send => 1,
            Class::SendFiles => 2,
            Class::Control => 3,
            Class::Upload => 4,
            Class::Mention => 5,
            Class::MentionAll => 6,
            Class::Read => 7,
            Class::ReadOlder => 8,
            Class::Pin => 9,
            Class::Publish => 10,
            Class::UploadLarge => 11,
            Class::Report => 12,
            Class::Line => 13,
            Class::Talk => 14,
            Class::Begin => 15,
            Class::Inbox => 16,
            Class::Wake => 17,
            Class::ReadTalk => 18,
            Class::WakeHere => 19,
        }
    }

    pub fn from_u32(value: u32) -> Option<Self> {
        Some(match value {
            1 => Class::Send,
            2 => Class::SendFiles,
            3 => Class::Control,
            4 => Class::Upload,
            5 => Class::Mention,
            6 => Class::MentionAll,
            7 => Class::Read,
            8 => Class::ReadOlder,
            9 => Class::Pin,
            10 => Class::Publish,
            11 => Class::UploadLarge,
            12 => Class::Report,
            13 => Class::Line,
            14 => Class::Talk,
            15 => Class::Begin,
            16 => Class::Inbox,
            17 => Class::Wake,
            18 => Class::ReadTalk,
            19 => Class::WakeHere,
            _ => return None,
        })
    }
}

/// What a token pays for, as the POPRF's public input: `space`, `class`,
/// `channel` (0 for one of the whole space), what it was given out after (the
/// log's `rights` sequence and the number by which the server `ended` those of
/// before) and the `period` it was issued in.
pub fn info(
    space: u64,
    class: Class,
    channel: u64,
    (rights, ended): (u64, u64),
    period: u64,
) -> Vec<u8> {
    let mut info = INFO_LABEL.to_vec();
    info.extend_from_slice(&space.to_be_bytes());
    info.extend_from_slice(&class.to_u32().to_be_bytes());
    info.extend_from_slice(&channel.to_be_bytes());
    info.extend_from_slice(&rights.to_be_bytes());
    info.extend_from_slice(&ended.to_be_bytes());
    info.extend_from_slice(&period.to_be_bytes());
    info
}

/// As [`info`], of a class that is an account's ([`Class::by_line`]): `line` is
/// the number by which the server ended those of before.
pub fn info_by_line(class: Class, line: u64, period: u64) -> Vec<u8> {
    info(0, class, 0, (0, line), period)
}

/// The input of the READ token that every member of the conversation `space`
/// asks for. A token's output follows from its input, [`info`] and the key
/// alone, so they all get the same one, and showing it tells them apart no
/// more than a file's own secret does.
pub fn shared_input(space: u64) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(SHARED_LABEL);
    hash.update(space.to_be_bytes());
    hash.finalize().into()
}

/// The public input of the places of `week` in `space`. A place is a token that
/// isn't spent: an open release set holds it, and while it does no other set
/// can. It outlasts what ends other tokens, as it gives no right by itself.
pub fn place_info(space: u64, week: u64) -> Vec<u8> {
    let mut info = PLACE_LABEL.to_vec();
    info.extend_from_slice(&space.to_be_bytes());
    info.extend_from_slice(&week.to_be_bytes());
    info
}

/// The week a Unix time (seconds) falls in, for places.
pub fn week(now: u64) -> u64 {
    now / WEEK_SECONDS
}

/// The period a Unix time (seconds) falls in.
pub fn period(now: u64) -> u64 {
    now / PERIOD_SECONDS
}

/// Whether a token issued in `issued` is still accepted at `now` (seconds):
/// in its own period and the next.
pub fn period_open(issued: u64, now: u64) -> bool {
    let current = period(now);
    issued == current || issued + 1 == current
}

/// What a headline costs beyond its bytes: it counts as no reply and lasts
/// as long as the message its thread hangs from, so each is dear.
pub const HEADLINE_UNITS: usize = 4;

/// How many SEND, SEND_FILES or CONTROL tokens a message of `bytes` takes:
/// one for each 4 KiB begun, at least one, and [`HEADLINE_UNITS`] more for a
/// `headline`.
pub fn tokens_for_message(bytes: usize, headline: bool) -> usize {
    let more = if headline { HEADLINE_UNITS } else { 0 };
    bytes.div_ceil(TOKEN_BYTES).max(1) + more
}

/// How many UPLOAD tokens an upload of `bytes` takes: one for each MiB
/// begun, at least one.
pub fn tokens_for_upload(bytes: u64) -> usize {
    usize::try_from(bytes.div_ceil(UPLOAD_TOKEN_BYTES).max(1)).unwrap_or(usize::MAX)
}

/// How many UPLOAD_LARGE tokens pay for `bytes`.
pub fn tokens_for_large(bytes: u64) -> usize {
    usize::try_from(bytes.div_ceil(LARGE_TOKEN_BYTES)).unwrap_or(usize::MAX)
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TokenError {
    #[error("malformed token data")]
    Malformed,
    #[error("the server's proof doesn't hold for its token key")]
    BadProof,
}

/// A spendable token: its input and the PRF's output for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub input: [u8; 32],
    pub output: Vec<u8>,
}

/// The server's token key.
pub struct TokenKey {
    server: PoprfServer<Suite>,
}

/// One batch the server evaluated: an evaluated element for each blinded
/// one, in order, and one proof for all of them.
pub struct Issued {
    pub evaluated: Vec<Vec<u8>>,
    pub proof: Vec<u8>,
}

impl TokenKey {
    /// A new random token key.
    pub fn generate() -> Self {
        let seed = Zeroizing::new(random_bytes::<32>());
        Self {
            server: PoprfServer::new_from_seed(seed.as_ref(), b"moose.v1 token-key")
                .expect("a 32-byte seed derives a key"),
        }
    }

    /// A token key from [`TokenKey::secret`]'s bytes.
    pub fn from_secret(secret: &[u8]) -> Result<Self, TokenError> {
        Ok(Self {
            server: PoprfServer::deserialize(secret).map_err(|_| TokenError::Malformed)?,
        })
    }

    /// The key for storing: its private scalar and public key (64 bytes).
    pub fn secret(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(self.server.serialize().to_vec())
    }

    /// The public key members check proofs against, 32 bytes.
    pub fn public(&self) -> [u8; 32] {
        let encoded =
            <Suite as voprf::CipherSuite>::Group::serialize_elem(self.server.get_public_key());
        encoded
            .as_slice()
            .try_into()
            .expect("a ristretto255 point is 32 bytes")
    }

    /// Evaluates the blinded elements of one batch for `info`.
    pub fn issue(&self, info: &[u8], blinded: &[Vec<u8>]) -> Result<Issued, TokenError> {
        if blinded.is_empty() || blinded.len() > MAX_BATCH {
            return Err(TokenError::Malformed);
        }
        let elements = blinded
            .iter()
            .map(|b| BlindedElement::<Suite>::deserialize(b).map_err(|_| TokenError::Malformed))
            .collect::<Result<Vec<_>, _>>()?;
        let result = self
            .server
            .batch_blind_evaluate(&mut OsRng, &elements, Some(info))
            .map_err(|_| TokenError::Malformed)?;
        Ok(Issued {
            evaluated: result
                .messages
                .iter()
                .map(|m| m.serialize().to_vec())
                .collect(),
            proof: result.proof.serialize().to_vec(),
        })
    }

    /// Whether `token` is one this key issued for `info`, compared in
    /// constant time.
    pub fn check(&self, info: &[u8], token: &Token) -> bool {
        let Ok(output) = self.server.evaluate(&token.input, Some(info)) else {
            return false;
        };
        constant_time_eq(output.as_slice(), &token.output)
    }
}

/// Random bytes that follow from a secret seed.
struct Drawn {
    seed: Zeroizing<[u8; 32]>,
    times: u64,
}

impl RngCore for Drawn {
    fn next_u32(&mut self) -> u32 {
        rand_core::impls::next_u32_via_fill(self)
    }

    fn next_u64(&mut self) -> u64 {
        rand_core::impls::next_u64_via_fill(self)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        use sha2::{Digest, Sha256};
        for part in dest.chunks_mut(32) {
            let mut hash = Sha256::new();
            hash.update(DRAWN_LABEL);
            hash.update(self.seed.as_ref());
            hash.update(self.times.to_be_bytes());
            part.copy_from_slice(&hash.finalize()[..part.len()]);
            self.times += 1;
        }
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl CryptoRng for Drawn {}

/// Inputs blinded for one batch, kept until the server's answer.
pub struct Blinded {
    inputs: Vec<[u8; 32]>,
    clients: Vec<PoprfClient<Suite>>,
    /// The blinded elements to send, in order.
    pub blinded: Vec<Vec<u8>>,
}

impl Blinded {
    /// `count` random inputs, blinded.
    pub fn new(count: usize) -> Self {
        Self::of((0..count).map(|_| random_bytes::<32>()).collect())
    }

    /// `inputs`, blinded.
    pub fn of(inputs: Vec<[u8; 32]>) -> Self {
        Self::by(inputs, &mut OsRng)
    }

    /// `count` inputs and what blinds them, all drawn from `seed`: who has it
    /// asks for the same tokens in the same words each time, and nobody else
    /// can tell which tokens those are.
    pub fn drawn(seed: [u8; 32], count: usize) -> Self {
        let mut drawn = Drawn {
            seed: Zeroizing::new(seed),
            times: 0,
        };
        let inputs = (0..count).map(|_| {
            let mut input = [0; 32];
            drawn.fill_bytes(&mut input);
            input
        });
        let inputs = inputs.collect();
        Self::by(inputs, &mut drawn)
    }

    fn by(inputs: Vec<[u8; 32]>, rng: &mut (impl RngCore + CryptoRng)) -> Self {
        let mut clients = Vec::with_capacity(inputs.len());
        let mut blinded = Vec::with_capacity(inputs.len());
        for input in &inputs {
            let result = PoprfClient::<Suite>::blind(input, rng)
                .expect("a 32-byte input is never empty or too long");
            blinded.push(result.message.serialize().to_vec());
            clients.push(result.state);
        }
        Self {
            inputs,
            clients,
            blinded,
        }
    }

    /// The tokens, from the server's answer for `info`, once its proof
    /// holds for `public` (the token key the server published).
    pub fn finish(
        self,
        public: &[u8; 32],
        info: &[u8],
        evaluated: &[Vec<u8>],
        proof: &[u8],
    ) -> Result<Vec<Token>, TokenError> {
        if evaluated.len() != self.inputs.len() {
            return Err(TokenError::Malformed);
        }
        let key = <Suite as voprf::CipherSuite>::Group::deserialize_elem(public)
            .map_err(|_| TokenError::Malformed)?;
        let messages = evaluated
            .iter()
            .map(|e| EvaluationElement::<Suite>::deserialize(e).map_err(|_| TokenError::Malformed))
            .collect::<Result<Vec<_>, _>>()?;
        let proof = Proof::<Suite>::deserialize(proof).map_err(|_| TokenError::Malformed)?;
        let outputs = PoprfClient::batch_finalize(
            self.inputs.iter().map(|i| i.as_slice()),
            &self.clients,
            &messages,
            &proof,
            key,
            Some(info),
        )
        .map_err(|_| TokenError::BadProof)?;
        self.inputs
            .iter()
            .zip(outputs)
            .map(|(input, output)| {
                Ok(Token {
                    input: *input,
                    output: output.map_err(|_| TokenError::BadProof)?.to_vec(),
                })
            })
            .collect()
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests;
