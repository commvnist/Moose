//! The signed community log and the state it replays to.
//!
//! A community is the result of applying its log, entry by entry, from the
//! owner's founding entry. [`Community::apply`] accepts an entry only if it
//! extends the head, is signed by its author, and its author was entitled to
//! make that change at that point. The server and every client run this same
//! function, so they derive the same roles, channels, members and
//! permissions, and none of them trusts another's account of it.
//!
//! Limits: names 1 to 100 characters, topics up to 1,024, nicknames up to
//! 32, 250 roles, 500 categories and channels together, 10,000 members (2
//! in a direct conversation, 10 in a group; each refused with
//! [`EntryError::Limit`]); entries up to 16 KiB (refused with
//! [`EntryError::TooLarge`]).
//!
//! A log is a community or a conversation ([`pb::SpaceKind`], set by its
//! founding entry). A conversation caps its members, and its owner may
//! leave: ownership passes to the remaining member who joined first. A
//! community's owner leaves only once another member has taken it over: the
//! owner offers it to them, and they accept by an entry of their own.
//!
//! The log is never pruned, so the entries a client sends repeatedly by
//! mistake are refused when they would change nothing: revoking a revoked
//! invite, setting the same timeout, roles or nickname, and offering an
//! identity document that is not newer.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use moose_proto::Message;
use moose_proto::v1::{self as pb, CommunityEntry, Signed, community_entry::Change as PbChange};
use sha2::{Digest, Sha256};

use crate::names::{self, KeyId};
use crate::permissions::{self, Evaluation, Overwrite, Permissions};
use moose_crypto::keys::{KeyError, PublicKey, Purpose, SigningKey};
use moose_identity::address::Host;
use moose_identity::identity::{self, IdentityError, KnownIdentity, RecoveryKey};

pub type Hash = [u8; 32];
/// Roles, categories and channels are named by the sequence number of the
/// entry that created them. @everyone is role 0.
pub type Id = u64;
pub const EVERYONE: Id = 0;

