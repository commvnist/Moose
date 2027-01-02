//! Shared MLS frame and package inspection, and sealed-message checks.

use std::collections::BTreeSet;

use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed};
use openmls::prelude::tls_codec::{Deserialize as _, Serialize as _};
use openmls::prelude::*;
use openmls::treesync::errors::LifetimeError;
use openmls_libcrux_crypto::Provider;
use openmls_traits::signatures::{Signer, SignerError};
use openmls_traits::types::SignatureScheme;
use sha2::{Digest, Sha256};

pub use moose_crypto::EncryptionError;
use moose_crypto::keys::{PublicKey, Purpose, SigningKey};

pub const CIPHERSUITE: Ciphersuite = Ciphersuite::MLS_256_XWING_CHACHA20POLY1305_SHA256_Ed25519;

/// The length of an HPKE public key in [`CIPHERSUITE`]: X-Wing's, an
/// ML-KEM-768 key (1184 bytes) and an X25519 key (32). libcrux-kem 0.0.9
/// panics encapsulating to a shorter one (RUSTSEC-2026-0331), so every key
/// this device may encapsulate to (a key package's init and leaf keys,
/// every node of a tree it takes from a welcome or a commit) must have
/// exactly this length where it enters.
pub const HPKE_PUBLIC_KEY_BYTES: usize = 1216;

/// The length an MLS variable-length size prefix (RFC 9420, section
/// 2.1.2) at the start of `bytes` gives: a leaf node's encoding starts
/// with its encryption key's.
#[doc(hidden)]
pub fn encoded_key_len(bytes: &[u8]) -> Option<usize> {
    let first = *bytes.first()?;
    let len = match first >> 6 {
        0 => u32::from(first & 0x3f),
        1 => u32::from(u16::from_be_bytes([first & 0x3f, *bytes.get(1)?])),
        2 => u32::from_be_bytes([first & 0x3f, *bytes.get(1)?, *bytes.get(2)?, *bytes.get(3)?]),
        _ => return None,
    };
    usize::try_from(len).ok()
}
/// The group context extension holding the log head (private-use range).
#[doc(hidden)]
pub const HEAD_EXTENSION: u16 = 0xF0C0;
#[doc(hidden)]
pub fn mls<E: std::fmt::Display>(e: E) -> EncryptionError {
    EncryptionError::Mls(e.to_string())
}

/// What is wrong with a key package's dates, by this device's clock.
#[doc(hidden)]
pub fn dated(e: &LifetimeError) -> EncryptionError {
    match e {
        LifetimeError::NotValidYet { not_before, .. } => EncryptionError::NotValidYet(*not_before),
        LifetimeError::Expired { not_after, .. } => EncryptionError::RanOut(*not_after),
        e => mls(e),
    }
}

/// The device key as OpenMLS's signer. It signs nothing but what MLS does, so
/// that no other crate gets a key to sign arbitrary bytes by way of it.
#[doc(hidden)]
pub struct DeviceSigner<'a>(pub &'a SigningKey);

impl Signer for DeviceSigner<'_> {
    fn sign(&self, payload: &[u8]) -> Result<Vec<u8>, SignerError> {
        // MLS signs a SignContent: first the label, its length in one byte
        // below 64, itself beginning "MLS 1.0 ". `sign_mls` checks that and
        // keeps raw arbitrary signing inside moose-crypto.
        self.0
            .sign_mls(payload)
            .map(|signature| signature.to_vec())
            .ok_or(SignerError::SigningError)
    }

    fn signature_scheme(&self) -> SignatureScheme {
        SignatureScheme::ED25519
    }
}

/// What a leaf says of itself: the account it is for and its device's key, 32
/// bytes each.
pub fn credential(account: &PublicKey, device: &PublicKey) -> Vec<u8> {
    [account.as_bytes().as_slice(), device.as_bytes()].concat()
}

/// The account and device a leaf names, where its signature key is that
/// device's. **Anybody can name any account**: whoever asks looks up in the
/// account's chain whether it lists the device.
pub fn leaf_owner(
    credential: &Credential,
    signature_key: &[u8],
) -> Result<(PublicKey, PublicKey), EncryptionError> {
    let bad = |_| EncryptionError::BadCredential;
    let basic = BasicCredential::try_from(credential.clone())
        .map_err(|_| EncryptionError::BadCredential)?;
    let (account, device) = match basic.identity().as_chunks::<32>() {
        ([account, device], []) => (account, device),
        _ => return Err(EncryptionError::BadCredential),
    };
    if device.as_slice() != signature_key {
        return Err(EncryptionError::BadCredential);
    }
    Ok((
        PublicKey::from_bytes(account).map_err(bad)?,
        PublicKey::from_bytes(device).map_err(bad)?,
    ))
}

