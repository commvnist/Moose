//! Items for a person's inbox: what somebody asks of them who shares no
//! conversation with them yet, as to be friends.
//!
//! All of it is sealed to its recipient and of one size, so the server that
//! keeps it reads neither who it is from nor what it asks. Who the sender is
//! stands inside, signed by their device. Nothing there shows that the device is
//! theirs: the recipient's app asks the newest steps of that account
//! ([`Item::is_by`]). A signature is for one recipient: nobody sends an item on
//! as its sender's.

use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed, inbox_item::Asks};
use zeroize::Zeroizing;

use crate::chain::AccountState;
use crate::secrets::Secrets;
use moose_crypto::keys::{PublicKey, Purpose, Signer};
use moose_crypto::sealed_box;

/// What an item is padded to: room for its names at their longest.
const PLAIN: usize = 1024;
/// Every item has this many bytes as it is stored, so that none tells what it
/// asks.
pub const SEALED_BYTES: usize = PLAIN + sealed_box::OVERHEAD;
/// The longest name of a person and of a conversation an item carries, in
/// characters, as in a log.
const MAX_NAME: usize = 32;
const MAX_TITLE: usize = 100;
const LABEL: &[u8] = b"moose.v1 inbox-item";
/// The longest invite code an item may carry.
const MAX_INVITE_CODE: usize = 64;

/// The conversation somebody is asked into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub space: u64,
    /// The hash of its founding entry.
    pub root: [u8; 32],
    /// Lets in the account alone that the log names with it.
    pub code: Vec<u8>,
    /// The key that opens the conversation's names and seals the name of who
    /// joins, where it has one.
    pub names_key: Option<[u8; 32]>,
    /// What the conversation is called; empty where it has no name.
    pub title: String,
}

/// As many of its characters as `most`.
fn cut(text: &str, most: usize) -> String {
    text.chars().take(most).collect()
}

fn fits(text: &str, most: usize) -> bool {
    text.chars().count() <= most && !text.chars().any(char::is_control)
}

impl Invite {
    /// Of a longer title the end is left out.
    pub fn to_proto(&self) -> pb::SpaceInvite {
        pb::SpaceInvite {
            space: self.space,
            root: self.root.to_vec(),
            code: self.code.clone(),
            names_key: self.names_key.map_or_else(Vec::new, |key| key.to_vec()),
            title: cut(&self.title, MAX_TITLE),
        }
    }

    /// None where it says what no honest app does.
    pub fn read(said: &pb::SpaceInvite) -> Option<Self> {
        let good = said.space != 0
            && (1..=MAX_INVITE_CODE).contains(&said.code.len())
            && fits(&said.title, MAX_TITLE);
        let names_key = match said.names_key.as_slice() {
            [] => None,
            key => Some(key.try_into().ok()?),
        };
        good.then_some(Self {
            space: said.space,
            root: said.root.as_slice().try_into().ok()?,
            code: said.code.clone(),
            names_key,
            title: said.title.clone(),
        })
    }
}

/// What an item asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// To be friends.
    Friend,
    /// Into the conversation of the two, which answers that they asked.
    Invite(Invite),
}

/// An item whose signature and fields are good. Whose the device is that signed
/// it is for [`Item::is_by`] to say, and until then it counts for nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// The sender's account, by what the item says.
    pub sender: PublicKey,
    /// The device that signed the item.
    pub device: PublicKey,
    /// Unix seconds, as the sender's clock read.
    pub sent_at: u64,
    /// What the sender is called; empty where they gave no name.
    pub name: String,
    pub kind: Kind,
}

impl Item {
    /// Whether the account in `sender` sent it: it is the one the item names,
    /// and its chain lists the device that signed.
    pub fn is_by(&self, sender: &AccountState) -> bool {
        *sender.account() == self.sender && sender.device(&self.device).is_some()
    }
}

/// Bound in, so that it opens as no item for somebody else.
fn label(recipient: &PublicKey) -> Vec<u8> {
    [LABEL, recipient.as_bytes()].concat()
}

/// An item from `signer`'s account to whoever holds the newest secrets of `to`,
/// sealed. Of a longer name the end is left out. None for a bot, which has no
/// secrets to seal to.
pub fn seal_item(
    signer: Signer<'_>,
    to: &AccountState,
    sent_at: u64,
    name: &str,
    kind: &Kind,
) -> Option<Vec<u8>> {
    let asks = match kind {
        Kind::Friend => Asks::Friend(pb::FriendRequest {}),
        Kind::Invite(invite) => Asks::Invite(invite.to_proto()),
    };
    let item = pb::InboxItem {
        recipient: to.account().to_vec(),
        sent_at,
        device: signer.device.public().to_vec(),
        sender: signer.account.to_vec(),
        name: cut(name, MAX_NAME),
        asks: Some(asks),
    };
    let signed = signer.device.sign(Purpose::InboxItem, item.encode_to_vec());
    let mut padded = Zeroizing::new(signed.encode_length_delimited_to_vec());
    padded.resize(PLAIN, 0);
    let key = to.secrets()?.seal_key;
    Some(sealed_box::seal(&label(to.account()), &key, &padded))
}

/// What `sealed` says to the account `own` of `secrets`. None where it isn't for
/// them, or says what no honest app does.
pub fn open_item(secrets: &Secrets, own: &PublicKey, sealed: &[u8]) -> Option<Item> {
    if sealed.len() != SEALED_BYTES {
        return None;
    }
    read_item(own, &secrets.open_sealed(&label(own), sealed)?)
}

/// [`open_item`], of what it opened to.
pub fn read_item(own: &PublicKey, plain: &[u8]) -> Option<Item> {
    let signed = Signed::decode_length_delimited(plain).ok()?;
    let item = pb::InboxItem::decode(signed.body.as_slice()).ok()?;
    let device = PublicKey::from_bytes(&item.device).ok()?;
    device.verify(Purpose::InboxItem, &signed).ok()?;
    if item.recipient != own.as_bytes() || !fits(&item.name, MAX_NAME) {
        return None;
    }
    let kind = match item.asks? {
        Asks::Friend(_) => Kind::Friend,
        Asks::Invite(invite) => Kind::Invite(Invite::read(&invite)?),
    };
    Some(Item {
        sender: PublicKey::from_bytes(&item.sender).ok()?,
        device,
        sent_at: item.sent_at,
        name: item.name,
        kind,
    })
}

#[cfg(test)]
mod tests;
