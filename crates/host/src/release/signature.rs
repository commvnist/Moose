//! Who signed a release. `ssh-keygen -Y sign` writes the signature, and this
//! reads the one form of it that releases have: version 1, an Ed25519 key,
//! SHA-512, and the purpose [`PURPOSE`]. Everything else is refused, also
//! what ssh-keygen itself would take.
//!
//! ```text
//! -----BEGIN SSH SIGNATURE-----
//! base64 of:  SSHSIG  version  key  purpose  ""  sha512  signature
//! -----END SSH SIGNATURE-----
//! ```
//!
//! What is signed is not the file itself but `SSHSIG`, the purpose, `""`,
//! `sha512` and the file's SHA-512. A text in it has its length before it, in
//! four bytes.

use crate::fault::{Done, Fault};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::VerifyingKey;
use sha2::{Digest, Sha512};

/// The lines of the keys a release may be signed with.
const SIGNERS: &str = include_str!("../../../../deploy/release-signers");
/// Who signs, as those lines name it.
const SIGNER: &str = "releases@moose";
/// What the signature is for. The same keys sign other things too.
pub const PURPOSE: &str = "moose-release";

/// The files of a release that hold the signatures of its SHA256SUMS: as many
/// of them as keys are needed. Each has to be there and be good.
pub const FILES: [&str; 2] = ["SHA256SUMS.sig", "SHA256SUMS.sig2"];
/// The line of `deploy/release-signers` that says how many keys have to sign a
/// release, each in a file of its own. For ssh-keygen it is a comment.
const NEEDED: &str = "# Needed: ";

/// A signature's file has some 300 bytes.
pub const LONGEST: usize = 2_000;

const BEGIN: &str = "-----BEGIN SSH SIGNATURE-----\n";
const END: &str = "\n-----END SSH SIGNATURE-----";
const MAGIC: &[u8] = b"SSHSIG";
const KIND: &[u8] = b"ssh-ed25519";
const HASH: &[u8] = b"sha512";

/// Why something isn't taken, for a person.
pub type Why = &'static str;

/// A signature as it was read. Whether it is good isn't known yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signature {
    pub key: [u8; 32],
    pub signature: [u8; 64],
}

/// Takes what is there from the front, and never more than that.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, many: usize) -> Result<&'a [u8], Why> {
        let (front, rest) = self.0.split_at_checked(many).ok_or("it is cut short")?;
        self.0 = rest;
        Ok(front)
    }
    fn number(&mut self) -> Result<u32, Why> {
        let four = self.bytes(4)?;
        Ok(four.iter().fold(0, |all, byte| all << 8 | u32::from(*byte)))
    }
    /// A text, by the length before it.
    fn text(&mut self) -> Result<&'a [u8], Why> {
        let long = usize::try_from(self.number()?).map_err(|_| "it is cut short")?;
        self.bytes(long)
    }
    /// A text that can be only this one.
    fn only(&mut self, text: &[u8], why: Why) -> Result<(), Why> {
        if self.text()? == text {
            Ok(())
        } else {
            Err(why)
        }
    }
    /// A text of exactly so many bytes.
    fn exactly<const N: usize>(&mut self, why: Why) -> Result<[u8; N], Why> {
        self.text()?.try_into().map_err(|_| why)
    }
    fn end(self) -> Result<(), Why> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err("something follows it")
        }
    }
}

fn read_key(data: &[u8]) -> Result<[u8; 32], Why> {
    let mut key = Reader(data);
    key.only(KIND, "its key is of another kind than Ed25519")?;
    let bytes = key.exactly("its key has the wrong length")?;
    key.end()?;
    Ok(bytes)
}