/// The group id and epoch a commit's framing names, read without any key:
/// what a server ordering commits can check. `None` unless the bytes are
/// one MLS commit message.
pub fn commit_frame(bytes: &[u8]) -> Option<(Vec<u8>, u64)> {
    let message = MlsMessageIn::tls_deserialize_exact(bytes).ok()?;
    let protocol = message.try_into_protocol_message().ok()?;
    if protocol.content_type() != ContentType::Commit {
        return None;
    }
    Some((
        protocol.group_id().as_slice().to_vec(),
        protocol.epoch().as_u64(),
    ))
}

#[doc(hidden)]
pub fn verify_key_package(
    provider: &Provider,
    bytes: &[u8],
) -> Result<KeyPackage, EncryptionError> {
    let message =
        MlsMessageIn::tls_deserialize_exact(bytes).map_err(|_| EncryptionError::Malformed)?;
    let MlsMessageBodyIn::KeyPackage(package) = message.extract() else {
        return Err(EncryptionError::Malformed);
    };
    let package = package
        .validate(provider.crypto(), ProtocolVersion::Mls10)
        .map_err(|e| match e {
            KeyPackageVerifyError::LifetimeError(e) => dated(&e),
            _ => EncryptionError::Malformed,
        })?;
    if package.hpke_init_key().as_slice().len() != HPKE_PUBLIC_KEY_BYTES
        || !package
            .leaf_node()
            .tls_serialize_detached()
            .is_ok_and(|leaf| encoded_key_len(&leaf) == Some(HPKE_PUBLIC_KEY_BYTES))
    {
        return Err(EncryptionError::Malformed);
    }
    Ok(package)
}

/// A leaf's encryption key, which OpenMLS gives only encoded.
#[doc(hidden)]
pub fn leaf_key(leaf: &LeafNode) -> Option<Vec<u8>> {
    let encoded = leaf.encryption_key().tls_serialize_detached().ok()?;
    let key = HpkePublicKey::tls_deserialize_exact(encoded).ok()?;
    Some(key.as_slice().to_vec())
}

/// Whether something can be sealed to `key`: one of the right length may
/// still be none.
#[doc(hidden)]
pub fn seals_to(provider: &Provider, key: &[u8]) -> bool {
    let config = CIPHERSUITE.hpke_config();
    let sealed = provider.crypto().hpke_seal(config, key, &[], &[], &[]);
    sealed.is_ok()
}

/// For how many days a server keeps a group's commits: a device that was away
/// for longer is added again.
pub const COMMITS_KEPT_DAYS: u64 = 30;

/// For how many seconds a package added now has to be valid still. A member
/// who takes the commit later refuses one that has run out by then, and with
/// it the group, so it lasts for as long as the commit can be taken, and a day
/// for clocks that are off. A device renews its packages every two weeks, with
/// 84 days each: one away for more than 53 days, or for more than 39 where
/// they were about to be renewed, is added to no group until it is back and
/// has published new ones. The groups that hold it go on holding it.
pub const PACKAGE_VALID_FOR: u64 = (COMMITS_KEPT_DAYS + 1) * 24 * 60 * 60;

/// For how many seconds a package has to be valid already, for the same
/// reason: a member whose clock is behind refuses the commit that adds one
/// from the future. Apps make theirs valid from an hour before.
pub const CLOCKS_OFF: u64 = 10 * 60;

/// From when on (Unix seconds) `package` can be added, if this device's clock
/// says that is still to come.
pub fn addable_from(package: &[u8]) -> Option<u64> {
    let from = match verify_key_package(&Provider::new().ok()?, package) {
        Ok(package) => package.life_time().not_before(),
        Err(EncryptionError::NotValidYet(from)) => from,
        Err(_) => return None,
    };
    let from = from.saturating_add(CLOCKS_OFF);
    (from > Lifetime::new(0).not_after()).then_some(from)
}

/// Whether the dates of `package` keep this device from adding it.
pub fn is_misdated(package: &[u8]) -> bool {
    let own = Lifetime::new(0).not_after();
    match Provider::new().map(|p| verify_key_package(&p, package)) {
        Ok(Ok(package)) => {
            let dates = package.life_time();
            dates.not_before().saturating_add(CLOCKS_OFF) > own
                || dates.not_after() < own.saturating_add(PACKAGE_VALID_FOR)
        }
        Ok(Err(e)) => matches!(
            e,
            EncryptionError::NotValidYet(_) | EncryptionError::RanOut(_)
        ),
        Err(_) => false,
    }
}