/// Small enough that a sealed message (64 KiB) always has room for the
/// head entry it gossips, whole.
pub const MAX_ENTRY_BYTES: usize = 16 * 1024;
const MAX_NAME: usize = 100;
const MAX_TOPIC: usize = 1024;
const MAX_NICKNAME: usize = 32;
const MAX_TAG_NAME: usize = 30;
const MAX_ROLES: usize = 250;
const MAX_CHANNELS_AND_CATEGORIES: usize = 500;
const MAX_MEMBERS: usize = 10_000;
/// The most tags a forum has.
pub const MAX_TAGS: usize = 20;
/// The longest slow mode: one text per member every 6 hours.
pub const MAX_SLOWMODE_SECONDS: u32 = 6 * 3600;
/// How long a message that disappears may stay, in seconds: a day to a year.
/// Of any other length it is taken to stay for good.
pub const MESSAGE_TIMER: std::ops::RangeInclusive<u32> = 86_400..=31_536_000;
/// How long a member waits after joining under [`Verification::Wait`].
pub const VERIFICATION_WAIT_SECONDS: u64 = 600;
/// How far (seconds) an entry's own date may lie from the server's.
const CLOCKS_DIFFER_SECONDS: u64 = 300;
/// The most servers a conversation's log names to keep copies of it.
pub const MAX_REPLICA_SERVERS: usize = 16;
/// How long a member must have been unable to reach the hub, by their
/// reachability report, for a failover to take the report.
pub const FAILOVER_AFTER_SECONDS: u64 = 15 * 60;
/// How old a reachability report a failover takes may be: its `at` lies in
/// the hour before the move's time (or up to 5 minutes after, for clocks).
const REPORT_FRESH_SECONDS: u64 = 3600;
const REPORT_SKEW_SECONDS: u64 = 300;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EntryError {
    #[error("the entry could not be decoded")]
    Malformed,
    #[error("the entry is too large")]
    TooLarge,
    #[error("the entry's signature does not verify for its author")]
    BadSignature,
    #[error("the entry is not the next one: expected sequence {expected}")]
    WrongSequence { expected: u64 },
    #[error("the entry does not follow the current head")]
    WrongPrevious,
    #[error("the entry's time is earlier than the previous entry's")]
    TimeWentBackwards,
    #[error("the first entry must found the community, and only the first")]
    NotFounding,
    #[error("the author is not a member")]
    NotAMember,
    #[error("the author lacks the permission to do this")]
    NotPermitted,
    #[error("this would change who can see the channel, which needs the Manage Roles permission")]
    OpensChannel,
    #[error("this would let people into a channel you can't see")]
    OpensHiddenChannel,
    #[error("this identity document's version is higher than its changes lead")]
    VersionLeaps,
    #[error("the author's highest role is not above the target")]
    Hierarchy,
    #[error("no such {0}")]
    NotFound(&'static str),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("a limit was reached: {0}")]
    Limit(&'static str),
    #[error("identity: {0}")]
    Identity(IdentityError),
    #[error("{0}")]
    Automod(#[from] crate::automod::RuleError),
}

impl EntryError {
    /// Whether this refuses, by a rule for new entries alone, an entry that
    /// releases from before the rule take. An app of one gives such an entry
    /// back where a server lacks it, and takes a plain refusal for a server
    /// hiding changes: it is told to try again later instead.
    pub fn is_later_rule(&self) -> bool {
        matches!(self, Self::OpensHiddenChannel | Self::VersionLeaps)
    }
}

impl From<IdentityError> for EntryError {
    fn from(e: IdentityError) -> Self {
        EntryError::Identity(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinPolicy {
    InviteOnly,
    Open,
}

/// What a member must do before they may send, speak or share video
/// ([`Community::is_unverified`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Verification {
    #[default]
    None,
    /// [`VERIFICATION_WAIT_SECONDS`] after joining.
    Wait,
    /// Until a member with Timeout Members approves them.
    Approval,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelKind {
    Text,
    Voice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Subject {
    Role(Id),
    Member(PublicKey),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    pub name: String,
    /// The name sealed under the log's names key (crate::names), or empty.
    pub sealed_name: Vec<u8>,
    pub color: u32,
    pub permissions: Permissions,
    pub hoist: bool,
    pub mentionable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Category {
    pub name: String,
    pub sealed_name: Vec<u8>,
    pub position: i64,
    pub overwrites: BTreeMap<Subject, Overwrite>,
}

/// One of a forum's tags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// What posts name it by: not 0, and no other tag of the channel.
    pub id: u32,
    pub name: String,
    /// The name sealed under the log's names key (crate::names), or empty.
    pub sealed_name: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    pub kind: ChannelKind,
    pub name: String,
    pub topic: String,
    pub sealed_name: Vec<u8>,
    pub sealed_topic: Vec<u8>,
    pub category: Option<Id>,
    pub position: i64,
    /// A text channel shown as a forum: its top-level messages are posts
    /// with titles, each with its replies as its thread.
    pub forum: bool,
    /// A text channel shown as a library: its top-level messages are items,
    /// each with its versions in its thread. Never a forum as well.
    pub library: bool,
    /// The tags a forum's posts may carry, at most [`MAX_TAGS`].
    pub tags: Vec<Tag>,
    /// When true, the channel uses its category's overwrites.
    pub synced: bool,
    pub overwrites: BTreeMap<Subject, Overwrite>,
    /// At most one text per member in this many seconds; 0: no limit.
    pub slowmode_seconds: u32,
}

/// Where the log bound a member key to one identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoundAt {
    pub sequence: u64,
    /// As its entry says, Unix seconds.
    pub time: u64,
    /// The key took part unbound before.
    pub was_here: bool,
}

/// What stays of a member who is gone.
#[derive(Clone, Debug)]
pub struct Gone {
    /// When they went.
    pub until: u64,
    /// When the time-out they had ends: they don't join again before
    /// ([`Community::check_new`]), unless a ban was lifted since.
    pub timeout_until: u64,
    /// The unrevoked devices their document listed: what they sent stays
    /// theirs.
    pub devices: BTreeSet<PublicKey>,
    /// The sequence of the entry by which others removed them; 0 where they
    /// left.
    pub removed_at: u64,
}

#[derive(Clone, Debug)]
pub struct Member {
    pub roles: BTreeSet<Id>,
    pub nickname: String,
    pub sealed_nickname: Vec<u8>,
    pub joined_at: u64,
    /// The log sequence of the entry that made this member: its Found or
    /// Join. Unlike `joined_at`, which a joiner may set equal to the entry
    /// before, it orders members by when they joined.
    pub joined_sequence: u64,
    pub timeout_until: u64,
    pub identity: KnownIdentity,
    /// Approved under [`Verification::Approval`]: by a moderator, or by
    /// being a member when the level was raised to it.
    pub approved: bool,
    /// Set for a bot ([`bots`]): its card and per-channel grants.
    pub bot: Option<Bot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub creator: PublicKey,
    pub expires_at: u64,
    pub max_uses: u32,
    pub uses: u32,
    pub revoked: bool,
    /// Somebody removed or banned its maker since: it lets nobody in any
    /// more, also once they are unbanned or back ([`Community::maker_out`]).
    pub maker_removed: bool,
    /// The sequence of the entry that created it.
    pub created: u64,
    /// The only identity that may join with it, when it names one.
    pub invitee: Option<PublicKey>,
    /// The key a Join's proof of the code verifies with, when the invite
    /// has one; without one, the Join reveals the code.
    pub code_key: Option<PublicKey>,
}

impl Invite {
    /// Whether a `Join` by it leaves its code in the log, for every member
    /// to read: made for anyone, by a version from before code keys.
    pub fn reveals(&self) -> bool {
        self.invitee.is_none() && self.code_key.is_none()
    }
}

/// What applying an entry changed that callers act on beyond reading state
/// (removing devices from encryption groups, hiding a deleted message).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    /// Who can view channels may have changed.
    AccessChanged,
    /// One member's roles or devices changed, so who can view channels
    /// may have changed for that member alone.
    MemberChanged(PublicKey),
    /// Who can view these channels alone may have changed (a deleted
    /// channel is gone from the state, so it is named by none).
    ChannelsChanged(Vec<Id>),
    MemberJoined(PublicKey),
    MemberRemoved {
        member: PublicKey,
        banned: bool,
    },
    IdentityRotated {
        old: PublicKey,
        new: PublicKey,
    },
    IdentityDisputed(PublicKey),
    /// The space's hub is now `Hub`: its old hub takes no more writes.
    HubMoved(Hub),
    /// Where copies are kept changed: on members' homes, or on the
    /// servers named (the state holds both).
    ReplicasChanged,
    MessageDeleted {
        channel: Id,
        message_id: Vec<u8>,
    },
}

/// The server that orders a space, and the space's id there, as a
/// `HubMove` entry named it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hub {
    pub domain: Host,
    pub space: u64,
}

/// A verified entry and what it did.
#[derive(Clone, Debug)]
pub struct Applied {
    pub sequence: u64,
    pub hash: Hash,
    pub author: PublicKey,
    pub created_at: u64,
    pub effect: Effect,
}

/// The most steps an invite's preview carries ([`Community::steps_to_name`]).
pub const MAX_STEPS_SHOWN: usize = 1000;

/// A names key named after the log's first ([`pb::NamesKeyStep`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamesStep {
    pub id: KeyId,
    /// Who named it.
    pub by: PublicKey,
    /// Older keys by their ids, each sealed under this one.
    pub older: Vec<(KeyId, Vec<u8>)>,
    /// The entry's own time.
    pub at: u64,
    /// How many steps came before it here.
    pub order: usize,
}

/// The state a community's log replays to.
#[derive(Clone, Debug)]
pub struct Community {
    pub kind: pb::SpaceKind,
    pub root_hash: Hash,
    pub head_sequence: u64,
    pub head_hash: Hash,
    pub head_time: u64,
    pub name: String,
    pub sealed_name: Vec<u8>,
    /// The id of the first key that sealed this log's names (crate::names),
    /// once an entry names one; it never changes after.
    pub names_key_id: Option<KeyId>,
    /// What binds each member key to one identity (`member::commitment`): the
    /// first that an entry of its own brought. A key that left keeps it, so
    /// whoever comes back with it is still the same.
    pub bound: BTreeMap<PublicKey, [u8; 32]>,
    /// Where the entry stands that did, for each of them.
    pub bound_at: BTreeMap<PublicKey, BoundAt>,
    /// The id of the key that seals the names written from here on:
    /// `names_key_id` until a step names a newer one.
    pub names_key_newest: Option<KeyId>,
    /// The keys named after the first, by their check. No permission and no
    /// entry's validity hangs on them, so a release that skips them agrees
    /// on everything else.
    pub names_steps: BTreeMap<names::Check, NamesStep>,
    /// The ids of all of them, the first key's too, in the order they were
    /// named.
    pub names_ids: Vec<KeyId>,
    /// Someone who may hold the newest key is gone since it was named: the
    /// next name takes a new one.
    pub names_key_due: bool,
    pub icon: Vec<u8>,
    pub join_policy: JoinPolicy,
    pub retention_days: u32,
    /// How long apps say that what they send from now on stays, in seconds;
    /// 0: for good.
    pub message_timer: u32,
    /// When the last message sent under a timer set before the current one
    /// is due, Unix seconds.
    pub timed_until: u64,
    pub verification: Verification,
    /// The automod rules every member's app applies ([`crate::automod`]).
    pub automod: Vec<pb::AutomodRule>,
    pub owner: PublicKey,
    /// The member the owner offers the community to: it is theirs once they
    /// sign a `TakeOver`. Gone when either of them changes keys, is disputed
    /// or goes.
    pub offered_to: Option<PublicKey>,
    /// The sequence of the last entry that made an offer or took one back:
    /// the next [`pb::HandOver`] names it.
    pub offer_changed: u64,
    /// When the owner took the community over, by their `TakeOver`'s own
    /// time; `None` for its founder.
    pub taken_over_at: Option<u64>,
    pub roles: BTreeMap<Id, Role>,
    /// Role ids from lowest to highest; @everyone is always first.
    pub role_order: Vec<Id>,
    pub categories: BTreeMap<Id, Category>,
    pub channels: BTreeMap<Id, Channel>,
    pub members: BTreeMap<PublicKey, Member>,
    pub bans: BTreeMap<PublicKey, String>,
    /// Ban reasons sealed under the names key, beside `bans`.
    pub sealed_ban_reasons: BTreeMap<PublicKey, Vec<u8>>,
    pub invites: BTreeMap<Hash, Invite>,
    /// Every key of every identity found disputed here, with the sequence
    /// of the entry that disputed it. Such a key may join again only by an
    /// invite created after that entry (someone vouched for it since), and
    /// none may be rotated to.
    pub disputed: BTreeMap<PublicKey, u64>,
    /// Every identity key rotated away from here. Its holder may have been
    /// a thief, so none of them may join again or be rotated to.
    pub retired: BTreeSet<PublicKey>,
    /// The key each of those was changed to, and the way back.
    renamed: carried::Renamed,
    /// The same as it went on losing sides of failovers.
    elsewhere: carried::Renamed,
    /// Bots removed since they were last added: none of them may join as a
    /// person; only another `AddBot` brings one back.
    pub removed_bots: BTreeSet<PublicKey>,
    /// Every key that has been a member's here, a member's now included.
    pub been_members: BTreeSet<PublicKey>,
    /// The entry that first had each identity list each device (by device,
    /// then identity), kept once it goes: whose a device is that two members
    /// list ([`Community::lists_before`]).
    listings: Arc<BTreeMap<(PublicKey, PublicKey), u64>>,
    /// Every key that was a member's and is no longer: its holder went, or
    /// changed to another key.
    pub gone: BTreeMap<PublicKey, Gone>,
    /// The hub the latest `HubMove` named; `None` while the space is on
    /// the server it was founded on, which no entry names.
    pub hub: Option<Hub>,
    /// The sequence of the entry that named `hub`.
    pub hub_moved_at: Option<u64>,
    /// The sequence of the latest move that was a failover.
    pub failed_over_at: Option<u64>,
    /// Whether the move that named `hub` was a failover carrying
    /// reachability reports from more than half the members who are
    /// people (bots excluded), which exempts it from the one-move-a-week
    /// limit servers keep.
    pub hub_move_exempt: bool,
    /// After a failover: the state the move built on, where the old hub's
    /// side of a split starts.
    pub failover_base: Option<Arc<Community>>,
    /// This is a state of an earlier split, which no longer knows the one it
    /// came from itself.
    forgot_split: bool,
    /// Something this state of a side came from is no longer known. Never so
    /// for a log itself.
    inexact: bool,
    /// After a failover whose losing side was carried here (`LostBranch`):
    /// how far, and what it took.
    pub carried: Option<Arc<Carried>>,
    /// Those let in again since the latest failover after others had removed
    /// them here: no removal on its losing side counts against them, but for
    /// a ban, which only an unban here outweighs. By when they joined, which
    /// stays as it is when they change keys.
    let_in_again: BTreeSet<u64>,
    /// Those unbanned here since the latest failover.
    unbanned: BTreeSet<PublicKey>,
    /// What entries of losing sides that don't count here would have taken of
    /// rights.
    passed: carried::Passed,
    /// Whether members' home servers keep copies of this conversation
    /// (`ReplicaSet`): on until a member turns it off. Always off in a
    /// community.
    pub replicas_on_homes: bool,
    /// The servers that keep copies of this space besides its members'
    /// homes, as `ReplicaSet` entries added and removed them.
    pub replica_servers: BTreeSet<Host>,
    /// The sequence of the newest entry that may narrow what someone may
    /// send or read (a kick, ban, timeout, role or overwrite change, a
    /// channel's edit or deletion, a community setting, a key change or a
    /// device's removal), 0
    /// before any: send tokens name it and go stale once a newer one lands
    /// ([`moose_crypto::tokens`]).
    pub rights: u64,
    /// The sequence of the newest entry that took a device off a member's
    /// list without moving [`Self::rights`], 0 before any: a list that names
    /// [`identity::MAX_REVOKED`] removed devices drops one for each new one,
    /// so their number stays as it is.
    pub removed_unsaid: u64,
}

/// Whether an entry of this kind may narrow what someone may send or read
/// (see [`Community::rights`]); an `UpdateIdentity` does only when it
/// removes a device, which `apply` checks.
fn narrows_rights(change: &PbChange) -> bool {
    matches!(
        change,
        PbChange::Kick(_)
            | PbChange::Ban(_)
            | PbChange::Leave(_)
            | PbChange::Timeout(_)
            | PbChange::SetMemberRoles(_)
            | PbChange::EditRole(_)
            | PbChange::DeleteRole(_)
            | PbChange::MoveRole(_)
            | PbChange::SetOverwrite(_)
            | PbChange::EditChannel(_)
            | PbChange::DeleteChannel(_)
            | PbChange::EditCategory(_)
            | PbChange::DeleteCategory(_)
            | PbChange::RotateIdentity(_)
            | PbChange::SetCommunity(_)
            | PbChange::TakeOver(_)
            | PbChange::LostBranch(_)
    )
}

pub fn entry_hash(signed: &Signed) -> Hash {
    Sha256::digest(&signed.body).into()
}

pub fn invite_code_hash(code: &[u8]) -> Hash {
    Sha256::digest(code).into()
}

/// The first byte of an invite code made for an invite with a code key:
/// this byte and 16 random ones. Every app makes such codes now; apps
/// before 0.3.0 can't follow a log that holds one. A joiner proves a code
/// only where the server's head says its invite has a key, and shows any
/// other, whatever its form, since apps before 0.3.0 replay no proof.
pub const PROVEN_CODE_TAG: u8 = 1;

/// A new invite code for an invite with a code key.
pub fn new_invite_code() -> Vec<u8> {
    let mut code = vec![0u8; 17];
    rand_core::RngCore::fill_bytes(&mut moose_crypto::chance::OsRng, &mut code[1..]);
    code[0] = PROVEN_CODE_TAG;
    code
}

/// Whether `code` is one [`new_invite_code`] makes, so its Join proves it.
pub fn is_proven_code(code: &[u8]) -> bool {
    code.len() == 17 && code[0] == PROVEN_CODE_TAG
}

/// The signing key an invite code stands for: HKDF-SHA256 of the code. Its
/// public half is the invite's `code_key`.
pub fn invite_code_key(code: &[u8]) -> SigningKey {
    let mut seed = zeroize::Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<Sha256>::new(None, code)
        .expand(b"moose.v1 invite code key", seed.as_mut())
        .expect("32 bytes is a valid HKDF length");
    SigningKey::from_seed(&seed)
}

/// What a Join's `code_proof` signs: the community, the joiner and the
/// place in the log, so a proof read from one Join serves no one else, in
/// no other community and at no other place.
fn invite_proof_body(root: &Hash, joiner: &PublicKey, previous: &Hash) -> Vec<u8> {
    [root.as_slice(), joiner.as_bytes(), previous.as_slice()].concat()
}

/// The `code_proof` of a Join by `joiner` with `code`, in the community
/// whose root hash is `root`, signed on the entry whose hash is `previous`.
pub fn invite_proof(code: &[u8], root: &Hash, joiner: &PublicKey, previous: &Hash) -> Vec<u8> {
    invite_code_key(code)
        .sign(
            Purpose::InviteProof,
            invite_proof_body(root, joiner, previous),
        )
        .signature
}

/// The invite a Join names, if it names one: by the code it shows, or by
/// the hash beside the proof it carries.
pub fn invite_named(join: &pb::Join) -> Result<Option<Hash>, EntryError> {
    match (join.invite_code.is_empty(), join.code_proof.is_empty()) {
        (true, true) => Ok(None),
        (false, true) => Ok(Some(invite_code_hash(&join.invite_code))),
        (true, false) => join
            .code_hash
            .as_slice()
            .try_into()
            .map(Some)
            .map_err(|_| EntryError::Malformed),
        (false, false) => Err(EntryError::Malformed),
    }
}

fn check_text(text: &str, min: usize, max: usize, what: &'static str) -> Result<(), EntryError> {
    let length = text.chars().count();
    if length < min || length > max || text.chars().any(char::is_control) {
        return Err(EntryError::Limit(what));
    }
    Ok(())
}

/// Whether `channel` may be given `tags` in place of its own.
fn check_tags(channel: &Channel, tags: &[pb::ForumTag]) -> Result<(), EntryError> {
    if !channel.forum {
        return Err(EntryError::Invalid("only a forum has tags"));
    }
    if tags.len() > MAX_TAGS {
        return Err(EntryError::Limit("tags"));
    }
    let mut ids = BTreeSet::new();
    for tag in tags {
        if tag.id == 0 || !ids.insert(tag.id) {
            return Err(EntryError::Invalid("a tag needs an id of its own, not 0"));
        }
        check_text(&tag.name, 1, MAX_TAG_NAME, "tag name")?;
    }
    Ok(())
}

fn level_of(level: i32) -> Option<Verification> {
    match pb::VerificationLevel::try_from(level) {
        Ok(pb::VerificationLevel::None) => Some(Verification::None),
        Ok(pb::VerificationLevel::Wait) => Some(Verification::Wait),
        Ok(pb::VerificationLevel::Approval) => Some(Verification::Approval),
        Err(_) => None,
    }
}

fn key(bytes: &[u8]) -> Result<PublicKey, EntryError> {
    PublicKey::from_bytes(bytes).map_err(|_| EntryError::Malformed)
}

/// The number of the message that a `DeleteMessage` names: 8 bytes, big-endian.
/// None where no message has it: servers count from 1 and store 63 bits.
pub fn message_number(message_id: &[u8]) -> Option<i64> {
    let number = i64::from_be_bytes(message_id.try_into().ok()?);
    (number > 0).then_some(number)
}

/// Decodes and verifies an entry's signature, without judging it against
/// any state.
pub fn open_entry(signed: &Signed) -> Result<(CommunityEntry, PublicKey), EntryError> {
    if signed.body.len() > MAX_ENTRY_BYTES {
        return Err(EntryError::TooLarge);
    }
    let entry = decode_entry(&signed.body).ok_or(EntryError::Malformed)?;
    let author = key(&entry.author)?;
    author
        .verify(Purpose::CommunityEntry, signed)
        .map_err(|e| match e {
            KeyError::BadPublicKey => EntryError::Malformed,
            _ => EntryError::BadSignature,
        })?;
    Ok((entry, author))
}

/// The entry `body` holds. A field that releases before it skip and that
/// doesn't decode counts as absent, as it does for them, so that every
/// release replays the log alike.
pub fn decode_entry(body: &[u8]) -> Option<CommunityEntry> {
    later_fields::decode(body)
}

/// Builds and signs an entry.
pub fn sign_entry(
    author: &SigningKey,
    sequence: u64,
    previous_hash: Option<Hash>,
    created_at: u64,
    change: PbChange,
) -> Signed {
    sign_entry_with(
        author,
        sequence,
        previous_hash,
        created_at,
        change,
        None,
        Vec::new(),
    )
}

/// As [`sign_entry`], naming a new names key where there is one, and binding
/// the member key that signs it by `identity_commitment`; empty for none.
pub fn sign_entry_with(
    author: &SigningKey,
    sequence: u64,
    previous_hash: Option<Hash>,
    created_at: u64,
    change: PbChange,
    names_key: Option<pb::NamesKeyStep>,
    identity_commitment: Vec<u8>,
) -> Signed {
    let entry = CommunityEntry {
        sequence,
        previous_hash: previous_hash.map(|h| h.to_vec()).unwrap_or_default(),
        author: author.public().to_vec(),
        created_at,
        change: Some(change),
        names_key,
        identity_commitment,
    };
    author.sign(Purpose::CommunityEntry, entry.encode_to_vec())
}

impl Community {
    /// Whether this log is a direct or group conversation.
    pub fn is_conversation(&self) -> bool {
        self.kind != pb::SpaceKind::Community
    }

    /// The most members this log may have.
    pub fn member_limit(&self) -> usize {
        match self.kind {
            pb::SpaceKind::Community => MAX_MEMBERS,
            pb::SpaceKind::Direct => 2,
            pb::SpaceKind::Group => 10,
        }
    }

    /// Starts a community from its founding entry.
    pub fn found(signed: &Signed) -> Result<(Self, Applied), EntryError> {
        let (entry, author) = open_entry(signed)?;
        let Some(PbChange::Found(found)) = entry.change else {
            return Err(EntryError::NotFounding);
        };
        if entry.sequence != 0 || !entry.previous_hash.is_empty() {
            return Err(EntryError::NotFounding);
        }
        check_text(&found.name, 1, MAX_NAME, "name")?;
        let kind = pb::SpaceKind::try_from(found.kind).map_err(|_| EntryError::Malformed)?;
        let document = found.owner_document.as_ref().ok_or(EntryError::Malformed)?;
        let identity = KnownIdentity::first_seen(document)?;
        if identity.current_key() != author {
            return Err(EntryError::Invalid(
                "the owner's document is for another identity",
            ));
        }
        let hash = entry_hash(signed);
        let mut roles = BTreeMap::new();
        roles.insert(
            EVERYONE,
            Role {
                name: "@everyone".into(),
                sealed_name: Vec::new(),
                color: 0,
                permissions: found
                    .everyone
                    .map_or(Permissions::EVERYONE_DEFAULT, Permissions::from_bits),
                hoist: false,
                mentionable: false,
            },
        );
        let mut members = BTreeMap::new();
        members.insert(
            author,
            Member {
                roles: BTreeSet::new(),
                nickname: String::new(),
                sealed_nickname: Vec::new(),
                joined_at: entry.created_at,
                joined_sequence: 0,
                timeout_until: 0,
                identity,
                approved: true,
                bot: None,
            },
        );
        let mut community = Community {
            kind,
            root_hash: hash,
            head_sequence: 0,
            head_hash: hash,
            head_time: entry.created_at,
            name: found.name,
            sealed_name: found.sealed_name,
            bound: BTreeMap::new(),
            bound_at: BTreeMap::new(),
            names_key_id: found.names_key_id.as_slice().try_into().ok(),
            names_key_newest: found.names_key_id.as_slice().try_into().ok(),
            names_steps: BTreeMap::new(),
            names_ids: KeyId::try_from(found.names_key_id.as_slice())
                .into_iter()
                .collect(),
            names_key_due: false,
            icon: Vec::new(),
            join_policy: JoinPolicy::InviteOnly,
            retention_days: 0,
            message_timer: 0,
            timed_until: 0,
            verification: Verification::None,
            automod: Vec::new(),
            owner: author,
            offered_to: None,
            offer_changed: 0,
            taken_over_at: None,
            roles,
            role_order: vec![EVERYONE],
            categories: BTreeMap::new(),
            channels: BTreeMap::new(),
            members,
            bans: BTreeMap::new(),
            sealed_ban_reasons: BTreeMap::new(),
            invites: BTreeMap::new(),
            disputed: BTreeMap::new(),
            retired: BTreeSet::new(),
            renamed: carried::Renamed::default(),
            elsewhere: carried::Renamed::default(),
            removed_bots: BTreeSet::new(),
            been_members: BTreeSet::from([author]),
            listings: Arc::default(),
            gone: BTreeMap::new(),
            hub: None,
            hub_moved_at: None,
            failed_over_at: None,
            hub_move_exempt: false,
            failover_base: None,
            forgot_split: false,
            inexact: false,
            carried: None,
            let_in_again: BTreeSet::new(),
            unbanned: BTreeSet::new(),
            passed: carried::Passed::default(),
            // A community keeps copies only on servers its log names.
            replicas_on_homes: kind != pb::SpaceKind::Community,
            replica_servers: BTreeSet::new(),
            rights: 0,
            removed_unsaid: 0,
        };
        community.note_listings(&author, 0);
        let at = BoundAt {
            sequence: entry.sequence,
            time: entry.created_at,
            was_here: false,
        };
        community.bind(&author, &entry.identity_commitment, at);
        let applied = Applied {
            sequence: 0,
            hash,
            author,
            created_at: entry.created_at,
            effect: Effect::MemberJoined(author),
        };
        Ok((community, applied))
    }

    /// Replays a whole log from its founding entry.
    pub fn replay(entries: &[Signed]) -> Result<Self, (usize, EntryError)> {
        let (first, rest) = entries.split_first().ok_or((0, EntryError::NotFounding))?;
        let (mut community, _) = Community::found(first).map_err(|e| (0, e))?;
        for (index, signed) in rest.iter().enumerate() {
            community.apply(signed).map_err(|e| (index + 1, e))?;
        }
        Ok(community)
    }

    /// Checks that an entry extends the head and that its author was
    /// entitled to make it; if so, applies it. On error nothing changes.
    ///
    /// Times (invite expiry, timeouts) are judged by the entry's own
    /// `created_at`, which only has to not go backwards here; the server
    /// refuses to append an entry whose time is far from its own clock.
    pub fn apply(&mut self, signed: &Signed) -> Result<Applied, EntryError> {
        let (entry, author) = open_entry(signed)?;
        if entry.sequence != self.head_sequence + 1 {
            return Err(EntryError::WrongSequence {
                expected: self.head_sequence + 1,
            });
        }
        if entry.previous_hash != self.head_hash {
            return Err(EntryError::WrongPrevious);
        }
        if entry.created_at < self.head_time {
            return Err(EntryError::TimeWentBackwards);
        }
        let change = entry.change.ok_or(EntryError::Malformed)?;
        let context = Context {
            author,
            sequence: entry.sequence,
            time: entry.created_at,
        };
        let before = self.devices_before(&change);
        let narrows = narrows_rights(&change);
        let carries = matches!(change, PbChange::LostBranch(_));
        let was_member = self.is_member(&author);
        let was_here = was_member || self.gone.contains_key(&author);
        let mut effect = self.change(&context, change)?;
        // A role the entry no longer lets them keep may have opened any
        // channel. Only SetOverwrite, DeleteChannel and DeleteCategory bring
        // that about, which all narrow rights, and whose own effects say
        // nothing else.
        if !carries && self.settle_carried() {
            debug_assert!(matches!(
                effect,
                Effect::None | Effect::AccessChanged | Effect::ChannelsChanged(_)
            ));
            effect = Effect::AccessChanged;
        }
        if carries || narrows {
            self.settle_passed();
        }
        match &effect {
            Effect::MemberJoined(m)
            | Effect::MemberChanged(m)
            | Effect::IdentityRotated { new: m, .. } => {
                self.note_listings(m, entry.sequence);
            }
            _ => {}
        }
        if let Some((who, revoked, listed)) = before {
            // Counted as every release does, since servers and apps compare
            // this number.
            let more_revoked = self.revoked_count(&who) > revoked;
            if more_revoked {
                self.rights = entry.sequence;
            }
            // A document keeps so many revoked keys and no more.
            let gone = !listed.is_subset(&self.listed_devices(&who));
            if gone && !more_revoked {
                self.removed_unsaid = entry.sequence;
            }
            self.names_key_due |= more_revoked || gone;
        }
        if narrows {
            self.rights = entry.sequence;
        }
        if let Some(step) = &entry.names_key
            && was_member
        {
            self.take_step(&author, step, entry.created_at);
        }
        let at = BoundAt {
            sequence: entry.sequence,
            time: entry.created_at,
            was_here,
        };
        self.bind(&author, &entry.identity_commitment, at);
        let hash = entry_hash(signed);
        self.head_sequence = entry.sequence;
        self.head_hash = hash;
        self.head_time = entry.created_at;
        Ok(Applied {
            sequence: entry.sequence,
            hash,
            author,
            created_at: entry.created_at,
            effect,
        })
    }

    /// Binds the member key `author` to what `commitment` names, once.
    fn bind(&mut self, author: &PublicKey, commitment: &[u8], at: BoundAt) {
        let Ok(commitment) = <[u8; 32]>::try_from(commitment) else {
            return;
        };
        let member = self.members.get(author);
        let member = member.map(|m| &m.identity.document().address);
        if member.is_some_and(moose_identity::member::is_member_address) {
            self.bound.entry(*author).or_insert(commitment);
            self.bound_at.entry(*author).or_insert(at);
        }
    }

    /// The steps from the newest names key back to the one that seals the
    /// name, each linking the next, so that whoever is shown an invite with
    /// one of those keys reads the name ([`names::open_name`]); none where
    /// the newest seals it, or no way leads there.
    pub fn steps_to_name(&self) -> Vec<pb::NamesKeyStep> {
        let Some(sealing) = self.sealed_name.first_chunk::<8>() else {
            return Vec::new();
        };
        let Some(newest) = self.names_key_newest.map(|id| names::check_of(&id)) else {
            return Vec::new();
        };
        // The way each key was come to, nearest first.
        let mut from = BTreeMap::from([(newest, None)]);
        let mut next = VecDeque::from([newest]);
        while let Some(at) = next.pop_front()
            && at != *sealing
        {
            for (id, _) in self.names_steps.get(&at).iter().flat_map(|s| &s.older) {
                let older = names::check_of(id);
                if let Entry::Vacant(e) = from.entry(older) {
                    e.insert(Some(at));
                    next.push_back(older);
                }
            }
        }
        let mut steps = Vec::new();
        let mut to = *sealing;
        while let Some(Some(at)) = from.get(&to) {
            let step = &self.names_steps[at];
            let link = step.older.iter().find(|(id, _)| names::check_of(id) == to);
            let link = link.map(|(id, sealed)| pb::OlderKey {
                key_id: id.to_vec(),
                sealed: sealed.clone(),
            });
            steps.push(pb::NamesKeyStep {
                key_id: step.id.to_vec(),
                older: link.into_iter().collect(),
            });
            to = *at;
        }
        steps.reverse();
        if steps.len() > MAX_STEPS_SHOWN {
            return Vec::new();
        }
        steps
    }

    /// The id of the names key whose check is `check`, if this log names it.
    pub fn names_key(&self, check: &names::Check) -> Option<KeyId> {
        let first = self.names_key_id.filter(|id| names::check_of(id) == *check);
        first.or_else(|| self.names_steps.get(check).map(|s| s.id))
    }

    /// Takes the names key an entry by `author`, a member before it, names,
    /// judged on what its change left: whoever a kick or ban removes is gone
    /// already. One that breaks a rule is passed over, since the entry stands
    /// for releases that know no steps. Returns whether it counts.
    fn take_step(&mut self, author: &PublicKey, step: &pb::NamesKeyStep, at: u64) -> bool {
        let older = step.older.iter().map(|o| {
            let id = KeyId::try_from(o.key_id.as_slice()).ok()?;
            Some((id, o.sealed.clone()))
        });
        let older: Option<Vec<_>> = older.collect();
        let (Ok(id), Some(older)) = (KeyId::try_from(step.key_id.as_slice()), older) else {
            return false;
        };
        let counts = self.is_member(author)
            && self.names_key_id.is_some()
            && self.names_key(&names::check_of(&id)).is_none()
            && older.len() <= names::MAX_OLDER;
        if counts {
            self.keep_step(id, *author, older, at);
            self.names_key_newest = Some(id);
            self.names_key_due = false;
        }
        counts
    }

    fn keep_step(&mut self, id: KeyId, by: PublicKey, older: Vec<(KeyId, Vec<u8>)>, at: u64) {
        let order = self.names_steps.len();
        let step = NamesStep {
            id,
            by,
            older,
            at,
            order,
        };
        self.names_steps.insert(names::check_of(&id), step);
        self.names_ids.push(id);
    }

    fn note_listings(&mut self, member: &PublicKey, sequence: u64) {
        for device in self.listed_devices(member) {
            if !self.listings.contains_key(&(device, *member)) {
                Arc::make_mut(&mut self.listings).insert((device, *member), sequence);
            }
        }
    }

    /// Whether `one` listed `device` before `other` did: of members who list
    /// one device, it is held for the first, also when they were out since.
    /// That can be the wrong one. A document lists devices without their say,
    /// and the log doesn't show whose one is: only its key packages do, which
    /// a server asks before it takes an entry (`check_listing`), and apps
    /// can't, as each may see others. That all apps agree counts more: those
    /// that hold different readers refuse each other's changes to a group,
    /// which stops everyone there, not one device. The one it is kept from
    /// has it once the other is out.
    pub(crate) fn lists_before(&self, device: PublicKey, one: PublicKey, other: PublicKey) -> bool {
        let since = |who| self.listings.get(&(device, who)).copied();
        (since(one).unwrap_or(u64::MAX), one) < (since(other).unwrap_or(u64::MAX), other)
    }

    /// For an `UpdateIdentity`, its subject, how many devices the log holds
    /// revoked for it before the change, and those it lists.
    fn devices_before(&self, change: &PbChange) -> Option<(PublicKey, usize, BTreeSet<PublicKey>)> {
        let PbChange::UpdateIdentity(c) = change else {
            return None;
        };
        let subject = identity::verify_document(c.document.as_ref()?)
            .ok()?
            .identity_key;
        let listed = self.listed_devices(&subject);
        Some((subject, self.revoked_count(&subject), listed))
    }

    /// The devices `member`'s document lists, without those it revokes.
    fn listed_devices(&self, member: &PublicKey) -> BTreeSet<PublicKey> {
        let Some(m) = self.members.get(member) else {
            return BTreeSet::new();
        };
        let document = m.identity.document();
        let listed = document.devices.iter().map(|d| d.device_key);
        listed.filter(|d| !document.revoked.contains(d)).collect()
    }

    fn revoked_count(&self, member: &PublicKey) -> usize {
        self.members
            .get(member)
            .map_or(0, |m| m.identity.document().revoked.len())
    }

    // -- Queries -----------------------------------------------------------

    pub fn is_member(&self, identity: &PublicKey) -> bool {
        self.members.contains_key(identity)
    }

    /// Whether messages sent under a timer may be here still at `now` (Unix
    /// seconds), so that nothing is sent by an app that knows no timers. Of
    /// the log alone, whatever single messages say.
    pub fn has_timed_messages(&self, now: u64) -> bool {
        self.message_timer != 0 || now < self.timed_until
    }

    /// Whether `who` may set how long messages stay.
    pub fn may_set_timer(&self, who: &PublicKey) -> bool {
        self.sets_timer(who, 0) && self.require(who, Permissions::MANAGE_SERVER).is_ok()
    }

    /// Whether the message timer an entry of `author` sets counts: off, or
    /// in its limits, and in a group its owner's.
    fn sets_timer(&self, author: &PublicKey, seconds: u32) -> bool {
        (seconds == 0 || MESSAGE_TIMER.contains(&seconds))
            && (self.kind != pb::SpaceKind::Group || self.acts_as_owner(author))
    }

    /// Whether this key holds the owner's powers. A disputed owner keeps
    /// the owner's place, so the community still has one, but cannot act
    /// as owner: whoever else holds its recovery key must gain nothing.
    pub fn acts_as_owner(&self, identity: &PublicKey) -> bool {
        *identity == self.owner && !self.disputed.contains_key(identity)
    }

    /// Whether `member` could own the community at `time`: a person here,
    /// not timed out, whose key was never disputed (one invited again after
    /// a dispute would hold the owner's place without its powers).
    pub fn may_own(&self, member: &PublicKey, time: u64) -> bool {
        !self.is_conversation()
            && *member != self.owner
            && !self.disputed.contains_key(member)
            && self
                .members
                .get(member)
                .is_some_and(|m| m.bot.is_none() && m.timeout_until <= time)
    }

    /// Whether `author`'s offer of the community at `time` stands: made by
    /// the owner, to someone who may own it, with `order` from the owner's
    /// recovery key, or taking an offer back.
    fn offer_stands(
        &self,
        author: &PublicKey,
        to: &[u8],
        order: Option<&Signed>,
        time: u64,
    ) -> bool {
        self.acts_as_owner(author)
            && !self.is_conversation()
            && (to.is_empty()
                || key(to).is_ok_and(|to| {
                    self.may_own(&to, time) && order.is_some_and(|o| self.orders(o, &to))
                }))
    }

    /// Whether `order` is the owner's recovery key's to offer the community
    /// to `to` now.
    fn orders(&self, order: &Signed, to: &PublicKey) -> bool {
        let recovery = self.members[&self.owner].identity.recovery();
        recovery.sign_key.verify(Purpose::HandOver, order).is_ok()
            && order.body == self.hand_over(to).encode_to_vec()
    }

    fn hand_over(&self, to: &PublicKey) -> pb::HandOver {
        pb::HandOver {
            root_hash: self.root_hash.to_vec(),
            from: self.owner.to_vec(),
            to: to.to_vec(),
            after: self.offer_changed,
        }
    }

    /// The owner's offer of the community to `to`, which their `recovery`
    /// key signs; `None` where it isn't the one the log knows them by.
    pub fn offer(&self, recovery: &RecoveryKey, to: &PublicKey) -> Option<pb::SetCommunity> {
        let signing = recovery.signing_key();
        let known = self.members.get(&self.owner)?.identity.recovery();
        (signing.public() == known.sign_key).then(|| pb::SetCommunity {
            offer_to: Some(to.to_vec()),
            offer_order: Some(signing.sign(Purpose::HandOver, self.hand_over(to).encode_to_vec())),
            ..Default::default()
        })
    }

    /// Position of a member's highest role; the owner is above everyone.
    fn rank(&self, member: &PublicKey) -> usize {
        if self.acts_as_owner(member) {
            return usize::MAX;
        }
        let Some(m) = self.members.get(member) else {
            return 0;
        };
        self.role_order
            .iter()
            .rposition(|id| m.roles.contains(id))
            .unwrap_or(0)
    }

    fn role_rank(&self, role: Id) -> Option<usize> {
        self.role_order.iter().position(|&id| id == role)
    }

    /// A member's community-level permissions.
    pub fn base_permissions(&self, member: &PublicKey) -> Permissions {
        let Some(m) = self.members.get(member) else {
            return Permissions::NONE;
        };
        if m.bot.is_some() {
            return Permissions::NONE;
        }
        let roles: Vec<_> = m
            .roles
            .iter()
            .filter_map(|id| self.roles.get(id))
            .map(|r| r.permissions)
            .collect();
        permissions::base(
            self.acts_as_owner(member),
            self.roles[&EVERYONE].permissions,
            &roles,
        )
    }

    /// The overwrites that apply to a channel: its category's while synced.
    pub fn overwrites_of<'a>(&'a self, channel: &'a Channel) -> &'a BTreeMap<Subject, Overwrite> {
        match channel.category.and_then(|c| self.categories.get(&c)) {
            Some(category) if channel.synced => &category.overwrites,
            _ => &channel.overwrites,
        }
    }

    /// A member's permissions in one channel, at time `now` (for timeouts).
    pub fn channel_permissions(&self, member: &PublicKey, channel: Id, now: u64) -> Permissions {
        let (Some(m), Some(c)) = (self.members.get(member), self.channels.get(&channel)) else {
            return Permissions::NONE;
        };
        // A bot holds its grant and nothing else: roles, @everyone and
        // overwrites neither widen nor narrow it.
        if let Some(bot) = &m.bot {
            let granted = bot.grants.get(&channel).copied().unwrap_or_default();
            return if m.timeout_until > now {
                granted.minus(Permissions::TIMEOUT_REVOKES)
            } else {
                granted
            };
        }
        self.member_permissions(member, self.overwrites_of(c), now)
    }

    /// A person's permissions wherever `overwrites` apply, at time `now`.
    fn member_permissions(
        &self,
        member: &PublicKey,
        overwrites: &BTreeMap<Subject, Overwrite>,
        now: u64,
    ) -> Permissions {
        let Some(m) = self.members.get(member) else {
            return Permissions::NONE;
        };
        let get = |s: Subject| overwrites.get(&s).copied().unwrap_or_default();
        permissions::in_channel(&Evaluation {
            is_owner: self.acts_as_owner(member),
            everyone: self.roles[&EVERYONE].permissions,
            roles: m
                .roles
                .iter()
                .filter_map(|id| self.roles.get(id))
                .map(|r| r.permissions)
                .collect(),
            everyone_overwrite: get(Subject::Role(EVERYONE)),
            role_overwrites: m.roles.iter().map(|&id| get(Subject::Role(id))).collect(),
            member_overwrite: get(Subject::Member(*member)),
            timed_out: m.timeout_until > now,
            unverified: self.is_unverified(member, now),
        })
    }

    /// What a member holding `role` and no other could do in one channel,
    /// with nothing set for them alone.
    pub fn role_permissions(&self, role: Id, channel: Id) -> Permissions {
        self.channels.get(&channel).map_or(Permissions::NONE, |c| {
            self.lone_role_permissions(role, self.overwrites_of(c))
        })
    }

    /// The same wherever `overwrites` apply.
    fn lone_role_permissions(
        &self,
        role: Id,
        overwrites: &BTreeMap<Subject, Overwrite>,
    ) -> Permissions {
        let Some(r) = self.roles.get(&role) else {
            return Permissions::NONE;
        };
        let get = |id| overwrites.get(&Subject::Role(id)).copied();
        let held = role != EVERYONE;
        permissions::in_channel(&Evaluation {
            is_owner: false,
            everyone: self.roles[&EVERYONE].permissions,
            roles: held.then_some(r.permissions).into_iter().collect(),
            everyone_overwrite: get(EVERYONE).unwrap_or_default(),
            role_overwrites: held.then(|| get(role)).flatten().into_iter().collect(),
            member_overwrite: Overwrite::default(),
            timed_out: false,
            unverified: false,
        })
    }

    /// Whether the verification level still holds a member back at `now`:
    /// they may read but not send, speak or share video. The owner and
    /// members holding any role are exempt. Under [`Verification::Wait`]
    /// this counts from the join entry's own time; a server also counts
    /// from when it stored the join, which a joiner can't backdate. A bot,
    /// which an admin added, is exempt too.
    pub fn is_unverified(&self, member: &PublicKey, now: u64) -> bool {
        let Some(m) = self.members.get(member) else {
            return false;
        };
        if self.acts_as_owner(member) || !m.roles.is_empty() || m.bot.is_some() {
            return false;
        }
        match self.verification {
            Verification::None => false,
            Verification::Wait => m.joined_at.saturating_add(VERIFICATION_WAIT_SECONDS) > now,
            Verification::Approval => !m.approved,
        }
    }

    /// The sequence of the join entry a [`Verification::Wait`] counts
    /// from for `member`, where the level holds them back at all: a
    /// server also counts the wait from when it stored that entry, which
    /// the joiner can't backdate as they can the entry's own time.
    pub fn wait_counts_from(&self, member: &PublicKey) -> Option<u64> {
        let m = self.members.get(member)?;
        (self.verification == Verification::Wait
            && !self.acts_as_owner(member)
            && m.roles.is_empty()
            && m.bot.is_none())
        .then_some(m.joined_sequence)
    }

    /// Checks an entry's moderation fields against their limits, and that
    /// a conversation's settings change only its name. These are judged
    /// only where an entry is made (the server taking a submission, an app
    /// before signing one): replay skips a moderation field that breaks
    /// them, as releases that predate the field do, and takes a
    /// conversation's other settings, as every release does, so every
    /// version agrees on which entries stand, whichever version stored
    /// them. A names key that breaks its rules is refused here alone for the
    /// same reason. Everything else about the entry is [`Community::apply`]'s.
    pub fn check_new(&self, signed: &Signed) -> Result<(), EntryError> {
        // Every field, those too that replay would pass over. A founding
        // entry, which is not checked here, may hold one.
        let entry =
            CommunityEntry::decode(signed.body.as_slice()).map_err(|_| EntryError::Malformed)?;
        if let Some(PbChange::EditChannel(c)) = &entry.change
            && c.signed_until.is_some()
        {
            return Err(EntryError::Invalid("no channel asks who sends"));
        }
        if let Some(PbChange::DeleteMessage(c)) = &entry.change
            && message_number(&c.message_id).is_none()
        {
            return Err(EntryError::Invalid("no message has this number"));
        }
        if matches!(
            entry.change,
            Some(
                PbChange::CreateWebhook(_)
                    | PbChange::RotateWebhook(_)
                    | PbChange::DeleteWebhook(_)
            )
        ) {
            return Err(EntryError::Invalid("there are no webhooks"));
        }
        self.check_settings(signed)?;
        self.check_commitment(signed)?;
        self.check_step(signed)
    }

    /// Refuses a new entry whose commitment is none, and one that is there for
    /// nothing else where the member key is bound: it would only make the log
    /// longer.
    fn check_commitment(&self, signed: &Signed) -> Result<(), EntryError> {
        let (entry, author) = open_entry(signed)?;
        let binds = matches!(entry.change, Some(PbChange::BindIdentity(_)));
        match entry.identity_commitment.len() {
            0 if !binds => Ok(()),
            32 if !binds || !self.bound.contains_key(&author) => Ok(()),
            32 => Err(EntryError::Invalid("the key is bound already")),
            _ => Err(EntryError::Invalid("a commitment has 32 bytes")),
        }
    }

    /// Refuses a new entry whose names key replay would pass over.
    fn check_step(&self, signed: &Signed) -> Result<(), EntryError> {
        let (entry, author) = open_entry(signed)?;
        let (Some(step), Some(change)) = (&entry.names_key, &entry.change) else {
            return Ok(());
        };
        let counts = self.is_member(&author)
            && self
                .with_change(&author, change, entry.created_at)?
                .take_step(&author, step, entry.created_at);
        if counts {
            Ok(())
        } else {
            Err(EntryError::Invalid(
                "a new names key comes from a member who stays one, with four older ones at most",
            ))
        }
    }

    fn check_settings(&self, signed: &Signed) -> Result<(), EntryError> {
        let (entry, author) = open_entry(signed)?;
        match &entry.change {
            Some(PbChange::SetCommunity(c)) => {
                // A group's members may all hold Manage Server, to name
                // it, which must not let one of them have its messages
                // expire: whatever isn't its name is refused, a setting
                // added later too.
                if self.is_conversation() {
                    let naming = pb::SetCommunity {
                        name: c.name.clone(),
                        sealed_name: c.sealed_name.clone(),
                        names_key_id: c.names_key_id.clone(),
                        message_timer_seconds: c.message_timer_seconds,
                        ..Default::default()
                    };
                    if *c != naming {
                        return Err(EntryError::Invalid(
                            "only a community has settings besides its name and message timer",
                        ));
                    }
                }
                if let Some(seconds) = c.message_timer_seconds
                    && !self.sets_timer(&author, seconds)
                {
                    return Err(EntryError::Invalid(
                        if seconds == 0 || MESSAGE_TIMER.contains(&seconds) {
                            "only the group's owner sets how long messages stay"
                        } else {
                            "messages disappear after a day at the least, a year at the most"
                        },
                    ));
                }
                if c.verification_level.is_some_and(|l| level_of(l).is_none()) {
                    return Err(EntryError::Invalid("unknown verification level"));
                }
                if let Some(rules) = &c.automod {
                    self.check_automod(rules)?;
                }
                if let Some(to) = &c.offer_to {
                    if !self.acts_as_owner(&author) {
                        return Err(EntryError::Invalid(
                            "only the owner can hand over the community",
                        ));
                    }
                    if !to.is_empty() && !self.may_own(&key(to)?, entry.created_at) {
                        return Err(EntryError::Invalid(
                            "only a member who isn't a bot, timed out or disputed can own the community",
                        ));
                    }
                    if !self.offer_stands(&author, to, c.offer_order.as_ref(), entry.created_at) {
                        return Err(EntryError::Invalid(
                            "the owner's recovery key must sign the offer as it stands now",
                        ));
                    }
                    if self.offered_to == key(to).ok() {
                        return Err(EntryError::Invalid("the offer changes nothing"));
                    }
                }
            }
            Some(PbChange::CreateChannel(c)) if c.slowmode_seconds > MAX_SLOWMODE_SECONDS => {
                return Err(EntryError::Limit("slow mode"));
            }
            Some(PbChange::EditChannel(c))
                if c.slowmode_seconds.is_some_and(|s| s > MAX_SLOWMODE_SECONDS) =>
            {
                return Err(EntryError::Limit("slow mode"));
            }
            Some(PbChange::Timeout(c)) if c.approve => {
                let member = key(&c.member)?;
                if !self.approval_holds(&member, c.until, entry.created_at) {
                    return Err(EntryError::Invalid(
                        "only a member who isn't approved or timed out can be approved",
                    ));
                }
                check_text(&c.reason, 0, MAX_TOPIC, "reason")?;
            }
            Some(
                PbChange::Timeout(pb::Timeout { reason, .. })
                | PbChange::Kick(pb::Kick { reason, .. }),
            ) => {
                check_text(reason, 0, MAX_TOPIC, "reason")?;
            }
            _ => {}
        }
        self.check_timeout(&author, entry.created_at, entry.change.as_ref())?;
        Self::check_versions(entry.change.as_ref(), entry.created_at)?;
        self.check_standing(&author, &author, entry.change.as_ref())
    }

    /// Whether `member` is timed out at `time`; nobody holds the owner back.
    fn held_back(&self, member: &PublicKey, time: u64) -> bool {
        !self.acts_as_owner(member)
            && self
                .members
                .get(member)
                .is_some_and(|m| m.timeout_until > time)
    }

    /// Whether a time-out running at `time` keeps `author` from `change`: a
    /// rule the replay doesn't know, as those of
    /// [`Community::check_standing`]. Whoever went timed out joins again
    /// only once it has ended. A member timed out makes no invite and uses no
    /// permission over the community, the owner excepted; what they may still
    /// sign is what any member may about themselves, and what keeps the log
    /// or its copies going.
    fn check_timeout(
        &self,
        author: &PublicKey,
        time: u64,
        change: Option<&PbChange>,
    ) -> Result<(), EntryError> {
        if let Some(PbChange::Join(_)) = change {
            return if self
                .gone
                .get(author)
                .is_some_and(|g| g.timeout_until > time)
            {
                Err(EntryError::Invalid(
                    "a person timed out here joins again once the time-out ends",
                ))
            } else {
                Ok(())
            };
        }
        if !self.held_back(author, time) {
            return Ok(());
        }
        let theirs = match change {
            Some(
                PbChange::Leave(_)
                | PbChange::UpdateIdentity(_)
                | PbChange::BindIdentity(_)
                | PbChange::RotateIdentity(_)
                | PbChange::ChangeRecovery(_)
                | PbChange::LostBranch(_)
                // Judged by the permissions in its channel.
                | PbChange::DeleteMessage(_),
            )
            | None => true,
            // Any member's, in a conversation.
            Some(PbChange::HubMove(_) | PbChange::ReplicaSet(_)) => self.is_conversation(),
            Some(PbChange::SetNickname(c)) => c.member == author.as_bytes(),
            Some(PbChange::RevokeInvite(c)) => Hash::try_from(c.code_hash.as_slice())
                .ok()
                .and_then(|hash| self.invites.get(&hash))
                .is_some_and(|invite| invite.creator == *author),
            _ => false,
        };
        if theirs {
            Ok(())
        } else {
            Err(EntryError::Invalid(
                "a member who is timed out can't do this until the time-out ends",
            ))
        }
    }

    /// Checks an entry made before and given back now (a server restored
    /// from a backup), as `voucher`, the member vouching for it, signs: its
    /// author must have been entitled to it by the rules of
    /// [`Community::check_new`] on who may let whom in, or `voucher`,
    /// another member, must be. So nobody gets past those rules by dating
    /// an entry back and vouching for it themselves, and a log written
    /// before them is still given back by someone who manages it.
    pub fn check_vouched(&self, signed: &Signed, voucher: &PublicKey) -> Result<(), EntryError> {
        let (entry, author) = open_entry(signed)?;
        let change = entry.change.as_ref();
        Self::check_versions(change, entry.created_at)?;
        self.check_timeout(&author, entry.created_at, change)
            .or_else(|e| {
                // Whoever may lift the time-out may let through what it holds
                // back.
                let lifts = *voucher != author
                    && !self.held_back(voucher, entry.created_at)
                    && self.require(voucher, Permissions::TIMEOUT_MEMBERS).is_ok()
                    && self.require_above(voucher, &author).is_ok();
                if lifts { Ok(()) } else { Err(e) }
            })?;
        self.check_standing(&author, &author, change).or_else(|e| {
            if *voucher == author {
                return Err(e);
            }
            // A change of identity key naming a key in use here was taken
            // only by a server from before that rule; the owner may give
            // back a log holding one.
            if matches!(change, Some(PbChange::RotateIdentity(_))) && self.acts_as_owner(voucher) {
                return Ok(());
            }
            // Seeing the channel isn't enough to let others in: whoever
            // vouches for that could have done it.
            if e == EntryError::OpensHiddenChannel
                && change.is_none_or(|c| self.with_change(voucher, c, self.head_time).is_err())
            {
                return Err(e);
            }
            self.check_standing(voucher, &author, change)
        })
    }

    /// Checks an entry another member made and `voucher` passes on, as a
    /// server judges it before it takes it. Limits on moderation settings
    /// bind entries made now; one passed on was taken by its rules when
    /// made, and replay skips what breaks them. Replay takes a
    /// conversation's settings, though, and an author may vouch for a
    /// backdated entry of their own, so there the rules of
    /// [`Community::check_new`] on settings apply too.
    pub fn check_relayed(&self, signed: &Signed, voucher: &PublicKey) -> Result<(), EntryError> {
        if self.is_conversation() {
            self.check_settings(signed)?;
        }
        self.check_vouched(signed, voucher)
    }

    /// Whether `who` may let people in as `author`'s `change` does (their
    /// own, or one `who` vouches for), by rules the replay doesn't know. They bind an entry where it is made (by the
    /// server taking it, and the app before signing it): an app or server
    /// from before a rule replays entries that break it, so refusing one
    /// in the replay would part it from those that hold it.
    ///
    /// Nobody comes in by the invite of someone banned, unless who decides on
    /// bans vouches for it. A change of identity key names no other member's
    /// key, or a banned one, unless the owner vouches: the replay keeps one
    /// signed by a replaced recovery key as a dispute, which would mark that
    /// key disputed and take its holder's powers. Moving a channel between
    /// categories, or setting it to follow its category, changes who can see it
    /// as setting its overwrites does, and needs the same: Manage Roles, a
    /// place above each role and member it touches, and what it changes held.
    /// Whatever changes who can see a channel lets nobody new into one that
    /// `who` can't see.
    fn check_standing(
        &self,
        who: &PublicKey,
        author: &PublicKey,
        change: Option<&PbChange>,
    ) -> Result<(), EntryError> {
        match change {
            Some(PbChange::RotateIdentity(c)) => {
                let statement = c.statement.as_ref().ok_or(EntryError::Malformed)?;
                let named = pb::RotationStatement::decode(statement.body.as_slice())
                    .map_err(|_| EntryError::Malformed)?;
                let new = key(&named.new_identity_key)?;
                let Ok(subject) = self.member_with_key(&key(&named.old_identity_key)?) else {
                    return Ok(());
                };
                if new == subject {
                    return Ok(());
                }
                if self.members.contains_key(&new) || self.bans.contains_key(&new) {
                    return Err(EntryError::Invalid("the new key is already in use here"));
                }
                // A dispute marks the key it names disputed, which keeps its
                // holder from joining by any invite made before it: it names
                // no key a member, a bot or a rotation away (retired) ever
                // held here, and none disputed already.
                let Some(document) = c.new_document.as_ref() else {
                    return Ok(());
                };
                let Ok(seen) = identity::verify_document(document) else {
                    return Ok(());
                };
                let mut known = self.members[&subject].identity.clone();
                known.follow_recovery_changes(&seen);
                let disputes = matches!(
                    known.offer_rotation(statement),
                    Ok(identity::Change::Disputed)
                );
                if disputes
                    && (self.been_members.contains(&new) || self.disputed.contains_key(&new))
                {
                    return Err(EntryError::Invalid(
                        "a dispute names no key that was ever used here",
                    ));
                }
                Ok(())
            }
            Some(PbChange::Join(c)) => {
                let ended = invite_named(c)?
                    .and_then(|hash| self.invites.get(&hash))
                    .is_some_and(|invite| self.maker_out(invite));
                if ended
                    && !self
                        .base_permissions(who)
                        .contains(Permissions::BAN_MEMBERS)
                {
                    return Err(EntryError::Invalid("the invite is no longer valid"));
                }
                Ok(())
            }
            Some(change @ PbChange::EditChannel(c)) => {
                let Some(channel) = self.channels.get(&c.channel) else {
                    return Ok(());
                };
                let mut moved = channel.clone();
                if let Some(category) = c.category {
                    moved.category = (category != 0).then_some(category);
                }
                if let Some(synced) = c.synced_with_category {
                    moved.synced = synced;
                }
                let (before, after) = (self.overwrites_of(channel), self.overwrites_of(&moved));
                if before == after {
                    return Ok(());
                }
                self.may_set(who, before, after)?;
                self.check_hidden(who, author, change)
            }
            Some(
                change @ (PbChange::SetOverwrite(_)
                | PbChange::SetMemberRoles(_)
                | PbChange::EditRole(_)
                | PbChange::DeleteRole(_)),
            ) => self.check_hidden(who, author, change),
            _ => Ok(()),
        }
    }

    /// Whether `who` may set all that differs between `before` and `after`
    /// in one channel.
    fn may_set(
        &self,
        who: &PublicKey,
        before: &BTreeMap<Subject, Overwrite>,
        after: &BTreeMap<Subject, Overwrite>,
    ) -> Result<(), EntryError> {
        if before == after {
            return Ok(());
        }
        self.require(who, Permissions::MANAGE_ROLES)
            .map_err(|_| EntryError::OpensChannel)?;
        for subject in before.keys().chain(after.keys()) {
            let was = before.get(subject).copied().unwrap_or_default();
            let is = after.get(subject).copied().unwrap_or_default();
            if was == is {
                continue;
            }
            let changed = (was.allow.0 ^ is.allow.0) | (was.deny.0 ^ is.deny.0);
            self.require_grantable(who, Permissions::from_bits(changed))?;
            match subject {
                Subject::Role(EVERYONE) => {}
                Subject::Role(role) => self.require_role_below(who, *role)?,
                Subject::Member(member) if member == who => {}
                Subject::Member(member) => self.require_above(who, member)?,
            }
        }
        Ok(())
    }

    /// Refuses an identity document of a version after which there may be no
    /// next one ([`identity::version_leaps`]), in an entry made at `at`.
    fn check_versions(change: Option<&PbChange>, at: u64) -> Result<(), EntryError> {
        let document = match change {
            Some(PbChange::Join(c)) => &c.identity_document,
            Some(PbChange::UpdateIdentity(c)) => &c.document,
            Some(PbChange::RotateIdentity(c)) => &c.new_document,
            _ => return Ok(()),
        };
        // One that doesn't verify is the replay's to refuse.
        match document.as_ref().map(identity::verify_document) {
            Some(Ok(d)) if identity::version_leaps(d.version, at) => Err(EntryError::VersionLeaps),
            _ => Ok(()),
        }
    }

    /// Whether `author` may make `change` next, at `time`, and isn't timed
    /// out.
    pub fn takes_from(&self, author: &PublicKey, change: &PbChange, time: u64) -> bool {
        self.with_change(author, change, time).is_ok()
            && self.check_timeout(author, time, Some(change)).is_ok()
    }

    /// This state after `change` by `author`, made next at `time`.
    fn with_change(
        &self,
        author: &PublicKey,
        change: &PbChange,
        time: u64,
    ) -> Result<Self, EntryError> {
        let mut after = self.clone();
        let context = Context {
            author: *author,
            sequence: self.head_sequence + 1,
            time,
        };
        after.change(&context, change.clone())?;
        Ok(after)
    }

    /// Whether whoever made `invite` was removed or banned from this
    /// community since: it lets nobody in then. A group's invites name who
    /// they are for, whom its owner keeps out apart from who asked them in.
    pub fn maker_out(&self, invite: &Invite) -> bool {
        !self.is_conversation() && (invite.maker_removed || self.bans.contains_key(&invite.creator))
    }

    /// Ends the invites of `who`, whom others removed.
    fn end_invites_of(&mut self, who: &PublicKey) {
        for invite in self.invites.values_mut().filter(|i| i.creator == *who) {
            invite.maker_removed = true;
        }
    }

    fn check_automod(&self, rules: &pb::AutomodRules) -> Result<(), EntryError> {
        let roles: BTreeSet<Id> = self.roles.keys().copied().collect();
        let channels: BTreeSet<Id> = self.channels.keys().copied().collect();
        crate::automod::check_rules(rules, &roles, &channels)?;
        Ok(())
    }

    /// Whether a `Timeout` marked as an approval, to `until`, approves
    /// `member` at `time`: they aren't approved or timed out, and `until`
    /// is the past time an approval carries (1, or 2 where theirs is 1).
    fn approval_holds(&self, member: &PublicKey, until: u64, time: u64) -> bool {
        self.members.get(member).is_some_and(|m| {
            let expected = if m.timeout_until == 1 { 2 } else { 1 };
            !m.approved && m.timeout_until <= time && until == expected
        })
    }

    /// The automod rule matching a text a member sent in a channel, if
    /// any; see [`crate::automod::check`]. Members holding Manage
    /// Messages there are exempt.
    pub fn automod_match(&self, sender: &PublicKey, channel: Id, text: &str) -> Option<&str> {
        if self.automod.is_empty()
            || self
                .channel_permissions(sender, channel, 0)
                .contains(Permissions::MANAGE_MESSAGES)
        {
            return None;
        }
        let roles = self
            .members
            .get(sender)
            .map(|m| m.roles.clone())
            .unwrap_or_default();
        crate::automod::check(&self.automod, channel, &roles, text)
    }

    /// Seconds a member must still wait before sending in `channel`, the
    /// last text of theirs there having been stored at `last_sent`; 0
    /// when they may send. Members holding Manage Messages or Manage
    /// Channels there are exempt.
    pub fn slowmode_wait(&self, member: &PublicKey, channel: Id, last_sent: u64, now: u64) -> u64 {
        let Some(c) = self.channels.get(&channel) else {
            return 0;
        };
        if c.slowmode_seconds == 0 || self.slowmode_exempt(member, channel, now) {
            return 0;
        }
        // One stored later than now is from before a clock was set back: it
        // would hold them back until that time comes again.
        if last_sent > now {
            return 0;
        }
        (last_sent + u64::from(c.slowmode_seconds)).saturating_sub(now)
    }

    /// Whether slow mode never holds `member` back in `channel`.
    pub fn slowmode_exempt(&self, member: &PublicKey, channel: Id, now: u64) -> bool {
        self.channel_permissions(member, channel, now)
            .intersects(Permissions::MANAGE_MESSAGES | Permissions::MANAGE_CHANNELS)
    }

    /// Whether @everyone, with no other role, may view a channel: such a
    /// channel hides nothing from any person (bots hold only their grants:
    /// see [`Community::hides_from_a_bot`]).
    pub fn everyone_may_view(&self, channel: Id) -> bool {
        let Some(c) = self.channels.get(&channel) else {
            return false;
        };
        let overwrites = self.overwrites_of(c);
        permissions::in_channel(&Evaluation {
            is_owner: false,
            everyone: self.roles[&EVERYONE].permissions,
            roles: vec![],
            everyone_overwrite: overwrites
                .get(&Subject::Role(EVERYONE))
                .copied()
                .unwrap_or_default(),
            role_overwrites: vec![],
            member_overwrite: Overwrite::default(),
            timed_out: false,
            unverified: false,
        })
        .contains(Permissions::VIEW_CHANNEL)
    }

    /// The members who may view a channel: the readers of its encryption
    /// group. Timeouts do not change who may read.
    pub fn channel_viewers(&self, channel: Id) -> BTreeSet<PublicKey> {
        self.members
            .keys()
            .filter(|m| {
                self.channel_permissions(m, channel, 0)
                    .contains(Permissions::VIEW_CHANNEL)
            })
            .copied()
            .collect()
    }

    /// Roles in display order, highest first, with their members.
    pub fn roles_highest_first(&self) -> impl Iterator<Item = (Id, &Role)> {
        self.role_order
            .iter()
            .rev()
            .map(move |id| (*id, &self.roles[id]))
    }

    // -- Applying changes --------------------------------------------------

    fn require_member(&self, who: &PublicKey) -> Result<(), EntryError> {
        if self.members.contains_key(who) {
            Ok(())
        } else {
            Err(EntryError::NotAMember)
        }
    }

    fn require(&self, who: &PublicKey, permission: Permissions) -> Result<(), EntryError> {
        self.require_member(who)?;
        if self.base_permissions(who).contains(permission) {
            Ok(())
        } else {
            Err(EntryError::NotPermitted)
        }
    }

    /// The author may act on `target` only if their highest role is above
    /// the target's highest role; nobody acts on the owner but the owner.
    fn require_above(&self, author: &PublicKey, target: &PublicKey) -> Result<(), EntryError> {
        if *target == self.owner && !self.acts_as_owner(author) {
            return Err(EntryError::Hierarchy);
        }
        if self.acts_as_owner(author) || self.rank(author) > self.rank(target) {
            Ok(())
        } else {
            Err(EntryError::Hierarchy)
        }
    }

    /// Whether `author` may act on `target`, by rank alone.
    pub fn stands_above(&self, author: &PublicKey, target: &PublicKey) -> bool {
        self.require_above(author, target).is_ok()
    }

    fn require_role_below(&self, author: &PublicKey, role: Id) -> Result<(), EntryError> {
        let rank = self.role_rank(role).ok_or(EntryError::NotFound("role"))?;
        if self.acts_as_owner(author) || self.rank(author) > rank {
            Ok(())
        } else {
            Err(EntryError::Hierarchy)
        }
    }

    /// Nobody may grant a permission they do not hold themselves.
    fn require_grantable(
        &self,
        author: &PublicKey,
        granted: Permissions,
    ) -> Result<(), EntryError> {
        if self.base_permissions(author).contains(granted) {
            Ok(())
        } else {
            Err(EntryError::NotPermitted)
        }
    }

    fn check_capacity(&self) -> Result<(), EntryError> {
        if self.channels.len() + self.categories.len() >= MAX_CHANNELS_AND_CATEGORIES {
            return Err(EntryError::Limit("channels and categories"));
        }
        Ok(())
    }

    /// Whether there was one; its channels keep the overwrites they had
    /// through it.
    fn drop_category(&mut self, id: Id) -> bool {
        let Some(category) = self.categories.remove(&id) else {
            return false;
        };
        let channels = self.channels.values_mut();
        for channel in channels.filter(|ch| ch.category == Some(id)) {
            if channel.synced {
                channel.overwrites = category.overwrites.clone();
            }
            channel.category = None;
            channel.synced = false;
        }
        true
    }

    fn drop_role(&mut self, id: Id) {
        self.roles.remove(&id);
        self.role_order.retain(|&role| role != id);
        for member in self.members.values_mut() {
            member.roles.remove(&id);
        }
        let subject = Subject::Role(id);
        for channel in self.channels.values_mut() {
            channel.overwrites.remove(&subject);
        }
        for category in self.categories.values_mut() {
            category.overwrites.remove(&subject);
        }
    }

    fn change(&mut self, cx: &Context, change: PbChange) -> Result<Effect, EntryError> {
        let author = cx.author;
        self.check_bot_author(&author, &change)?;
        match change {
            PbChange::Found(_) => Err(EntryError::NotFounding),
            PbChange::AddBot(c) => self.add_bot(cx, c),
            PbChange::EditBot(c) => self.edit_bot(cx, c),
            PbChange::RemoveBot(c) => self.remove_bot(cx, c),
            // Webhook entries, in older logs alone: replayed as
            // nothing, and refused as new ones ([`Community::check_new`]).
            PbChange::CreateWebhook(_)
            | PbChange::RotateWebhook(_)
            | PbChange::DeleteWebhook(_) => Ok(Effect::None),
            PbChange::SetCommunity(c) => {
                self.require(&author, Permissions::MANAGE_SERVER)?;
                if let Some(name) = &c.name {
                    check_text(name, 1, MAX_NAME, "name")?;
                }
                if let Some(icon) = &c.icon
                    && !(icon.is_empty() || icon.len() == 32)
                {
                    return Err(EntryError::Invalid("an icon is a 32-byte blob hash"));
                }
                let policy = match c.join_policy {
                    None => None,
                    Some(p) => Some(match pb::JoinPolicy::try_from(p) {
                        Ok(pb::JoinPolicy::InviteOnly) => JoinPolicy::InviteOnly,
                        Ok(pb::JoinPolicy::Open) => JoinPolicy::Open,
                        Err(_) => return Err(EntryError::Invalid("unknown join policy")),
                    }),
                };
                if let Some(name) = c.name {
                    self.name = name;
                    self.sealed_name = c.sealed_name.unwrap_or_default();
                }
                if self.names_key_id.is_none() {
                    self.names_key_id = c.names_key_id.and_then(|id| id.as_slice().try_into().ok());
                    self.names_key_newest = self.names_key_id;
                    self.names_ids.extend(self.names_key_id);
                    // Nobody gone was ever given it.
                    self.names_key_due &= self.names_key_id.is_none();
                }
                if let Some(icon) = c.icon {
                    self.icon = icon;
                }
                if let Some(policy) = policy {
                    self.join_policy = policy;
                }
                if let Some(days) = c.retention_days {
                    self.retention_days = days;
                }
                // Fields that break their limits are skipped (check_new).
                if let Some(seconds) = c.message_timer_seconds
                    && self.sets_timer(&author, seconds)
                {
                    if self.message_timer != 0 {
                        let last = cx.time.saturating_add(self.message_timer.into());
                        self.timed_until = self.timed_until.max(last);
                    }
                    self.message_timer = seconds;
                }
                if let Some(level) = c.verification_level.and_then(level_of)
                    && !self.is_conversation()
                {
                    if level == Verification::Approval && self.verification != level {
                        self.members.values_mut().for_each(|m| m.approved = true);
                    }
                    self.verification = level;
                }
                if let Some(rules) = c.automod
                    && self.check_automod(&rules).is_ok()
                {
                    self.automod = rules.rules;
                }
                if let Some(to) = c.offer_to
                    && self.offer_stands(&author, &to, c.offer_order.as_ref(), cx.time)
                {
                    self.offered_to = key(&to).ok();
                    self.offer_changed = cx.sequence;
                }
                Ok(Effect::None)
            }
            PbChange::CreateCategory(c) => {
                self.require(&author, Permissions::MANAGE_CHANNELS)?;
                check_text(&c.name, 1, MAX_NAME, "name")?;
                self.check_capacity()?;
                self.categories.insert(
                    cx.sequence,
                    Category {
                        name: c.name,
                        sealed_name: c.sealed_name,
                        position: c.position,
                        overwrites: BTreeMap::new(),
                    },
                );
                Ok(Effect::None)
            }
            PbChange::EditCategory(c) => {
                self.require(&author, Permissions::MANAGE_CHANNELS)?;
                if let Some(name) = &c.name {
                    check_text(name, 1, MAX_NAME, "name")?;
                }
                let category = self
                    .categories
                    .get_mut(&c.category)
                    .ok_or(EntryError::NotFound("category"))?;
                if let Some(name) = c.name {
                    category.name = name;
                    category.sealed_name = c.sealed_name.unwrap_or_default();
                }
                if let Some(position) = c.position {
                    category.position = position;
                }
                Ok(Effect::None)
            }
            PbChange::DeleteCategory(c) => {
                self.require(&author, Permissions::MANAGE_CHANNELS)?;
                if !self.drop_category(c.category) {
                    return Err(EntryError::NotFound("category"));
                }
                Ok(Effect::None)
            }
            PbChange::CreateChannel(c) => {
                self.require(&author, Permissions::MANAGE_CHANNELS)?;
                check_text(&c.name, 1, MAX_NAME, "name")?;
                check_text(&c.topic, 0, MAX_TOPIC, "topic")?;
                self.check_capacity()?;
                let kind = match pb::ChannelKind::try_from(c.kind) {
                    Ok(pb::ChannelKind::Text) => ChannelKind::Text,
                    Ok(pb::ChannelKind::Voice) => ChannelKind::Voice,
                    Err(_) => return Err(EntryError::Invalid("unknown channel kind")),
                };
                let category = match c.category {
                    0 => None,
                    id if self.categories.contains_key(&id) => Some(id),
                    _ => return Err(EntryError::NotFound("category")),
                };
                self.channels.insert(
                    cx.sequence,
                    Channel {
                        forum: c.forum && kind == ChannelKind::Text,
                        library: c.library && !c.forum && kind == ChannelKind::Text,
                        tags: Vec::new(),
                        kind,
                        name: c.name,
                        topic: c.topic,
                        sealed_name: c.sealed_name,
                        sealed_topic: c.sealed_topic,
                        category,
                        position: c.position,
                        synced: category.is_some(),
                        overwrites: BTreeMap::new(),
                        slowmode_seconds: if c.slowmode_seconds <= MAX_SLOWMODE_SECONDS {
                            c.slowmode_seconds
                        } else {
                            0
                        },
                    },
                );
                Ok(Effect::ChannelsChanged(vec![cx.sequence]))
            }
            PbChange::EditChannel(c) => {
                // An entry of an earlier version may set `signed_until`,
                // which changes nothing. Who moderates the channel could
                // write one that sets nothing else.
                let signed_alone = pb::EditChannel {
                    channel: c.channel,
                    signed_until: c.signed_until,
                    ..Default::default()
                };
                let moderated = c.signed_until.is_some()
                    && c == signed_alone
                    && self
                        .channel_permissions(&author, c.channel, cx.time)
                        .contains(Permissions::MANAGE_MESSAGES);
                if !moderated {
                    self.require(&author, Permissions::MANAGE_CHANNELS)?;
                }
                if let Some(name) = &c.name {
                    check_text(name, 1, MAX_NAME, "name")?;
                }
                if let Some(topic) = &c.topic {
                    check_text(topic, 0, MAX_TOPIC, "topic")?;
                }
                let category = match c.category {
                    None => None,
                    Some(0) => Some(None),
                    Some(id) if self.categories.contains_key(&id) => Some(Some(id)),
                    Some(_) => return Err(EntryError::NotFound("category")),
                };
                let conversation = self.is_conversation();
                let channel = self
                    .channels
                    .get_mut(&c.channel)
                    .ok_or(EntryError::NotFound("channel"))?;
                if let Some(tags) = &c.tags {
                    check_tags(channel, &tags.tags)?;
                }
                if c.signed_until.is_some() && (conversation || channel.kind != ChannelKind::Text) {
                    return Err(EntryError::Invalid(
                        "only a community's text channel had `signed_until`",
                    ));
                }
                let access_before = (channel.category, channel.synced);
                if let Some(name) = c.name {
                    channel.name = name;
                    channel.sealed_name = c.sealed_name.unwrap_or_default();
                }
                if let Some(topic) = c.topic {
                    channel.topic = topic;
                    channel.sealed_topic = c.sealed_topic.unwrap_or_default();
                }
                if let Some(tags) = c.tags {
                    channel.tags = tags
                        .tags
                        .into_iter()
                        .map(|t| Tag {
                            id: t.id,
                            name: t.name,
                            sealed_name: t.sealed_name,
                        })
                        .collect();
                }
                if let Some(position) = c.position {
                    channel.position = position;
                }
                if let Some(category) = category {
                    channel.category = category;
                }
                if let Some(synced) = c.synced_with_category {
                    channel.synced = synced;
                }
                if let Some(seconds) = c.slowmode_seconds
                    && seconds <= MAX_SLOWMODE_SECONDS
                {
                    channel.slowmode_seconds = seconds;
                }
                if channel.category.is_none() {
                    channel.synced = false;
                }
                let changed = access_before != (channel.category, channel.synced);
                Ok(if changed {
                    Effect::ChannelsChanged(vec![c.channel])
                } else {
                    Effect::None
                })
            }
            PbChange::DeleteChannel(c) => {
                self.require(&author, Permissions::MANAGE_CHANNELS)?;
                self.channels
                    .remove(&c.channel)
                    .ok_or(EntryError::NotFound("channel"))?;
                self.drop_grants(c.channel);
                Ok(Effect::ChannelsChanged(vec![]))
            }
            PbChange::CreateRole(c) => {
                self.require(&author, Permissions::MANAGE_ROLES)?;
                check_text(&c.name, 1, MAX_NAME, "name")?;
                if self.roles.len() >= MAX_ROLES {
                    return Err(EntryError::Limit("roles"));
                }
                let permissions = Permissions::from_bits(c.permissions);
                self.require_grantable(&author, permissions)?;
                self.roles.insert(
                    cx.sequence,
                    Role {
                        name: c.name,
                        sealed_name: c.sealed_name,
                        color: c.color,
                        permissions,
                        hoist: c.hoist,
                        mentionable: c.mentionable,
                    },
                );
                // New roles start just above @everyone.
                self.role_order.insert(1, cx.sequence);
                Ok(Effect::None)
            }
            PbChange::EditRole(c) => {
                self.require(&author, Permissions::MANAGE_ROLES)?;
                self.require_role_below(&author, c.role)?;
                if let Some(name) = &c.name {
                    if c.role == EVERYONE {
                        return Err(EntryError::Invalid("@everyone cannot be renamed"));
                    }
                    check_text(name, 1, MAX_NAME, "name")?;
                }
                let permissions = c.permissions.map(Permissions::from_bits);
                if let Some(p) = permissions {
                    let current = self.roles[&c.role].permissions;
                    self.require_grantable(&author, p.minus(current))?;
                }
                let role = self
                    .roles
                    .get_mut(&c.role)
                    .ok_or(EntryError::NotFound("role"))?;
                if let Some(name) = c.name {
                    role.name = name;
                    role.sealed_name = c.sealed_name.unwrap_or_default();
                }
                if let Some(color) = c.color {
                    role.color = color;
                }
                if let Some(p) = permissions {
                    role.permissions = p;
                }
                if let Some(hoist) = c.hoist {
                    role.hoist = hoist;
                }
                if let Some(mentionable) = c.mentionable {
                    role.mentionable = mentionable;
                }
                Ok(if permissions.is_some() {
                    Effect::AccessChanged
                } else {
                    Effect::None
                })
            }
            PbChange::DeleteRole(c) => {
                self.require(&author, Permissions::MANAGE_ROLES)?;
                if c.role == EVERYONE {
                    return Err(EntryError::Invalid("@everyone cannot be deleted"));
                }
                self.require_role_below(&author, c.role)?;
                self.drop_role(c.role);
                Ok(Effect::AccessChanged)
            }
            PbChange::MoveRole(c) => {
                self.require(&author, Permissions::MANAGE_ROLES)?;
                if c.role == EVERYONE {
                    return Err(EntryError::Invalid("@everyone cannot be moved"));
                }
                self.require_role_below(&author, c.role)?;
                let target = c.position as usize;
                if target < 1 || target >= self.role_order.len() {
                    return Err(EntryError::Invalid("position out of range"));
                }
                // The role must stay below the author after the move.
                if !self.acts_as_owner(&author) && target >= self.rank(&author) {
                    return Err(EntryError::Hierarchy);
                }
                self.role_order.retain(|&id| id != c.role);
                self.role_order.insert(target, c.role);
                Ok(Effect::None)
            }
            PbChange::SetMemberRoles(c) => {
                self.require(&author, Permissions::MANAGE_ROLES)?;
                let member = key(&c.member)?;
                self.require_member(&member)?;
                if self.is_bot(&member) {
                    return Err(EntryError::Invalid("a bot's grants are set with EditBot"));
                }
                let wanted: BTreeSet<Id> = c.roles.into_iter().collect();
                if wanted.contains(&EVERYONE) {
                    return Err(EntryError::Invalid("@everyone is implicit"));
                }
                let current = self.members[&member].roles.clone();
                if wanted == current {
                    return Err(EntryError::Invalid("the roles change nothing"));
                }
                for role in wanted.symmetric_difference(&current) {
                    self.require_role_below(&author, *role)?;
                }
                for role in wanted.difference(&current) {
                    self.require_grantable(&author, self.roles[role].permissions)?;
                }
                if member != author {
                    self.require_above(&author, &member)?;
                }
                self.members.get_mut(&member).expect("checked").roles = wanted;
                Ok(Effect::MemberChanged(member))
            }
            PbChange::SetOverwrite(c) => {
                let allow = Permissions::from_bits(c.allow);
                let deny = Permissions::from_bits(c.deny);
                if !allow.minus(Permissions::CHANNEL).is_empty()
                    || !deny.minus(Permissions::CHANNEL).is_empty()
                {
                    return Err(EntryError::Invalid(
                        "overwrites hold channel permissions only",
                    ));
                }
                if allow.0 & deny.0 != 0 {
                    return Err(EntryError::Invalid(
                        "a permission cannot be both allowed and denied",
                    ));
                }
                self.require(&author, Permissions::MANAGE_ROLES)?;
                self.require_grantable(&author, allow.union(deny))?;
                let subject = match c.subject.ok_or(EntryError::Malformed)? {
                    pb::set_overwrite::Subject::Role(role) => {
                        self.require_role_below(&author, role).or_else(|e| {
                            // Anyone allowed to manage roles may set @everyone's overwrite.
                            if role == EVERYONE { Ok(()) } else { Err(e) }
                        })?;
                        Subject::Role(role)
                    }
                    pb::set_overwrite::Subject::Member(m) => {
                        let member = key(&m)?;
                        self.require_member(&member)?;
                        if self.is_bot(&member) {
                            return Err(EntryError::Invalid("a bot's grants are set with EditBot"));
                        }
                        if member != author {
                            self.require_above(&author, &member)?;
                        }
                        Subject::Member(member)
                    }
                };
                let target = c.target.ok_or(EntryError::Malformed)?;
                let overwrites = match target {
                    pb::set_overwrite::Target::Channel(id) => {
                        let channel = self
                            .channels
                            .get_mut(&id)
                            .ok_or(EntryError::NotFound("channel"))?;
                        // Editing a synced channel's overwrites un-syncs it,
                        // starting from the category's.
                        if channel.synced {
                            let inherited = channel
                                .category
                                .and_then(|c| self.categories.get(&c))
                                .map(|c| c.overwrites.clone())
                                .unwrap_or_default();
                            channel.overwrites = inherited;
                            channel.synced = false;
                        }
                        &mut channel.overwrites
                    }
                    pb::set_overwrite::Target::Category(id) => {
                        &mut self
                            .categories
                            .get_mut(&id)
                            .ok_or(EntryError::NotFound("category"))?
                            .overwrites
                    }
                };
                if allow.is_empty() && deny.is_empty() {
                    overwrites.remove(&subject);
                } else {
                    overwrites.insert(subject, Overwrite { allow, deny });
                }
                // The channels that take these overwrites: the one named, or the
                // category's synced channels.
                Ok(Effect::ChannelsChanged(match target {
                    pb::set_overwrite::Target::Channel(id) => vec![id],
                    pb::set_overwrite::Target::Category(id) => self
                        .channels
                        .iter()
                        .filter(|(_, ch)| ch.synced && ch.category == Some(id))
                        .map(|(&ch, _)| ch)
                        .collect(),
                }))
            }
            PbChange::CreateInvite(c) => {
                self.require(&author, Permissions::CREATE_INVITE)?;
                let hash: Hash = c
                    .code_hash
                    .as_slice()
                    .try_into()
                    .map_err(|_| EntryError::Malformed)?;
                if self.invites.contains_key(&hash) {
                    return Err(EntryError::Invalid("invite already exists"));
                }
                // A server keeping a copy reads the log: an invite it could
                // take for itself must prove its code rather than reveal it.
                if !self.is_conversation()
                    && !self.replica_servers.is_empty()
                    && c.invitee.is_empty()
                    && c.code_key.is_empty()
                {
                    return Err(EntryError::Invalid(
                        "while servers keep copies, an invite for anyone needs a code key",
                    ));
                }
                self.invites.insert(
                    hash,
                    Invite {
                        creator: author,
                        expires_at: c.expires_at,
                        max_uses: c.max_uses,
                        uses: 0,
                        revoked: false,
                        maker_removed: false,
                        created: cx.sequence,
                        invitee: (!c.invitee.is_empty())
                            .then(|| key(&c.invitee))
                            .transpose()?,
                        code_key: (!c.code_key.is_empty())
                            .then(|| key(&c.code_key))
                            .transpose()?,
                    },
                );
                Ok(Effect::None)
            }
            PbChange::RevokeInvite(c) => {
                let hash: Hash = c
                    .code_hash
                    .as_slice()
                    .try_into()
                    .map_err(|_| EntryError::Malformed)?;
                self.require_member(&author)?;
                let invite = self
                    .invites
                    .get(&hash)
                    .ok_or(EntryError::NotFound("invite"))?;
                if invite.revoked {
                    return Err(EntryError::Invalid("the invite is already revoked"));
                }
                if invite.creator != author {
                    self.require(&author, Permissions::MANAGE_SERVER)?;
                }
                self.invites.get_mut(&hash).expect("checked").revoked = true;
                // Its link may hold the names key.
                self.names_key_due = true;
                Ok(Effect::None)
            }
            PbChange::Join(c) => {
                if self.members.contains_key(&author) {
                    return Err(EntryError::Invalid("already a member"));
                }
                if self.bans.contains_key(&author) {
                    return Err(EntryError::Invalid("banned"));
                }
                if self.retired.contains(&author) {
                    return Err(EntryError::Invalid("this key was rotated away from"));
                }
                if self.removed_bots.contains(&author) {
                    return Err(EntryError::Invalid("a removed bot can't join as a person"));
                }
                if self.members.len() >= self.member_limit() {
                    return Err(EntryError::Limit("members"));
                }
                let document = c.identity_document.as_ref().ok_or(EntryError::Malformed)?;
                let identity = KnownIdentity::first_seen(document)?;
                if identity.current_key() != author {
                    return Err(EntryError::Invalid("the document is for another identity"));
                }
                let disputed_at = self.disputed.get(&author).copied();
                let invite = if let Some(hash) = invite_named(&c)? {
                    let invite = self
                        .invites
                        .get(&hash)
                        .ok_or(EntryError::NotFound("invite"))?;
                    // An invite with a code key is joined only by proving
                    // the code, so the log never holds a code anyone
                    // reading it could join with again.
                    match invite.code_key {
                        Some(_) if c.code_proof.is_empty() => {
                            return Err(EntryError::Invalid(
                                "this invite's code is proven, never shown",
                            ));
                        }
                        Some(code_key) => {
                            let proof = Signed {
                                body: invite_proof_body(&self.root_hash, &author, &self.head_hash),
                                signature: c.code_proof.clone(),
                                second: Vec::new(),
                            };
                            code_key.verify(Purpose::InviteProof, &proof).map_err(|_| {
                                EntryError::Invalid("the invite proof doesn't verify")
                            })?;
                        }
                        None if c.invite_code.is_empty() => {
                            return Err(EntryError::Invalid(
                                "this invite has no code key to prove",
                            ));
                        }
                        None => {}
                    }
                    if invite.revoked
                        || (invite.expires_at != 0 && cx.time > invite.expires_at)
                        || (invite.max_uses != 0 && invite.uses >= invite.max_uses)
                    {
                        return Err(EntryError::Invalid("the invite is no longer valid"));
                    }
                    if disputed_at.is_some_and(|at| invite.created <= at) {
                        return Err(EntryError::Identity(IdentityError::Disputed));
                    }
                    if invite.invitee.is_some_and(|invitee| invitee != author) {
                        return Err(EntryError::Invalid("the invite is for someone else"));
                    }
                    Some(hash)
                } else {
                    if disputed_at.is_some() {
                        return Err(EntryError::Identity(IdentityError::Disputed));
                    }
                    if self.join_policy != JoinPolicy::Open {
                        return Err(EntryError::Invalid("this community needs an invite"));
                    }
                    None
                };
                if let Some(hash) = invite {
                    self.invites.get_mut(&hash).expect("checked").uses += 1;
                }
                self.been_members.insert(author);
                let gone = self.gone.remove(&author);
                let since = self.failed_over_at.filter(|_| self.failover_base.is_some());
                if since.is_some_and(|since| gone.is_some_and(|gone| gone.removed_at > since)) {
                    self.let_in_again.insert(cx.sequence);
                }
                self.members.insert(
                    author,
                    Member {
                        roles: BTreeSet::new(),
                        nickname: String::new(),
                        sealed_nickname: Vec::new(),
                        joined_at: cx.time,
                        joined_sequence: cx.sequence,
                        timeout_until: 0,
                        identity,
                        approved: false,
                        bot: None,
                    },
                );
                Ok(Effect::MemberJoined(author))
            }
            PbChange::Leave(_) => {
                self.require_member(&author)?;
                if author == self.owner && !self.is_conversation() {
                    return Err(EntryError::Invalid("the owner cannot leave"));
                }
                let effect = self.drop_member(author, false, cx.time);
                if author == self.owner {
                    self.pass_ownership();
                }
                Ok(effect)
            }
            PbChange::Kick(c) => {
                let member = key(&c.member)?;
                if member == author {
                    return Err(EntryError::Invalid("cannot kick yourself"));
                }
                self.require(&author, Permissions::KICK_MEMBERS)?;
                self.require_member(&member)?;
                self.require_above(&author, &member)?;
                let effect = self.drop_member(member, false, cx.time);
                self.removed_by_others(&member, cx.sequence);
                self.end_invites_of(&member);
                Ok(effect)
            }
            PbChange::Ban(c) => {
                let member = key(&c.member)?;
                self.require(&author, Permissions::BAN_MEMBERS)?;
                check_text(&c.reason, 0, MAX_TOPIC, "reason")?;
                if member == author {
                    return Err(EntryError::Invalid("cannot ban yourself"));
                }
                if self.members.contains_key(&member) {
                    self.require_above(&author, &member)?;
                } else if member == self.owner {
                    return Err(EntryError::Hierarchy);
                }
                let effect = self.drop_member(member, true, cx.time);
                self.removed_by_others(&member, cx.sequence);
                self.end_invites_of(&member);
                // They may have been given the names key without joining.
                self.names_key_due = true;
                self.bans.insert(member, c.reason);
                if c.sealed_reason.is_empty() {
                    self.sealed_ban_reasons.remove(&member);
                } else {
                    self.sealed_ban_reasons.insert(member, c.sealed_reason);
                }
                if self.failed_over_at.is_some() {
                    for more in self.keys_known(&member) {
                        self.bans_key_too(&member, more);
                    }
                }
                self.banned_anew(&member);
                Ok(effect)
            }
            PbChange::Unban(c) => {
                let member = key(&c.member)?;
                self.require(&author, Permissions::BAN_MEMBERS)?;
                self.bans
                    .remove(&member)
                    .ok_or(EntryError::NotFound("ban"))?;
                self.sealed_ban_reasons.remove(&member);
                if let Some(gone) = self.gone.get_mut(&member) {
                    gone.timeout_until = 0;
                }
                if self.failed_over_at.is_some() {
                    for key in self.keys_known(&member) {
                        self.bans.remove(&key);
                        self.sealed_ban_reasons.remove(&key);
                        self.unbanned.insert(key);
                    }
                }
                Ok(Effect::None)
            }
            PbChange::Timeout(c) => {
                let member = key(&c.member)?;
                self.require(&author, Permissions::TIMEOUT_MEMBERS)?;
                self.require_member(&member)?;
                self.require_above(&author, &member)?;
                // An approval that doesn't hold reads as the plain timeout
                // releases before approvals read it as (check_new).
                let approve = c.approve && self.approval_holds(&member, c.until, cx.time);
                let target = self.members.get_mut(&member).expect("checked");
                if target.timeout_until == c.until {
                    return Err(EntryError::Invalid("the timeout changes nothing"));
                }
                target.timeout_until = c.until;
                if approve {
                    target.approved = true;
                }
                Ok(Effect::None)
            }
            PbChange::SetNickname(c) => {
                let member = key(&c.member)?;
                self.require_member(&member)?;
                check_text(&c.nickname, 0, MAX_NICKNAME, "nickname")?;
                if member == author {
                    self.require(&author, Permissions::CHANGE_NICKNAME)?;
                } else {
                    self.require(&author, Permissions::MANAGE_NICKNAMES)?;
                    self.require_above(&author, &member)?;
                }
                let target = self.members.get_mut(&member).expect("checked");
                // The plain value alone decides, as in replays from before
                // sealed names: a writer gives a sealed nickname the other
                // placeholder (`names::other_placeholder`).
                if target.nickname == c.nickname {
                    return Err(EntryError::Invalid("the nickname changes nothing"));
                }
                target.nickname = c.nickname;
                target.sealed_nickname = c.sealed_nickname;
                Ok(Effect::None)
            }
            PbChange::DeleteMessage(c) => {
                self.require_member(&author)?;
                if !self
                    .channel_permissions(&author, c.channel, cx.time)
                    .contains(Permissions::MANAGE_MESSAGES)
                {
                    return Err(EntryError::NotPermitted);
                }
                if c.message_id.is_empty() || c.message_id.len() > 64 {
                    return Err(EntryError::Malformed);
                }
                Ok(Effect::MessageDeleted {
                    channel: c.channel,
                    message_id: c.message_id,
                })
            }
            PbChange::RotateIdentity(c) => {
                let statement = c.statement.as_ref().ok_or(EntryError::Malformed)?;
                let document = c.new_document.as_ref().ok_or(EntryError::Malformed)?;
                let named = pb::RotationStatement::decode(statement.body.as_slice())
                    .map_err(|_| EntryError::Malformed)?;
                // Whoever lost their old key posts with the new one.
                if author.as_bytes().as_slice() != named.new_identity_key.as_slice() {
                    self.require_member(&author)?;
                }
                let subject = self.member_with_key(&key(&named.old_identity_key)?)?;
                let mut known = self.members[&subject].identity.clone();
                // A recovery-key change made before the rotation is carried
                // by the new document; the rotation is signed by its key.
                known.follow_recovery_changes(&identity::verify_document(document)?);
                match known.offer_rotation(statement)? {
                    identity::Change::Rotated { old, new } => {
                        if self.members.contains_key(&new)
                            || self.bans.contains_key(&new)
                            || self.disputed.contains_key(&new)
                            || self.retired.contains(&new)
                        {
                            return Err(EntryError::Invalid("the new key is already in use here"));
                        }
                        known.offer_document(document)?;
                        self.rekey(old, new, known, cx.time);
                        Ok(Effect::IdentityRotated { old, new })
                    }
                    identity::Change::Disputed => {
                        // The conflicting key is the other holder's.
                        self.disputed
                            .insert(key(&named.new_identity_key)?, cx.sequence);
                        Ok(self.remove_disputed(subject, known, cx))
                    }
                    _ => Err(EntryError::Invalid("the rotation changes nothing")),
                }
            }
            PbChange::ChangeRecovery(c) => {
                self.require_member(&author)?;
                let statement = c.statement.as_ref().ok_or(EntryError::Malformed)?;
                let named = pb::RecoveryChange::decode(statement.body.as_slice())
                    .map_err(|_| EntryError::Malformed)?;
                let subject = self.member_with_key(&key(&named.identity_key)?)?;
                let mut known = self.members[&subject].identity.clone();
                match known.offer_recovery_change(statement)? {
                    identity::Change::RecoveryChanged => {
                        self.members
                            .get_mut(&subject)
                            .expect("found above")
                            .identity = known;
                        Ok(Effect::None)
                    }
                    identity::Change::Disputed => Ok(self.remove_disputed(subject, known, cx)),
                    _ => Err(EntryError::Invalid("the recovery change changes nothing")),
                }
            }
            PbChange::UpdateIdentity(c) => {
                self.require_member(&author)?;
                let document = c.document.as_ref().ok_or(EntryError::Malformed)?;
                let subject = identity::verify_document(document)?.identity_key;
                let member = self
                    .members
                    .get_mut(&subject)
                    .ok_or(EntryError::NotFound("member"))?;
                let mut known = member.identity.clone();
                match known.offer_document(document)? {
                    identity::Change::Updated => {
                        member.identity = known;
                        Ok(Effect::MemberChanged(subject))
                    }
                    _ => Err(EntryError::Invalid("the document changes nothing")),
                }
            }
            // Only its commitment counts (`bind`).
            PbChange::BindIdentity(_) => {
                self.require_member(&author)?;
                Ok(Effect::None)
            }
            PbChange::HubMove(c) => {
                let community = !self.is_conversation();
                if community {
                    self.require(&author, Permissions::MANAGE_SERVER)?;
                } else {
                    // Any member may move a conversation: it has no admins,
                    // and any member may need to rescue it from a hub gone
                    // bad.
                    self.require_member(&author)?;
                }
                if c.base_sequence.checked_add(1) != Some(cx.sequence) {
                    return Err(EntryError::Invalid("a move builds on the entry before it"));
                }
                let domain = Host::parse(&c.to_domain)
                    .map_err(|_| EntryError::Invalid("a move names a server by its domain"))?;
                if community {
                    match pb::MoveReason::try_from(c.reason) {
                        Ok(pb::MoveReason::Manual | pb::MoveReason::Failover) => {}
                        Ok(pb::MoveReason::Placement) => {
                            return Err(EntryError::Invalid(
                                "a community moves only by hand or by failover",
                            ));
                        }
                        Err(_) => return Err(EntryError::Malformed),
                    }
                    // A move never starts a copy: the new hub already keeps a
                    // complete one for the network. A failover's exemption
                    // below counts all people, as for a conversation, not
                    // only those who may manage the server.
                    if !self.replica_servers.contains(&domain) {
                        return Err(EntryError::Invalid(
                            "a community moves only to a server keeping its copy",
                        ));
                    }
                }
                let exempt = match pb::MoveReason::try_from(c.reason) {
                    Ok(pb::MoveReason::Manual | pb::MoveReason::Placement) => {
                        if !c.reachability.is_empty() {
                            return Err(EntryError::Invalid(
                                "only a failover carries reachability reports",
                            ));
                        }
                        false
                    }
                    Ok(pb::MoveReason::Failover) => {
                        let reporters =
                            self.reporters(&author, &domain, cx.time, &c.reachability)?;
                        reporters * 2 > self.people()
                    }
                    Err(_) => return Err(EntryError::Malformed),
                };
                if c.space == 0 {
                    // Space 0 is a server's own community.
                    return Err(EntryError::Invalid("a moved space is never 0"));
                }
                let hub = Hub {
                    domain,
                    space: c.space,
                };
                if self.hub.as_ref() == Some(&hub) {
                    return Err(EntryError::Invalid("the space is already there"));
                }
                let failover = c.reason == pb::MoveReason::Failover as i32;
                let base = failover.then(|| {
                    // With the split before it, as what its losing side
                    // carried of that one replays as it did there.
                    let mut base = self.clone();
                    if let Some(before) = &mut base.failover_base {
                        Arc::make_mut(before).forget_split();
                    }
                    if let Some(carried) = &mut base.carried {
                        Arc::make_mut(carried).forget_splits();
                    }
                    Arc::new(base)
                });
                self.failover_base = base;
                self.carried = { self.carried.take() }
                    .and_then(|carried| match failover {
                        true => Some(carried.at_next_split()),
                        false => carried.at_planned_move(),
                    })
                    .map(Arc::new);
                self.let_in_again.clear();
                self.unbanned.clear();
                self.hub = Some(hub.clone());
                self.hub_moved_at = Some(cx.sequence);
                if failover {
                    self.failed_over_at = Some(cx.sequence);
                }
                self.hub_move_exempt = exempt;
                Ok(Effect::HubMoved(hub))
            }
            PbChange::LostBranch(c) => {
                // Any member: what it carries gives nobody more.
                self.require_member(&author)?;
                if self.forgot_split {
                    self.inexact = true;
                    return Ok(Effect::None);
                }
                self.carry_lost(&c.entries, cx.time, &author)?;
                Ok(Effect::AccessChanged)
            }
            PbChange::TakeOver(c) => {
                self.require_member(&author)?;
                if self.offered_to != Some(author) || key(&c.from)? != self.owner {
                    return Err(EntryError::Invalid(
                        "the owner doesn't offer you the community, or not any more",
                    ));
                }
                if !self.may_own(&author, cx.time) {
                    return Err(EntryError::Invalid(
                        "a member who is timed out can't take over the community",
                    ));
                }
                self.owner = author;
                self.offered_to = None;
                self.taken_over_at = Some(cx.time);
                // As its founder: handing it on later holds nobody back as a
                // new member.
                self.members.get_mut(&author).expect("checked").approved = true;
                Ok(Effect::AccessChanged)
            }
            PbChange::ReplicaSet(c) => {
                if self.is_conversation() {
                    // As for a move: a conversation has no admins.
                    self.require_member(&author)?;
                } else {
                    self.require(&author, Permissions::MANAGE_SERVER)?;
                }
                let on = match pb::ReplicaHomes::try_from(c.homes) {
                    Ok(pb::ReplicaHomes::On) => true,
                    Ok(pb::ReplicaHomes::Off) => false,
                    _ => return Err(EntryError::Malformed),
                };
                if on && !self.is_conversation() {
                    // Each of a community's many homes would learn its
                    // membership.
                    return Err(EntryError::Invalid(
                        "a community keeps no copies on its members' servers",
                    ));
                }
                if !c.add.is_empty()
                    && !self.is_conversation()
                    && !self.revealing_invites(cx.time).is_empty()
                {
                    return Err(EntryError::Invalid(
                        "revoke the invites for anyone that reveal their code before servers keep copies",
                    ));
                }
                let named = |d: &String| {
                    Host::parse(d).map_err(|_| {
                        EntryError::Invalid("copies are kept on servers named by domain")
                    })
                };
                let mut servers = self.replica_servers.clone();
                for removed in &c.remove {
                    let removed = named(removed)?;
                    if !self.is_conversation()
                        && self.hub.as_ref().is_some_and(|h| h.domain == removed)
                    {
                        // The community's hub serves it from that copy.
                        return Err(EntryError::Invalid(
                            "the community's server keeps its copy while it is the hub",
                        ));
                    }
                    if !servers.remove(&removed) {
                        return Err(EntryError::Invalid(
                            "only a server keeping copies is removed",
                        ));
                    }
                }
                for added in &c.add {
                    let added = named(added)?;
                    if !servers.insert(added) {
                        return Err(EntryError::Invalid(
                            "a server is added only while it keeps no copies",
                        ));
                    }
                }
                if servers.len() > MAX_REPLICA_SERVERS {
                    return Err(EntryError::Invalid("copies are kept on at most 16 servers"));
                }
                if on == self.replicas_on_homes && servers == self.replica_servers {
                    return Err(EntryError::Invalid("the copies change nothing"));
                }
                self.replicas_on_homes = on;
                self.replica_servers = servers;
                Ok(Effect::ReplicasChanged)
            }
        }
    }

    /// The live invites, at `time`, that name no invitee and have no code
    /// key: a `Join` would reveal their code to whoever reads the log.
    pub fn revealing_invites(&self, time: u64) -> Vec<Hash> {
        self.invites
            .iter()
            .filter(|(_, i)| {
                !i.revoked
                    && i.reveals()
                    && (i.expires_at == 0 || time <= i.expires_at)
                    && (i.max_uses == 0 || i.uses < i.max_uses)
            })
            .map(|(hash, _)| *hash)
            .collect()
    }

    /// The members who are people, not bots: those a failover's
    /// reachability reports count.
    fn people(&self) -> usize {
        self.members.values().filter(|m| m.bot.is_none()).count()
    }

    /// Checks a failover's reachability reports against this state (the
    /// one the move builds on) and the move's time: each signed by a
    /// different member, for this conversation, naming a hub other than
    /// `to`, out of reach for 15 minutes or more, and fresh; the signer's
    /// own among them. The number of members who reported.
    ///
    /// Only people report: a bot runs no app that watches the hub, and
    /// counting bots would leave a community with as many bots as people
    /// unable to reach a majority, while letting one bot owner's keys
    /// stand in for the people who could not reach the hub.
    fn reporters(
        &self,
        signer: &PublicKey,
        to: &Host,
        time: u64,
        reports: &[Signed],
    ) -> Result<usize, EntryError> {
        if reports.len() > self.people() {
            return Err(EntryError::Invalid(
                "a failover carries a report per member at most",
            ));
        }
        let mut seen = BTreeSet::new();
        for signed in reports {
            let report = verify_reachability(self, signed)?;
            if !seen.insert(report.member) {
                return Err(EntryError::Invalid(
                    "a failover carries one report per member",
                ));
            }
            let current = self.hub.as_ref().map(|h| &h.domain);
            if report.hub == *to || current.is_some_and(|h| *h != report.hub) {
                return Err(EntryError::Invalid(
                    "a reachability report names the hub the conversation leaves",
                ));
            }
            if report.at < report.since.saturating_add(FAILOVER_AFTER_SECONDS) {
                return Err(EntryError::Invalid(
                    "a failover waits until the hub was out of reach for 15 minutes",
                ));
            }
            if report.at > time.saturating_add(REPORT_SKEW_SECONDS)
                || report.at.saturating_add(REPORT_FRESH_SECONDS) < time
            {
                return Err(EntryError::Invalid("a reachability report is out of date"));
            }
        }
        if !seen.contains(signer) {
            return Err(EntryError::Invalid(
                "a failover carries its signer's own report",
            ));
        }
        Ok(seen.len())
    }

    fn removed_by_others(&mut self, who: &PublicKey, sequence: u64) {
        if let Some(gone) = self.gone.get_mut(who) {
            gone.removed_at = sequence;
        }
    }

    /// Takes `who` out of the members at `time`, noting what outlasts it.
    fn remove_member(&mut self, who: &PublicKey, time: u64) -> Option<Member> {
        let member = self.members.remove(who)?;
        self.names_key_due = true;
        if self.offered_to == Some(*who) {
            self.offered_to = None;
        }
        let document = member.identity.document();
        let listed = document.devices.iter().map(|d| d.device_key);
        self.gone.insert(
            *who,
            Gone {
                until: time,
                timeout_until: member.timeout_until,
                devices: listed.filter(|d| document.device(d).is_ok()).collect(),
                removed_at: 0,
            },
        );
        Some(member)
    }

    /// Whether the log shows `device` as `identity`'s when a message the
    /// server dates `at` was sent: a member's document lists it unrevoked,
    /// so a device its owner revoked (lost or stolen) speaks for them no
    /// more, or that of someone gone did, and they went no earlier than
    /// `at`, give or take what clocks may differ by.
    pub fn sender_known(&self, identity: &PublicKey, device: &PublicKey, at: u64) -> bool {
        if let Some(member) = self.members.get(identity) {
            return member.identity.document().device(device).is_ok();
        }
        self.gone.get(identity).is_some_and(|gone| {
            gone.devices.contains(device) && at <= gone.until.saturating_add(CLOCKS_DIFFER_SECONDS)
        })
    }

    /// Ownership of a conversation its owner left passes to the member who
    /// joined first; with nobody left, the space is empty and awaits
    /// deletion.
    fn pass_ownership(&mut self) {
        if let Some((&next, _)) = self.members.iter().min_by_key(|(_, m)| m.joined_sequence) {
            self.owner = next;
        }
    }

    /// Roles some overwrite here denies anything to.
    fn denying_roles(&self) -> BTreeSet<Id> {
        self.channels
            .values()
            .map(|c| &c.overwrites)
            .chain(self.categories.values().map(|c| &c.overwrites))
            .flat_map(|o| o.iter())
            .filter_map(|(subject, o)| match subject {
                Subject::Role(id) if !o.deny.is_empty() => Some(*id),
                _ => None,
            })
            .collect()
    }

    /// Moves a member, their roles, overwrites, ownership and the invites
    /// they created from an old identity key to a new one, and retires the
    /// old key.
    fn rekey(&mut self, old: PublicKey, new: PublicKey, known: KnownIdentity, time: u64) {
        self.retired.insert(old);
        self.renamed.note(old, new);
        if let Some(mut member) = self.remove_member(&old, time) {
            member.identity = known;
            self.been_members.insert(new);
            self.members.insert(new, member);
        }
        if self.owner == old {
            self.owner = new;
            // The offer names the old key.
            self.offered_to = None;
        }
        let (old_subject, new_subject) = (Subject::Member(old), Subject::Member(new));
        let move_overwrite = |overwrites: &mut BTreeMap<Subject, Overwrite>| {
            if let Some(o) = overwrites.remove(&old_subject) {
                overwrites.insert(new_subject, o);
            }
        };
        self.channels
            .values_mut()
            .for_each(|c| move_overwrite(&mut c.overwrites));
        self.categories
            .values_mut()
            .for_each(|c| move_overwrite(&mut c.overwrites));
        for invite in self.invites.values_mut().filter(|i| i.creator == old) {
            invite.creator = new;
        }
    }

    /// The member here who goes by `holder` since `changes` of their keys,
    /// which this record doesn't hold: each signed by the recovery key that
    /// was theirs then, as [`RotateIdentity`](pb::RotateIdentity) entries are,
    /// and the last to `holder`. Changes from before this record are passed
    /// over.
    pub fn member_behind(
        &self,
        holder: &PublicKey,
        changes: &[pb::RotateIdentity],
    ) -> Option<PublicKey> {
        let since = changes.iter().enumerate().find_map(|(at, change)| {
            let old = key_replaced(change)?;
            self.is_member(&old).then_some((at, old))
        });
        let (at, member) = since?;
        let mut known = self.members[&member].identity.clone();
        let mut now = member;
        for change in &changes[at..] {
            let document = identity::verify_document(change.new_document.as_ref()?).ok()?;
            known.follow_recovery_changes(&document);
            match known.offer_rotation(change.statement.as_ref()?).ok()? {
                identity::Change::Rotated { old, new } if old == now => now = new,
                _ => return None,
            }
        }
        let used = self.members.contains_key(&now)
            || self.bans.contains_key(&now)
            || self.disputed.contains_key(&now)
            || self.retired.contains(&now);
        (now == *holder && !used).then_some(member)
    }

    /// The member whose identity has, or once had, this key. Statements
    /// name the key they act on, so finding their subject needs no
    /// signature checks; the subject's own rules then verify the statement.
    pub fn member_with_key(&self, identity_key: &PublicKey) -> Result<PublicKey, EntryError> {
        if self.members.contains_key(identity_key) {
            return Ok(*identity_key);
        }
        self.members
            .iter()
            .find(|(_, m)| m.identity.key_history().contains(identity_key))
            .map(|(k, _)| *k)
            .ok_or(EntryError::NotFound("member"))
    }

    /// A disputed identity loses its roles and membership, deterministically
    /// on every replay; its keys may join again only by an invite created
    /// after this point. A disputed owner keeps the owner's place, so the
    /// community still has one, but loses its roles and every owner power
    /// ([`Community::acts_as_owner`]); clients show the dispute from the
    /// stored identity.
    fn remove_disputed(&mut self, member: PublicKey, known: KnownIdentity, cx: &Context) -> Effect {
        for key in known.key_history() {
            self.disputed.insert(key, cx.sequence);
        }
        if member == self.owner {
            let m = self
                .members
                .get_mut(&member)
                .expect("the owner is a member");
            m.roles.clear();
            m.identity = known;
            self.offered_to = None;
            self.names_key_due = true;
        } else {
            self.remove_member(&member, cx.time);
        }
        Effect::IdentityDisputed(member)
    }
}

struct Context {
    author: PublicKey,
    sequence: u64,
    time: u64,
}

/// Signs an attestation of the head a member holds.
pub fn sign_attestation(member: &SigningKey, community: &Community, now: u64) -> Signed {
    let attestation = pb::Attestation {
        root_hash: community.root_hash.to_vec(),
        head_sequence: community.head_sequence,
        head_hash: community.head_hash.to_vec(),
        created_at: now,
    };
    member.sign(Purpose::Attestation, attestation.encode_to_vec())
}

/// A verified attestation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attested {
    pub head_sequence: u64,
    pub head_hash: Hash,
    pub created_at: u64,
}

/// The key a move to a new one replaces, as its statement says.
pub fn key_replaced(change: &pb::RotateIdentity) -> Option<PublicKey> {
    let statement = change.statement.as_ref()?;
    let named = pb::RotationStatement::decode(statement.body.as_slice()).ok()?;
    PublicKey::from_bytes(&named.old_identity_key).ok()
}

/// Verifies an attestation by a member of `community`.
pub fn verify_attestation(
    community: &Community,
    signer: &PublicKey,
    signed: &Signed,
) -> Result<Attested, EntryError> {
    verify_head(Purpose::Attestation, community, signer, signed)
}

/// Signs a vouch: that the entry at `sequence` with `hash` belongs to the
/// community's log, for a server that lacks it. Signed for its own
/// purpose, so a vouch for an old entry never passes as an attestation of
/// the head the member holds.
pub fn sign_vouch(
    member: &SigningKey,
    community: &Community,
    sequence: u64,
    hash: Hash,
    now: u64,
) -> Signed {
    let vouch = pb::Attestation {
        root_hash: community.root_hash.to_vec(),
        head_sequence: sequence,
        head_hash: hash.to_vec(),
        created_at: now,
    };
    member.sign(Purpose::Vouch, vouch.encode_to_vec())
}

/// Verifies a vouch by a member of `community`.
pub fn verify_vouch(
    community: &Community,
    signer: &PublicKey,
    signed: &Signed,
) -> Result<Attested, EntryError> {
    verify_head(Purpose::Vouch, community, signer, signed)
}

fn verify_head(
    purpose: Purpose,
    community: &Community,
    signer: &PublicKey,
    signed: &Signed,
) -> Result<Attested, EntryError> {
    community.require_member(signer)?;
    open_head(purpose, community, signer, signed)
}

/// As [`verify_vouch`], by anybody: whether they are a member is the
/// caller's to look at.
pub fn open_vouch(
    community: &Community,
    signer: &PublicKey,
    signed: &Signed,
) -> Result<Attested, EntryError> {
    open_head(Purpose::Vouch, community, signer, signed)
}

fn open_head(
    purpose: Purpose,
    community: &Community,
    signer: &PublicKey,
    signed: &Signed,
) -> Result<Attested, EntryError> {
    let body = signer
        .verify(purpose, signed)
        .map_err(|_| EntryError::BadSignature)?;
    let a = pb::Attestation::decode(body).map_err(|_| EntryError::Malformed)?;
    if a.root_hash != community.root_hash {
        return Err(EntryError::Invalid("attestation for another community"));
    }
    Ok(Attested {
        head_sequence: a.head_sequence,
        head_hash: a
            .head_hash
            .as_slice()
            .try_into()
            .map_err(|_| EntryError::Malformed)?,
        created_at: a.created_at,
    })
}

/// Whether an entry adds or widens a bot, which a server takes only with
/// `MOOSE_BOTS` on; removing one is always taken.
pub fn adds_bots(entry: &pb::CommunityEntry) -> bool {
    matches!(
        entry.change,
        Some(PbChange::AddBot(_) | PbChange::EditBot(_))
    )
}

/// Two entries signed by one author over the same predecessor prove that
/// author equivocated. Returns the author if so.
pub fn equivocation(a: &Signed, b: &Signed) -> Option<PublicKey> {
    let (ea, author_a) = open_entry(a).ok()?;
    let (eb, author_b) = open_entry(b).ok()?;
    (author_a == author_b
        && ea.previous_hash == eb.previous_hash
        && ea.sequence == eb.sequence
        && a.body != b.body)
        .then_some(author_a)
}

/// A verified reachability report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reachability {
    pub member: PublicKey,
    pub hub: Host,
    pub since: u64,
    pub at: u64,
}

/// Signs `member`'s report that from `since` to `at` neither their devices
/// nor their home reached `community`'s hub at `hub`.
pub fn sign_reachability(
    member: &SigningKey,
    community: &Community,
    hub: &Host,
    since: u64,
    at: u64,
) -> Signed {
    let report = pb::Reachability {
        member: member.public().to_vec(),
        root_hash: community.root_hash.to_vec(),
        hub: hub.to_string(),
        since,
        at,
    };
    member.sign(Purpose::Reachability, report.encode_to_vec())
}

/// Verifies a reachability report by a member of `community` who is a
/// person, not a bot.
pub fn verify_reachability(
    community: &Community,
    signed: &Signed,
) -> Result<Reachability, EntryError> {
    let report =
        pb::Reachability::decode(signed.body.as_slice()).map_err(|_| EntryError::Malformed)?;
    let member = key(&report.member)?;
    community.require_member(&member)?;
    // Only people report; see `Community::reporters`.
    if community.members[&member].bot.is_some() {
        return Err(EntryError::Invalid("a bot sends no reachability report"));
    }
    member
        .verify(Purpose::Reachability, signed)
        .map_err(|_| EntryError::BadSignature)?;
    if report.root_hash != community.root_hash {
        return Err(EntryError::Invalid("a report for another conversation"));
    }
    let hub = Host::parse(&report.hub)
        .map_err(|_| EntryError::Invalid("a report names the hub by its domain"))?;
    Ok(Reachability {
        member,
        hub,
        since: report.since,
        at: report.at,
    })
}

/// Which side of a split a conversation or community follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Ours,
    Theirs,
}

