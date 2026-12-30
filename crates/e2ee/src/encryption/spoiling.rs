//! For tests: what a member's changed app can do to a group's keys.

use openmls::prelude::tls_codec::SecretVLBytes;
use openmls_traits::OpenMlsProvider;
use openmls_traits::crypto::OpenMlsCrypto;
use openmls_traits::types::{
    AeadType, CryptoError, ExporterSecret, HashType, HpkeCiphertext, HpkeConfig, HpkeKeyPair,
    KemOutput,
};

use super::*;

/// The crypto of a changed app: of the key pairs it makes, those counted by
/// `spoils` get the public key `with`.
pub(super) struct Spoiling<'a> {
    pub(super) honest: &'a <Provider as OpenMlsProvider>::CryptoProvider,
    pub(super) made: std::sync::atomic::AtomicUsize,
    pub(super) spoils: std::ops::Range<usize>,
    pub(super) with: Vec<u8>,
    /// Its welcomes lack the secrets of the keys above whoever they add.
    pub(super) withholds: bool,
    /// But for those sealed to these keys.
    pub(super) spares: Vec<Vec<u8>>,
    /// What it seals to the first of these keys goes to the second.
    pub(super) misdirects: Option<(Vec<u8>, Vec<u8>)>,
}

impl<'a> Spoiling<'a> {
    pub(super) fn of(device: &'a Device) -> Self {
        Self {
            honest: device.provider.crypto(),
            made: Default::default(),
            spoils: 0..0,
            with: vec![],
            withholds: false,
            spares: vec![],
            misdirects: None,
        }
    }
}

thread_local! {
    /// How long ago (seconds) the packages that devices make on this thread
    /// say they were made.
    pub static PACKAGES_MADE_AGO: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub(super) fn earlier() -> Option<Lifetime> {
    let ago = PACKAGES_MADE_AGO.get();
    let usual = Lifetime::default();
    let dates = Lifetime::init(usual.not_before() - ago, usual.not_after() - ago);
    (ago > 0).then_some(dates)
}

/// The key that a welcome for `package` is sealed to.
pub(super) fn init_key(package: &[u8]) -> Option<Vec<u8>> {
    let package = verify_key_package(&Provider::new().ok()?, package).ok()?;
    Some(package.hpke_init_key().as_slice().to_vec())
}

impl Device {
    /// A last-resort package valid between these times (Unix seconds).
    pub fn key_package_dated(&self, from: u64, until: u64) -> Vec<u8> {
        let bundle = KeyPackage::builder()
            .leaf_node_capabilities(capabilities())
            .key_package_lifetime(Lifetime::init(from, until))
            .mark_as_last_resort()
            .build(
                CIPHERSUITE,
                &self.provider,
                &DeviceSigner(&self.key),
                self.credential(),
            )
            .unwrap();
        let package = MlsMessageOut::from(bundle.key_package().clone());
        package.to_bytes().unwrap()
    }
}

/// RFC 9420's `GroupSecrets` without the optional path secret, which follows
/// the joiner secret: each 32 bytes after its length.
fn without_path_secret(secrets: &[u8]) -> Vec<u8> {
    let (joiner, rest) = secrets.split_at(33);
    let rest = match rest[0] {
        1 => &rest[34..],
        _ => &rest[1..],
    };
    [joiner, &[0], rest].concat()
}

impl OpenMlsCrypto for Spoiling<'_> {
    fn supports(&self, c: Ciphersuite) -> Result<(), CryptoError> {
        self.honest.supports(c)
    }
    fn supported_ciphersuites(&self) -> Vec<Ciphersuite> {
        self.honest.supported_ciphersuites()
    }
    fn hkdf_extract(
        &self,
        h: HashType,
        salt: &[u8],
        ikm: &[u8],
    ) -> Result<SecretVLBytes, CryptoError> {
        self.honest.hkdf_extract(h, salt, ikm)
    }
    fn hmac(&self, h: HashType, key: &[u8], m: &[u8]) -> Result<SecretVLBytes, CryptoError> {
        self.honest.hmac(h, key, m)
    }
    fn hkdf_expand(
        &self,
        h: HashType,
        prk: &[u8],
        info: &[u8],
        len: usize,
    ) -> Result<SecretVLBytes, CryptoError> {
        self.honest.hkdf_expand(h, prk, info, len)
    }
    fn hash(&self, h: HashType, data: &[u8]) -> Result<Vec<u8>, CryptoError> {
        self.honest.hash(h, data)
    }
    fn aead_encrypt(
        &self,
        alg: AeadType,
        key: &[u8],
        data: &[u8],
        nonce: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        self.honest.aead_encrypt(alg, key, data, nonce, aad)
    }
    fn aead_decrypt(
        &self,
        alg: AeadType,
        key: &[u8],
        data: &[u8],
        nonce: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        self.honest.aead_decrypt(alg, key, data, nonce, aad)
    }
    fn signature_key_gen(&self, alg: SignatureScheme) -> Result<(Vec<u8>, Vec<u8>), CryptoError> {
        self.honest.signature_key_gen(alg)
    }
    fn verify_signature(
        &self,
        alg: SignatureScheme,
        data: &[u8],
        pk: &[u8],
        signature: &[u8],
    ) -> Result<(), CryptoError> {
        self.honest.verify_signature(alg, data, pk, signature)
    }
    fn sign(&self, alg: SignatureScheme, data: &[u8], key: &[u8]) -> Result<Vec<u8>, CryptoError> {
        self.honest.sign(alg, data, key)
    }
    fn hpke_seal(
        &self,
        config: HpkeConfig,
        to: &[u8],
        info: &[u8],
        aad: &[u8],
        text: &[u8],
    ) -> Result<HpkeCiphertext, CryptoError> {
        let welcomes = info.windows(15).any(|w| w == b"MLS 1.0 Welcome");
        let to = match &self.misdirects {
            Some((from, other)) if from == to => other,
            _ => to,
        };
        if self.withholds && welcomes && !self.spares.iter().any(|key| key == to) {
            let text = without_path_secret(text);
            return self.honest.hpke_seal(config, to, info, aad, &text);
        }
        self.honest.hpke_seal(config, to, info, aad, text)
    }
    fn hpke_open(
        &self,
        config: HpkeConfig,
        input: &HpkeCiphertext,
        sk: &[u8],
        info: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        self.honest.hpke_open(config, input, sk, info, aad)
    }
    fn hpke_setup_sender_and_export(
        &self,
        config: HpkeConfig,
        to: &[u8],
        info: &[u8],
        context: &[u8],
        len: usize,
    ) -> Result<(KemOutput, ExporterSecret), CryptoError> {
        self.honest
            .hpke_setup_sender_and_export(config, to, info, context, len)
    }
    fn hpke_setup_receiver_and_export(
        &self,
        config: HpkeConfig,
        enc: &[u8],
        sk: &[u8],
        info: &[u8],
        context: &[u8],
        len: usize,
    ) -> Result<ExporterSecret, CryptoError> {
        self.honest
            .hpke_setup_receiver_and_export(config, enc, sk, info, context, len)
    }
    fn derive_hpke_keypair(
        &self,
        config: HpkeConfig,
        ikm: &[u8],
    ) -> Result<HpkeKeyPair, CryptoError> {
        let mut pair = self.honest.derive_hpke_keypair(config, ikm)?;
        let n = self.made.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.spoils.contains(&n) {
            pair.public = self.with.clone();
        }
        Ok(pair)
    }
}
