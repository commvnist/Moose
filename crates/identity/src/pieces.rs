//! The vault as its server keeps it: pieces of one size under random names.
//!
//! The server sees how many pieces there are and when they change, and not
//! which items they hold or how long those are. An item is cut into as many
//! pieces as it needs. Each says, sealed, which item it is a part of, which
//! part, of how many, and the item's counter and hash; the piece's name is
//! bound into the seal. So one that is swapped for another, or is from
//! another vault, doesn't open, and an item with a part missing, or with
//! parts of two copies, isn't put together.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::account::{self, VaultKey};

/// A piece's random name.
pub const NAME: usize = 16;
pub type Name = [u8; NAME];
/// What a piece holds before it is sealed, zeros at its end included.
const PLAIN: usize = 16 * 1024;
/// What every piece takes up sealed.
pub const SEALED: usize = account::NONCE + PLAIN + 16;
/// The most pieces a vault has: 4 MiB before they are sealed.
pub const MOST: usize = 256;
/// The longest name of an item.
pub const LONGEST_ITEM: usize = 128;

const LABEL: &[u8] = b"moose.v1 vault-piece";
const FORM: u8 = 1;
/// Form, length of the item's name, part, parts, counter, hash and length.
const HEAD: usize = 1 + 1 + 2 + 2 + 8 + 32 + 2;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PieceError {
    #[error("a vault item's name has 1 to {LONGEST_ITEM} bytes")]
    ItemName,
    #[error("the vault is full")]
    Full,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub name: Name,
    pub sealed: Vec<u8>,
}

/// An item as the pieces of a vault hold it.
pub struct Item {
    pub item: String,
    pub counter: u64,
    /// `None`: a part of it is missing.
    pub bytes: Option<Zeroizing<Vec<u8>>>,
    /// The names of all pieces that are its own, which a new copy replaces.
    pub pieces: Vec<Name>,
}

pub struct Opened {
    /// By name.
    pub items: Vec<Item>,
    /// The pieces that this key doesn't open.
    pub unopened: Vec<Name>,
}

/// Cuts `item`'s `bytes` into pieces sealed under `key`, each under a new
/// random name. `counter` is the item's own, which rises with each copy.
pub fn seal(
    key: &VaultKey,
    item: &str,
    counter: u64,
    bytes: &[u8],
) -> Result<Vec<Piece>, PieceError> {
    if item.is_empty() || item.len() > LONGEST_ITEM {
        return Err(PieceError::ItemName);
    }
    let room = PLAIN - HEAD - item.len();
    let parts = bytes.len().div_ceil(room).max(1);
    if parts > MOST {
        return Err(PieceError::Full);
    }
    let hash = Sha256::digest(bytes);
    let sealed = (0..parts).map(|part| {
        let held = &bytes[part * room..bytes.len().min((part + 1) * room)];
        let mut plain = Zeroizing::new(Vec::with_capacity(PLAIN));
        plain.extend([FORM, item.len() as u8]);
        plain.extend((part as u16).to_le_bytes());
        plain.extend((parts as u16).to_le_bytes());
        plain.extend(counter.to_le_bytes());
        plain.extend(hash);
        plain.extend((held.len() as u16).to_le_bytes());
        plain.extend(item.as_bytes());
        plain.extend(held);
        plain.resize(PLAIN, 0);
        let mut name = [0; NAME];
        rand_core::RngCore::fill_bytes(&mut moose_crypto::chance::OsRng, &mut name);
        let sealed = account::seal(key.as_bytes(), &bound(&name), &plain);
        Piece { name, sealed }
    });
    Ok(sealed.collect())
}