/// Reads a signature's file.
pub fn read(file: &[u8]) -> Result<Signature, Why> {
    if file.len() > LONGEST {
        return Err("it is too long");
    }
    let text = std::str::from_utf8(file).map_err(|_| "it isn't text")?;
    let inside = text
        .strip_prefix(BEGIN)
        .and_then(|text| text.strip_suffix('\n').unwrap_or(text).strip_suffix(END))
        .ok_or("it isn't an SSH signature")?;
    let data = STANDARD
        .decode(inside.replace('\n', ""))
        .map_err(|_| "it isn't whole")?;
    read_data(&data)
}

/// Reads what is in the file, without the lines around it.
pub fn read_data(data: &[u8]) -> Result<Signature, Why> {
    let mut all = Reader(data);
    if all.bytes(MAGIC.len())? != MAGIC {
        return Err("it isn't an SSH signature");
    }
    if all.number()? != 1 {
        return Err("it is of another version than 1");
    }
    let key = read_key(all.text()?)?;
    all.only(
        PURPOSE.as_bytes(),
        "it was made for another purpose than a release",
    )?;
    all.only(b"", "it holds something unknown")?;
    all.only(HASH, "it is over another sum than SHA-512")?;
    let mut inner = Reader(all.text()?);
    all.end()?;
    inner.only(KIND, "it is of another kind than Ed25519")?;
    let signature = inner.exactly("it has the wrong length")?;
    inner.end()?;
    Ok(Signature { key, signature })
}

fn push(out: &mut Vec<u8>, text: &[u8]) {
    out.extend_from_slice(&(text.len() as u32).to_be_bytes());
    out.extend_from_slice(text);
}

/// What `ssh-keygen` signs in place of `message`.
pub(super) fn signed(message: &[u8]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    push(&mut out, PURPOSE.as_bytes());
    push(&mut out, b"");
    push(&mut out, HASH);
    push(&mut out, &Sha512::digest(message));
    out
}

/// What [`read_data`] reads again.
pub fn write_data(signature: &Signature) -> Vec<u8> {
    let (mut key, mut inner) = (Vec::new(), Vec::new());
    push(&mut key, KIND);
    push(&mut key, &signature.key);
    push(&mut inner, KIND);
    push(&mut inner, &signature.signature);
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&1_u32.to_be_bytes());
    push(&mut out, &key);
    push(&mut out, PURPOSE.as_bytes());
    push(&mut out, b"");
    push(&mut out, HASH);
    push(&mut out, &inner);
    out
}

/// The keys that are trusted, none of them twice.
#[derive(Clone, Debug)]
pub struct Keys(Vec<VerifyingKey>);

impl Keys {
    /// Out of lines as `ssh-keygen` takes them:
    /// `releases@moose namespaces="git,moose-release" ssh-ed25519 AAAA... who`.
    /// A line that says anything else is a fault, as it may limit its key.
    pub fn read(lines: &str) -> Result<Keys, Why> {
        let mut keys: Vec<VerifyingKey> = Vec::new();
        for line in lines.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut words = line.split(' ');
            let mut word = || words.next().unwrap_or_default();
            if word() != SIGNER {
                return Err("a line of the keys names another signer");
            }
            let purposes = word()
                .strip_prefix("namespaces=\"")
                .and_then(|rest| rest.strip_suffix('"'))
                .ok_or("a line of the keys doesn't say what its key is for")?;
            if word().as_bytes() != KIND {
                return Err("a line of the keys has another kind of key than Ed25519");
            }
            let data = STANDARD
                .decode(word())
                .map_err(|_| "a key isn't whole")
                .and_then(|data| read_key(&data))?;
            let key = VerifyingKey::from_bytes(&data)
                .ok()
                .filter(|key| !key.is_weak())
                .ok_or("a key is none")?;
            if !purposes.split(',').any(|purpose| purpose == PURPOSE) {
                continue;
            }
            if keys.contains(&key) {
                return Err("a key is there twice");
            }
            keys.push(key);
        }
        Ok(Keys(keys))
    }

    #[cfg(test)]
    pub fn of(keys: Vec<VerifyingKey>) -> Keys {
        Keys(keys)
    }
}

