//! The Moose client engine: one device's connection to one community
//! server, without any I/O of its own.
//!
//! The caller opens a WebSocket to `wss://{server}/v1/gateway`, passes each
//! binary frame it receives to [`Engine::receive`], and sends every frame
//! [`Engine::take`] returns, in order; [`Engine::take`] also returns what
//! the person should see ([`Event`]). The engine signs in, founds the
//! community with the setup link's token or joins it with an invite,
//! lists a new device in the log, replays the log, keeps one MLS group per
//! readable text channel in step with it, and seals and opens messages.
//! The web app runs it in a worker; tests run it against a real server.

#[cfg(test)]
mod breaks;
mod call;
mod divergence;
mod engine;
pub use engine::Engine;
mod group_names;
use group_names::RETRY_MAX_MS as NAMES_RETRY_MAX_MS;
mod groups;
mod history;
mod layout;
use layout::{Layout, Seen};
mod messages;
mod names;
mod out;
pub use names::behind::Unsure;
use names::behind::only_binds;
pub use names::called::{Called, Last};
use out::Out;
mod outbox;
mod presence;
mod requests;
mod restore;
mod session;

pub use call::keys::{EXPIRE_MS, LEFT_GRACE_MS, Person, Put, RENEW_MS, UNHEARD_MS};
pub use history::catch_up::MAX_MEMBER_ENTRIES;
pub use messages::timer::{Lasting, ServerClock};
pub use messages::{library, mentions, rich};
use messages::{moderation, polls, timer};
pub use moose_core::status::Status;
pub use outbox::renewing::RENEWED;
pub use outbox::sealed::Signing;
use outbox::sealed::{DeletionPlan, Pay, TextPlan};
pub use presence::{Source, Wish};

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub use divergence::lacking::{Again, MissingChange, WentOn};
pub use divergence::restored::Restored;
use divergence::taken_over;
pub use divergence::taken_over::{LeftOpen, StillThere, Takes, Taking, WayIn};
pub use groups::opened::{HOLDS_OPENED, Opening};
#[cfg(test)]
use groups::place::OutAt;
use groups::place::Seek;
pub use groups::place::{Awaits, Place};
use groups::{apart, missing_keys, saved_keys, told_keys};
use history::catch_up;
pub use history::trust::{Away, InCharge};
pub use messages::moderation::{Report, Reported};
pub use moose_core::gossip::Trust;
use requests::unanswered::Asked;

use moose_core::community::{
    Community, Effect as LogEffect, EntryError, Id, entry_hash, sign_entry, sign_entry_with,
};
use moose_core::deletion::{self, MAX_DELETIONS};
use moose_core::identity::Document;
use moose_core::keys::{PublicKey, Purpose, SigningKey};
use moose_core::names as core_names;
use moose_core::names::{KeyId, NamesKey};
use moose_core::permissions::Permissions;
use moose_core::tokens::Class;
#[cfg(test)]
use moose_e2ee::encryption::Assignment;
use moose_e2ee::encryption::{
    AssignmentChange, Device, EncryptionError, Group, GroupMode, Head, HeldKey, Opened,
    ReaderTracker, Readers, WelcomedNamesKeys, commit_frame, parse_group_id,
};
use moose_proto::COMMIT_PART_BYTES;
use moose_proto::Message as _;
/// Whether `change` is the empty community setting that ends tokens
/// (outbox renewal). A person's own changes always say something.
pub(crate) fn only_renews(change: &Change) -> bool {
    matches!(change, Change::SetCommunity(c) if *c == pb::SetCommunity::default())
}

/// A random number in `0..bound`, from this platform's randomness. A small
/// helper the lower modules share so none has to reach up to `outbox`.
pub(crate) fn random_below(bound: u64) -> u64 {
    if bound == 0 {
        0
    } else {
        u64::from_le_bytes(moose_core::keys::random_bytes::<8>()) % bound
    }
}

use moose_proto::v1::{
    self as pb, ErrorCode, Signed, client_frame::Request, community_entry::Change,
    response::Result as Reply, server_frame::Frame,
};

/// How long what was written waits for the log to list this device before the
/// person is told, and what they are told.
const UNLISTED_MS: u64 = 3_600_000;
const UNLISTED: &str = "What you wrote is waiting: another of your devices changed your account's list of devices, and this one isn't on it here yet. It is sent by itself once it is. If this lasts, look at your devices in the settings.";
/// Key packages published at a time; a device keeps up to 100 on the
/// server, and each add to a channel group takes one.
const KEY_PACKAGES: usize = 10;
/// With fewer than this many one-time packages left on the server, or none
/// newer than this many seconds (they expire after 84 days), a connecting
/// device publishes a new set.
const KEY_PACKAGES_LOW: u32 = 5;
const KEY_PACKAGES_RENEW: u64 = 14 * 24 * 60 * 60;
/// The newest sets of key packages a device keeps the secrets of once it is
/// in every group it may be in, and the most it keeps while it waits for a
/// place in one; none is kept longer than this many seconds after another
/// replaced it.
const SETS_KEPT: usize = 3;
const SETS_KEPT_WAITING: usize = 8;
const SETS_KEPT_FOR: u64 = 30 * 24 * 60 * 60;
/// Entries asked for at once (the server's most).
const ENTRIES_PAGE: u32 = 500;
/// Messages of history loaded when a channel opens.
pub const HISTORY_PAGE: u32 = 50;
/// The rows asked for at a time further back, and the most pages read, where
/// the newest shows less than [`HISTORY_PAGE`] messages.
const BACK_PAGE: u32 = 100;
const BACK_PAGES: u32 = 40;
/// Roots one request asks the headlines of, as the server allows.
const HEADLINE_ROOTS: usize = 50;
/// Pages of headlines read for those at most.
const HEADLINE_PAGES: u8 = 10;
/// Names keys kept that the log doesn't name: a link's or a message's, from
/// before the entry that names it was seen.
const NAMES_KEYS_WAITING: usize = 8;
/// And of those, how many of one member's messages: one who sends wrong ones
/// pushes out their own.
const NAMES_KEYS_WAITING_OF_ONE: usize = 2;
/// Requests sent per second at most, and in a burst: below the server's
/// per-connection limit (20 a second, bursts of 60), so a sign-in to a
/// community with many channels is paced rather than refused.
const REQUESTS_PER_SECOND: f64 = 15.0;
const REQUEST_BURST: f64 = 40.0;
/// One request in so many is a read of a channel's messages, where any waits
/// ([`Engine::next_request`]).
const READS_ONE_IN: u32 = 4;
/// How long a request the server refused as too fast waits to go again.
const RATE_LIMITED_WAIT_MS: u64 = 1_000;
/// And one of the engine whose channel the person looks at: engines that share
/// a connection share its allowance, and whoever asks first gets what is there.
const LOOKED_AT_WAIT_MS: u64 = 100;
/// The others wait twice as long for each time in a row, up to this.
const RATE_LIMITED_MAX_WAIT_MS: u64 = 4_000;