/// Opens `pieces` and puts their items together. Of an item with more than
/// one whole copy, the one with the highest counter counts.
pub fn open<'a>(key: &VaultKey, pieces: impl IntoIterator<Item = (&'a Name, &'a [u8])>) -> Opened {
    let mut unopened = Vec::new();
    // By item, then by copy: its counter, its hash and how many parts it has.
    let mut found: BTreeMap<String, Found> = BTreeMap::new();
    for (name, sealed) in pieces {
        let plain = (sealed.len() == SEALED)
            .then(|| account::open(key.as_bytes(), &bound(name), sealed).ok())
            .flatten();
        let Some(part) = plain.as_ref().and_then(|plain| read(plain.as_slice())) else {
            unopened.push(*name);
            continue;
        };
        let item = found.entry(part.item.to_owned()).or_default();
        item.pieces.push(*name);
        item.copies
            .entry((part.counter, part.hash, part.parts))
            .or_default()
            .insert(part.part, Zeroizing::new(part.bytes.to_vec()));
    }
    let items = found.into_iter().map(|(item, Found { copies, pieces })| {
        let newest = copies.keys().next_back().map_or(0, |copy| copy.0);
        let whole = copies.into_iter().rev().find_map(|(copy, parts)| {
            let (counter, hash, count) = copy;
            if parts.len() != usize::from(count) {
                return None;
            }
            let mut bytes = Zeroizing::new(Vec::with_capacity(parts.len() * PLAIN));
            parts.values().for_each(|part| bytes.extend(part.iter()));
            (Sha256::digest(bytes.as_slice()).as_slice() == hash).then_some((counter, bytes))
        });
        let (counter, bytes) = whole.map_or((newest, None), |(n, bytes)| (n, Some(bytes)));
        Item {
            item,
            counter,
            bytes,
            pieces,
        }
    });
    Opened {
        items: items.collect(),
        unopened,
    }
}

/// A copy: the item's counter and hash, and the number of its parts.
type CopyId = (u64, [u8; 32], u16);

#[derive(Default)]
struct Found {
    copies: BTreeMap<CopyId, BTreeMap<u16, Zeroizing<Vec<u8>>>>,
    pieces: Vec<Name>,
}

struct Part<'a> {
    item: &'a str,
    part: u16,
    parts: u16,
    counter: u64,
    hash: [u8; 32],
    bytes: &'a [u8],
}

fn bound(name: &Name) -> Vec<u8> {
    [LABEL, name].concat()
}

