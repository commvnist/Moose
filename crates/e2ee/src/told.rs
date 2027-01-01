//! Channel keys told to some devices only ([`pb::KeysTold`]). Whoever may have
//! the key of a step may mostly have those after it too, so the steps are a
//! chain: each one's link opens its key and the next link, and each device is
//! given one link, by the device key the log lists. All but a nonce is made of
//! the keys themselves, so whoever holds those can tell whom a message really
//! tells them, and nobody else can.
//!
//! What a device opens and what others count as told to it are the same by one
//! rule: of the boxes under its name the first is the one ([`picks`]), and the
//! links have to be those the keys give ([`Links`]).

use std::collections::{BTreeMap, BTreeSet};

use hkdf::Hkdf;
use moose_proto::v1 as pb;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::encryption::{EpochKey, key_mark};
use moose_crypto::keys::{PublicKey, SigningKey, random_bytes};
use moose_crypto::sealed_box;

const LINK_LABEL: &[u8] = b"moose.v1 told-link";
const KEY_LABEL: &[u8] = b"moose.v1 told-key";
const BY_LABEL: &[u8] = b"moose.v1 told-by";
const TO_LABEL: &[u8] = b"moose.v1 told-to";
const NONCE: usize = 24;
/// How much of a key's mark a told key and a text asked for are known by, each
/// under a nonce of its own.
pub const MARK: usize = 8;
/// What a box is found by among the others: the first bytes of its device's
/// key.
const NAME: usize = 6;
const LINK: usize = 32;
const BOX: usize = NAME + LINK;
/// What a set takes at most by itself, and for each step.
const SET_BYTES: usize = 40;
const STEP_BYTES: usize = 132;

/// A channel's epoch, and one key of it.
pub type Step = (u64, EpochKey);
type Link = Zeroizing<[u8; LINK]>;

/// The most bytes of a message that a set of so many steps for so many devices
/// takes.
pub fn size(steps: usize, devices: usize) -> usize {
    SET_BYTES + steps * STEP_BYTES + devices * BOX
}

/// Whether anything can be sealed to `device`.
pub fn can_be_told(device: &PublicKey) -> bool {
    sealed_box::agreement_key(device).is_some()
}

/// The links of a chain of steps, each made of what it leads to.
struct Links(Vec<Link>);

impl Links {
    fn of(nonce: &[u8], steps: &[Step]) -> Self {
        let mut links: Vec<Link> = Vec::with_capacity(steps.len());
        for step in steps.iter().rev() {
            links.push(Self::before(nonce, step, links.last()));
        }
        links.reverse();
        Self(links)
    }

    fn before(nonce: &[u8], (epoch, key): &Step, next: Option<&Link>) -> Link {
        let mut leads_to = Zeroizing::new(epoch.to_be_bytes().to_vec());
        leads_to.extend_from_slice(key);
        leads_to.extend(next.into_iter().flat_map(|next| next.iter()));
        let mut link = Link::default();
        Hkdf::<Sha256>::new(Some(nonce), &leads_to)
            .expand(LINK_LABEL, link.as_mut())
            .expect("32 bytes is a valid HKDF length");
        link
    }
}

/// `bytes` sealed under `link`, or opened. It serves once, and what comes of
/// another link shows by the links that the keys give.
fn under(link: &Link, bytes: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(vec![0; bytes.len()]);
    Hkdf::<Sha256>::from_prk(link.as_ref())
        .expect("a link is a PRK")
        .expand(KEY_LABEL, &mut out)
        .expect("a key and a link are a valid HKDF length");
    out.iter_mut().zip(bytes).for_each(|(o, b)| *o ^= b);
    out
}

fn secret_of(link: &Link) -> x25519_dalek::StaticSecret {
    let mut secret = Link::default();
    Hkdf::<Sha256>::from_prk(link.as_ref())
        .expect("a link is a PRK")
        .expand(BY_LABEL, secret.as_mut())
        .expect("32 bytes is a valid HKDF length");
    x25519_dalek::StaticSecret::from(*secret)
}