/// How long a side lost to a failover waits whose changes are dated later than
/// the server's clock says; a minute where it only asks to wait.
const CARRIES_AGAIN_MS: u64 = 3_600_000;
/// How far ahead of its clock a server takes a change (300 s), less some for
/// the way there.
const LATEST_SECONDS: u64 = 290;
/// How long a join waits that is still dated before the log's last change: by
/// then the server's clock is past what [`LATEST_SECONDS`] leaves out.
const JOINS_AGAIN_MS: u64 = 11_000;
/// How often, before the person is told.
const JOINS_AGAIN: usize = 3;
/// How long at most a change of a group waits where the server says how long.
const NOT_BEFORE_MOST_MS: u64 = 60_000;
/// How long a member's grant to copy a conversation for a move runs: as
/// long as a copy is kept waiting for its move, a day short of the most a
/// server takes (`GRANT_FOR` there), for clocks that differ.
const COPY_GRANT_SECONDS: u64 = 7 * 24 * 3600;
/// How long to wait before opening again a conversation being moved here.
const MOVING_RETRY_MS: u64 = 1_000;
/// How often a text is offered in a row to a server that says that the
/// conversation left it. The move is on its way to this device then, and
/// takes the text along; one that never comes is no reason to wait. The
/// first ten go within seconds, each other one a minute later (asking.rs).
const LEFT_TRIES: u8 = 12;
/// How often in a row keys, or a request for some, go again that the server
/// failed at: the texts behind them wait meanwhile.
const KEYS_TRIES: u8 = 3;
const STILL_MOVING: &str = "The server is still taking this over from another one. What you do here waits, and goes once it is done.";
/// The longest an upload in parts waits for a place before trying again.
const PARTS_REFUSED_MAX_WAIT_MS: u64 = 60_000;
/// A frame the server takes whole: 16 MiB, less room for framing. A
/// larger commit (a new group of thousands of devices) goes in parts.
const MAX_WHOLE_FRAME_BYTES: usize = 15 * 1024 * 1024;
/// The size of each part of a commit sent in parts.
/// An identity update is caught up and sent again this many times in a
/// row when other entries land first; a server that keeps saying so while
/// supplying none is past that.
const IDENTITY_RACES: u32 = 10;
/// How many times a join, or an account moving to new keys, is signed
/// again for the same reason: when a link is shared, many people sign on
/// the same head at once, and one of them gets in each time.
const ADMISSION_RACES: u32 = 40;
/// How long a device whose key package request found none (one listed in
/// a document but never connected to this server), or none that can be
/// used, is left out of the devices to add, by how often that was so: the
/// server says when one that had none, or only ones that ran out, publishes
/// some. No longer than this where that isn't heard.
const UNCLAIMABLE_WAITS_MS: [u64; 6] = [60_000, 60_000, 60_000, 60_000, 120_000, 300_000];
/// How long (seconds) this device's key packages have to be valid before
/// whoever starts a group without them could surely have added it: else they
/// claimed one from before.
const PACKAGES_SETTLED: u64 = 24 * 60 * 60;
/// How many of the groups started in place of this device's it notes.
const STARTS_NOTED: usize = 32;
/// For how long whoever starts a group believes the server that a device had
/// no package.
const HAD_NONE_MS: u64 = 10 * 60_000;
/// How far this device's clock may be from the server's, in seconds, before
/// what depends on the time says nothing of others. The server refuses what
/// is signed at a time further off.
const CLOCK_OFF: u64 = 300;
/// How long a device whose clock is wrong leaves the start of a group to
/// others.
const WRONG_CLOCK_WAIT_MS: u64 = 5 * 60_000;
/// The same where the server is yet to say its time since this device's clock
/// was set.
const CLOCK_UNHEARD_WAIT_MS: u64 = 10_000;
/// How long a device the server ranked r > 0 for a group's change waits
/// for another's commit before committing it: this plus
/// [`TURN_STEP_MS`] × r (and a device given no rank, by its place among
/// the group's readers). Rank 0 and a device about to send commit at once.
const TURN_WAIT_MS: u64 = 10_000;
const TURN_STEP_MS: u64 = 3_000;
/// The same for each of a member's devices where one of their own is to be
/// added and the server ranked nobody, as it names no device of whoever
/// appears offline: time for its ranks to come, and little more, as the new
/// one starts the group anew soon where its member has no other open.
const OWN_TURN_MS: u64 = 1_000;
/// How long a claim lasts on the server at most.
const LEASE_WAIT_MS: u64 = 60_000;
/// How long a device the server told another holds a change waits before
/// trying for it again: the claim is over sooner where that one's change was
/// refused, which nobody else hears of.
const LEASE_AGAIN_MS: u64 = 15_000;
/// The most devices one request asks for key packages of.
const CLAIMS_IN_ONE: usize = 500;
/// How long a change waits whose request for many was refused.
const CLAIMS_AGAIN_MS: u64 = 60_000;
/// How many times the log is fetched again for a commit that names
/// entries this device hasn't replayed, before the server is taken for
/// hiding them: it ordered the commit, so it holds them (another process
/// of it may lag a moment). The fetches follow the schedule a server error
/// on the log gets (1 s, 3 s and 9 s apart), each counted only once the
/// one before is answered, so a slow answer is waited for.
const BEYOND_FETCHES: u32 = catch_up::MAX_TRIES;
/// How long a slot waits after each refusal in a row that says this device
/// is behind its group or the log, while nothing new came of fetching both.
/// The first is tried again at once, as two devices often change a group
/// together.
const REFUSED_WAITS_MS: [u64; 7] = [0, 1_000, 2_000, 5_000, 15_000, 30_000, 60_000];
/// How long a slot waits before it asks again where its channels start, each
/// time in a row the server failed at it; then its group is followed without.
const SEGMENTS_FAILED_WAITS_MS: [u64; 3] = [1_000, 2_000, 5_000];
/// How many of a group's newest commits are searched for a welcome that
/// adds this device.
const WELCOME_SEARCH: u64 = 20;
/// Messages kept per channel while its group can't open them yet; past
/// this the oldest are dropped (history brings them back once it can).
const MAX_EARLY: usize = 500;
/// Channels the log doesn't have of which messages are kept: their entries
/// are on their way, or never come.
const MAX_UNKNOWN_CHANNELS: usize = 16;
/// A keyring request found in history is answered if the server ordered it
/// at most this long ago (seconds). A requester keeps the secret that opens
/// the answer only for its connection and asks again on its next one, so
/// older requests are left.
const KEYRING_REQUEST_FRESH: u64 = 3_600;
/// What a person is told before a deletion goes signed in.
const TELLS_SERVER: &str = "Deleting it now tells the server that you wrote it, which it may not know. Delete it again if that's all right.";
/// Why an edit wasn't saved whose message was then deleted, but stayed.
const EDIT_HELD: &str = "You deleted the message before it was sent, and the message wasn't deleted. To delete it after all, cancel this first.";
/// What a person is told when a server's community isn't the one their
/// invite named.
const WRONG_COMMUNITY: &str = "This server isn't serving the community your invite is for, so nothing was joined. Ask for a new invite.";
/// What a person is told when the log's rules refuse their change.
fn change_refused(e: &EntryError) -> String {
    match e {
        EntryError::NotPermitted => "You don't have permission to do that.".into(),
        EntryError::OpensChannel => {
            "That would change who can see the channel, which needs the “Manage roles” permission."
                .into()
        }
        EntryError::OpensHiddenChannel => {
            "That would let people into a channel you can't see. Ask someone who can see it.".into()
        }
        EntryError::Hierarchy => {
            "Your highest role has to be above theirs (and above any role you give or take).".into()
        }
        EntryError::NotFound(what) => format!("That {what} no longer exists."),
        EntryError::Limit(what) => format!("A limit was reached: {what}."),
        e => format!("That change can't be made: {e}."),
    }
}

/// An ordered commit whose welcome may add this device: its epoch, and
/// the group its framing names, which a joined group must be.
#[derive(Debug)]
struct Candidate {
    epoch: u64,
    group: Vec<u8>,
    /// The head an add-only commit names, unverified.
    head: Option<Head>,
    /// Who the server says sent it, where it says so.
    sent_by: Option<PublicKey>,
    /// The log entry the server knows it by.
    logged: u64,
}

impl Candidate {
    /// Those of `commits` that brought a welcome.
    fn among(commits: &[pb::GroupCommit]) -> Vec<Self> {
        let welcoming = commits.iter().filter(|c| c.has_welcome);
        welcoming.filter_map(Self::of).collect()
    }

    fn of(commit: &pb::GroupCommit) -> Option<Self> {
        let (group, _) = commit_frame(&commit.commit)?;
        Some(Self {
            epoch: commit.epoch,
            group,
            head: moose_e2ee::encryption::commit_head_hint(&commit.commit),
            sent_by: PublicKey::from_bytes(&commit.sent_by).ok(),
            logged: commit.head_sequence,
        })
    }

    /// Whether it starts its group.
    fn starts(&self) -> bool {
        parse_group_id(&self.group).is_some_and(|(_, start)| start == self.epoch)
    }
}

/// Whether `commit` starts a group of `channel` that replaces another:
/// its framing names a group starting at the epoch it is ordered at.
fn replaces(channel: Id, commit: &pb::GroupCommit) -> bool {
    commit_frame(&commit.commit)
        .and_then(|(group, epoch)| Some((parse_group_id(&group)?, epoch)))
        .is_some_and(|((c, start), epoch)| c == channel && start == commit.epoch && epoch == 0)
}

const UNOPENED: &str = "A message couldn't be opened, so it isn't shown.";

/// How many of this device's texts a hub took are kept to send again
/// should a failover's split drop them ([`Engine::fail_over`]).
const SENT_KEPT: usize = 200;
/// The most bytes of entries one `LostBranch` part carries, below the
/// largest entry a log takes.
const LOST_PART_BYTES: usize = 12 * 1024;
/// The most bytes an entry has that a part of its own carries, as one that
/// carried such a part itself does.
const LOST_ENTRY_BYTES: usize = moose_core::community::MAX_ENTRY_BYTES - 512;

/// A request a home relays to no other server.
const NOT_BY_RELAY: &str = "Your own server can't pass this on to the server this conversation is on. Try again once your app reaches that one itself.";
/// A text or change sent while reading a replica ([`Engine::read_at`]).
const READING: &str = "This conversation's server can't be reached, so its history is read from a copy and nothing can be sent. Try again once it is back.";
const BOT_NOT_IN: &str = "That bot can't read this channel yet. Try again in a moment. If it still can't, its program may not be running.";
const REMOVED: &str = "You're no longer a member of this community.";
/// Why what waits in a channel that went away isn't sent.
const UNREADABLE: &str =
    "You can't see that channel any more, so what you wrote there wasn't sent.";
/// Why an edit or reaction isn't sent once its message is due.
const DISAPPEARED: &str = "That message has disappeared.";
/// Why nothing is sent once the server refuses changes other members hold.
const HIDING: &str = "This server may be keeping something from you, so what you write isn't sent.";

/// This device's keys and the identity document that lists it.
pub struct Keys {
    pub identity: SigningKey,
    pub device: SigningKey,
    /// The identity document, signed by `identity`, listing `device`.
    pub document: Signed,
    /// `device`'s certificate, signed by `identity`.
    pub certificate: Signed,
}

impl Keys {
    /// Takes the certificate the document lists this device under, where it
    /// was issued anew: one from before 0.14 names the device to whoever sees
    /// a key package or a message of it. Returns whether it is another.
    fn renew_certificate(&mut self) -> bool {
        let Ok(document) = pb::IdentityDocument::decode(self.document.body.as_slice()) else {
            return false;
        };
        let (identity, device) = (self.identity.public(), self.device.public());
        let listed = document.devices.into_iter().find(|certificate| {
            moose_core::identity::verify_device_certificate(&identity, certificate)
                .is_ok_and(|d| d.device_key == device)
        });
        match listed {
            Some(certificate) if certificate != self.certificate => {
                self.certificate = certificate;
                true
            }
            _ => false,
        }
    }
}

/// What signing in should lead to when this identity is not yet a member.
#[derive(Clone, Debug)]
pub enum Intent {
    /// Only sign in; a non-member stays one.
    SignIn,
    /// Found the community with the setup link's claim token, then create
    /// "#general", the "General" voice channel and an invite with `invite_code`.
    Found {
        claim_token: String,
        name: String,
        invite_code: Vec<u8>,
    },
    /// Join with an invite's secret code.
    Join { invite_code: Vec<u8> },
    /// Take over the membership of the identity this one replaces:
    /// `statement` is the `RotationStatement` its recovery key signed,
    /// moving that identity's key to this one, whose document lists this
    /// device. Submitted as a `RotateIdentity` entry, signed by the new key.
    Rotate { statement: Signed },
    /// Found a conversation in a space this identity made (see
    /// [`Engine::create_space`]): one text channel named `name`, and an
    /// invite for each `(identity, code)` that only that identity may use.
    /// Messages stay for `timer` seconds from the first one on (0: for good).
    Start {
        kind: pb::SpaceKind,
        name: String,
        timer: u32,
        invitees: Vec<(PublicKey, Vec<u8>)>,
    },
}

