//! The Moose core and client engine as a WebAssembly module, for the web
//! app's worker.
//!
//! Build: `cargo build -p moose-wasm --release --target
//! wasm32-unknown-unknown`, then `wasm-bindgen --target web` on the
//! output.
//!
//! Binary values cross as unpadded base64url strings, as the account API
//! takes them, and structured results as JSON, so the app needs no
//! per-type glue. Secrets (seeds, the vault key, OPAQUE export keys) stay
//! in the worker that holds this module; the app stores only what it is
//! given here, encrypted at rest.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_client::{
    Awaits, Engine, Event, Intent, Keep, Keys, Lasting, MoveStage, Notice, Place, ReadPass,
    Restored, Sending, Signing, Trust, Unsent, UnsentEdit, Unsure, library, rich,
};
use moose_core::account::{AccountCode, Suite, VaultKey};
use moose_core::address::{self, Address, Host};
use moose_core::attachment;
use moose_core::community::{Channel, Community, Id, Joined, Subject};
use moose_core::identity::{
    DocumentContent, RecoveryAccount, RecoveryKey, add_device, issue_device_certificate,
    issue_own_certificate, next_document, revoke_device, sign_document, verify_document,
};
use moose_core::keys::{self, CodeCheck, PublicKey, SigningKey};
use moose_core::permissions::{Overwrite, Permissions};
use moose_e2ee::encryption::HeldKey;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed};
use opaque_ke::{
    ClientLogin, ClientLoginFinishParameters, ClientRegistration,
    ClientRegistrationFinishParameters, CredentialResponse, RegistrationResponse,
};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use wasm_bindgen::prelude::*;
use zeroize::Zeroizing;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
extern "C" {
    /// Milliseconds since the worker began, by a clock nobody sets.
    #[wasm_bindgen(js_namespace = performance, js_name = now)]
    fn performance_now() -> f64;
}

mod audit;
#[cfg(test)]
mod called_tests;
mod held;
mod helpers;
mod inbox;
mod manage;
mod servers;
mod status;

fn b64(bytes: &[u8]) -> String {
    B64.encode(bytes)
}

fn unb64(text: &str) -> Result<Vec<u8>, JsError> {
    B64.decode(text)
        .map_err(|_| JsError::new("not unpadded base64url"))
}

fn key32(text: &str) -> Result<[u8; 32], JsError> {
    unb64(text)?
        .try_into()
        .map_err(|_| JsError::new("expected 32 bytes"))
}

/// One channel's keys as [`Session::epoch_keys`] writes them, or as an
/// earlier version wrote them (`{epoch: key}`), which may hold a key a
/// member's keyring offered: unchecked.
fn inherited_keys(keys: &Value) -> Result<Vec<HeldKey>, JsError> {
    let missing = |what: &str| JsError::new(&format!("an inherited key without {what}"));
    match keys {
        Value::Array(keys) => keys
            .iter()
            .map(|k| {
                Ok(HeldKey {
                    epoch: k["epoch"].as_u64().ok_or_else(|| missing("an epoch"))?,
                    key: key32(k["key"].as_str().ok_or_else(|| missing("a key"))?)?,
                    vouched_by: k["vouched_by"]
                        .as_array()
                        .ok_or_else(|| missing("vouched_by"))?
                        .iter()
                        .map(|v| public_key(v.as_str().ok_or_else(|| missing("an identity"))?))
                        .collect::<Result<_, _>>()?,
                    unchecked: k["unchecked"]
                        .as_bool()
                        .ok_or_else(|| missing("unchecked"))?,
                })
            })
            .collect(),
        Value::Object(keys) => keys
            .iter()
            .map(|(epoch, key)| {
                Ok(HeldKey::unchecked(
                    epoch.parse().map_err(err)?,
                    key32(key.as_str().ok_or_else(|| missing("a key"))?)?,
                ))
            })
            .collect(),
        _ => Err(missing("a list")),
    }
}

fn wake_level(level: &str) -> Result<pb::WakeLevel, JsError> {
    match level {
        "all" => Ok(pb::WakeLevel::All),
        "mentions" => Ok(pb::WakeLevel::Mentions),
        "none" => Ok(pb::WakeLevel::None),
        _ => Err(JsError::new("level is all, mentions or none")),
    }
}

/// `{channels: [{channel, level}], threads: [{channel, thread, follow}]}`.
fn wake_places(places: &str) -> Result<(Vec<pb::ChannelWake>, Vec<pb::ThreadWake>), JsError> {
    let places: Value = serde_json::from_str(places).map_err(err)?;
    let list = |name: &str| places[name].as_array().cloned().unwrap_or_default();
    let number = |of: &Value, name: &str| {
        of[name]
            .as_u64()
            .ok_or_else(|| JsError::new("a place has no number"))
    };
    let channels = list("channels")
        .iter()
        .map(|c| {
            Ok(pb::ChannelWake {
                channel: number(c, "channel")?,
                level: wake_level(c["level"].as_str().unwrap_or_default())? as i32,
            })
        })
        .collect::<Result<_, JsError>>()?;
    let threads = list("threads")
        .iter()
        .map(|t| {
            Ok(pb::ThreadWake {
                channel: number(t, "channel")?,
                thread: number(t, "thread")?,
                follow: t["follow"].as_bool().unwrap_or_default(),
            })
        })
        .collect::<Result<_, JsError>>()?;
    Ok((channels, threads))
}

/// An intent as the app keeps it, as JSON (see [`Session::in_space`]),
/// with the root it pins and the names key it offers, if any.
type ParsedIntent = (Intent, Option<[u8; 32]>, Option<[u8; 32]>);

fn intent_of(intent: &str) -> Result<ParsedIntent, JsError> {
    let intent: Value = serde_json::from_str(intent).map_err(err)?;
    let optional = |name: &str| match intent.get(name).and_then(Value::as_str) {
        Some(text) => key32(text).map(Some),
        None => Ok(None),
    };
    let root = optional("root")?;
    let names = optional("names")?;
    let code = |v: &Value| -> Result<Vec<u8>, JsError> {
        unb64(v["inviteCode"].as_str().unwrap_or_default())
    };
    let intent = if let Some(f) = intent.get("found") {
        Intent::Found {
            claim_token: f["claimToken"].as_str().unwrap_or_default().to_owned(),
            name: f["name"].as_str().unwrap_or_default().to_owned(),
            invite_code: code(f)?,
        }
    } else if let Some(j) = intent.get("join") {
        Intent::Join {
            invite_code: code(j)?,
        }
    } else if let Some(r) = intent.get("rotate") {
        Intent::Rotate {
            statement: signed(r["statement"].as_str().unwrap_or_default())?,
        }
    } else if let Some(s) = intent.get("start") {
        let invitees = s["invitees"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| {
                let key =
                    PublicKey::from_bytes(&unb64(i["identity"].as_str().unwrap_or_default())?)
                        .map_err(err)?;
                Ok((key, code(i)?))
            })
            .collect::<Result<Vec<_>, JsError>>()?;
        Intent::Start {
            kind: inbox::space_kind(s["kind"].as_str().unwrap_or_default())?,
            name: s["name"].as_str().unwrap_or_default().to_owned(),
            timer: s["timer"]
                .as_u64()
                .and_then(|t| u32::try_from(t).ok())
                .unwrap_or(0),
            invitees,
        }
    } else {
        Intent::SignIn
    };
    Ok((intent, root, names))
}

fn err(e: impl std::fmt::Display) -> JsError {
    JsError::new(&e.to_string())
}

/// What a member key is called until its profile arrives; lists tell two of
/// them apart by [`mark_of`].
const UNNAMED: &str = "someone unnamed";

/// Why it isn't certain who a member is, as the view's `keysChanged` has it.
fn unsure_name(unsure: Unsure) -> &'static str {
    match unsure {
        Unsure::Unread => "unread",
        Unsure::Doubted => "doubted",
        Unsure::Unconfirmed => "unconfirmed",
    }
}

/// What a member is called, and who stands behind them as far as this device knows.
struct Called<'a> {
    /// They take part under a key made for the community.
    member_key: bool,
    /// Who that is, where it is certain.
    is: Option<&'a moose_core::member::Profile>,
    name: String,
    /// Something this device read or knows gives that name.
    named: bool,
    unsure: Option<Unsure>,
}

/// The first characters of a member key, from its address.
fn mark_of(address: &str) -> &str {
    address.get(2..8).unwrap_or_default()
}

fn trust_name(trust: Trust) -> &'static str {
    match trust {
        Trust::Fine => "fine",
        Trust::Warn => "warn",
        Trust::Paused => "paused",
    }
}

/// `bytes` in hex. What a large community shows holds thousands of keys, so
/// this doesn't go through the formatter, which takes many times as long.
pub(crate) fn hex_of(bytes: &[u8]) -> String {
    let digit = |b: u8| char::from(b"0123456789abcdef"[usize::from(b)]);
    let mut hex = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        hex.push(digit(b >> 4));
        hex.push(digit(b & 15));
    }
    hex
}

fn hex(key: &PublicKey) -> String {
    hex_of(key.as_bytes())
}

// -- New accounts -------------------------------------------------------------

/// The user name `typed` is as it stands, in lowercase, or else one suggested
/// from it.
#[wasm_bindgen]
pub fn user_name(typed: &str) -> String {
    address::parse_name(typed).unwrap_or_else(|_| address::suggest_name(typed))
}

/// The user names an account whose person typed `typed` may have, as JSON, the
/// likeliest first: `typed` itself where it is one, else what sign-up makes of
/// it, and what apps up to 0.10.0 made of it.
#[wasm_bindgen]
pub fn names_meant(typed: &str) -> String {
    let mut names = vec![user_name(typed)];
    for name in [
        address::suggest_name(typed),
        address::suggest_name_before(typed),
    ] {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    serde_json::json!(names).to_string()
}

/// A new identity for `name@host` shown as `display_name`, with this
/// browser as its first device, named `label`. Returns JSON: `identitySeed`,
/// `deviceSeed`, `recovery` (the recovery key to show for
/// saving), `document` and `certificate` (encoded, signed).
#[wasm_bindgen]
pub fn new_identity(
    display_name: &str,
    name: &str,
    host: &str,
    label: &str,
    now_ms: f64,
) -> Result<String, JsError> {
    let address = Address::parse(&format!("{name}@{host}")).map_err(err)?;
    let identity = SigningKey::generate();
    let device = SigningKey::generate();
    let recovery = RecoveryKey::generate();
    let certificate = issue_own_certificate(
        &identity,
        device.public(),
        label,
        (now_ms / 1000.0) as u64,
        None,
    );
    let document = sign_document(
        &identity,
        &DocumentContent {
            recovery: recovery.public(),
            address,
            display_name: display_name.to_owned(),
            devices: vec![certificate.clone()],
            revoked: vec![],
            version: 1,
        },
    );
    Ok(json!({
        "identitySeed": b64(&identity.to_seed()),
        "deviceSeed": b64(&device.to_seed()),
        "recovery": recovery.to_display(),
        "document": b64(&document.encode_to_vec()),
        "certificate": b64(&certificate.encode_to_vec()),
    })
    .to_string())
}

fn signing_key(seed: &str) -> Result<SigningKey, JsError> {
    let seed: [u8; 32] = unb64(seed)?
        .try_into()
        .map_err(|_| JsError::new("a key seed is 32 bytes"))?;
    Ok(SigningKey::from_seed(&seed))
}

fn signed(encoded: &str) -> Result<Signed, JsError> {
    Signed::decode(unb64(encoded)?.as_slice()).map_err(err)
}

/// A one-time X25519 key for linking a device. Returns JSON: `secret` and
/// `public`, unpadded base64url.
#[wasm_bindgen]
pub fn link_key() -> String {
    let (secret, public) = moose_core::link::new_key();
    json!({ "secret": b64(&secret), "public": b64(&public) }).to_string()
}

/// What the new device's link shows of its one-time public key.
#[wasm_bindgen]
pub fn link_shown(new_device: &str) -> Result<String, JsError> {
    Ok(b64(&moose_core::link::shown(&key32(new_device)?)))
}

/// The 6-digit code for a link between the new device's and the signed-in
/// device's one-time public keys.
#[wasm_bindgen]
pub fn link_code(new_device: &str, signed_in: &str) -> Result<String, JsError> {
    Ok(moose_core::link::code(
        &key32(new_device)?,
        &key32(signed_in)?,
    ))
}

/// The new device's one-time public key and `text`, sealed to the signed-in
/// device's.
#[wasm_bindgen]
pub fn link_seal_to_signed_in(
    signed_in: &str,
    new_device: &str,
    text: &str,
) -> Result<String, JsError> {
    Ok(b64(&moose_core::link::seal_to_signed_in(
        &key32(signed_in)?,
        &key32(new_device)?,
        text.as_bytes(),
    )))
}

/// Opens what the new device sealed, with the signed-in device's secret and
/// what the link showed. Returns JSON: `key`, the new device's one-time public
/// key, and `text`.
#[wasm_bindgen]
pub fn link_open_as_signed_in(secret: &str, shown: &str, sealed: &str) -> Result<String, JsError> {
    let (key, text) =
        moose_core::link::open_as_signed_in(&key32(secret)?, &key32(shown)?, &unb64(sealed)?)
            .map_err(err)?;
    let text = String::from_utf8(text).map_err(err)?;
    Ok(json!({ "key": b64(&key), "text": text }).to_string())
}

/// `text`, sealed by the signed-in device to the new device's one-time key.
#[wasm_bindgen]
pub fn link_seal_to_new_device(new_device: &str, text: &str) -> Result<String, JsError> {
    Ok(b64(&moose_core::link::seal_to_new_device(
        &key32(new_device)?,
        text.as_bytes(),
    )))
}

/// Opens what the signed-in device sealed, with the new device's secret.
#[wasm_bindgen]
pub fn link_open_as_new_device(secret: &str, sealed: &str) -> Result<String, JsError> {
    let opened =
        moose_core::link::open_as_new_device(&key32(secret)?, &unb64(sealed)?).map_err(err)?;
    String::from_utf8(opened.to_vec()).map_err(err)
}

/// A new file's secrets, base64url: `{key, secret, readHash}`. `key`
/// seals the file; `secret` lets a reader fetch it and `readHash`, its
/// SHA-256, is what the server keeps.
#[wasm_bindgen]
pub fn attachment_keys() -> String {
    let key: [u8; 32] = moose_core::keys::random_bytes();
    let secret: [u8; 32] = moose_core::keys::random_bytes();
    json!({
        "key": b64(&key),
        "secret": b64(&secret),
        "readHash": b64(&attachment::read_hash(&secret)),
    })
    .to_string()
}

/// The SHA-256 of a file read a part at a time, as a library lists it.
#[wasm_bindgen]
#[derive(Default)]
pub struct FileHash(Sha256);

#[wasm_bindgen]
impl FileHash {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// The hash of all given, in hexadecimal.
    pub fn finish(self) -> String {
        use std::fmt::Write as _;
        self.0
            .finalize()
            .iter()
            .fold(String::new(), |mut hex, byte| {
                let _ = write!(hex, "{byte:02x}");
                hex
            })
    }
}

/// Plaintext bytes per chunk, and a full sealed chunk's size.
#[wasm_bindgen]
pub fn attachment_chunk() -> Vec<f64> {
    vec![attachment::CHUNK as f64, attachment::SEALED_CHUNK as f64]
}

/// A community's name sealed under `key` (both base64url), as an invite
/// preview carries it, opened over the preview's `steps` (each base64url)
/// where an older key seals it: the name, or undefined when it doesn't open.
#[wasm_bindgen]
pub fn open_community_name(key: &str, sealed: &str, steps: Option<Vec<String>>) -> Option<String> {
    let decoded = |step: &String| pb::NamesKeyStep::decode(unb64(step).ok()?.as_slice()).ok();
    let steps = steps.unwrap_or_default();
    let steps: Option<Vec<_>> = steps.iter().map(decoded).collect();
    moose_core::names::open_name(&key32(key).ok()?, &unb64(sealed).ok()?, &steps?)
}

/// The sealed size of a file of `size` bytes: what an upload declares.
#[wasm_bindgen]
pub fn attachment_sealed_len(size: f64) -> f64 {
    attachment::sealed_len(size as u64) as f64
}

/// The length a file of `size` bytes is padded to before sealing (Padmé).
#[wasm_bindgen]
pub fn attachment_padme(size: f64) -> f64 {
    attachment::padme(size as u64) as f64
}

/// The sealed size a reader fetches for a file of `size` bytes that a
/// message says was padded to `padded_size` (0: not padded). Throws when
/// the padded size is not the one padding gives, so the file doesn't open.
#[wasm_bindgen]
pub fn attachment_fetch_len(size: f64, padded_size: f64) -> Result<f64, JsError> {
    attachment::fetch_len(size as u64, padded_size as u64)
        .map(|len| len as f64)
        .ok_or_else(|| JsError::new("the file's padded size is not its size padded"))
}

fn file_key(key: &str) -> Result<[u8; 32], JsError> {
    unb64(key)?
        .try_into()
        .map_err(|_| JsError::new("a file key is 32 bytes"))
}

/// Seals chunk `index` of a file: at most a chunk's bytes, and fewer
/// only when `last`.
#[wasm_bindgen]
pub fn attachment_seal_chunk(
    key: &str,
    index: f64,
    last: bool,
    chunk: &[u8],
) -> Result<Vec<u8>, JsError> {
    if chunk.len() > attachment::CHUNK || (!last && chunk.len() != attachment::CHUNK) {
        return Err(JsError::new("only the last chunk may be short"));
    }
    let mut chunk = chunk.to_vec();
    attachment::seal_chunk(&file_key(key)?, index as u64, last, &mut chunk);
    Ok(chunk)
}

/// Opens sealed chunk `index`; throws when it doesn't open there.
#[wasm_bindgen]
pub fn attachment_open_chunk(
    key: &str,
    index: f64,
    last: bool,
    chunk: &[u8],
) -> Result<Vec<u8>, JsError> {
    let mut chunk = chunk.to_vec();
    attachment::open_chunk(&file_key(key)?, index as u64, last, &mut chunk)
        .map_err(|e| JsError::new(&e.to_string()))?;
    Ok(chunk)
}

/// `text` as a QR code's SVG (level M, with its quiet zone), for a
/// link another device opens.
#[wasm_bindgen]
pub fn qr_svg(text: &str) -> Result<String, JsError> {
    Ok(moose_core::qr::encode(text.as_bytes()).map_err(err)?.svg())
}

/// The text of a QR code in a picture of `width` × `height` pixels, each a
/// byte of brightness, or nothing where none can be read.
#[wasm_bindgen]
pub fn qr_read(width: usize, height: usize, light: &[u8]) -> Option<String> {
    // Smaller than the smallest symbol, or not the size it says.
    if width < 21 || height < 21 || width.checked_mul(height) != Some(light.len()) {
        return None;
    }
    let mut picture =
        rqrr::PreparedImage::prepare_from_greyscale(width, height, |x, y| light[y * width + x]);
    let codes = picture.detect_grids();
    codes.iter().find_map(|code| Some(code.decode().ok()?.1))
}

// -- Contact verification ---------------------------------------------------

fn public_key(text: &str) -> Result<PublicKey, JsError> {
    PublicKey::from_bytes(&unb64(text)?).map_err(err)
}

/// What two people compare to check each other's identity keys `mine`
/// and `theirs` (unpadded base64url): JSON `number`, the 60-digit safety
/// number, and `qr`, the SVG of the QR code of their verification code.
/// Both are the same on either person's device.
#[wasm_bindgen]
pub fn contact_check(mine: &str, theirs: &str) -> Result<String, JsError> {
    let (mine, theirs) = (public_key(mine)?, public_key(theirs)?);
    let qr = moose_core::qr::encode(keys::verification_code(&mine, &theirs).as_bytes())
        .map_err(err)?
        .svg();
    Ok(json!({ "number": keys::safety_number(&mine, &theirs), "qr": qr }).to_string())
}

/// Checks text scanned from the other person's QR code against the pair
/// (`mine`, `theirs`): `"matches"`, `"differs"` (a code for other keys)
/// or `"unreadable"` (no verification code).
#[wasm_bindgen]
pub fn check_contact_code(code: &str, mine: &str, theirs: &str) -> Result<String, JsError> {
    let (mine, theirs) = (public_key(mine)?, public_key(theirs)?);
    Ok(match keys::check_verification_code(code, &mine, &theirs) {
        CodeCheck::Matches => "matches",
        CodeCheck::Differs => "differs",
        CodeCheck::Unreadable => "unreadable",
    }
    .to_owned())
}

/// A new device key for this browser, made before signing in so the
/// session can name it. Returns JSON: `deviceSeed` and `deviceKey` (the
/// public key), unpadded base64url.
#[wasm_bindgen]
pub fn new_device() -> String {
    let device = SigningKey::generate();
    json!({
        "deviceSeed": b64(&device.to_seed()),
        "deviceKey": b64(device.public().as_bytes()),
    })
    .to_string()
}

/// The public key of the signing key whose seed is `seed`, unpadded
/// base64url.
#[wasm_bindgen]
pub fn public_key_of(seed: &str) -> Result<String, JsError> {
    Ok(b64(signing_key(seed)?.public().as_bytes()))
}

/// What a certificate says of the saved lists its device started from.
fn lists_start(
    device: &PublicKey,
    vault_key: Option<String>,
    counter: Option<f64>,
) -> Result<Option<Vec<u8>>, JsError> {
    let (Some(key), Some(counter)) = (vault_key, counter) else {
        return Ok(None);
    };
    let key = VaultKey::from_bytes(key32(&key)?);
    Ok(Some(key.seal_start(device, counter as u64)))
}

/// A certificate for `device`, and what `document` makes with it: one that
/// says no `start` where the document has no room for it.
fn listing(
    identity: &SigningKey,
    device: &PublicKey,
    label: &str,
    now_ms: f64,
    start: Option<Vec<u8>>,
    document: impl Fn(&Signed) -> Result<Signed, moose_core::identity::IdentityError>,
) -> Result<(Signed, Signed), JsError> {
    let now = (now_ms / 1000.0) as u64;
    if start.is_some() {
        let certificate = issue_own_certificate(identity, *device, label, now, start);
        if let Ok(next) = document(&certificate) {
            return Ok((certificate, next));
        }
    }
    let certificate = issue_own_certificate(identity, *device, label, now, None);
    let next = document(&certificate).map_err(err)?;
    Ok((certificate, next))
}

/// From which of the account's saved lists its devices started, as JSON:
/// `{<device key, base64url>: counter}`, without those that don't say or
/// said it under another vault key.
#[wasm_bindgen]
pub fn device_starts(document: &str, vault_key: &str) -> Result<String, JsError> {
    let key = VaultKey::from_bytes(key32(vault_key)?);
    let starts = moose_core::identity::device_starts(&signed(document)?).map_err(err)?;
    let counters = starts.iter().filter_map(|(device, sealed)| {
        let counter = key.open_start(device, sealed)?;
        Some((b64(device.as_bytes()), json!(counter)))
    });
    Ok(Value::Object(counters.collect()).to_string())
}

/// This browser's device `device_seed` added to the identity whose seed
/// is `identity_seed`: its certificate labelled `label`, and `document`'s
/// next version listing it. With `vault_key` and `lists_counter`, the
/// counter of the saved lists this device was given, the certificate says
/// that counter to the account's other devices ([`device_starts`]). Returns
/// JSON: `certificate` and `document` (encoded, signed).
#[wasm_bindgen]
pub fn add_this_device(
    identity_seed: &str,
    device_seed: &str,
    document: &str,
    label: &str,
    now_ms: f64,
    vault_key: Option<String>,
    lists_counter: Option<f64>,
) -> Result<String, JsError> {
    let identity = signing_key(identity_seed)?;
    let device = signing_key(device_seed)?;
    let current = signed(document)?;
    let start = lists_start(&device.public(), vault_key, lists_counter)?;
    let (certificate, next) = listing(
        &identity,
        &device.public(),
        label,
        now_ms,
        start,
        |certificate| next_document(&identity, &current, |c| add_device(c, certificate)),
    )?;
    Ok(json!({
        "certificate": b64(&certificate.encode_to_vec()),
        "document": b64(&next.encode_to_vec()),
    })
    .to_string())
}

/// The document that moves the identity's home: `document`'s next version
/// naming `address` and listing this browser's device `device_seed`,
/// certified with `label`; `vault_key` and `lists_counter` as for
/// [`add_this_device`]. Returns JSON: `certificate` and `document`, encoded
/// and signed.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn moved_document(
    identity_seed: &str,
    device_seed: &str,
    document: &str,
    address: &str,
    label: &str,
    now_ms: f64,
    vault_key: Option<String>,
    lists_counter: Option<f64>,
) -> Result<String, JsError> {
    let identity = signing_key(identity_seed)?;
    let device = signing_key(device_seed)?;
    let address = Address::parse(address).map_err(err)?;
    let current = signed(document)?;
    let start = lists_start(&device.public(), vault_key, lists_counter)?;
    let (certificate, next) = listing(
        &identity,
        &device.public(),
        label,
        now_ms,
        start,
        |certificate| {
            next_document(&identity, &current, |c| {
                c.address = address.clone();
                add_device(c, certificate)
            })
        },
    )?;
    Ok(json!({
        "certificate": b64(&certificate.encode_to_vec()),
        "document": b64(&next.encode_to_vec()),
    })
    .to_string())
}

