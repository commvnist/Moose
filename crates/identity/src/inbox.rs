//! Items for a person's inbox: friend requests, their answers and
//! invitations to conversations.
//!
//! Who sends it is called what, the key that a conversation's names are sealed
//! under and what it is called stand in it sealed to its recipient
//! ([`ForRecipient`]), so the server that keeps it reads none of them.
//!
//! An item names its sender's account and the device that signed it. Nothing in
//! it shows that the device is that account's: the server asks the newest chain
//! it holds before it stores the item, and the recipient's app the newest it
//! knows or is given ([`Item::is_by`]). [`open_item`] checks the signature and
//! the form alone, and not the clock, which the server and app each hold.

use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed, inbox_item};
use zeroize::Zeroizing;

use crate::chain::AccountState;
use crate::secrets::Secrets;
use moose_crypto::keys::{KeyError, PublicKey, Purpose, Signer};
use moose_crypto::sealed_box;

/// Bytes in an item's id.
pub const ID_BYTES: usize = 16;
/// The largest signed item body.
pub const MAX_ITEM_BYTES: usize = 2048;
/// The longest name of a person and of a conversation an item carries, in
/// characters, as in a log.
const MAX_NAME: usize = 32;
const MAX_TITLE: usize = 100;
/// What [`ForRecipient`] is padded to: room for both at their longest, and the
/// key.
const PLAIN: usize = 640;
/// Every item's sealed part has this many bytes, so that none tells what it
/// holds.
pub const SEALED_BYTES: usize = PLAIN + sealed_box::OVERHEAD;
const LABEL: &[u8] = b"moose.v1 inbox-item";
/// The longest invite code an item may carry.
const MAX_INVITE_CODE: usize = 64;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum InboxError {
    #[error("the item is larger than an inbox takes")]
    TooLarge,
    #[error("the item is not a well-formed inbox item")]
    Malformed,
    #[error("the item's signature is not its device's: {0}")]
    Signature(#[from] KeyError),
}

/// What an item asks of its recipient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    FriendRequest,
    FriendAccept,
    /// An invite, for the recipient alone, to a conversation.
    ConversationInvite {
        space: u64,
        root: [u8; 32],
        invite_code: Vec<u8>,
        kind: pb::SpaceKind,
    },
}

/// What an item tells its recipient alone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForRecipient {
    /// What the sender is called; empty where they gave no name.
    pub name: String,
    /// The key that opens the conversation's names and seals the name of who
    /// joins.
    pub names_key: Option<[u8; 32]>,
    /// What the conversation is called; empty where it has no name.
    pub title: String,
}

/// Bound in, so that nobody sends it on as theirs.
fn label(sender: &PublicKey, recipient: &PublicKey) -> Vec<u8> {
    [LABEL, sender.as_bytes(), recipient.as_bytes()].concat()
}

/// As many of its characters as `most`.
fn cut(text: &str, most: usize) -> String {
    text.chars().take(most).collect()
}

impl ForRecipient {
    /// Sealed by `sender` to whoever holds the newest secrets of `recipient`.
    /// Of a longer name the end is left out. None for a bot, which has no
    /// secrets to seal to.
    pub fn seal(&self, sender: &PublicKey, recipient: &AccountState) -> Option<Vec<u8>> {
        let plain = pb::ForRecipient {
            name: cut(&self.name, MAX_NAME),
            names_key: self.names_key.map_or_else(Vec::new, |key| key.to_vec()),
            title: cut(&self.title, MAX_TITLE),
        }
        .encode_length_delimited_to_vec();
        let mut padded = Zeroizing::new(plain);
        padded.resize(PLAIN, 0);
        let to = recipient.secrets()?.seal_key;
        let label = label(sender, recipient.account());
        Some(sealed_box::seal(&label, &to, &padded))
    }

    /// What `item` tells the account of `secrets`. None where it isn't for
    /// them, or says what no honest app does.
    pub fn open(secrets: &Secrets, item: &Item) -> Option<Self> {
        let plain = secrets.open_sealed(&label(&item.sender, &item.recipient), &item.sealed)?;
        let said = pb::ForRecipient::decode_length_delimited(plain.as_slice()).ok()?;
        let fits =
            |text: &str, most| text.chars().count() <= most && !text.chars().any(char::is_control);
        let names_key = match said.names_key.as_slice() {
            [] => None,
            key => Some(key.try_into().ok()?),
        };
        (fits(&said.name, MAX_NAME) && fits(&said.title, MAX_TITLE)).then_some(Self {
            name: said.name,
            names_key,
            title: said.title,
        })
    }
}