/// What the person should see.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A channel's pinned messages, newest pin first: the newest pin list
    /// whose sender may manage messages there, as `by` sent it in message
    /// `id`. Fetch messages not loaded with [`Engine::load_messages`], and
    /// show each only where its hash matches. Raised with no pins, `by`
    /// None and `id` 0 when the server's pin lists hold none that counts,
    /// so a new list is made from a known one.
    Pins {
        channel: Id,
        pins: Vec<ThreadRef>,
        by: Option<PublicKey>,
        id: u64,
    },
    /// Signed in; `member` is false until a join or founding lands.
    SignedIn { member: bool },
    /// This identity's home inbox changed (an item arrived or another
    /// device cleared one): fetch it again.
    InboxChanged,
    /// What members say of themselves changed, or its time ended
    /// ([`Engine::status_of`]).
    StatusesChanged,
    /// Whether any device of this account is in use
    /// ([`Engine::set_idle`]).
    AccountActivity { active: bool },
    /// Whether messages were found in `channel` whose keys only another
    /// device can bring, which they may: they show once one that has them is
    /// online. Told when it changes; not so until told.
    LacksKeys { channel: Id, lacks: bool },
    /// What this device waits for before it can write in `channel`, once
    /// that takes long enough to say; `None`: nothing any more.
    Awaits { channel: Id, what: Option<Awaits> },
    /// A change to the community on its way as the connection dropped wasn't
    /// made, and isn't made any more, or something was lost as the server
    /// failed: `message` says which and why. Several may come at once.
    ChangeLost { message: String },
    /// How the server's machine is doing ([`Engine::fetch_host_state`]).
    HostState(Box<pb::HostState>),
    /// A server pushed a document of this device's own identity, or the
    /// log holds a newer one than this device's, which another device
    /// changed (a device added, say): the app keeps the highest version
    /// and gives it to every engine with [`Engine::set_document`].
    OwnDocument { document: Signed },
    /// A log moved this identity's key to another, by a statement its
    /// recovery key signed: the account's keys were changed on another
    /// device, and this device holds keys nothing accepts any more.
    /// `statement` is that statement, for the app to check against the
    /// recovery key its own document pins before deleting anything.
    KeysChanged { statement: Signed },
    /// A log moved another identity key, `old`, to `new`, by a statement
    /// the recovery key the log knows for `old` signed. That recovery key
    /// is whichever one `old` first showed this log, so a holder of a
    /// stolen `old` can make this happen in a log of their own: the app
    /// follows a friend only once the friend's home names `new`. Engines
    /// of a device that changed keys also raise it for the account's own
    /// old key, which is no friend.
    MemberKeysChanged { old: PublicKey, new: PublicKey },
    /// The server refused this device's sign-in as revoked. Only a
    /// signed document can show that (the app reads its home's), so it is
    /// a reason to look, not proof.
    DeviceRevoked,
    /// The server made an empty space for a conversation; found it with
    /// [`Engine::in_space`] and [`Intent::Start`].
    SpaceCreated { space: u64 },
    /// The server refused [`Engine::create_space`]: the person sees why.
    SpaceRefused { message: String },
    /// This conversation's log names another hub: `domain`, where it is
    /// space `space`. Nothing more is taken from this server; follow it
    /// with [`Engine::move_to`] and open it there.
    Moved { domain: String, space: u64 },
    /// The community this device is joining moved to another hub:
    /// `domain`, where it is space `space`, which takes its invites.
    /// Nothing more is sent here; join again there, with the same intent.
    JoinMoved { domain: String, space: u64 },
    /// The server this conversation was followed at gave way to the side
    /// of a split a failover settled: the engine now follows `domain`,
    /// where it is space `space`, with that side's log, and sends again
    /// what the split dropped. Open it on that server's connection.
    Superseded { domain: String, space: u64 },
    /// How far this server's copy of the conversation `space` at `from`
    /// has got ([`Engine::ask_move`]); `to` is its space here.
    MoveProgress {
        from: String,
        space: u64,
        stage: MoveStage,
        to: u64,
    },
    /// How far this server's replica of the conversation `space` at
    /// `from` has got ([`Engine::ask_replica`]); `to` is its space here.
    /// `Moved` when the conversation is hosted here: nothing to keep.
    ReplicaProgress {
        from: String,
        space: u64,
        stage: MoveStage,
        to: u64,
    },
    /// The relay of this conversation through this device's home
    /// ([`Engine::relay_through`]) ended or was refused: `reason` says
    /// why. What was in flight has an unknown outcome, as on a dropped
    /// connection; open it again, or return to the hub with
    /// [`Engine::back_to_hub`].
    RelayEnded { reason: String },
    /// This server keeps no replica of the conversation `space` at
    /// `from` ([`Engine::ask_replica`]): `message` says why.
    ReplicaRefused {
        from: String,
        space: u64,
        message: String,
    },
    /// A move was refused: by the server asked for a copy
    /// ([`Engine::ask_move`]), or by the hub ([`Engine::move_hub`]).
    /// `again` when asking again shortly may succeed (the copy wasn't
    /// complete yet).
    MoveRefused { message: String, again: bool },
    /// The log moved: names, channels, members or permissions may differ.
    CommunityChanged,
    /// A channel's group holds this device: messages can be sent and read.
    ChannelReady { channel: Id },
    /// What keeps this device out of a channel it may read, for the person
    /// to see while it lasts; [`Place::In`] once nothing does.
    Place { channel: Id, place: Place },
    /// This device is in the group of `channels` again. Within a day the app
    /// of member `by` changed that group `times` times as the log doesn't
    /// allow, taking this device out or letting in one that may not read
    /// there: either that app is broken or they mean to.
    TakenOut {
        channels: Vec<Id>,
        by: PublicKey,
        times: usize,
    },
    /// This device couldn't go on with the group of `channels`, `times` times
    /// within a day, and it may be broken still. Whose doing it was it can't
    /// tell.
    Broken { channels: Vec<Id>, times: usize },
    /// This device's clock was set, and what depends on the time waits until
    /// the server says its own, which it does whenever this device connects.
    /// The app may connect anew for that.
    TimeUnheard,
    /// The server was restored from an older backup: what that means here,
    /// whenever it changes.
    Restored(Restored),
    /// A page of a channel's history was read, its messages (those that
    /// opened) shown before this. `newest` is the newest message id the
    /// page held, opened or not; `None` for an empty page.
    HistoryRead { channel: Id, newest: Option<u64> },
    /// The answer to [`Engine::load_posts`], its messages (those that opened,
    /// and weren't shown before) shown before this. `next` is `before` of the
    /// page after it, 0 after the last; `None` where the server refused.
    PostsRead {
        channel: Id,
        before: u64,
        /// As it was asked: by when posts were sent.
        newest: bool,
        next: Option<u64>,
        posts: Vec<PostRead>,
    },
    /// The answer to [`Engine::load_thread`], as [`Event::PostsRead`]: the
    /// messages on the page (`ids`), and those of them that were shown before
    /// (`had`), which don't come again.
    ThreadRead {
        channel: Id,
        root: u64,
        before: u64,
        next: Option<u64>,
        ids: Vec<u64>,
        had: Vec<u64>,
    },
    /// The answer to [`Engine::load_headlines`] for `roots`, its messages
    /// (those that opened, and weren't shown before) shown before this.
    /// `whole` is false where the server refused, or there were more than are
    /// read.
    HeadlinesRead {
        channel: Id,
        roots: Vec<u64>,
        whole: bool,
    },
    /// Another server took this conversation over from a copy, after a
    /// failover, and gives the numbers of messages its copy lacks to others:
    /// what is shown and kept by its number is dropped, and read again.
    ReadAnew,
    /// After [`Event::ReadAnew`] or [`Event::Superseded`]: the numbers above
    /// `id` in `channel` may be given anew, so nothing noted under them before
    /// (how far the person has read, say) counts. None where nobody can tell
    /// (`refused`: the server gives no history there); that is said once. The
    /// app says when it has kept what follows from a known one
    /// ([`Engine::copied_through_kept`]).
    CopiedThrough {
        channel: Id,
        id: Option<u64>,
        refused: bool,
    },
    /// Boxed, as a message is several times larger than any other event.
    Message(Box<Message>),
    /// A moderator deleted a message: it is no longer shown or kept.
    MessageDeleted { channel: Id, id: u64 },
    /// Message `message` opens with nothing and no key for it is awaited:
    /// whoever moderates is told when there are many. Told again where it is
    /// read again.
    Unopened {
        channel: Id,
        message: u64,
        server_time: u64,
        /// The server's word for which device sent it; none for one that
        /// went sealed.
        device: Option<PublicKey>,
    },
    /// The message that roots a thread was deleted by its sender, and its
    /// replies remain: what the server keeps of it, in history. Its word
    /// alone, so a device holding the message goes on showing it until
    /// its sender's deletion ([`rich::Kind::Deletion`]) comes.
    DeletedRoot {
        channel: Id,
        id: u64,
        /// The hash its replies name it by.
        hash: [u8; 32],
        server_time: u64,
        replies: u32,
        last_reply_at: u64,
        last_reply: u64,
    },
    /// This member's deletion of message `id` ([`Engine::delete_message`])
    /// won't happen, `message` saying why: the message stands.
    DeletionRefused {
        channel: Id,
        id: u64,
        message: String,
        /// It could only go signed in, which tells the server who sent the
        /// message: asked for again with [`Signing::IfNeeded`], it goes.
        ask: bool,
    },
    /// This member's edit won't be sent, `message` saying why: the message
    /// it names stands as it was.
    EditRefused {
        edit: Box<UnsentEdit>,
        message: String,
    },
    /// The deletion of message `id` went out and every app drops it, but
    /// the server still stores it, sealed: it can't tell it is this
    /// member's, or knows no deletions. Or it may store an edit of it that
    /// this device sent and another device's deletion couldn't name.
    DeletionKept { channel: Id, id: u64 },
    /// The server had stored this member's message, edit or reaction before,
    /// and this device was given it then: it doesn't come again.
    Stored { channel: Id, reference: [u8; 16] },
    /// This identity's join or founding won't happen while it is not a
    /// member: the server refused the entry (a join beaten by another
    /// entry is first signed once more on the new head), or a founding
    /// found the server already set up.
    AdmissionRefused { message: String },
    /// Something failed that the person should know of, with what to do.
    /// `unsent` is the message given up, where one was: it won't be sent
    /// again from here.
    Failed {
        channel: Option<Id>,
        message: String,
        unsent: Option<Box<Unsent>>,
    },
    /// Something about the community's state the person should know of.
    Notice(Notice),
    /// The server's LiveKit token for joining `channel`'s call.
    CallToken {
        channel: Id,
        url: String,
        token: String,
        room: String,
    },
    /// `channel`'s call is held on `via`: POST `redeem` (an encoded
    /// `RedeemTicket`) to `https://{via}/v1/calls/ticket` for the LiveKit
    /// token, then report LiveKit's room as for any call.
    CallTicket {
        channel: Id,
        via: String,
        redeem: Vec<u8>,
    },
    /// Frame keys for LiveKit's keyring, each for one device and slot, in the
    /// order they go in: those of others' devices, and of this one, whose last is
    /// what it sends by from now on.
    CallKeys { channel: Id, puts: Vec<Put> },
    /// Whom LiveKit lists in `channel`'s room besides this device of `me`, and what
    /// has been so of each for a while: all of them each time that changes.
    CallPeople {
        channel: Id,
        me: PublicKey,
        people: Vec<Person>,
    },
    /// This device left `channel`'s call on its own account, for the
    /// reason given: leave LiveKit's room too.
    CallLeft { channel: Id, message: String },
    /// The server took upload `handle` ([`Engine::create_upload`]): PUT
    /// the sealed file to `/v1/media/{blob as hex}` with `token`. Whoever
    /// sends it in a later run keeps `attach_secret`, empty for one uploaded
    /// signed in ([`Engine::attaches_with`]).
    UploadReady {
        handle: u64,
        blob: Vec<u8>,
        token: String,
        attach_secret: Vec<u8>,
    },
    /// The server refused upload `handle`, saying why.
    UploadRefused { handle: u64, message: String },
    /// The server opened set `handle` ([`Engine::open_set`]), which takes
    /// `room` more files.
    SetOpened {
        handle: u64,
        set: Vec<u8>,
        room: u32,
    },
    /// The server refused set `handle`, or it couldn't be asked for.
    SetRefused { handle: u64, why: String },
    /// This member's unfinished sets in `channel` ([`Engine::load_sets`]).
    SetsRead {
        channel: Id,
        sets: Vec<pb::UnfinishedSet>,
    },
    /// The server refused this device's `SetWake`, saying why: it gives
    /// this device no wakes until it connects again, or `again`, until the
    /// space's move there has landed.
    WakeRefused { message: String, again: bool },
    /// The open reports this device holds, newest first, each opened and
    /// checked ([`Engine::fetch_reports`]).
    Reports(Vec<Report>),
    /// A report was filed, reaching `reached` of the channel's
    /// `moderators` ([`Engine::report`]).
    Reported {
        channel: Id,
        message: u64,
        reached: usize,
        moderators: usize,
    },
}

