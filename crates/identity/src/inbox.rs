//! Items for a person's inbox: friend requests, their answers and
//! invitations to conversations.
//!
//! An item is signed by a device of its sender and carries the sender's
//! identity document, which lists that device, so the server can check who
//! sent it before storing it, and the recipient's app can check, by fetching
//! the document that the server serves for the sender's name, that the address
//! it shows belongs to that key. [`open_item`] does the first check; it does
//! not judge the clock, which the server and app each hold.

use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed, inbox_item};

use crate::identity::{Document, IdentityError, MAX_DOCUMENT_BYTES, verify_document};
use moose_crypto::keys::{KeyError, PublicKey, Purpose, Signer};

/// Bytes in an item's id.
pub const ID_BYTES: usize = 16;
/// The largest signed item body: the sender's document plus the rest.
pub const MAX_ITEM_BYTES: usize = MAX_DOCUMENT_BYTES + 2048;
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
    #[error("the sender's document does not verify or doesn't list the device: {0}")]
    Document(#[from] IdentityError),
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
    /// The sender's document, verified on its own: its address is only a
    /// claim until the server serves the same for it.
    pub sender: Document,
    /// The sender's device that signed the item, as that document lists it.
    pub device: PublicKey,
    pub recipient: PublicKey,
    /// Unix seconds, as the sender's clock read.
    pub sent_at: u64,
    pub kind: Kind,
}

impl Item {
    pub fn sender_key(&self) -> PublicKey {
        self.sender.identity_key
    }
}

/// Signs an item from `signer`'s account, whose current document is
/// `document` and lists the device that signs.
pub fn sign_item(
    signer: Signer<'_>,
    document: Signed,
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
        sender_document: Some(document),
        recipient: recipient.to_vec(),
        sent_at,
        kind: Some(kind),
        device: signer.device.public().to_vec(),
    };
    signer.device.sign(Purpose::InboxItem, item.encode_to_vec())
}

/// Checks an item: its size, its sender's document, that this lists the
/// device the item names, that device's signature, and each field's form. Anything else (the clock,
/// whether the recipient is who it should be) is the caller's to judge.
pub fn open_item(signed: &Signed) -> Result<Item, InboxError> {
    if signed.body.len() > MAX_ITEM_BYTES {
        return Err(InboxError::TooLarge);
    }
    let item = pb::InboxItem::decode(signed.body.as_slice()).map_err(|_| InboxError::Malformed)?;
    let document = item.sender_document.as_ref().ok_or(InboxError::Malformed)?;
    let sender = verify_document(document)?;
    let device = PublicKey::from_bytes(&item.device).map_err(|_| InboxError::Malformed)?;
    sender.device(&device)?;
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
