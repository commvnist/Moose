//! The signed community log and the state it replays to.
//!
//! A community is the result of applying its log, entry by entry, from the
//! owner's founding entry. [`Community::apply`] accepts an entry only if it
//! extends the head, is signed by a device of its author's, and its author was
//! entitled to make that change at that point. The server and every client run this same
//! function, so they derive the same roles, channels, members and
//! permissions, and none of them trusts another's account of it.
//!
//! Limits: names 1 to 100 characters, topics up to 1,024, what a
//! member is called up to 32, 250 roles, 500 categories and channels together, 10,000 members (2
//! in a direct conversation, 10 in a group; each refused with
//! [`EntryError::Limit`]); entries up to 16 KiB, those that bring an
//! account's steps up to 128 KiB (refused with [`EntryError::TooLarge`]).
//!
//! A member is an account, and which devices sign for it is for its chain of
//! steps to say ([`moose_identity::chain`]). `Found`, `Join` and a bot's card
//! bring the whole chain, `Account` what was added since.
//!
//! In a conversation a member may instead be a mask, which says nothing of the
//! account behind it ([`masks`]). Then every member there is one.
//!
//! A log is a community or a conversation ([`pb::SpaceKind`], set by its
//! founding entry). A conversation caps its members, and its owner may
//! leave: ownership passes to the remaining member who joined first. A
//! community's owner leaves only once another member has taken it over: the
//! owner offers it to them, and they accept by an entry of their own.
//!
//! The log is never pruned, so the entries a client sends repeatedly by
//! mistake are refused when they would change nothing: revoking a revoked
//! invite, setting the same timeout, roles or name, and an account's steps
//! that are known.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use moose_proto::Message;
use moose_proto::v1::{self as pb, CommunityEntry, Signed, community_entry::Change as PbChange};
use sha2::{Digest, Sha256};

use crate::names::{self, KeyId, MAX_OWN_NAME, OTHER_PLACEHOLDER, PLACEHOLDER, SEALED_OWN_NAME};
use crate::permissions::{self, Evaluation, Overwrite, Permissions, Standing, gives_power};
use moose_crypto::keys::{KeyError, PublicKey, Purpose, Signer, SigningKey};
use moose_identity::chain::{AccountState, Offer, StepError};

pub type Hash = [u8; 32];
/// Roles, categories and channels are named by the sequence number of the
/// entry that created them. @everyone is role 0.
pub type Id = u64;
pub const EVERYONE: Id = 0;