/// How far a copy for a move has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveStage {
    Copying,
    /// Complete: the move may be signed.
    Ready,
    /// The move landed: the server serves the conversation.
    Moved,
}

/// What head gossip found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// The server refused a change other members hold and supplies none in
    /// its place: "This server may be keeping something from you." Nothing more is sent
    /// on this connection.
    HidingChanges,
    /// Another member's message named a different token key than the
    /// server gave this device, so the server may tell sealed senders
    /// apart by their keys (decision record 0006): "This server may be
    /// tracking who sends."
    TrackingSenders,
    /// The server took a text only signed in, where nobody in the community
    /// asked it to: "This server asked to see who sends here, and nobody in
    /// the community turned that on."
    AsksWhoSends,
    /// The message was sent with a community state neither the server nor
    /// its sender could show: "Sent with an invalid community state."
    InvalidState { channel: Id, id: u64 },
    /// This member signed two different changes at one place in the log;
    /// the server's is followed.
    Equivocated { identity: PublicKey },
    /// How far moderators' attestations let the log be trusted, when it
    /// changes: Warn is "This server hasn't shown recent activity from the
    /// owner or two other moderators"; Paused also has what is written in
    /// channels @everyone can't view wait ([`Engine::owner_away`]).
    Trust(Trust),
}

/// A message that opened, from history or as it arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub channel: Id,
    /// The server's id, ordering messages within the community.
    pub id: u64,
    pub sender: PublicKey,
    pub device: PublicKey,
    /// When the sender sealed it, Unix seconds, by the sender's clock.
    pub sent_at: u64,
    /// When its sender first sent it, by their clock, where their app sent it
    /// again because the server failed and what took over didn't have it; 0
    /// otherwise.
    pub first_sent_at: u64,
    /// When the server stored it, Unix seconds.
    pub server_time: u64,
    /// How long it stays, in seconds, as its sender signed it: a day to a
    /// year, or 0 for good. An edit or reaction has its message's.
    pub disappears_after: u32,
    /// What it is: a message to show, or a reaction or edit naming one.
    pub kind: rich::Kind,
    /// Its text, or an edit's new text.
    pub text: String,
    /// Files sent with it.
    pub attachments: Vec<pb::Attachment>,
    /// The sender's profile key as the message carried it (32 bytes), or
    /// empty.
    pub profile_key: Vec<u8>,
    /// How a reply, reaction or edit names this message
    /// (moose-core `message_ref`).
    pub reference: [u8; 16],
    /// The server id of the message it replies to.
    pub reply_to: Option<u64>,
    /// The `reference` of the message it replies to, reacts to or edits:
    /// it counts only for the message whose reference this is.
    pub target_ref: Option<[u8; 16]>,
    /// The custom emoji its text names, or a reaction's custom emoji.
    pub emoji: Vec<pb::CustomEmoji>,
    pub previews: Vec<pb::LinkPreview>,
    /// Loaded from history rather than received live.
    pub history: bool,
    /// The thread its sender put it in, as sealed: the app shows it there
    /// only under a root whose `hash` is this one's.
    pub thread: Option<ThreadRef>,
    /// A forum post's title, or on an edit of one the new title, as sealed;
    /// empty for none.
    pub title: String,
    /// As [`rich::Shown::tags`], of a forum post or an edit of one.
    pub tags: Option<Vec<u32>>,
    /// What it says of a library, in a library channel alone.
    pub library: Option<library::Library>,
    /// The SHA-256 of its envelope, which replies and pin lists name it by.
    pub hash: [u8; 32],
    /// From history: the server's count of replies in the thread it roots,
    /// and the newest one's server time and id (0 for none).
    pub replies: u32,
    pub last_reply_at: u64,
    pub last_reply: u64,
    /// The automod rule the text matches, which hides it until someone
    /// chooses to show it.
    pub held: Option<String>,
    /// The webhook whose post this relays, shown under the webhook's name
    /// with "relayed by" its sender: only when the sender may relay that
    /// webhook, and this is its channel.
    pub webhook: Option<Id>,
    /// Marked as a webhook's post, but not of one that is there and that the
    /// sender may relay: the webhook was removed since, perhaps, or a server
    /// made the post up. These aren't the sender's own words: shown as from a
    /// webhook that was removed, relayed by them. `webhook` is `None`.
    pub webhook_gone: bool,
    /// A command for a bot, which only that bot opens; `text` is empty.
    pub command: Option<pb::Command>,
    /// The call it stands for, if any; `text` says the same in words.
    pub call: pb::CallNote,
    /// The poll it is, its question being `text`.
    pub poll: Option<pb::Poll>,
    /// The server knows its sender: this device sent it signed in. Not set
    /// on what comes from the server, whose word on it would have a later
    /// deletion tell what the server didn't know.
    pub server_knows: bool,
    /// Its sender has Manage Messages in this forum channel, judged as it
    /// arrived; false outside forums.
    pub by_moderator: bool,
}

/// A text a person wrote here that its server hasn't taken: one queued
/// ([`Engine::queued`]), or one given up ([`Event::Failed`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Unsent {
    pub channel: Id,
    /// The [`Message::reference`] it has once sent, the same on every try.
    pub reference: [u8; 16],
    /// What makes every try of it one message: [`Engine::send_again`]
    /// takes it.
    pub send_id: [u8; 16],
    /// When it was queued, Unix seconds; 0 where an older app queued it.
    pub queued_at: u64,
    pub thread: Option<ThreadRef>,
    pub text: pb::Text,
    /// How long it stays, fixed as it was first queued.
    pub disappears_after: u32,
    /// Where slow mode alone refused it: seconds until it may go.
    pub wait: u64,
    /// What attaches each of its files, empty for one uploaded signed in, for
    /// [`Engine::attaches_with`].
    pub attach_secrets: Vec<Vec<u8>>,
    /// It was refused as the server doesn't have all of its files, or has them
    /// no longer. Else they are still there, for [`Engine::send_again`] or
    /// until [`Engine::remove_upload`].
    pub files_missing: bool,
    /// The release set it publishes, to be named again by [`Sending::set`].
    pub set: Option<Vec<u8>>,
}