/// `document`'s next version naming `address`: the account takes this
/// home again, at a sign-in where its home's document names another.
#[wasm_bindgen]
pub fn with_address(identity_seed: &str, document: &str, address: &str) -> Result<String, JsError> {
    let address = Address::parse(address).map_err(err)?;
    let next = next_document(&signing_key(identity_seed)?, &signed(document)?, |c| {
        c.address = address
    })
    .map_err(err)?;
    Ok(b64(&next.encode_to_vec()))
}

/// The version after `newest` with the name the first of `documents` has,
/// `address`, and the devices in `stay` that any of them lists: the person
/// takes back what `newest` changed.
#[wasm_bindgen]
pub fn take_back(
    identity_seed: &str,
    newest: &str,
    documents: Vec<String>,
    stay: Vec<String>,
    address: &str,
) -> Result<String, JsError> {
    let documents = documents
        .iter()
        .map(|d| signed(d))
        .collect::<Result<Vec<_>, _>>()?;
    let stay = stay
        .iter()
        .map(|k| public_key(k))
        .collect::<Result<Vec<_>, _>>()?;
    let next = moose_core::identity::take_back(
        &signing_key(identity_seed)?,
        &signed(newest)?,
        &documents,
        &stay,
        Address::parse(address).map_err(err)?,
    )
    .map_err(err)?;
    Ok(b64(&next.encode_to_vec()))
}

/// Of two documents of this identity at one version, the one every device
/// keeps: `"a"` or `"b"`.
#[wasm_bindgen]
pub fn fork_winner(a: &str, b: &str) -> Result<String, JsError> {
    let (a, b) = (signed(a)?, signed(b)?);
    let winner = moose_core::identity::fork_winner(&a, &b).map_err(err)?;
    Ok(if *winner == a { "a" } else { "b" }.into())
}

/// `winner`'s next version carrying `loser`'s change, signed by the
/// identity: base64url.
#[wasm_bindgen]
pub fn merge_fork(identity_seed: &str, winner: &str, loser: &str) -> Result<String, JsError> {
    let merged = moose_core::identity::merge_fork(
        &signing_key(identity_seed)?,
        &signed(winner)?,
        &signed(loser)?,
    )
    .map_err(err)?;
    Ok(b64(&merged.encode_to_vec()))
}

/// The identity's move proof for making the server whose domain is `host`
/// (as its addresses name it) its home under `name`, at
/// `now_ms`: the signature, unpadded base64url.
#[wasm_bindgen]
pub fn move_proof(
    identity_seed: &str,
    host: &str,
    name: &str,
    now_ms: f64,
) -> Result<String, JsError> {
    let host = Host::parse(host).map_err(err)?;
    let signature = moose_core::account::sign_move_proof(
        &signing_key(identity_seed)?,
        &host,
        name,
        (now_ms / 1000.0) as u64,
    );
    Ok(b64(&signature))
}

/// The device's proof that it holds the key its account session names, for
/// `PUT /v1/account/session/proof` of the home whose domain is `host` (as
/// its addresses name it): the signature over the session whose bearer
/// token is `token`, both unpadded base64url.
#[wasm_bindgen]
pub fn session_proof(device_seed: &str, host: &str, token: &str) -> Result<String, JsError> {
    let host = Host::parse(host).map_err(err)?;
    let device = signing_key(device_seed)?;
    Ok(b64(&moose_core::account::sign_session_proof(
        &device,
        &host,
        &unb64(token)?,
    )))
}

/// The device's answer to the account notices `ids` (JSON) for all of the
/// account's devices, for `POST /v1/account/notices/seen` of the home whose
/// domain is `host`: the signature, unpadded base64url.
#[wasm_bindgen]
pub fn notice_answer(device_seed: &str, host: &str, ids: &str) -> Result<String, JsError> {
    let host = Host::parse(host).map_err(err)?;
    let ids: Vec<i64> = serde_json::from_str(ids).map_err(err)?;
    let device = signing_key(device_seed)?;
    Ok(b64(&moose_core::account::sign_notice_answer(
        &device, &host, &ids,
    )))
}

/// The order `order` signed by the recovery key `recovery` (as shown or
/// typed), for the session of `token` at `host` to send. `erase`: the
/// device `subject` deletes what it kept. `password`: the OPAQUE upload
/// `subject` becomes the account's password. `delete`: the account of the
/// identity key `subject` is deleted. `sign-in`: `subject` is the server's
/// challenge, and `token` the account's name as it is written. `move`: the
/// account may move to the server `subject`, a host. `add-passkey` and
/// `remove-passkey`: of the credential id `subject`. `helpers` and
/// `drop-helpers`: `subject` is their digest. `account`: the vault keeps
/// `subject` as the key's word on whose it is. All else but the order,
/// the key and the host is unpadded base64url.
#[wasm_bindgen]
pub fn recovery_order(
    recovery: &str,
    host: &str,
    order: &str,
    subject: &str,
    token: &str,
) -> Result<String, JsError> {
    use moose_core::account::RecoveryOrder;
    let recovery = RecoveryKey::parse(recovery).map_err(err)?.signing_key();
    let host = Host::parse(host).map_err(err)?;
    if order == "move" {
        let to = Host::parse(subject).map_err(err)?;
        let signed = RecoveryOrder::Move(&to).sign(&recovery, &host, &unb64(token)?);
        return Ok(b64(&signed));
    }
    let subject = unb64(subject)?;
    let key = || PublicKey::from_bytes(&subject).map_err(err);
    let signed = |order: RecoveryOrder, token: &[u8]| b64(&order.sign(&recovery, &host, token));
    Ok(match order {
        "erase" => signed(RecoveryOrder::Erase(&key()?), &unb64(token)?),
        "delete" => signed(RecoveryOrder::Delete(&key()?), &unb64(token)?),
        "password" => signed(RecoveryOrder::Password(&subject), &unb64(token)?),
        "account" => signed(RecoveryOrder::Account(&subject), &unb64(token)?),
        "add-passkey" => signed(RecoveryOrder::AddPasskey(&subject), &unb64(token)?),
        "remove-passkey" => signed(RecoveryOrder::RemovePasskey(&subject), &unb64(token)?),
        "helpers" => signed(
            RecoveryOrder::Helpers(&key32(&b64(&subject))?),
            &unb64(token)?,
        ),
        "drop-helpers" => signed(
            RecoveryOrder::DropHelpers(&key32(&b64(&subject))?),
            &unb64(token)?,
        ),
        "sign-in" => {
            let challenge = subject.as_slice().try_into().map_err(err)?;
            signed(RecoveryOrder::SignIn(&challenge), token.as_bytes())
        }
        _ => return Err(JsError::new("no such order")),
    })
}

/// The order `order` signed by the device of `device_seed` for its account's
/// home at `host`, in answer to that one's `challenge`
/// (`moose_core::account::DeviceOrder`). `subject`: the new device's key for
/// `link`, the credential id for `add-passkey` and `remove-passkey`, the
/// OPAQUE upload for `password`, whose `wrapped` is the vault key under it;
/// else empty. All but the order and the host is unpadded base64url.
#[wasm_bindgen]
pub fn device_order(
    device_seed: &str,
    host: &str,
    order: &str,
    subject: &str,
    wrapped: &str,
    challenge: &str,
) -> Result<String, JsError> {
    use moose_core::account::DeviceOrder;
    let host = Host::parse(host).map_err(err)?;
    let device = signing_key(device_seed)?;
    let (subject, wrapped) = (unb64(subject)?, unb64(wrapped)?);
    let challenge = unb64(challenge)?.as_slice().try_into().map_err(err)?;
    let new;
    let order = match order {
        "renew" => DeviceOrder::Renew,
        "waiting" => DeviceOrder::Waiting,
        "cancel" => DeviceOrder::Cancel,
        "sign-out" => DeviceOrder::SignOut,
        "link" => {
            new = PublicKey::from_bytes(&subject).map_err(err)?;
            DeviceOrder::Link(&new)
        }
        "password" => DeviceOrder::Password {
            upload: &subject,
            wrapped: &wrapped,
        },
        "add-passkey" => DeviceOrder::AddPasskey(&subject),
        "remove-passkey" => DeviceOrder::RemovePasskey(&subject),
        _ => return Err(JsError::new("no such order")),
    };
    Ok(b64(&order.sign(&device, &host, &challenge)))
}

/// The member part of a move proof ([`move_proof`]) by an identity that
/// took part in the new home's community under the member key `seed`: JSON
/// `{profile, signature}`, the profile binding the member key to the
/// identity whose seed and document (encoded, signed) are given, and the
/// member key's signature on the same proof, base64url.
#[wasm_bindgen]
pub fn member_move_proof(
    seed: &str,
    identity_seed: &str,
    document: &str,
    host: &str,
    name: &str,
    now_ms: f64,
) -> Result<String, JsError> {
    let member = signing_key(seed)?;
    let host = Host::parse(host).map_err(err)?;
    let profile = moose_core::member::profile(
        &signing_key(identity_seed)?,
        &verify_document(&signed(document)?).map_err(err)?,
        &member.public(),
    );
    let signature =
        moose_core::account::sign_move_proof(&member, &host, name, (now_ms / 1000.0) as u64);
    Ok(json!({ "profile": b64(&profile), "signature": b64(&signature) }).to_string())
}

/// A key change for the identity whose document is `document`, with the
/// recovery key `recovery` as the person typed it: a new identity key and
/// a new device key for this browser, certified with `label`. Returns JSON:
/// `identitySeed`, `deviceSeed`, `certificate`, `document` (the new
/// identity's first document, listing only this device) and `statement`
/// (the `RotationStatement`), encoded and signed. Fails with "That isn't
/// your recovery key." for a key that doesn't parse or isn't this
/// identity's.
#[wasm_bindgen]
pub fn change_keys(
    document: &str,
    recovery: &str,
    label: &str,
    now_ms: f64,
) -> Result<String, JsError> {
    let wrong = || JsError::new("That isn't your recovery key.");
    let recovery = RecoveryKey::parse(recovery).map_err(|_| wrong())?;
    let identity = SigningKey::generate();
    let device = SigningKey::generate();
    let now = (now_ms / 1000.0) as u64;
    let certificate = issue_own_certificate(&identity, device.public(), label, now, None);
    let (statement, next) = moose_core::identity::rotate_identity(
        &recovery,
        &signed(document)?,
        &identity,
        &certificate,
        now,
    )
    .map_err(|e| match e {
        moose_core::identity::IdentityError::NotRecoveryKey => wrong(),
        other => err(other),
    })?;
    Ok(json!({
        "identitySeed": b64(&identity.to_seed()),
        "deviceSeed": b64(&device.to_seed()),
        "certificate": b64(&certificate.encode_to_vec()),
        "document": b64(&next.encode_to_vec()),
        "statement": b64(&statement.encode_to_vec()),
    })
    .to_string())
}

/// A key change's step for one member key (decision record 0006): a new
/// member key replacing `seed`, and the statement moving the community's
/// membership to it, signed by the member recovery key, which only the
/// identity's recovery key (`recovery`, as typed) opens from
/// `sealed_recovery`. Returns JSON `{seed, statement}`, base64url. Fails
/// with "That isn't your recovery key." where it doesn't open.
#[wasm_bindgen]
pub fn rotate_member(
    seed: &str,
    sealed_recovery: &str,
    recovery: &str,
    now_ms: f64,
) -> Result<String, JsError> {
    let wrong = || JsError::new("That isn't your recovery key.");
    let recovery = RecoveryKey::parse(recovery).map_err(|_| wrong())?;
    let member_recovery =
        moose_core::member::open_recovery(&recovery, &unb64(sealed_recovery)?).ok_or_else(wrong)?;
    let old = signing_key(seed)?;
    let new = SigningKey::generate();
    let statement = moose_core::identity::sign_rotation(
        &member_recovery,
        old.public(),
        new.public(),
        (now_ms / 1000.0) as u64,
    );
    Ok(
        json!({ "seed": b64(&new.to_seed()), "statement": b64(&statement.encode_to_vec()) })
            .to_string(),
    )
}

/// A member recovery key's seed, sealed to the identity's recovery key
/// `recovery` (as shown or typed), sealed to the one `document` names
/// instead: a change of recovery key does this for every member key, or
/// none could be replaced afterwards. Fails when `recovery` doesn't open it.
#[wasm_bindgen]
pub fn reseal_member(
    sealed_recovery: &str,
    recovery: &str,
    document: &str,
) -> Result<String, JsError> {
    let recovery = RecoveryKey::parse(recovery).map_err(err)?;
    let identity = verify_document(&signed(document)?).map_err(err)?;
    let member_recovery = moose_core::member::open_recovery(&recovery, &unb64(sealed_recovery)?)
        .ok_or_else(|| JsError::new("That recovery key doesn't open this member key's."))?;
    Ok(b64(&moose_core::member::seal_recovery(
        &member_recovery,
        &identity.recovery.seal_key,
    )))
}

/// A new recovery key, in the form shown for saving.
#[wasm_bindgen]
pub fn new_recovery_key() -> String {
    RecoveryKey::generate().to_display()
}

/// `document`'s next version naming the recovery key `new_recovery` in
/// place of `recovery` (both as shown and typed), and carrying the change
/// `recovery` signs, so everyone who knows the identity follows it. Fails
/// with "That isn't your recovery key." when `recovery` doesn't parse or
/// isn't the one `document` names.
#[wasm_bindgen]
pub fn with_recovery(
    identity_seed: &str,
    document: &str,
    recovery: &str,
    new_recovery: &str,
    now_ms: f64,
) -> Result<String, JsError> {
    let wrong = || JsError::new("That isn't your recovery key.");
    let recovery = RecoveryKey::parse(recovery).map_err(|_| wrong())?;
    let new_recovery = RecoveryKey::parse(new_recovery).map_err(err)?;
    let next = moose_core::identity::change_recovery(
        &signing_key(identity_seed)?,
        &signed(document)?,
        &recovery,
        &new_recovery,
        (now_ms / 1000.0) as u64,
    )
    .map_err(|e| match e {
        moose_core::identity::IdentityError::NotRecoveryKey => wrong(),
        other => err(other),
    })?;
    Ok(b64(&next.encode_to_vec()))
}

/// `document`'s next version shown as `display_name` (1 to 64
/// characters, trimmed).
#[wasm_bindgen]
pub fn with_display_name(
    identity_seed: &str,
    document: &str,
    display_name: &str,
) -> Result<String, JsError> {
    let display_name = display_name.trim();
    if display_name.is_empty() || display_name.chars().count() > 64 {
        return Err(JsError::new("A display name has 1 to 64 characters."));
    }
    let next = next_document(&signing_key(identity_seed)?, &signed(document)?, |c| {
        c.display_name = display_name.to_owned();
    })
    .map_err(err)?;
    Ok(b64(&next.encode_to_vec()))
}

/// Whether `statement` (the bytes the home serves at
/// `/.well-known/moose/rotation/{key}`, base64url) moves this device's
/// identity away, signed by the recovery key its own `document` pins: the
/// account's keys were changed on another device. `newer` (or "") is the
/// home's document, whose recovery-key changes are followed first.
#[wasm_bindgen]
pub fn rotated_away(document: &str, statement: &str, newer: &str) -> Result<bool, JsError> {
    let newer = if newer.is_empty() {
        None
    } else {
        Some(signed(newer)?)
    };
    Ok(moose_core::identity::rotated_away(
        &signed(document)?,
        &signed(statement)?,
        newer.as_ref(),
    ))
}

/// `document`'s next version, also listing the device `certificate`
/// certifies: the same change applied again on top of a document another
/// device stored first.
#[wasm_bindgen]
pub fn with_device(
    identity_seed: &str,
    document: &str,
    certificate: &str,
) -> Result<String, JsError> {
    let certificate = signed(certificate)?;
    let next = next_document(&signing_key(identity_seed)?, &signed(document)?, |c| {
        add_device(c, &certificate)
    })
    .map_err(err)?;
    Ok(b64(&next.encode_to_vec()))
}

/// `document`'s next version without the device `device_key` (unpadded
/// base64url): its certificate dropped and its key revoked.
#[wasm_bindgen]
pub fn without_device(
    identity_seed: &str,
    document: &str,
    device_key: &str,
) -> Result<String, JsError> {
    let device = PublicKey::from_bytes(&unb64(device_key)?).map_err(err)?;
    let next = next_document(&signing_key(identity_seed)?, &signed(document)?, |c| {
        revoke_device(c, &device)
    })
    .map_err(err)?;
    Ok(b64(&next.encode_to_vec()))
}

/// What a signed identity document says, as JSON: `identity`, `version`,
/// `address`, `displayName`, `devices` ([{device, label, issuedAt}]) and
/// `revoked` (device keys); keys unpadded base64url. With `identity_seed`,
/// the seed of the identity it is of, what its certificates say of their
/// devices to the account's own alone.
#[wasm_bindgen]
pub fn document_info(document: &str, identity_seed: Option<String>) -> Result<String, JsError> {
    let document = signed(document)?;
    let d = verify_document(&document).map_err(err)?;
    let details: std::collections::BTreeMap<_, _> = match identity_seed {
        Some(seed) => moose_core::identity::own_details(&signing_key(&seed)?, &document)
            .map_err(err)?
            .into_iter()
            .collect(),
        None => Default::default(),
    };
    let said = |x: &moose_core::identity::Device| match details.get(&x.device_key) {
        Some(own) => (own.label.clone(), own.issued_at),
        None => (x.label.clone(), x.issued_at),
    };
    Ok(json!({
        "identity": b64(d.identity_key.as_bytes()),
        "version": d.version,
        "address": d.address.to_string(),
        "displayName": d.display_name,
        "devices": d.devices.iter().filter(|x| !d.revoked.contains(&x.device_key)).map(|x| {
            let (label, issued_at) = said(x);
            json!({
                "device": b64(x.device_key.as_bytes()),
                "label": label,
                "issuedAt": issued_at,
            })
        }).collect::<Vec<_>>(),
        "revoked": d.revoked.iter().map(|k| b64(k.as_bytes())).collect::<Vec<_>>(),
        "recovery": b64(d.recovery.sign_key.as_bytes()),
    })
    .to_string())
}

/// `document`'s next version, which names none of the account's devices to
/// anyone but the account's own; nothing where it names none now.
#[wasm_bindgen]
pub fn hide_details(identity_seed: &str, document: &str) -> Result<Option<String>, JsError> {
    let next = moose_core::identity::hide_details(&signing_key(identity_seed)?, &signed(document)?)
        .map_err(err)?;
    Ok(next.map(|next| b64(&next.encode_to_vec())))
}

/// Whether a document heard of at `version` is higher than changes lead at
/// `now_ms` (Unix milliseconds): it is ignored then.
#[wasm_bindgen]
pub fn version_leaps(version: f64, now_ms: f64) -> bool {
    moose_core::identity::version_leaps(version as u64, now_ms as u64 / 1_000)
}

/// The public signing key (unpadded base64url) of the recovery key
/// `recovery` as shown: what `document_info`'s `recovery` names when a
/// document pins it.
#[wasm_bindgen]
pub fn recovery_public(recovery: &str) -> Result<String, JsError> {
    let recovery = RecoveryKey::parse(recovery).map_err(err)?;
    Ok(b64(recovery.signing_key().public().as_bytes()))
}

/// New member keys for one community (decision record 0006), for the
/// identity whose document is `document` (encoded, signed). Returns JSON
/// for the vault's `members` item: `seed` (the member key's), `recovery`
/// (the member recovery key's public half, encoded) and `sealedRecovery`
/// (its seed, sealed to the identity's recovery key), base64url.
#[wasm_bindgen]
pub fn new_member_keys(document: &str) -> Result<String, JsError> {
    let identity = verify_document(&signed(document)?).map_err(err)?;
    let keys = moose_core::member::MemberKeys::generate();
    Ok(json!({
        "seed": b64(&keys.key.to_seed()),
        "recovery": b64(&keys.recovery.public().encode_to_vec()),
        "sealedRecovery": b64(&keys.seal_recovery(&identity.recovery.seal_key)),
    })
    .to_string())
}

/// The keys a community's session runs on under the member key `seed` with
/// member recovery key `recovery` (as [`new_member_keys`] gave them), for
/// the identity `identity` (JSON, as [`new_identity`] made it): JSON in the
/// same shape, its document the member document for the identity's current
/// one, and `profile`, the identity's profile behind the member key for
/// [`Session::set_member_profile`], base64url.
#[wasm_bindgen]
pub fn member_identity(seed: &str, recovery: &str, identity: &str) -> Result<String, JsError> {
    use moose_core::member;
    let member_key = signing_key(seed)?;
    let recovery = pb::RecoveryPublic::decode(unb64(recovery)?.as_slice()).map_err(err)?;
    let identity: Value = serde_json::from_str(identity).map_err(err)?;
    let field = |name: &str| -> Result<&str, JsError> {
        identity[name].as_str().ok_or_else(|| JsError::new(name))
    };
    let identity_key = signing_key(field("identitySeed")?)?;
    let device = signing_key(field("deviceSeed")?)?;
    let identity_document = signed(field("document")?)?;
    let current = verify_document(&identity_document).map_err(err)?;
    let member_device = member::device_key(&member_key, &device.public());
    let document = member::document(&member_key, recovery, &current);
    let certificate = issue_device_certificate(&member_key, member_device.public(), "", 0);
    let profile = member::bound_profile(&identity_key, &current, &member_key);
    Ok(json!({
        "identitySeed": b64(&member_key.to_seed()),
        "deviceSeed": b64(&member_device.to_seed()),
        "document": b64(&document.encode_to_vec()),
        "certificate": b64(&certificate.encode_to_vec()),
        "profile": b64(&profile),
    })
    .to_string())
}