/// An item whose signature and fields have been checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: [u8; ID_BYTES],
    /// The sender's account, by what the item says.
    pub sender: PublicKey,
    /// The device that signed the item.
    pub device: PublicKey,
    pub recipient: PublicKey,
    /// Unix seconds, as the sender's clock read.
    pub sent_at: u64,
    pub kind: Kind,
    /// A [`ForRecipient`].
    pub sealed: Vec<u8>,
}

impl Item {
    /// Whether the account in `sender` sent it: it is the one the item names,
    /// and its chain lists the device that signed.
    pub fn is_by(&self, sender: &AccountState) -> bool {
        *sender.account() == self.sender && sender.device(&self.device).is_some()
    }
}

/// Signs an item from `signer`'s account.
pub fn sign_item(
    signer: Signer<'_>,
    id: [u8; ID_BYTES],
    recipient: PublicKey,
    sent_at: u64,
    kind: Kind,
    sealed: Vec<u8>,
) -> Signed {
    let kind = match kind {
        Kind::FriendRequest => inbox_item::Kind::FriendRequest(pb::FriendRequest { sealed }),
        Kind::FriendAccept => inbox_item::Kind::FriendAccept(pb::FriendAccept { sealed }),
        Kind::ConversationInvite {
            space,
            root,
            invite_code,
            kind,
        } => inbox_item::Kind::ConversationInvite(pb::ConversationInvite {
            space,
            root: root.to_vec(),
            invite_code,
            kind: kind.into(),
            sealed,
        }),
    };
    let item = pb::InboxItem {
        id: id.to_vec(),
        recipient: recipient.to_vec(),
        sent_at,
        kind: Some(kind),
        device: signer.device.public().to_vec(),
        sender: signer.account.to_vec(),
    };
    signer.device.sign(Purpose::InboxItem, item.encode_to_vec())
}

/// Checks an item: its size, the signature of the device it names, and each
/// field's form. Anything else (whether that device is the sender's, the clock,
/// whether the recipient is who it should be) is the caller's to judge.
pub fn open_item(signed: &Signed) -> Result<Item, InboxError> {
    if signed.body.len() > MAX_ITEM_BYTES {
        return Err(InboxError::TooLarge);
    }
    let item = pb::InboxItem::decode(signed.body.as_slice()).map_err(|_| InboxError::Malformed)?;
    let sender = PublicKey::from_bytes(&item.sender).map_err(|_| InboxError::Malformed)?;
    let device = PublicKey::from_bytes(&item.device).map_err(|_| InboxError::Malformed)?;
    device.verify(Purpose::InboxItem, signed)?;
    let id = item
        .id
        .as_slice()
        .try_into()
        .map_err(|_| InboxError::Malformed)?;
    let recipient = PublicKey::from_bytes(&item.recipient).map_err(|_| InboxError::Malformed)?;
    let (kind, sealed) = match item.kind.ok_or(InboxError::Malformed)? {
        inbox_item::Kind::FriendRequest(c) => (Kind::FriendRequest, c.sealed),
        inbox_item::Kind::FriendAccept(c) => (Kind::FriendAccept, c.sealed),
        inbox_item::Kind::ConversationInvite(c) => {
            let kind = match pb::SpaceKind::try_from(c.kind) {
                Ok(k @ (pb::SpaceKind::Direct | pb::SpaceKind::Group)) => k,
                _ => return Err(InboxError::Malformed),
            };
            if c.space == 0 || !(1..=MAX_INVITE_CODE).contains(&c.invite_code.len()) {
                return Err(InboxError::Malformed);
            }
            let invite = Kind::ConversationInvite {
                space: c.space,
                root: c
                    .root
                    .as_slice()
                    .try_into()
                    .map_err(|_| InboxError::Malformed)?,
                invite_code: c.invite_code,
                kind,
            };
            (invite, c.sealed)
        }
    };
    if sealed.len() != SEALED_BYTES {
        return Err(InboxError::Malformed);
    }
    Ok(Item {
        id,
        sender,
        device,
        recipient,
        sent_at: item.sent_at,
        kind,
        sealed,
    })
}

#[cfg(test)]
mod tests;