/// A message to send ([`Engine::send`]).
#[derive(Clone, Debug)]
pub struct Sending {
    pub content: pb::Content,
    /// As [`Engine::send_content`] takes it.
    pub thread: Option<ThreadRef>,
    /// 16 random bytes that make later tries of it one message.
    pub send_id: Option<[u8; 16]>,
    /// This is a later try ([`Engine::send_again`]).
    pub again: bool,
    /// How long it stays: for an edit or reaction, what its message says;
    /// for a text sent again, what its first try said. `None`: a text stays
    /// as the community's timer says now, anything else for good.
    pub lasting: Option<Lasting>,
    /// The release set it publishes ([`Engine::open_set`]): a version of a
    /// library, or files added to one.
    pub set: Option<Vec<u8>>,
    /// Whether it was written knowing that signed sending is on, so that it
    /// goes signed in without asking. `None`: as it is when queued.
    pub saw_signed: Option<bool>,
}

impl Sending {
    pub fn new(content: pb::Content) -> Self {
        Self {
            content,
            thread: None,
            send_id: None,
            again: false,
            lasting: None,
            set: None,
            saw_signed: None,
        }
    }
}

/// An edit of this member's that its server hasn't taken: one queued
/// ([`Engine::edits_queued`]), or one given up ([`Event::EditRefused`]).
#[derive(Clone, Debug, PartialEq)]
pub struct UnsentEdit {
    pub channel: Id,
    pub edit: pb::Edit,
    /// As it was sent ([`Sending::lasting`]).
    pub lasting: Lasting,
    pub send_id: [u8; 16],
    /// As [`Unsent::queued_at`]; 0 where an older app queued it.
    pub queued_at: u64,
}

/// A message named by its server id and the SHA-256 of its envelope: a
/// thread's root, or a pinned message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadRef {
    pub id: u64,
    pub hash: [u8; 32],
}

/// Pinned messages a channel may hold.
pub const MAX_PINS: usize = 50;
/// A forum post title's most characters.
pub const MAX_TITLE: usize = 100;
/// Tags a forum post may have.
pub const MAX_POST_TAGS: usize = 5;
/// Pages of pin lists read back for one that counts.
const PIN_PAGES: u8 = 5;
const PIN_PAGE: u32 = 20;
/// Deletions asked for at once: the server's most.
const DELETIONS_PAGE: u32 = 100;
const POST_LOST: &str = "A webhook's post that this device had passed on was lost as the server failed. Have it posted again.";
/// How many webhook posts this device relays at once, and what each costs of
/// that: more than several webhooks may send, and a bound for a server that
/// makes posts up.
const POSTS_AT_ONCE: u64 = 300;
const POST_MS: u64 = 500;
/// Message ids before the last deletion heard of that are asked for again:
/// the processes of a server may store messages a moment out of order.
const DELETIONS_OVERLAP: u64 = 1_000;
/// Pages of deletions read past one this device can't open before it is
/// given up: a member who stores one nobody can open doesn't have every
/// device read all later ones again each time it connects.
const DELETIONS_STUCK_PAGES: u8 = 10;

/// Where and when a message was sent, and by whom.
struct Sent {
    channel: Id,
    id: u64,
    sender: PublicKey,
    device: PublicKey,
    sent_at: u64,
    server_time: u64,
    disappears_after: u32,
    /// The sealed body's nonce.
    nonce: Vec<u8>,
    /// The SHA-256 of its envelope.
    hash: [u8; 32],
}

impl Message {
    fn new(at: Sent, shown: rich::Shown, history: bool) -> Self {
        Self {
            channel: at.channel,
            id: at.id,
            sender: at.sender,
            device: at.device,
            sent_at: at.sent_at,
            server_time: at.server_time,
            disappears_after: timer::counted(at.disappears_after),
            reference: moose_e2ee::encryption::message_ref(&at.sender, &at.nonce),
            kind: shown.kind,
            text: shown.text,
            attachments: shown.attachments,
            reply_to: shown.reply_to,
            target_ref: shown.target_ref,
            emoji: shown.emoji,
            previews: shown.previews,
            profile_key: shown.profile_key,
            call: shown.call,
            poll: shown.poll,
            history,
            thread: None,
            title: shown.title,
            tags: shown.tags,
            library: shown.library,
            first_sent_at: 0,
            hash: at.hash,
            replies: 0,
            last_reply_at: 0,
            last_reply: 0,
            held: None,
            webhook: None,
            webhook_gone: false,
            command: None,
            server_knows: false,
            by_moderator: false,
        }
    }
}

impl Message {
    /// Whether slow mode counts it, stored as `m`: a text (sent signed in
    /// where slow mode is on), or a deletion the server says it knows the
    /// sender of.
    fn counts_for_slow_mode(&self, m: &pb::StoredMessage) -> bool {
        !m.sender_device.is_empty() || !matches!(self.kind, rich::Kind::Deletion { .. })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("the server sent a frame that doesn't decode")]
    Malformed,
    #[error("the server signed in as {got}, not {expected}")]
    WrongServer { expected: String, got: String },
    #[error(transparent)]
    Encryption(#[from] EncryptionError),
}

/// A request in flight, with what its answer continues.
#[derive(Debug)]
enum Pending {
    Auth,
    /// A part of a commit too large for one frame, before its last part.
    /// Its `Ok` sends the next part; any refusal answers for the whole, so
    /// a refusal costs one part, not the whole upload.
    CommitPart {
        /// The commit's own pending and request, which the last part's
        /// answer, or a refusal, continues.
        whole: Box<(Pending, Request)>,
        /// The commit encoded, and the part just sent.
        bytes: Vec<u8>,
        index: usize,
    },
    CreateSpace,
    /// A copy of the conversation `space` at `from`, for a move here.
    MoveSpace {
        from: String,
        space: u64,
    },
    /// A replica of the conversation `space` at `from`.
    KeepReplica {
        from: String,
        space: u64,
    },
    /// Other members' reachability reports, for a failover reporting the
    /// hub out of reach since `since` (Unix seconds).
    GatherReports {
        since: u64,
    },
    LeaveReport,
    /// Asked only so the connection isn't closed as idle; its answer
    /// changes nothing.
    KeepOpen,
    /// Asked after tokens (at this time, Unix ms) that are long in coming:
    /// once it is answered, they aren't waited for.
    TokensOverdue(u64),
    Head,
    Entries,
    Submit(Signed),
    /// An entry the server lacked, given back with a vouch.
    Relay(Signed),
    /// A change a restored server lost, given back ([`restored`]).
    GiveBack,
    /// Whether a restored server knows this member again.
    LostJoin,
    /// Where the server's log ends, to hand in this member's change of keys
    /// there, and that change ([`restored`]).
    OwnKeysHead,
    OwnKeys,
    /// The server's log, back to where it parts from this one ([`split`]).
    Split,
    /// Where the copy's log ends, to fail over to it with these reports.
    CopyHead {
        since: u64,
        reports: Vec<Signed>,
    },
    Attestations,
    Attest(Signed),
    Presence,
    HostState,
    AskHost,
    /// The statuses after one key through another, of which `held` were
    /// named as held.
    Statuses {
        after: Vec<u8>,
        through: Vec<u8>,
        held: Vec<PublicKey>,
    },
    /// This member's own status, and whether they appear offline.
    Status {
        sealed: Option<Vec<u8>>,
        hidden: Option<bool>,
    },
    Idle,
    Voice,
    Publish,
    /// This identity's newest document, sent for the server to push.
    PublishIdentity,
    Commits {
        slot: Id,
        searching: bool,
    },
    /// The welcome of `candidate`'s commit; `rest` are other candidates.
    Welcome {
        slot: Id,
        candidate: Candidate,
        rest: Vec<Candidate>,
    },
    Claim {
        slot: Id,
        device: PublicKey,
    },
    Commit {
        slot: Id,
    },
    Send {
        channel: Id,
        slot: Id,
        /// The text's, by which its answer finds it; none for what a person
        /// didn't write.
        send_id: Vec<u8>,
        /// The SHA-256 of the envelope sent.
        hash: [u8; 32],
        /// Sent sealed, paid with tokens of these channels and classes; none
        /// signed in.
        paid: Vec<(Id, Class)>,
        /// An earlier try of it may be what the server has stored.
        repeat: bool,
        /// It says nothing: an edit whose message was deleted.
        emptied: bool,
        /// The newest names key, where it carried one that isn't the first.
        names_key: Option<KeyId>,
    },
    /// Where the channels a group carries start in it, or where the channel
    /// `of` ran, in every group so far; `page` waits to be read until then.
    Segments {
        slot: Id,
        of: Option<Id>,
        page: Option<Box<CommitsPage>>,
    },
    /// Taking the change the slot's group needs at `head` before
    /// committing it.
    Lease {
        slot: Id,
        head: u64,
    },
    /// The same for many devices at once.
    Claims {
        slot: Id,
        devices: Vec<PublicKey>,
    },
    /// Asking to be added anew to a slot's group.
    AddAnew,
    /// Taking the slot's group to start it again.
    RestartLease {
        slot: Id,
    },
    /// Where `channel` ran in every group so far, for the slot's group, which
    /// is left once this is known ([`Engine::before_switch`]); `tries` failed.
    LeftSegments {
        slot: Id,
        channel: Id,
        tries: usize,
    },
    /// The entries this device missed, looked through before it leaves its
    /// groups ([`Engine::before_switch`]).
    LogAhead,
    Groups,
    /// What a server that took over holds of what this device names.
    Numbers {
        channel: Id,
        ask: taken_over::Ask,
    },
    /// The newest rows of a channel that carry keys and show nothing.
    ControlRows {
        channel: Id,
    },
    /// `back` where it reads the newest messages, however many pages back.
    History {
        channel: Id,
        back: Option<Back>,
    },
    /// A page of a forum's posts, those last answered before message
    /// `before`.
    Posts {
        channel: Id,
        before: u64,
        newest: bool,
    },
    /// A page of the thread message `root` roots.
    Thread {
        channel: Id,
        root: u64,
        before: u64,
    },
    /// A page of the headlines in the threads `roots` root, before message
    /// `before`; `page` counts from 1.
    Headlines {
        channel: Id,
        roots: Vec<u64>,
        before: u64,
        page: u8,
    },
    /// A page of a channel's pin lists; `page` counts from 1.
    PinLists {
        channel: Id,
        page: u8,
    },
    /// Claiming a keyring request this device can answer with `answer`;
    /// `unclaimed`: answered at once even if another device holds the claim
    /// ([`Device::answers_claimed_request`]); one kept in
    /// [`Channel::late_answers`] is later, unless somebody else's answer
    /// came.
    KeyringClaim {
        channel: Id,
        message: u64,
        asker: PublicKey,
        answer: Box<pb::Content>,
        unclaimed: bool,
    },
    Call(call::PendingCall),
    Upload {
        handle: u64,
        /// The file, where it was paid for with tokens.
        sealed: Option<Box<outbox::sealed::Upload>>,
    },
    RemoveUpload,
    /// Opening a release set.
    OpenSet {
        handle: u64,
    },
    /// This member's unfinished sets in `channel`.
    Sets {
        channel: Id,
    },
    DropSet,
    SetWake,
    /// This device's report key.
    ReportKey,
    /// The open reports this device holds copies of.
    Reports,
    CloseReport,
    /// The stored message a report being filed names.
    ReportMessage(moderation::Filing),
    /// The moderators' report keys, for a report whose message's sealed
    /// bytes are held.
    ReportKeys(moderation::Filing, Vec<u8>),
    /// A report sealed to `reached` of the channel's `moderators`.
    Report {
        channel: Id,
        message: u64,
        reached: usize,
        moderators: usize,
    },
    /// Webhook posts this device may relay.
    WebhookPosts,
    /// Deletions in a channel after message `after`; `stuck`: pages read
    /// from the first that held one this device couldn't open, 0 for none.
    /// `from`: those after this message, up to where
    /// `Channel::deletions_from` has them heard, for an older message
    /// fetched by id; None for those since the last heard.
    Deletions {
        channel: Id,
        after: u64,
        stuck: u8,
        from: Option<u64>,
    },
    /// Send tokens (decision record 0006); the blinded inputs wait in
    /// [`outbox::sealed::Sealing`].
    Tokens,
}

/// A page of a group's commits, part of which may be read already.
#[derive(Debug)]
struct CommitsPage {
    commits: pb::Commits,
    /// Some commit of it was new to this device.
    moved: bool,
}

/// What [`Engine::my_turn`] found.
#[derive(Debug, PartialEq, Eq)]
enum Turn {
    /// This device commits the change now.
    Now,
    /// Another device's commit is awaited, or a claim another holds.
    Later,
    /// The server's claim on the change is asked for.
    Claiming,
}

/// What the server says of a post on a page of them: the replies it has, and
/// when it was last answered, or sent where it wasn't.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PostRead {
    pub id: u64,
    pub at: u64,
    pub replies: u32,
    pub last_reply_at: u64,
    pub last_reply: u64,
}