/// A fresh random vault key.
#[wasm_bindgen]
pub fn vault_key() -> String {
    b64(VaultKey::generate().as_bytes())
}

/// The vault key wrapped under a passkey's PRF output.
#[wasm_bindgen]
pub fn wrap_for_passkey(
    vault_key: &str,
    prf_output: &str,
    credential_id: &str,
) -> Result<String, JsError> {
    let key = VaultKey::from_bytes(key32(vault_key)?);
    Ok(b64(&key.wrap_for_passkey(
        &unb64(prf_output)?,
        &unb64(credential_id)?,
    )))
}

/// The vault key from its passkey wrap; fails for another passkey.
#[wasm_bindgen]
pub fn unwrap_for_passkey(
    wrapped: &str,
    prf_output: &str,
    credential_id: &str,
) -> Result<String, JsError> {
    let key = VaultKey::unwrap_with_passkey(
        &unb64(prf_output)?,
        &unb64(credential_id)?,
        &unb64(wrapped)?,
    )
    .map_err(err)?;
    Ok(b64(key.as_bytes()))
}

/// The vault key from its password wrap, with a sign-in's export key.
#[wasm_bindgen]
pub fn unwrap_for_password(wrapped: &str, export_key: &str) -> Result<String, JsError> {
    let key = VaultKey::unwrap_with_password(&unb64(export_key)?, &unb64(wrapped)?).map_err(err)?;
    Ok(b64(key.as_bytes()))
}

/// The vault key wrapped under OPAQUE's export key.
#[wasm_bindgen]
pub fn wrap_for_password(vault_key: &str, export_key: &str) -> Result<String, JsError> {
    let key = VaultKey::from_bytes(key32(vault_key)?);
    Ok(b64(&key.wrap_for_password(&unb64(export_key)?)))
}

/// The vault key sealed to the recovery key `document` names, so whoever
/// holds that recovery key, and nobody else, opens it.
#[wasm_bindgen]
pub fn wrap_for_recovery(vault_key: &str, document: &str) -> Result<String, JsError> {
    let key = VaultKey::from_bytes(key32(vault_key)?);
    let identity = verify_document(&signed(document)?).map_err(err)?;
    Ok(b64(&key.seal_to_recovery(&identity.recovery.seal_key)))
}

/// The vault key [`wrap_for_recovery`] sealed, opened with the recovery
/// key `recovery` as shown or typed; fails for another one.
#[wasm_bindgen]
pub fn unwrap_for_recovery(wrapped: &str, recovery: &str) -> Result<String, JsError> {
    let recovery = RecoveryKey::parse(recovery).map_err(err)?;
    let key = VaultKey::open_with_recovery(&recovery, &unb64(wrapped)?).map_err(err)?;
    Ok(b64(key.as_bytes()))
}

/// The vault's `wrap/recovery/identity`: the holder of the recovery key
/// `recovery` says that it is for the account `name` at `home` with the
/// identity key `identity` (base64url). `number` rises with each identity.
#[wasm_bindgen]
pub fn recovery_account(
    recovery: &str,
    home: &str,
    name: &str,
    identity: &str,
    number: f64,
) -> Result<String, JsError> {
    let recovery = RecoveryKey::parse(recovery).map_err(err)?;
    let account = RecoveryAccount {
        home: Host::parse(home).map_err(err)?,
        name: name.to_owned(),
        identity: PublicKey::from_bytes(&unb64(identity)?).map_err(err)?,
        number: number as u64,
    };
    Ok(b64(&recovery.say_account(&account)))
}

/// What [`recovery_account`] made says, as `{home, name, identity, number}`;
/// `null` where another recovery key's holder said it. Fails where nobody
/// did.
#[wasm_bindgen]
pub fn recovery_account_read(recovery: &str, said: &str) -> Result<String, JsError> {
    let recovery = RecoveryKey::parse(recovery).map_err(err)?;
    let account = recovery.read_account(&unb64(said)?).map_err(err)?;
    let shown = account.map(|a| {
        json!({
            "home": a.home.as_str(),
            "name": a.name,
            "identity": b64(a.identity.as_bytes()),
            "number": a.number,
        })
    });
    Ok(json!(shown).to_string())
}

/// `plaintext` sealed as vault item `item`.
#[wasm_bindgen]
pub fn vault_seal(vault_key: &str, item: &str, plaintext: &[u8]) -> Result<String, JsError> {
    let key = VaultKey::from_bytes(key32(vault_key)?);
    Ok(b64(&key.seal(item, plaintext)))
}

/// Vault item `item`, opened; fails when it was sealed under another key
/// or for another item.
#[wasm_bindgen]
pub fn vault_open(vault_key: &str, item: &str, sealed: &str) -> Result<Vec<u8>, JsError> {
    let key = VaultKey::from_bytes(key32(vault_key)?);
    Ok(key.open(item, &unb64(sealed)?).map_err(err)?.to_vec())
}

/// A saved server list (JSON) with `server` added or removed at `now`
/// (milliseconds), with its community's root when known, as JSON: see
/// [`servers::mark`].
#[wasm_bindgen]
pub fn mark_server(
    list: &str,
    server: &str,
    present: bool,
    now: f64,
    root: Option<String>,
) -> Result<String, JsError> {
    let list = serde_json::from_str::<Value>(list).map_err(err)?;
    Ok(servers::mark(&list, server, present, now as u64, root.as_deref()).to_string())
}

/// Two saved server lists (JSON) merged, as JSON: see [`servers::merge`].
#[wasm_bindgen]
pub fn merge_servers(a: &str, b: &str) -> Result<String, JsError> {
    let parse = |text: &str| serde_json::from_str::<Value>(text).map_err(err);
    Ok(servers::merge(&parse(a)?, &parse(b)?).to_string())
}

/// A new invite code, base64url, that a join proves rather than reveals.
#[wasm_bindgen]
pub fn new_invite_code() -> String {
    b64(&moose_core::community::new_invite_code())
}

/// The id [`Session::invites`] gives the invite of `code` (base64url).
#[wasm_bindgen]
pub fn invite_id(code: &str) -> Result<String, JsError> {
    Ok(b64(&moose_core::community::invite_code_hash(&unb64(code)?)))
}

/// An account list (JSON) keyed on `key` with entry `id` added
/// (`present`, with the fields of the JSON object `extra`) or removed at
/// `now` (milliseconds), as JSON: see [`servers::mark_by`].
#[wasm_bindgen]
pub fn mark_entry(
    list: &str,
    key: &str,
    id: &str,
    present: bool,
    now: f64,
    extra: &str,
) -> Result<String, JsError> {
    let list = serde_json::from_str::<Value>(list).map_err(err)?;
    let extra = match serde_json::from_str::<Value>(extra).map_err(err)? {
        Value::Object(map) => map,
        _ => return Err(JsError::new("extra is an object")),
    };
    Ok(servers::mark_by(&list, key, id, present, now as u64, extra).to_string())
}

/// Two account lists (JSON) keyed on `key`, merged, as JSON: see
/// [`servers::merge_by`].
#[wasm_bindgen]
pub fn merge_entries(a: &str, b: &str, key: &str) -> Result<String, JsError> {
    let parse = |text: &str| serde_json::from_str::<Value>(text).map_err(err);
    Ok(servers::merge_by(&parse(a)?, &parse(b)?, key).to_string())
}

// -- Passwords (OPAQUE) ---------------------------------------------------------

/// The account code as typed. Said where it can't be one.
fn code_typed(text: &str) -> Result<AccountCode, JsError> {
    AccountCode::parse(text).ok_or_else(|| JsError::new("not an account code"))
}

/// Whether `text` can be an account code: one mistyped is found here, before
/// a server counts a wrong try.
#[wasm_bindgen]
pub fn is_account_code(text: &str) -> bool {
    AccountCode::parse(text).is_some()
}

/// The account code that goes with the password whose wrap (`wrap/password`)
/// this is.
#[wasm_bindgen]
pub fn account_code(wrapped: &str, vault_key: &str) -> Result<String, JsError> {
    let key = VaultKey::from_bytes(key32(vault_key)?);
    let code = key.account_code(&unb64(wrapped)?).map_err(err)?;
    Ok(code.to_display().to_string())
}

/// A password sign-in (OPAQUE), with the account code: send
/// [`PasswordLogin::request`] to `/v1/account/password/login/start`, then
/// finish with the response.
#[wasm_bindgen]
pub struct PasswordLogin {
    state: Option<ClientLogin<Suite>>,
    /// The password with the code.
    secret: Zeroizing<Vec<u8>>,
    request: String,
}

#[wasm_bindgen]
impl PasswordLogin {
    #[wasm_bindgen(constructor)]
    pub fn new(password: &str, code: &str) -> Result<PasswordLogin, JsError> {
        let secret = code_typed(code)?.with_password(password);
        let started = ClientLogin::<Suite>::start(&mut rand_core::OsRng, &secret).map_err(err)?;
        Ok(Self {
            request: b64(&started.message.serialize()),
            state: Some(started.state),
            secret,
        })
    }

    #[wasm_bindgen(getter)]
    pub fn request(&self) -> String {
        self.request.clone()
    }

    /// Finishes with the server's response; returns JSON `{finalization,
    /// exportKey}`, or fails for a wrong password or code. Usable once.
    pub fn finish(&mut self, response: &str) -> Result<String, JsError> {
        let state = self
            .state
            .take()
            .ok_or_else(|| JsError::new("already finished"))?;
        let response = CredentialResponse::<Suite>::deserialize(&unb64(response)?).map_err(err)?;
        let finished = state
            .finish(
                &mut rand_core::OsRng,
                &self.secret,
                response,
                ClientLoginFinishParameters::default(),
            )
            .map_err(err)?;
        Ok(json!({
            "finalization": b64(&finished.message.serialize()),
            "exportKey": b64(&finished.export_key),
        })
        .to_string())
    }
}

/// One OPAQUE registration in progress, with a new account code.
#[wasm_bindgen]
pub struct PasswordRegistration {
    state: Option<ClientRegistration<Suite>>,
    code: AccountCode,
    /// The password with the code.
    secret: Zeroizing<Vec<u8>>,
    request: String,
}

#[wasm_bindgen]
impl PasswordRegistration {
    #[wasm_bindgen(constructor)]
    pub fn new(password: &str) -> Result<PasswordRegistration, JsError> {
        let code = AccountCode::generate();
        let secret = code.with_password(password);
        let started =
            ClientRegistration::<Suite>::start(&mut rand_core::OsRng, &secret).map_err(err)?;
        Ok(Self {
            request: b64(&started.message.serialize()),
            state: Some(started.state),
            code,
            secret,
        })
    }

    /// The request for `/v1/account/password/register/start`.
    #[wasm_bindgen(getter)]
    pub fn request(&self) -> String {
        self.request.clone()
    }

    /// Finishes with the server's response; returns JSON `{upload, exportKey,
    /// wrapped}`, the last of them `vault_key` under the password with the
    /// code beside it, for the vault's `wrap/password`. Usable once.
    pub fn finish(&mut self, response: &str, vault_key: &str) -> Result<String, JsError> {
        let state = self
            .state
            .take()
            .ok_or_else(|| JsError::new("already finished"))?;
        let key = VaultKey::from_bytes(key32(vault_key)?);
        let response =
            RegistrationResponse::<Suite>::deserialize(&unb64(response)?).map_err(err)?;
        let finished = state
            .finish(
                &mut rand_core::OsRng,
                &self.secret,
                response,
                ClientRegistrationFinishParameters::default(),
            )
            .map_err(err)?;
        Ok(json!({
            "upload": b64(&finished.message.serialize()),
            "exportKey": b64(&finished.export_key),
            "wrapped": b64(&key.wrap_for_account(&finished.export_key, &self.code)),
        })
        .to_string())
    }
}

// -- The engine ---------------------------------------------------------------

/// One community connection's engine. The worker passes it every frame
/// the WebSocket receives and, after each call that can change it
/// (receive, tick, send_text), calls [`Session::take`], saves
/// [`Session::snapshot`] (encrypted) and only then sends the frames
/// `take` returned, so a reload never loses a commit or key package the
/// server has seen. It shows the events and calls [`Session::tick`] at
/// [`Session::next_wakeup`]. A restored session only signs in: when its
/// `signedIn` event reports `member: false`, start a new Session with
/// the join or found intent instead.
#[wasm_bindgen]
pub struct Session {
    engine: Engine,
    /// Asked for something since the last [`Session::take`] that may change
    /// what [`Session::view`] gives, perhaps with no event.
    changed: bool,
}

impl Session {
    /// The engine, for a call that may change what [`Session::view`] gives.
    /// Sending, reading back and what arrives use the engine itself: they
    /// come with each message, and what they change has an event.
    fn changing(&mut self) -> &mut Engine {
        self.changed = true;
        &mut self.engine
    }

    /// [`event_json`], saying whose device the log holds an unopened
    /// message's to be, where it knows one.
    fn with_member(&self, event: &Event) -> Value {
        let mut json = event_json(event);
        if let Event::Unopened { device, .. } = event {
            let member = device.as_ref().and_then(|device| {
                let mut members = self.engine.community()?.members.iter();
                members.find(|(_, m)| m.identity.document().device(device).is_ok())
            });
            json["member"] = json!(member.map(|(id, _)| hex(id)));
        }
        json
    }
}

#[wasm_bindgen]
impl Session {
    /// A session for the identity [`new_identity`] made, on `server`.
    /// `intent` is JSON: `{"found": {"claimToken", "name", "inviteCode"}}`,
    /// `{"join": {"inviteCode"}}`, `{"rotate": {"statement"}}` (take over
    /// the membership of the identity a key change replaced; the statement
    /// encoded, signed) or `{}` (sign in only), each with an
    /// optional `"root"`: the founding entry's hash the community must
    /// have, and optional `"names"`: the names key an invite carried,
    /// used once the log names its id. Codes, the root and the key are
    /// base64url.
    #[wasm_bindgen(constructor)]
    pub fn new(identity: &str, server: &str, intent: &str) -> Result<Session, JsError> {
        Self::make(identity, server, "0", intent)
    }

    /// A session for a conversation's space (a decimal string) on
    /// `server`, opened with [`Session::open_space`] once the server's
    /// space-0 session has signed in on the same connection. Besides the
    /// intents [`Session::new`] takes, `intent` may be `{"start": {kind:
    /// "direct" | "group", name, invitees: [{identity, inviteCode}]}}`
    /// to found a space this account made, identities base64url.
    pub fn in_space(
        identity: &str,
        server: &str,
        space: &str,
        intent: &str,
    ) -> Result<Session, JsError> {
        Self::make(identity, server, space, intent)
    }

    /// The space this session follows, as a decimal string.
    pub fn space(&self) -> String {
        self.engine.space().to_string()
    }

    /// Makes this space 0 session sign in only, for conversations on its
    /// connection, once its server's community moved to another hub.
    pub fn sign_in_only(&mut self) {
        self.changing().sign_in_only();
    }

    /// Opens this session's space on its connection (see
    /// [`Session::in_space`]); its answer signs it in.
    pub fn open_space(&mut self, now_ms: f64) {
        self.changing().open_space(now_ms as u64);
    }

    /// Asks the server for an empty space for a conversation of `kind`
    /// ("direct" or "group"); a `spaceCreated` event names it.
    pub fn create_space(&mut self, kind: &str, now_ms: f64) -> Result<(), JsError> {
        self.changing()
            .create_space(inbox::space_kind(kind)?, now_ms as u64);
        Ok(())
    }

    /// Asks this server (a space 0 session) to copy the conversation
    /// `space` hosted at `from`, whose founding entry's hash is `root`
    /// (base64url), for a move here; `moveProgress` events say how far it
    /// got, `moveRefused` why not.
    pub fn ask_move(
        &mut self,
        from: &str,
        space: &str,
        root: &str,
        now_ms: f64,
    ) -> Result<(), JsError> {
        let space: u64 = space
            .parse()
            .map_err(|_| JsError::new("a space is a decimal number"))?;
        let root: [u8; 32] = unb64(root)?
            .try_into()
            .map_err(|_| JsError::new("a root hash is 32 bytes"))?;
        self.changing().ask_move(from, space, root, now_ms as u64);
        Ok(())
    }

    /// Signs and submits the move of this conversation to `domain`, where
    /// its copy is ready as `space`, made by hand or (`placement`) by
    /// `hub_choice`: a `moved` event follows once it lands, a
    /// `moveRefused` one if it doesn't.
    pub fn move_hub(
        &mut self,
        domain: &str,
        space: &str,
        placement: bool,
        now_ms: f64,
    ) -> Result<bool, JsError> {
        let space: u64 = space
            .parse()
            .map_err(|_| JsError::new("a space is a decimal number"))?;
        let reason = if placement {
            pb::MoveReason::Placement
        } else {
            pb::MoveReason::Manual
        };
        Ok(self
            .changing()
            .move_hub(domain, space, reason, now_ms as u64))
    }

    /// Whether this device is due to share its round trips with this
    /// conversation's members: it hasn't in the last hour.
    pub fn measure_due(&self, now_ms: f64) -> bool {
        self.engine.measure_due(now_ms as u64)
    }

    /// Shares this device's round trips, JSON `[[domain, ms], ...]`, to the
    /// conversation's hub and the servers it may move to, with its members
    /// (only they can read them).
    pub fn measure(&mut self, round_trips: &str, now_ms: f64) -> Result<(), JsError> {
        let round_trips: Vec<(String, u32)> = serde_json::from_str(round_trips).map_err(err)?;
        self.changing().measure(&round_trips, now_ms as u64);
        Ok(())
    }

    /// Of `candidates` (JSON `[domain, ...]`), those placement would move
    /// the conversation to but for their load cards, as JSON.
    pub fn hub_contenders(&self, candidates: &str, now_ms: f64) -> Result<String, JsError> {
        let candidates: Vec<String> = serde_json::from_str(candidates).map_err(err)?;
        Ok(json!(self.engine.hub_contenders(&candidates, now_ms as u64)).to_string())
    }

    /// The server this device should move the conversation to now, by the
    /// verified load cards `loads` (JSON `[{domain, at, cpuSparePct}]`,
    /// as `load_card` reads them), if it is this device's turn.
    pub fn hub_choice(
        &self,
        candidates: &str,
        loads: &str,
        now_ms: f64,
    ) -> Result<Option<String>, JsError> {
        let candidates: Vec<String> = serde_json::from_str(candidates).map_err(err)?;
        let loads: Vec<Value> = serde_json::from_str(loads).map_err(err)?;
        let loads: Vec<(String, moose_core::placement::Load)> = loads
            .iter()
            .filter_map(|l| {
                Some((
                    l.get("domain")?.as_str()?.to_owned(),
                    moose_core::placement::Load {
                        at: l.get("at")?.as_u64()?,
                        cpu_spare_pct: u32::try_from(l.get("cpuSparePct")?.as_u64()?).ok()?,
                    },
                ))
            })
            .collect();
        Ok(self.engine.hub_choice(&candidates, &loads, now_ms as u64))
    }

    /// While reading a copy of this conversation (its home's replica, or
    /// one kept for the hub's network) because its hub can't be reached
    /// (since `since_ms`, Unix ms, 15 minutes or more ago): gathers other
    /// members' reports from the copy's server, then signs and submits the
    /// failover to the copy, after which a `moved` event follows to it.
    /// False when not reading a copy as a member, or too soon.
    pub fn fail_over(&mut self, since_ms: f64, now_ms: f64) -> bool {
        self.changing().fail_over(since_ms as u64, now_ms as u64)
    }

    /// While reading a copy of this conversation because its hub has been
    /// out of reach since `since_ms` (Unix ms), 15 minutes or more: leaves
    /// this member's signed report of it with the copy's server, for a
    /// failover elsewhere to carry. False when not reading a copy as a
    /// member, or too soon.
    pub fn leave_report(&mut self, since_ms: f64, now_ms: f64) -> bool {
        self.changing().leave_report(since_ms as u64, now_ms as u64)
    }

    /// Follows this conversation to the hub its log names (a `moved`
    /// event's `domain` and `space`); open it on that server's connection
    /// next.
    pub fn move_to(&mut self, domain: &str, space: &str) -> Result<(), JsError> {
        let space: u64 = space
            .parse()
            .map_err(|_| JsError::new("a space is a decimal number"))?;
        self.changing().move_to(domain, space).map_err(err)
    }

    /// Asks this server (a space 0 session) to keep a replica of the
    /// conversation `space` hosted at `from`, whose founding entry's hash
    /// is `root` (base64url); `replicaProgress` events say how far it got,
    /// `replicaRefused` why it keeps none.
    pub fn ask_replica(
        &mut self,
        from: &str,
        space: &str,
        root: &str,
        now_ms: f64,
    ) -> Result<(), JsError> {
        let space: u64 = space
            .parse()
            .map_err(|_| JsError::new("a space is a decimal number"))?;
        let root: [u8; 32] = unb64(root)?
            .try_into()
            .map_err(|_| JsError::new("a root hash is 32 bytes"))?;
        self.changing()
            .ask_replica(from, space, root, now_ms as u64);
        Ok(())
    }

    /// Reads this conversation from its replica `space` on `domain` while
    /// its hub can't be reached, read-only: open it on that server's
    /// connection next; `back_to_hub` returns.
    pub fn read_at(&mut self, domain: &str, space: &str) -> Result<(), JsError> {
        let space: u64 = space
            .parse()
            .map_err(|_| JsError::new("a space is a decimal number"))?;
        self.changing().read_at(domain, space).map_err(err)
    }

    /// Reaches this conversation's hub through this device's home
    /// `domain`, which keeps its replica `space`, sending as well as
    /// reading: open it on the home's connection next; `relayEnded` says
    /// when the relay ends, and `back_to_hub` returns.
    pub fn relay_through(&mut self, domain: &str, space: &str) -> Result<(), JsError> {
        let space: u64 = space
            .parse()
            .map_err(|_| JsError::new("a space is a decimal number"))?;
        self.changing().relay_through(domain, space).map_err(err)
    }

    /// Stops reading a replica, or relaying through the home: send this
    /// session's frames on the connection it was on, then open it on its
    /// hub's connection. False when neither.
    pub fn back_to_hub(&mut self) -> bool {
        self.changing().back_to_hub()
    }

    /// Signs the change that turns copies of this conversation on its
    /// members' homes on or off.
    pub fn set_replicas_on_homes(&mut self, on: bool, now_ms: f64) -> bool {
        self.changing().set_replicas_on_homes(on, now_ms as u64)
    }