/// Whether nothing but this device's clock keeps it from adding `package`: by
/// one that says `now` (Unix seconds) the package's dates are fine.
pub fn addable_by(package: &[u8], now: u64) -> bool {
    let begun = |from: u64| from.saturating_add(CLOCKS_OFF) <= now;
    let lasts = |until: u64| until >= now.saturating_add(PACKAGE_VALID_FOR);
    let fits = match Provider::new().map(|p| verify_key_package(&p, package)) {
        Ok(Ok(package)) => {
            let dates = package.life_time();
            begun(dates.not_before()) && lasts(dates.not_after())
        }
        Ok(Err(EncryptionError::NotValidYet(from))) => begun(from),
        Ok(Err(EncryptionError::RanOut(until))) => lasts(until),
        _ => false,
    };
    fits && is_misdated(package)
}

/// Whether a commit can add `package` beside leaves and packages with the
/// keys in `used`, which gets its own if so. MLS refuses a whole commit for
/// one package that can't be added, so such a package is left out.
#[doc(hidden)]
pub fn fits_beside(
    provider: &Provider,
    package: &KeyPackage,
    used: &mut BTreeSet<Vec<u8>>,
) -> bool {
    let leaf = package.leaf_node();
    let able = leaf.capabilities();
    let knows = |e: ExtensionType| able.extensions().contains(&e);
    let Some(leaf_key) = leaf_key(leaf) else {
        return false;
    };
    let own = [leaf_key, package.hpke_init_key().as_slice().to_vec()];
    let until = Lifetime::new(PACKAGE_VALID_FOR).not_after();
    let since = Lifetime::new(0).not_after().saturating_sub(CLOCKS_OFF);
    let fits = package.ciphersuite() == CIPHERSUITE
        && package.life_time().not_after() >= until
        && package.life_time().not_before() <= since
        && able.versions().contains(&ProtocolVersion::Mls10)
        && able.ciphersuites().contains(&CIPHERSUITE.into())
        && able.credentials().contains(&CredentialType::Basic)
        && knows(ExtensionType::Unknown(HEAD_EXTENSION))
        && leaf
            .extensions()
            .iter()
            .all(|e| matches!(e, Extension::Unknown(..)) && knows(e.extension_type()))
        && own
            .iter()
            .all(|key| !used.contains(key) && seals_to(provider, key));
    if fits {
        used.extend(own);
    }
    fits
}

/// The reference that names a key package in a welcome's entries, or
/// `None` for bytes that are no valid key package.
pub fn key_package_ref(package: &[u8]) -> Option<Vec<u8>> {
    let provider = Provider::new().ok()?;
    let package = verify_key_package(&provider, package).ok()?;
    let reference = package.hash_ref(provider.crypto()).ok()?;
    Some(reference.as_slice().to_vec())
}

/// Where [`key_package_keys`] finds them in a package made by an app: each
/// after the two bytes of its length. The server's indexes of them name the
/// same places (migration 0410).
pub const PACKAGE_KEYS_AT: [usize; 2] = [10, 12 + HPKE_PUBLIC_KEY_BYTES];

/// The init key and the leaf's key of a key package, read by where they stand
/// alone, or `None` where they can't be.
pub fn key_package_keys(package: &[u8]) -> Option<[&[u8]; 2]> {
    // A length of 1, 2, 4 or 8 bytes, by its first two bits.
    fn vector<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
        let size = 1usize << (bytes.first()? >> 6);
        let (length, rest) = bytes.split_at_checked(size)?;
        let first = usize::from(length[0] & 0x3f);
        let more = length[1..].iter();
        let length = more.fold(first, |n, b| n << 8 | usize::from(*b));
        let (value, rest) = rest.split_at_checked(length)?;
        *bytes = rest;
        Some(value)
    }
    // The message's version and kind, the package's version and suite.
    let mut rest = package.get(8..)?;
    Some([vector(&mut rest)?, vector(&mut rest)?])
}

/// Whether apps can add a device to a group by `package` now: not by bytes
/// that are no key package, nor by one that ran out or soon will.
pub fn key_package_adds(package: &[u8]) -> bool {
    let Ok(provider) = Provider::new() else {
        return false;
    };
    verify_key_package(&provider, package)
        .is_ok_and(|p| fits_beside(&provider, &p, &mut BTreeSet::new()))
}