/// `link` sealed to a device or opened by it, which agrees on `shared` with the
/// secret of `by`.
fn for_device(shared: &[u8; 32], by: &[u8; 32], device: &PublicKey, link: &[u8]) -> Link {
    let mut out = Link::default();
    Hkdf::<Sha256>::new(None, shared)
        .expand_multi_info(&[TO_LABEL, by, device.as_bytes()], out.as_mut())
        .expect("32 bytes is a valid HKDF length");
    out.iter_mut().zip(link).for_each(|(o, b)| *o ^= b);
    out
}

fn name(device: &PublicKey) -> [u8; NAME] {
    *device.as_bytes().first_chunk().expect("a key is longer")
}

/// The box that counts for each name: its step, and the sealed link.
fn picks(sealed: &pb::SealedKeys) -> BTreeMap<&[u8], (usize, &[u8])> {
    let mut first = BTreeMap::new();
    for (i, step) in sealed.steps.iter().enumerate() {
        for of in step.to.chunks_exact(BOX) {
            let (name, link) = of.split_at(NAME);
            first.entry(name).or_insert((i, link));
        }
    }
    first
}

/// Seals the keys of `steps` for the devices `to`, each from the step it is
/// given on. Answers for whom: of two whose keys begin alike only the first.
pub fn seal(steps: &[Step], to: &[(PublicKey, usize)]) -> (pb::SealedKeys, BTreeSet<PublicKey>) {
    let nonce: [u8; NONCE] = random_bytes();
    let links = Links::of(&nonce, steps).0;
    let mut sealed = pb::SealedKeys {
        nonce: nonce.to_vec(),
        steps: Vec::with_capacity(steps.len()),
    };
    let mut named = BTreeSet::new();
    let mut told = BTreeSet::new();
    for (i, step) in steps.iter().enumerate() {
        let (secret, mut out) = (secret_of(&links[i]), step_of(&nonce, step, &links[i..]));
        let by = x25519_dalek::PublicKey::from(&secret).to_bytes();
        for (device, _) in to.iter().filter(|(_, from)| *from == i) {
            let Some(key) = sealed_box::agreement_key(device) else {
                continue;
            };
            if named.insert(name(device)) {
                let shared = secret.diffie_hellman(&key.into());
                let link = for_device(shared.as_bytes(), &by, device, links[i].as_ref());
                out.to.extend_from_slice(&name(device));
                out.to.extend_from_slice(link.as_ref());
                told.insert(*device);
            }
        }
        if !out.to.is_empty() {
            out.by = by.to_vec();
        }
        sealed.steps.push(out);
    }
    (sealed, told)
}

/// A step as it is sealed, for nobody yet; `links`: its own and those after it.
fn step_of(nonce: &[u8], (epoch, key): &Step, links: &[Link]) -> pb::SealedStep {
    let mut plain = Zeroizing::new(key.to_vec());
    plain.extend(links.get(1).into_iter().flat_map(|next| next.iter()));
    pb::SealedStep {
        epoch: *epoch,
        mark: key_mark(key, nonce)[..MARK].to_vec(),
        key: under(&links[0], &plain).to_vec(),
        ..Default::default()
    }
}

/// Whether `mark` is what a sealed set, or a request, says of `key` with this
/// `nonce`.
pub fn is_mark_of(mark: &[u8], key: &EpochKey, nonce: &[u8]) -> bool {
    key_mark(key, nonce)[..MARK] == *mark
}