/// Settles a split of a conversation's or community's log after the entry
/// `at_fork` replays to: two branches, each the entries after it, that
/// differ at their first. A branch that starts with a failover (a move
/// signed while its hub was out of reach, stored by a copy) wins, unless
/// it is void: its signer is not entitled to move it at the head of the
/// other branch (no member there, so the move was backdated; in a
/// community, without "Manage server" there), the other branch moved
/// by its own entries (a move made by hand or placement while the old hub
/// could be reached), or the community was handed over there, even if
/// handed back since: a backdated failover would otherwise give it back to
/// the owner before, whoever signs it, and a verdict that turned back as
/// that branch grew would have servers that hold different lengths of it
/// each give way to the other. Of two failovers, both void or neither, the
/// one whose side handed the community over wins, else the one whose entry
/// hashes lower. A branch that doesn't replay loses. None when neither
/// branch starts with a failover: a split no failover explains is an
/// equivocation, not settled here.
pub fn winning_side(at_fork: &Community, ours: &[Signed], theirs: &[Signed]) -> Option<Side> {
    struct Branch {
        head: Option<Community>,
        failover: Option<(PublicKey, Hash)>,
        moves_after: bool,
        handed_over: bool,
    }
    let branch = |entries: &[Signed]| {
        let mut state = at_fork.clone();
        let head = entries
            .iter()
            .try_for_each(|e| state.apply(e).map(|_| ()))
            .ok()
            .map(|()| state);
        let is_move = |e: &Signed| {
            open_entry(e).ok().and_then(|(e, author)| match e.change {
                Some(PbChange::HubMove(m)) => Some((author, m.reason)),
                _ => None,
            })
        };
        let failover = entries.first().and_then(|first| {
            is_move(first)
                .filter(|(_, reason)| *reason == pb::MoveReason::Failover as i32)
                .map(|(author, _)| (author, entry_hash(first)))
        });
        let skip = usize::from(failover.is_some());
        let moves_after = entries.iter().skip(skip).any(|e| is_move(e).is_some());
        let takes_over = |e: &Signed| {
            open_entry(e).is_ok_and(|(e, _)| matches!(e.change, Some(PbChange::TakeOver(_))))
        };
        Branch {
            head,
            failover,
            moves_after,
            handed_over: entries.iter().any(takes_over),
        }
    };
    let (a, b) = (branch(ours), branch(theirs));
    match (&a.head, &b.head) {
        (None, None) => return None,
        (None, Some(_)) => return a.failover.or(b.failover).map(|_| Side::Theirs),
        (Some(_), None) => return a.failover.or(b.failover).map(|_| Side::Ours),
        _ => {}
    }
    let void = |x: &Branch, other: &Branch| {
        let (signer, _) = x.failover.expect("only failovers are judged");
        let head = other.head.as_ref().expect("both replay");
        let entitled = if head.is_conversation() {
            head.is_member(&signer)
        } else {
            head.require(&signer, Permissions::MANAGE_SERVER).is_ok()
        };
        !entitled || other.moves_after || other.handed_over
    };
    match (a.failover, b.failover) {
        (None, None) => None,
        (Some(_), None) => Some(if void(&a, &b) {
            Side::Theirs
        } else {
            Side::Ours
        }),
        (None, Some(_)) => Some(if void(&b, &a) {
            Side::Ours
        } else {
            Side::Theirs
        }),
        (Some((_, ha)), Some((_, hb))) => Some(match (void(&a, &b), void(&b, &a)) {
            (false, true) => Side::Ours,
            (true, false) => Side::Theirs,
            // Else a signer could date failovers back until one hashes lower.
            _ if a.handed_over != b.handed_over => {
                if a.handed_over {
                    Side::Ours
                } else {
                    Side::Theirs
                }
            }
            _ if ha < hb => Side::Ours,
            _ => Side::Theirs,
        }),
    }
}