/// What an opened piece says; `None` for one that [`seal`] never makes.
fn read(plain: &[u8]) -> Option<Part<'_>> {
    let (head, rest) = plain.split_at_checked(HEAD)?;
    let number = |at: usize| u16::from_le_bytes([head[at], head[at + 1]]);
    let (part, parts) = (number(2), number(4));
    let (item, rest) = rest.split_at_checked(usize::from(head[1]))?;
    let (bytes, zeros) = rest.split_at_checked(usize::from(number(HEAD - 2)))?;
    let sound = plain.len() == PLAIN
        && head[0] == FORM
        && (1..=LONGEST_ITEM).contains(&item.len())
        && part < parts
        && usize::from(parts) <= MOST
        && zeros.iter().all(|&byte| byte == 0);
    sound.then_some(Part {
        item: std::str::from_utf8(item).ok()?,
        part,
        parts,
        counter: u64::from_le_bytes(head[6..14].try_into().ok()?),
        hash: head[14..46].try_into().ok()?,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(key: &VaultKey, pieces: &[Piece]) -> Opened {
        open(key, pieces.iter().map(|p| (&p.name, p.sealed.as_slice())))
    }

    /// Each item's name, counter and content.
    fn held(opened: &Opened) -> Vec<(&str, u64, Option<&[u8]>)> {
        opened
            .items
            .iter()
            .map(|i| {
                (
                    i.item.as_str(),
                    i.counter,
                    i.bytes.as_deref().map(|b| &b[..]),
                )
            })
            .collect()
    }

    #[test]
    fn pieces_hold_items_of_every_length_and_are_all_of_one_size() {
        let key = VaultKey::generate();
        let room = PLAIN - HEAD - "friends".len();
        for (length, count) in [
            (0, 1),
            (1, 1),
            (room - 1, 1),
            (room, 1),
            (room + 1, 2),
            (3 * room, 3),
            (room * MOST, MOST),
        ] {
            let bytes: Vec<u8> = (0..length).map(|i| (i % 251) as u8).collect();
            let mut pieces = seal(&key, "friends", 7, &bytes).unwrap();
            assert_eq!(pieces.len(), count, "{length}");
            assert!(pieces.iter().all(|p| p.sealed.len() == SEALED), "{length}");
            // In whatever order they come.
            pieces.reverse();
            let opened = opened(&key, &pieces);
            assert_eq!(held(&opened), [("friends", 7, Some(&bytes[..]))]);
            assert_eq!(opened.items[0].pieces.len(), count);
            assert!(opened.unopened.is_empty());
        }
        let much = vec![0; room * MOST + 1];
        assert_eq!(seal(&key, "friends", 1, &much), Err(PieceError::Full));
        for name in ["", &"x".repeat(LONGEST_ITEM + 1)] {
            assert_eq!(seal(&key, name, 1, b""), Err(PieceError::ItemName));
        }
    }

    #[test]
    fn pieces_of_the_same_item_share_neither_name_nor_bytes() {
        let key = VaultKey::generate();
        let [one, other] = [0, 1].map(|_| seal(&key, "friends", 7, b"[]").unwrap().remove(0));
        assert_ne!(one.name, other.name);
        let same = one.sealed.iter().zip(&other.sealed);
        // About one in 256 is the same by chance.
        assert!(same.filter(|(a, b)| a == b).count() < SEALED / 50);
    }

    #[test]
    fn pieces_swapped_changed_cut_or_of_another_vault_do_not_open() {
        let (key, another) = (VaultKey::generate(), VaultKey::generate());
        let friends = seal(&key, "friends", 1, b"[1]").unwrap().remove(0);
        let blocked = seal(&key, "blocked", 1, b"[2]").unwrap().remove(0);
        let others = seal(&another, "friends", 1, b"[3]").unwrap().remove(0);
        let mut changed = friends.clone();
        changed.sealed[100] ^= 1;
        let mut cut = friends.clone();
        cut.sealed.pop();
        let swapped = Piece {
            name: friends.name,
            sealed: blocked.sealed.clone(),
        };
        for piece in [changed, cut, swapped, others] {
            let opened = opened(&key, std::slice::from_ref(&piece));
            assert!(opened.items.is_empty());
            assert_eq!(opened.unopened, [piece.name]);
        }
    }

    #[test]
    fn pieces_missing_or_of_two_copies_make_no_item() {
        let key = VaultKey::generate();
        let long = |byte: u8| vec![byte; 2 * PLAIN];
        let old = seal(&key, "friends", 4, &long(1)).unwrap();
        let new = seal(&key, "friends", 5, &long(2)).unwrap();
        let twin = seal(&key, "friends", 5, &long(3)).unwrap();
        for missing in 0..3 {
            let mut some = new.clone();
            some.remove(missing);
            assert_eq!(held(&opened(&key, &some)), [("friends", 5, None)]);
            // One of an older copy, or of another with the same counter,
            // doesn't stand in for it.
            for copy in [&old, &twin] {
                some.push(copy[missing].clone());
                let opened = opened(&key, &some);
                assert_eq!(held(&opened), [("friends", 5, None)]);
                assert_eq!(opened.items[0].pieces.len(), 3);
                some.pop();
            }
        }
        // Where both copies are there the newer one counts, and a part of a
        // newer one doesn't hide the older.
        let both = [old.clone(), new.clone()].concat();
        let found = opened(&key, &both);
        assert_eq!(held(&found), [("friends", 5, Some(&long(2)[..]))]);
        assert_eq!(found.items[0].pieces.len(), 6);
        let part = [old, new[..1].to_vec()].concat();
        assert_eq!(
            held(&opened(&key, &part)),
            [("friends", 4, Some(&long(1)[..]))]
        );
    }

    #[test]
    fn pieces_that_seal_never_makes_are_refused() {
        type Change<'a> = &'a dyn Fn(&mut Vec<u8>);
        let plain = |change: Change| {
            let mut plain = vec![0; PLAIN];
            plain[0] = FORM;
            plain[1] = 1;
            plain[4] = 1;
            plain[HEAD] = b'a';
            change(&mut plain);
            read(&plain).is_some()
        };
        assert!(plain(&|_| ()));
        let wrong: [(&str, Change); 8] = [
            ("another form", &|p| p[0] = 2),
            ("no name", &|p| (p[1], p[HEAD]) = (0, 0)),
            ("a name too long", &|p| p[1] = 129),
            ("a part past the last", &|p| p[2] = 1),
            ("too many parts", &|p| p[5] = 2),
            ("more than there is", &|p| {
                (p[HEAD - 2], p[HEAD - 1]) = (255, 255)
            }),
            ("no zeros at its end", &|p| p[PLAIN - 1] = 1),
            ("another size", &|p| {
                p.pop();
            }),
        ];
        for (what, change) in wrong {
            assert!(!plain(change), "{what}");
        }
    }
}