/// The account and the device a key package names. The device signed it, and
/// whether it is that account's is for the account's chain to say. `None` for
/// bytes that are no valid key package.
pub fn key_package_owner(package: &[u8]) -> Option<(PublicKey, PublicKey)> {
    let provider = Provider::new().ok()?;
    let package = verify_key_package(&provider, package).ok()?;
    let leaf = package.leaf_node();
    leaf_owner(leaf.credential(), leaf.signature_key().as_slice()).ok()
}

/// The welcome cut down to the entries sealed to the key packages
/// `references` names, each sealed to one device: a device then fetches
/// its own few bytes, not every new member's. `None` when the bytes are no
/// welcome or no entry is named. A welcome is not signed as a whole, and
/// an entry is decrypted with only the group info beside it, so the
/// trimmed welcome joins as the whole one does.
pub fn trim_welcome(welcome: &[u8], references: &[Vec<u8>]) -> Option<Vec<u8>> {
    use openmls::prelude::tls_codec::{Serialize as _, Size as _};
    let message = MlsMessageIn::tls_deserialize_exact(welcome).ok()?;
    let MlsMessageBodyIn::Welcome(body) = message.extract() else {
        return None;
    };
    let secrets = body.secrets();
    let kept: Vec<EncryptedGroupSecrets> = secrets
        .iter()
        .filter(|s| {
            references
                .iter()
                .any(|r| r.as_slice() == s.new_member().as_slice())
        })
        .cloned()
        .collect();
    if kept.is_empty() {
        return None;
    }
    // Framing (version, wire format), the cipher suite, the entries, then
    // the encrypted group info to the end.
    let head = 2 + 2 + 2;
    let entries = secrets.to_vec().tls_serialized_len();
    let tail = welcome.get(head + entries..)?;
    let mut trimmed = welcome.get(..head)?.to_vec();
    trimmed.extend(kept.tls_serialize_detached().ok()?);
    trimmed.extend_from_slice(tail);
    // Read back: the same welcome with fewer entries, or nothing.
    let MlsMessageBodyIn::Welcome(check) = MlsMessageIn::tls_deserialize_exact(&trimmed)
        .ok()?
        .extract()
    else {
        return None;
    };
    (check.secrets() == kept.as_slice() && check.ciphersuite() == body.ciphersuite())
        .then_some(trimmed)
}

/// How a later message names message `nonce` of `identity`, so that a
/// server that answers a message's id with another message can't move a
/// reply, reaction or edit onto it: it can't seal another message of
/// that identity with that nonce.
pub fn message_ref(identity: &PublicKey, nonce: &[u8]) -> [u8; 16] {
    let digest = Sha256::new()
        .chain_update(b"moose.v1 message ref")
        .chain_update(identity.as_bytes())
        .chain_update(nonce)
        .finalize();
    digest[..16].try_into().expect("16 of 32 bytes")
}

/// A `Sealed` that the device it names signed.
#[derive(Clone, Debug)]
pub struct VerifiedSealed {
    /// The channel its signed body names.
    pub channel: u64,
    /// The account it says it is from. Whether the device is that account's is
    /// for the account's chain to say.
    pub identity: PublicKey,
    pub device: PublicKey,
    pub epoch: u64,
    pub sent_at: u64,
    pub content: pb::Content,
    pub gossip: Option<Signed>,
    /// The SHA-256 of the signed body, which names the message however it
    /// is enveloped.
    pub body_id: [u8; 32],
    /// The body's nonce, which every try of one send shares.
    pub nonce: Vec<u8>,
    /// The log's names key, where the sender's device carried it.
    pub names_key: Option<[u8; 32]>,
    /// Its newest one, where that isn't the first.
    pub newest_names_key: Option<[u8; 32]>,
    /// The token key the sender's server gave it, if 32 bytes.
    pub token_key: Option<[u8; 32]>,
    /// The number that ends tokens, as the sender's server told it.
    pub tokens_ended: Option<u64>,
    /// The number that ends passes for lines, likewise.
    pub lines_ended: Option<u64>,
    /// The number of the sender's account secret that deletes it; 0 where it
    /// doesn't say.
    pub secret: u64,
    /// How long the message stays, as its sender signed it, in seconds.
    pub disappears_after: u32,
}