    /// Signs the change that adds `add` to the servers keeping copies of
    /// this conversation and removes `remove` (domains).
    pub fn set_replica_servers(
        &mut self,
        add: Vec<String>,
        remove: Vec<String>,
        now_ms: f64,
    ) -> bool {
        self.changing()
            .set_replica_servers(&add, &remove, now_ms as u64)
    }

    /// The founding entry's hash of this session's log (base64url), once
    /// it has one.
    pub fn root_hash(&self) -> Option<String> {
        self.engine.root_hash().map(|r| b64(&r))
    }

    fn make(identity: &str, server: &str, space: &str, intent: &str) -> Result<Session, JsError> {
        let space: u64 = space
            .parse()
            .map_err(|_| JsError::new("a space is a decimal number"))?;
        let identity: Value = serde_json::from_str(identity).map_err(err)?;
        let field = |name: &str| -> Result<Vec<u8>, JsError> {
            unb64(identity[name].as_str().ok_or_else(|| JsError::new(name))?)
        };
        let seed = |name: &str| -> Result<SigningKey, JsError> {
            let seed: [u8; 32] = field(name)?.try_into().map_err(|_| JsError::new(name))?;
            Ok(SigningKey::from_seed(&seed))
        };
        let keys = Keys {
            identity: seed("identitySeed")?,
            device: seed("deviceSeed")?,
            document: Signed::decode(field("document")?.as_slice()).map_err(err)?,
            certificate: Signed::decode(field("certificate")?.as_slice()).map_err(err)?,
        };
        let (intent, root, names) = intent_of(intent)?;
        let mut engine = if space == 0 {
            Engine::new(keys, server, intent)
        } else {
            Engine::in_space(keys, server, space, intent)
        }
        .map_err(err)?;
        if let Some(root) = root {
            engine.pin_root(root);
        }
        if let Some(key) = names {
            engine.offer_names_key(key);
        }
        Ok(Self {
            engine,
            changed: false,
        })
    }

    /// A session from a [`Session::snapshot`].
    pub fn restore(state: &[u8], server: &str) -> Result<Session, JsError> {
        Ok(Self {
            engine: Engine::restore(state, server).map_err(err)?,
            changed: false,
        })
    }

    /// Queues a text that [`Session::take`] gave as `queued` after the
    /// state this session is restored from was saved.
    pub fn queue_again(&mut self, text: &[u8]) -> Result<(), JsError> {
        self.engine.queue_again(text).map_err(err)
    }

    /// Queues a text that another session of this device, which ended, gave
    /// as `queued`, unless this one has it, and answers whether it waits here
    /// now ([`Engine::take_over`]).
    pub fn take_over(&mut self, text: &[u8], now_ms: f64) -> Result<bool, JsError> {
        self.changing().take_over(text, now_ms as u64).map_err(err)
    }

    /// Drops the text of `send_id` (16 bytes) if one still waits to be
    /// sent, and answers what to keep beside the state of that, as
    /// [`Session::take`] gives as `queued`; undefined where none does.
    pub fn forget_queued(&mut self, send_id: &[u8]) -> Result<Option<Vec<u8>>, JsError> {
        let id = send_id
            .try_into()
            .map_err(|_| JsError::new("a send id is 16 bytes"))?;
        Ok(self.engine.forget_queued(&id))
    }

    /// The person removes the text of `send_id` (16 bytes), which waits in
    /// a channel whose [`Session::view`] says `awaitsServer`: answers as
    /// [`Session::forget_queued`].
    pub fn take_back(&mut self, send_id: &[u8]) -> Result<Option<Vec<u8>>, JsError> {
        let id = send_id
            .try_into()
            .map_err(|_| JsError::new("a send id is 16 bytes"))?;
        Ok(self.changing().take_back(&id))
    }

    /// Gives a session restored as a member the `{"found": ...}` or
    /// `{"start": ...}` intent that founded its community or conversation,
    /// while its setup isn't yet seen done: once caught up, it adds the
    /// channels and invites the log lacks (see [`Engine::resume_setup`]).
    pub fn resume_setup(&mut self, intent: &str) -> Result<(), JsError> {
        self.changing().resume_setup(intent_of(intent)?.0);
        Ok(())
    }

    /// Whether the log holds all that the founding `intent`, as
    /// [`Session::resume_setup`] takes it, adds after it (see
    /// [`Engine::is_set_up`]).
    pub fn is_set_up(&self, intent: &str) -> Result<bool, JsError> {
        Ok(self.engine.is_set_up(&intent_of(intent)?.0))
    }

    /// What each of `ids` (a JSON list of hex identities) that isn't a member now
    /// is called: `{id: {identity, address, name, nickname, keysChanged}}`, all as
    /// in [`Session::view`], without those that nothing here knows of.
    pub fn former(&self, ids: &str) -> Result<String, JsError> {
        let ids: Vec<String> =
            serde_json::from_str(ids).map_err(|_| JsError::new("ids are a JSON list"))?;
        let mut people = serde_json::Map::new();
        for id in ids {
            let Some(key) = manage::key_hex(&id)
                .ok()
                .and_then(|b| PublicKey::from_bytes(&b).ok())
            else {
                continue;
            };
            let (last, called) = (self.engine.last_said(&key), self.called(&key));
            if last.is_none() && !called.named && called.unsure.is_none() {
                continue;
            }
            let last = last.unwrap_or_default();
            let nickname = moose_core::names::open_nickname(
                self.engine.names_keys(),
                &last.nickname,
                &last.sealed_nickname,
            );
            let (identity, address) = match called.is {
                Some(d) => (hex(&d.identity_key), d.address.to_string()),
                None if called.member_key => {
                    (id.clone(), moose_core::member::address(&key).to_string())
                }
                None => (id.clone(), last.address),
            };
            people.insert(
                id,
                json!({
                    "identity": identity,
                    "address": address,
                    "name": called.name,
                    "nickname": nickname,
                    "keysChanged": called.unsure.map(unsure_name),
                }),
            );
        }
        Ok(Value::Object(people).to_string())
    }

    /// The community's disputed keys, none before it is known.
    fn disputed(&self) -> &std::collections::BTreeMap<PublicKey, u64> {
        static NONE: std::collections::BTreeMap<PublicKey, u64> = std::collections::BTreeMap::new();
        self.engine.community().map_or(&NONE, |c| &c.disputed)
    }

    fn steady(&mut self, now_ms: f64) {
        #[cfg(target_arch = "wasm32")]
        self.engine.steady(now_ms as u64, performance_now() as u64);
        #[cfg(not(target_arch = "wasm32"))]
        let _ = now_ms;
    }

    /// Takes a frame from the WebSocket. After an error, reconnect.
    pub fn receive(&mut self, frame: &[u8], now_ms: f64) -> Result<(), JsError> {
        self.steady(now_ms);
        self.engine.receive(frame, now_ms as u64).map_err(err)
    }

    pub fn tick(&mut self, now_ms: f64) {
        self.steady(now_ms);
        self.engine.tick(now_ms as u64);
    }

    /// Asks the server something whose answer changes nothing, so the
    /// connection isn't closed as idle: call it on a connection that has
    /// sent nothing for a minute.
    pub fn keep_open(&mut self, now_ms: f64) {
        self.engine.keep_open(now_ms as u64);
    }

    /// Whether an answer is due that may be large: a slow line may bring
    /// nothing else for a while.
    pub fn awaits_much(&self) -> bool {
        self.engine.awaits_much()
    }

    /// When to call [`Session::tick`] next (Unix ms), or undefined.
    pub fn next_wakeup(&self) -> Option<f64> {
        self.engine.next_wakeup().map(|t| t as f64)
    }

    /// The connection closed; call before using a new one.
    pub fn disconnected(&mut self) {
        self.changing().disconnected();
    }

    /// Whether this space's log lists this device: until it does, the
    /// server refuses its wakes.
    pub fn lists_this_device(&self) -> bool {
        self.engine.log_lists_this_device()
    }

    /// Asks this space's server to wake this device through its home
    /// while it isn't connected: `token` base64url from the home's
    /// `POST /v1/push/tokens` (empty stops it), `level` "all",
    /// "mentions" or "none". `places` is the JSON `wakePlaces` gives: the
    /// channels with a level of their own and the threads followed or not.
    pub fn set_wake(
        &mut self,
        token: &str,
        level: &str,
        places: &str,
        now_ms: f64,
    ) -> Result<(), JsError> {
        let level = wake_level(level)?;
        let (channels, threads) = wake_places(places)?;
        self.changing()
            .set_wake(unb64(token)?, level, channels, threads, now_ms as u64);
        Ok(())
    }

    /// Whether a message `sender` (hex identity) wrote in `channel`
    /// mentions this member, by the rules its server wakes by. False
    /// before the log loads.
    pub fn mentions_me(&self, channel: f64, sender: &str, text: &str, now_ms: f64) -> bool {
        let (Some(c), Some(sender)) = (
            self.engine.community(),
            moose_client::mentions::hex32(sender).and_then(|k| PublicKey::from_bytes(&k).ok()),
        ) else {
            return false;
        };
        moose_client::mentions::mentions_me(
            c,
            &self.engine.identity(),
            &sender,
            channel as Id,
            text,
            (now_ms / 1000.0) as u64,
        )
    }

    pub fn send_text(&mut self, channel: f64, text: &str, now_ms: f64) {
        self.engine.send_text(channel as Id, text, now_ms as u64);
    }

    /// Sends the command `name` with `args` in `channel` for the bot
    /// `bot` (hex identity), sealed so only the bot reads it.
    pub fn send_command(
        &mut self,
        channel: f64,
        bot: &str,
        name: &str,
        args: &str,
        now_ms: f64,
    ) -> Result<(), JsError> {
        let bot = manage::key_hex(bot)
            .ok()
            .and_then(|b| PublicKey::from_bytes(&b).ok())
            .ok_or_else(|| JsError::new("bot is a hex identity"))?;
        self.engine
            .send_command(channel as Id, &bot, name, args, now_ms as u64);
        Ok(())
    }

    /// Whether this app relays webhook posts it may relay (on by default).
    pub fn set_relaying(&mut self, on: bool, now_ms: f64) {
        self.changing().set_relaying(on, now_ms as u64);
    }

    /// As send_text, with uploaded files: `attachments` is a JSON array
    /// of `{blob, readSecret, key, name, type, size, paddedSize?}`, bytes
    /// base64url; `paddedSize` is 0 or absent for a file sent unpadded.
    pub fn send_message(
        &mut self,
        channel: f64,
        text: &str,
        attachments: &str,
        now_ms: f64,
    ) -> Result<String, JsError> {
        self.send_placed(channel, "", "", text, attachments, now_ms)
    }

    /// As send_message, placed: `thread` is `""` for none, else the JSON
    /// `{id, hash}` (hash base64url) of the thread's root as its message
    /// event gave them; `title` is a forum post's title, else `""`.
    /// Answers as send_content.
    pub fn send_placed(
        &mut self,
        channel: f64,
        thread: &str,
        title: &str,
        text: &str,
        attachments: &str,
        now_ms: f64,
    ) -> Result<String, JsError> {
        let thread = if thread.is_empty() {
            None
        } else {
            Some(thread_ref(
                &serde_json::from_str(thread)
                    .map_err(|_| JsError::new("a thread is JSON {id, hash}"))?,
            )?)
        };
        let list: Value = serde_json::from_str(attachments)
            .map_err(|_| JsError::new("attachments are a JSON array"))?;
        let parsed = attachments_of(&list)?;
        let reference =
            self.engine
                .send_placed(channel as Id, thread, title, text, parsed, now_ms as u64);
        Ok(b64(&reference))
    }

    /// Replaces a channel's pins: `pins` is a JSON array of `{id, hash}`
    /// (hash base64url), newest pin first; answered by a pins event.
    pub fn set_pins(&mut self, channel: f64, pins: &str, now_ms: f64) -> Result<(), JsError> {
        let list: Vec<Value> =
            serde_json::from_str(pins).map_err(|_| JsError::new("pins are a JSON array"))?;
        let pins = list.iter().map(thread_ref).collect::<Result<Vec<_>, _>>()?;
        self.changing().set_pins(channel as Id, pins, now_ms as u64);
        Ok(())
    }

    /// Closes a forum post or marks it solved, or takes that back
    /// ([`Engine::set_post_state`]). `post` is JSON: `{id, hash, ref,
    /// disappearsAfter, targetTime}`, as its message event gave them, the
    /// last two for how long it stays.
    pub fn set_post_state(
        &mut self,
        channel: f64,
        post: &str,
        closed: bool,
        solved: bool,
        now_ms: f64,
    ) -> Result<(), JsError> {
        let post: Value =
            serde_json::from_str(post).map_err(|_| JsError::new("a post is a JSON object"))?;
        let reference = unb64(post["ref"].as_str().unwrap_or_default())?
            .try_into()
            .map_err(|_| JsError::new("a message's ref is 16 bytes"))?;
        let lasting = Lasting {
            after: u32::try_from(post["disappearsAfter"].as_u64().unwrap_or(0)).unwrap_or(0),
            since: post["targetTime"].as_u64().unwrap_or(0),
        };
        self.changing().set_post_state(
            channel as Id,
            thread_ref(&post)?,
            reference,
            closed,
            solved,
            lasting,
            now_ms as u64,
        );
        Ok(())
    }

    /// Fetches the posts of forum `channel` last answered before message
    /// `before` (0: the first), or with `newest` sent before it; answered by
    /// a postsRead event.
    pub fn load_posts(&mut self, channel: f64, before: f64, newest: bool) {
        self.engine.load_posts(channel as Id, before as u64, newest);
    }

    /// Fetches the replies before message `before` (0: the newest) in the
    /// thread `root` roots in `channel`, answered by a threadRead event.
    pub fn load_thread(&mut self, channel: f64, root: f64, before: f64) {
        self.engine
            .load_thread(channel as Id, root as u64, before as u64);
    }

    /// Fetches the headlines in the threads the messages `roots` (a JSON
    /// array) of `channel` root, answered by messages and then a
    /// headlinesRead event.
    pub fn load_headlines(&mut self, channel: f64, roots: &str) -> Result<(), JsError> {
        let roots: Vec<u64> =
            serde_json::from_str(roots).map_err(|_| JsError::new("roots are a JSON array"))?;
        self.engine.load_headlines(channel as Id, roots);
        Ok(())
    }

    /// Fetches the messages `ids` (a JSON array) of `channel` once more, which
    /// the app lost since.
    pub fn load_again(&mut self, channel: f64, ids: &str) -> Result<(), JsError> {
        self.engine
            .load_again(channel as Id, serde_json::from_str(ids)?);
        Ok(())
    }

    /// Seconds until slow mode lets this member send in `channel` again; 0
    /// where nothing holds them back.
    pub fn slow_wait(&self, channel: f64, now_ms: f64) -> f64 {
        self.engine
            .slowmode_wait(channel as Id, (now_ms / 1000.0) as u64) as f64
    }

    /// Whether `channel`'s newest messages were read on this connection.
    pub fn has_newest(&self, channel: f64) -> bool {
        self.engine.has_newest(channel as Id)
    }

    /// The channels (a JSON array) where what the app keeps by message number
    /// isn't settled after a failover: right after restoring too.
    pub fn unsettled_channels(&self) -> String {
        json!(self.engine.unsettled_channels()).to_string()
    }

    /// Another number after each failover that has all messages read anew, in
    /// the same saved state as the numbers of the messages; 0 before the first.
    pub fn times_read_anew(&self) -> f64 {
        self.engine.times_read_anew() as f64
    }

    /// The app has saved what follows from the `copiedThrough` of `channel`
    /// that named a number: it isn't told again. The state changes with it.
    pub fn copied_through_kept(&mut self, channel: f64) {
        self.changing().copied_through_kept(channel as Id);
    }

    /// Fetches messages of `channel` by id: `ids` is a JSON array of
    /// numbers, at most 50 used.
    pub fn load_messages(&mut self, channel: f64, ids: &str) -> Result<(), JsError> {
        let ids: Vec<u64> =
            serde_json::from_str(ids).map_err(|_| JsError::new("ids are a JSON array"))?;
        self.engine.load_messages(channel as Id, ids);
        Ok(())
    }

    /// Sends a person's message given as JSON: `{kind: "text", text,
    /// attachments, replyTo?, emoji?, previews?, thread?, title?, call?}`
    /// (`call`: "missed" or "declined", for a text that stands for a call),
    /// `{kind: "reaction", target, emoji, custom?, remove}` or `{kind:
    /// "edit", target, text, emoji?, previews?}`; `targetRef` (base64url)
    /// is the `ref` of the message replied to, reacted to or edited.
    /// Attachments are as send_message takes them, `thread` and `title` as
    /// send_placed takes them (`thread` as `{id, hash}`; for a reaction or
    /// edit, the thread of the message it names); an emoji is
    /// `{name, type, image}` and a preview `{url, title, description, site,
    /// imageType, image}`, bytes base64url. A forum post and an edit of one take
    /// `tags`, its tag ids: absent, an edit leaves them. `quiet: true` is for one that
    /// shows nothing, which wakes no device. A message the engine refuses
    /// gets a failed event. A library's messages take `library`, as their
    /// message events give it, and one that publishes a release set names it
    /// in `set` (base64url). `sendId` (16 random bytes, base64url) makes
    /// later tries of it one message: those have the same one, and `again`.
    /// `disappearsAfter` is what the message a reaction or edit names has,
    /// with its `serverTime` as `targetTime`, or what the first try of a text
    /// sent again had; a text without one stays as the timer says now.
    /// Answers the `ref` its message event has once it
    /// is sent, and its failed event in `unsent` if it isn't.
    pub fn send_content(
        &mut self,
        channel: f64,
        message: &str,
        now_ms: f64,
    ) -> Result<String, JsError> {
        let m: Value = serde_json::from_str(message)
            .map_err(|_| JsError::new("a message is a JSON object"))?;
        let text = || m["text"].as_str().unwrap_or_default().to_owned();
        let target = || -> Result<u64, JsError> {
            m["target"]
                .as_u64()
                .ok_or_else(|| JsError::new("a reaction, edit or vote names its target"))
        };
        let target_ref = || unb64(m["targetRef"].as_str().unwrap_or_default());
        let thread = match &m["thread"] {
            Value::Null => None,
            t => Some(thread_ref(t)?),
        };
        let kind = match m["kind"].as_str() {
            Some("text") => pb::content::Kind::Text(pb::Text {
                body: text(),
                reply_to: m["replyTo"]
                    .as_u64()
                    .map(|id| id.to_be_bytes().to_vec())
                    .unwrap_or_default(),
                attachments: attachments_of(&m["attachments"])?,
                emoji: emoji_of(&m["emoji"])?,
                previews: previews_of(&m["previews"])?,
                reply_ref: target_ref()?,
                // The engine puts the profile key on as it seals.
                profile_key: Vec::new(),
                title: m["title"].as_str().unwrap_or_default().to_owned(),
                tags: tag_ids(&m["tags"])?.unwrap_or_default(),
                call: match m["call"].as_str() {
                    Some("missed") => pb::CallNote::Missed,
                    Some("declined") => pb::CallNote::Declined,
                    _ => pb::CallNote::None,
                }
                .into(),
                poll: poll_of(&m["poll"])?,
                ..text_library(&m["library"])?
            }),
            Some("vote") => pb::content::Kind::PollVote(pb::PollVote {
                target: target()?,
                target_ref: target_ref()?,
                choices: serde_json::from_value(m["choices"].clone())
                    .map_err(|_| JsError::new("a vote's choices are a JSON array of numbers"))?,
            }),
            Some("reaction") => pb::content::Kind::Reaction(pb::Reaction {
                target: target()?,
                emoji: m["emoji"].as_str().unwrap_or_default().to_owned(),
                custom: match &m["custom"] {
                    Value::Null => None,
                    e => Some(one_emoji(e)?),
                },
                remove: m["remove"].as_bool().unwrap_or_default(),
                target_ref: target_ref()?,
            }),
            Some("edit") => pb::content::Kind::Edit(pb::Edit {
                target: target()?,
                title: m["title"].as_str().unwrap_or_default().to_owned(),
                // Absent leaves the post's tags; `[]` takes them off.
                tags: tag_ids(&m["tags"])?.map(|ids| pb::PostTags { ids }),
                body: text(),
                emoji: emoji_of(&m["emoji"])?,
                previews: previews_of(&m["previews"])?,
                target_ref: target_ref()?,
                library: edit_library(&m["library"]),
                ..Default::default()
            }),
            _ => {
                return Err(JsError::new(
                    "a message's kind is text, reaction, edit or vote",
                ));
            }
        };
        for a in list_of(&m["attachments"], "attachments")? {
            if let (Some(blob), Some(secret)) = (a["blob"].as_str(), a["attachSecret"].as_str()) {
                self.engine.attaches_with(&unb64(blob)?, unb64(secret)?);
            }
        }
        let (channel, now_ms) = (channel as Id, now_ms as u64);
        let content = pb::Content { kind: Some(kind) };
        let send_id = match m["sendId"].as_str() {
            None if m["quiet"] == json!(true) => {
                let reference = self.engine.send_quietly(channel, content, now_ms);
                return Ok(b64(&reference));
            }
            None => None,
            Some(id) => Some(
                unb64(id)?
                    .try_into()
                    .map_err(|_| JsError::new("a send id is 16 bytes"))?,
            ),
        };
        let lasting = m["disappearsAfter"].as_u64().map(|after| Lasting {
            after: u32::try_from(after).unwrap_or(0),
            since: m["targetTime"].as_u64().unwrap_or(0),
        });
        let sending = Sending {
            thread,
            send_id,
            again: send_id.is_some() && m["again"].as_bool().unwrap_or_default(),
            lasting,
            set: m["set"].as_str().map(unb64).transpose()?,
            saw_signed: m["sawSigned"].as_bool(),
            ..Sending::new(content)
        };
        let reference = self.engine.send(channel, sending, now_ms);
        Ok(b64(&reference))
    }

    /// The messages written here that their servers haven't taken, an
    /// earlier run's too, as a JSON array in the order they go: `{ref,
    /// sendId, channel, queuedAt, thread, title, text, attachments, replyTo,
    /// targetRef, emoji, previews}`, each as its message event gives it;
    /// `queuedAt` is in Unix seconds, 0 where that isn't known.
    pub fn queued(&self) -> String {
        Value::from(
            self.engine
                .queued()
                .iter()
                .map(unsent_json)
                .collect::<Vec<_>>(),
        )
        .to_string()
    }

    /// Deletes this member's own message for everyone
    /// ([`Engine::delete_message`]). `named` is JSON: `[{id, ref}]`, the
    /// message and then its edits; `thread` as `{id, hash}`, or empty;
    /// `signing` is `known` when the server knows who sent them, `agreed`
    /// when the person agreed that it may learn it, or empty.
    pub fn delete_message(
        &mut self,
        channel: f64,
        named: &str,
        thread: &str,
        signing: &str,
        now_ms: f64,
    ) -> Result<(), JsError> {
        let named: Vec<Value> =
            serde_json::from_str(named).map_err(|_| JsError::new("messages are a JSON list"))?;
        let named = named
            .iter()
            .map(|m| {
                let id = m["id"].as_u64()?;
                let reference = unb64(m["ref"].as_str()?).ok()?.try_into().ok()?;
                Some((id, reference))
            })
            .collect::<Option<Vec<(u64, [u8; 16])>>>()
            .ok_or_else(|| JsError::new("a message to delete has an id and a ref"))?;
        let thread = match thread {
            "" => None,
            t => Some(thread_ref(
                &serde_json::from_str(t).map_err(|_| JsError::new("a thread is a JSON object"))?,
            )?),
        };
        let signing = match signing {
            "known" => Signing::Known,
            "agreed" => Signing::IfNeeded,
            _ => Signing::Never,
        };
        self.engine
            .delete_message(channel as Id, &named, thread, signing, now_ms as u64);
        Ok(())
    }