/// Times replaying a log the size of a year in a community of the target
/// size: `members` members with three devices each joining (an invite and
/// a join each) while 200 channels are made among them, 50 roles, 100
/// channel permission changes, and role changes up to `entries` entries
/// in all. Beyond the first year's 4,000 a usual mix follows: people who
/// come and go again, new devices, time-outs, topics and roles. It times
/// the replay alone, and the replay as a joining device does it, tracking
/// each channel's readers and what each entry changed in them, from the
/// start, from a joining device's listing, and from the head (a restored
/// device).
#[doc(hidden)]
pub fn benchmark_replay(
    members: usize,
    entries: usize,
    now_ms: &dyn Fn() -> f64,
) -> Result<ReplayBenchmark, EntryError> {
    let started = now_ms();
    let BenchmarkLog {
        log,
        state,
        owner,
        newcomer,
        newcomer_device,
        ..
    } = benchmark_log(members, entries)?;
    let device_of = |identity: &SigningKey| {
        state.members[&identity.public()]
            .identity
            .document()
            .devices[0]
            .device_key
    };
    let owner_device = device_of(&owner);
    let newcomer_device = newcomer_device.public();
    let build_ms = now_ms() - started;
    let started = now_ms();
    let replayed = Community::replay(&log).map_err(|(_, e)| e)?;
    let replay_ms = now_ms() - started;
    assert_eq!(replayed.head_hash, state.head_hash, "the replay diverged");
    let track = |tracker: crate::encryption::ReaderTracker| {
        let mut tracker = tracker;
        let started = now_ms();
        let (mut tracked, _) = Community::found(&log[0])?;
        tracker.observe(&tracked, &Effect::AccessChanged, &|_| None);
        for entry in &log[1..] {
            let applied = tracked.apply(entry)?;
            tracker.observe(&tracked, &applied.effect, &|_| None);
        }
        Ok::<_, EntryError>((now_ms() - started, tracker))
    };
    let with_history = crate::encryption::ReaderTracker::with_history;
    let (tracked_ms, tracker) = track(with_history())?;
    let (joined_ms, joined) =
        track(with_history().waiting_for(newcomer.public(), newcomer_device, 0))?;
    let (restored_ms, restored) =
        track(with_history().waiting_for(owner.public(), owner_device, state.head_sequence))?;
    assert_eq!(
        joined.readers, tracker.readers,
        "the joining device differs"
    );
    assert_eq!(
        restored.readers, tracker.readers,
        "the restored device differs"
    );
    let devices = tracker.readers.values().map(|r| r.devices.len()).max();
    Ok(ReplayBenchmark {
        entries: log.len(),
        members: replayed.members.len(),
        devices: devices.unwrap_or(0),
        build_ms,
        replay_ms,
        tracked_ms,
        joined_ms,
        restored_ms,
    })
}