/// Checks a message's `Sealed` (its plaintext) on its own: that the device it
/// names signed its body. Says nothing of whose that device is; the caller
/// judges that by the account's chain, and its being a member by its replay.
pub fn verify_sealed(sealed: &[u8]) -> Result<VerifiedSealed, EncryptionError> {
    let sealed = pb::Sealed::decode(sealed).map_err(|_| EncryptionError::Malformed)?;
    let key = |bytes: &[u8]| PublicKey::from_bytes(bytes).map_err(|_| EncryptionError::Malformed);
    let (identity, device) = (key(&sealed.account)?, key(&sealed.device)?);
    let signed = sealed.body.ok_or(EncryptionError::Malformed)?;
    let body_id: [u8; 32] = Sha256::digest(&signed.body).into();
    let body = device
        .verify(Purpose::Message, &signed)
        .map_err(|_| EncryptionError::BadMessage)?;
    let body = pb::SealedBody::decode(body).map_err(|_| EncryptionError::Malformed)?;
    let channel = <[u8; 8]>::try_from(body.group_id.as_slice())
        .map(u64::from_be_bytes)
        .map_err(|_| EncryptionError::BadMessage)?;
    Ok(VerifiedSealed {
        channel,
        identity,
        device,
        epoch: body.epoch,
        sent_at: body.sent_at,
        content: body.content.ok_or(EncryptionError::Malformed)?,
        gossip: body.gossip,
        body_id,
        nonce: body.nonce,
        names_key: body.names_key.as_slice().try_into().ok(),
        newest_names_key: body.newest_names_key.as_slice().try_into().ok(),
        token_key: body.token_key.as_slice().try_into().ok(),
        tokens_ended: body.tokens_ended,
        lines_ended: body.lines_ended,
        secret: body.secret,
        disappears_after: body.disappears_after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mls_signer_signs_nothing_else() {
        let key = SigningKey::generate();
        let signer = DeviceSigner(&key);
        assert!(signer.sign(b"\x13MLS 1.0 LeafNodeTBS\x00").is_ok());
        for other in [
            &b""[..],
            b"arbitrary bytes",
            b"chat context string",
            b"\x40MLS 1.0 LeafNodeTBS",
            b"\x05MLS 2.0 ",
        ] {
            assert!(signer.sign(other).is_err(), "{other:?}");
        }
    }

    #[test]
    fn a_leaf_names_an_account_and_the_device_whose_key_it_has() {
        let (account, device, other) = (
            SigningKey::generate().public(),
            SigningKey::generate().public(),
            SigningKey::generate().public(),
        );
        let named = |bytes: Vec<u8>| Credential::from(BasicCredential::new(bytes));
        let good = named(credential(&account, &device));
        let owner = leaf_owner(&good, device.as_bytes()).unwrap();
        assert_eq!(owner, (account, device));
        let bad = Err(EncryptionError::BadCredential);
        assert_eq!(leaf_owner(&good, other.as_bytes()), bad);
        assert_eq!(leaf_owner(&good, &[]), bad);
        let long = [credential(&account, &device), vec![0]].concat();
        // Not every 32 bytes are a key.
        let mut all = (0..=u8::MAX).map(|byte| [byte; 32]);
        let none = all.find(|key| PublicKey::from_bytes(key).is_err()).unwrap();
        for bytes in [device.to_vec(), long, Vec::new(), none.repeat(2)] {
            let key = bytes.last_chunk::<32>().copied().unwrap_or_default();
            assert_eq!(leaf_owner(&named(bytes), &key), bad);
        }
    }

    #[test]
    fn a_sealed_message_is_signed_by_the_device_it_names() {
        let (account, device) = (SigningKey::generate().public(), SigningKey::generate());
        let body = pb::SealedBody {
            group_id: 7u64.to_be_bytes().to_vec(),
            content: Some(pb::Content::default()),
            ..Default::default()
        };
        let sealed = pb::Sealed {
            body: Some(device.sign(Purpose::Message, body.encode_to_vec())),
            account: account.to_vec(),
            device: device.public().to_vec(),
            ..Default::default()
        };
        let opened = verify_sealed(&sealed.encode_to_vec()).unwrap();
        assert_eq!((opened.identity, opened.device), (account, device.public()));
        let named = |device: Vec<u8>| {
            let sealed = pb::Sealed {
                device,
                ..sealed.clone()
            };
            verify_sealed(&sealed.encode_to_vec()).map(|_| ())
        };
        assert_eq!(named(account.to_vec()), Err(EncryptionError::BadMessage));
        assert_eq!(named(Vec::new()), Err(EncryptionError::Malformed));
    }
}
