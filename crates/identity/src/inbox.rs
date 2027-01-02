//! Items for a person's inbox: friend requests, their answers and
//! invitations to conversations.
//!
//! An item names its sender's account and the device that signed it. Nothing in
//! it shows that the device is that account's: the server asks the newest chain
//! it holds before it stores the item, and the recipient's app the newest it
//! knows or is given ([`Item::is_by`]). [`open_item`] checks the signature and
//! the form alone, and not the clock, which the server and app each hold.

use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed, inbox_item};

use crate::chain::AccountState;
use moose_crypto::keys::{KeyError, PublicKey, Purpose, Signer};

/// Bytes in an item's id.
pub const ID_BYTES: usize = 16;
/// The largest signed item body.
pub const MAX_ITEM_BYTES: usize = 2048;
/// The longest conversation name an invite may carry, as for any name in
/// a log.
const MAX_NAME: usize = 100;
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
        name: String,
    },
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
) -> Signed {
    let kind = match kind {
        Kind::FriendRequest => inbox_item::Kind::FriendRequest(pb::FriendRequest {}),
        Kind::FriendAccept => inbox_item::Kind::FriendAccept(pb::FriendAccept {}),
        Kind::ConversationInvite {
            space,
            root,
            invite_code,
            kind,
            name,
        } => inbox_item::Kind::ConversationInvite(pb::ConversationInvite {
            space,
            root: root.to_vec(),
            invite_code,
            kind: kind.into(),
            name,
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
    let kind = match item.kind.ok_or(InboxError::Malformed)? {
        inbox_item::Kind::FriendRequest(_) => Kind::FriendRequest,
        inbox_item::Kind::FriendAccept(_) => Kind::FriendAccept,
        inbox_item::Kind::ConversationInvite(c) => {
            let kind = match pb::SpaceKind::try_from(c.kind) {
                Ok(k @ (pb::SpaceKind::Direct | pb::SpaceKind::Group)) => k,
                _ => return Err(InboxError::Malformed),
            };
            let valid = c.space != 0
                && (1..=MAX_INVITE_CODE).contains(&c.invite_code.len())
                && (1..=MAX_NAME).contains(&c.name.chars().count());
            if !valid {
                return Err(InboxError::Malformed);
            }
            Kind::ConversationInvite {
                space: c.space,
                root: c
                    .root
                    .as_slice()
                    .try_into()
                    .map_err(|_| InboxError::Malformed)?,
                invite_code: c.invite_code,
                kind,
                name: c.name,
            }
        }
    };
    Ok(Item {
        id,
        sender,
        device,
        recipient,
        sent_at: item.sent_at,
        kind,
    })
}

#[cfg(test)]
mod tests;