/// The keys at the end of `sealed` that `held` knows, given a step's epoch, the
/// nonce and the mark, and which of them each device `among` some opens: those
/// from the one named on.
pub fn told<'a>(
    sealed: &pb::SealedKeys,
    held: impl Fn(u64, &[u8], &[u8]) -> Option<EpochKey>,
    among: impl IntoIterator<Item = &'a PublicKey>,
) -> (Vec<Step>, BTreeMap<PublicKey, usize>) {
    let mut known: Vec<(Step, Link)> = Vec::new();
    for step in sealed.steps.iter().rev() {
        let Some(key) = held(step.epoch, &sealed.nonce, &step.mark) else {
            break;
        };
        let next = known.last().map(|(_, link)| link.clone());
        let link = Links::before(&sealed.nonce, &(step.epoch, key), next.as_ref());
        let links: Vec<Link> = [link].into_iter().chain(next).collect();
        if step_of(&sealed.nonce, &(step.epoch, key), &links).key != step.key {
            break;
        }
        known.push(((step.epoch, key), links[0].clone()));
    }
    known.reverse();
    let first = sealed.steps.len() - known.len();
    let mut secrets = BTreeMap::new();
    let picks = picks(sealed);
    let mut opens = BTreeMap::new();
    for device in among {
        let named = name(device);
        let Some((i, link)) = picks.get(named.as_slice()) else {
            continue;
        };
        let (Some(at), Some(key)) = (i.checked_sub(first), sealed_box::agreement_key(device))
        else {
            continue;
        };
        let (secret, by) = secrets.entry(at).or_insert_with(|| {
            let secret = secret_of(&known[at].1);
            let by = x25519_dalek::PublicKey::from(&secret).to_bytes();
            (secret, by)
        });
        if sealed.steps[*i].by != *by {
            continue;
        }
        let shared = secret.diffie_hellman(&key.into());
        if *for_device(shared.as_bytes(), by, device, link) == *known[at].1 {
            opens.insert(*device, at);
        }
    }
    (known.into_iter().map(|(step, _)| step).collect(), opens)
}