/// The log [`benchmark_replay`] replays, with the keys of the person who
/// joins at its end, for an engine to replay it as that person's device.
#[doc(hidden)]
pub struct BenchmarkLog {
    pub log: Vec<Signed>,
    pub state: Community,
    pub owner: SigningKey,
    pub newcomer: SigningKey,
    pub newcomer_device: SigningKey,
    /// The newcomer's document, as it joined, and its device's certificate.
    pub newcomer_document: Signed,
    pub newcomer_certificate: Signed,
}

#[doc(hidden)]
pub fn benchmark_log(members: usize, entries: usize) -> Result<BenchmarkLog, EntryError> {
    use moose_identity::address::Address;
    use moose_identity::identity::{
        DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
    };
    const DEVICES: usize = 3;
    const CHANNELS: usize = 200;
    const FIRST_YEAR: usize = 4_000;
    let document_by =
        |key: &SigningKey, recovery: pb::RecoveryPublic, version: u64, devices: Vec<Signed>| {
            sign_document(
                key,
                &DocumentContent {
                    recovery,
                    address: Address::parse("someone@home.example").expect("a valid address"),
                    display_name: "Someone".into(),
                    devices,
                    revoked: vec![],
                    version,
                },
            )
        };
    let document_listing = |key: &SigningKey, devices: Vec<Signed>| {
        document_by(key, RecoveryKey::generate().public(), 1, devices)
    };
    let certificates = |key: &SigningKey, count: usize| {
        let certificate = |n: usize| {
            let device = SigningKey::generate().public();
            issue_device_certificate(key, device, "Device", n as u64)
        };
        (0..count).map(certificate).collect::<Vec<_>>()
    };
    let document = |key: &SigningKey| document_listing(key, certificates(key, DEVICES));
    let owner = SigningKey::generate();
    let first = sign_entry(
        &owner,
        0,
        None,
        1_000,
        PbChange::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Friends".into(),
            owner_document: Some(document(&owner)),
            kind: pb::SpaceKind::Community as i32,
        }),
    );
    let (mut state, _) = Community::found(&first)?;
    let mut log = vec![first];
    let mut add = |state: &mut Community, author: &SigningKey, change: PbChange| {
        let signed = sign_entry(
            author,
            state.head_sequence + 1,
            Some(state.head_hash),
            1_000 + 10 * log.len() as u64,
            change,
        );
        let applied = state.apply(&signed);
        log.push(signed);
        applied.map(|_| state.head_sequence)
    };
    let invite = |person: &SigningKey| {
        PbChange::CreateInvite(pb::CreateInvite {
            code_hash: invite_code_hash(&person.public().to_vec()).to_vec(),
            ..Default::default()
        })
    };
    let join = |person: &SigningKey, document: Signed| {
        PbChange::Join(pb::Join {
            invite_code: person.public().to_vec(),
            identity_document: Some(document),
            ..Default::default()
        })
    };
    let mut roles = Vec::with_capacity(50);
    for n in 0..50 {
        let role = PbChange::CreateRole(pb::CreateRole {
            name: format!("role-{n}"),
            permissions: Permissions::SEND_MESSAGES.0,
            ..Default::default()
        });
        roles.push(add(&mut state, &owner, role)?);
    }
    // Members join over the year while channels are made among them.
    let every = (members / CHANNELS).max(1);
    let mut people = Vec::with_capacity(members);
    let mut channels = Vec::with_capacity(CHANNELS);
    for n in 0..members.max(CHANNELS * every) {
        if n % every == 0 && channels.len() < CHANNELS {
            let channel = PbChange::CreateChannel(pb::CreateChannel {
                kind: pb::ChannelKind::Text as i32,
                name: format!("channel-{}", channels.len()),
                ..Default::default()
            });
            channels.push(add(&mut state, &owner, channel)?);
        }
        if n >= members {
            continue;
        }
        let person = SigningKey::generate();
        add(&mut state, &owner, invite(&person))?;
        add(&mut state, &person, join(&person, document(&person)))?;
        people.push(person);
    }
    for n in 0..100 {
        let overwrite = PbChange::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(
                channels[n % channels.len()],
            )),
            subject: Some(pb::set_overwrite::Subject::Role(roles[n % roles.len()])),
            allow: 0,
            deny: Permissions::VIEW_CHANNEL.0,
        });
        add(&mut state, &owner, overwrite)?;
    }
    let mut n = 0;
    while (state.head_sequence as usize) + 1 < entries && !people.is_empty() {
        let member = &people[n % people.len()];
        let change = PbChange::SetMemberRoles(pb::SetMemberRoles {
            member: member.public().to_vec(),
            // Each pass over the members gives each another pair.
            roles: {
                let a = n + n / people.len();
                vec![roles[a % roles.len()], roles[(a + 7) % roles.len()]]
            },
        });
        add(&mut state, &owner, change)?;
        n += 1;
        if state.head_sequence as usize >= FIRST_YEAR {
            break;
        }
    }
    let mut guest = SigningKey::generate();
    for n in 0..entries.saturating_sub(state.head_sequence as usize + 1) {
        // Another person each round of ten.
        let person = &people[n / 10 % people.len()];
        let (author, change) = match n % 10 {
            0 => {
                guest = SigningKey::generate();
                (&owner, invite(&guest))
            }
            1 => (&guest, join(&guest, document(&guest))),
            2 => (&guest, PbChange::Leave(pb::Leave {})),
            3 => {
                let known = state.members[&person.public()].identity.document();
                let version = known.version + 1;
                let recovery = pb::RecoveryPublic {
                    sign_key: known.recovery.sign_key.to_vec(),
                    seal_key: known.recovery.seal_key.to_vec(),
                };
                let devices = certificates(person, DEVICES);
                let document = document_by(person, recovery, version, devices);
                let document = Some(document);
                (
                    person,
                    PbChange::UpdateIdentity(pb::UpdateIdentity { document }),
                )
            }
            4 => {
                let timeout = pb::Timeout {
                    member: person.public().to_vec(),
                    until: state.head_time + 600,
                    ..Default::default()
                };
                (&owner, PbChange::Timeout(timeout))
            }
            5 => {
                let topic = pb::EditChannel {
                    channel: channels[n / 10 % channels.len()],
                    topic: Some(format!("What {n} is about")),
                    ..Default::default()
                };
                (&owner, PbChange::EditChannel(topic))
            }
            _ => {
                let other = n + 1 + n / 50 % (roles.len() - 1);
                let given = pb::SetMemberRoles {
                    member: people[n % people.len()].public().to_vec(),
                    roles: vec![roles[n % roles.len()], roles[other % roles.len()]],
                };
                (&owner, PbChange::SetMemberRoles(given))
            }
        };
        add(&mut state, author, change)?;
    }
    // And one more person joins at the end, with one device.
    let newcomer = SigningKey::generate();
    let newcomer_device = SigningKey::generate();
    let newcomer_certificate =
        issue_device_certificate(&newcomer, newcomer_device.public(), "Laptop", 0);
    let newcomer_document = document_listing(&newcomer, vec![newcomer_certificate.clone()]);
    add(&mut state, &owner, invite(&newcomer))?;
    add(
        &mut state,
        &newcomer,
        join(&newcomer, newcomer_document.clone()),
    )?;
    Ok(BenchmarkLog {
        log,
        state,
        owner,
        newcomer,
        newcomer_device,
        newcomer_document,
        newcomer_certificate,
    })
}