/// By how many keys a release has to be signed. Without exactly one line that
/// says so, nothing is trusted.
pub fn needed(lines: &str) -> Result<usize, Why> {
    let mut said = lines.lines().filter_map(|line| line.strip_prefix(NEEDED));
    match (said.next(), said.next()) {
        (Some("1"), None) => Ok(1),
        (Some("2"), None) => Ok(2),
        _ => Err("the lines of the keys don't say how many are needed"),
    }
}

/// Who has to sign a release.
#[derive(Clone, Debug)]
pub struct Trust {
    pub keys: Keys,
    /// Each key counts once.
    pub needed: usize,
}

impl Trust {
    pub fn read(lines: &str) -> Result<Trust, Why> {
        let trust = Trust {
            keys: Keys::read(lines)?,
            needed: needed(lines)?,
        };
        if trust.keys.0.len() < trust.needed {
            return Err("there are fewer keys than are needed");
        }
        Ok(trust)
    }
    /// What this program was built with.
    pub fn built_in() -> Done<Trust> {
        Trust::read(SIGNERS)
            .map_err(|why| Fault::failed(format!("This moose-host can't check a release: {why}")))
    }
    /// The files with the signatures it takes.
    pub fn files(&self) -> &'static [&'static str] {
        &FILES[..self.needed.min(FILES.len())]
    }
}