    /// The person chose to send in `channel` though it was opened, as its
    /// `opened` with this `entry` shows: what waits there goes out.
    pub fn send_anyway(&mut self, channel: f64, entry: f64, now_ms: f64) {
        let (channel, entry) = (channel as Id, entry as u64);
        self.engine.send_anyway(channel, entry, now_ms as u64);
    }

    /// The person's answer where [`Session::view`] showed the channel's
    /// `ownerAway`, with `since` of its `trust`: to send anyway, or to wait.
    pub fn answer_away(&mut self, channel: f64, since: f64, send: bool, now_ms: f64) {
        self.changing()
            .answer_away(channel as Id, since as u64, send, now_ms as u64);
    }

    /// The person's answer where [`Session::view`] showed the channel's
    /// `signedAsks`: what waits there goes, signed in.
    pub fn send_signed(&mut self, channel: f64, now_ms: f64) {
        self.changing().send_signed(channel as Id, now_ms as u64);
    }

    /// The other answer to it: nothing that waits there goes. Gives the send
    /// ids of the messages among it as a JSON array of base64, for the app to
    /// take into a field ([`Session::take_back`]); edits and reactions are
    /// given up.
    pub fn keep_for_signed(&mut self, channel: f64, now_ms: f64) -> String {
        let (channel, now_ms) = (channel as Id, now_ms as u64);
        let held = self.changing().keep_for_signed(channel, now_ms);
        Value::from(held.iter().map(|id| b64(id)).collect::<Vec<_>>()).to_string()
    }

    /// Whether nothing goes out, and nobody is asked, while nobody in charge
    /// was seen for a week. Not kept across a restore.
    pub fn stop_while_away(&mut self, never: bool) {
        self.changing().stop_while_away(never);
    }

    /// This app shows and sets statuses. Call it before connecting.
    pub fn use_statuses(&mut self) {
        self.engine.use_statuses();
    }

    /// What this member shows here, as JSON: `{status: {changedAt (Unix ms),
    /// state ("online", "away" or "dnd"), stateUntil, emoji, text,
    /// textUntil, ownText} or null for nothing, hidden, automatic}`, times
    /// in Unix seconds, 0 for until changed. `from`: "chosen" where the person
    /// has just chosen it on this device; "read" where it was read since this
    /// connection signed in, from what their devices share; "kept" for what
    /// this device knew before. Refuses one that doesn't fit.
    pub fn set_status(&mut self, wish: &str, from: &str, now_ms: f64) -> Result<(), JsError> {
        let from = status::source(from).ok_or_else(|| JsError::new("Not a source."))?;
        let wish = status::wish(wish).ok_or_else(|| JsError::new("That status is too long."))?;
        self.engine.set_status(wish, from, now_ms as u64);
        Ok(())
    }

    /// Whether this device is used, for the session in space 0 of the
    /// account's home, which answers all of the account's with
    /// `accountActivity`.
    pub fn set_idle(&mut self, idle: bool, now_ms: f64) {
        self.engine.set_idle(idle, now_ms as u64);
    }

    /// The channel the person looks at, if any, of this community or
    /// conversation: it isn't kept waiting by what others ask for.
    pub fn set_open_channel(&mut self, channel: Option<f64>) {
        self.engine.set_open_channel(channel.map(|c| c as Id));
    }

    /// Asks how the server's machine is doing, for the owner of its own
    /// community: a `hostState` event follows, or nothing.
    pub fn fetch_host_state(&mut self, now_ms: f64) {
        self.engine.fetch_host_state(now_ms as u64);
    }

    /// Asks it, as the owner, for a backup now, or with `update` for the next
    /// version tonight. A `hostState` event follows, or one that says why not.
    pub fn ask_host(&mut self, update: bool, now_ms: f64) {
        let wish = if update {
            pb::HostWish::Update
        } else {
            pb::HostWish::Backup
        };
        self.engine.ask_host(wish, now_ms as u64);
    }

    /// Names the names here anew, once `nameAnewAt` has come; false where
    /// this member may not.
    pub fn name_anew(&mut self, now_ms: f64) -> bool {
        self.changing().name_anew(now_ms as u64)
    }

    /// `{served, hidden}` as JSON: whether this server keeps statuses, and
    /// whether it says this member is offline (null before it told).
    pub fn status_kept(&self) -> String {
        json!({
            "served": self.engine.statuses_served(),
            "hidden": self.engine.status_hidden(),
        })
        .to_string()
    }

    /// What members say of themselves now, as JSON: `{<member id>: {state,
    /// stateUntil, emoji, text, textUntil, ownText}}`, of those who say
    /// something. Read it again at `statusesChanged`.
    pub fn statuses(&self) -> String {
        let members = self.engine.community().into_iter();
        let all = members.flat_map(|c| c.members.keys()).filter_map(|id| {
            let status = self.engine.status_of(id)?;
            Some((hex(id), status::shown(&status)))
        });
        Value::Object(all.collect()).to_string()
    }

    /// The secret path a private server's addresses start with, for members
    /// who signed in there; else undefined. Never logged.
    pub fn door(&self) -> Option<String> {
        self.engine.door().map(str::to_owned)
    }

    /// Whether a deletion in `channel` may go without telling the server
    /// who sends it ([`Engine::seals_deletions`]).
    pub fn seals_deletions(&self, channel: f64) -> bool {
        self.engine.seals_deletions(channel as Id)
    }

    /// The edits still to be sent, oldest first: a JSON array of `{channel,
    /// target, targetRef, text, sendId, queuedAt, emoji, previews}`.
    pub fn edits_queued(&self) -> String {
        let edits: Vec<_> = self.engine.edits_queued().iter().map(edit_json).collect();
        json!(edits).to_string()
    }

    /// The messages moderators deleted, as the log held here says: JSON
    /// `[[channel, id]]`.
    pub fn deleted_by_log(&self) -> String {
        json!(self.engine.deleted_by_log()).to_string()
    }

    /// Asks for every deletion in `channel` after message `after` once more.
    pub fn hear_deletions_again(&mut self, channel: f64, after: f64) {
        self.engine
            .hear_deletions_again(channel as Id, after as u64);
    }

    /// The deletions still to be sent: JSON `[[channel, id]]`.
    pub fn deletions_queued(&self) -> String {
        json!(self.engine.deletions_queued()).to_string()
    }

    /// Asks for an upload of `size` sealed bytes to `channel`; answered
    /// by an uploadReady or uploadRefused event carrying the handle
    /// returned. `read_hash` is base64url, and so is `set`: in a library, the
    /// release set the file is one of, or with `list` the file listing them.
    pub fn create_upload(
        &mut self,
        channel: f64,
        size: f64,
        read_hash: &str,
        set: Option<String>,
        list: bool,
        now_ms: f64,
    ) -> Result<f64, JsError> {
        let set = set.map(|set| unb64(&set)).transpose()?;
        Ok(self.engine.create_upload(
            channel as Id,
            size as u64,
            unb64(read_hash)?,
            set,
            list,
            now_ms as u64,
        ) as f64)
    }

    /// What files of the server's own community are asked for with, in the
    /// header `moose-pass`; undefined while it is on its way, and empty where
    /// the server gives this member no more for now, and "clock" where this
    /// device's clock is too far off.
    pub fn read_pass(&mut self, now_ms: f64) -> Option<String> {
        match self.engine.read_pass(now_ms as u64) {
            ReadPass::Ready(pass) => Some(b64(&pass)),
            ReadPass::Coming => None,
            ReadPass::None => Some(String::new()),
            ReadPass::ClockOff => Some("clock".into()),
        }
    }

    /// The server answered 401 to `pass`.
    pub fn read_pass_over(&mut self, pass: &str) -> Result<(), JsError> {
        self.engine.read_pass_over(&unb64(pass)?);
        Ok(())
    }

    /// Asks for a release set ([`Engine::open_set`]); answered by a setOpened
    /// or setRefused event carrying the handle returned.
    pub fn open_set(&mut self, channel: f64, thread: f64, adds_to: f64) -> f64 {
        self.engine
            .open_set(channel as Id, thread as u64, adds_to as u64) as f64
    }

    /// Asks for this member's unfinished sets in `channel`; answered by a
    /// setsRead event.
    pub fn load_sets(&mut self, channel: f64) {
        self.engine.load_sets(channel as Id);
    }

    /// Gives up the unfinished set (base64url) and its files.
    pub fn drop_set(&mut self, set: &str) -> Result<(), JsError> {
        self.engine.drop_set(unb64(set)?);
        Ok(())
    }

    /// Gives up an upload (base64url blob id) not sent with a message, with
    /// the `attachSecret` it came with, if any.
    pub fn remove_upload(
        &mut self,
        blob: &str,
        attach_secret: Option<String>,
        now_ms: f64,
    ) -> Result<(), JsError> {
        let blob = unb64(blob)?;
        if let Some(secret) = attach_secret {
            self.engine.attaches_with(&blob, unb64(&secret)?);
        }
        self.engine.remove_upload(blob, now_ms as u64);
        Ok(())
    }

    /// A newer document of this identity (encoded, signed), stored at the
    /// home or read from it: pushed to this server and carried into its
    /// log. An older one, or one no longer listing this device, is ignored.
    pub fn set_document(&mut self, document: &str, now_ms: f64) -> Result<(), JsError> {
        self.changing()
            .set_document(signed(document)?, now_ms as u64);
        Ok(())
    }

    /// This member's profile behind its member key ([`member_identity`]'s
    /// `profile`), sent sealed in its next text in each channel; empty for
    /// a session on the identity itself.
    ///
    /// `former`: the identity keys (base64url) this account had before while its
    /// member key stayed.
    pub fn set_member_profile(
        &mut self,
        profile: &str,
        former: Vec<String>,
    ) -> Result<(), JsError> {
        let former = former.iter().map(|key| public_key(key));
        let former = former.collect::<Result<Vec<_>, _>>()?;
        let engine = self.changing();
        engine.set_own_former(former);
        engine.set_member_profile(unb64(profile)?);
        Ok(())
    }

    /// The profile key (unpadded base64url, 32 bytes) sent with each text
    /// from now on; empty to send none.
    pub fn set_profile_key(&mut self, key: &str) -> Result<(), JsError> {
        self.changing().set_profile_key(unb64(key)?);
        Ok(())
    }

    /// Joins `channel`'s call, preferring `via`'s LiveKit (a server's
    /// name; this server's own for none other): a `callToken` event
    /// follows, or a `callTicket` to redeem at the server the call is
    /// held on, then `callKeys` events with the keys to put into the
    /// keyring, in that order, and `callPeople` ones.
    pub fn join_call(&mut self, channel: f64, via: &str, now_ms: f64) {
        self.changing().join_call(channel as Id, via, now_ms as u64);
    }

    /// The app has no connection to the call's room for now.
    pub fn call_room_unseen(&mut self, channel: f64) {
        self.changing().call_room_unseen(channel as Id);
    }

    /// LiveKit's participants in the call's room, as the JSON array of
    /// their identities (each a device key, unpadded base64url). Others
    /// are left out.
    pub fn call_room(
        &mut self,
        channel: f64,
        identities: &str,
        now_ms: f64,
    ) -> Result<(), JsError> {
        let identities: Vec<String> = serde_json::from_str(identities).map_err(err)?;
        let devices: Vec<PublicKey> = identities
            .iter()
            .filter_map(|i| PublicKey::from_bytes(&unb64(i).ok()?).ok())
            .collect();
        self.changing()
            .call_room(channel as Id, &devices, now_ms as u64);
        Ok(())
    }

    /// Frames of `device` (a device key, unpadded base64url) have come for a
    /// second and none opened (`blind`: to be said each second while it is so),
    /// or they open again.
    pub fn call_blind(
        &mut self,
        channel: f64,
        device: &str,
        blind: bool,
        now_ms: f64,
    ) -> Result<(), JsError> {
        let device = PublicKey::from_bytes(&unb64(device)?).map_err(err)?;
        self.changing()
            .call_blind(channel as Id, &device, blind, now_ms as u64);
        Ok(())
    }

    pub fn leave_call(&mut self, channel: f64, now_ms: f64) {
        self.changing().leave_call(channel as Id, now_ms as u64);
    }

    /// Asks for a change to the community, as JSON (see
    /// [`manage::change_of`]). A change refused at once comes back as a
    /// `failed` event. With `anew: true` beside its `kind`, one that writes
    /// a name may name a new key while others may hold the older one
    /// (`mayNameAnew` in the view): only where the person said so.
    pub fn act(&mut self, action: &str, now_ms: f64) -> Result<(), JsError> {
        let action: Value = serde_json::from_str(action).map_err(err)?;
        // `{kind: "signedSending", channel, hours: 0 | 1 | 8 | 24}`: texts
        // there go signed in for so long, or no more.
        if action["kind"] == "signedSending" {
            let (channel, hours) = manage::signed_sending(&action)?;
            self.changing()
                .signed_sending(channel, hours, now_ms as u64);
            return Ok(());
        }
        let change = match (action["kind"].as_str(), self.engine.community()) {
            // `{kind: "approve", member}`: lets a member held back by the
            // approval level take part.
            (Some("approve"), Some(c)) => manage::approval(c, &action)?,
            // `{kind: "offerCommunity", member, recovery, sealedRecovery?}`.
            (Some("offerCommunity"), Some(c)) => manage::offer(c, &action)?,
            _ => manage::change_of(&action)?,
        };
        if let moose_proto::v1::community_entry::Change::DeleteMessage(d) = &change
            && let Some(id) = action["id"].as_u64()
        {
            // `ref`: which message that is, should its number come to be
            // another's before the server has the change.
            let of = action["ref"].as_str().and_then(|of| unb64(of).ok());
            let of = of.and_then(|of| of.try_into().ok());
            self.changing()
                .delete_as_moderator(d.channel, id, of, now_ms as u64);
        } else if action["anew"].as_bool() == Some(true) {
            self.changing().change_anew(change, now_ms as u64);
        } else {
            self.changing().change(change, now_ms as u64);
        }
        Ok(())
    }

    /// Reports message `id` of `channel` to its moderators, for `reason`
    /// ("spam", "harassment", "harmful" or "other") with an optional
    /// comment: a `reported` event follows, or a `failed` one.
    pub fn report(&mut self, channel: f64, id: f64, reason: &str, comment: &str, now_ms: f64) {
        let reason = match reason {
            "spam" => pb::ReportReason::Spam,
            "harassment" => pb::ReportReason::Harassment,
            "harmful" => pb::ReportReason::Harmful,
            _ => pb::ReportReason::Other,
        };
        self.changing()
            .report(channel as Id, id as u64, reason, comment, now_ms as u64);
    }

    /// The automod rule a text from `sender` (hex identity) in `channel`,
    /// or its forum post title (empty for none),
    /// matches under the rules as they stand, if any: such a text is shown
    /// hidden. Judges texts shown from what this device kept, and ones
    /// shown before the rules changed.
    pub fn held(&self, sender: &str, channel: f64, title: &str, text: &str) -> Option<String> {
        let sender = PublicKey::from_bytes(&manage::key_hex(sender).ok()?).ok()?;
        self.engine
            .automod_hold_post(&sender, channel as Id, title, text)
    }

    /// Asks again for the open reports this device holds, for a moderator:
    /// a `reports` event follows.
    pub fn fetch_reports(&mut self) {
        self.changing().fetch_reports(true);
    }

    /// Closes report `id` for every moderator.
    pub fn close_report(&mut self, id: f64, now_ms: f64) {
        self.changing().close_report(id as u64, now_ms as u64);
    }

    /// Creates an invite that lapses after `hours` (0: never) and allows
    /// `max_uses` joins (0: any number); returns its secret code, which
    /// the invite link carries after `#`. A join proves the code rather
    /// than revealing it, so nobody reading the log learns a link that
    /// still works (apps before 0.3.0 can't join by it).
    /// Errs when the change is refused at once (the reason also comes as a
    /// `failed` event).
    pub fn create_invite(
        &mut self,
        hours: f64,
        max_uses: f64,
        now_ms: f64,
    ) -> Result<String, JsError> {
        let code = moose_core::community::new_invite_code();
        let expires_at = if hours > 0.0 {
            (now_ms / 1000.0) as u64 + (hours * 3600.0) as u64
        } else {
            0
        };
        let change =
            moose_proto::v1::community_entry::Change::CreateInvite(moose_proto::v1::CreateInvite {
                code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
                expires_at,
                max_uses: max_uses as u32,
                code_key: moose_core::community::invite_code_key(&code)
                    .public()
                    .to_vec(),
                ..Default::default()
            });
        if !self.changing().change(change, now_ms as u64) {
            return Err(JsError::new("The invite couldn't be made."));
        }
        Ok(b64(&code))
    }

    /// The person leaves what the view's `leftOpen` or `stillThere` names
    /// `id` as it is: it isn't shown there again.
    pub fn let_be(&mut self, id: &str) {
        if let Ok(id) = unb64(id) {
            self.changing().let_be(&id);
        }
    }

    /// The person takes away again what the view's `leftOpen` names `id`.
    /// False when that is refused at once (the reason comes as a `failed`
    /// event), or it isn't there any more.
    pub fn take_again(&mut self, id: &str, now_ms: f64) -> bool {
        unb64(id).is_ok_and(|id| self.changing().take_again(&id, now_ms as u64))
    }

    /// The person goes on with the state of a server that went back to an
    /// older one, as the view's `wentOn` says by `id`. False where there is
    /// nothing to decide, or it says something else by now.
    pub fn go_on(&mut self, id: &str) -> bool {
        self.changing().go_on(id)
    }

    /// Revokes each live invite for anyone that reveals its code, which
    /// must go before servers keep copies of the community. False when one
    /// is refused at once (the reason comes as a `failed` event).
    pub fn revoke_revealing_invites(&mut self, now_ms: f64) -> bool {
        let hashes = self
            .engine
            .community()
            .map(|c| c.revealing_invites((now_ms / 1000.0) as u64))
            .unwrap_or_default();
        hashes.into_iter().all(|hash| {
            let change = moose_proto::v1::community_entry::Change::RevokeInvite(
                moose_proto::v1::RevokeInvite {
                    code_hash: hash.to_vec(),
                },
            );
            self.changing().change(change, now_ms as u64)
        })
    }

    /// What `identity` (hex) is called, also once they left, as JSON `{name,
    /// keysChanged}`, both as in [`Session::view`]; None where nothing here gives a
    /// name or a doubt.
    pub fn name_of(&self, identity: &str) -> Option<String> {
        let id = moose_core::keys::PublicKey::from_bytes(&manage::key_hex(identity).ok()?).ok()?;
        let called = self.called(&id);
        let unsure = called.unsure.map(unsure_name);
        (called.named || unsure.is_some())
            .then(|| json!({"name": called.name, "keysChanged": unsure}).to_string())
    }

    /// Signed changes of keys show that two of the view's `doubt` of the
    /// member `member` (hex) are one person: `held`, who counted as that was
    /// asked, and `other` (of its `seen`; both base64url) by their `newer` key, or
    /// by one from before. False where that isn't in doubt any more, or another
    /// counts since: that one is asked about anew.
    pub fn settle_doubt(&mut self, member: &str, held: &str, other: &str, newer: bool) -> bool {
        let key = |bytes: Option<Vec<u8>>| PublicKey::from_bytes(&bytes?).ok();
        let member = key(manage::key_hex(member).ok());
        let (held, other) = (key(unb64(held).ok()), key(unb64(other).ok()));
        let (Some(member), Some(held), Some(other)) = (member, held, other) else {
            return false;
        };
        self.changing().settle_behind(&member, &held, &other, newer)
    }