/// How far a channel was read back from its newest message.
#[derive(Clone, Copy, Debug, Default)]
struct Back {
    pages: u32,
    shown: usize,
    newest: Option<u64>,
    /// The run of rows it is in that show nothing, as [`Channel::empty`].
    empty: Option<(u64, u64)>,
}

/// What a page of history held.
#[derive(Default)]
struct PageRead {
    /// A pin list in it counted.
    pins_counted: bool,
    /// Some message in it couldn't be opened.
    unopened: bool,
    /// The messages in it that show something, here before or to come once
    /// they open.
    shown: usize,
}

/// Something to seal and send in a channel.
// Nearly all that waits is a person's text, so a box would save nothing.
#[allow(clippy::large_enum_variant)]
enum Outgoing {
    /// A person's text, shown once the server accepts it.
    Text(Queued),
    /// A keyring request or answer, never shown.
    Control(pb::Content),
    /// A pin list (`Content.pins`), sent marked as one.
    Pins(pb::Content),
    /// Nothing but the names key being told (telling.rs).
    NamesKey,
}

/// A queued message (a text, reaction or edit, as [`rich::check`] allows)
/// and the id that makes every try of it one message: a reload or a lost
/// answer sends it again, and the server stores it once.
#[derive(Clone)]
struct Queued {
    content: pb::Content,
    send_id: [u8; 16],
    /// The thread it goes in: a text's own, sealed in it too, or for a
    /// reaction or edit its message's, so the thread's pages carry it.
    thread: Option<ThreadRef>,
    /// The webhook post it relays: the webhook, and the post's id. Its
    /// content carries the webhook's mark.
    relay: Option<(Id, u64)>,
    /// When it was queued, Unix seconds; 0 where that isn't known.
    queued_at: u64,
    /// An earlier try may be stored: it went out and no answer came.
    tried: bool,
    /// The log's newest entry as it was tried first; 0 where that isn't known.
    tried_at: u64,
    /// An earlier try went on the signed connection. The server finds that
    /// one only for this device, so it goes sealed no more.
    signed: bool,
    /// The messages a deletion deletes, by id and ref, the one its content
    /// names first; none for anything else.
    deletes: Vec<(u64, [u8; 16])>,
    /// For a deletion: the newest edit of its message that waited here as
    /// it was queued. The person is given its words back should the
    /// deletion not go through. For a text sent again after a failover: the
    /// edit whose words it says, an edit after all should the server have it.
    edit: Option<Box<pb::Edit>>,
    /// The number of the edit whose words a text the hub has says here; 0
    /// where it says its own. One that goes again keeps the number the edit
    /// had at the hub before.
    edited_in: u64,
    /// For a deletion: what it may tell the server, and what it is paid
    /// with next (not kept over a restart, which tries again from the
    /// start).
    signing: Signing,
    pay: Pay,
    /// It shows nothing, so the server wakes no one for it. Not kept over a
    /// restart.
    quiet: bool,
    /// How long it stays, fixed as it was queued.
    lasting: Lasting,
    /// Whether it may go signed in where signed sending asks for that: the
    /// person wrote it knowing it is on, or agreed since. `None` until it is
    /// queued.
    saw_signed: Option<bool>,
    /// The attach secret of each of its files, empty for one uploaded signed
    /// in; none where all were.
    secrets: Vec<Vec<u8>>,
    /// The release set it publishes; empty for none.
    set: Vec<u8>,
}

impl Queued {
    fn new(content: pb::Content) -> Self {
        Self::placed(content, None)
    }

    fn placed(content: pb::Content, thread: Option<ThreadRef>) -> Self {
        Self {
            content,
            send_id: moose_core::keys::random_bytes(),
            thread,
            relay: None,
            queued_at: 0,
            tried: false,
            tried_at: 0,
            signed: false,
            deletes: Vec::new(),
            edit: None,
            edited_in: 0,
            signing: Signing::Never,
            pay: Pay::Control,
            quiet: false,
            lasting: Lasting::default(),
            saw_signed: None,
            secrets: Vec::new(),
            set: Vec::new(),
        }
    }

    /// A webhook post to relay. Its send id comes from the post, so every
    /// try of it is one message; another device relaying the same post is
    /// answered ALREADY_DONE, since the server deletes the post with the
    /// first message. `since`: the stay at the hub that gave it, as one that
    /// took over gives posts its own numbers.
    fn relaying(post: &pb::WebhookPost, since: u64) -> Self {
        let mut send_id = *b"webhook\0\0\0\0\0\0\0\0\0";
        if since != 0 {
            send_id[..8].copy_from_slice(&(since | 1 << 63).to_be_bytes());
        }
        send_id[8..].copy_from_slice(&post.id.to_be_bytes());
        Self {
            content: pb::Content {
                kind: Some(pb::content::Kind::Text(pb::Text {
                    body: post.content.clone(),
                    webhook: Some(pb::WebhookMark {
                        webhook: post.webhook,
                    }),
                    ..Default::default()
                })),
            },
            send_id,
            thread: None,
            relay: Some((post.webhook, post.id)),
            queued_at: 0,
            tried: false,
            tried_at: 0,
            signed: false,
            deletes: Vec::new(),
            edit: None,
            edited_in: 0,
            signing: Signing::Never,
            pay: Pay::Control,
            quiet: false,
            lasting: Lasting::default(),
            saw_signed: None,
            secrets: Vec::new(),
            set: Vec::new(),
        }
    }

    #[cfg(test)]
    fn text(body: &str) -> Self {
        Self::new(pb::Content {
            kind: Some(pb::content::Kind::Text(pb::Text {
                body: body.into(),
                ..Default::default()
            })),
        })
    }

    /// A text's body; empty for a reaction or an edit.
    fn body(&self) -> &str {
        match &self.content.kind {
            Some(pb::content::Kind::Text(t)) => &t.body,
            _ => "",
        }
    }

    /// The edit it is, if it is one that isn't a deletion.
    fn as_edit(&self, channel: Id) -> Option<UnsentEdit> {
        match &self.content.kind {
            Some(pb::content::Kind::Edit(edit)) if !edit.deleted => Some(UnsentEdit {
                channel,
                edit: edit.clone(),
                lasting: self.lasting,
                send_id: self.send_id,
                queued_at: self.queued_at,
            }),
            _ => None,
        }
    }

    /// The message it edits, by id and ref, if it is an edit.
    fn edits(&self) -> Option<(Id, [u8; 16])> {
        match &self.content.kind {
            Some(pb::content::Kind::Edit(edit)) if !edit.deleted => {
                Some((edit.target, edit.target_ref.as_slice().try_into().ok()?))
            }
            _ => None,
        }
    }

