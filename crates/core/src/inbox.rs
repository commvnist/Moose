//! Items for a person's home inbox: friend requests, their answers and
//! invitations to conversations.
//!
//! An item is signed by its sender's identity key and carries the
//! sender's identity document, so the recipient's home server can check
//! who sent it before storing it, and the recipient's app can check, by
//! fetching the document from the sender's home, that the address it
//! shows belongs to that key. [`open_item`] does the first check; it does
//! not judge the clock, which the server and app each hold.

use comvoip_proto::Message;
use comvoip_proto::v1::{self as pb, Signed, inbox_item};

use crate::address::Host;
use crate::identity::{Document, IdentityError, MAX_DOCUMENT_BYTES, verify_document};
use crate::keys::{KeyError, PublicKey, Purpose, SigningKey};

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
    #[error("the sender's document does not verify: {0}")]
    Document(#[from] IdentityError),
    #[error("the item's signature is not the sender's: {0}")]
    Signature(#[from] KeyError),
}

/// What an item asks of its recipient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    FriendRequest {
        dms_at_home: bool,
    },
    FriendAccept {
        dms_at_home: bool,
    },
    /// An invite, for the recipient alone, to a conversation on `host`.
    ConversationInvite {
        host: Host,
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
    /// claim until fetched from the home it names.
    pub sender: Document,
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

/// Signs an item from the identity holding `identity`, whose current
/// document is `document`.
pub fn sign_item(
    identity: &SigningKey,
    document: Signed,
    id: [u8; ID_BYTES],
    recipient: PublicKey,
    sent_at: u64,
    kind: Kind,
) -> Signed {
    let kind = match kind {
        Kind::FriendRequest { dms_at_home } => {
            inbox_item::Kind::FriendRequest(pb::FriendRequest { dms_at_home })
        }
        Kind::FriendAccept { dms_at_home } => {
            inbox_item::Kind::FriendAccept(pb::FriendAccept { dms_at_home })
        }
        Kind::ConversationInvite {
            host,
            space,
            root,
            invite_code,
            kind,
            name,
        } => inbox_item::Kind::ConversationInvite(pb::ConversationInvite {
            host: host.to_string(),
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
    };
    identity.sign(Purpose::InboxItem, item.encode_to_vec())
}

/// Checks an item: its size, its sender's document, the sender's
/// signature over it, and each field's form. Anything else (the clock,
/// whether the recipient is who it should be) is the caller's to judge.
pub fn open_item(signed: &Signed) -> Result<Item, InboxError> {
    if signed.body.len() > MAX_ITEM_BYTES {
        return Err(InboxError::TooLarge);
    }
    let item = pb::InboxItem::decode(signed.body.as_slice()).map_err(|_| InboxError::Malformed)?;
    let document = item.sender_document.as_ref().ok_or(InboxError::Malformed)?;
    let sender = verify_document(document)?;
    sender.identity_key.verify(Purpose::InboxItem, signed)?;
    let id = item
        .id
        .as_slice()
        .try_into()
        .map_err(|_| InboxError::Malformed)?;
    let recipient = PublicKey::from_bytes(&item.recipient).map_err(|_| InboxError::Malformed)?;
    let kind = match item.kind.ok_or(InboxError::Malformed)? {
        inbox_item::Kind::FriendRequest(r) => Kind::FriendRequest {
            dms_at_home: r.dms_at_home,
        },
        inbox_item::Kind::FriendAccept(a) => Kind::FriendAccept {
            dms_at_home: a.dms_at_home,
        },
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
                // Only the canonical spelling, so one host has one form.
                host: Host::parse(&c.host)
                    .ok()
                    .filter(|h| h.as_str() == c.host)
                    .ok_or(InboxError::Malformed)?,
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
        recipient,
        sent_at: item.sent_at,
        kind,
    })
}

#[cfg(test)]
mod tests;