    /// What a member is called ([`Engine::called`]), or what stands for a name.
    fn called(&self, member: &PublicKey) -> Called<'_> {
        let moose_client::Called { name, unsure } = self.engine.called(member);
        let member_key = self.engine.is_member_key(member);
        let nobody = match unsure {
            Some(Unsure::Doubted) => "Someone",
            _ => UNNAMED,
        };
        Called {
            member_key,
            is: member_key
                .then(|| self.engine.member_profile(member))
                .flatten(),
            named: name.is_some(),
            name: name.unwrap_or_else(|| nobody.to_owned()),
            unsure,
        }
    }

    /// Every key the holder of `identity` (hex) has had, the one they have
    /// now first, all hex (see [`manage::keys_of`]).
    pub fn keys_of(&self, identity: &str) -> Vec<String> {
        let key = manage::key_hex(identity).ok();
        let Some(key) = key.and_then(|k| PublicKey::from_bytes(&k).ok()) else {
            return vec![identity.to_owned()];
        };
        let keys = manage::keys_of(self.engine.log(), self.disputed(), key);
        keys.iter().map(hex).collect()
    }

    /// How many changes the server hasn't answered for yet.
    pub fn changes_waiting(&self) -> f64 {
        self.engine.changes_waiting() as f64
    }

    /// The community's invites, newest first, as JSON (see
    /// [`manage::invites`]); built only when asked for, since it reads the
    /// whole log.
    pub fn invites(&self, now_ms: f64) -> String {
        let list = self
            .engine
            .community()
            .map(|c| manage::invites(c, self.engine.log(), (now_ms / 1000.0) as u64));
        Value::from(list.unwrap_or_default()).to_string()
    }

    /// What someone with `role` and no other may do in each channel, as a
    /// JSON list of `{channel, permissions}`.
    pub fn view_as(&self, role: f64) -> String {
        let seen: Vec<Value> = self.engine.community().map_or_else(Vec::new, |c| {
            let may = |id| c.role_permissions(role as u64, id).0;
            c.channels
                .keys()
                .map(|&id| json!({"channel": id, "permissions": may(id)}))
                .collect()
        });
        Value::Array(seen).to_string()
    }

    /// The audit log in sentences, newest first, as JSON (see
    /// [`audit::read`]): the newest `limit` entries, of one
    /// `kind`, and done by or to `person` (hex) where those are given,
    /// under whichever key they held at the time.
    pub fn audit_log(&self, person: Option<String>, kind: Option<String>, limit: u32) -> String {
        let person = person.map_or_else(Vec::new, |id| self.keys_of(&id));
        let query = audit::Query {
            person,
            kind,
            limit: limit as usize,
        };
        audit::read(
            self.engine.log(),
            self.disputed(),
            self.engine.names_keys(),
            &query,
        )
        .to_string()
    }

    /// The newest 200 entries by kind, as JSON (see [`manage::audit`]), for
    /// what the app itself looks up in the log.
    pub fn audit(&self) -> String {
        Value::Array(manage::audit(self.engine.log())).to_string()
    }

    /// Sends texts sealed where the server allows (decision record 0006).
    pub fn set_sealed_sending(&mut self, on: bool) {
        self.changing().set_sealed_sending(on);
    }

    /// The server has no sealed path: request `id` and later texts go
    /// signed in.
    pub fn sealed_not_served(&mut self, id: f64, now_ms: f64) {
        self.engine.sealed_not_served(id as u64, now_ms as u64);
    }

    /// The sealed request `id` couldn't be posted: it goes again later.
    pub fn sealed_unposted(&mut self, id: f64, now_ms: f64) {
        self.engine.sealed_unposted(id as u64, now_ms as u64);
    }

    /// What the engine has for the app since the last call: an object
    /// `{frames, sealed, events, keep, queued, logMoved, viewMoved}`,
    /// `frames` an array of `Uint8Array` to send in order, `sealed` an array of `{id, frame}` to
    /// POST to the server's `/v1/sealed` (the answer's body goes to
    /// [`Session::receive`]; a failed post to [`Session::sealed_unposted`]),
    /// `events` a JSON string (see [`event_json`]), `keep` what to save and
    /// whether before sending (the engine's [`Keep`]), `queued` the texts
    /// to save with it, `logMoved` whether an entry joined the log, and `viewMoved` whether
    /// [`Session::view`] may give something else with no event to tell.
    pub fn take(&mut self) -> Result<js_sys::Object, JsError> {
        let (frames, events) = self.engine.take();
        let log_moved = self.engine.take_log_moved();
        let frames: js_sys::Array = frames
            .into_iter()
            .map(|f| JsValue::from(js_sys::Uint8Array::from(f.as_slice())))
            .collect();
        let sealed: js_sys::Array = self
            .engine
            .take_sealed()
            .into_iter()
            .map(|(id, frame)| {
                let item = js_sys::Object::new();
                let _ = js_sys::Reflect::set(&item, &"id".into(), &JsValue::from_f64(id as f64));
                let _ = js_sys::Reflect::set(
                    &item,
                    &"frame".into(),
                    &js_sys::Uint8Array::from(frame.as_slice()).into(),
                );
                JsValue::from(item)
            })
            .collect();
        let events = events.iter().map(|event| self.with_member(event));
        let events = Value::Array(events.collect()).to_string();
        let out = js_sys::Object::new();
        js_sys::Reflect::set(&out, &"frames".into(), &frames)
            .map_err(|_| JsError::new("frames"))?;
        js_sys::Reflect::set(&out, &"sealed".into(), &sealed)
            .map_err(|_| JsError::new("sealed"))?;
        js_sys::Reflect::set(&out, &"events".into(), &events.into())
            .map_err(|_| JsError::new("events"))?;
        // What to save, and whether before sending (the engine's `Keep`).
        let keep = match self.engine.take_keep() {
            Keep::Nothing => "nothing",
            Keep::Soon => "soon",
            Keep::Queued => "queued",
            Keep::Now => "now",
            Keep::State => "state",
        };
        js_sys::Reflect::set(&out, &"keep".into(), &keep.into())
            .map_err(|_| JsError::new("keep"))?;
        let queued: js_sys::Array = self
            .engine
            .take_queued()
            .iter()
            .map(|text| js_sys::Uint8Array::from(text.as_slice()))
            .collect();
        js_sys::Reflect::set(&out, &"queued".into(), &queued)
            .map_err(|_| JsError::new("queued"))?;
        js_sys::Reflect::set(&out, &"logMoved".into(), &log_moved.into())
            .map_err(|_| JsError::new("logMoved"))?;
        let view_moved = self.engine.take_names_moved() | std::mem::take(&mut self.changed);
        js_sys::Reflect::set(&out, &"viewMoved".into(), &view_moved.into())
            .map_err(|_| JsError::new("viewMoved"))?;
        Ok(out)
    }

    /// Whether what [`Session::view`] gives may have changed since the
    /// last [`Session::take`], with what that would tell of it still here:
    /// a view made before is then not shown again.
    pub fn view_pending(&self) -> bool {
        self.changed || self.engine.view_may_have_moved()
    }

    pub fn snapshot(&self) -> Vec<u8> {
        self.engine.snapshot()
    }

    /// Every epoch key this session holds, as JSON `{channel: [{epoch,
    /// key, vouched_by, unchecked}]}`, keys base64url, `vouched_by` the
    /// identities whose keyring offered a key not yet confirmed, and
    /// `unchecked` for a key kept from before keys recorded who vouched
    /// for them (both empty and false: confirmed):
    /// for [`Session::inherit_keys`] of the session a key change starts in
    /// its place. Secret.
    pub fn epoch_keys(&self) -> String {
        let keys: serde_json::Map<String, Value> = self
            .engine
            .epoch_keys()
            .into_iter()
            .map(|(channel, keys)| {
                let keys: Vec<Value> = keys
                    .iter()
                    .map(|k| {
                        let vouched_by: Vec<String> =
                            k.vouched_by.iter().map(|v| b64(v.as_bytes())).collect();
                        json!({
                            "epoch": k.epoch,
                            "key": b64(&k.key),
                            "vouched_by": vouched_by,
                            "unchecked": k.unchecked,
                        })
                    })
                    .collect();
                (channel.to_string(), Value::Array(keys))
            })
            .collect();
        Value::Object(keys).to_string()
    }

    /// Takes the epoch keys [`Session::epoch_keys`] gave, from this
    /// browser's session under the account's previous keys, so history
    /// they sealed stays readable here.
    pub fn inherit_keys(&mut self, keys: &str) -> Result<(), JsError> {
        let keys: std::collections::BTreeMap<u64, Value> =
            serde_json::from_str(keys).map_err(err)?;
        let keys = keys
            .into_iter()
            .map(|(channel, keys)| Ok((channel, inherited_keys(&keys)?)))
            .collect::<Result<_, JsError>>()?;
        self.changing().inherit_keys(keys);
        Ok(())
    }

    /// The names keys this session holds, as a JSON list of base64url, for
    /// [`Session::inherit_names_keys`] of the session a key change starts
    /// in its place: the new identity can't derive those the old one made.
    /// Secret.
    pub fn names_keys(&self) -> String {
        let keys: Vec<String> = self.engine.kept_names_keys().map(|k| b64(&k)).collect();
        json!(keys).to_string()
    }

    /// Takes the names keys [`Session::names_keys`] gave.
    pub fn inherit_names_keys(&mut self, keys: &str) -> Result<(), JsError> {
        let keys: Vec<String> = serde_json::from_str(keys).map_err(err)?;
        for key in keys {
            self.changing().offer_names_key(key32(&key)?);
        }
        Ok(())
    }

    /// What the screen shows, as JSON: `{me, member, removed, community:
    /// {name, kind ("community", "direct" or "group"), root, namesKey, namesLost, mayNameAnew, channels: [{id, name, topic, kind, category, position,
    /// canView, canSend, canMentionEveryone, canManageMessages, canConnect, canSpeak, canVideo,
    /// canShareScreen, overwrites, synced, viewers, voice: [{identity, device}],
    /// callStarted: Unix ms the call was seen to begin, or null}],
    /// categories: [{id, name, position}], members: [{id, name, address, nickname, owner,
    /// roles, timeoutUntil, online}], roles,
    /// bans: [{id, name, keysChanged, reason}], `name` null where nothing gives one,
    /// permissions (this member's, across the community)}}`; `community` is
    /// null before the log loads.
    /// `viewers` are the members who may view the channel. See [`manage`]
    /// for roles and overwrites.
    pub fn view(&self, now_ms: f64) -> String {
        let me = self.engine.identity();
        // Names as members see them: sealed names opened with the names
        // key, placeholders where they don't open.
        let shown = self.engine.shown_community();
        let community = shown.as_ref().map(|c| {
            let now = (now_ms / 1000.0) as u64;
            let mut viewers = Viewers::new(c, now);
            let channels: Vec<Value> = c
                .channels
                .iter()
                .map(|(id, ch)| {
                    let p = c.channel_permissions(&me, *id, now);
                    json!({
                        "id": id,
                        "name": ch.name,
                        "topic": ch.topic,
                        "kind": match ch.kind {
                            moose_core::community::ChannelKind::Text => "text",
                            moose_core::community::ChannelKind::Voice => "voice",
                        },
                        "forum": ch.forum,
                        "library": ch.library,
                        "tags": ch.tags.iter().map(|t| json!({"id": t.id, "name": t.name})).collect::<Vec<_>>(),
                        "signedUntil": ch.signed_until,
                        // Something written before waits to be asked about.
                        "signedAsks": !self.engine.held_for_signed(*id).is_empty(),
                        "category": ch.category,
                        "position": ch.position,
                        "canView": p.contains(Permissions::VIEW_CHANNEL),
                        "canSend": p.contains(Permissions::SEND_MESSAGES),
                        "canMentionEveryone": p.contains(Permissions::MENTION_EVERYONE),
                        "canAttach": p.contains(Permissions::ATTACH_FILES),
                        "canManageMessages": p.contains(Permissions::MANAGE_MESSAGES),
                        "canConnect": p.contains(Permissions::CONNECT),
                        "canSpeak": p.contains(Permissions::SPEAK),
                        "canVideo": p.contains(Permissions::VIDEO),
                        "canShareScreen": p.contains(Permissions::SHARE_SCREEN),
                        "slowmode": ch.slowmode_seconds,
                        "slowmodeExempt": c.slowmode_exempt(&me, *id, now),
                        "slowWait": self.engine.slowmode_wait(*id, now),
                        // What is written there waits, as nobody in charge
                        // was seen for a week (`trust`): for the person's
                        // answer (`answer_away`), or, once they chose so
                        // (`waits`) or where that is `strict`, for one of
                        // those. `holds`: something they wrote waits now.
                        "ownerAway": self.engine.owner_away(*id).map(|a| json!({
                            "waits": a.waits,
                            "holds": a.holds,
                        })),
                        // Something they wrote has waited there for a while
                        // for the server to say who in charge was seen.
                        "awaitsServer": self.engine.awaits_server(*id),
                        // Who opened it against the rules: what is written
                        // there waits for the person (`send_anyway` with
                        // `entry`, which stands for whom it is open to), or
                        // for someone who manages it to take out whom it let
                        // in: `seen` has the first of those, of `count`, and
                        // `everyone` is true where whoever joins sees it.
                        // Where all of `seen` and `count` joined against the
                        // rules, only removing them undoes it, and `joined`
                        // says why, else null: `banned` (`by`, who made
                        // their invite, is banned; `byInvite` is true),
                        // `timedOut` (`by` was timed out as they made it) or
                        // `themselves` (`by` is who joined, back before
                        // their time-out ended). `opened` is null where
                        // nobody was let in.
                        "opened": self.engine.opening(*id).map(|o| json!({
                            "by": hex(&o.by),
                            "entry": o.mark(),
                            "seen": o.outside().iter().take(2).map(hex).collect::<Vec<_>>(),
                            "count": o.outside().len(),
                            "everyone": o.is_to_everyone(),
                            "byInvite": o.joined == Some(Joined::ByBanned),
                            "joined": o.joined.map(|why| match why {
                                Joined::ByBanned => "banned",
                                Joined::ByTimedOut => "timedOut",
                                Joined::TimedOut => "themselves",
                            }),
                        })),
                        "voice": self.engine.voice().get(id).into_iter().flatten().map(|(identity, device)| json!({
                            "identity": hex(identity),
                            "device": b64(device.as_bytes()),
                        })).collect::<Vec<_>>(),
                        "callStarted": self.engine.call_started().get(id),
                        "overwrites": manage::overwrites(c.overwrites_of(ch)),
                        "synced": ch.synced && ch.category.is_some(),
                        "viewers": viewers.of(*id, ch),
                        "publishers": ch.library.then(|| publishers(c, *id, now)),
                    })
                })
                .collect();
            let categories: Vec<Value> = c
                .categories
                .iter()
                .map(|(id, cat)| json!({"id": id, "name": cat.name, "position": cat.position, "overwrites": manage::overwrites(&cat.overwrites)}))
                .collect();
            let members: Vec<Value> = c
                .members
                .iter()
                .map(|(id, m)| {
                    // A member key shows the identity its profile names;
                    // until one arrives, it has no name.
                    let own = m.identity.document();
                    let called = self.called(id);
                    let (member_key, behind) = (called.member_key, called.is);
                    let made = member_key.then(|| moose_core::member::address(id));
                    let unnamed = made.as_ref().filter(|_| !called.named);
                    let (identity, address) = match behind {
                        Some(b) => (b.identity_key, &b.address),
                        None => (own.identity_key, made.as_ref().unwrap_or(&own.address)),
                    };
                    let mut earlier = m.identity.key_history();
                    earlier.retain(|key| key != id);
                    // Their log moved the keys they had to this one, or the key
                    // stayed as they changed theirs; who they are is named only
                    // in the profiles.
                    let mut was: Vec<PublicKey> = Vec::new();
                    if let Some(now) = behind {
                        for key in earlier.iter().chain([id]) {
                            let is = self.engine.member_profile(key).map(|p| p.identity_key);
                            for who in self.engine.former_behind(key).iter().copied().chain(is) {
                                if who != now.identity_key && !was.contains(&who) {
                                    was.push(who);
                                }
                            }
                        }
                    }
                    let both = member_key.then(|| self.engine.both_behind(id)).flatten();
                    let doubt = both.map(|(held, seen)| {
                        let fresh = self.engine.doubted_lately(id);
                        let who = |p: &moose_core::member::Profile| {
                            json!({
                                "key": b64(p.identity_key.as_bytes()),
                                "recovery": b64(p.recovery.sign_key.as_bytes()),
                                "address": p.address.to_string(),
                            })
                        };
                        let seen: Vec<Value> = seen.into_iter().map(who).collect();
                        json!({"held": who(held), "seen": seen, "fresh": fresh})
                    });
                    json!({
                        "id": hex(id),
                        "earlier": earlier.iter().map(hex).collect::<Vec<_>>(),
                        "identity": hex(&identity),
                        "was": was.iter().map(hex).collect::<Vec<_>>(),
                        "memberKey": member_key,
                        "name": called.name,
                        "unnamed": unnamed.map(|a| mark_of(a.name())),
                        "keysChanged": called.unsure.map(unsure_name),
                        "doubt": doubt,
                        "address": address.to_string(),
                        "nickname": m.nickname,
                        "owner": c.acts_as_owner(id),
                        "roles": m.roles,
                        "timeoutUntil": m.timeout_until,
                        "online": self.engine.online().contains(id),
                        "joinedAt": m.joined_at,
                        "unverified": c.is_unverified(id, now),
                        "bot": manage::bot_of(c, id),
                    })
                })
                .collect();
            let bans: Vec<Value> = c
                .bans
                .iter()
                .map(|(id, reason)| {
                    let called = self.engine.called(id);
                    json!({
                        "id": hex(id),
                        "name": called.name,
                        "keysChanged": called.unsure.map(unsure_name),
                        "reason": reason,
                    })
                })
                .collect();
            json!({
                "name": c.name,
                "kind": match c.kind {
                    moose_proto::v1::SpaceKind::Direct => "direct",
                    moose_proto::v1::SpaceKind::Group => "group",
                    moose_proto::v1::SpaceKind::Community => "community",
                },
                "root": b64(&c.root_hash),
                // Somebody else may be using this member's own key here.
                "keyTaken": self.engine.own_key_taken(),
                // The names key, base64url, for invites to carry; null
                // while this device holds none the log names.
                "namesKey": self.engine.names_key_for_links().map(|k| b64(&k)),
                // Names that show as placeholders can't be opened by anyone
                // any more, and this member may write them again.
                "namesLost": self.engine.names_lost(),
                // This device can open none of them, someone else may, and
                // this member may write them anew by saying so.
                "mayNameAnew": self.engine.may_name_anew(),
                // From when on, Unix ms, this member may do so by `nameAnew`
                // though they manage nothing here; null: not at all.
                "nameAnewAt": self.engine.may_name_anew_at(),
                // Who last did, and when (Unix seconds); null: nobody.
                "namedAnew": self
                    .engine
                    .named_anew()
                    .map(|(by, at)| json!({"by": hex(&by), "at": at})),
                // Whether the owner or two others in charge were seen lately
                // ("fine", "warn" after a day, "paused" after a week), when
                // that was, Unix seconds, how many could stand in for the
                // owner, and whether the person chose to be strict about it
                // (`stop_while_away`); null: not known yet.
                "trust": self.engine.in_charge().map(|c| json!({
                    "level": trust_name(c.trust),
                    "since": c.since,
                    "moderators": c.moderators,
                    "strict": c.strict,
                })),
                "channels": channels,
                "categories": categories,
                "members": members,
                "roles": manage::roles(c),
                "bans": bans,
                // Who the log holds an invite bound to, hex: a person
                // invited is told only once theirs is there.
                "invited": c
                    .invites
                    .values()
                    .filter(|i| !i.revoked)
                    .filter_map(|i| i.invitee.as_ref().map(hex))
                    .collect::<Vec<_>>(),
                "verification": match c.verification {
                    moose_core::community::Verification::None => "none",
                    moose_core::community::Verification::Wait => "wait",
                    moose_core::community::Verification::Approval => "approval",
                },
                "automod": manage::automod(c),
                "verifyWait": self.engine.verification_wait(),
                // Seconds what is sent from now on stays; 0: for good.
                "messageTimer": c.message_timer,
                "mayChangeTimer": c.may_set_timer(&me),
                "moderates": self.engine.moderates(),
                "replicasOnHomes": c.replicas_on_homes,
                "replicaServers": c.replica_servers.iter().map(|h| h.to_string()).collect::<Vec<_>>(),
                // Live invites for anyone that reveal their code: none may
                // stand while servers keep copies of a community.
                "revealingInvites": c.revealing_invites(now).len(),
                // Whom the owner offers the community to, hex.
                "offeredTo": c.offered_to.as_ref().map(hex),
                "permissions": c.base_permissions(&me).0,
                "webhooks": manage::webhooks(c),
            })
        });
        let clock = self.engine.server_clock();
        let view = json!({
            "me": hex(&me),
            "member": self.engine.is_member(),
            "removed": self.engine.is_removed(),
            "reading": self.engine.is_reading(),
            // Ways in that others closed just before the server failed, and
            // that stand open since (see [`manage::left_open`]); messages
            // they deleted then that are there again, each to be marked so
            // where it is shown.
            "leftOpen": manage::left_open(&self.engine),
            "stillThere": manage::still_there(&self.engine),
            // The server went back to an older state (see
            // [`moose_client::WentOn`]).
            "wentOn": self.engine.went_on().map(|w| json!({
                "id": w.id,
                "missing": w.missing.iter().map(missing_json).collect::<Vec<_>>(),
                "others": w.others,
                "also": w.also,
                "othersDone": w.others_done,
                "looking": w.looking,
                "readable": w.readable,
            })),
            "joinLost": self.engine.restored() == Restored::JoinLost,
            "keysLost": self.engine.restored() == Restored::KeysLost,
            "keysReplaced": self.engine.restored() == Restored::Replaced,
            // It is the server's own, whose moderators may suspend accounts
            // there.
            "ownServer": self.engine.space() == 0,
            // This server deletes messages by their timer.
            "hubClears": self.engine.hub_clears(),
            // The largest file it takes, in bytes; 0: it hasn't said.
            "maxFile": self.engine.max_file(),
            // A library's own limit, and the most files in one release.
            "maxLibraryFile": self.engine.max_library_file(),
            "maxReleaseFiles": self.engine.max_release_files(),
            // Its clock: seconds ahead of this device's (null: not heard, or
            // this device's was set anew since), and the newest time two
            // other members signed.
            "serverAhead": clock.ahead,
            "newestSent": clock.newest_sent,
            "community": community,
        });
        // Straight to text: its own `to_string` goes through the formatter,
        // which a large community waits for.
        serde_json::to_string(&view).unwrap_or_else(|_| view.to_string())
    }
}

/// Who may publish in the library `channel` now, as hex keys.
fn publishers(c: &Community, channel: Id, now: u64) -> Vec<String> {
    let needs = Permissions::SEND_MESSAGES.union(Permissions::ATTACH_FILES);
    let may = |m: &&PublicKey| c.channel_permissions(m, channel, now).contains(needs);
    c.members.keys().filter(may).map(hex).collect()
}