    /// The words it puts in front of readers: a text's body, or an
    /// edit's new one. Automod judges these.
    fn said(&self) -> &str {
        said(&self.content)
    }

    /// [`Queued::said`], with a poll's options: all that automod judges.
    fn judged(&self) -> Cow<'_, str> {
        let poll = match &self.content.kind {
            Some(pb::content::Kind::Text(t)) => t.poll.as_ref(),
            _ => None,
        };
        polls::judged(self.said(), poll)
    }

    fn thread(&self) -> Option<ThreadRef> {
        self.thread
    }

    /// A forum post's title, or the one an edit gives it; empty for anything
    /// else.
    fn title(&self) -> &str {
        match &self.content.kind {
            Some(pb::content::Kind::Text(t)) => &t.title,
            Some(pb::content::Kind::Edit(e)) => &e.title,
            _ => "",
        }
    }

    /// Whether it is a webhook's post, which the person didn't write.
    fn is_post(&self) -> bool {
        matches!(&self.content.kind, Some(pb::content::Kind::Text(t)) if t.webhook.is_some())
    }

    /// The files a text carries.
    fn files(&self) -> &[pb::Attachment] {
        match &self.content.kind {
            Some(pb::content::Kind::Text(t)) => &t.attachments,
            _ => &[],
        }
    }

    fn saved(&self) -> pb::QueuedText {
        pb::QueuedText {
            send_id: self.send_id.to_vec(),
            thread: self.thread().map_or(0, |t| t.id),
            thread_hash: self.thread().map_or_else(Vec::new, |t| t.hash.to_vec()),
            disappears_after: self.lasting.after,
            target_time: self.lasting.since,
            content: Some(self.content.clone()),
            webhook: self.relay.map_or(0, |(w, _)| w),
            webhook_post: self.relay.map_or(0, |(_, p)| p),
            queued_at: self.queued_at,
            tried: self.tried,
            tried_at: self.tried_at,
            signed: self.signed,
            deletes: self
                .deletes
                .iter()
                .map(|(id, reference)| pb::QueuedDeletion {
                    id: *id,
                    message_ref: reference.to_vec(),
                })
                .collect(),
            signing: self.signing.saved(),
            edit: self.edit.as_deref().cloned(),
            edited_in: self.edited_in,
            attach_secrets: self.secrets.clone(),
            set: self.set.clone(),
            saw_signed: self.saw_signed == Some(true),
        }
    }

    /// As [`Queued::saved`] kept it.
    fn restored(q: pb::QueuedText, send_id: [u8; 16]) -> Self {
        let thread = match <[u8; 32]>::try_from(q.thread_hash.as_slice()) {
            Ok(hash) if q.thread != 0 => Some(ThreadRef { id: q.thread, hash }),
            _ => None,
        };
        let signing = Signing::restored(q.signing);
        Self {
            content: q.content.unwrap_or_default(),
            send_id,
            thread,
            signing,
            pay: Pay::first(signing),
            relay: (q.webhook_post != 0).then_some((q.webhook, q.webhook_post)),
            queued_at: q.queued_at,
            tried: q.tried,
            tried_at: q.tried_at,
            signed: q.signed,
            deletes: q
                .deletes
                .iter()
                .filter_map(|d| Some((d.id, d.message_ref.as_slice().try_into().ok()?)))
                .collect(),
            edit: q.edit.map(Box::new),
            edited_in: q.edited_in,
            quiet: false,
            lasting: Lasting {
                after: timer::counted(q.disappears_after),
                since: q.target_time,
            },
            saw_signed: Some(q.saw_signed),
            secrets: q.attach_secrets,
            set: q.set,
        }
    }
}

/// The names keys a message carried, and the device that sent it.
struct CarriedNamesKeys {
    /// Whose message it was.
    from: PublicKey,
    first: Option<NamesKey>,
    newest: Option<NamesKey>,
}

impl CarriedNamesKeys {
    fn of(opened: &Opened) -> Self {
        Self {
            from: opened.identity,
            first: opened.names_key,
            newest: opened.newest_names_key,
        }
    }

    fn told(welcome: &WelcomedNamesKeys) -> Self {
        Self {
            from: welcome.by,
            first: welcome.first,
            newest: welcome.newest,
        }
    }
}

/// What is kept of a text that left the queue of `channel`.
fn no_longer_queued(channel: Id, send_id: &[u8; 16]) -> pb::QueuedSince {
    pb::QueuedSince {
        channel,
        text: Some(pb::QueuedText {
            send_id: send_id.to_vec(),
            ..Default::default()
        }),
        done: true,
    }
}

/// What must be saved before `request` goes out. Those named here change
/// nothing here that the server's answer, or asking again, doesn't settle;
/// any other, one added later included, waits for the whole state.
fn kept_for(request: &Request) -> Keep {
    match request {
        Request::Auth(_)
        | Request::OpenSpace(_)
        | Request::GetHead(_)
        | Request::GetEntries(_)
        | Request::GetAttestations(_)
        | Request::GetCommits(_)
        | Request::GetWelcome(_)
        | Request::GetSegments(_)
        | Request::GetGroups(_)
        | Request::GetHistory(_)
        | Request::GetPresence(_)
        | Request::GetVoice(_)
        | Request::GetStatuses(_)
        | Request::SetStatus(_)
        | Request::SetIdle(_)
        | Request::GetHostState(_)
        | Request::AskHost(_)
        | Request::GetSendTokens(_)
        | Request::GetWebhookPosts(_)
        | Request::PreviewInvite(_)
        | Request::ClaimKeyPackage(_)
        | Request::ClaimKeyPackages(_)
        | Request::ClaimCommit(_)
        | Request::AddAnew(_)
        | Request::ClaimKeyringRequest(_)
        | Request::CallPresence(_)
        | Request::SendCallKeys(_)
        | Request::SendMessage(_) => Keep::Soon,
        _ => Keep::State,
    }
}

/// What the app must save before it sends what [`Engine::take`] gave, each
/// covering those before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Keep {
    #[default]
    Nothing,
    /// The state changed in ways a reload learns again from the server:
    /// saved soon, with nothing waiting for it.
    Soon,
    /// What [`Engine::take_queued`] gives, beside the state last saved:
    /// sending a text changes nothing else a reload must know, since the
    /// server stores it once however often it is sent. That it was sent is
    /// kept too: the server forgets one that is deleted, and would store
    /// it again.
    Queued,
    /// The whole state at once, though nothing waits for it: keys were
    /// deleted here, and stay on disk until the next save.
    Now,
    /// The whole state, first: what goes out is a commit, a log entry or a key
    /// package, and a reload that had forgotten it could never read the
    /// channel again; or a message brought a key or a profile no server
    /// tells again.
    State,
}

/// A text of this device's a hub took, as `id` in `channel` of its space
/// `space` on `hub`.
#[derive(Clone)]
struct SentText {
    hub: String,
    space: u64,
    /// Which stay there (`pb::Stay::since`).
    since: u64,
    id: u64,
    channel: Id,
    text: Queued,
    /// When that was heard, by this device's clock.
    taken_at: u64,
    /// The words it had before each edit it says now, and the number of the
    /// edit that gave it those, oldest first, at most
    /// [`messages::own_changes::WORDS_KEPT`].
    earlier: Vec<(u64, pb::Edit)>,
    /// The hub had it from an earlier try, which may name another message or
    /// say other words: it is still to be read ([`Engine::read_what_was_there`]).
    unread: bool,
}

impl SentText {
    fn stay(&self) -> pb::Stay {
        match self.since {
            // Where it was founded no entry names.
            0 => pb::Stay::default(),
            since => pb::Stay {
                hub: self.hub.clone(),
                space: self.space,
                since,
            },
        }
    }
}

/// Files a message may carry, as the server allows.
pub const MAX_ATTACHMENTS: usize = 10;

/// Files of one release an app gathers at most, whatever a server says.
pub const MAX_RELEASE_FILES: u32 = 1_000;
/// Unfinished sets one person has in a community, as a server allows.
const MAX_UNFINISHED_SETS: usize = 3;

/// Webhook posts the server gives at once (GetWebhookPosts).
const WEBHOOK_POSTS_PAGE: usize = 20;

pub(crate) use groups::slot::Slot;

/// One channel's message state.
pub(crate) type Channel = messages::channel::ChannelMessages;
/// One channel's group state.
pub(crate) type ChannelKeys = groups::ChannelKeys;
pub(crate) use messages::FirstOpening;

/// Whether a home relays `request` to the hub, which refuses any other as
/// one it can't read.
fn goes_by_relay(request: &Request) -> bool {
    matches!(
        request,
        // The home itself answers this one.
        Request::OpenSpace(_)
            | Request::GetHead(_)
            | Request::GetEntries(_)
            | Request::SubmitEntry(_)
            | Request::Attest(_)
            | Request::PublishIdentity(_)
            | Request::PublishKeyPackages(_)
            | Request::ClaimKeyPackage(_)
            | Request::ClaimKeyPackages(_)
            | Request::SubmitCommit(_)
            | Request::GetCommits(_)
            | Request::SendMessage(_)
            | Request::GetHistory(_)
            | Request::ClaimKeyringRequest(_)
            | Request::GetWelcome(_)
            | Request::GetAttestations(_)
            | Request::GetPresence(_)
            | Request::SetStatus(_)
            | Request::GetStatuses(_)
            | Request::JoinVoice(_)
            | Request::GetVoice(_)
            | Request::CreateUpload(_)
            | Request::RemoveUpload(_)
            | Request::OpenSet(_)
            | Request::GetSets(_)
            | Request::DropSet(_)
            | Request::ClaimCommit(_)
            | Request::GetSegments(_)
            | Request::GetGroups(_)
            | Request::CallPresence(_)
            | Request::SendCallKeys(_)
            | Request::SetWake(_)
    )
}