/// Small enough that a sealed message (64 KiB) always has room for an entry
/// that it gossips, whole.
pub const MAX_ENTRY_BYTES: usize = 16 * 1024;
/// For those that bring an account's steps: `Found`, `Join` and `Account`.
pub const MAX_STEPS_ENTRY_BYTES: usize = 128 * 1024;
const MAX_NAME: usize = 100;
const MAX_TOPIC: usize = 1024;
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
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EntryError {
    #[error("the entry could not be decoded")]
    Malformed,
    #[error("the entry is too large")]
    TooLarge,
    #[error("the signature is not that of the device named")]
    BadSignature,
    #[error("the device that signed this is not, or no longer, one of its account's")]
    UnlistedDevice,
    #[error(
        "the second signature is not by the author's password or recovery key, or their mask's root"
    )]
    NotAWay,
    #[error("this takes the author's password or recovery key as well, or their mask's root")]
    NeedsSecond,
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
    #[error("the account's newest step is dated ahead of the entry")]
    StepsAhead,
    #[error("the account's steps part from those known here")]
    StepsParted,
    #[error("the author's highest role is not above the target")]
    Hierarchy,
    #[error("no such {0}")]
    NotFound(&'static str),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("a limit was reached: {0}")]
    Limit(&'static str),
    #[error("the account's steps: {0}")]
    Steps(#[from] StepError),
    #[error("{0}")]
    Automod(#[from] crate::automod::RuleError),
}

impl EntryError {
    /// Whether this refuses, by a rule for new entries alone, an entry that
    /// releases from before the rule take. An app of one gives such an entry
    /// back where a server lacks it, and takes a plain refusal for a server
    /// hiding changes: it is told to try again later instead.
    pub fn is_later_rule(&self) -> bool {
        matches!(self, Self::OpensHiddenChannel)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
    /// The hash of the sealed name ([`hashed`]), if it is sealed.
    pub name_hash: Option<Hash>,
    pub position: i64,
    pub overwrites: BTreeMap<Subject, Overwrite>,
}

/// One of a forum's tags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// What posts name it by: not 0, and no other tag of the channel.
    pub id: u32,
    pub name: String,
    /// The hash of the sealed name ([`hashed`]), if it is sealed.
    pub name_hash: Option<Hash>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    pub kind: ChannelKind,
    pub name: String,
    pub topic: String,
    /// The hashes of the sealed name and topic ([`hashed`]), if they are
    /// sealed.
    pub name_hash: Option<Hash>,
    pub topic_hash: Option<Hash>,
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

/// What stays of a member who is gone.
#[derive(Clone, Debug)]
pub struct Gone {
    /// When they went.
    pub until: u64,
    /// When the time-out they had ends: they don't join again before
    /// ([`Community::check_new`]), unless a ban was lifted since.
    pub timeout_until: u64,
    /// Their account as it was known then: what its devices sent stays
    /// theirs, and a device taken off it doesn't bring them back.
    pub account: Behind,
    /// The sequence of the entry by which others removed them; 0 where they
    /// left.
    pub removed_at: u64,
}

#[derive(Clone, Debug)]
pub struct Member {
    pub roles: BTreeSet<Id>,
    /// What they are called here, sealed under a names key, as they gave it
    /// when they came or an entry gave it since. A bot has none until one
    /// does: until then its card says.
    pub sealed_nickname: Vec<u8>,
    /// A placeholder, or none; the name itself where a community is shown.
    pub nickname: String,
    pub joined_at: u64,
    /// The log sequence of the entry that made this member: its Found or
    /// Join. Unlike `joined_at`, which a joiner may set equal to the entry
    /// before, it orders members by when they joined.
    pub joined_sequence: u64,
    pub timeout_until: u64,
    /// The newest of their account that this log holds, or their mask.
    pub account: Behind,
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
    /// Where members go by masks, also where the maker left or got another root.
    pub maker_removed: bool,
    /// The sequence of the entry that created it.
    pub created: u64,
    /// The only identity that may join with it, when it names one.
    pub invitee: Option<PublicKey>,
    /// The key a Join's proof of the code verifies with, when the invite
    /// has one; without one, the Join reveals the code.
    pub code_key: Option<PublicKey>,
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
    MessageDeleted {
        channel: Id,
        message_id: Vec<u8>,
    },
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
    /// The id of the key that seals the names written from here on:
    /// `names_key_id` until a step names a newer one.
    pub names_key_newest: Option<KeyId>,
    /// The keys named after the first, by their check. No permission and no
    /// entry's validity hangs on them, so a release that skips them agrees
    /// on everything else.
    pub names_steps: Tracked<names::Check, NamesStep>,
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
    /// The automod rules every member's app applies ([`crate::automod`]),
    /// sealed under the names key; empty where none were ever set.
    pub sealed_automod: Vec<u8>,
    /// The same, opened: the replay can't, only an app that shows the
    /// community (`moose_e2ee::names::shown`).
    pub automod: Option<Vec<pb::AutomodRule>>,
    pub owner: PublicKey,
    /// The member the owner offers the community to: it is theirs once they
    /// sign a `TakeOver`. Gone when either of them goes.
    pub offered_to: Option<PublicKey>,
    /// The owner's password or recovery key, whichever approved that offer. It
    /// stands as long as this key is theirs.
    offered_by: Option<PublicKey>,
    /// The sequence of the last entry that made an offer or took one back.
    pub offer_changed: u64,
    /// The member who may sign a new beginning in the owner's place
    /// ([`pb::NameDeputy`]). Gone when either of them goes.
    pub deputy: Option<PublicKey>,
    /// The sequence of the last entry by which somebody was named, or nobody.
    pub deputy_changed: u64,
    /// Where the owner said last that the server is or will be
    /// ([`pb::NewAddress`]); None where it stays.
    pub new_address: Option<Addressed>,
    /// The sequence of the last entry that said so.
    pub address_changed: u64,
    /// When the owner took the community over, by their `TakeOver`'s own
    /// time; `None` for its founder.
    pub taken_over_at: Option<u64>,
    pub roles: Tracked<Id, Role>,
    /// Role ids from lowest to highest; @everyone is always first.
    pub role_order: Vec<Id>,
    pub categories: Tracked<Id, Category>,
    pub channels: Tracked<Id, Channel>,
    pub members: Tracked<PublicKey, Member>,
    pub bans: Tracked<PublicKey, String>,
    /// The reasons given for bans, removals and time-outs, by the sequence of
    /// the entry that gives each.
    pub reasons: Tracked<Id, hashed::Reason>,
    pub invites: Tracked<Hash, Invite>,
    /// Bots removed since they were last added: none of them may join as a
    /// person; only another `AddBot` brings one back.
    pub removed_bots: Tracked<PublicKey, ()>,
    /// Every account that has been a member here, the members now included.
    pub been_members: Tracked<PublicKey, ()>,
    /// Whose each device is, of the members'. None is two members': as a
    /// device agrees to each account that lists it, only its holder could
    /// make that so.
    listed: Arc<Tracked<PublicKey, PublicKey>>,
    /// Every account that was a member's and is no longer.
    pub gone: Tracked<PublicKey, Gone>,
    /// The sequence of the newest entry that may narrow what someone may
    /// send or read (a kick, ban, timeout, role or overwrite change, a
    /// channel's edit or deletion, a community setting or a device's
    /// removal), 0
    /// before any: send tokens name it and go stale once a newer one lands
    /// ([`moose_crypto::tokens`]).
    pub rights: u64,
    /// The new beginnings after the server was put back to an older state
    /// ([`beginning`]).
    begun: Arc<Vec<Begun>>,
    /// Set where the members go by masks.
    masks: Option<Arc<Masks>>,
}

/// Whether an entry of this kind may narrow what someone may send or read
/// (see [`Community::rights`]); an `Account` does only when it takes off a
/// device, which `apply` checks.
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
            | PbChange::SetCommunity(_)
            | PbChange::TakeOver(_)
    ) || matches!(change, PbChange::NewBeginning(c) if c.owner_since.is_some())
}

fn key(bytes: &[u8]) -> Result<PublicKey, EntryError> {
    PublicKey::from_bytes(bytes).map_err(|_| EntryError::Malformed)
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
        let (mut entry, author) = open_entry(signed)?;
        let Some(PbChange::Found(found)) = entry.change.take() else {
            return Err(EntryError::NotFounding);
        };
        if entry.sequence != 0 || !entry.previous_hash.is_empty() {
            return Err(EntryError::NotFounding);
        }
        check_text(&found.name, 1, MAX_NAME, "name")?;
        let kind = pb::SpaceKind::try_from(found.kind).map_err(|_| EntryError::Malformed)?;
        let (account, masks) = if found.root.is_empty() && found.devices.is_empty() {
            let account = brought(&author, None, &found.steps, entry.created_at)?;
            (Behind::Account(account), None)
        } else {
            let (mask, masks) = Self::founding_mask(&author, &found, entry.created_at)?;
            (mask, Some(Arc::new(masks)))
        };
        if account.is_bot() {
            return Err(EntryError::Invalid("a bot founds no community"));
        }
        if !account.lists(&key(&entry.device)?) {
            return Err(EntryError::UnlistedDevice);
        }
        match &masks {
            Some(_) => approved_by(&entry, Some(&author), None)?,
            None if !entry.approver.is_empty() => return Err(EntryError::NotAWay),
            None => {}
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
                sealed_nickname: found.sealed_own_name,
                joined_at: entry.created_at,
                joined_sequence: 0,
                timeout_until: 0,
                account,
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
            names_key_id: found.names_key_id.as_slice().try_into().ok(),
            names_key_newest: found.names_key_id.as_slice().try_into().ok(),
            names_steps: Tracked::holding(BTreeMap::new()),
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
            sealed_automod: Vec::new(),
            automod: None,
            owner: author,
            offered_to: None,
            offered_by: None,
            offer_changed: 0,
            deputy: None,
            deputy_changed: 0,
            new_address: None,
            address_changed: 0,
            taken_over_at: None,
            roles: Tracked::holding(roles),
            role_order: vec![EVERYONE],
            categories: Tracked::holding(BTreeMap::new()),
            channels: Tracked::holding(BTreeMap::new()),
            members: Tracked::holding(members),
            bans: Tracked::holding(BTreeMap::new()),
            reasons: Tracked::holding(BTreeMap::new()),
            invites: Tracked::holding(BTreeMap::new()),
            removed_bots: Tracked::holding(BTreeMap::new()),
            been_members: Tracked::holding(BTreeMap::from([(author, ())])),
            listed: Arc::new(Tracked::holding(BTreeMap::new())),
            gone: Tracked::holding(BTreeMap::new()),
            rights: 0,
            begun: Arc::default(),
            masks,
        };
        community.relist(&author, None);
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

    /// Checks that an entry extends the head, that a device of its author's
    /// signed it and that its author was entitled to make it; if so, applies
    /// it. One that gives power ([`gives_power`]) takes the author's second
    /// signature too, by what their password and recovery key are at this
    /// place. On error nothing changes.
    ///
    /// Times (invite expiry, timeouts) are judged by the entry's own
    /// `created_at`, which only has to not go backwards here; the server
    /// refuses to append an entry whose time is far from its own clock.
    pub fn apply(&mut self, signed: &Signed) -> Result<Applied, EntryError> {
        self.apply_as(signed, false)
    }

    /// As [`Self::apply`], as though a second signature that is missing were
    /// there: to see what would become of a change that nobody approved yet.
    /// Never for an entry that counts.
    pub fn foresee(&mut self, signed: &Signed) -> Result<Applied, EntryError> {
        self.apply_as(signed, true)
    }

    fn apply_as(&mut self, signed: &Signed, foreseen: bool) -> Result<Applied, EntryError> {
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
        if self.masks.is_some() {
            Self::check_day(entry.created_at)?;
        }
        let brings = self.check_signer(&entry, &author)?;
        let change = entry.change.ok_or(EntryError::Malformed)?;
        let context = Context {
            author,
            device: key(&entry.device)?,
            sequence: entry.sequence,
            time: entry.created_at,
            approver: match entry.approver.is_empty() {
                true => None,
                false => Some(key(&entry.approver)?),
            },
            brings,
        };
        // Nobody has power over an account where members go by masks.
        let unapproved = context.approver.is_none() && !foreseen && self.masks.is_none();
        let before = match &change {
            PbChange::Account(c) => self.members.get(&key(&c.account)?),
            _ => None,
        };
        let before = before.map(|member| member.account.clone());
        let narrows = narrows_rights(&change);
        let was_member = self.is_member(&author);
        let was = self.begin();
        let done = self.change(&context, change).and_then(|effect| {
            match unapproved && self.gave_power(&was) {
                true => Err(EntryError::NeedsSecond),
                false => Ok(effect),
            }
        });
        let effect = match done {
            Ok(effect) => effect,
            Err(e) => {
                self.undo(was);
                return Err(e);
            }
        };
        if let Some(before) = before
            && let Some(member) = self.members.get(before.id())
            && !before.devices().all(|device| member.account.lists(device))
        {
            self.rights = entry.sequence;
            self.names_key_due = true;
        }
        if narrows {
            self.rights = entry.sequence;
        }
        if let Some(step) = &entry.names_key
            && was_member
        {
            self.take_step(&author, step, entry.created_at);
        }
        let hash = entry_hash(signed);
        self.head_sequence = entry.sequence;
        self.head_hash = hash;
        self.head_time = entry.created_at;
        self.settle();
        Ok(Applied {
            sequence: entry.sequence,
            hash,
            author,
            created_at: entry.created_at,
            effect,
        })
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

    // -- Queries -----------------------------------------------------------

    pub fn is_member(&self, account: &PublicKey) -> bool {
        self.members.contains_key(account)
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

    /// Whether this account holds the owner's powers.
    pub fn acts_as_owner(&self, account: &PublicKey) -> bool {
        *account == self.owner
    }

    /// The name of the one of `rules`, this community's as opened, that matches
    /// a text a member sent in a channel, if any; see
    /// [`crate::automod::check`]. Members holding Manage Messages there are
    /// exempt.
    pub fn automod_match<'a>(
        &self,
        rules: &'a [pb::AutomodRule],
        sender: &PublicKey,
        channel: Id,
        text: &str,
    ) -> Option<&'a str> {
        if rules.is_empty()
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
        crate::automod::check(rules, channel, &roles, text)
    }

    /// Whether automod's rules are the same here and in `other`, as far as what
    /// is sealed shows, or what was opened of it.
    pub fn same_automod(&self, other: &Self) -> bool {
        self.sealed_automod == other.sealed_automod
            || (self.automod.is_some() && self.automod == other.automod)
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
}

struct Context {
    author: PublicKey,
    /// The device that signed for them.
    device: PublicKey,
    sequence: u64,
    time: u64,
    /// The author's password or recovery key, or their mask's root, where one
    /// signed as well.
    approver: Option<PublicKey>,
    /// The account or mask that the entry brings ([`Community::brings`]).
    brings: Option<Behind>,
}

/// The account of `author` that `steps`, a whole chain, begin or bring up to
/// date, where `held` is what is known of it; in an entry made at `at`.
fn brought(
    author: &PublicKey,
    held: Option<&Arc<AccountState>>,
    steps: &[Signed],
    at: u64,
) -> Result<Arc<AccountState>, EntryError> {
    let account = match held {
        None => Arc::new(AccountState::replay(steps)?),
        Some(held) => match held.offer(steps)? {
            Offer::Known => held.clone(),
            Offer::Newer(account) | Offer::Replaces(account) => Arc::new(account),
            Offer::Parted => return Err(EntryError::StepsParted),
        },
    };
    if account.account() != author {
        return Err(EntryError::Invalid("the steps are another account's"));
    }
    if account.ahead_of(at) {
        return Err(EntryError::StepsAhead);
    }
    Ok(account)
}

pub mod address;
mod apply;
pub mod beginning;
mod benchmark;
mod entry;
mod fresh;
mod grave;
pub mod hashed;
mod hidden;
mod later_fields;
mod lengths;
pub mod masks;
mod members;
mod onward;
mod parted;
mod places;
mod roles;
mod shadow;
mod undo;
pub use address::Addressed;
use apply::{check_text, level_of};
pub use beginning::{Begun, Word};
pub use benchmark::*;
pub use entry::*;
use fresh::{ONLY_NAMES, only_names};
pub use lengths::check_lengths;
pub use masks::{Behind, Mask, MaskKey, mask_consent};
use masks::{Masks, approved_by};
pub use onward::{By, Onward, Stands, Undue};
pub use parted::{Lack, Lacked};
pub use shadow::{Joined, LetIn, OpenedBy, Shadow, moves_sight};
pub use undo::Tracked;

mod bots;
pub use bots::{
    Bot, Card, MAX_BOT_NAME, MAX_BOTS, MAX_COMMANDS, open_card, sign_card, valid_bot_name,
    valid_command_name,
};

#[cfg(test)]
mod tests;