/// Who may view each channel, for [`Session::view`].
struct Viewers<'a> {
    c: &'a Community,
    now: u64,
    members: Vec<(&'a PublicKey, String)>,
    /// Which of `members` may view where these overwrites apply, bots aside:
    /// channels often share them, by their category or one like another.
    people: Vec<(&'a BTreeMap<Subject, Overwrite>, Vec<bool>)>,
}

impl<'a> Viewers<'a> {
    fn new(c: &'a Community, now: u64) -> Self {
        Self {
            c,
            now,
            members: c.members.keys().map(|m| (m, hex(m))).collect(),
            people: Vec::new(),
        }
    }

    /// The members who may view `channel`, as hex keys; null when @everyone
    /// may view it, every bot is granted View there and no overwrite denies
    /// View Channel to anyone, which spares checking each member in most
    /// channels.
    fn of(&mut self, id: u64, channel: &'a Channel) -> Value {
        let c = self.c;
        let overwrites = c.overwrites_of(channel);
        let restricted = !c.everyone_may_view(id)
            || c.hides_from_a_bot(id)
            || overwrites
                .values()
                .any(|o| o.deny.contains(Permissions::VIEW_CHANNEL));
        if !restricted {
            return Value::Null;
        }
        let views = |m: &PublicKey| {
            c.channel_permissions(m, id, self.now)
                .contains(Permissions::VIEW_CHANNEL)
        };
        let at = self.people.iter().position(|(o, _)| *o == overwrites);
        let at = at.unwrap_or_else(|| {
            let people = self.members.iter().map(|(m, _)| !c.is_bot(m) && views(m));
            self.people.push((overwrites, people.collect()));
            self.people.len() - 1
        });
        self.members
            .iter()
            .zip(&self.people[at].1)
            .filter(|((m, _), person)| **person || c.is_bot(m) && views(m))
            .map(|((_, hex), _)| Value::String(hex.clone()))
            .collect()
    }
}

fn emoji_json(e: &pb::CustomEmoji) -> Value {
    json!({"name": e.name, "type": e.r#type, "image": b64(&e.image)})
}

/// A JSON array of `{blob, readSecret, key, name, type, size, paddedSize?,
/// width?, height?}`, bytes base64url; null or absent is none.
fn attachments_of(list: &Value) -> Result<Vec<pb::Attachment>, JsError> {
    let field = |a: &Value, name: &str| -> Result<Vec<u8>, JsError> {
        unb64(
            a[name]
                .as_str()
                .ok_or_else(|| JsError::new(&format!("an attachment lacks {name}")))?,
        )
    };
    list_of(list, "attachments")?
        .iter()
        .map(|a| {
            Ok(pb::Attachment {
                blob: field(a, "blob")?,
                read_secret: field(a, "readSecret")?,
                key: field(a, "key")?,
                name: a["name"].as_str().unwrap_or_default().to_owned(),
                r#type: a["type"].as_str().unwrap_or_default().to_owned(),
                size: a["size"].as_f64().unwrap_or_default() as u64,
                padded_size: a["paddedSize"].as_f64().unwrap_or_default() as u64,
                width: a["width"].as_f64().unwrap_or_default() as u32,
                height: a["height"].as_f64().unwrap_or_default() as u32,
            })
        })
        .collect()
}

fn list_of<'a>(list: &'a Value, what: &str) -> Result<&'a [Value], JsError> {
    match list {
        Value::Null => Ok(&[]),
        Value::Array(items) => Ok(items),
        _ => Err(JsError::new(&format!("{what} are a JSON array"))),
    }
}

/// The library fields of a text from `{item}`, `{version, files?, list?}` or
/// `{addsTo: {version, ref}, files?, list?}`, as a message event gives them.
fn text_library(said: &Value) -> Result<pb::Text, JsError> {
    let mut text = pb::Text::default();
    if let Some(kind) = said["item"].as_str() {
        let kind = match kind {
            "releases" => pb::LibraryKind::Releases,
            "document" => pb::LibraryKind::Document,
            _ => return Err(JsError::new("an item is releases or a document")),
        };
        text.library_item = Some(pb::LibraryItem { kind: kind.into() });
        return Ok(text);
    }
    let files = || -> Result<pb::LibraryFiles, JsError> {
        Ok(pb::LibraryFiles {
            files: library_files_of(&said["files"])?,
            list: attachments_of(&match &said["list"] {
                Value::Null => Value::Null,
                list => json!([list]),
            })?
            .pop(),
        })
    };
    if let v @ Value::Object(_) = &said["version"] {
        let state = edit_library(&json!({ "state": v })).unwrap_or_default();
        text.library_version = Some(pb::LibraryVersion {
            pre_release: state.pre_release,
            number: u32::try_from(v["number"].as_u64().unwrap_or(0)).unwrap_or(0),
            made_from: unb64(v["madeFrom"].as_str().unwrap_or_default())?,
            files: Some(files()?),
            withdrawn: state.withdrawn,
            reason: state.reason,
        });
    } else if let a @ Value::Object(_) = &said["addsTo"] {
        text.library_addition = Some(pb::LibraryAddition {
            version: a["version"].as_u64().unwrap_or(0),
            version_ref: unb64(a["ref"].as_str().unwrap_or_default())?,
            files: Some(files()?),
        });
    }
    Ok(text)
}

/// What an edit says of a version, from `{state: {preRelease, withdrawn}}`,
/// where `withdrawn` is the reason or null.
fn edit_library(said: &Value) -> Option<pb::LibraryEdit> {
    let state = said["state"].as_object()?;
    let reason = state.get("withdrawn").and_then(Value::as_str);
    Some(pb::LibraryEdit {
        pre_release: state.get("preRelease") == Some(&json!(true)),
        withdrawn: reason.is_some(),
        reason: reason.unwrap_or_default().to_owned(),
    })
}

/// A library's files from JSON: attachments, each with `sha256` in
/// hexadecimal.
fn library_files_of(list: &Value) -> Result<Vec<pb::LibraryFile>, JsError> {
    let attachments = attachments_of(list)?;
    let files = list_of(list, "files")?.iter().zip(attachments);
    files
        .map(|(f, a)| {
            Ok(pb::LibraryFile {
                file: Some(a),
                sha256: unhex(f["sha256"].as_str().unwrap_or_default())
                    .ok_or_else(|| JsError::new("a file's hash is hexadecimal"))?,
            })
        })
        .collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    let pairs = text.as_bytes().chunks(2);
    pairs
        .map(|p| match p {
            &[high, low] => Some(digit(high)? << 4 | digit(low)?),
            _ => None,
        })
        .collect()
}

fn library_file_json(f: &pb::LibraryFile) -> Value {
    let mut file = attachment_json(&f.file.clone().unwrap_or_default());
    file["sha256"] = json!(hex_of(&f.sha256));
    file
}

fn library_files_json(said: &mut Value, files: &library::Files) {
    said["files"] = files.files.iter().map(library_file_json).collect();
    if let Some(list) = &files.list {
        said["list"] = attachment_json(list);
    }
    if files.unopened {
        said["unopened"] = json!(true);
    }
}

/// What a message says of a library; null for nothing.
fn library_json(said: Option<&library::Library>) -> Value {
    let state = |s: &library::State| json!({"preRelease": s.pre_release, "withdrawn": s.withdrawn});
    match said {
        None => Value::Null,
        Some(library::Library::Item(kind)) => json!({
            "item": match kind {
                pb::LibraryKind::Document => "document",
                _ => "releases",
            },
        }),
        Some(library::Library::Version {
            number,
            made_from,
            state: s,
            files,
        }) => {
            let mut version = state(s);
            version["number"] = json!(number);
            version["madeFrom"] = json!(made_from.map(|r| b64(&r)));
            let mut said = json!({ "version": version });
            library_files_json(&mut said, files);
            said
        }
        Some(library::Library::Addition {
            version,
            version_ref,
            files,
        }) => {
            let mut said = json!({"addsTo": {"version": version, "ref": b64(version_ref)}});
            library_files_json(&mut said, files);
            said
        }
        Some(library::Library::Edit(s)) => json!({ "state": state(s) }),
    }
}

/// What a report says of a library; null for nothing. Names, sizes and
/// hashes alone: what opens a file stays out of reports.
fn reported_library_json(said: Option<&library::ReportedNote>) -> Value {
    match said {
        None => Value::Null,
        Some(library::ReportedNote::Item(kind)) => json!({
            "item": match kind {
                pb::LibraryKind::Document => "document",
                _ => "releases",
            },
        }),
        Some(library::ReportedNote::Version {
            item,
            number,
            files,
            listed,
            state,
        }) => json!({"version": {
            "preRelease": state.pre_release,
            "withdrawn": state.withdrawn,
            "item": item,
            "number": number,
            "files": files.iter().map(|f| json!({
                "name": f.name,
                "size": f.size,
                "sha256": hex_of(&f.sha256),
            })).collect::<Vec<_>>(),
            "listed": listed,
        }}),
        Some(library::ReportedNote::Edit(version)) => json!({"edit": {
            "version": version.as_ref().map(|s| json!({
                "preRelease": s.pre_release,
                "withdrawn": s.withdrawn,
            })),
        }}),
    }
}

/// The list of a release's files (a JSON array, each an attachment with its
/// `sha256`), as it goes in the message or, where it is longer than one takes,
/// in a file of the set.
#[wasm_bindgen]
pub fn library_list(files: &str) -> Result<Vec<u8>, JsError> {
    let files: Value = serde_json::from_str(files).map_err(|_| JsError::new("not JSON"))?;
    Ok(library::write_list(library_files_of(&files)?))
}

/// The files a list that was opened names, as `library_list` takes them;
/// fails where it is no list.
#[wasm_bindgen]
pub fn read_library_list(bytes: &[u8]) -> Result<String, JsError> {
    let files = library::read_list(bytes).ok_or_else(|| JsError::new("not a list of files"))?;
    Ok(Value::from_iter(files.iter().map(library_file_json)).to_string())
}

/// A text's poll, `{options, several?, endsAt?}`; the engine checks its
/// bounds.
fn poll_of(poll: &Value) -> Result<Option<pb::Poll>, JsError> {
    if poll.is_null() {
        return Ok(None);
    }
    Ok(Some(pb::Poll {
        options: list_of(&poll["options"], "options")?
            .iter()
            .map(|o| o.as_str().unwrap_or_default().to_owned())
            .collect(),
        several: poll["several"].as_bool().unwrap_or_default(),
        ends_at: poll["endsAt"].as_u64().unwrap_or_default(),
    }))
}

fn poll_json(poll: &pb::Poll) -> Value {
    json!({
        "options": poll.options,
        "several": poll.several,
        "endsAt": (poll.ends_at != 0).then_some(poll.ends_at),
    })
}

fn one_emoji(e: &Value) -> Result<pb::CustomEmoji, JsError> {
    Ok(pb::CustomEmoji {
        name: e["name"].as_str().unwrap_or_default().to_owned(),
        r#type: e["type"].as_str().unwrap_or_default().to_owned(),
        image: unb64(e["image"].as_str().unwrap_or_default())?,
    })
}

fn emoji_of(list: &Value) -> Result<Vec<pb::CustomEmoji>, JsError> {
    list_of(list, "emoji")?.iter().map(one_emoji).collect()
}

fn previews_of(list: &Value) -> Result<Vec<pb::LinkPreview>, JsError> {
    let text = |p: &Value, name: &str| p[name].as_str().unwrap_or_default().to_owned();
    list_of(list, "previews")?
        .iter()
        .map(|p| {
            Ok(pb::LinkPreview {
                url: text(p, "url"),
                title: text(p, "title"),
                description: text(p, "description"),
                site: text(p, "site"),
                image_type: text(p, "imageType"),
                image: unb64(p["image"].as_str().unwrap_or_default())?,
            })
        })
        .collect()
}

/// A post's tag ids, where the message names any.
fn tag_ids(list: &Value) -> Result<Option<Vec<u32>>, JsError> {
    match list {
        Value::Null => Ok(None),
        list => serde_json::from_value(list.clone())
            .map(Some)
            .map_err(|_| JsError::new("tags are a JSON array of numbers")),
    }
}

fn attachment_json(a: &pb::Attachment) -> Value {
    json!({
        "blob": b64(&a.blob),
        "readSecret": b64(&a.read_secret),
        "key": b64(&a.key),
        "name": a.name,
        "type": a.r#type,
        "size": a.size,
        "paddedSize": a.padded_size,
        "width": a.width,
        "height": a.height,
    })
}

fn preview_json(p: &pb::LinkPreview) -> Value {
    json!({
        "url": p.url,
        "title": p.title,
        "description": p.description,
        "site": p.site,
        "imageType": p.image_type,
        "image": b64(&p.image),
    })
}

/// A message not sent, its parts as its message event gives them.
fn unsent_json(u: &Unsent) -> Value {
    let t = &u.text;
    let attachments: Vec<_> = t
        .attachments
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let mut file = attachment_json(a);
            if let Some(secret) = u.attach_secrets.get(i).filter(|s| !s.is_empty()) {
                file["attachSecret"] = json!(b64(secret));
            }
            file
        })
        .collect();
    json!({
        "ref": b64(&u.reference),
        "sendId": b64(&u.send_id),
        "set": u.set.as_ref().map(|s| b64(s)),
        "library": library_json(library::of_text(t).as_ref()),
        "channel": u.channel,
        "queuedAt": u.queued_at,
        "disappearsAfter": u.disappears_after,
        "wait": u.wait,
        "filesMissing": u.files_missing,
        "thread": u.thread.as_ref().map(thread_json),
        "title": t.title,
        "tags": t.tags,
        "text": t.body,
        "attachments": attachments,
        "replyTo": <[u8; 8]>::try_from(t.reply_to.as_slice()).ok().map(u64::from_be_bytes),
        "targetRef": (!t.reply_ref.is_empty()).then(|| b64(&t.reply_ref)),
        "emoji": t.emoji.iter().map(emoji_json).collect::<Vec<_>>(),
        "previews": t.previews.iter().map(preview_json).collect::<Vec<_>>(),
        "poll": t.poll.as_ref().map(poll_json),
    })
}

/// An edit not sent, its parts as its message event gives them.
fn edit_json(u: &UnsentEdit) -> Value {
    let e = &u.edit;
    json!({
        "channel": u.channel,
        "library": library_json(e.library.as_ref().map(library::of_edit).as_ref()),
        "target": e.target,
        "targetRef": b64(&e.target_ref),
        "title": e.title,
        "tags": e.tags.as_ref().map(|t| &t.ids),
        "text": e.body,
        "sendId": b64(&u.send_id),
        "queuedAt": u.queued_at,
        "disappearsAfter": u.lasting.after,
        "targetTime": u.lasting.since,
        "emoji": e.emoji.iter().map(emoji_json).collect::<Vec<_>>(),
        "previews": e.previews.iter().map(preview_json).collect::<Vec<_>>(),
    })
}

/// `{type: "hostState", now, written, backup, stale, backupFailed: {at,
/// reason}?, copyFailed: {at, reason}?, runs, newer, updatesAtNight,
/// updateFailed: {at, version}?, updateStuck, undone, goesOnAt,
/// gap: {from, until}?, diskUsed,
/// libraryUsed, libraryMost, copied, away, nightly: bool?, encrypted: bool?, backupAt,
/// backupWeeks, calls: "ok" | "down" | "off", held, notice, needsOwner, blindSince, offer,
/// offerDue, updateDays, callNights, hears, backupAsked, updateAsked, askedNothing, certificateEnds}`: times in Unix seconds, 0
/// or "" where not known, null where there is nothing to tell or it isn't known; `diskUsed` in
/// percent, the libraries' in bytes.
fn host_state_json(s: &pb::HostState) -> Value {
    let failure =
        |f: &Option<pb::HostFailure>| f.as_ref().map(|f| json!({"at": f.at, "reason": f.reason}));
    json!({
        "type": "hostState",
        "now": s.now,
        "written": s.written,
        "backup": s.backup,
        "stale": s.stale,
        "backupFailed": failure(&s.backup_failed),
        "copyFailed": failure(&s.copy_failed),
        "runs": s.runs,
        "newer": s.newer,
        "updatesAtNight": s.updates_at_night,
        "updateFailed": (s.update_failed_at > 0)
            .then(|| json!({"at": s.update_failed_at, "version": s.update_failed})),
        "updateStuck": s.update_stuck,
        "undone": s.undone,
        "goesOnAt": s.goes_on_at.iter()
            .map(|g| json!({"domain": g.domain, "space": g.space.to_string()}))
            .collect::<Vec<_>>(),
        "gap": (s.gap_from > 0).then(|| json!({"from": s.gap_from, "until": s.gap_until})),
        "diskUsed": s.disk_used_percent,
        "libraryUsed": s.library_used,
        "libraryMost": s.library_most,
        "copied": s.copied,
        "away": s.away,
        "nightly": s.nightly,
        "encrypted": s.encrypted,
        "backupAt": s.backup_at,
        "backupWeeks": s.backup_weeks,
        "calls": s.calls,
        "held": s.held,
        "notice": s.notice,
        "needsOwner": s.needs_owner,
        "blindSince": s.blind_since,
        "offer": s.offer,
        "offerDue": s.offer_due,
        "updateDays": s.update_days,
        "callNights": s.call_nights,
        "hears": s.hears,
        "backupAsked": s.backup_asked,
        "updateAsked": s.update_asked,
        "askedNothing": s.asked_nothing,
        "certificateEnds": s.certificate_ends,
    })
}

/// What a server that went back lacks, and who does it again.
fn missing_json(m: &moose_client::MissingChange) -> Value {
    use moose_client::Again;
    let (again, who) = match &m.again {
        Again::Here => ("here", vec![]),
        Again::Theirs(who) => ("theirs", vec![who.clone()]),
        Again::You => ("you", vec![]),
        Again::Ask(who) => ("ask", who.clone()),
        Again::Nobody => ("nobody", vec![]),
    };
    json!({"text": m.text, "at": m.at, "isIn": m.is_in, "undue": m.undue, "again": again, "who": who})
}