/// Whether asking again for what the server refused with `code` is in vain.
fn refuses_for_good(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::Malformed | ErrorCode::NotPermitted | ErrorCode::EntryRefused
    )
}

/// Whether the log shows who sent `opened`, which the server dates `at`, as
/// a member then: what a stored message opened without the group's member
/// list must show, since whoever holds the group's keys can seal one in any
/// name.
fn sent_by_member(community: Option<&Community>, opened: &Opened, at: u64) -> bool {
    community.is_some_and(|c| c.sender_known(&opened.identity, &opened.device, at))
}

/// When `m`, or what was written last in the thread it starts, was stored; 0
/// where it shows nothing.
fn written_at(m: &pb::StoredMessage) -> u64 {
    match m.control || m.deletion {
        true => 0,
        false => m.server_time.max(m.last_reply_at),
    }
}

/// Whether a right key may yet open `m`, which failed to open with those
/// held. Only a text stored at the epoch its envelope names can be one a
/// member sealed then, and only a key no other member's text has confirmed
/// can be wrong: any other text that fails is no reason to ask.
fn may_lack_key(group: &Group, channel: Id, m: &pb::StoredMessage) -> bool {
    pb::Envelope::decode(m.envelope.as_slice()).is_ok_and(|e| e.epoch == m.epoch)
        && !group.holds_confirmed_key(channel, m.epoch)
}

/// Where a log splits whose other side starts with the entry `sequence`:
/// the index of the last entry both sides have, and the one this log has to
/// reach to be judged, which is one more where it must hold what was
/// `refused`. None for a sequence no log on this device could reach.
fn split_at<N: TryFrom<u64>>(sequence: u64, refused: bool) -> Option<(N, N)> {
    let base = sequence.checked_sub(1)?;
    let reaches = base + u64::from(refused);
    Some((N::try_from(base).ok()?, N::try_from(reaches).ok()?))
}

fn keep_early(early: &mut Vec<pb::StoredMessage>, m: pb::StoredMessage) {
    if early.len() == MAX_EARLY {
        early.remove(0);
    }
    early.push(m);
}

/// The words a person's message puts in front of readers: a text's body,
/// or an edit's new one; none for a reaction.
pub(crate) fn said(content: &pb::Content) -> &str {
    match &content.kind {
        Some(pb::content::Kind::Text(t)) => &t.body,
        Some(pb::content::Kind::Edit(e)) => &e.body,
        _ => "",
    }
}

/// Whether `pending` is a side lost to a failover, given to the log.
fn carries_lost(pending: &Pending) -> bool {
    matches!(pending, Pending::Submit(entry)
        if matches!(open_change(entry), Some(Change::LostBranch(_))))
}

fn open_change(entry: &Signed) -> Option<Change> {
    moose_core::community::open_entry(entry)
        .ok()
        .and_then(|(e, _)| e.change)
}

/// The figures of [`benchmark_engine`], in milliseconds.
#[doc(hidden)]
#[derive(Debug)]
pub struct EngineBenchmark {
    pub entries: usize,
    /// Restoring a device that joins at the end of the log, saved with no
    /// groups: its engine replays the whole log as a joining device does,
    /// short of the network.
    pub joined_ms: f64,
    /// Restoring the same device saved with its groups at the head.
    pub restored_ms: f64,
}

/// Times [`Engine::restore`] (the fastest of three) on the log of
/// [`moose_core::community::benchmark_replay`] for `members` and
/// `entries`, as the device of the person who joins at its end.
#[doc(hidden)]
pub fn benchmark_engine(
    members: usize,
    entries: usize,
    now_ms: &dyn Fn() -> f64,
) -> Result<EngineBenchmark, ClientError> {
    let built = moose_core::community::benchmark_log(members, entries)
        .expect("the benchmark's log follows the community's rules");
    let state = |replay_from: u64| {
        pb::ClientState {
            identity_seed: built.newcomer.to_seed().to_vec(),
            device_seed: built.newcomer_device.to_seed().to_vec(),
            document: Some(built.newcomer_document.clone()),
            certificate: Some(built.newcomer_certificate.clone()),
            log: built.log.clone(),
            replay_from,
            ..Default::default()
        }
        .encode_to_vec()
    };
    // The fastest of three, to leave out a busy machine's noise.
    let time = |saved: Vec<u8>| -> Result<f64, ClientError> {
        let mut fastest = f64::INFINITY;
        for _ in 0..3 {
            let started = now_ms();
            let engine = Engine::restore(&saved, "chat.example")?;
            fastest = fastest.min(now_ms() - started);
            assert!(
                engine.member() && !engine.replay.tracker.waiting(),
                "not replayed as a member"
            );
        }
        Ok(fastest)
    };
    Ok(EngineBenchmark {
        entries: built.log.len(),
        joined_ms: time(state(0))?,
        restored_ms: time(state(built.state.head_sequence))?,
    })
}

/// The parts of a whole join, in milliseconds: from the joining device's
/// join entry being ordered until its first channel opens, short of the
/// events, the claim, ordering and round trips.
#[doc(hidden)]
#[derive(Debug)]
pub struct JoinBenchmark {
    /// The joining device replaying the community's log.
    pub replay_ms: f64,
    /// The committer computing the add.
    pub add_ms: f64,
    /// The committer uploading the commit and the tree beside it.
    pub upload_ms: f64,
    /// The joining device downloading its welcome and the tree.
    pub download_ms: f64,
    /// The joining device joining by them.
    pub join_ms: f64,
    /// Each other device applying the add, once per shared group the
    /// joiner enters.
    pub apply_ms: f64,
    /// The add's commit, welcome and tree, in bytes.
    pub add_bytes: [usize; 3],
    /// A device back after `away` others joined: restoring its saved
    /// engine, then applying their adds one after another in a shared
    /// group, and downloading those commits.
    pub restore_ms: f64,
    pub away_ms: f64,
    pub away_download_ms: f64,
}

impl JoinBenchmark {
    /// The sum of the parts that run one after another.
    pub fn total_ms(&self) -> f64 {
        self.replay_ms.max(self.add_ms + self.upload_ms) + self.download_ms + self.join_ms
    }
}

/// Times a whole join into a community of `members` (three devices each,
/// as [`benchmark_engine`]'s log, with `entries` entries) whose text
/// channels share one group of `devices` devices, over links of `mbit`
/// Mbit/s: the joiner's replay runs while the committer computes and
/// uploads the add, then the joiner fetches its welcome and the tree and
/// joins. Also times a device back after `away` others joined.
#[doc(hidden)]
pub fn benchmark_join(
    members: usize,
    entries: usize,
    devices: usize,
    away: usize,
    mbit: f64,
    now_ms: &dyn Fn() -> f64,
) -> Result<JoinBenchmark, ClientError> {
    let replay = benchmark_engine(members, entries, now_ms)?;
    let group = moose_e2ee::encryption::benchmark(devices, away, now_ms)?;
    let transfer = |bytes: usize| bytes as f64 * 8.0 / (mbit * 1_000_000.0) * 1000.0;
    let [commit, welcome, tree] = group.add_bytes;
    Ok(JoinBenchmark {
        replay_ms: replay.joined_ms,
        add_ms: group.add_ms,
        upload_ms: transfer(commit + welcome + tree),
        download_ms: transfer(welcome + tree),
        join_ms: group.added_join_ms,
        apply_ms: group.add_process_ms,
        add_bytes: group.add_bytes,
        restore_ms: replay.restored_ms,
        away_ms: group.later_adds_ms,
        away_download_ms: transfer(commit * away),
    })
}

/// How long after the hub was lost a refused failover is tried again by
/// itself, and how often ([`Engine::fail_over_again`]).
const FAILOVER_SOON_SECONDS: u64 = moose_core::community::FAILOVER_AFTER_SECONDS + 10 * 60;
const FAILOVER_RETRY_MS: u64 = 60_000;

/// A server's frame. Every number the engine takes from a server comes in one,
/// so none is so high that counting on from it goes wrong.
fn server_frame(bytes: &[u8]) -> Result<pb::ServerFrame, ClientError> {
    let frame = pb::ServerFrame::decode(bytes).map_err(|_| ClientError::Malformed)?;
    let within = moose_proto::within_bounds(bytes);
    within.then_some(frame).ok_or(ClientError::Malformed)
}

/// Whether `entry` is a failover move ([`Engine::fail_over`]).
fn is_failover(entry: &Signed) -> bool {
    matches!(decode_entry(entry).and_then(|e| e.change),
        Some(Change::HubMove(m)) if m.reason == pb::MoveReason::Failover as i32)
}

/// The hub a failover move, `entry`, left, as its signer's own report
/// names it.
fn left_by_failover(entry: &Signed) -> Option<String> {
    let (e, author) = moose_core::community::open_entry(entry).ok()?;
    let Some(Change::HubMove(m)) = e.change else {
        return None;
    };
    if m.reason != pb::MoveReason::Failover as i32 {
        return None;
    }
    m.reachability.iter().find_map(|r| {
        let report = pb::Reachability::decode(r.body.as_slice()).ok()?;
        let hub = moose_core::address::Host::parse(&report.hub).ok()?;
        (report.member == author.to_vec()).then(|| hub.to_string())
    })
}

/// An entry's content, decoded without checking its signature: only for
/// an entry the community's replay checks before anything acts on it.
fn decode_entry(entry: &Signed) -> Option<pb::CommunityEntry> {
    #[cfg(test)]
    DECODED.with(|n| n.set(n.get() + 1));
    if entry.body.len() > moose_core::community::MAX_ENTRY_BYTES {
        return None;
    }
    moose_core::community::decode_entry(&entry.body)
}

#[cfg(test)]
thread_local! {
    /// How many entries of the log were decoded.
    static DECODED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod cut_short;
#[cfg(test)]
mod replies_tests;