#[doc(hidden)]
#[derive(Debug)]
pub struct ReplayBenchmark {
    pub entries: usize,
    /// Members in the replayed state, the owner included.
    pub members: usize,
    /// The most devices any channel's readers hold at the end.
    pub devices: usize,
    pub build_ms: f64,
    /// Replaying the whole log from its founding entry.
    pub replay_ms: f64,
    /// The same, tracking each channel's readers from the start, as a
    /// device listed from the start does with no saved state.
    pub tracked_ms: f64,
    /// The same as a device that joins at the end does: it tracks readers
    /// only from the entry that lists it.
    pub joined_ms: f64,
    /// The same as a restored device whose groups all stand at the head
    /// does.
    pub restored_ms: f64,
}

mod carried;
mod hidden;
mod later_fields;
mod lengths;
mod onward;
mod parted;
mod shadow;
pub use carried::{Carried, Given};
pub use lengths::check_lengths;
pub use onward::{By, Onward, Stands, Undue};
pub use parted::{Lack, Lacked};
pub use shadow::{Joined, LetIn, OpenedBy, Shadow, moves_sight};

mod bots;
pub use bots::{
    Bot, Card, MAX_BOT_NAME, MAX_BOTS, MAX_COMMANDS, open_card, sign_card, valid_bot_name,
    valid_command_name,
};

#[cfg(test)]
mod tests;