/// The keys in `sealed` that `device` is told.
pub fn open(device: &SigningKey, sealed: &pb::SealedKeys) -> Option<Vec<Step>> {
    let me = device.public();
    let (at, link) = *picks(sealed).get(name(&me).as_slice())?;
    let by: [u8; 32] = sealed.steps[at].by.as_slice().try_into().ok()?;
    let shared = sealed_box::agree_bytes(device, &by);
    let mut link = Some(for_device(&shared, &by, &me, link));
    let (mut steps, mut links) = (Vec::new(), Vec::new());
    for step in &sealed.steps[at..] {
        let this = link.take()?;
        if step.key.len() > 2 * LINK {
            return None;
        }
        let plain = under(&this, &step.key);
        let (key, next) = plain.split_first_chunk::<LINK>()?;
        steps.push((step.epoch, *key));
        links.push(this);
        link = next.try_into().ok().map(Zeroizing::new);
    }
    let right = Links::of(&sealed.nonce, &steps).0;
    let ends = sealed.steps.last()?.key.len() == LINK;
    (ends && right == links).then_some(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_crypto::chance::OsRng;
    use moose_proto::Message as _;
    use rand_core::RngCore;

    fn steps(n: u64) -> Vec<Step> {
        (0..n).map(|e| (e, [e as u8 + 1; 32])).collect()
    }

    fn below(n: usize) -> usize {
        OsRng.next_u32() as usize % n
    }

    /// Whoever holds the keys of `known`.
    fn holding(known: Vec<Step>) -> impl Fn(u64, &[u8], &[u8]) -> Option<EpochKey> {
        move |epoch, nonce, mark| {
            let of = |(e, key): &&Step| *e == epoch && is_mark_of(mark, key, nonce);
            known.iter().find(of).map(|(_, key)| *key)
        }
    }

    #[test]
    fn each_device_opens_the_keys_from_its_step_on_and_no_other_does() {
        let devices: Vec<SigningKey> = (0..4).map(|_| SigningKey::generate()).collect();
        let public: Vec<PublicKey> = devices.iter().map(SigningKey::public).collect();
        let to = [(public[0], 0), (public[1], 2), (public[2], 2)];
        let (sealed, told_to) = seal(&steps(3), &to);
        assert_eq!(told_to, public[..3].iter().copied().collect());
        assert_eq!(open(&devices[0], &sealed), Some(steps(3)));
        assert_eq!(open(&devices[1], &sealed), Some(steps(3)[2..].to_vec()));
        assert_eq!(open(&devices[3], &sealed), None);
        // Nor by a box that says it is theirs.
        let mut stolen = sealed.clone();
        stolen.steps[0].to[..NAME].copy_from_slice(&name(&public[3]));
        assert_eq!(open(&devices[3], &stolen), None);
        assert_eq!(open(&devices[0], &stolen), None);
        assert_eq!(open(&devices[0], &pb::SealedKeys::default()), None);
        // Whoever holds them all sees that, and whoever holds the last alone
        // sees it of those who are given no more.
        let (known, opens) = told(&sealed, holding(steps(3)), &public);
        assert_eq!(known, steps(3));
        assert_eq!(opens, to.into());
        let (known, opens) = told(&sealed, holding(steps(3)[2..].to_vec()), &public);
        assert_eq!(known, steps(3)[2..]);
        assert_eq!(opens, [(public[1], 0), (public[2], 0)].into());
        let (known, opens) = told(&sealed, holding(steps(2)), &public);
        assert_eq!((known, opens), (vec![], BTreeMap::new()));
    }

    /// Whatever somebody dishonest does to a set of keys that others hold.
    #[test]
    fn whoever_counts_as_told_opens_the_keys() {
        let devices: Vec<SigningKey> = (0..5).map(|_| SigningKey::generate()).collect();
        let public: Vec<PublicKey> = devices.iter().map(SigningKey::public).collect();
        let (mut counted, mut not) = (0, 0);
        for _ in 0..3_000 {
            let n = 1 + below(4);
            let all = steps(n as u64);
            let some = |_| (public[below(5)], below(n));
            let to: Vec<_> = (0..1 + below(6)).map(some).collect();
            let (mut sealed, _) = seal(&all, &to);
            let (another, _) = seal(&steps(n as u64), &to);
            for _ in 0..below(4) {
                let (i, j) = (below(sealed.steps.len()), below(another.steps.len()));
                let boxes = sealed.steps[i].to.len() / BOX;
                match below(9) {
                    // Boxes before the right one, broken or of another's.
                    0 => {
                        let mut made_up = name(&public[below(5)]).to_vec();
                        made_up.extend(random_bytes::<LINK>());
                        let at = BOX * below(boxes + 1);
                        sealed.steps[i].to.splice(at..at, made_up);
                    }
                    1 if boxes > 0 => {
                        let from = BOX * below(boxes);
                        let mut copied = sealed.steps[i].to[from..from + BOX].to_vec();
                        copied[..NAME].copy_from_slice(&name(&public[below(5)]));
                        let k = below(sealed.steps.len());
                        sealed.steps[k].to.splice(..0, copied);
                    }
                    2 if boxes > 0 => {
                        let at = below(sealed.steps[i].to.len());
                        sealed.steps[i].to[at] ^= 1;
                    }
                    3 => sealed.steps[i].to.extend(&another.steps[j].to),
                    4 => sealed.steps[i] = another.steps[j].clone(),
                    5 => sealed.steps[i].by = another.steps[j].by.clone(),
                    6 => {
                        let at = below(sealed.steps[i].key.len());
                        sealed.steps[i].key[at] ^= 1;
                    }
                    7 => _ = sealed.steps[i].to.pop(),
                    _ => sealed.steps.swap(0, i),
                }
            }
            let (known, opens) = told(&sealed, holding(all), &public);
            for device in &devices {
                let opened = open(device, &sealed);
                match opens.get(&device.public()) {
                    Some(from) => {
                        assert_eq!(opened.as_deref(), Some(&known[*from..]));
                        counted += 1;
                    }
                    None => not += 1,
                }
            }
        }
        assert!(counted > 1_000 && not > 1_000, "{counted} and {not}");
    }

    #[test]
    fn a_set_takes_no_more_than_is_said() {
        let some: Vec<(PublicKey, usize)> = (0..70)
            .map(|n| (SigningKey::generate().public(), n % 64))
            .collect();
        let mut long = steps(64);
        long.iter_mut().for_each(|(epoch, _)| *epoch += 1 << 40);
        let (sealed, _) = seal(&long, &some);
        let told = pb::KeysTold {
            sealed: vec![sealed],
            ..Default::default()
        };
        let took = told.encoded_len();
        assert!(
            took <= size(64, 70) && took > size(64, 70) * 8 / 10,
            "{took}"
        );
    }
}