/// An engine event as JSON: `{type: "signedIn", member}`, `{type:
/// "changed"}`, `{type: "ready", channel}`, `{type: "historyRead", channel,
/// newest}`, `{type: "place", channel, place: "in" | "out" | "waiting" |
/// "contested", by}` (`by`, the members who list this device too, only with
/// "contested"; none once they are gone), `{type: "takenOut", channels, by, times}`,
/// `{type: "broken", channels, times}`, `{type: "timeUnheard"}`,
/// `{type: "lacksKeys", channel, lacks}`, `{type: "awaits", channel, what:
/// "ownDevice" | "others" | null}`, `{type: "changeLost", message}`,
/// `{type: "hostState", ...}` ([`host_state_json`]),
/// `{type: "restored", state: "over" | "settingUp" | "joinLost" |
/// "keysLost" | "keysReplaced" | "differs"}`, `{type: "message", channel, id,
/// sender, sentAt, serverTime, text, history}`, `{type: "failed",
/// channel, message, unsent}` (`unsent` as `Session::queued` lists them,
/// or null), `{type: "editRefused", edit, message}` (`edit` as
/// `Session::edits_queued` lists them) or `{type: "notice", notice: "hidingChanges" |
/// "invalidState" | "equivocated" | "trust", channel?, id?, identity?,
/// trust?: "fine" | "warn" | "paused"}`.
fn event_json(event: &Event) -> Value {
    match event {
        Event::SignedIn { member } => json!({"type": "signedIn", "member": member}),
        Event::CommunityChanged => json!({"type": "changed"}),
        Event::ChannelReady { channel } => json!({"type": "ready", "channel": channel}),
        Event::Place { channel, place } => match place {
            Place::In => json!({"type": "place", "channel": channel, "place": "in"}),
            Place::Out => json!({"type": "place", "channel": channel, "place": "out"}),
            Place::Waiting => {
                json!({"type": "place", "channel": channel, "place": "waiting"})
            }
            Place::Contested { by } => json!({
                "type": "place",
                "channel": channel,
                "place": "contested",
                "by": by.iter().map(hex).collect::<Vec<_>>(),
            }),
        },
        Event::Restored(state) => json!({"type": "restored", "state": match state {
            Restored::Over => "over",
            Restored::SettingUp => "settingUp",
            Restored::JoinLost => "joinLost",
            Restored::KeysLost => "keysLost",
            Restored::Replaced => "keysReplaced",
            Restored::Differs => "differs",
        }}),
        Event::TakenOut {
            channels,
            by,
            times,
        } => {
            json!({"type": "takenOut", "channels": channels, "by": hex(by), "times": times})
        }
        Event::Broken { channels, times } => {
            json!({"type": "broken", "channels": channels, "times": times})
        }
        Event::TimeUnheard => json!({"type": "timeUnheard"}),
        Event::HistoryRead { channel, newest } => {
            json!({"type": "historyRead", "channel": channel, "newest": newest})
        }
        Event::PostsRead {
            channel,
            before,
            newest,
            next,
            posts,
        } => json!({
            "type": "postsRead",
            "channel": channel,
            "before": before,
            "newest": newest,
            "next": next,
            "posts": posts.iter().map(|p| json!({
                "id": p.id,
                "at": p.at,
                "replies": p.replies,
                "lastReplyAt": p.last_reply_at,
                "lastReply": p.last_reply,
            })).collect::<Vec<_>>(),
        }),
        Event::ThreadRead {
            channel,
            root,
            before,
            next,
            ids,
            had,
        } => json!({
            "type": "threadRead",
            "channel": channel,
            "root": root,
            "before": before,
            "next": next,
            "ids": ids,
            "had": had,
        }),
        Event::HeadlinesRead {
            channel,
            roots,
            whole,
        } => json!({
            "type": "headlinesRead",
            "channel": channel,
            "roots": roots,
            "whole": whole,
        }),
        Event::ReadAnew => json!({"type": "readAnew"}),
        Event::CopiedThrough {
            channel,
            id,
            refused,
        } => {
            json!({"type": "copiedThrough", "channel": channel, "id": id, "refused": refused})
        }
        Event::Message(m) => json!({
            "type": "message",
            "channel": m.channel,
            "id": m.id,
            "sender": hex(&m.sender),
            "sentAt": m.sent_at,
            "serverTime": m.server_time,
            // Seconds it stays, as its sender signed it; 0: for good.
            "disappearsAfter": m.disappears_after,
            "text": m.text,
            "attachments": m.attachments.iter().map(attachment_json).collect::<Vec<_>>(),
            "profileKey": (!m.profile_key.is_empty()).then(|| b64(&m.profile_key)),
            "ref": b64(&m.reference),
            "replyTo": m.reply_to,
            "targetRef": m.target_ref.map(|r| b64(&r)),
            "emoji": m.emoji.iter().map(emoji_json).collect::<Vec<_>>(),
            "previews": m.previews.iter().map(preview_json).collect::<Vec<_>>(),
            "reaction": match &m.kind {
                rich::Kind::Reaction { target, emoji, remove } => json!({
                    "target": target,
                    "emoji": emoji,
                    "custom": m.emoji.first().map(emoji_json),
                    "remove": remove,
                }),
                _ => Value::Null,
            },
            "poll": m.poll.as_ref().map(poll_json),
            "vote": match &m.kind {
                rich::Kind::Vote { target, choices } => {
                    json!({"target": target, "choices": choices})
                }
                _ => Value::Null,
            },
            "edit": match &m.kind {
                rich::Kind::Edit { target } => json!({"target": target}),
                _ => Value::Null,
            },
            "deletion": match &m.kind {
                rich::Kind::Deletion { target } => json!({"target": target}),
                _ => Value::Null,
            },
            "postState": match &m.kind {
                rich::Kind::PostState { target, closed, solved } => {
                    json!({"target": target, "closed": closed, "solved": solved})
                }
                _ => Value::Null,
            },
            "byModerator": m.by_moderator,
            "history": m.history,
            "held": m.held,
            "thread": m.thread.map(|t| thread_json(&t)),
            "title": m.title,
            "tags": m.tags,
            "library": library_json(m.library.as_ref()),
            // Set on one sent again after the server failed: when it was
            // first sent.
            "firstSentAt": (m.first_sent_at != 0).then_some(m.first_sent_at),
            "hash": b64(&m.hash),
            "replies": m.replies,
            "serverKnows": m.server_knows,
            "lastReplyAt": m.last_reply_at,
            "lastReply": m.last_reply,
            // A relayed webhook post's webhook (shown under its name), or
            // null; a command's bot (hex identity), or null.
            "webhook": m.webhook,
            "webhookGone": m.webhook_gone,
            "call": match m.call {
                pb::CallNote::Missed => Some("missed"),
                pb::CallNote::Declined => Some("declined"),
                pb::CallNote::None => None,
            },
            "commandFor": m.command.as_ref().and_then(|c| PublicKey::from_bytes(&c.bot).ok()).map(|b| hex(&b)),
        }),
        Event::Pins {
            channel,
            pins,
            by,
            id,
        } => json!({
            "type": "pins",
            "channel": channel,
            "pins": pins.iter().map(thread_json).collect::<Vec<_>>(),
            "by": by.as_ref().map(hex),
            "id": id,
        }),
        Event::Reports(reports) => json!({
            "type": "reports",
            "reports": reports.iter().map(|r| json!({
                "id": r.id,
                "channel": r.channel,
                "message": r.message,
                "createdAt": r.created_at,
                "reason": match r.reason {
                    pb::ReportReason::Spam => "spam",
                    pb::ReportReason::Harassment => "harassment",
                    pb::ReportReason::Harmful => "harmful",
                    pb::ReportReason::Other => "other",
                },
                "comment": r.comment,
                "sender": r.reported.as_ref().map(|m| hex(&m.sender)),
                "sentAt": r.reported.as_ref().map(|m| m.sent_at),
                "title": r.reported.as_ref().map(|m| m.title.clone()),
                "text": r.reported.as_ref().map(|m| m.text.clone()),
                "edits": r.reported.as_ref().and_then(|m| m.edits).map(|(id, r)| json!({"id": id, "ref": b64(&r)})),
                "library": reported_library_json(r.reported.as_ref().and_then(|m| m.library.as_ref())),
                "problem": r.problem,
                "closedAt": r.closed.as_ref().map(|c| c.0),
                "closedBy": r.closed.as_ref().and_then(|c| c.1).map(|k| hex(&k)),
            })).collect::<Vec<_>>(),
        }),
        Event::Reported {
            channel,
            message,
            reached,
            moderators,
        } => json!({
            "type": "reported",
            "channel": channel,
            "id": message,
            "reached": reached,
            "moderators": moderators,
        }),
        Event::UploadReady {
            handle,
            blob,
            token,
            attach_secret,
        } => json!({
            "type": "uploadReady",
            "handle": handle,
            "blob": b64(blob),
            "token": token,
            "attachSecret": (!attach_secret.is_empty()).then(|| b64(attach_secret)),
        }),
        Event::UploadRefused { handle, message } => {
            json!({"type": "uploadRefused", "handle": handle, "message": message})
        }
        Event::SetOpened { handle, set, room } => {
            json!({"type": "setOpened", "handle": handle, "set": b64(set), "room": room})
        }
        Event::SetRefused { handle, why } => {
            json!({"type": "setRefused", "handle": handle, "why": why})
        }
        Event::SetsRead { channel, sets } => json!({
            "type": "setsRead",
            "channel": channel,
            "sets": sets.iter().map(|s| json!({
                "set": b64(&s.set),
                "thread": s.thread,
                "addsTo": s.adds_to,
                "openedAt": s.opened_at,
                "files": s.files.iter().map(|f| json!({
                    "blob": b64(&f.blob),
                    "size": f.size,
                    "complete": f.complete,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        }),
        Event::WakeRefused { message, again } => {
            json!({"type": "wakeRefused", "message": message, "again": again})
        }
        Event::DeletedRoot {
            channel,
            id,
            hash,
            server_time,
            replies,
            last_reply_at,
            last_reply,
        } => json!({
            "type": "deletedRoot",
            "channel": channel,
            "id": id,
            "hash": b64(hash),
            "serverTime": server_time,
            "replies": replies,
            "lastReplyAt": last_reply_at,
            "lastReply": last_reply,
        }),
        Event::DeletionRefused {
            channel,
            id,
            message,
            ask,
        } => json!({
            "type": "deletionRefused",
            "channel": channel,
            "id": id,
            "message": message,
            "ask": ask,
        }),
        Event::EditRefused { edit, message } => {
            json!({"type": "editRefused", "edit": edit_json(edit), "message": message})
        }
        Event::DeletionKept { channel, id } => {
            json!({"type": "deletionKept", "channel": channel, "id": id})
        }
        Event::Stored { channel, reference } => {
            json!({"type": "stored", "channel": channel, "ref": b64(reference)})
        }
        Event::MessageDeleted { channel, id } => {
            json!({"type": "deleted", "channel": channel, "id": id})
        }
        Event::Unopened {
            channel,
            message,
            server_time,
            ..
        } => json!({
            "type": "unopened",
            "channel": channel,
            "id": message,
            "serverTime": server_time,
        }),
        Event::Failed {
            channel,
            message,
            unsent,
        } => json!({
            "type": "failed",
            "channel": channel,
            "message": message,
            "unsent": unsent.as_deref().map(unsent_json),
        }),
        Event::AdmissionRefused { message } => {
            json!({"type": "admissionRefused", "message": message})
        }
        Event::InboxChanged => json!({"type": "inboxChanged"}),
        Event::StatusesChanged => json!({"type": "statusesChanged"}),
        Event::AccountActivity { active } => {
            json!({"type": "accountActivity", "active": active})
        }
        Event::LacksKeys { channel, lacks } => {
            json!({"type": "lacksKeys", "channel": channel, "lacks": lacks})
        }
        Event::Awaits { channel, what } => json!({
            "type": "awaits",
            "channel": channel,
            "what": what.map(|w| match w {
                Awaits::OwnDevice => "ownDevice",
                Awaits::Others => "others",
            }),
        }),
        Event::ChangeLost { message } => json!({"type": "changeLost", "message": message}),
        Event::HostState(state) => host_state_json(state),
        Event::DeviceRevoked => json!({"type": "deviceRevoked"}),
        Event::MemberKeysChanged { old, new } => json!({
            "type": "memberKeysChanged",
            "old": b64(old.as_bytes()),
            "new": b64(new.as_bytes()),
        }),
        Event::KeysChanged { statement } => {
            json!({"type": "keysChanged", "statement": b64(&statement.encode_to_vec())})
        }
        Event::OwnDocument { document } => {
            json!({"type": "ownDocument", "document": b64(&document.encode_to_vec())})
        }
        Event::SpaceRefused { message } => json!({"type": "spaceRefused", "message": message}),
        Event::SpaceCreated { space } => {
            json!({"type": "spaceCreated", "space": space.to_string()})
        }
        Event::Moved { domain, space } => {
            json!({"type": "moved", "domain": domain, "space": space.to_string()})
        }
        Event::JoinMoved { domain, space } => {
            json!({"type": "joinMoved", "domain": domain, "space": space.to_string()})
        }
        Event::Superseded { domain, space } => {
            json!({"type": "superseded", "domain": domain, "space": space.to_string()})
        }
        Event::MoveProgress {
            from,
            space,
            stage,
            to,
        } => json!({
            "type": "moveProgress",
            "from": from,
            "space": space.to_string(),
            "stage": match stage {
                MoveStage::Copying => "copying",
                MoveStage::Ready => "ready",
                MoveStage::Moved => "moved",
            },
            "to": to.to_string(),
        }),
        Event::ReplicaProgress {
            from,
            space,
            stage,
            to,
        } => json!({
            "type": "replicaProgress",
            "from": from,
            "space": space.to_string(),
            "stage": match stage {
                MoveStage::Copying => "copying",
                MoveStage::Ready => "ready",
                MoveStage::Moved => "hub",
            },
            "to": to.to_string(),
        }),
        Event::RelayEnded { reason } => json!({"type": "relayEnded", "reason": reason}),
        Event::ReplicaRefused {
            from,
            space,
            message,
        } => json!({
            "type": "replicaRefused",
            "from": from,
            "space": space.to_string(),
            "message": message,
        }),
        Event::MoveRefused { message, again } => {
            json!({"type": "moveRefused", "message": message, "again": again})
        }
        Event::Notice(Notice::HidingChanges) => {
            json!({"type": "notice", "notice": "hidingChanges"})
        }
        Event::Notice(Notice::TrackingSenders) => {
            json!({"type": "notice", "notice": "trackingSenders"})
        }
        Event::Notice(Notice::AsksWhoSends) => {
            json!({"type": "notice", "notice": "asksWhoSends"})
        }
        Event::Notice(Notice::InvalidState { channel, id }) => {
            json!({"type": "notice", "notice": "invalidState", "channel": channel, "id": id})
        }
        Event::Notice(Notice::Equivocated { identity }) => {
            json!({"type": "notice", "notice": "equivocated", "identity": hex(identity)})
        }
        Event::CallToken {
            channel,
            url,
            token,
            room,
        } => {
            json!({"type": "callToken", "channel": channel, "url": url, "token": token, "room": room})
        }
        Event::CallTicket {
            channel,
            via,
            redeem,
        } => {
            json!({"type": "callTicket", "channel": channel, "via": via, "redeem": b64(redeem)})
        }
        // Devices as LiveKit names its participants (unpadded base64url);
        // keys likewise.
        Event::CallKeys { channel, puts } => json!({
            "type": "callKeys",
            "channel": channel,
            "puts": puts.iter().map(|put| json!({
                "device": b64(put.device.as_bytes()),
                "slot": put.slot,
                "key": b64(&put.key),
            })).collect::<Vec<_>>(),
        }),
        Event::CallPeople {
            channel,
            me,
            people,
        } => json!({
            "type": "callPeople",
            "channel": channel,
            "me": hex(me),
            "people": people.iter().map(|p| json!({
                "device": b64(p.device.as_bytes()),
                "identity": p.identity.as_ref().map(hex),
                "shutOut": p.shut_out,
                "unheard": p.unheard,
                "unhearing": p.unhearing,
            })).collect::<Vec<_>>(),
        }),
        Event::CallLeft { channel, message } => {
            json!({"type": "callLeft", "channel": channel, "message": message})
        }
        Event::Notice(Notice::Trust(trust)) => {
            json!({"type": "notice", "notice": "trust", "trust": trust_name(*trust)})
        }
    }
}

/// Runs the engine's restore benchmark and returns its result as JSON:
/// `{"entries":…,"joined_ms":…,"restored_ms":…}`.
#[wasm_bindgen]
pub fn benchmark_engine(members: usize, entries: usize) -> Result<String, JsError> {
    let result = moose_client::benchmark_engine(members, entries, &js_sys::Date::now)
        .map_err(|e| JsError::new(&e.to_string()))?;
    Ok(format!(
        "{{\"entries\":{},\"joined_ms\":{:.1},\"restored_ms\":{:.1}}}",
        result.entries, result.joined_ms, result.restored_ms
    ))
}

/// Runs the whole-join benchmark and returns its result as JSON:
/// `{"replay_ms":…,"add_ms":…,"upload_ms":…,"download_ms":…,"join_ms":…,"apply_ms":…,"add_bytes":[…],"restore_ms":…,"away_ms":…,"away_download_ms":…,"total_ms":…}`.
#[wasm_bindgen]
pub fn benchmark_join(
    members: usize,
    entries: usize,
    devices: usize,
    away: usize,
    mbit: f64,
) -> Result<String, JsError> {
    let r = moose_client::benchmark_join(members, entries, devices, away, mbit, &js_sys::Date::now)
        .map_err(|e| JsError::new(&e.to_string()))?;
    Ok(format!(
        "{{\"replay_ms\":{:.1},\"add_ms\":{:.1},\"upload_ms\":{:.1},\"download_ms\":{:.1},\"join_ms\":{:.1},\"apply_ms\":{:.1},\"add_bytes\":[{},{},{}],\"restore_ms\":{:.1},\"away_ms\":{:.1},\"away_download_ms\":{:.1},\"total_ms\":{:.1}}}",
        r.replay_ms,
        r.add_ms,
        r.upload_ms,
        r.download_ms,
        r.join_ms,
        r.apply_ms,
        r.add_bytes[0],
        r.add_bytes[1],
        r.add_bytes[2],
        r.restore_ms,
        r.away_ms,
        r.away_download_ms,
        r.total_ms()
    ))
}

/// Runs the log replay benchmark and returns its result as JSON:
/// `{"entries":…,"members":…,"devices":…,"build_ms":…,"replay_ms":…,"tracked_ms":…,"joined_ms":…,"restored_ms":…}`.
#[wasm_bindgen]
pub fn benchmark_replay(members: usize, entries: usize) -> Result<String, JsError> {
    let result = moose_core::community::benchmark_replay(members, entries, &js_sys::Date::now)
        .map_err(|e| JsError::new(&e.to_string()))?;
    Ok(format!(
        "{{\"entries\":{},\"members\":{},\"devices\":{},\"build_ms\":{:.1},\"replay_ms\":{:.1},\"tracked_ms\":{:.1},\"joined_ms\":{:.1},\"restored_ms\":{:.1}}}",
        result.entries,
        result.members,
        result.devices,
        result.build_ms,
        result.replay_ms,
        result.tracked_ms,
        result.joined_ms,
        result.restored_ms
    ))
}

/// Runs the group-size benchmark and returns its result as JSON:
/// `{"size":…,"setup_ms":…,"remove_ms":…,"add_ms":…,"process_ms":…,"open_ms":…}`.
#[wasm_bindgen]
pub fn benchmark(size: usize) -> Result<String, JsError> {
    let result = moose_e2ee::encryption::benchmark(size, 0, &js_sys::Date::now)
        .map_err(|e| JsError::new(&e.to_string()))?;
    Ok(format!(
        "{{\"size\":{},\"setup_ms\":{:.1},\"create_ms\":{:.1},\"create_bytes\":[{},{},{}],\"join_ms\":{:.1},\"remove_ms\":{:.1},\"add_ms\":{:.1},\"process_ms\":{:.1},\"open_ms\":{:.3}}}",
        result.size,
        result.setup_ms,
        result.create_ms,
        result.create_bytes[0],
        result.create_bytes[1],
        result.create_bytes[2],
        result.join_ms,
        result.remove_ms,
        result.add_ms,
        result.process_ms,
        result.open_ms
    ))
}

/// The cost a new PIN lock uses: `[memory in KiB, passes, lanes]`.
#[wasm_bindgen]
pub fn lock_pin_cost() -> Vec<u32> {
    use moose_core::device_lock::{LANES, MEMORY_KIB, PASSES};
    vec![MEMORY_KIB, PASSES, LANES]
}

/// The 32-byte secret a PIN or passphrase gives under `salt` and the
/// cost its lock record names (Argon2id); fails for costs out of range.
#[wasm_bindgen]
pub fn lock_pin_secret(
    pin: &str,
    salt: &[u8],
    memory_kib: u32,
    passes: u32,
    lanes: u32,
) -> Result<Vec<u8>, JsError> {
    moose_core::device_lock::pin_secret(pin.as_bytes(), salt, memory_kib, passes, lanes)
        .map(|s| s.to_vec())
        .map_err(|e| JsError::new(&e.to_string()))
}

/// A message reference as JSON: `{id, hash}`, hash base64url.
fn thread_json(t: &moose_client::ThreadRef) -> Value {
    json!({"id": t.id, "hash": b64(&t.hash)})
}

/// Reads `{id, hash}` (hash base64url, 32 bytes).
fn thread_ref(v: &Value) -> Result<moose_client::ThreadRef, JsError> {
    let id = v["id"]
        .as_u64()
        .filter(|&id| id != 0)
        .ok_or_else(|| JsError::new("a message reference lacks its id"))?;
    let hash = unb64(v["hash"].as_str().unwrap_or_default())?
        .try_into()
        .map_err(|_| JsError::new("a message reference's hash is 32 bytes"))?;
    Ok(moose_client::ThreadRef { id, hash })
}

/// A bot card's name, identity and commands, from the code an admin
/// pastes: `{id, name, commands: [{name, description}]}`.
#[wasm_bindgen]
pub fn bot_card(code: &str) -> Result<String, JsError> {
    Ok(manage::card_preview(code)?.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Leaving a post's tags and taking them all off are two things.
    #[test]
    fn no_tags_and_none_named_differ() {
        assert_eq!(tag_ids(&Value::Null).ok().unwrap(), None);
        assert_eq!(tag_ids(&json!([])).ok().unwrap(), Some(Vec::new()));
        assert_eq!(tag_ids(&json!([3, 1])).ok().unwrap(), Some(vec![3, 1]));
        let edit = |tags| {
            let u = UnsentEdit {
                channel: 1,
                edit: pb::Edit {
                    tags,
                    ..Default::default()
                },
                lasting: Lasting::default(),
                send_id: [0; 16],
                queued_at: 0,
            };
            edit_json(&u)["tags"].clone()
        };
        assert_eq!(edit(None), Value::Null);
        assert_eq!(edit(Some(pb::PostTags { ids: Vec::new() })), json!([]));
    }

    #[test]
    fn a_code_seen_by_the_camera_is_read_and_anything_else_is_nothing() {
        let link = "https://chat.example/link#0123456789abcdef.0123456789abcdefghijklmnopqrstuvwxyzABCDEFG";
        let code = moose_core::qr::encode(link.as_bytes()).unwrap();
        let (scale, side) = (4, (code.size() + 8) * 4);
        let light: Vec<u8> = (0..side * side)
            .map(|i| {
                let (x, y) = (i % side / scale, i / side / scale);
                let inside = |at: usize| (4..code.size() + 4).contains(&at);
                if inside(x) && inside(y) && code.dark(x - 4, y - 4) {
                    40
                } else {
                    200
                }
            })
            .collect();
        assert_eq!(qr_read(side, side, &light).as_deref(), Some(link));
        assert_eq!(qr_read(side, side, &vec![90; side * side]), None);
        assert_eq!(qr_read(side, side + 1, &light), None);
        assert_eq!(qr_read(usize::MAX, 2, &light), None);
        assert_eq!(qr_read(0, 0, &[]), None);
    }

    /// The page is told what a reported version's files are, and nothing
    /// that would fetch or open one.
    #[test]
    fn a_reports_library_files_come_without_their_keys() {
        let said = library::ReportedNote::Version {
            item: 7,
            number: 0,
            files: vec![library::ReportedFile {
                name: "a.bin".into(),
                size: 5,
                sha256: vec![0xab; 32],
            }],
            listed: false,
            state: library::State::default(),
        };
        let key = SigningKey::generate().public();
        let report = moose_client::Report {
            id: 1,
            channel: 2,
            message: 9,
            created_at: 3,
            reason: pb::ReportReason::Spam,
            comment: String::new(),
            reported: Some(moose_client::Reported {
                sender: key,
                device: key,
                sent_at: 4,
                title: "1.0".into(),
                text: "notes".into(),
                edits: None,
                library: Some(said),
            }),
            problem: None,
            closed: None,
        };
        let json = event_json(&Event::Reports(vec![report]));
        assert_eq!(
            json["reports"][0]["library"],
            json!({"version": {
                "preRelease": false,
                "withdrawn": null,
                "item": 7,
                "number": 0,
                "files": [{"name": "a.bin", "size": 5, "sha256": "ab".repeat(32)}],
                "listed": false,
            }})
        );
    }

    #[test]
    fn keys_are_shown_in_hex() {
        let all: Vec<u8> = (0..=255).collect();
        let slow: String = all.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex_of(&all), slow);
        assert_eq!(hex_of(&[]), "");
    }

    #[test]
    fn who_views_a_channel_is_the_same_where_channels_share_their_overwrites() {
        use moose_core::community::{Bot, Category, ChannelKind, EVERYONE, sign_entry};
        let owner = SigningKey::generate();
        let document = sign_document(
            &owner,
            &DocumentContent {
                recovery: RecoveryKey::generate().public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Someone".into(),
                devices: vec![],
                revoked: vec![],
                version: 1,
            },
        );
        let found = pb::community_entry::Change::Found(pb::Found {
            name: "Friends".into(),
            owner_document: Some(document),
            ..Default::default()
        });
        let (mut c, _) = Community::found(&sign_entry(&owner, 0, None, 1000, found)).unwrap();
        let now = 5_000;
        let mut role = c.roles[&EVERYONE].clone();
        role.permissions = Permissions::NONE;
        c.roles.insert(7, role);
        let mut someone = c.members[&owner.public()].clone();
        let keys: Vec<PublicKey> = (0..12).map(|_| SigningKey::generate().public()).collect();
        for (i, key) in keys.iter().enumerate() {
            someone.roles = (i % 3 == 0).then_some(7).into_iter().collect();
            someone.timeout_until = if i % 4 == 0 { now + 9 } else { 0 };
            // The last two are bots; each may view channels of its own.
            someone.bot = (i >= 10).then(|| Bot {
                name: "Bot".into(),
                command_key: [0; 32],
                commands: BTreeMap::new(),
                grants: [(i as u64, Permissions::VIEW_CHANNEL)].into(),
                added_by: owner.public(),
            });
            c.members.insert(*key, someone.clone());
        }
        let view = Permissions::VIEW_CHANNEL;
        let none = Permissions::NONE;
        let hidden = Overwrite {
            allow: none,
            deny: view,
        };
        let shown = Overwrite {
            allow: view,
            deny: none,
        };
        let everyone = Subject::Role(EVERYONE);
        let rules: [BTreeMap<Subject, Overwrite>; 4] = [
            BTreeMap::new(),
            [(everyone, hidden), (Subject::Role(7), shown)].into(),
            [(everyone, hidden), (Subject::Member(keys[1]), shown)].into(),
            [(Subject::Member(keys[2]), hidden)].into(),
        ];
        c.categories.insert(
            90,
            Category {
                name: String::new(),
                sealed_name: Vec::new(),
                position: 0,
                overwrites: rules[1].clone(),
            },
        );
        c.channels.clear();
        for id in 0..16 {
            let synced = id % 5 == 4;
            let channel = Channel {
                kind: ChannelKind::Text,
                name: String::new(),
                topic: String::new(),
                sealed_name: Vec::new(),
                sealed_topic: Vec::new(),
                category: synced.then_some(90),
                position: 0,
                forum: false,
                library: false,
                tags: Vec::new(),
                signed_until: 0,
                synced,
                overwrites: rules[id as usize % 4].clone(),
                slowmode_seconds: 0,
            };
            c.channels.insert(id, channel);
        }
        let check = |c: &Community| {
            let mut viewers = Viewers::new(c, now);
            let (mut open, mut closed) = (0, 0);
            for (id, channel) in &c.channels {
                let may = |m: &&PublicKey| c.channel_permissions(m, *id, now).contains(view);
                let one_by_one: Vec<String> = c.members.keys().filter(may).map(hex).collect();
                match viewers.of(*id, channel) {
                    Value::Null => {
                        open += 1;
                        let people = c.members.keys().filter(|m| !c.is_bot(m));
                        assert!(people.copied().all(|m| may(&&m)), "channel {id}");
                    }
                    list => {
                        closed += 1;
                        assert_eq!(list, json!(one_by_one), "channel {id}");
                    }
                }
            }
            (open, closed)
        };
        assert_eq!(check(&c), (0, 16));
        c.members.retain(|_, m| m.bot.is_none());
        assert_eq!(check(&c), (3, 13));

        // A library's publishers may both write there and attach: the owner,
        // and who holds the role picked and isn't timed out.
        let send = Permissions::SEND_MESSAGES.union(Permissions::ATTACH_FILES);
        c.channels.get_mut(&0).unwrap().overwrites = [
            (
                everyone,
                Overwrite {
                    allow: none,
                    deny: Permissions::SEND_MESSAGES,
                },
            ),
            (
                Subject::Role(7),
                Overwrite {
                    allow: send,
                    deny: none,
                },
            ),
        ]
        .into();
        let picked = [&owner.public(), &keys[3], &keys[6], &keys[9]];
        let mut expected: Vec<String> = picked.into_iter().map(hex).collect();
        expected.sort();
        let mut may = publishers(&c, 0, now);
        may.sort();
        assert_eq!(may, expected);
    }

    #[test]
    fn inherited_keys_keep_who_vouched_for_them_and_old_ones_come_back_unchecked() {
        let voucher = SigningKey::generate().public();
        let listed = json!([
            {"epoch": 4, "key": b64(&[7; 32]), "vouched_by": [], "unchecked": false},
            {"epoch": 5, "key": b64(&[8; 32]), "vouched_by": [b64(voucher.as_bytes())], "unchecked": false},
            {"epoch": 6, "key": b64(&[9; 32]), "vouched_by": [], "unchecked": true},
        ]);
        assert_eq!(
            inherited_keys(&listed).unwrap(),
            vec![
                HeldKey::confirmed(4, [7; 32]),
                HeldKey {
                    epoch: 5,
                    key: [8; 32],
                    vouched_by: vec![voucher],
                    unchecked: false,
                },
                HeldKey::unchecked(6, [9; 32]),
            ]
        );
        let earlier = json!({"4": b64(&[7; 32])});
        assert_eq!(
            inherited_keys(&earlier).unwrap(),
            vec![HeldKey::unchecked(4, [7; 32])]
        );
    }
}
