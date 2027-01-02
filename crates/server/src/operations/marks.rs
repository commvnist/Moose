//! Marks: what stands in the database where the server has to find again what
//! somebody wrote or sent, and the database alone isn't to tell who. Each is a
//! hash under one key, `MOOSE_MARKS_KEY`, which moose-host makes and keeps with
//! the settings, so it is in every backup beside the database it belongs to.
//!
//! Marks made under one key are of no use with another: nothing would find them
//! any more. So the database holds a hash of its key, and the server doesn't
//! start with another one ([`MarksKey::belongs`]).

use std::fmt;

use hmac::{Hmac, Mac as _};
use moose_crypto::keys::PublicKey;
use sqlx::PgPool;

use crate::db;
use crate::error::ServerError;

/// The setting in the database that holds the hash of the key.
const CHECK: &str = "marks_key_check";

pub type Mark = [u8; 16];

/// What a mark is for: one person's differ from use to use. The numbers are in
/// what is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    Message = 1,
    File = 2,
    Report = 3,
    Inbox = 4,
    SendId = 5,
}

/// 32 random bytes. Never logged.
#[derive(Clone)]
pub struct MarksKey([u8; 32]);

impl MarksKey {
    /// From 64 characters of `0-9a-f`.
    pub fn parse(text: &str) -> Option<Self> {
        let plain = text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        crate::media::unhex(text).filter(|_| plain).map(Self)
    }

    /// Of `account` in a channel, for [`Use::Message`], [`Use::File`] and
    /// [`Use::Report`].
    pub fn mark(&self, for_use: Use, space: u64, channel: u64, account: &PublicKey) -> Mark {
        let (space, channel) = (space.to_be_bytes(), channel.to_be_bytes());
        self.short(for_use, &[&space, &channel, account.as_bytes()])
    }

    /// Of `sender` in the inbox of `recipient`.
    pub fn inbox(&self, sender: &PublicKey, recipient: &PublicKey) -> Mark {
        self.short(Use::Inbox, &[sender.as_bytes(), recipient.as_bytes()])
    }

    /// Of the id an app gave to what `account` sends in a channel.
    pub fn send_id(&self, account: &PublicKey, channel: u64, send_id: &[u8]) -> Mark {
        let channel = channel.to_be_bytes();
        self.short(Use::SendId, &[account.as_bytes(), &channel, send_id])
    }

    fn short(&self, for_use: Use, parts: &[&[u8]]) -> Mark {
        let mut all = vec![&b"moose.v1 mark"[..]];
        let for_use = [for_use as u8];
        all.push(&for_use);
        all.extend(parts);
        *self.hash(&all).first_chunk().expect("32 bytes")
    }

    /// Each part with its length before it, so that no two lists are hashed
    /// alike.
    fn hash(&self, parts: &[&[u8]]) -> [u8; 32] {
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&self.0).expect("any key length");
        for part in parts {
            mac.update(&(part.len() as u64).to_be_bytes());
            mac.update(part);
        }
        mac.finalize().into_bytes().into()
    }

    /// Refuses a database made with another key. One that has none yet gets
    /// this one.
    pub async fn belongs(&self, pool: &PgPool) -> Result<(), ServerError> {
        let check = self.hash(&[b"moose.v1 marks key check"]);
        if db::settled(pool, CHECK, &check).await? == check {
            return Ok(());
        }
        Err(ServerError::Config(
            "MOOSE_MARKS_KEY isn't the key that this database was made with, and with another one \
             the server couldn't find what anybody wrote. Set it back to what it was: each backup \
             has it in its settings, and `sudo moose restore` puts both back together"
                .into(),
        ))
    }
}

impl fmt::Debug for MarksKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MarksKey(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(n: u8) -> PublicKey {
        moose_crypto::keys::SigningKey::from_seed(&[n; 32]).public()
    }

    #[test]
    fn each_part_changes_a_mark_and_the_same_parts_make_the_same() {
        let (key, other) = (MarksKey([1; 32]), MarksKey([2; 32]));
        let (ann, ben) = (account(1), account(2));
        let all = || {
            vec![
                key.mark(Use::Message, 1, 2, &ann),
                key.mark(Use::File, 1, 2, &ann),
                key.mark(Use::Report, 1, 2, &ann),
                key.mark(Use::Message, 3, 2, &ann),
                key.mark(Use::Message, 1, 3, &ann),
                key.mark(Use::Message, 2, 1, &ann),
                key.mark(Use::Message, 1, 2, &ben),
                other.mark(Use::Message, 1, 2, &ann),
                key.inbox(&ann, &ben),
                key.inbox(&ben, &ann),
                key.inbox(&ann, &ann),
                other.inbox(&ann, &ben),
                key.send_id(&ann, 2, b"one"),
                key.send_id(&ann, 2, b"on"),
                key.send_id(&ann, 3, b"one"),
                key.send_id(&ben, 2, b"one"),
                other.send_id(&ann, 2, b"one"),
            ]
        };
        let marks = all();
        assert_eq!(marks, all());
        let different: std::collections::BTreeSet<_> = marks.iter().collect();
        assert_eq!(different.len(), marks.len());
    }

    #[test]
    fn a_key_is_64_characters_and_never_told() {
        let text = "0123456789abcdef".repeat(4);
        let key = MarksKey::parse(&text).unwrap();
        assert_eq!(crate::media::hex(&key.0), text);
        assert_eq!(format!("{key:?}"), "MarksKey(..)");
        for wrong in [
            "",
            &text[1..],
            &format!("{text}0"),
            &text.to_uppercase(),
            &format!("+1{}", &text[2..]),
        ] {
            assert!(MarksKey::parse(wrong).is_none(), "{wrong}");
        }
    }
}