/// Whether `message` is signed by `needed` of the keys at least. Each of the
/// signatures has to be good, and by a key that is trusted.
pub fn check(
    message: &[u8],
    signatures: &[Vec<u8>],
    keys: &Keys,
    needed: usize,
) -> Result<(), Why> {
    let message = signed(message);
    let mut by: Vec<&VerifyingKey> = Vec::new();
    for file in signatures {
        let read = read(file)?;
        let key = keys
            .0
            .iter()
            .find(|key| *key.as_bytes() == read.key)
            .ok_or("it is by a key that isn't trusted here")?;
        key.verify_strict(
            &message,
            &ed25519_dalek::Signature::from_bytes(&read.signature),
        )
        .map_err(|_| "it doesn't fit what it is beside")?;
        if !by.contains(&key) {
            by.push(key);
        }
    }
    if by.len() < needed.max(1) {
        return Err("too few of the keys signed it");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made by the real ssh-keygen of OpenSSH, with keys thrown away since.
    const SUMS: &[u8] = include_bytes!("kept/SHA256SUMS");
    const GOOD: &[u8] = include_bytes!("kept/SHA256SUMS.sig");
    const OTHER: &[u8] = include_bytes!("kept/by-another-key.sig");

    fn one() -> Keys {
        Keys::read(include_str!("kept/signers")).unwrap()
    }
    fn both() -> Keys {
        Keys::read(include_str!("kept/both-signers")).unwrap()
    }
    fn is_good(message: &[u8], signature: &[u8]) -> Result<(), Why> {
        check(message, &[signature.to_vec()], &one(), 1)
    }
    fn data() -> Vec<u8> {
        let text = std::str::from_utf8(GOOD).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        STANDARD.decode(lines[1..lines.len() - 1].concat()).unwrap()
    }
    fn armoured(data: &[u8]) -> Vec<u8> {
        format!("{BEGIN}{}{END}\n", STANDARD.encode(data)).into_bytes()
    }

    #[test]
    fn a_signature_of_ssh_keygen_is_taken_and_no_other() {
        assert_eq!(is_good(SUMS, GOOD), Ok(()));
        assert_eq!(is_good(SUMS, &GOOD[..GOOD.len() - 1]), Ok(()));
        let others: [(&[u8], &str); 4] = [
            (OTHER, "isn't trusted"),
            (
                include_bytes!("kept/for-another-purpose.sig"),
                "another purpose",
            ),
            (include_bytes!("kept/of-another-kind.sig"), "another kind"),
            (include_bytes!("kept/with-sha256.sig"), "another sum"),
        ];
        for (file, why) in others {
            let said = is_good(SUMS, file).unwrap_err();
            assert!(said.contains(why), "{said}");
        }
        // One byte more, less or other in what is signed.
        assert!(is_good(&SUMS[..SUMS.len() - 1], GOOD).is_err());
        assert!(is_good(&[SUMS, b"\n"].concat(), GOOD).is_err());
        assert!(is_good(b"", GOOD).is_err());
        for at in 0..SUMS.len() {
            let mut changed = SUMS.to_vec();
            changed[at] ^= 1;
            assert!(is_good(&changed, GOOD).is_err(), "byte {at}");
        }
    }

    #[test]
    fn a_signature_changed_cut_or_longer_anywhere_is_refused() {
        let data = data();
        assert_eq!(is_good(SUMS, &armoured(&data)), Ok(()));
        assert_eq!(write_data(&read_data(&data).unwrap()), data);
        for at in 0..data.len() {
            for bit in 0..8 {
                let mut changed = data.clone();
                changed[at] ^= 1 << bit;
                assert!(is_good(SUMS, &armoured(&changed)).is_err(), "byte {at}");
            }
            assert!(read_data(&data[..at]).is_err(), "cut at {at}");
            // A byte more in the middle, which no length counts.
            let more = [&data[..at], b"\0", &data[at..]].concat();
            assert!(is_good(SUMS, &armoured(&more)).is_err(), "more at {at}");
        }
        assert!(read_data(&[&data[..], b"\0"].concat()).is_err());
        for at in 0..GOOD.len() - 1 {
            assert!(read(&GOOD[..at]).is_err(), "cut at {at}");
        }
    }

    /// The fields one by one, each with lengths that fit.
    #[test]
    fn a_signature_with_other_fields_is_refused() {
        let good = read(GOOD).unwrap();
        let written = |version: u32, fields: &[&[u8]]| {
            let mut out = [MAGIC, &version.to_be_bytes()].concat();
            fields.iter().for_each(|field| push(&mut out, field));
            out
        };
        let pair = |kind: &[u8], bytes: &[u8]| {
            let mut out = Vec::new();
            push(&mut out, kind);
            push(&mut out, bytes);
            out
        };
        let (key, inner) = (pair(KIND, &good.key), pair(KIND, &good.signature));
        let purpose = PURPOSE.as_bytes();
        assert!(read_data(&written(1, &[&key, purpose, b"", HASH, &inner])).is_ok());
        let long = [&inner[..], b"\0"].concat();
        let keys = [
            pair(b"ssh-rsa", &good.key),
            pair(KIND, &good.key[1..]),
            [&key[..], b"\0"].concat(),
        ];
        let others: [(u32, [&[u8]; 5]); 14] = [
            (0, [&key[..], purpose, b"", HASH, &inner]),
            (2, [&key, purpose, b"", HASH, &inner]),
            (1, [&keys[0], purpose, b"", HASH, &inner]),
            (1, [&keys[1], purpose, b"", HASH, &inner]),
            (1, [&keys[2], purpose, b"", HASH, &inner]),
            (1, [&key, b"", b"", HASH, &inner]),
            (1, [&key, b"moose-release\0", b"", HASH, &inner]),
            (1, [&key, b"Moose-release", b"", HASH, &inner]),
            (1, [&key, purpose, b"x", HASH, &inner]),
            (1, [&key, purpose, b"", b"SHA512", &inner]),
            (1, [&key, purpose, b"", b"", &inner]),
            (1, [&key, purpose, b"", HASH, &long]),
            (1, [&key, purpose, b"", HASH, &good.signature]),
            (1, [&key, purpose, b"", HASH, b""]),
        ];
        for (version, fields) in others {
            assert!(read_data(&written(version, &fields)).is_err(), "{fields:?}");
        }
        // A length that reaches over the end, also over the end of a number.
        for long in [u32::MAX, 1 << 31, 10_000] {
            let data = [MAGIC, &1_u32.to_be_bytes(), &long.to_be_bytes(), &key].concat();
            assert!(read_data(&data).is_err());
        }
    }

    #[test]
    fn the_lines_around_a_signature_are_exact() {
        let text = std::str::from_utf8(GOOD).unwrap();
        for wrong in [
            String::new(),
            "\n".into(),
            format!("\n{text}"),
            format!(" {text}"),
            format!("{text}\n"),
            format!("{text}{text}"),
            text.replace('\n', "\r\n"),
            text.replace("SSH SIGNATURE", "SSH  SIGNATURE"),
            text.replace("BEGIN", "begin"),
            text.replacen("U1NI", "U1NI ", 1),
            text.replacen("U1NI", "U1N", 1),
            text.replacen("U1NI", "U1N=", 1),
            text.replacen("U1NI", "U1N-", 1),
            format!("{BEGIN}{END}"),
            format!("{}{}", BEGIN.trim_end(), END.trim_start()),
            format!("{BEGIN}{}{END}", "A".repeat(LONGEST)),
        ] {
            assert!(read(wrong.as_bytes()).is_err(), "{wrong:?}");
        }
        assert!(read(&[0xff; 100]).is_err());
    }

    #[test]
    fn two_keys_are_two_and_one_twice_is_one() {
        let (good, other) = (GOOD.to_vec(), OTHER.to_vec());
        let signed = |files: &[&Vec<u8>], needed| {
            let files: Vec<Vec<u8>> = files.iter().map(|file| file.to_vec()).collect();
            check(SUMS, &files, &both(), needed)
        };
        assert_eq!(signed(&[&good, &other], 2), Ok(()));
        assert!(signed(&[&good, &good], 2).is_err());
        assert!(signed(&[&good], 2).is_err());
        assert!(signed(&[], 1).is_err());
        assert!(signed(&[], 0).is_err());
        assert_eq!(signed(&[&other], 1), Ok(()));
        // One bad one isn't made good by another.
        assert!(signed(&[&good, &b"nothing".to_vec()], 1).is_err());
    }

    #[test]
    fn the_keys_of_this_program_are_read_and_other_lines_are_not() {
        let built_in = Trust::built_in().unwrap();
        assert!(built_in.keys.0.len() >= built_in.needed && built_in.needed > 0);
        assert_eq!(built_in.files().len(), built_in.needed);
        // No release is trusted for a key of these tests.
        assert!(check(SUMS, &[GOOD.to_vec()], &built_in.keys, 1).is_err());
        let line = include_str!("kept/signers").lines().last().unwrap();
        let read = |line: &str| Keys::read(line).map(|keys| keys.0.len());
        assert_eq!(read(line), Ok(1));
        // A key for something else only isn't one for releases.
        assert_eq!(read(&line.replace("git,moose-release", "git")), Ok(0));
        for wrong in [
            line.replace("releases@moose", "*"),
            line.replace("releases@moose", "me@example.org"),
            line.replace("namespaces=\"git,moose-release\" ", ""),
            line.replace("namespaces=", "valid-before=\"2020\",namespaces="),
            line.replace("\" ssh-", "\",cert-authority ssh-"),
            line.replace("ssh-ed25519", "ssh-rsa"),
            line.replace("AAAAC3", "AAAAC"),
            format!("{line}\n{line}"),
        ] {
            assert!(read(&wrong).is_err(), "{wrong}");
        }
        // A point that many signatures fit.
        let weak = [&[0, 0, 0, 11][..], KIND, &[0, 0, 0, 32, 1], &[0; 31]].concat();
        let weak = format!(
            "releases@moose namespaces=\"moose-release\" ssh-ed25519 {}",
            STANDARD.encode(weak)
        );
        assert!(read(&weak).is_err());
    }
}
