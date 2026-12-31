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

mod apart;
mod asking;
mod behind;
pub use behind::Unsure;
use behind::only_binds;
#[cfg(test)]
mod breaks;
mod call;
mod called;
pub use called::{Called, Last};
mod catch_up;
mod failed;
mod group_names;
use group_names::{GroupNames, RETRY_MAX_MS as NAMES_RETRY_MAX_MS};
mod lacking;
mod leaving;
mod lost;
mod messages;
mod missing_keys;
mod opened;
mod place;
mod presence;
mod renewing;
pub use renewing::RENEWED;
mod restore;
mod restored;
mod sealed;
mod split;
mod taken_over;
mod telling;
mod told_keys;
mod trust;
mod unanswered;

pub use call::keys::{EXPIRE_MS, LEFT_GRACE_MS, Person, Put, RENEW_MS, UNHEARD_MS};
pub use catch_up::MAX_MEMBER_ENTRIES;
pub use messages::timer::{Lasting, ServerClock};
pub use messages::{mentions, rich};
use messages::{moderation, timer};
pub use moose_core::status::Status;
use presence::Statuses;
pub use presence::{Source, Wish};
pub use sealed::Signing;
use sealed::{DeletionPlan, Pay, TextPlan};
use telling::Telling;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use catch_up::Gossip;
pub use lacking::{Again, MissingChange, WentOn};
pub use messages::moderation::{Report, Reported};
use missing_keys::{Answered, LateAnswers, MissingKeys};
pub use moose_core::gossip::Trust;
use opened::Openings;
pub use opened::{HOLDS_OPENED, Opening};
use place::{AloneWith, Anew, Looked, OutAt, Outside, Restarts, Rounds, Seek, Started};
pub use place::{Awaits, Place};
pub use restored::Restored;
use restored::Restoring;
pub use taken_over::{LeftOpen, StillThere, Takes, Taking, WayIn};
use trust::{Attestations, AwayAnswers};
pub use trust::{Away, InCharge};
use unanswered::Asked;

use moose_core::community::{
    Community, Effect, EntryError, Given, Id, entry_hash, sign_entry, sign_entry_with,
};
use moose_core::deletion::{self, MAX_DELETIONS};
use moose_core::identity::Document;
use moose_core::keys::{PublicKey, Purpose, SigningKey};
use moose_core::names::{self, KeyId, NamesKey, NamesKeys};
use moose_core::permissions::Permissions;
use moose_core::tokens::Class;
use moose_e2ee::encryption::{
    Assignment, AssignmentChange, Device, EncryptionError, Group, GroupMode, Head, HeldKey,
    KeyringSecret, LeavingChannel, Opened, ReaderTracker, Readers, WelcomedNamesKeys, commit_frame,
    group_id, parse_group_id,
};
use moose_proto::COMMIT_PART_BYTES;
use moose_proto::Message as _;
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
/// The most recently opened messages whose body ids a snapshot keeps
/// (about 200 KiB), so a reload still shows a message once.
const OPENED_KEPT: usize = 4096;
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

/// A device that couldn't be added.
#[derive(Default)]
struct Unclaimable {
    at: u64,
    times: usize,
    /// The server had no package of it, rather than none of use.
    none: bool,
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
    /// A forum post's title, as sealed; empty for none.
    pub title: String,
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
    /// The server knows its sender: this device sent it signed in. Not set
    /// on what comes from the server, whose word on it would have a later
    /// deletion tell what the server didn't know.
    pub server_knows: bool,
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
}

impl Sending {
    pub fn new(content: pb::Content) -> Self {
        Self {
            content,
            thread: None,
            send_id: None,
            again: false,
            lasting: None,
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
            history,
            thread: None,
            title: String::new(),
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
    },
    /// A page of the thread message `root` roots.
    Thread {
        channel: Id,
        root: u64,
        before: u64,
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
        sealed: Option<Box<sealed::Upload>>,
    },
    RemoveUpload,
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
    /// [`sealed::Sealing`].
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
    /// The attach secret of each of its files, empty for one uploaded signed
    /// in; none where all were.
    secrets: Vec<Vec<u8>>,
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
            secrets: Vec::new(),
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
            secrets: Vec::new(),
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

    fn thread(&self) -> Option<ThreadRef> {
        self.thread
    }

    /// A forum post's title; empty for anything else.
    fn title(&self) -> &str {
        match &self.content.kind {
            Some(pb::content::Kind::Text(t)) => &t.title,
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
            secrets: q.attach_secrets,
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

/// A message opened: its number and ref, and the first and the last stay
/// (`pb::Stay::since`) it was opened in under that number.
struct FirstOpening {
    id: u64,
    reference: Option<[u8; 16]>,
    since: u64,
    last: u64,
}

impl FirstOpening {
    fn of(o: &moose_e2ee::encryption::Opened, id: u64, stay: u64) -> Self {
        Self {
            id,
            reference: Some(moose_e2ee::encryption::message_ref(&o.identity, &o.nonce)),
            since: stay,
            last: stay,
        }
    }
}

/// Files a message may carry, as the server allows.
pub const MAX_ATTACHMENTS: usize = 10;

/// Webhook posts the server gives at once (GetWebhookPosts).
const WEBHOOK_POSTS_PAGE: usize = 20;

/// A group and the work on it: the group carries the channels
/// [`Engine::slot_channels`] names.
#[derive(Default)]
struct Slot {
    group: Option<Group>,
    /// While `group` replaces it (unordered): the group it replaces, kept
    /// in case another commit is ordered first.
    previous: Option<Group>,
    /// The look through the commits that is under way, and the last one.
    seek: Option<Seek>,
    looked: Option<Looked>,
    /// Changes, by group and epoch, that the server said on this connection
    /// hold no welcome for this device: not asked about at each newer one.
    no_welcome: BTreeSet<(Vec<u8>, u64)>,
    /// Where the server said last that the group began, and stands.
    seen: (u64, u64),
    /// The first change of the group that stands that this device couldn't
    /// go on with by the doing of its sender: named to the server where this
    /// device starts another for it.
    unreadable_at: Option<u64>,
    /// It ordered too many of this member's: the next one goes from this time
    /// on, unless an entry after this one changes the readers.
    not_before: Option<(u64, u64)>,
    /// The group was created here and its first commit isn't ordered yet;
    /// losing that race drops it.
    unordered: bool,
    /// A step (fetching commits, claiming packages, committing, sending)
    /// is in flight; another sync waits for it.
    busy: bool,
    /// Something happened while busy that needs another sync.
    again: bool,
    /// This device's commit sent and not yet answered: after a lost
    /// answer, finding it among the group's commits merges it.
    sent_commit: Option<Vec<u8>>,
    /// Key packages claimed for the commit being prepared.
    claims: BTreeMap<PublicKey, Option<Vec<u8>>>,
    /// The group epoch at which the server was last asked where the
    /// segments of channels the group doesn't carry yet start.
    segments_asked: Option<u64>,
    /// The channels whose whole run the server was asked for on this
    /// connection, as this group lacks them where it stands, each with the
    /// entry that took it out of here ([`Engine::lacks`]): asked for once,
    /// whatever came of it, so a group never waits on them again.
    traced: BTreeSet<(Id, Option<u64>)>,
    /// Questions about segments in a row that the server failed at.
    segments_failed: usize,
    /// With shared groups: the sequence of the entry that started (or
    /// formed again) the group under this name, as this device replayed
    /// it: until a commit names that entry or a later one, no device holds
    /// the group, and one that may send in it starts it.
    started_at: Option<u64>,
    /// With shared groups: the log head at which the server last refused
    /// this group's commits or segments. A refusal is taken as this device
    /// being behind once per head; a second at the same head is told.
    refused_at: Option<u64>,
    /// The devices the server ranked to commit the change at this head,
    /// in order, from its latest `GroupBehind` for the group.
    ranked: Option<(u64, Vec<PublicKey>)>,
    /// The change (by the head it must cover) this device found the group
    /// needs, and when: its turn to commit counts from then.
    waiting: Option<(u64, u64)>,
    /// When this device next looks whether it is its turn to commit.
    turn_at: Option<u64>,
    /// How often in a row the server refused a text because the
    /// conversation left it ([`LEFT_TRIES`]).
    left: u8,
    /// How often in a row it said that the conversation is still on its way.
    moving: u8,
    /// How long no group has held this device, and what comes of that.
    outside: Outside,
    /// Whoever let it into the group that stands, while it may be nobody
    /// else's.
    alone_with: Option<AloneWith>,
    /// Where this device last came to be in no group here: a welcome from
    /// before leads only there again. A last-resort package opens such a one
    /// however often.
    out_at: Option<OutAt>,
    /// How often this device started the group again lately.
    restarts: Restarts,
    /// How often the group was replaced lately, by whomever.
    rounds: Rounds,
    /// How often it waited since for the server to say its time.
    time_unheard: usize,
    /// The devices that asked to be added anew.
    anew: BTreeMap<PublicKey, Anew>,
    /// Sends and commits refused in a row as behind, with nothing new from
    /// the server since the first ([`REFUSED_WAITS_MS`]).
    refusals: usize,
    /// Nothing is tried again before then, unless something new comes.
    retry_at: Option<u64>,
    /// The log head whose change this device holds the server's claim on, or
    /// makes without one as newer entries overtook its claim.
    lease: Option<u64>,
    /// Another device holds the claim: not tried for again before then.
    lease_held_until: Option<u64>,
    /// The server was asked for the group, to start it again, and this
    /// device may do so from this time on.
    restart_from: Option<u64>,
    /// That is as the server let this device start it, not another.
    start_claimed: bool,
    /// A commit the server gave names this log head, past this device's;
    /// the log was fetched again this many times for it, and is fetched
    /// next (or the server taken for hiding) at this time.
    beyond: Option<(u64, u32, u64)>,
    /// The welcomes, by group and epoch, that name an entry the log here
    /// doesn't have.
    early: BTreeMap<(Vec<u8>, u64), Early>,
}

/// A welcome that came before the log entry it names: not asked for again
/// while the log is as it was, since the entry may never come.
struct Early {
    /// The log's end as it was tried.
    tried: Head,
    /// The entry the server knows its change by: once that is here, it is
    /// tried again.
    logged: u64,
}

/// A channel's messages: what waits to be sent, and what was shown.
#[derive(Default)]
struct Channel {
    /// The channel's keys from a group no longer held (another device
    /// replaced it, or the channel moved out of it), kept until a group
    /// carrying the channel holds this device; or, when `inherited`, the
    /// keys this browser held under the account's keys before a key
    /// change, or those of a group too large for this device to start
    /// again ([`Engine::taken_out`]), kept until a group holds this device.
    kept_keys: Vec<HeldKey>,
    /// Where this device stood, which others may not have.
    stays: apart::Stays,
    telling: told_keys::Telling,
    /// `kept_keys` came from before a key change or from a large group: they
    /// open history, but don't make this device start a group of its own,
    /// since the members add it as they would any new device.
    inherited: bool,
    /// `kept_keys` came from a group that went on without this device (a
    /// replacement that left it out, or groups left when the server
    /// changed mode), so with shared groups this device may start one.
    /// Keys kept from a channel moving between groups don't count: the
    /// group it moved to is standing, and adds this device.
    left_out: bool,
    /// Texts and keyring messages waiting to be sealed and sent, oldest
    /// first.
    outbox: VecDeque<Outgoing>,
    /// The longest run of rows read that show nothing: from below the first
    /// id down to the second.
    empty: Option<(u64, u64)>,
    /// The secrets that open the answers to this device's keyring
    /// requests on this connection, at most [`missing_keys::SAVED_UP`]: an
    /// answer to an earlier request may come after a later one is made.
    keyring: Vec<KeyringSecret>,
    /// What it lacks keys for, and the asking.
    missing: MissingKeys,
    /// What the app was told it waits for ([`Event::Awaits`]).
    awaits: Option<Awaits>,
    /// Whether the app was told so ([`Event::LacksKeys`]).
    lacks_told: bool,
    /// Keyring requests this device claimed on this connection, so one
    /// seen again in history isn't answered twice.
    keyring_claimed: BTreeSet<u64>,
    /// Requests this device may still answer later.
    late_answers: LateAnswers,
    /// Messages that arrived before the group could open them.
    early: Vec<pb::StoredMessage>,
    /// Messages that came after a change they were written before, to be read
    /// from the server's history ([`Engine::ask_late`]).
    late: BTreeSet<u64>,
    /// The group carrying the channel follows the log; its history was
    /// asked for.
    ready: bool,
    /// Its newest messages came since.
    newest_read: bool,
    /// Whether those were all it has.
    whole: Option<bool>,
    /// When the newest message here was stored, in any thread, as far as this
    /// device heard.
    written_at: u64,
    /// The last text the server refused, for which the log was fetched.
    refused: Option<Vec<u8>>,
    /// What the person was last told keeps this device out of it.
    place: Place,
    /// How long this device was out of it, up to the end of the last
    /// connection ([`Outside`]).
    out_ms: u64,
    /// Message ids already shown.
    seen: BTreeSet<u64>,
    /// The ids of the messages opened ([`Opened::body_id`]), each with the
    /// stored message it was first opened as, so one the server stores or
    /// sends again under another id is shown once.
    opened: BTreeMap<[u8; 32], FirstOpening>,
    /// The pin list shown: its message id and its pins.
    pins: Option<(u64, Vec<ThreadRef>)>,
    /// Up to which message this device heard of every deletion here, in
    /// any thread; None while it has read nothing here that one could name.
    heard_deletions: Option<u64>,
    /// It heard of every deletion from this message up to `heard_deletions`;
    /// one before it may name an older message, fetched by id.
    deletions_from: u64,
    /// It heard of them all on this connection, so each that arrives moves
    /// `heard_deletions` on.
    deletions_caught_up: bool,
    /// The deletions made while this device was away are asked for: an edit
    /// waits for them, as its message may be among those deleted.
    asking_deletions: bool,
}

/// What signing in waits for where the server forms its groups the other way
/// now ([`Engine::settle_before_switch`]).
struct BeforeSwitch {
    /// The server's answer, to go on with.
    ready: pb::Ready,
    /// The log and its readers with the entries this device missed.
    log: Community,
    tracker: ReaderTracker,
    /// Questions still unanswered.
    left: usize,
}

pub struct Engine {
    keys: Keys,
    /// This account's profile key, sent with each text; empty for none.
    profile_key: Vec<u8>,
    device: Device,
    /// The calls this device is in, of which nothing reaches saved state.
    calls: call::Calls,
    server_name: String,
    /// The log this engine follows: 0 is the server's community, any
    /// other a conversation hosted beside it. Only space 0's engine signs
    /// in; the others open their space on the signed-in connection.
    space: u64,
    /// Reading a replica ([`Engine::read_at`]): the server and space this
    /// conversation was followed at before, which `server_name` and
    /// `space` return to. Nothing is written meanwhile.
    reading: Option<(String, u64)>,
    /// With `reading`: the replica's server is this device's home, which
    /// relays every request, signed for the hub, to the hub and its
    /// answers back ([`Engine::relay_through`]), so the conversation is
    /// written as well as read.
    relaying: bool,
    intent: Intent,
    /// Signs in for the other spaces on its connection, and follows no log
    /// of its own: the server's community moved away, and its engine
    /// follows it at its hub ([`Engine::sign_in_only`]).
    only_signs_in: bool,
    signed_in: bool,
    member: bool,
    /// Was a member and no longer is: kicked, banned or left.
    removed: bool,
    /// The founding entry's hash the invite named: a server whose log
    /// starts anywhere else is serving another community, and nothing of
    /// it is taken.
    pinned_root: Option<moose_core::community::Hash>,
    /// The names keys held of those the log names.
    names_keys: NamesKeys,
    /// Keys offered (by an invite, a link or a message) that the log doesn't
    /// name, or not yet; at most [`NAMES_KEYS_WAITING`] but for those
    /// restored, until the log is replayed. Each with the member whose
    /// message brought it, where one did since the app started.
    names_keys_waiting: Vec<(NamesKey, Option<PublicKey>)>,
    /// How many names keys the log named when `names_keys` was last brought
    /// in step with it.
    names_keys_named: usize,
    /// The names keys this device told others, or heard from them, of those
    /// no other opens.
    names_keys_told: BTreeSet<KeyId>,
    /// The one being told.
    names_key_telling: Option<Telling>,
    /// When to name a new key after someone left, or to join those held,
    /// unless another app has by then (Unix ms; [`leaving`]); and the newest
    /// key that links others, as that was drawn.
    names_key_due_at: Option<u64>,
    /// The entry this app is to write that ends tokens ([`renewing`]).
    renewing: Option<renewing::Renewing>,
    names_key_due_after: Option<KeyId>,
    /// Whose keys put that off already, each of them once.
    names_key_put_off_by: BTreeSet<PublicKey>,
    /// The log's newest names key where this device lacks it.
    newest_missing: Option<lost::Missing>,
    /// The names keys this device lacks that it saw as the log's newest, with
    /// since when it waits for each (ms).
    names_waited: BTreeMap<KeyId, u64>,
    /// Since when (ms) it had no connection by which they could come.
    names_away: Option<u64>,
    /// Since when this device has held no key of the names here, Unix ms.
    names_lacked_since: Option<u64>,
    /// The newest of them, where this device lacks it, and when it asks
    /// another for it ([`Engine::ask_for_names`]).
    names_ask: Option<lost::NamesAsk>,
    /// The changes on their way that may name a key though others may hold
    /// one ([`Engine::change_anew`]).
    anew: Vec<Change>,
    /// When this device last told one by a message for that alone, Unix ms.
    names_key_row_at: Option<u64>,
    /// Whether that was looked at on this connection.
    names_key_looked: bool,
    /// A key was made for a log that names none, on this connection.
    naming_sent: bool,
    /// What changed and what went out since [`Engine::take_keep`].
    keep: Keep,
    /// The texts queued, and those done with, since [`Engine::take_queued`].
    queued: Vec<pb::QueuedSince>,
    /// Messages this device keeps may be older than its record of the
    /// deletions it heard of: it asks for all of them in each channel it
    /// has no record for.
    deletions_missed: bool,
    /// This member's own profile (moose-core `member::profile`), when it
    /// takes part under a member key.
    own_profile: Vec<u8>,
    /// Who they were before, by [`Engine::set_own_former`].
    own_former: Vec<PublicKey>,
    /// Who was seen behind each member key, as the profiles members' texts
    /// carry say.
    behind: BTreeMap<PublicKey, behind::Behind>,
    /// What logs that lost to another had bound member keys to.
    lost_bindings: BTreeMap<PublicKey, Vec<behind::Commitment>>,
    /// When an entry of its own binds this member's key, unless another has by
    /// then (Unix ms; [`behind`]), and how often one was refused.
    bind_at: Option<u64>,
    binds_refused: u32,
    wrote: Option<behind::Wrote>,
    /// What logs say everybody is called ([`Engine::called`]), read on as it is
    /// asked for.
    log_names: std::cell::RefCell<called::LogNames>,
    /// The server's log started elsewhere: nothing more is fetched.
    wrong_community: bool,
    /// Members with a device connected, as the server last said.
    online: BTreeSet<PublicKey>,
    /// Who LiveKit lists in each channel's call, as the server last said:
    /// (identity, device) pairs.
    voice: BTreeMap<Id, Vec<(PublicKey, PublicKey)>>,
    /// When (Unix ms) each call in `voice` was seen to start: only a call
    /// an event showed beginning on a connection whose calls were already
    /// known, so one found on connecting is never taken as new.
    call_started: BTreeMap<Id, u64>,
    /// The server answered `GetVoice` on this connection.
    voice_known: bool,
    /// Who is online was asked on this connection.
    presence_asked: bool,
    /// The server answered that on this connection: `online` is known.
    presence_known: bool,
    moderation: moderation::Moderation,
    /// Sealed sending: tokens and requests posted with no session.
    sealing: sealed::Sealing,
    /// The log, entry `i` at sequence `i`, and its replay.
    log: Vec<Signed>,
    community: Option<Community>,
    /// Each channel's readers, and what each entry changed in them, so a
    /// commit's readers can be found for the head it names.
    tracker: ReaderTracker,
    /// Each text channel's group, as the log replays.
    assignment: Assignment,
    group_names: GroupNames,
    /// Whether this device relays webhook posts it may relay.
    relays: bool,
    /// Webhook posts are being asked for; another ask waits for the answer.
    asking_posts: bool,
    /// To be asked for once the log is read, which says what this member may
    /// relay.
    posts_wait_for_log: bool,
    /// Until when the posts relayed so far last ([`POST_MS`] each), and when
    /// the next are asked for where that is too far off.
    posts_until: u64,
    posts_at: Option<u64>,
    posts_again: bool,
    /// The last answer was a full page: more are asked for once its posts
    /// are sent.
    posts_more: bool,
    /// Groups, by the name of the group in each.
    slots: BTreeMap<Id, Slot>,
    channels: BTreeMap<Id, Channel>,
    /// Requests sent and not yet answered, kept whole to send again if the
    /// server refuses one as too fast.
    requests: BTreeMap<u64, (Pending, Request)>,
    /// Requests waiting for the rate allowance, each with the earliest
    /// time (ms) it may go.
    queue: VecDeque<(u64, Pending, Request)>,
    tokens: f64,
    refilled_ms: u64,
    /// Uploads in parts refused for want of a place since one was taken:
    /// each refusal doubles the wait before the next 8 MiB first part.
    parts_refused: u32,
    /// Waits in a row that ended with a request refused as too fast, and until
    /// when the last of them goes.
    too_fast: (u32, u64),
    /// The requests the server failed at that go again
    /// ([`Engine::goes_again`]), with how often in a row it did.
    server_failed: Vec<(Request, usize)>,
    /// A join was refused as it was dated ([`Engine::joins_at`]).
    joins_late: bool,
    /// How often in a row it waited after that ([`JOINS_AGAIN`]).
    joins_waited: usize,
    /// When a lost side the server doesn't take yet is offered to it again, and
    /// whether the person knows.
    carries_at: Option<u64>,
    /// When the person is told that what they wrote waits for the log to list
    /// this device; 0 once they were.
    unlisted_at: Option<u64>,
    carries_later: bool,
    uploads: u64,
    /// Devices whose key package request found none, or none that can be
    /// used, with when (ms).
    unclaimable: BTreeMap<PublicKey, Unclaimable>,
    /// Each question asked lately ([`Engine::asks_at`]).
    asked_lately: BTreeMap<Vec<u8>, asking::Lately>,
    /// How far this device's changes brought each group on this connection:
    /// the log entry it follows, and how many devices are missing or too many
    /// ([`Engine::change_taken`]).
    brought_to: BTreeMap<Id, (u64, usize)>,
    /// How often this engine was told to read anew, never less than a time
    /// in Unix seconds, so that none comes twice
    /// ([`Engine::times_read_anew`]).
    times_read_anew: u64,
    next_id: u64,
    /// Changes to sign and submit, one at a time, on top of the log.
    changes: VecDeque<Asked>,
    /// What is still to be settled after failovers.
    unsettled: taken_over::Unsettled,
    /// How often in a row the server said that the conversation is still on
    /// its way there.
    moving_tries: u8,
    /// Which stay at its hub this device is in (`pb::Stay::since`), once the
    /// log said so.
    stay: Option<u64>,
    /// The deletions of members' own messages heard lately.
    deleted_lately: VecDeque<pb::DeletedByAuthor>,
    submitting: bool,
    /// The change submitted last, its names plain: signed again, they are
    /// sealed under the key the log names by then.
    submitted: Option<Asked>,
    /// One whose answer never came, or that met another entry in its place,
    /// until the log shows what became of it; those queued wait for that.
    unanswered: Option<unanswered::Unanswered>,
    /// Where this device's own entries landed while changes waited: they
    /// aren't in the way of those.
    changes_landed: BTreeSet<u64>,
    /// The log's head when the changes waiting were last held against it.
    changes_looked_at: Option<u64>,
    /// The change at the front was refused once and is being signed again.
    retried: bool,
    /// Times in a row the entry sent last was told STALE_HEAD and is signed
    /// again for it (see `failed`).
    races: u32,
    /// The key packages sent with the last entry, until the server says it
    /// stored them: an entry that met another is sent again with the same.
    offered: Option<pb::PublishKeyPackages>,
    /// The server forms its groups the other way since: signing in goes on
    /// once what the groups held still need is known.
    before_switch: Option<Box<BeforeSwitch>>,
    /// The channel the person looks at ([`Engine::set_open_channel`]).
    open_channel: Option<Id>,
    /// Requests sent since the last read of a channel's messages.
    since_read: u32,
    fetching_entries: bool,
    /// Whether this connection has published key packages, or found the
    /// server holding enough of them.
    published: bool,
    /// The key packages the server said it holds for this device: the
    /// last-resort one's reference, and how many others.
    packages_held: (Vec<u8>, u32),
    /// From when until when (Unix seconds) the key packages are valid that the
    /// server holds, on this connection, and this device the secrets of.
    packages_dated: Option<(u64, u64)>,
    /// The server holds the newest set of key packages, and older ones
    /// weren't deleted since ([`Engine::forget_old_packages`]).
    old_packages: bool,
    /// The highest version of this identity's document read from the log
    /// and raised as [`Event::OwnDocument`].
    offered_version: u64,
    /// The digest of the last document of this identity read from the log
    /// at this device's own version but differing from its own (a fork),
    /// raised as [`Event::OwnDocument`] for the app to merge.
    offered_fork: Option<[u8; 32]>,
    gossip: Gossip,
    restoring: Restoring,
    /// The requests for keys this device answered lately, by who asked.
    answered: Answered,
    told: told_keys::Told,
    attestations: Attestations,
    away: AwayAnswers,
    /// The round trips the member devices shared, to place the hub by.
    measured: presence::Measured,
    /// This device's texts hubs took lately, newest last, at most
    /// `SENT_KEPT`: sent again if a split drops them.
    sent: VecDeque<SentText>,
    /// Those before, by number.
    sent_before: Vec<pb::SentBefore>,
    /// As this server's last Ready said.
    hub_clears: bool,
    max_file: u64,
    door: String,
    openings: Box<Openings>,
    statuses: Box<Statuses>,
    server_clock: ServerClock,
    /// How each request under way through the home is dated.
    relay_dated: BTreeMap<u64, timer::Dated>,
    request_dates: timer::RequestDates,
    /// The messages opened lately, by channel and body id, newest last, at
    /// most [`OPENED_KEPT`]: the ones whose ids a snapshot keeps.
    opened_recent: VecDeque<(Id, [u8; 32])>,
    /// The entries of a side this log lost to a failover, still to be
    /// carried over as `LostBranch` parts once the log is caught up; kept
    /// until the log shows that they were.
    lost_branch: Vec<Signed>,
    /// The losing side as the hub offers it. It may be anything until the log
    /// takes it, so nothing else goes by it, and no state keeps it: the hub
    /// offers it again.
    offered_branch: Vec<Signed>,
    /// Those lost to a failover before the latest, or that can't be carried:
    /// the removals in them are made again.
    lost_before: Vec<Signed>,
    /// Entries of a lost side another member brought, of which this member may
    /// make again what no log takes over ([`taken_over::goes_by_hand`]).
    lost_carried: Vec<Signed>,
    /// What [`Community::given_before`] lists, once it was looked for in the log
    /// as it goes on now.
    given_before: Option<Vec<(Signed, Given)>>,
    /// A side of a split the server said won, starting past this log's
    /// head: settled once the log is caught up ([`Engine::give_way`]).
    pending_side: Option<pb::Superseded>,
    /// Unix seconds, as last given: what is signed is dated by it, and what
    /// others dated held against it.
    now: u64,
    /// What waits count in, ms: it runs with the clock given and never goes
    /// back, as whatever waits would wait for as long as that did.
    now_ms: u64,
    /// How far that is ahead of the clock given, once that was set back.
    set_back_ms: u64,
    out: Vec<Vec<u8>>,
    events: Vec<Event>,
    /// An entry joined the log since [`Engine::take_log_moved`] last
    /// answered: the app saves the engine then, so a reload while the
    /// community's servers can't be reached finds the log it showed.
    log_moved: bool,
    /// A names key or a member's profile came since
    /// [`Engine::take_names_moved`].
    names_moved: bool,
    /// What the last [`Engine::take`] told of [`Engine::names_lost`] and
    /// [`Engine::may_name_anew`].
    names_told: (bool, bool, Option<u64>),
}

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
            | Request::ClaimCommit(_)
            | Request::GetSegments(_)
            | Request::GetGroups(_)
            | Request::CallPresence(_)
            | Request::SendCallKeys(_)
            | Request::SetWake(_)
    )
}

impl Engine {
    /// An engine for this device on `server_name` (the domain it connects
    /// to), set to `intent`.
    pub fn new(mut keys: Keys, server_name: &str, intent: Intent) -> Result<Self, ClientError> {
        keys.renew_certificate();
        let device = Device::new(
            SigningKey::from_seed(&keys.device.to_seed()),
            keys.certificate.clone(),
        )?;
        let (identity, device_key) = (keys.identity.public(), keys.device.public());
        Ok(Self {
            keys,
            profile_key: Vec::new(),
            device,
            calls: call::Calls::default(),
            server_name: server_name.to_owned(),
            reading: None,
            relaying: false,
            space: 0,
            intent,
            only_signs_in: false,
            signed_in: false,
            member: false,
            removed: false,
            pinned_root: None,
            names_keys: NamesKeys::default(),
            names_keys_waiting: Vec::new(),
            names_keys_named: 0,
            names_keys_told: BTreeSet::new(),
            names_key_telling: None,
            names_key_due_at: None,
            renewing: None,
            names_key_due_after: None,
            names_key_put_off_by: BTreeSet::new(),
            newest_missing: None,
            names_waited: BTreeMap::new(),
            names_away: Some(0),
            names_lacked_since: None,
            names_ask: None,
            anew: Vec::new(),
            names_key_row_at: None,
            names_key_looked: false,
            naming_sent: false,
            keep: Keep::default(),
            queued: Vec::new(),
            deletions_missed: false,
            own_profile: Vec::new(),
            own_former: Vec::new(),
            behind: BTreeMap::new(),
            lost_bindings: BTreeMap::new(),
            bind_at: None,
            binds_refused: 0,
            wrote: None,
            log_names: Default::default(),
            wrong_community: false,
            online: BTreeSet::new(),
            voice: BTreeMap::new(),
            call_started: BTreeMap::new(),
            voice_known: false,
            presence_asked: false,
            presence_known: false,
            moderation: Default::default(),
            sealing: Default::default(),
            log: Vec::new(),
            community: None,
            // Readers matter only once this device is one: a device
            // joining a long log skips the work before it is listed.
            tracker: ReaderTracker::with_history().waiting_for(identity, device_key, 0),
            assignment: Assignment::new(GroupMode::PerChannel),
            group_names: GroupNames::default(),
            relays: true,
            asking_posts: false,
            posts_wait_for_log: false,
            posts_until: 0,
            posts_at: None,
            posts_again: false,
            posts_more: false,
            slots: BTreeMap::new(),
            channels: BTreeMap::new(),
            requests: BTreeMap::new(),
            queue: VecDeque::new(),
            tokens: REQUEST_BURST,
            refilled_ms: 0,
            parts_refused: 0,
            too_fast: (0, 0),
            server_failed: Vec::new(),
            joins_late: false,
            joins_waited: 0,
            carries_at: None,
            unlisted_at: None,
            carries_later: false,
            uploads: 0,
            unclaimable: BTreeMap::new(),
            asked_lately: BTreeMap::new(),
            brought_to: BTreeMap::new(),
            times_read_anew: 0,
            next_id: 1,
            changes: VecDeque::new(),
            unsettled: Default::default(),
            moving_tries: 0,
            deleted_lately: VecDeque::new(),
            stay: None,
            submitting: false,
            submitted: None,
            unanswered: None,
            changes_landed: BTreeSet::new(),
            changes_looked_at: None,
            retried: false,
            races: 0,
            offered: None,
            before_switch: None,
            open_channel: None,
            since_read: 0,
            fetching_entries: false,
            published: false,
            packages_held: (Vec::new(), 0),
            packages_dated: None,
            old_packages: false,
            offered_version: 0,
            offered_fork: None,
            gossip: Gossip::default(),
            restoring: Restoring::default(),
            answered: Answered::default(),
            told: told_keys::Told::default(),
            attestations: Attestations::default(),
            away: AwayAnswers::default(),
            measured: presence::Measured::default(),
            sent: VecDeque::new(),
            hub_clears: false,
            max_file: 0,
            door: String::new(),
            openings: Box::default(),
            statuses: Box::default(),
            server_clock: ServerClock::default(),
            relay_dated: BTreeMap::new(),
            request_dates: Default::default(),
            opened_recent: VecDeque::new(),
            lost_branch: Vec::new(),
            offered_branch: Vec::new(),
            lost_before: Vec::new(),
            lost_carried: Vec::new(),
            given_before: None,
            sent_before: Vec::new(),
            pending_side: None,
            now: 0,
            now_ms: 0,
            set_back_ms: 0,
            out: Vec::new(),
            events: Vec::new(),
            log_moved: false,
            names_moved: false,
            names_told: (false, false, None),
        })
    }

    /// An engine for a space other than the community (a conversation),
    /// which [`Engine::open_space`] opens once space 0's engine has
    /// signed in on the same connection.
    pub fn in_space(
        keys: Keys,
        server_name: &str,
        space: u64,
        intent: Intent,
    ) -> Result<Self, ClientError> {
        let mut engine = Self::new(keys, server_name, intent)?;
        engine.space = space;
        Ok(engine)
    }

    pub fn space(&self) -> u64 {
        self.space
    }

    /// Makes this space 0 engine sign in only, for the other spaces on its
    /// connection: it reads and writes nothing of the server's community,
    /// whose log moved it to another hub, where another engine follows it.
    pub fn sign_in_only(&mut self) {
        self.only_signs_in = true;
    }

    /// Opens this engine's space on a connection space 0's engine has
    /// signed in on; its answer signs this engine in. A conversation whose
    /// log names another hub raises [`Event::Moved`] instead.
    pub fn open_space(&mut self, now_ms: u64) {
        self.set_time(now_ms);
        if let Some(hub) = self.moved_away() {
            self.events.push(Event::Moved {
                domain: hub.domain.to_string(),
                space: hub.space,
            });
            return;
        }
        if self.space != 0 {
            self.request(Pending::Auth, Request::OpenSpace(pb::OpenSpace {}));
            self.pump();
        }
    }

    /// Whether this engine's [`Pending::Auth`] is an [`Engine::open_space`]
    /// it repeats itself: a sign-in of space 0 answers one challenge, and a
    /// refused relay is given up for the hub.
    fn opens_own_space(&self) -> bool {
        self.space != 0 && !self.relaying
    }

    /// This conversation's own server: the one left while reading a replica
    /// or relaying (`server_name` is then the replica's), else
    /// `server_name`.
    fn hub_name(&self) -> &str {
        self.reading
            .as_ref()
            .map_or(&self.server_name, |(hub, _)| hub)
    }

    /// This conversation's space at its own server ([`Engine::hub_name`]).
    fn hub_space(&self) -> u64 {
        self.reading
            .as_ref()
            .map_or(self.space, |(_, space)| *space)
    }

    /// The hub this conversation's log names, if it isn't this engine's
    /// server and space (the ones left, while reading a replica).
    fn moved_away(&self) -> Option<moose_core::community::Hub> {
        let hub = self.community.as_ref()?.hub.clone()?;
        let space = self
            .reading
            .as_ref()
            .map_or(self.space, |(_, space)| *space);
        let here = moose_core::address::Host::parse(self.hub_name()).ok();
        (here.as_ref() != Some(&hub.domain) || hub.space != space).then_some(hub)
    }

    /// Reads this conversation or community from a replica, `space` on
    /// `server_name` (a member's home or a server its log names that
    /// keeps one, [`Engine::ask_replica`]), while its hub can't be
    /// reached: call [`Engine::open_space`] on that server's connection
    /// next. Everything read is checked as it is from the hub (entries
    /// against the log held, messages by their groups); nothing is
    /// written, and a text sent meanwhile fails at once.
    /// [`Engine::back_to_hub`] returns, to space 0 for a community at its
    /// founding server, signed in on its connection again. Refused for a
    /// log not yet held, and while reading.
    pub fn read_at(&mut self, server_name: &str, space: u64) -> Result<(), ClientError> {
        if self.reading.is_some()
            || self.community.is_none()
            || self.moved_away().is_some()
            || moose_core::address::Host::parse(server_name).is_err()
        {
            return Err(ClientError::Malformed);
        }
        self.switch_server();
        let hub = std::mem::replace(&mut self.server_name, server_name.to_owned());
        let hub_space = std::mem::replace(&mut self.space, space);
        self.reading = Some((hub, hub_space));
        Ok(())
    }

    /// Reaches this conversation's hub through this device's home,
    /// `server_name`, which keeps its replica `space`: every request goes
    /// signed for the hub in a `ToHub` frame on the replica's space there,
    /// and the hub's answers and events come back, so the device needs no
    /// connection of its own to the hub. Call [`Engine::open_space`] on the
    /// home's connection next; [`Event::RelayEnded`] says when the relay
    /// ends, and [`Engine::back_to_hub`] returns. Refused as
    /// [`Engine::read_at`] is.
    pub fn relay_through(&mut self, server_name: &str, space: u64) -> Result<(), ClientError> {
        // A home relays conversations it keeps replicas of, never a
        // community.
        let community = |c: &Community| !c.is_conversation();
        if self.space == 0 || self.community.as_ref().is_some_and(community) {
            return Err(ClientError::Malformed);
        }
        self.read_at(server_name, space)?;
        self.relaying = true;
        Ok(())
    }

    /// Whether this engine reaches its hub through its home
    /// ([`Engine::relay_through`]).
    pub fn is_relayed(&self) -> bool {
        self.relaying
    }

    /// Stops reading a replica ([`Engine::read_at`]) or relaying through
    /// the home ([`Engine::relay_through`]) and returns to the
    /// conversation's hub: call [`Engine::open_space`] on its connection
    /// next. A relay's end goes out first: send this engine's frames on
    /// the home's connection before opening it at the hub. False when
    /// neither.
    pub fn back_to_hub(&mut self) -> bool {
        let Some((hub, space)) = self.reading.take() else {
            return false;
        };
        if std::mem::take(&mut self.relaying) {
            self.out.push(
                pb::ClientFrame {
                    request_id: 0,
                    space: self.space,
                    request: Some(Request::ToHub(pb::ToHub::default())),
                }
                .encode_to_vec(),
            );
        }
        self.switch_server();
        self.server_name = hub;
        self.space = space;
        true
    }

    /// As [`Engine::disconnected`], for a switch to another server's copy
    /// of this conversation, whose history is asked for again: it may
    /// hold texts this device missed.
    fn switch_server(&mut self) {
        self.disconnected();
    }

    /// Whether this engine reads a replica ([`Engine::read_at`]), and
    /// sends nothing.
    pub fn is_reading(&self) -> bool {
        self.reading.is_some() && !self.relaying
    }

    /// Asks this server (space 0's engine) to keep a replica of the
    /// conversation hosted at `from` as `space`, whose founding entry is
    /// `root`, for its members at home here to read when the hub can't be
    /// reached; [`Event::ReplicaProgress`] says how far it got, or
    /// [`Event::ReplicaRefused`] why it keeps none.
    pub fn ask_replica(
        &mut self,
        from: &str,
        space: u64,
        root: moose_core::community::Hash,
        now_ms: u64,
    ) {
        self.set_time(now_ms);
        self.request(
            Pending::KeepReplica {
                from: from.to_owned(),
                space,
            },
            Request::KeepReplica(pb::KeepReplica {
                from: from.to_owned(),
                space,
                root_hash: root.to_vec(),
            }),
        );
        self.pump();
    }

    /// Signs the change that turns this conversation's replicas on its
    /// members' homes on or off (any member may); off, its history is on
    /// its hub alone, and the homes delete theirs.
    pub fn set_replicas_on_homes(&mut self, on: bool, now_ms: u64) -> bool {
        let homes = if on {
            pb::ReplicaHomes::On
        } else {
            pb::ReplicaHomes::Off
        };
        self.change(
            Change::ReplicaSet(pb::ReplicaSet {
                homes: homes.into(),
                ..Default::default()
            }),
            now_ms,
        )
    }

    /// Signs the change that adds `add` to the servers keeping copies of
    /// this conversation besides its members' homes, and removes `remove`
    /// (any member may); copies on homes stay as they are. A server added
    /// copies it only if it shares a network with the hub.
    pub fn set_replica_servers(&mut self, add: &[String], remove: &[String], now_ms: u64) -> bool {
        let homes = match self.community.as_ref().map(|c| c.replicas_on_homes) {
            Some(false) => pb::ReplicaHomes::Off,
            _ => pb::ReplicaHomes::On,
        };
        self.change(
            Change::ReplicaSet(pb::ReplicaSet {
                add: add.to_vec(),
                remove: remove.to_vec(),
                homes: homes.into(),
            }),
            now_ms,
        )
    }

    /// Follows this conversation to the hub its log names, `server_name`
    /// and `space` there, keeping its log, groups and keys: call
    /// [`Engine::open_space`] on that server's connection next. Refused
    /// for any other server or space, since only the log says where it is.
    pub fn move_to(&mut self, server_name: &str, space: u64) -> Result<(), ClientError> {
        let hub = self.moved_away().ok_or(ClientError::Malformed)?;
        let named = moose_core::address::Host::parse(server_name).ok();
        if named.as_ref() != Some(&hub.domain) || space != hub.space {
            return Err(ClientError::Malformed);
        }
        self.disconnected();
        let from = self.here();
        self.reading = None;
        self.relaying = false;
        self.server_name = hub.domain.to_string();
        self.space = space;
        self.moved_from(&from);
        Ok(())
    }

    /// Asks this server (space 0's engine) to copy the conversation
    /// hosted at `from` as `space`, whose founding entry is `root`, for a
    /// move here; [`Event::MoveProgress`] says how far it got. Ask again
    /// until it is ready. It carries this member's grant to copy it here,
    /// for a week, which a server that is no member's home needs.
    pub fn ask_move(
        &mut self,
        from: &str,
        space: u64,
        root: moose_core::community::Hash,
        now_ms: u64,
    ) {
        self.set_time(now_ms);
        let grant = pb::CopyGrant {
            hub: from.to_owned(),
            space,
            to: self.server_name.clone(),
            expires: self.now + COPY_GRANT_SECONDS,
            member: self.identity().to_vec(),
        };
        let grant = self
            .keys
            .identity
            .sign(Purpose::CopyGrant, grant.encode_to_vec());
        self.request(
            Pending::MoveSpace {
                from: from.to_owned(),
                space,
            },
            Request::MoveSpace(pb::MoveSpace {
                from: from.to_owned(),
                space,
                root_hash: root.to_vec(),
                grant: Some(grant),
            }),
        );
        self.pump();
    }

    /// Signs and submits the move of this conversation to `domain`, where
    /// a copy is ready as `space` ([`Engine::ask_move`]). Once it lands,
    /// [`Event::Moved`] follows; a refusal raises [`Event::MoveRefused`].
    /// `reason` is `Manual` for a person's choice, `Placement` for
    /// [`Engine::hub_choice`]'s.
    pub fn move_hub(
        &mut self,
        domain: &str,
        space: u64,
        reason: pb::MoveReason,
        now_ms: u64,
    ) -> bool {
        let base = self.community.as_ref().map_or(0, |c| c.head_sequence);
        self.change(
            Change::HubMove(pb::HubMove {
                space,
                to_domain: domain.to_owned(),
                reason: reason as i32,
                base_sequence: base,
                reachability: vec![],
            }),
            now_ms,
        )
    }

    /// While reading a copy of this conversation ([`Engine::read_at`]: the
    /// replica at this device's home, or one a server keeps for the hub's
    /// network) because its hub can't be reached: asks the copy's server
    /// for the reports other members left there and at the other servers
    /// the log names (`GatherReports`), then signs this member's report
    /// that the hub has been out of reach since `since_ms`, and the
    /// failover move to the copy carrying it and the gathered reports that
    /// verify and the move takes (its own alone where the server gathers
    /// none, or the move takes none of them), and submits it to the copy's server, which
    /// takes it once it too has found the hub out of reach for 15 minutes.
    /// Once it lands, [`Event::Moved`] follows to the copy, now the hub; a
    /// refusal raises [`Event::Failed`]. False, sending nothing, unless
    /// reading a copy as a member with the whole log, or with the report
    /// under 15 minutes.
    pub fn fail_over(&mut self, since_ms: u64, now_ms: u64) -> bool {
        self.set_time(now_ms);
        let since = since_ms / 1000;
        if !self.may_report(since) || self.fetching_entries {
            return false;
        }
        self.request(
            Pending::GatherReports { since },
            Request::GatherReports(pb::GatherReports {}),
        );
        self.pump();
        true
    }

    /// While reading a copy of this conversation because its hub has been
    /// out of reach since `since_ms`, 15 minutes or more: signs this
    /// member's report of it and leaves it with the copy's server
    /// (`LeaveReport`), which keeps it an hour, so a member failing over
    /// elsewhere can carry it. False, sending nothing, unless reading a
    /// copy as a member, or with the report under 15 minutes.
    pub fn leave_report(&mut self, since_ms: u64, now_ms: u64) -> bool {
        self.set_time(now_ms);
        let since = since_ms / 1000;
        let Some(report) = self.own_report(since) else {
            return false;
        };
        self.request(
            Pending::LeaveReport,
            Request::LeaveReport(pb::LeaveReport {
                report: Some(report),
            }),
        );
        self.pump();
        true
    }

    /// Asks the server for its head, answer unread, so a connection that has
    /// sent nothing else in a while isn't closed as idle: the server closes
    /// one silent for 120 seconds, and a browser can't send a WebSocket
    /// ping.
    pub fn keep_open(&mut self, now_ms: u64) {
        self.set_time(now_ms);
        self.request(Pending::KeepOpen, Request::GetHead(pb::GetHead::default()));
        self.pump();
    }

    /// Whether an answer is due that may be large, so that nothing else comes
    /// for a while on a slow line. A call's own don't count: they are small,
    /// and one is always due where a call is just back.
    #[must_use]
    pub fn awaits_much(&self) -> bool {
        self.requests.values().any(|(pending, _)| {
            matches!(
                pending,
                Pending::MoveSpace { .. }
                    | Pending::KeepReplica { .. }
                    | Pending::GatherReports { .. }
                    | Pending::Entries
                    | Pending::LogAhead
                    | Pending::Attestations
                    | Pending::Statuses { .. }
                    | Pending::Commits { .. }
                    | Pending::Welcome { .. }
                    | Pending::Segments { .. }
                    | Pending::LeftSegments { .. }
                    | Pending::Groups
                    | Pending::ControlRows { .. }
                    | Pending::Posts { .. }
                    | Pending::Thread { .. }
                    | Pending::History { .. }
                    | Pending::PinLists { .. }
                    | Pending::Reports
                    | Pending::ReportMessage(_)
                    | Pending::WebhookPosts
                    | Pending::Deletions { .. }
            )
        })
    }

    /// Whether this member, reading a copy, may report its hub out of
    /// reach since `since` (Unix seconds).
    fn may_report(&self, since: u64) -> bool {
        self.community.is_some()
            && self.signed_in
            && self.member
            && self.is_reading()
            && moose_core::address::Host::parse(self.hub_name()).is_ok()
            && self.now.saturating_sub(since) >= moose_core::community::FAILOVER_AFTER_SECONDS
    }

    /// This member's report that the hub has been out of reach since
    /// `since` until now, where [`Engine::may_report`].
    fn own_report(&self, since: u64) -> Option<Signed> {
        if !self.may_report(since) {
            return None;
        }
        let c = self.community.as_ref()?;
        let hub = moose_core::address::Host::parse(self.hub_name()).ok()?;
        Some(moose_core::community::sign_reachability(
            &self.keys.identity,
            c,
            &hub,
            since,
            self.now,
        ))
    }

    /// The copy's server may have found the hub out of reach some minutes
    /// after this device did, and takes no failover before it has waited as
    /// long itself. The app tries again too, but only every five minutes.
    fn fail_over_again(&mut self, refused: &Signed) {
        let me = self.identity().to_vec();
        let Some(Change::HubMove(m)) = decode_entry(refused).and_then(|e| e.change) else {
            return;
        };
        let reports = m.reachability.iter();
        let mut reports = reports.filter_map(|r| pb::Reachability::decode(r.body.as_slice()).ok());
        let Some(own) = reports.find(|r| r.member == me) else {
            return;
        };
        let gathers = |p: &Pending| matches!(p, Pending::GatherReports { .. });
        let waits = self.queue.iter().any(|(_, p, _)| gathers(p));
        if self.now >= own.since + FAILOVER_SOON_SECONDS || waits {
            return;
        }
        self.queue.push_back((
            self.now_ms + FAILOVER_RETRY_MS,
            Pending::GatherReports { since: own.since },
            Request::GatherReports(pb::GatherReports {}),
        ));
    }

    /// Asks where the log of the copy ends, which may lack changes this
    /// device holds, before it signs the failover to it.
    fn ask_copy_head(&mut self, since: u64, reports: Vec<Signed>) {
        self.request(
            Pending::CopyHead { since, reports },
            Request::GetHead(pb::GetHead::default()),
        );
    }

    /// Signs and submits the failover move to the copy read, carrying this
    /// member's report since `since` and those of `gathered` that verify
    /// against the log, name its hub and come from other members (the
    /// newest of each); where the move refuses them together, those it
    /// takes one at a time beside its own, else its own alone.
    fn sign_failover(&mut self, since: u64, gathered: Vec<Signed>, head: Option<&pb::Head>) {
        if self.fetching_entries {
            return;
        }
        let Some(own) = self.own_report(since) else {
            return;
        };
        let c = match self.as_copied(head) {
            Ok(c) => c,
            Err(why) => return self.fail(None, why),
        };
        let hub = self.hub_name().to_owned();
        let me = self.keys.identity.public();
        let mut others: BTreeMap<PublicKey, (u64, Signed)> = BTreeMap::new();
        for signed in gathered {
            let Ok(report) = moose_core::community::verify_reachability(&c, &signed) else {
                continue;
            };
            if report.member == me || report.hub.to_string() != hub {
                continue;
            }
            if others
                .get(&report.member)
                .is_none_or(|(at, _)| *at < report.at)
            {
                others.insert(report.member, (report.at, signed));
            }
        }
        let move_with = |reports: Vec<Signed>| {
            sign_entry(
                &self.keys.identity,
                c.head_sequence + 1,
                Some(c.head_hash),
                self.next_time(&c),
                Change::HubMove(pb::HubMove {
                    space: self.space,
                    to_domain: self.server_name.clone(),
                    reason: pb::MoveReason::Failover as i32,
                    base_sequence: c.head_sequence,
                    reachability: reports,
                }),
            )
        };
        let others: Vec<Signed> = others.into_values().map(|(_, s)| s).collect();
        let with_own = |reports: &[Signed]| -> Vec<Signed> {
            std::iter::once(own.clone())
                .chain(reports.iter().cloned())
                .collect()
        };
        let mut entry = move_with(with_own(&others));
        if c.clone().apply(&entry).is_err() {
            // A gathered report the move refuses (out of date by now, say)
            // costs only itself: each is tried alone beside the signer's,
            // and those the move takes are kept.
            let takes = |report: &Signed| {
                c.clone()
                    .apply(&move_with(with_own(std::slice::from_ref(report))))
                    .is_ok()
            };
            let kept: Vec<Signed> = others.into_iter().filter(|r| takes(r)).collect();
            entry = move_with(with_own(&kept));
            if !kept.is_empty() && c.clone().apply(&entry).is_err() {
                entry = move_with(vec![own]);
            }
        }
        if let Err(e) = c.clone().apply(&entry) {
            self.fail(None, change_refused(&e));
            return;
        }
        if let Err(why) = self.failover_wins(&c, &entry) {
            return self.fail(None, why);
        }
        // Nothing else is submitted while reading, so nothing is in flight.
        self.submit(entry, String::new());
        self.pump();
    }

    // -- Placement ------------------------------------------------------------

    /// Whether this device is due to share its round trips at `now_ms`:
    /// it hasn't in the hour before.
    pub fn measure_due(&self, now_ms: u64) -> bool {
        self.measured.due(&self.device.device_key(), now_ms / 1000)
    }

    /// Shares this device's round trips to the hub and the servers the
    /// conversation may move to (`(domain, ms)`), measured at `now_ms`,
    /// with its members, inside the group of its first text channel this
    /// identity may view; keeps them as the others will. Does nothing
    /// unless due, or with no such channel.
    pub fn measure(&mut self, round_trips: &[(String, u32)], now_ms: u64) {
        let device = self.device.device_key();
        let at = now_ms / 1000;
        let Some(&channel) = self.text_channel_ids().first() else {
            return;
        };
        if !self.measured.due(&device, at) {
            return;
        }
        self.set_time(now_ms);
        let m = pb::Measurements {
            at,
            round_trips: round_trips
                .iter()
                .map(|(domain, ms)| pb::RoundTrip {
                    domain: domain.clone(),
                    ms: *ms,
                })
                .collect(),
            activity_weight: self.measured.weight(&device, at),
        };
        if !self.measured.take(device, &m, at, self.now) {
            return;
        }
        let content = pb::Content {
            kind: Some(pb::content::Kind::Measurements(m)),
        };
        self.channels
            .entry(channel)
            .or_default()
            .outbox
            .push_back(Outgoing::Control(content));
        self.sync_channel(channel);
        self.pump();
    }

    /// What placement weighs for this conversation: its hub now, the
    /// `candidates` given (by domain; any not a domain is passed over),
    /// what the members shared and when it last moved.
    fn placing<T>(
        &self,
        candidates: &[String],
        then: impl FnOnce(&moose_core::placement::Placement) -> T,
    ) -> Option<T> {
        let hub = moose_core::address::Host::parse(self.hub_name()).ok()?;
        let candidates: Vec<_> = candidates
            .iter()
            .filter_map(|c| moose_core::address::Host::parse(c).ok())
            .collect();
        let last_moved_at = self
            .community
            .as_ref()?
            .hub_moved_at
            .and_then(|sequence| self.log.get(usize::try_from(sequence).ok()?))
            .and_then(decode_entry)
            .map(|entry| entry.created_at);
        Some(then(&moose_core::placement::Placement {
            hub: &hub,
            candidates: &candidates,
            measurements: self.measured.list(),
            last_moved_at,
        }))
    }

    /// The `candidates` that have scored better than the hub by the
    /// margin for the last 24 hours at `now_ms`, whose load cards
    /// [`Engine::hub_choice`] weighs.
    pub fn hub_contenders(&self, candidates: &[String], now_ms: u64) -> Vec<String> {
        self.placing(candidates, |p| p.contenders(now_ms / 1000))
            .unwrap_or_default()
            .into_iter()
            .map(|h| h.to_string())
            .collect()
    }

    /// The server this device should move the conversation to at `now_ms`,
    /// by `loads` (each contender's verified load card), if it is this
    /// device's turn to sign the move: then ask that server for a copy
    /// ([`Engine::ask_move`]) and sign it with reason `Placement`.
    pub fn hub_choice(
        &self,
        candidates: &[String],
        loads: &[(String, moose_core::placement::Load)],
        now_ms: u64,
    ) -> Option<String> {
        let now = now_ms / 1000;
        let me = self.device.device_key();
        if moose_core::placement::signer(self.measured.list(), now) != Some(me) {
            return None;
        }
        let loads = loads
            .iter()
            .filter_map(|(d, l)| Some((moose_core::address::Host::parse(d).ok()?, *l)))
            .collect();
        self.placing(candidates, |p| p.choose(&loads, now))
            .flatten()
            .map(|h| h.to_string())
    }

    /// The founding entry's hash of this engine's log, once it has one.
    pub fn root_hash(&self) -> Option<moose_core::community::Hash> {
        self.community.as_ref().map(|c| c.root_hash)
    }

    /// Asks the server for an empty space to found a conversation of
    /// `kind` in; [`Event::SpaceCreated`] names it. Only home accounts of
    /// the server may.
    pub fn create_space(&mut self, kind: pb::SpaceKind, now_ms: u64) {
        self.set_time(now_ms);
        self.request(
            Pending::CreateSpace,
            Request::CreateSpace(pb::CreateSpace { kind: kind.into() }),
        );
        self.pump();
    }

    /// Every epoch key this device holds, by channel, each with who
    /// vouched for it: what a key change hands to the engine of this
    /// browser's new device with [`Engine::inherit_keys`], so history it
    /// could read stays readable. Secret: the caller sends it nowhere.
    pub fn epoch_keys(&self) -> BTreeMap<Id, Vec<HeldKey>> {
        let mut all: BTreeMap<Id, Vec<HeldKey>> = BTreeMap::new();
        for (&channel, ch) in &self.channels {
            if !ch.kept_keys.is_empty() {
                all.entry(channel)
                    .or_default()
                    .extend(ch.kept_keys.iter().cloned());
            }
        }
        for group in self.slots.values().filter_map(|s| s.group.as_ref()) {
            for channel in group.channels() {
                let keys = group.channel_keys(channel);
                if !keys.is_empty() {
                    all.entry(channel).or_default().extend(keys);
                }
            }
        }
        all
    }

    /// Keeps `keys` (from [`Engine::epoch_keys`] of this browser's engine
    /// under the account's previous keys) for channels no group this
    /// engine holds carries yet: once a member adds this device, or it
    /// starts the group as the channel's only reader, they open the
    /// history they sealed.
    pub fn inherit_keys(&mut self, keys: BTreeMap<Id, Vec<HeldKey>>) {
        for (channel, keys) in keys {
            let carried = self
                .slot_of(channel)
                .and_then(|slot| self.slots.get(&slot))
                .and_then(|s| s.group.as_ref())
                .is_some_and(|g| g.channels().contains(&channel));
            if carried {
                continue;
            }
            let ch = self.channels.entry(channel).or_default();
            if ch.kept_keys.is_empty() {
                ch.inherited = true;
                // So may the messages kept under them be.
                self.deletions_missed = true;
            }
            ch.kept_keys.extend(keys);
        }
    }

    /// Keeps the keys of names and messages that `before` holds, an engine
    /// this one takes the place of in the same community: this device could
    /// read those, and may be the last that holds them.
    pub fn takes_keys_along(&mut self, before: &Engine) {
        self.inherit_keys(before.epoch_keys());
        for key in before.kept_names_keys() {
            self.offer_names_key(key);
        }
    }

    /// This engine's state, to restore with [`Engine::restore`] after a
    /// reload: the device's keys, the log, the MLS store and each
    /// channel's group and queued texts. It holds the device's secrets, so
    /// the caller keeps it encrypted at rest and sends it nowhere.
    pub fn snapshot(&self) -> Vec<u8> {
        let (member_profiles, behind_keys) = self.saved_behind();
        // Each epoch's first confirmed key, else its first key held, in
        // epoch_keys, the only keys a version that knows no other kind
        // reads; every key but a confirmed one written there in more_keys,
        // so a key keeps its vouchers, or stays unchecked, here.
        let keys = |keys: &[HeldKey]| -> (Vec<pb::EpochKey>, Vec<pb::HeldKey>) {
            let mut first = BTreeMap::new();
            for k in keys.iter().filter(|k| k.is_confirmed()) {
                first.entry(k.epoch).or_insert(k.key);
            }
            for k in keys.iter().filter(|k| !k.is_confirmed()) {
                first.entry(k.epoch).or_insert(k.key);
            }
            let mut more = Vec::new();
            for k in keys {
                if !(k.is_confirmed() && first.get(&k.epoch) == Some(&k.key)) {
                    more.push(pb::HeldKey {
                        epoch: k.epoch,
                        key: k.key.to_vec(),
                        vouched_by: k.vouched_by.iter().map(|v| v.as_bytes().to_vec()).collect(),
                        unchecked: k.unchecked,
                    });
                }
            }
            let first = first
                .into_iter()
                .map(|(epoch, key)| pb::EpochKey {
                    epoch,
                    key: key.to_vec(),
                })
                .collect();
            (first, more)
        };
        let carried = |group: &Group| -> Vec<pb::CarriedChannel> {
            group
                .carried()
                .into_iter()
                .map(|c| {
                    let (epoch_keys, more_keys) = keys(&c.keys);
                    pb::CarriedChannel {
                        channel: c.channel,
                        channel_start: c.channel_start,
                        group_start: c.group_start,
                        epoch_keys,
                        more_keys,
                        keys_checked: true,
                    }
                })
                .collect()
        };
        let groups = self
            .channels
            .iter()
            .map(|(&channel, ch)| (channel, ch, self.waited_ms(channel) / 1000))
            .filter(|(_, ch, waited)| {
                !ch.outbox.is_empty() || !ch.kept_keys.is_empty() || *waited > 0
            })
            .map(|(channel, ch, waited)| {
                let (epoch_keys, more_keys) = keys(&ch.kept_keys);
                pb::ChannelGroup {
                    channel,
                    epoch_keys,
                    more_keys,
                    keys_checked: true,
                    // Keyring messages aren't kept: a restored device asks again.
                    queued: ch
                        .outbox
                        .iter()
                        .filter_map(|o| match o {
                            Outgoing::Text(text) => Some(text.saved()),
                            // A pin change still queued isn't kept across a
                            // restart: the moderator makes it again.
                            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => None,
                        })
                        .collect(),
                    inherited: ch.inherited,
                    left_out: ch.left_out,
                    waited_seconds: waited,
                    ..Default::default()
                }
            })
            .collect();
        let saved_groups = self
            .slots
            .iter()
            .filter_map(|(&name, s)| {
                let group = s.group.as_ref()?;
                let previous_head = s.previous.as_ref().and_then(Group::head);
                Some(pb::SavedGroup {
                    name,
                    start: group.start(),
                    channels: carried(group),
                    has_previous: s.previous.is_some(),
                    previous_start: s.previous.as_ref().map_or(0, Group::start),
                    previous_channels: s.previous.as_ref().map(carried).unwrap_or_default(),
                    sent_commit: s.sent_commit.clone().unwrap_or_default(),
                    unordered: s.unordered,
                    head_sequence: group.head().map_or(0, |h| h.sequence),
                    head_hash: group.head().map(|h| h.hash.to_vec()).unwrap_or_default(),
                    previous_head_sequence: previous_head.map_or(0, |h| h.sequence),
                    previous_head_hash: previous_head.map(|h| h.hash.to_vec()).unwrap_or_default(),
                })
            })
            .collect();
        let channel_stays = self.stays_saved();
        let replay_from = restore::replay_stays_from(self.replay_from(), &channel_stays);
        // A restored engine starts working out readers at `replay_from`,
        // and takes these names for the groups it finds there; where that is
        // 0, at the entry that first let this device read.
        let names_at = if replay_from > 0 {
            replay_from
        } else {
            self.tracker.reads_from(&self.device.device_key())
        };
        let names = if self.shared() {
            self.group_names.snapshot(&self.assignment, names_at)
        } else {
            Vec::new()
        };
        let mut state = pb::ClientState {
            identity_seed: self.keys.identity.to_seed().to_vec(),
            device_seed: self.keys.device.to_seed().to_vec(),
            document: Some(self.keys.document.clone()),
            certificate: Some(self.keys.certificate.clone()),
            log: self.log.clone(),
            store: self
                .device
                .export_store()
                .into_iter()
                .map(|(key, value)| pb::StoreEntry { key, value })
                .collect(),
            groups,
            pinned_root: self.pinned_root.map(|r| r.to_vec()).unwrap_or_default(),
            names_keys: self.kept_names_keys().map(|k| k.to_vec()).collect(),
            names_keys_from: (self.names_keys_waiting.iter())
                .map(|(_, from)| from.map(|m| m.to_vec()).unwrap_or_default())
                .collect(),
            member_profiles,
            behind_keys,
            // Never a replica's: a reload follows the hub again.
            space: self
                .reading
                .as_ref()
                .map_or(self.space, |(_, space)| *space),
            replay_from,
            saved_groups,
            groups_left: (self.slots.iter())
                .filter_map(|(&group, s)| {
                    let OutAt { epoch, hash } = s.out_at?;
                    Some(pb::GroupLeft {
                        group,
                        epoch,
                        commit_hash: hash.to_vec(),
                    })
                })
                .collect(),
            shared_groups: self.shared(),
            names_at: if names.is_empty() { 0 } else { names_at },
            names,
            measurements: self.measured.saved(),
            deletions: self
                .channels
                .iter()
                .filter_map(|(&channel, ch)| {
                    let up_to = ch.heard_deletions?;
                    Some(pb::HeardDeletions {
                        channel,
                        up_to,
                        from: ch.deletions_from,
                    })
                })
                .collect(),
            deletions_kept: !self.deletions_missed,
            deletions_whole: true,
            names_key_told: self.names_keys_told.iter().map(|id| id.to_vec()).collect(),
            names_key_telling: self.names_key_telling.as_ref().map(Telling::saved),
            introduced: self.statuses.introduced,
            statuses_seen: self.statuses_seen(),
            unanswered: self.unanswered_saved(),
            changes_landed: self.changes_landed.iter().copied().collect(),
            groups_noted: self.noted_saved(),
            channel_stays,
            names_lacked_since_ms: self.names_lacked_since.unwrap_or_default(),
            sent: self
                .sent
                .iter()
                .map(|t| pb::SentText {
                    hub: t.hub.clone(),
                    space: t.space,
                    id: t.id,
                    channel: t.channel,
                    text: Some(t.text.saved()),
                    taken_at: t.taken_at,
                    since: Some(t.since),
                    earlier: { t.earlier.iter() }
                        .map(|(edited_in, words)| pb::EarlierWords {
                            edited_in: *edited_in,
                            words: Some(words.clone()),
                        })
                        .collect(),
                    unread: t.unread,
                })
                .collect(),
            opened: self
                .opened_recent
                .iter()
                .filter_map(|&(channel, body)| {
                    let opening = self.channels.get(&channel)?.opened.get(&body)?;
                    let of = opening.reference;
                    Some(pb::OpenedBody {
                        channel,
                        body_id: body.to_vec(),
                        message_id: opening.id,
                        message_ref: of.map_or_else(Vec::new, |of| of.to_vec()),
                        since: opening.since,
                        last: opening.last,
                    })
                })
                .collect(),
            empty_rows: self
                .channels
                .iter()
                .filter_map(|(&channel, ch)| {
                    let (before, oldest) = ch.empty?;
                    Some(pb::EmptyRows {
                        channel,
                        before,
                        oldest,
                    })
                })
                .collect(),
            ..Default::default()
        };
        self.openings.save(&mut state);
        self.away.save(&mut state);
        self.save_unsettled(&mut state);
        state.last_sent = self.moderation.save(self.server_clock.at(self.now));
        state.encode_to_vec()
    }

    /// The oldest log sequence a commit or welcome this device may yet
    /// judge can name: the head of each group it holds (a commit never winds
    /// a group back), or 0 if it reads a channel it holds no group for (a
    /// welcome there may name any head since it was listed) or holds no
    /// group at all.
    fn replay_from(&self) -> u64 {
        let device = self.device.device_key();
        let text = |channel: &Id| {
            self.community
                .as_ref()
                .and_then(|c| c.channels.get(channel))
                .is_some_and(|ch| ch.kind == moose_core::community::ChannelKind::Text)
        };
        // Voice channels hold no group (their calls' groups aren't kept).
        let groupless = self.tracker.readers.iter().any(|(channel, r)| {
            text(channel)
                && r.devices.contains_key(&device)
                && !self
                    .slot_of(*channel)
                    .and_then(|slot| self.slots.get(&slot))
                    .and_then(|s| s.group.as_ref())
                    .is_some_and(|g| g.channels().contains(channel))
        });
        if groupless {
            return 0;
        }
        self.slots
            .values()
            .flat_map(|s| [s.group.as_ref(), s.previous.as_ref()])
            .flatten()
            .map(|g| g.head().map_or(0, |h| h.sequence))
            .min()
            .unwrap_or(0)
    }

    /// An engine from a [`Engine::snapshot`], for `server_name`, to sign
    /// in again on a new connection. It signs in only; a snapshot saved
    /// before this device was a member restores as a non-member.
    pub fn restore(state: &[u8], server_name: &str) -> Result<Self, ClientError> {
        let mut state = pb::ClientState::decode(state).map_err(|_| ClientError::Malformed)?;
        let plan = restore::RestorePlan::prepare(&state);
        let unsettled = pb::ClientState {
            unsettled: state.unsettled.take(),
            times_read_anew: state.times_read_anew,
            stay_since: state.stay_since,
            deleted_lately: std::mem::take(&mut state.deleted_lately),
            sent_before: std::mem::take(&mut state.sent_before),
            ..Default::default()
        };
        let moderation = moderation::Moderation::restored(std::mem::take(&mut state.last_sent));
        let openings = Openings::restored(&state);
        let away = AwayAnswers::restored(&state);
        let seed = |bytes: &[u8]| -> Result<SigningKey, ClientError> {
            let seed: [u8; 32] = bytes.try_into().map_err(|_| ClientError::Malformed)?;
            Ok(SigningKey::from_seed(&seed))
        };
        let keys = Keys {
            identity: seed(&state.identity_seed)?,
            device: seed(&state.device_seed)?,
            document: state.document.ok_or(ClientError::Malformed)?,
            certificate: state.certificate.ok_or(ClientError::Malformed)?,
        };
        let mut engine = Self::new(keys, server_name, Intent::SignIn)?;
        // Older snapshots saved the group heads as the replay limit, even
        // when a saved channel key still needed readers from before them.
        engine.tracker = ReaderTracker::with_history().waiting_for(
            engine.identity(),
            engine.device.device_key(),
            plan.replay_from,
        );
        engine.space = state.space;
        if let Some(group_names) = plan.naming.shared() {
            engine.assignment = Assignment::new(GroupMode::Shared);
            engine.group_names = group_names;
        }
        // Load the state that take_entry consults before replaying the log.
        if !state.pinned_root.is_empty() {
            let root = state
                .pinned_root
                .try_into()
                .map_err(|_| ClientError::Malformed)?;
            engine.pin_root(root);
        }
        engine.names_keys_waiting = state
            .names_keys
            .iter()
            .enumerate()
            .filter_map(|(n, k)| {
                let from = state.names_keys_from.get(n);
                let from = from.and_then(|from| PublicKey::from_bytes(from).ok());
                Some((k.as_slice().try_into().ok()?, from))
            })
            .collect();
        engine.restore_behind(&state.member_profiles, &state.behind_keys);
        engine
            .device
            .import_store(state.store.into_iter().map(|e| (e.key, e.value)).collect());
        engine.statuses.introduced = state.introduced;
        *engine.openings = openings;
        engine.away = away;
        engine.openings.replay();
        for entry in &state.log {
            let _ = engine.take_entry(entry);
        }
        let me = engine.identity();
        (engine.openings).replayed(engine.community.as_ref(), &me);
        // Restore the remaining state against the replayed community.
        engine.fetching_entries = false;
        engine.statuses_were_seen(&state.statuses_seen);
        engine.restore_unanswered(state.unanswered);
        engine.changes_landed = state.changes_landed.into_iter().collect();
        engine.names_lacked_since = Some(state.names_lacked_since_ms).filter(|&at| at != 0);
        engine.measured = presence::Measured::restore(state.measurements, 0);
        engine.sent = state
            .sent
            .into_iter()
            .filter_map(|t| {
                let text = t.text?;
                let send_id = text.send_id.clone().try_into().ok()?;
                Some(SentText {
                    hub: t.hub,
                    space: t.space,
                    since: t.since.unwrap_or(taken_over::UNNAMED),
                    id: t.id,
                    channel: t.channel,
                    text: Queued::restored(text, send_id),
                    taken_at: t.taken_at,
                    earlier: { t.earlier.into_iter() }
                        .filter_map(|e| Some((e.edited_in, e.words?)))
                        .collect(),
                    unread: t.unread,
                })
            })
            .collect();
        engine.requests.clear();
        engine.queue.clear();
        engine.deletions_missed = !(state.deletions_kept && state.deletions_whole);
        let me = engine.identity();
        engine.member = engine.community.as_ref().is_some_and(|c| c.is_member(&me));
        engine.learn_names_keys();
        engine.names_keys_waiting.truncate(NAMES_KEYS_WAITING);
        engine.names_key_telling = state.names_key_telling.as_ref().and_then(Telling::of);
        let told = state.names_key_told.iter();
        engine.names_keys_told = told
            .filter_map(|id| id.as_slice().try_into().ok())
            .collect();
        // Kept keys as `snapshot` splits them: each epoch's first confirmed
        // key, else its first key held, which more_keys lists too (read
        // as listed there), and every other. A state saved before keys
        // recorded who vouched for them (`checked` false) may hold a key a
        // member's keyring offered as its first: unchecked.
        // One that is damaged is left out: a keyring may bring it again.
        let held_keys = |first: Vec<pb::EpochKey>, more: Vec<pb::HeldKey>, checked: bool| {
            let listed: BTreeSet<(u64, Vec<u8>)> =
                more.iter().map(|k| (k.epoch, k.key.clone())).collect();
            let first = first
                .into_iter()
                .filter(move |k| !listed.contains(&(k.epoch, k.key.clone())))
                .filter_map(|k| {
                    let key: [u8; 32] = k.key.try_into().ok()?;
                    Some(if checked {
                        HeldKey::confirmed(k.epoch, key)
                    } else {
                        HeldKey::unchecked(k.epoch, key)
                    })
                });
            let more = more.into_iter().filter_map(|k| {
                Some(HeldKey {
                    epoch: k.epoch,
                    key: k.key.try_into().ok()?,
                    vouched_by: k
                        .vouched_by
                        .iter()
                        .map(|v| PublicKey::from_bytes(v).ok())
                        .collect::<Option<_>>()?,
                    unchecked: k.unchecked,
                })
            });
            first.chain(more).collect::<Vec<_>>()
        };
        // A group that doesn't load is let go of, its keys kept: this device
        // comes into it again as one that a group went on without.
        let load = |name: Id,
                    start: u64,
                    carried: Vec<moose_e2ee::encryption::CarriedChannel>,
                    head: Option<Head>| {
            let id = group_id(name, start);
            match engine.device.load_group(&id, Vec::new(), head) {
                Ok(mut group) => {
                    for c in carried {
                        group.carry(c.channel, c.channel_start, c.group_start, c.keys);
                    }
                    Ok(group)
                }
                Err(_) => {
                    engine.device.forget_group(&id);
                    Err(carried
                        .into_iter()
                        .map(|c| (c.channel, c.keys))
                        .collect::<Vec<_>>())
                }
            }
        };
        let mut lost: Vec<(Id, Vec<HeldKey>)> = Vec::new();
        for g in state.saved_groups {
            let saved_head = |sequence: u64, hash: &[u8]| {
                <[u8; 32]>::try_from(hash)
                    .ok()
                    .map(|hash| Head { sequence, hash })
            };
            let head = saved_head(g.head_sequence, &g.head_hash);
            let previous_head = saved_head(g.previous_head_sequence, &g.previous_head_hash);
            let carried = |channels: Vec<pb::CarriedChannel>| {
                let carried = |c: pb::CarriedChannel| moose_e2ee::encryption::CarriedChannel {
                    channel: c.channel,
                    channel_start: c.channel_start,
                    group_start: c.group_start,
                    keys: held_keys(c.epoch_keys, c.more_keys, c.keys_checked),
                };
                channels.into_iter().map(carried).collect::<Vec<_>>()
            };
            let group = load(g.name, g.start, carried(g.channels), head);
            let previous = g.has_previous.then(|| {
                let channels = carried(g.previous_channels);
                load(g.name, g.previous_start, channels, previous_head)
            });
            let mut group = match group {
                Ok(group) => group,
                Err(keys) => {
                    lost.extend(keys);
                    match previous {
                        Some(Ok(previous)) => {
                            for c in previous.carried() {
                                lost.push((c.channel, c.keys));
                            }
                            engine
                                .device
                                .forget_group(&group_id(g.name, g.previous_start));
                        }
                        Some(Err(keys)) => lost.extend(keys),
                        None => {}
                    }
                    continue;
                }
            };
            let previous = match previous {
                Some(Ok(previous)) => Some(previous),
                Some(Err(keys)) => {
                    for (channel, keys) in keys {
                        group.adopt_channel_keys(channel, keys);
                    }
                    None
                }
                None => None,
            };
            if !g.sent_commit.is_empty() {
                group.expect_own_commit(&g.sent_commit);
            }
            engine.slots.insert(
                g.name,
                Slot {
                    group: Some(group),
                    previous,
                    unordered: g.unordered,
                    sent_commit: (!g.sent_commit.is_empty()).then_some(g.sent_commit),
                    ..Slot::default()
                },
            );
        }
        for left in state.groups_left {
            let (epoch, hash) = (left.epoch, left.commit_hash.try_into());
            engine.slots.entry(left.group).or_default().out_at =
                hash.ok().map(|hash| OutAt { epoch, hash });
        }
        for g in state.groups {
            let keys = held_keys(g.epoch_keys, g.more_keys, g.keys_checked);
            // Saved before groups were kept apart: the channel's own group,
            // whose epochs are the channel's.
            let load = |start: u64| {
                let carried = moose_e2ee::encryption::CarriedChannel {
                    channel: g.channel,
                    channel_start: start,
                    group_start: start,
                    keys: keys.clone(),
                };
                load(g.channel, start, vec![carried], None).ok()
            };
            let group = g.has_group.then(|| load(g.start)).flatten();
            let previous = g.has_previous.then(|| load(g.previous_start)).flatten();
            let has_group = group.is_some();
            if let Some(group) = group {
                engine.slots.insert(
                    g.channel,
                    Slot {
                        group: Some(group),
                        previous,
                        unordered: g.unordered,
                        sent_commit: (!g.sent_commit.is_empty()).then_some(g.sent_commit),
                        ..Slot::default()
                    },
                );
            }
            let (kept_keys, inherited, left_out) = if has_group {
                (Vec::new(), false, false)
            } else if g.has_group {
                (keys, false, true)
            } else {
                (keys, g.inherited, g.left_out)
            };
            engine.channels.insert(
                g.channel,
                Channel {
                    kept_keys,
                    inherited,
                    left_out,
                    out_ms: g.waited_seconds.saturating_mul(1000),
                    outbox: { g.queued.into_iter() }
                        .map(|q| {
                            let send_id = q
                                .send_id
                                .clone()
                                .try_into()
                                .unwrap_or_else(|_| moose_core::keys::random_bytes());
                            Queued::restored(q, send_id)
                        })
                        .map(Outgoing::Text)
                        .collect(),
                    ..Channel::default()
                },
            );
        }
        // After the channels the loop above makes anew.
        for (channel, keys) in lost {
            let ch = engine.channels.entry(channel).or_default();
            ch.kept_keys.extend(keys);
            ch.left_out = true;
        }
        engine.restore_noted(&state.groups_noted);
        engine.restore_stays(&state.channel_stays);
        let whole = state.deletions_whole;
        for heard in state.deletions.into_iter().filter(|_| whole) {
            let ch = engine.channels.entry(heard.channel).or_default();
            ch.heard_deletions = Some(heard.up_to);
            ch.deletions_from = heard.from;
        }
        for rows in &state.empty_rows {
            if rows.oldest < rows.before {
                let ch = engine.channels.entry(rows.channel).or_default();
                ch.empty = Some((rows.before, rows.oldest));
            }
        }
        for o in state.opened.into_iter().rev().take(OPENED_KEPT).rev() {
            let Ok(body) = <[u8; 32]>::try_from(o.body_id.as_slice()) else {
                continue;
            };
            first_opening(
                engine.channels.entry(o.channel).or_default(),
                &mut engine.opened_recent,
                o.channel,
                body,
                FirstOpening {
                    id: o.message_id,
                    reference: o.message_ref.as_slice().try_into().ok(),
                    since: o.since,
                    last: o.last,
                },
            );
        }
        engine.events.clear();
        engine.moderation = moderation;
        engine.restore_unsettled(unsettled);
        Ok(engine)
    }

    /// Gives an engine restored as a member the [`Intent::Found`] or
    /// [`Intent::Start`] that founded its community or conversation, while
    /// the app has not yet seen the setup done ([`Engine::is_set_up`]):
    /// once caught up, it submits the channels and invites the log lacks.
    /// The engine keeps those only in memory until they land, so restored
    /// it would sign in only, and what a restart cut off after the
    /// founding would never be sent. Ignored for any other intent, or by a
    /// non-member, whose founding the app starts again.
    pub fn resume_setup(&mut self, intent: Intent) {
        if self.member && matches!(intent, Intent::Found { .. } | Intent::Start { .. }) {
            self.intent = intent;
        }
    }

    /// Whether this member's log holds all that `intent`, a founding
    /// ([`Intent::Found`] or [`Intent::Start`]), adds after it: the app
    /// keeps the intent to resume ([`Engine::resume_setup`]) until then.
    pub fn is_set_up(&self, intent: &Intent) -> bool {
        self.is_member() && self.setup_missing(intent).is_empty()
    }

    /// Whether what names are shown by changed since the last call: a
    /// message may bring it, with no event of its own.
    pub fn take_names_moved(&mut self) -> bool {
        std::mem::take(&mut self.names_moved)
    }

    /// Whether what names are shown by, or an event not yet taken, may have
    /// changed what is shown since the last [`Engine::take`].
    pub fn view_may_have_moved(&self) -> bool {
        self.names_moved || !self.events.is_empty()
    }

    /// Frames to send, in order, and events to show, since the last call.
    pub fn take(&mut self) -> (Vec<Vec<u8>>, Vec<Event>) {
        // These follow from what was read and answered, which has no event.
        self.look_for_names_key();
        self.note_names_lacked();
        self.plan_names_ask();
        let names = (
            self.names_lost(),
            self.may_name_anew(),
            self.may_name_anew_at(),
        );
        if std::mem::replace(&mut self.names_told, names) != names {
            self.events.push(Event::CommunityChanged);
        }
        self.tell_lacking();
        (
            std::mem::take(&mut self.out),
            std::mem::take(&mut self.events),
        )
    }

    /// The channel the person looks at, if any: what it needs isn't kept
    /// waiting by what others ask for.
    pub fn set_open_channel(&mut self, channel: Option<Id>) {
        if channel.is_some() && channel != self.open_channel {
            self.news();
        }
        self.open_channel = channel;
    }

    /// Asks how the machine of this server is doing, for the owner of its
    /// own community, or whether it needs that owner, for an administrator:
    /// [`Event::HostState`] follows. Nothing does for anybody else, nor from a
    /// server that doesn't tell.
    pub fn fetch_host_state(&mut self, now_ms: u64) {
        self.set_time(now_ms);
        let me = self.identity();
        let asks = |c: &Community| {
            c.kind == pb::SpaceKind::Community
                && c.base_permissions(&me).contains(Permissions::ADMINISTRATOR)
        };
        if self.space == 0 && self.signed_in && self.community.as_ref().is_some_and(asks) {
            self.request(
                Pending::HostState,
                Request::GetHostState(pb::GetHostState {}),
            );
            self.pump();
        }
    }

    /// Asks the machine of this server, as its owner, for a backup now or the
    /// next version tonight. [`Event::HostState`] follows, or
    /// [`Event::Failed`] with why not.
    pub fn ask_host(&mut self, wish: pb::HostWish, now_ms: u64) {
        self.set_time(now_ms);
        if self.space == 0 && self.signed_in {
            let wish = wish as i32;
            self.request(Pending::AskHost, Request::AskHost(pb::AskHost { wish }));
            self.pump();
        }
    }

    /// Whether an entry joined the log since the last call. A
    /// [`Event::CommunityChanged`] also follows presence and voice, which
    /// change nothing the engine keeps.
    pub fn take_log_moved(&mut self) -> bool {
        std::mem::take(&mut self.log_moved)
    }

    /// The community as this device's log replays, once known.
    pub fn community(&self) -> Option<&Community> {
        self.community.as_ref()
    }

    /// The community with its names as members see them: sealed names
    /// opened with the names keys held, placeholders where they don't open.
    pub fn shown_community(&self) -> Option<Community> {
        self.community
            .as_ref()
            .map(|c| names::shown(c, &self.names_keys))
    }

    /// The names key that seals what is written now, if this device was
    /// given it.
    pub fn names_key(&self) -> Option<NamesKey> {
        self.names_keys
            .get(&self.community.as_ref()?.names_key_newest?)
    }

    /// The names key for a link to carry: the one that opens the most names
    /// here. Whoever joins reads those at once, and the rest from the first
    /// message, which carries the newest.
    pub fn names_key_for_links(&self) -> Option<NamesKey> {
        self.names_keys.opens_most(self.community.as_ref()?)
    }

    /// The newest names key this device holds.
    pub fn newest_names_key_held(&self) -> Option<NamesKey> {
        self.names_keys.newest(self.community.as_ref()?)
    }

    /// The names keys this device holds, for [`names::show`].
    pub fn names_keys(&self) -> &NamesKeys {
        &self.names_keys
    }

    /// The names keys to keep: those the log doesn't name, then the fewest
    /// that open the rest, and last the log's first, the one releases before
    /// it had others read. Offered in this order to another engine for this
    /// log ([`Engine::offer_names_key`]), they open there what they open
    /// here: where that hasn't the log yet and keeps only the newest
    /// offered, those no entry names make room.
    pub fn kept_names_keys(&self) -> impl Iterator<Item = NamesKey> {
        let first = self.first_names_key();
        let roots = self.names_keys.roots().iter().copied();
        let waiting = self.names_keys_waiting.iter().map(|(k, _)| *k);
        let others = roots.filter(move |k| Some(*k) != first);
        waiting.chain(others).chain(first)
    }

    fn first_names_key(&self) -> Option<NamesKey> {
        self.names_keys.get(&self.community.as_ref()?.names_key_id?)
    }

    /// Offers a names key (from an invite, a link or an engine before this
    /// one): kept, and used once the log names its id.
    pub fn offer_names_key(&mut self, key: NamesKey) {
        if self.take_names_key(key, None) {
            self.names_moved = true;
            self.keep(Keep::State);
        }
    }

    /// Takes a names key in, among those held where the log names it and
    /// those waiting otherwise; false where this device has it. `from`: the
    /// member whose message brought it.
    fn take_names_key(&mut self, key: NamesKey, from: Option<PublicKey>) -> bool {
        let waiting = &mut self.names_keys_waiting;
        if self.names_keys.holds(&key) || waiting.iter().any(|(k, _)| *k == key) {
            return false;
        }
        let community = self.community.as_ref();
        if !community.is_some_and(|c| self.names_keys.learn(c, key)) {
            let theirs = |(_, of): &(NamesKey, Option<PublicKey>)| from.is_some() && *of == from;
            let many = waiting.iter().filter(|w| theirs(w)).count() >= NAMES_KEYS_WAITING_OF_ONE;
            if many && let Some(oldest) = waiting.iter().position(theirs) {
                waiting.remove(oldest);
            } else if waiting.len() >= NAMES_KEYS_WAITING {
                waiting.remove(0);
            }
            waiting.push((key, from));
        }
        self.carry_names_key();
        self.statuses.reopen();
        self.plan_names_key();
        true
    }

    /// What the app must save, and whether before sending what
    /// [`Engine::take`] gave since the last call.
    pub fn take_keep(&mut self) -> Keep {
        std::mem::take(&mut self.keep)
    }

    fn keep(&mut self, what: Keep) {
        self.keep = self.keep.max(what);
    }

    /// The texts queued, and those done with, since the last call, for the
    /// app to save beside the state it saved last and give in this order to
    /// [`Engine::queue_again`] after a restart. A [`Engine::snapshot`] made
    /// since holds them itself.
    pub fn take_queued(&mut self) -> Vec<Vec<u8>> {
        self.queued
            .drain(..)
            .map(|text| text.encode_to_vec())
            .collect()
    }

    /// Queues a text of [`Engine::take_queued`], in the place of what the
    /// restored state holds of it, or drops one done with since. One queued
    /// may have been sent: the server stores it once.
    pub fn queue_again(&mut self, text: &[u8]) -> Result<(), ClientError> {
        let saved = pb::QueuedSince::decode(text).map_err(|_| ClientError::Malformed)?;
        let text = saved.text.ok_or(ClientError::Malformed)?;
        let send_id = text
            .send_id
            .as_slice()
            .try_into()
            .map_err(|_| ClientError::Malformed)?;
        let outbox = &mut self.channels.entry(saved.channel).or_default().outbox;
        let held = |o: &Outgoing| matches!(o, Outgoing::Text(t) if t.send_id == send_id);
        if saved.done {
            outbox.retain(|o| !held(o));
            return Ok(());
        }
        let text = Outgoing::Text(Queued::restored(text, send_id));
        if let Some(before) = outbox.iter_mut().find(|o| held(o)) {
            *before = text;
        } else if !self.sent.iter().any(|t| t.text.send_id == send_id) {
            outbox.push_back(text);
        }
        Ok(())
    }

    /// Queues a text of [`Engine::take_queued`] that another engine of this
    /// device had still to send as it ended, unless this one has it too, and
    /// sends it where it can. Answers whether it waits here now: not where
    /// this one sent it already. As after a restart, it goes as it was to
    /// go, and the server stores it once where it had been sent.
    pub fn take_over(&mut self, text: &[u8], now_ms: u64) -> Result<bool, ClientError> {
        self.set_time(now_ms);
        let saved = pb::QueuedSince::decode(text).map_err(|_| ClientError::Malformed)?;
        let text = saved.text.ok_or(ClientError::Malformed)?;
        let send_id: [u8; 16] = text
            .send_id
            .as_slice()
            .try_into()
            .map_err(|_| ClientError::Malformed)?;
        if saved.done || self.sent.iter().any(|t| t.text.send_id == send_id) {
            return Ok(false);
        }
        let held = |o: &Outgoing| matches!(o, Outgoing::Text(t) if t.send_id == send_id);
        if self.channels.values().any(|ch| ch.outbox.iter().any(held)) {
            return Ok(true);
        }
        let text = Queued::restored(text, send_id);
        self.keep_queued(saved.channel, text.saved());
        self.channels
            .entry(saved.channel)
            .or_default()
            .outbox
            .push_back(Outgoing::Text(text));
        // It may be for a channel closed or deleted since.
        if self.signed_in && self.member {
            self.give_up_unreadable();
        }
        self.send_waiting(saved.channel);
        self.pump();
        Ok(true)
    }

    /// Drops the text of `send_id` if one still waits to be sent: it was
    /// removed, or had arrived, where this state doesn't know it. Answers
    /// what [`Engine::take_queued`] would have the app keep of that.
    pub fn forget_queued(&mut self, send_id: &[u8; 16]) -> Option<Vec<u8>> {
        let held = |o: &Outgoing| matches!(o, Outgoing::Text(t) if t.send_id == *send_id);
        let channel = self.channels.iter_mut().find_map(|(id, ch)| {
            let before = ch.outbox.len();
            ch.outbox.retain(|o| !held(o));
            (ch.outbox.len() < before).then_some(*id)
        })?;
        Some(no_longer_queued(channel, send_id).encode_to_vec())
    }

    /// The names keys a member's message carried: used only where the log
    /// names their ids, so a member can't swap in another key. The newest
    /// may be one an entry not seen here yet names: it waits for that.
    fn offer_carried_names_keys(&mut self, channel: Id, heard: &CarriedNamesKeys) {
        if let Some(id) = self.learn_carried_names_keys(heard) {
            self.heard_names_key(channel, id);
        }
    }

    /// As [`Engine::offer_carried_names_keys`], with nothing told on: the id
    /// of the newest, where the log names it.
    fn learn_carried_names_keys(&mut self, heard: &CarriedNamesKeys) -> Option<KeyId> {
        if let Some(key) = heard
            .first
            .filter(|key| self.names_key_id_of(key).is_some())
        {
            self.offer_names_key(key);
        }
        let key = heard.newest?;
        let id = self.names_key_id_of(&key);
        if id.is_some() {
            self.offer_names_key(key);
        } else {
            self.take_names_key(key, Some(heard.from));
        }
        id
    }

    /// The names key beside the log's first that goes to whoever reads the
    /// slot's group: the one told there, else the log's newest, or the newest
    /// this device holds. Whoever went since it was named, or before, must be
    /// out of the group as of `head`: it would tell them the key, even in
    /// what the server refuses and keeps.
    fn names_key_carried(&self, slot: Id, head: Option<Head>) -> Option<KeyId> {
        let c = self.community.as_ref()?;
        let telling = self.names_key_telling.as_ref();
        let telling = telling.filter(|t| t.waits.contains(&slot)).map(|t| t.id);
        let held = |id: &KeyId| self.names_keys.get(id).is_some();
        let newest = || {
            c.names_key_newest.filter(held).or_else(|| {
                let key = self.names_keys.newest(c)?;
                c.names_key(&names::check(&key))
            })
        };
        let since = self.slot_newest(slot);
        telling
            .filter(held)
            .or_else(newest)
            .filter(|id| c.names_key_id != Some(*id))
            .filter(|_| head.is_some_and(|head| head.sequence >= since))
    }

    /// The id the log names `key` by, if it does.
    fn names_key_id_of(&self, key: &NamesKey) -> Option<KeyId> {
        self.community.as_ref()?.names_key(&names::check(key))
    }

    /// Brings the names keys held in step with the log: those waiting are
    /// tried where it named another, and one this identity made is derived
    /// again, so it outlives the device that made it.
    fn learn_names_keys(&mut self) {
        let Some(c) = &self.community else { return };
        let named = c.names_ids.len();
        let before = std::mem::replace(&mut self.names_keys_named, named);
        if named == before {
            return;
        }
        let new = c.names_ids[before..].iter();
        let made = new.filter_map(|id| names::recover(&self.keys.identity, id));
        for key in made {
            self.names_keys.learn(c, key);
        }
        for (key, from) in std::mem::take(&mut self.names_keys_waiting) {
            if c.names_key(&names::check(&key)).is_none() {
                self.names_keys_waiting.push((key, from));
            } else {
                self.names_keys.learn(c, key);
            }
        }
        self.names_moved = true;
        self.statuses.reopen();
        self.carry_names_key();
    }

    /// Every body sealed from now on carries the log's first names key, once
    /// known.
    fn carry_names_key(&mut self) {
        if let Some(key) = self.first_names_key() {
            self.device.carry_names_key(key);
        }
    }

    /// The community's log as replayed so far, oldest first.
    pub fn log(&self) -> &[Signed] {
        &self.log
    }

    pub fn identity(&self) -> PublicKey {
        self.keys.identity.public()
    }

    /// This device's key, as LiveKit's participant identity names it.
    pub fn device_key(&self) -> PublicKey {
        self.device.device_key()
    }

    pub fn is_member(&self) -> bool {
        // Membership is what the replayed log says, not the server's word
        // at sign-in; and a log that starts elsewhere may list this
        // identity, but its community isn't the one joined.
        let me = self.identity();
        self.member
            && !self.wrong_community
            && self.community.as_ref().is_some_and(|c| c.is_member(&me))
    }

    /// Whether this identity was a member here and has been removed (or
    /// left): unlike [`Engine::is_member`], false while a join catches up.
    pub fn is_removed(&self) -> bool {
        self.removed
    }

    /// Who is in each channel's call now, as (identity, device) pairs, by
    /// the server's word. In a call, [`Event::CallPeople`] says who hears.
    pub fn voice(&self) -> &BTreeMap<Id, Vec<(PublicKey, PublicKey)>> {
        &self.voice
    }

    /// When (Unix ms) each channel's call began, for calls seen starting
    /// while this engine was connected and already knew the calls under
    /// way. A call found on connecting has no entry.
    pub fn call_started(&self) -> &BTreeMap<Id, u64> {
        &self.call_started
    }

    /// `live`: an event, rather than the answer listing every call.
    fn voice_changed(&mut self, v: pb::VoiceChanged, live: bool) {
        let participants: Vec<_> = v
            .participants
            .iter()
            .filter_map(|p| {
                Some((
                    PublicKey::from_bytes(&p.identity).ok()?,
                    PublicKey::from_bytes(&p.device).ok()?,
                ))
            })
            .collect();
        if participants.is_empty() {
            self.voice.remove(&v.channel);
            self.call_started.remove(&v.channel);
        } else {
            if live && self.voice_known && !self.voice.contains_key(&v.channel) {
                self.call_started.insert(v.channel, self.clock_ms());
            }
            self.voice.insert(v.channel, participants);
        }
    }

    /// Members with a device connected now.
    pub fn online(&self) -> &BTreeSet<PublicKey> {
        &self.online
    }

    /// The text channels this identity may view, by position then id, with
    /// their names.
    pub fn text_channels(&self) -> Vec<(Id, String)> {
        let Some(c) = &self.community else {
            return Vec::new();
        };
        let named = self.text_channel_ids().into_iter().map(|id| {
            let ch = &c.channels[&id];
            let field = names::Field::ChannelName;
            let name = names::show(&self.names_keys, field, &ch.name, &ch.sealed_name);
            (id, name)
        });
        named.collect()
    }

    /// Those channels alone: opening every sealed name takes a while, which
    /// whatever only asks where this identity reads needn't wait for.
    pub(crate) fn text_channel_ids(&self) -> Vec<Id> {
        let Some(c) = &self.community else {
            return Vec::new();
        };
        let ids = c.channels.keys().copied();
        let mut ids: Vec<Id> = ids.filter(|&id| self.reads_texts(id)).collect();
        ids.sort_by_key(|id| (c.channels[id].position, *id));
        ids
    }

    /// Whether `channel` is a text channel this identity may view.
    fn reads_texts(&self, channel: Id) -> bool {
        self.community.as_ref().is_some_and(|c| {
            c.channels
                .get(&channel)
                .is_some_and(|ch| ch.kind == moose_core::community::ChannelKind::Text)
                && c.channel_permissions(&self.identity(), channel, self.now)
                    .contains(Permissions::VIEW_CHANNEL)
        })
    }

    /// The connection closed: forgets what was in flight. Call before
    /// passing frames from a new connection.
    pub fn disconnected(&mut self) {
        // An upload asked for and not yet answered never will be.
        let mut lost = self.uploads_dropped();
        let asked = self
            .requests
            .values()
            .map(|(pending, _)| pending)
            .chain(self.queue.iter().map(|(_, pending, _)| pending))
            .filter_map(|pending| match pending {
                Pending::Upload { handle, .. } => Some(*handle),
                _ => None,
            });
        lost.extend(asked);
        for handle in lost {
            self.events.push(Event::UploadRefused {
                handle,
                message: "The connection dropped before the upload began. Try again.".into(),
            });
        }
        self.unanswered = self.unanswered();
        self.changes_outlast_the_connection();
        self.renewing_disconnected();
        self.binding_disconnected();
        self.requests.clear();
        self.relay_dated.clear();
        self.queue.clear();
        // The next connection takes nothing before it signed in.
        self.out.clear();
        self.server_failed.clear();
        self.too_fast = (0, 0);
        self.before_switch = None;
        self.submitted = None;
        // An announcement may have been missed while away.
        self.unclaimable.clear();
        self.asked_lately.clear();
        self.brought_to.clear();
        self.signed_in = false;
        self.names_away.get_or_insert(self.now_ms);
        self.door.clear();
        self.online.clear();
        self.voice.clear();
        self.voice_known = false;
        self.presence_asked = false;
        self.presence_known = false;
        self.moderation.disconnected();
        self.sealing_disconnected();
        self.submitting = false;
        self.retried = false;
        self.joins_waited = 0;
        self.fetching_entries = false;
        self.published = false;
        self.packages_dated = None;
        self.names_key_looked = false;
        // Heads are heard again from the next messages.
        self.gossip = Gossip::default();
        self.attestations.reconnected();
        self.statuses.disconnected();
        self.calls_disconnected();
        self.restoring.disconnected();
        for slot in self.slots.values_mut() {
            slot.no_welcome.clear();
            slot.early.clear();
            slot.busy = false;
            slot.claims.clear();
            slot.segments_asked = None;
            slot.traced.clear();
            slot.segments_failed = 0;
            slot.refusals = 0;
            slot.retry_at = None;
        }
        self.outside_paused();
        self.names_ask = None;
        for channel in self.channels.values_mut() {
            // Keyring requests and answers belong to this connection's
            // view; history is asked for again on the next one, which
            // brings what was sent while this device was away. A pin
            // change goes as made: the whole list, sent again.
            channel.ready = false;
            channel.deletions_caught_up = false;
            channel.asking_deletions = false;
            channel
                .outbox
                .retain(|o| matches!(o, Outgoing::Text(_) | Outgoing::Pins(_)));
            channel.keyring.clear();
            channel.missing.reconnected();
            channel.stays.disconnected();
            channel.telling.interrupted();
            channel.keyring_claimed.clear();
            channel.late_answers = LateAnswers::default();
        }
        self.unsettled.disconnected();
    }

    /// Queues `text` for `channel`; it is sealed and sent once the
    /// channel's group is in step with the log. A channel that isn't a
    /// text channel this identity may view in the log as replayed so far
    /// (any channel, before the log loads) gets [`Event::Failed`] at once
    /// instead.
    pub fn send_text(&mut self, channel: Id, text: &str, now_ms: u64) {
        self.send_message(channel, text, vec![], now_ms);
    }

    /// As [`Engine::send_text`], with files uploaded for the channel
    /// ([`Engine::create_upload`]); the text may be empty when there are
    /// files.
    pub fn send_message(
        &mut self,
        channel: Id,
        text: &str,
        attachments: Vec<pb::Attachment>,
        now_ms: u64,
    ) {
        self.send_placed(channel, None, "", text, attachments, now_ms);
    }

    /// As [`Engine::send_message`], placed: in the thread `thread` roots
    /// (a top-level message of the channel, by its id and hash as its
    /// [`Message`] gave them), or, at the top level of a forum channel, as
    /// a post titled `title` (1 to [`MAX_TITLE`] characters, which a
    /// forum post needs and nothing else may have). Answers as
    /// [`Engine::send_content`].
    pub fn send_placed(
        &mut self,
        channel: Id,
        thread: Option<ThreadRef>,
        title: &str,
        text: &str,
        attachments: Vec<pb::Attachment>,
        now_ms: u64,
    ) -> [u8; 16] {
        self.send_content(
            channel,
            pb::Content {
                kind: Some(pb::content::Kind::Text(pb::Text {
                    body: text.to_owned(),
                    attachments,
                    title: title.to_owned(),
                    ..Default::default()
                })),
            },
            thread,
            now_ms,
        )
    }

    /// As [`Engine::send_placed`], for any person's message: a text with
    /// a reply, custom emoji or link previews (titled by its `title`), a
    /// reaction or an edit. `thread` places a text, and is sealed in it;
    /// for a reaction or edit it is the thread of the message named, so
    /// that thread's pages carry it (the server, which can't tell, counts
    /// it as a reply there). One that may not be sent gets
    /// [`Event::Failed`] at once, saying why. Answers the
    /// [`Message::reference`] it has once sent, by which it is told from
    /// another with the same words.
    pub fn send_content(
        &mut self,
        channel: Id,
        content: pb::Content,
        thread: Option<ThreadRef>,
        now_ms: u64,
    ) -> [u8; 16] {
        let sending = Sending {
            thread,
            ..Sending::new(content)
        };
        self.send(channel, sending, now_ms)
    }

    /// As [`Engine::send_content`], for the first try of a message whose
    /// later ones [`Engine::send_again`] makes: `send_id` is 16 random
    /// bytes of its own.
    pub fn send_as(
        &mut self,
        channel: Id,
        content: pb::Content,
        thread: Option<ThreadRef>,
        send_id: [u8; 16],
        now_ms: u64,
    ) -> [u8; 16] {
        let sending = Sending {
            thread,
            send_id: Some(send_id),
            ..Sending::new(content)
        };
        self.send(channel, sending, now_ms)
    }

    /// Sends the same message once more, by the `send_id` it had
    /// ([`Unsent::send_id`]): the server stores it once, also where an
    /// earlier try reached it and the answer didn't come back. It goes
    /// signed in, since this engine may not know how that try went.
    pub fn send_again(
        &mut self,
        channel: Id,
        content: pb::Content,
        thread: Option<ThreadRef>,
        send_id: [u8; 16],
        now_ms: u64,
    ) -> [u8; 16] {
        let sending = Sending {
            thread,
            send_id: Some(send_id),
            again: true,
            ..Sending::new(content)
        };
        self.send(channel, sending, now_ms)
    }

    /// [`Engine::send_content`], with everything that may be said of a
    /// message.
    pub fn send(&mut self, channel: Id, sending: Sending, now_ms: u64) -> [u8; 16] {
        self.set_time(now_ms);
        self.news();
        let mut queued = Queued::placed(sending.content, sending.thread);
        if let Some(send_id) = sending.send_id {
            queued.send_id = send_id;
        }
        queued.tried = sending.again;
        queued.signed = sending.again;
        queued.lasting = match (&queued.content.kind, sending.lasting) {
            (_, Some(lasting)) => Lasting {
                after: timer::counted(lasting.after),
                ..lasting
            },
            (Some(pb::content::Kind::Text(_)), None) => self.text_lasting(),
            _ => Lasting::default(),
        };
        let thread = queued.thread;
        if let Some(pb::content::Kind::Text(t)) = &mut queued.content.kind {
            t.thread = thread.map_or(0, |t| t.id);
            t.thread_hash = thread.map_or_else(Vec::new, |t| t.hash.to_vec());
            t.title = t.title.trim().to_owned();
        }
        let reference = self.reference_of(&queued);
        // Still on its way: that try goes on.
        if self.is_queued(&queued.send_id) {
            return reference;
        }
        let problem = self.content_problem(channel, &queued.content, thread.is_some());
        match problem {
            Some(why) => self.give_up_text(channel, &queued, why),
            None => self.queue_text(channel, queued),
        }
        reference
    }

    /// How long a text written here now stays.
    fn text_lasting(&self) -> Lasting {
        Lasting::text(self.community.as_ref().map_or(0, |c| c.message_timer))
    }

    /// Whether this server deletes messages by their timer, as it said when
    /// this device signed in.
    pub fn hub_clears(&self) -> bool {
        self.hub_clears
    }

    /// The largest file this server takes, in bytes before padding, as it said
    /// when this device signed in; 0 where it hasn't said.
    pub fn max_file(&self) -> u64 {
        self.max_file
    }

    /// The secret path a private server's addresses start with, as it said
    /// when this device signed in; none anywhere else. Kept out of logs and
    /// of this engine's saved state.
    pub fn door(&self) -> Option<&str> {
        Some(self.door.as_str()).filter(|door| !door.is_empty())
    }

    /// Before a frame or a tick at `now_ms`: what a clock nobody sets, from
    /// whatever start, says then (ms). By it the engine notices that this
    /// device's was set anew, and doesn't go by what it knew of the server's.
    pub fn steady(&mut self, now_ms: u64, steady_ms: u64) {
        self.server_clock.runs(now_ms, steady_ms);
        self.request_dates.runs(now_ms, steady_ms);
    }

    /// What is known here of the server's clock.
    pub fn server_clock(&self) -> ServerClock {
        self.server_clock
    }

    /// Why `content` can't be sent in `channel` as it is made.
    fn content_problem(
        &self,
        channel: Id,
        content: &pb::Content,
        threaded: bool,
    ) -> Option<String> {
        if let Some(pb::content::Kind::Text(t)) = &content.kind {
            let forum_post = !threaded && self.is_forum(channel);
            if forum_post && (t.title.is_empty() || t.title.chars().count() > MAX_TITLE) {
                return Some(format!(
                    "Give the post a title of up to {MAX_TITLE} characters."
                ));
            }
            if !forum_post && !t.title.is_empty() {
                return Some("Only forum posts have titles.".into());
            }
            if t.attachments.len() > MAX_ATTACHMENTS {
                return Some("Send up to 10 files at once.".into());
            }
        }
        rich::check(content).err().map(Into::into)
    }

    /// The reference `queued` has as a message of this identity's.
    fn reference_of(&self, queued: &Queued) -> [u8; 16] {
        moose_e2ee::encryption::message_ref(&self.identity(), &queued.send_id)
    }

    /// The texts a person wrote here that their servers haven't taken yet,
    /// in the order they go, channel by channel: those of an earlier run
    /// too. Not a command, which is never shown.
    pub fn queued(&self) -> Vec<Unsent> {
        self.channels
            .iter()
            .flat_map(|(&channel, ch)| ch.outbox.iter().map(move |o| (channel, o)))
            .filter_map(|(channel, o)| match o {
                Outgoing::Text(text) => self.as_unsent(channel, text),
                Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => None,
            })
            .collect()
    }

    /// Whether [`Engine::queued`] lists a text sent as `send_id`.
    fn is_queued(&self, send_id: &[u8; 16]) -> bool {
        self.channels.iter().any(|(&channel, ch)| {
            ch.outbox.iter().any(|o| match o {
                Outgoing::Text(text) if text.send_id == *send_id => {
                    self.as_unsent(channel, text).is_some()
                }
                _ => false,
            })
        })
    }

    /// `text` as the person wrote it; `None` for what they see no message
    /// of: a reaction, an edit, a command or a relayed webhook post. Nor of
    /// a call's note: it says what became of a call just now, and tried
    /// again later it could be taken for another's.
    fn as_unsent(&self, channel: Id, text: &Queued) -> Option<Unsent> {
        let Some(pb::content::Kind::Text(t)) = &text.content.kind else {
            return None;
        };
        let note = t.call != pb::CallNote::None as i32;
        (!note && t.command.is_none() && !text.is_post()).then(|| Unsent {
            channel,
            reference: self.reference_of(text),
            send_id: text.send_id,
            queued_at: text.queued_at,
            thread: text.thread(),
            text: t.clone(),
            disappears_after: text.lasting.after,
            wait: 0,
            attach_secrets: if text.secrets.is_empty() {
                self.secrets_of(&t.attachments)
            } else {
                text.secrets.clone()
            },
            files_missing: false,
        })
    }

    /// Whether `e` refuses a text that the person wrote for slow mode alone.
    /// It is given back with the time it says: up to hours, which nothing else
    /// of its group is to wait for.
    fn slowed(&self, pending: &Pending, e: &pb::Error) -> bool {
        let Pending::Send {
            channel, send_id, ..
        } = pending
        else {
            return false;
        };
        let front = self.channels.get(channel).and_then(|ch| ch.outbox.front());
        e.code == ErrorCode::RateLimited as i32
            && e.slow_mode_seconds > 0
            && matches!(front, Some(Outgoing::Text(t)) if t.deletes.is_empty())
            && !self.answered_before(*channel, send_id)
    }

    /// Gives back a text for `channel` that slow mode refused. A message
    /// keeps its files.
    fn give_back_slowed(&mut self, channel: Id, text: &Queued, why: impl Into<String>) {
        let wait = self.slowmode_wait(channel, self.now);
        let Some(unsent) = self.as_unsent(channel, text) else {
            return self.give_up_text(channel, text, why);
        };
        self.done_with(channel, text);
        self.keep_secrets(text.files(), &text.secrets);
        self.events.push(Event::Failed {
            channel: Some(channel),
            message: why.into(),
            unsent: Some(Box::new(Unsent { wait, ..unsent })),
        });
    }

    /// The edits a person made here that their servers haven't taken yet, in
    /// the order they go, those of an earlier run too. Not a deletion, nor
    /// an edit of a message whose deletion waits behind it.
    pub fn edits_queued(&self) -> Vec<UnsentEdit> {
        self.channels
            .iter()
            .flat_map(|(&channel, ch)| ch.outbox.iter().map(move |o| (channel, o)))
            .filter_map(|(channel, o)| match o {
                Outgoing::Text(text) if self.deletion_waits(channel, text) => None,
                Outgoing::Text(text) => text.as_edit(channel),
                Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => None,
            })
            .collect()
    }

    /// Sends `content`, which shows nothing, for what every sealed message
    /// carries (the names key): no device is woken for it.
    /// Returns its reference.
    pub fn send_quietly(&mut self, channel: Id, content: pb::Content, now_ms: u64) -> [u8; 16] {
        self.set_time(now_ms);
        let mut queued = Queued::new(content);
        queued.quiet = true;
        queued.lasting = self.text_lasting();
        let reference = self.reference_of(&queued);
        match rich::check(&queued.content) {
            Ok(()) => self.queue_text(channel, queued),
            Err(problem) => self.fail(Some(channel), problem),
        }
        reference
    }

    /// Deletes this member's own message for everyone: `named` holds the
    /// message's id and [`Message::reference`], then those of its edits,
    /// which the server can't tell belong to it. A sealed message tells
    /// every device, and the server deletes what is named as it stores that
    /// one. `thread` is the message's thread. Waits its turn in the
    /// channel's queue as a text does; answered by the deletion as an
    /// [`Event::Message`], or [`Event::DeletionRefused`]. `signing` is
    /// whether the server may learn by it that they are this member's.
    pub fn delete_message(
        &mut self,
        channel: Id,
        named: &[(u64, [u8; 16])],
        thread: Option<ThreadRef>,
        signing: Signing,
        now_ms: u64,
    ) {
        self.set_time(now_ms);
        let Some((target, reference)) = named.first() else {
            return;
        };
        self.news();
        let content = pb::Content {
            kind: Some(pb::content::Kind::Edit(pb::Edit {
                target: *target,
                body: rich::DELETED.into(),
                target_ref: reference.to_vec(),
                deleted: true,
                ..Default::default()
            })),
        };
        let mut queued = Queued::placed(content, thread);
        // The message itself, then the newest edits: an older one left over
        // names a message no app shows.
        let edits = &named[1..];
        let newest = edits.len().saturating_sub(MAX_DELETIONS - 1);
        queued.deletes = std::iter::once(named[0])
            .chain(edits[newest..].iter().copied())
            .collect();
        queued.signing = signing;
        queued.pay = Pay::first(signing);
        self.queue_text(channel, queued);
    }

    /// Whether `edit` edits a message whose deletion waits to be sent.
    fn deletion_waits(&self, channel: Id, edit: &Queued) -> bool {
        let Some(named) = edit.edits() else {
            return false;
        };
        self.channels.get(&channel).is_some_and(|ch| {
            ch.outbox
                .iter()
                .any(|o| matches!(o, Outgoing::Text(t) if t.deletes.first() == Some(&named)))
        })
    }

    /// Whether the oldest item queued in `channel` is with the server.
    fn with_server(&self, channel: Id) -> bool {
        self.requests
            .values()
            .map(|(p, _)| p)
            .chain(self.queue.iter().map(|(_, p, _)| p))
            .any(|p| matches!(p, Pending::Send { channel: c, .. } if *c == channel))
    }

    /// This member deletes a message: its edits that never went out don't.
    /// One that did may be stored, so it stays before the deletion, which
    /// then names it too ([`Engine::name_in_deletion`]). Answers the newest,
    /// for the deletion to keep.
    fn drop_new_edits(&mut self, channel: Id, named: (Id, [u8; 16])) -> Option<UnsentEdit> {
        let outbox = self.channels.get(&channel).map(|ch| &ch.outbox);
        let newest = outbox.into_iter().flatten().rev().find_map(|o| match o {
            Outgoing::Text(t) if t.edits() == Some(named) => t.as_edit(channel),
            _ => None,
        });
        self.recall(channel, |t| t.edits() == Some(named));
        self.drop_queued(channel, |t| t.edits() == Some(named) && !t.tried);
        newest
    }

    /// Whether the text sent as `send_id` is no longer the oldest queued in
    /// `channel`: this answers a second try of it, and the text that is there
    /// now hasn't been sent.
    fn answered_before(&self, channel: Id, send_id: &[u8]) -> bool {
        let front = self.channels.get(&channel).and_then(|ch| ch.outbox.front());
        let same = matches!(front, Some(Outgoing::Text(t)) if t.send_id == send_id);
        !send_id.is_empty() && !same
    }

    /// Takes back the oldest item queued in `channel`, where `which` picks
    /// it and its request waits here to go out or to go again: it is sealed
    /// anew, or dropped, as things now stand. Answers whether it did; the
    /// slot is then to go on.
    fn recall(&mut self, channel: Id, which: impl Fn(&Queued) -> bool) -> bool {
        let Some(Outgoing::Text(front)) = self
            .channels
            .get_mut(&channel)
            .and_then(|ch| ch.outbox.front_mut())
            .filter(|o| matches!(o, Outgoing::Text(t) if which(t)))
        else {
            return false;
        };
        let Some(at) = self
            .queue
            .iter()
            .position(|(_, p, _)| matches!(p, Pending::Send { channel: c, .. } if *c == channel))
        else {
            return false;
        };
        let (not_before, pending, _) = self.queue.remove(at).expect("found above");
        let Pending::Send { slot, repeat, .. } = pending else {
            return false;
        };
        if not_before == 0 {
            // This try never left.
            front.tried = repeat;
        }
        self.slots.entry(slot).or_default().busy = false;
        true
    }

    /// Whether the oldest item queued in `channel` is an edit of a message
    /// deleted since. It says nothing then: it goes only to learn what
    /// became of an earlier try, whose id the deletion behind it names.
    fn taken_back(&self, channel: Id) -> bool {
        let front = self.channels.get(&channel).and_then(|ch| ch.outbox.front());
        matches!(front, Some(Outgoing::Text(t)) if self.says_nothing(channel, t))
    }

    /// Whether `text`, queued in `channel`, is an edit of a message deleted
    /// since.
    fn says_nothing(&self, channel: Id, text: &Queued) -> bool {
        text.content.kind.is_none() || self.deletion_waits(channel, text)
    }

    /// Whether the send `pending`, to go again, carries an edit's words
    /// though its message was deleted since: it doesn't, and what is queued
    /// goes on without it. Or whether it gives back an entry the catch-up
    /// no longer waits for.
    fn taken_back_since(&mut self, pending: &Pending) -> bool {
        if let Pending::Relay(entry) = pending {
            return !self.gives_back(entry);
        }
        let Pending::Send {
            channel,
            slot,
            emptied: false,
            ..
        } = pending
        else {
            return false;
        };
        let (channel, slot) = (*channel, *slot);
        if !self.taken_back(channel) {
            return false;
        }
        self.slots.entry(slot).or_default().busy = false;
        self.sync_slot(slot);
        true
    }

    /// A message is gone, by its log or its sender: no edit of it that
    /// `named` picks goes out any more. One with the server now stays in
    /// the queue for its answer, saying nothing should it go again. Answers
    /// whether the server may keep one no deletion waiting here names.
    fn drop_edits(&mut self, channel: Id, named: impl Fn(&Queued) -> bool) -> bool {
        let named = |t: &Queued| t.edits().is_some() && named(t);
        // Nor should a split that dropped one have it sent again.
        self.sent
            .retain(|t| t.channel != channel || !named(&t.text));
        let recalled = self.recall(channel, named);
        let mut left = false;
        let sending = self.with_server(channel);
        let mut waited_for = BTreeSet::new();
        for o in self.channels.get(&channel).iter().flat_map(|ch| &ch.outbox) {
            if let Outgoing::Text(t) = o
                && named(t)
                && t.tried
            {
                if self.deletion_waits(channel, t) {
                    waited_for.insert(t.send_id);
                } else {
                    left = true;
                }
            }
        }
        if sending
            && let Some(Outgoing::Text(t)) = self
                .channels
                .get_mut(&channel)
                .and_then(|ch| ch.outbox.front_mut())
            && named(t)
            && !waited_for.contains(&t.send_id)
        {
            t.content = pb::Content::default();
            let text = t.saved();
            self.keep_queued(channel, text);
        }
        self.drop_queued(channel, |t| named(t) && !waited_for.contains(&t.send_id));
        if recalled && let Some(slot) = self.slot_of(channel) {
            self.sync_slot(slot);
        }
        left
    }

    /// Drops the texts queued in `channel` that `which` picks, but for one
    /// with the server now, and has the app keep that they are gone.
    fn drop_queued(&mut self, channel: Id, which: impl Fn(&Queued) -> bool) {
        let mut first = self.with_server(channel);
        let Some(ch) = self.channels.get_mut(&channel) else {
            return;
        };
        let mut gone = Vec::new();
        ch.outbox.retain(|o| match o {
            _ if std::mem::take(&mut first) => true,
            Outgoing::Text(t) if which(t) => {
                gone.push(no_longer_queued(channel, &t.send_id));
                false
            }
            _ => true,
        });
        if !gone.is_empty() {
            self.queued.append(&mut gone);
            self.keep(Keep::Queued);
            if self.waits_for_owner(channel) {
                self.events.push(Event::CommunityChanged);
            }
        }
    }

    /// The server stores `edit` as message `id`: a deletion of the message
    /// it edits that waits here takes it back too. `sealed`: the server
    /// wasn't told who sent it, so nor may that deletion say so unasked.
    /// `said`: it is stored with its words, which stand should the deletion
    /// not go through.
    fn name_in_deletion(&mut self, channel: Id, edit: &Queued, id: Id, sealed: bool, said: bool) {
        let Some(named) = edit.edits() else { return };
        let reference = self.reference_of(edit);
        let outbox = self.channels.get_mut(&channel).map(|ch| &mut ch.outbox);
        let Some(deletion) = outbox.into_iter().flatten().find_map(|o| match o {
            Outgoing::Text(t) if t.deletes.first() == Some(&named) => Some(t),
            _ => None,
        }) else {
            return;
        };
        if said && deletion.edit.as_deref() == edit.as_edit(channel).map(|e| e.edit).as_ref() {
            deletion.edit = None;
        }
        if deletion.deletes.iter().any(|(named, _)| *named == id) {
            let text = deletion.saved();
            return self.keep_queued(channel, text);
        }
        if deletion.deletes.len() >= MAX_DELETIONS {
            // The oldest edit: it names a message no app shows.
            deletion.deletes.remove(1);
        }
        deletion.deletes.push((id, reference));
        if sealed && deletion.signing == Signing::Known {
            deletion.signing = Signing::Never;
            deletion.pay = Pay::first(Signing::Never);
        }
        let text = deletion.saved();
        self.keep_queued(channel, text);
    }

    /// The messages whose deletion ([`Engine::delete_message`]) still waits
    /// to be sent, by channel and id.
    pub fn deletions_queued(&self) -> Vec<(Id, u64)> {
        self.channels
            .iter()
            .flat_map(|(&channel, ch)| {
                ch.outbox.iter().filter_map(move |o| match o {
                    Outgoing::Text(t) => t.deletes.first().map(|(id, _)| (channel, *id)),
                    _ => None,
                })
            })
            .collect()
    }

    /// Sends the command `name` with `args` in `channel`, sealed so that
    /// only `bot` reads which command it is and its arguments; other
    /// members see that a command was used for the bot. Fails at once
    /// ([`Event::Failed`]) when the bot can't read the channel, isn't in its
    /// encryption yet, or lists no such command.
    pub fn send_command(
        &mut self,
        channel: Id,
        bot: &PublicKey,
        name: &str,
        args: &str,
        now_ms: u64,
    ) {
        self.set_time(now_ms);
        let me = self.identity();
        let sealed = self.community.as_ref().and_then(|c| {
            let card = c.bot(bot)?;
            let reads = c
                .channel_permissions(bot, channel, self.now)
                .contains(Permissions::VIEW_CHANNEL);
            (reads && card.commands.contains_key(name)).then(|| {
                moose_core::bot_commands::seal(bot, &card.command_key, name, args, channel, &me)
            })
        });
        let Some(command) = sealed else {
            return self.fail(Some(channel), "That bot has no such command here.");
        };
        if args.len() > moose_core::bot_commands::MAX_ARGS {
            return self.fail(Some(channel), "That command is too long to send.");
        }
        // It comes in once its program has connected and a member's device
        // let it in, and never reads what was written before.
        let slot = self.slot_of(channel).and_then(|slot| self.slots.get(&slot));
        let group = slot.and_then(|s| s.group.as_ref());
        if group.is_some_and(|g| g.members().iter().all(|(who, _)| who != bot)) {
            return self.fail(Some(channel), BOT_NOT_IN);
        }
        self.queue_text(
            channel,
            Queued::new(pb::Content {
                kind: Some(pb::content::Kind::Text(pb::Text {
                    command: Some(command),
                    ..Default::default()
                })),
            }),
        );
    }

    /// Queues a text for `channel`, or gives it up at once where none may
    /// be sent.
    fn queue_text(&mut self, channel: Id, mut text: Queued) {
        let refused = if !self.reads_texts(channel) {
            Some("Messages can't be sent here.".to_owned())
        } else if self.gossip.hiding {
            Some(HIDING.into())
        } else if self.is_reading() {
            Some(READING.into())
        } else if !text.deletes.is_empty() {
            // A deletion takes words away: what holds back a text (automod,
            // slow mode) doesn't hold it.
            None
        } else {
            self.automod_refusal(channel, text.title())
                .or_else(|| self.automod_refusal(channel, text.said()))
        };
        if let Some(why) = refused {
            return self.give_up_text(channel, &text, why);
        }
        if text.deletes.is_empty()
            && let Some(why) = self.slowmode_refusal(channel)
        {
            return self.give_back_slowed(channel, &text, why);
        }
        if let Some(&named) = text.deletes.first()
            && let Some(waiting) = self.drop_new_edits(channel, named)
        {
            // Both belong to one message, and last as long as it.
            text.lasting = waiting.lasting;
            text.edit = Some(Box::new(waiting.edit));
        }
        text.queued_at = self.now.max(1);
        text.secrets = self.secrets_of(text.files());
        if text.secrets.iter().all(Vec::is_empty) {
            text.secrets.clear();
        }
        self.keep_queued(channel, text.saved());
        self.channels
            .entry(channel)
            .or_default()
            .outbox
            .push_back(Outgoing::Text(text));
        if self.waits_for_owner(channel) {
            // The person is asked, now that something waits.
            self.events.push(Event::CommunityChanged);
        }
        self.look_unlisted();
        self.send_waiting(channel);
        self.pump();
    }

    /// Has the app keep `text` as it now waits in `channel`, in the place of
    /// what it was to keep of it before.
    fn keep_queued(&mut self, channel: Id, text: pb::QueuedText) {
        let same = |q: &&mut pb::QueuedSince| {
            !q.done && q.text.as_ref().is_some_and(|t| t.send_id == text.send_id)
        };
        match self.queued.iter_mut().find(same) {
            Some(before) => before.text = Some(text),
            None => self.queued.push(pb::QueuedSince {
                channel,
                text: Some(text),
                done: false,
            }),
        }
        self.keep(Keep::Queued);
    }

    /// Has the app keep that `text` left the queue, before anything after it
    /// goes out: a restart from an older state doesn't send it again.
    fn done_with(&mut self, channel: Id, text: &Queued) {
        self.queued.push(no_longer_queued(channel, &text.send_id));
        self.keep(Keep::Queued);
    }

    /// Sends what is queued in `channel`. Where its group was in step, this
    /// goes by what the device knows and asks the server nothing first:
    /// commits reach it as they are ordered, and the server refuses a text
    /// sealed for a group that moved, which is then sealed again after a
    /// sync. The group still follows the log before anything is sealed.
    fn send_waiting(&mut self, channel: Id) {
        let Some(slot) = self.slot_of(channel) else {
            return;
        };
        let in_step = self.signed_in
            && self.member
            && self.channels.get(&channel).is_some_and(|ch| ch.ready)
            && self
                .slots
                .get(&slot)
                .is_some_and(|s| s.group.is_some() && !s.busy && !s.again);
        if !in_step {
            return self.sync_slot(slot);
        }
        self.slots.entry(slot).or_default().busy = true;
        if let Err(e) = self.follow_log(slot) {
            self.slots.entry(slot).or_default().busy = false;
            self.fail(
                Some(channel),
                format!("That message couldn't be sent ({e})."),
            );
        }
    }

    /// Whether `channel` is a forum channel, by the log as replayed so far.
    pub fn is_forum(&self, channel: Id) -> bool {
        self.community
            .as_ref()
            .and_then(|c| c.channels.get(&channel))
            .is_some_and(|ch| ch.forum)
    }

    /// Replaces `channel`'s pin list with `pins`, newest pin first (at most
    /// [`MAX_PINS`]); answered by [`Event::Pins`] once the server takes it.
    /// Needs Manage Messages there, else [`Event::Failed`].
    pub fn set_pins(&mut self, channel: Id, pins: Vec<ThreadRef>, now_ms: u64) {
        self.set_time(now_ms);
        self.news();
        let me = self.identity();
        let may = self.community.as_ref().is_some_and(|c| {
            c.channel_permissions(&me, channel, self.now)
                .contains(Permissions::MANAGE_MESSAGES)
        });
        if !self.reads_texts(channel) || !may {
            return self.fail(Some(channel), "You can't change the pins here.");
        }
        if pins.len() > MAX_PINS {
            return self.fail(
                Some(channel),
                format!("A channel holds at most {MAX_PINS} pins. Unpin one first."),
            );
        }
        if self.is_reading() {
            return self.fail(Some(channel), READING);
        }
        let content = pb::Content {
            kind: Some(pb::content::Kind::Pins(pb::PinList {
                messages: pins
                    .iter()
                    .map(|p| pb::PinnedMessage {
                        id: p.id,
                        hash: p.hash.to_vec(),
                    })
                    .collect(),
            })),
        };
        self.channels
            .entry(channel)
            .or_default()
            .outbox
            .push_back(Outgoing::Pins(content));
        self.sync_channel(channel);
        self.pump();
    }

    /// Fetches a page of the thread message `root` of `channel` roots: its
    /// messages before message `before` (0: the newest). They come as
    /// [`Event::Message`]s naming the thread, then [`Event::ThreadRead`].
    pub fn load_thread(&mut self, channel: Id, root: u64, before: u64) {
        self.ask_older_deletions(channel, root);
        self.request(
            Pending::Thread {
                channel,
                root,
                before,
            },
            Request::GetHistory(pb::GetHistory {
                channel,
                thread: root,
                before,
                limit: BACK_PAGE,
                deleted_roots: true,
                ..Default::default()
            }),
        );
    }

    fn thread_page(
        &mut self,
        channel: Id,
        root: u64,
        before: u64,
        messages: Vec<pb::StoredMessage>,
    ) {
        let ids: Vec<u64> = messages.iter().map(|m| m.id).collect();
        let seen = self.channels.get(&channel).map(|ch| &ch.seen);
        let had = ids
            .iter()
            .copied()
            .filter(|id| seen.is_some_and(|seen| seen.contains(id)))
            .collect();
        // Not the same page again and again, whatever the server says.
        let next = match ids.iter().min() {
            Some(&oldest)
                if ids.len() >= BACK_PAGE as usize && (before == 0 || oldest < before) =>
            {
                oldest
            }
            _ => 0,
        };
        self.history(channel, messages);
        self.events.push(Event::ThreadRead {
            channel,
            root,
            before,
            next: Some(next),
            ids,
            had,
        });
    }

    /// Fetches messages `ids` of `channel` once more, which the app lost
    /// since they were shown.
    pub fn load_again(&mut self, channel: Id, ids: Vec<u64>) {
        if let Some(ch) = self.channels.get_mut(&channel) {
            for id in &ids {
                ch.seen.remove(id);
            }
        }
        for ids in ids.chunks(MAX_PINS) {
            self.load_messages(channel, ids.to_vec());
        }
    }

    /// Fetches the posts of forum `channel` last answered before message
    /// `before` (0: the first), answered by [`Event::PostsRead`].
    pub fn load_posts(&mut self, channel: Id, before: u64) {
        self.request(
            Pending::Posts { channel, before },
            Request::GetHistory(pb::GetHistory {
                channel,
                before,
                limit: HISTORY_PAGE,
                deleted_roots: true,
                by_activity: true,
                ..Default::default()
            }),
        );
    }

    fn posts_page(&mut self, channel: Id, before: u64, page: pb::Messages) {
        let posts = page
            .messages
            .iter()
            .map(|m| PostRead {
                id: m.id,
                at: m.server_time.max(m.last_reply_at),
                replies: m.replies,
                last_reply_at: m.last_reply_at,
                last_reply: m.last_reply,
            })
            .collect();
        let oldest = page.messages.iter().map(|m| m.id).min();
        self.take_history(channel, page.messages);
        // Not the same page again and again, whatever the server says.
        let next = if before == 0 || page.next < before {
            page.next
        } else {
            0
        };
        self.events.push(Event::PostsRead {
            channel,
            before,
            next: Some(next),
            posts,
        });
        if let Some(oldest) = oldest {
            self.ask_older_deletions(channel, oldest);
        }
    }

    /// Whether `channel`'s newest messages were read since this connection let
    /// this device in.
    pub fn has_newest(&self, channel: Id) -> bool {
        let channel = self.channels.get(&channel);
        channel.is_some_and(|c| c.ready && c.newest_read)
    }

    /// Fetches messages of `channel` by id, at most 50 (pinned messages
    /// and thread roots outside the loaded page); each comes as an
    /// [`Event::Message`], unless already shown.
    pub fn load_messages(&mut self, channel: Id, ids: Vec<u64>) {
        let ids: Vec<u64> = ids.into_iter().take(MAX_PINS).collect();
        let Some(&oldest) = ids.iter().min() else {
            return;
        };
        self.ask_older_deletions(channel, oldest);
        self.request(
            Pending::History {
                channel,
                back: None,
            },
            Request::GetHistory(pb::GetHistory {
                channel,
                ids,
                deleted_roots: true,
                ..Default::default()
            }),
        );
    }

    /// Reads the messages of `channel` that came late from the server's
    /// history, each once and as many together as it gives.
    fn ask_late(&mut self, channel: Id) {
        let Some(ch) = self.channels.get_mut(&channel) else {
            return;
        };
        let mut late = std::mem::take(&mut ch.late);
        if late.is_empty() {
            return;
        }
        let sent = self.requests.values().map(|(p, r)| (p, r));
        for (pending, request) in sent.chain(self.queue.iter().map(|(_, p, r)| (p, r))) {
            // What only settles a failover shows nobody a message.
            if let Request::GetHistory(h) = request
                && h.channel == channel
                && !matches!(pending, Pending::Numbers { .. })
            {
                h.ids.iter().for_each(|id| {
                    late.remove(id);
                });
            }
        }
        for ids in late.into_iter().collect::<Vec<_>>().chunks(MAX_PINS) {
            self.load_messages(channel, ids.to_vec());
        }
    }

    /// Asks for the deletions in `channel`, in any thread, since the last
    /// this device heard of: what it keeps of older messages, or of a
    /// thread it hasn't opened, is deleted too.
    fn ask_deletions(&mut self, channel: Id) {
        let ch = self.channels.entry(channel).or_default();
        ch.deletions_caught_up = false;
        if self.deletions_missed {
            ch.heard_deletions.get_or_insert(0);
        }
        if let Some(heard) = ch.heard_deletions {
            ch.asking_deletions = true;
            let after = heard.saturating_sub(DELETIONS_OVERLAP);
            self.ask_deletions_after(channel, after, 0, None);
        }
    }

    /// Asks for every deletion in `channel` after message `after` once more,
    /// now or as the server next lets this device in: messages from there on
    /// are back on this device that may have been deleted while it had none
    /// of them.
    pub fn hear_deletions_again(&mut self, channel: Id, after: u64) {
        let ch = self.channels.entry(channel).or_default();
        ch.deletions_from = match ch.heard_deletions {
            Some(_) => ch.deletions_from.min(after),
            None => after,
        };
        ch.heard_deletions = Some(ch.heard_deletions.map_or(after, |heard| heard.min(after)));
        ch.deletions_caught_up = false;
        let ready = ch.ready;
        self.keep(Keep::Soon);
        if ready {
            self.ask_deletions(channel);
        }
    }

    /// Asks for the deletions after message `id` of `channel`, about to be
    /// fetched, that this device never heard of: it has read the newest
    /// messages only, and the server may still hold one deleted since.
    fn ask_older_deletions(&mut self, channel: Id, id: u64) {
        let ch = self.channels.entry(channel).or_default();
        if ch.heard_deletions.is_none() && self.deletions_missed {
            // It keeps messages from before `id`, so it asks for them all.
            self.ask_deletions(channel);
        } else if ch.heard_deletions.is_none() {
            ch.heard_deletions = Some(id);
            ch.deletions_from = id;
            self.ask_deletions(channel);
        } else if id < ch.deletions_from {
            self.ask_deletions_after(channel, id, 0, Some(id));
        }
    }

    fn ask_deletions_after(&mut self, channel: Id, after: u64, stuck: u8, from: Option<u64>) {
        self.request(
            Pending::Deletions {
                channel,
                after,
                stuck,
                from,
            },
            Request::GetHistory(pb::GetHistory {
                channel,
                after,
                deletions: true,
                limit: DELETIONS_PAGE,
                ..Default::default()
            }),
        );
    }

    /// Takes in the page of deletions after message `after`, and asks for
    /// the next after a full one that went further. From one that can't be
    /// opened yet (`stuck`), they are asked for again once a keyring comes,
    /// or on the next connection.
    fn deletions(
        &mut self,
        channel: Id,
        mut page: Vec<pb::StoredMessage>,
        after: u64,
        stuck: u8,
        from: Option<u64>,
    ) {
        // Only those were asked for, whatever the server adds.
        page.retain(|m| m.deletion);
        let last = page.iter().map(|m| m.id).max();
        // Not after one that brings nothing past `after`: a server that
        // gives the same page again would be asked without end.
        let full = page.len() >= DELETIONS_PAGE as usize && last > Some(after);
        let unopened = self.read_page(channel, page).unopened;
        let asked_stuck = stuck;
        let stuck = match stuck {
            0 => u8::from(unopened),
            DELETIONS_STUCK_PAGES => 0,
            pages => pages + 1,
        };
        let ch = self.channels.entry(channel).or_default();
        if let Some(from) = from {
            match last {
                Some(last) if full && last < ch.deletions_from => {
                    self.ask_deletions_after(channel, last, stuck, Some(from));
                }
                _ if stuck == 0 => {
                    ch.deletions_from = ch.deletions_from.min(from);
                    self.keep(Keep::Soon);
                }
                // Asked for again when an older message next is.
                _ => {}
            }
            return;
        }
        // Asked for before this device had to hear older ones again
        // (`hear_deletions_again`), whose answers are still to come and
        // give these too. One read past what doesn't open is ahead as well.
        if asked_stuck == 0 && ch.heard_deletions.is_some_and(|heard| after > heard) {
            return;
        }
        if stuck == 0 {
            ch.heard_deletions = ch.heard_deletions.max(last);
            if last.is_some() {
                self.keep(Keep::Soon);
            }
        }
        let ch = self.channels.entry(channel).or_default();
        match last {
            Some(last) if full => self.ask_deletions_after(channel, last, stuck, None),
            _ => {
                ch.deletions_caught_up = stuck == 0;
                self.deletions_answered(channel);
            }
        }
    }

    /// No more deletions are to come of those asked for: an edit that
    /// waited for them goes.
    fn deletions_answered(&mut self, channel: Id) {
        let ch = self.channels.entry(channel).or_default();
        let waited = std::mem::take(&mut ch.asking_deletions);
        let edit = matches!(ch.outbox.front(), Some(Outgoing::Text(t)) if t.edits().is_some());
        if waited && edit {
            self.send_waiting(channel);
        }
        self.settle_taken_over();
    }

    /// Asks for a page of `channel`'s pin lists before message `before`
    /// (0 for the newest).
    fn ask_pins(&mut self, channel: Id, before: u64, page: u8) {
        self.request(
            Pending::PinLists { channel, page },
            Request::GetHistory(pb::GetHistory {
                channel,
                before,
                limit: PIN_PAGE,
                pins: true,
                ..Default::default()
            }),
        );
    }

    /// Whether this device relays webhook posts (on by default); a device
    /// that stops relaying leaves them to other members' apps or the
    /// webhook's bot.
    pub fn set_relaying(&mut self, on: bool, now_ms: u64) {
        self.set_time(now_ms);
        self.relays = on;
        if on {
            self.ask_posts();
            self.pump();
        }
    }

    /// The webhook a text's mark names, when `sender` may relay it and
    /// `channel` is its channel at `at` (Unix seconds); a text with any other
    /// mark is [`Message::webhook_gone`].
    fn webhook_shown(
        &self,
        channel: Id,
        sender: &PublicKey,
        text: &pb::Text,
        at: u64,
    ) -> Option<Id> {
        self.webhook_allowed(channel, sender, text.webhook.as_ref()?.webhook, at)
    }

    fn webhook_allowed(&self, channel: Id, sender: &PublicKey, webhook: Id, at: u64) -> Option<Id> {
        self.community
            .as_ref()?
            .relayed(channel, sender, webhook, at)
            .then_some(webhook)
    }

    /// Asks for webhook posts this device may relay.
    fn ask_posts(&mut self) {
        // Where nothing can be asked now, what changes that asks.
        self.posts_at = None;
        if !self.relays
            || !self.member
            || !self.signed_in
            || (self.community.as_ref()).is_none_or(Community::is_conversation)
            || self.is_reading()
        {
            return;
        }
        if self.asking_posts {
            self.posts_again = true;
            return;
        }
        if self.posts_until > self.now_ms + 2 * POSTS_AT_ONCE * POST_MS {
            // The clock was set back.
            self.posts_until = self.now_ms;
        }
        let at = self.posts_until.saturating_sub(POSTS_AT_ONCE * POST_MS);
        self.posts_at = (at > self.now_ms).then_some(at);
        if self.posts_at.is_some() {
            return;
        }
        self.asking_posts = true;
        self.request(
            Pending::WebhookPosts,
            Request::GetWebhookPosts(pb::GetWebhookPosts {}),
        );
    }

    /// Queues the posts given to relay (each is this device's to send for
    /// a minute): those of webhooks this member may relay, in their own
    /// channel, and not queued already.
    fn take_posts(&mut self, posts: Vec<pb::WebhookPost>) {
        self.asking_posts = false;
        self.posts_more = posts.len() >= WEBHOOK_POSTS_PAGE;
        let me = self.identity();
        let given = posts.len().min(WEBHOOK_POSTS_PAGE);
        self.posts_until = self.posts_until.max(self.now_ms) + given as u64 * POST_MS;
        let since = self.stay.unwrap_or(0);
        let mut touched = BTreeSet::new();
        for post in posts.into_iter().take(given) {
            let Some(community) = &self.community else {
                break;
            };
            let ours = community
                .webhooks
                .get(&post.webhook)
                .is_some_and(|w| w.channel == post.channel)
                && self.opening(post.channel).is_none()
                && !self.waits_for_owner(post.channel)
                && community.may_relay(&me, post.webhook, self.now);
            if !ours {
                continue;
            }
            let ch = self.channels.entry(post.channel).or_default();
            let queued = ch.outbox.iter().any(
                |o| matches!(o, Outgoing::Text(t) if t.relay.is_some_and(|(_, id)| id == post.id)),
            );
            if !queued {
                ch.outbox.push_back(Outgoing::Text(Queued {
                    lasting: Lasting::text(community.message_timer),
                    ..Queued::relaying(&post, since)
                }));
                touched.insert(post.channel);
            }
        }
        for channel in touched {
            self.sync_channel(channel);
        }
        if std::mem::take(&mut self.posts_again) {
            self.ask_posts();
        }
    }

    /// A relayed post was sent or given up: once none is left queued after
    /// a full page, the next page is asked for.
    fn relayed_one(&mut self) {
        let left = self.channels.values().any(|ch| {
            ch.outbox
                .iter()
                .any(|o| matches!(o, Outgoing::Text(t) if t.relay.is_some()))
        });
        if self.posts_more && !left {
            self.posts_more = false;
            self.ask_posts();
        }
    }

    /// Done with a text that won't be sent as it is. The files of a message
    /// that the person is told of stay at the server, for them to try it
    /// again or put it away; all others are given up.
    fn hand_back(&mut self, channel: Id, text: &Queued) {
        let told = text.relay.is_none() && !self.deletion_waits(channel, text);
        if told && self.as_unsent(channel, text).is_some() {
            self.done_with(channel, text);
            self.keep_secrets(text.files(), &text.secrets);
        } else {
            self.give_up(channel, text);
        }
    }

    /// Drops a queued text that won't be sent, and tells the person why,
    /// unless it relays a webhook post (which the person didn't write;
    /// another relayer may send it).
    fn give_up_text(&mut self, channel: Id, text: &Queued, why: impl Into<String>) {
        self.hand_back(channel, text);
        if text.relay.is_none() {
            self.unsent(channel, text, why);
        }
    }

    /// Says that a text won't be sent, with the text where it is a message
    /// of its own or an edit; for a deletion, which message stands.
    fn unsent(&mut self, channel: Id, text: &Queued, why: impl Into<String>) {
        if !text.deletes.is_empty() {
            return self.undeleted(channel, text, why, false);
        }
        // An edit of a message deleted since: its words went with it.
        if text.content.kind.is_none() || self.deletion_waits(channel, text) {
            return;
        }
        if let Some(edit) = text.as_edit(channel) {
            return self.events.push(Event::EditRefused {
                edit: Box::new(edit),
                message: why.into(),
            });
        }
        if text.is_post() {
            return self.fail(Some(channel), POST_LOST);
        }
        let unsent = self.as_unsent(channel, text).map(Box::new);
        self.events.push(Event::Failed {
            channel: Some(channel),
            message: why.into(),
            unsent,
        });
    }

    /// Says that `deletion` didn't go through, and gives back the edit it
    /// kept from going out.
    fn undeleted(&mut self, channel: Id, deletion: &Queued, why: impl Into<String>, ask: bool) {
        if let Some(edit) = &deletion.edit {
            let edit = UnsentEdit {
                channel,
                edit: pb::Edit::clone(edit),
                lasting: deletion.lasting,
                send_id: deletion.send_id,
                queued_at: deletion.queued_at,
            };
            self.events.push(Event::EditRefused {
                edit: Box::new(edit),
                message: EDIT_HELD.into(),
            });
        }
        self.events.push(Event::DeletionRefused {
            channel,
            id: deletion.deletes[0].0,
            message: why.into(),
            ask,
        });
    }

    /// Asks the server to take an upload of `size` sealed bytes for
    /// `channel`; `read_hash` is the SHA-256 of the file's read secret.
    /// Answers [`Event::UploadReady`] or [`Event::UploadRefused`] with
    /// the handle returned.
    pub fn create_upload(
        &mut self,
        channel: Id,
        size: u64,
        read_hash: Vec<u8>,
        now_ms: u64,
    ) -> u64 {
        self.set_time(now_ms);
        self.uploads += 1;
        let handle = self.uploads;
        self.upload(sealed::Upload {
            handle,
            channel,
            size,
            read_hash,
            refusals: 0,
        });
        self.pump();
        handle
    }

    /// Done with a text that won't be sent. The uploads it carried are given
    /// up, so they stop counting against this member's waiting files at once.
    fn give_up(&mut self, channel: Id, text: &Queued) {
        self.done_with(channel, text);
        for (i, a) in text.files().iter().enumerate() {
            let known = self.secret_done(&a.blob);
            let kept = text.secrets.get(i).cloned();
            self.drop_upload(a.blob.clone(), kept.or(known).unwrap_or_default());
        }
    }

    /// Gives up the upload `blob`; `attach_secret` is empty for one uploaded
    /// signed in.
    fn drop_upload(&mut self, blob: Vec<u8>, attach_secret: Vec<u8>) {
        self.request(
            Pending::RemoveUpload,
            Request::RemoveUpload(pb::RemoveUpload {
                blob,
                attach_secret,
            }),
        );
    }

    /// Asks this space's server to wake this device through its home
    /// (`token` from the home's `POST /v1/push/tokens`) at `level` while
    /// it isn't connected; an empty token stops it. Answered only on
    /// refusal, with [`Event::WakeRefused`].
    pub fn set_wake(&mut self, token: Vec<u8>, level: pb::WakeLevel, now_ms: u64) {
        self.set_time(now_ms);
        self.request(
            Pending::SetWake,
            Request::SetWake(pb::SetWake {
                token,
                level: level as i32,
            }),
        );
        self.pump();
    }

    /// Knows again what attaches the upload `blob`, which an earlier run had
    /// from [`Event::UploadReady`]: for sending or removing it.
    pub fn attaches_with(&mut self, blob: &[u8], secret: Vec<u8>) {
        self.uploaded(blob, secret);
    }

    /// Gives up an upload not yet sent with a message.
    pub fn remove_upload(&mut self, blob: Vec<u8>, now_ms: u64) {
        self.set_time(now_ms);
        let secret = self.secret_done(&blob);
        self.drop_upload(blob, secret.unwrap_or_default());
        self.pump();
    }

    /// Signs `change` as this member and submits it once the changes
    /// queued before it land. A change the log's rules refuse at the
    /// current head gets [`Event::Failed`] at once, saying why, as does
    /// any change while reading a replica; one the server refuses later
    /// gets it then.
    /// Returns whether the change was queued.
    pub fn change(&mut self, change: Change, now_ms: u64) -> bool {
        self.queue_change(change, None, now_ms, false)
    }

    /// As [`Engine::change`], of a moderator's deletion of the message with
    /// ref `of`: should the server fail before it is made, its number may be
    /// another message's at the next.
    pub fn delete_as_moderator(
        &mut self,
        channel: Id,
        id: u64,
        of: Option<[u8; 16]>,
        now_ms: u64,
    ) -> bool {
        let change = Change::DeleteMessage(pb::DeleteMessage {
            channel,
            message_id: id.to_be_bytes().to_vec(),
        });
        self.queue_change(change, of, now_ms, false)
    }

    /// [`Engine::change`], or with `anew` [`Engine::change_anew`].
    fn queue_change(
        &mut self,
        change: Change,
        of: Option<[u8; 16]>,
        now_ms: u64,
        anew: bool,
    ) -> bool {
        self.set_time(now_ms);
        self.news();
        // Said of one change, it holds for no later one like it.
        let (changes, submitted) = (&self.changes, &self.submitted);
        self.anew
            .retain(|c| changes.iter().chain(submitted).any(|a| a.change == *c));
        if anew {
            self.anew.push(change.clone());
        }
        let Some(mut c) = self.community.clone().filter(|_| self.member) else {
            self.fail(None, "Join the community first.");
            return false;
        };
        if self.is_reading() {
            self.fail(None, READING);
            return false;
        }
        if self.waits_for_names_key(&c, &change) {
            self.fail(None, self.no_names_key());
            return false;
        }
        let entry = sign_entry(
            &self.keys.identity,
            c.head_sequence + 1,
            Some(c.head_hash),
            self.next_time(&c),
            change.clone(),
        );
        if let Err(e) = c
            .check_new(&entry)
            .and_then(|()| c.apply(&entry).map(|_| ()))
        {
            self.fail(None, change_refused(&e));
            return false;
        }
        let mut asked = self.made_now(change);
        asked.of = of.or(asked.of);
        self.changes.push_back(asked);
        self.keep(Keep::Soon);
        self.submit_next();
        self.pump();
        true
    }

    /// How many changes the server hasn't answered for yet.
    pub fn changes_waiting(&self) -> usize {
        self.changes.len() + usize::from(self.submitting || self.unanswered.is_some())
    }

    /// When [`Engine::tick`] should next be called (Unix ms): requests
    /// are waiting for the rate allowance. None when nothing waits. Every
    /// time given is one that `tick` acts on, offline too: one it left
    /// standing would have the app call it without end.
    pub fn next_wakeup(&self) -> Option<u64> {
        let token_at = if self.tokens >= 1.0 {
            self.refilled_ms
        } else {
            let wait = (1.0 - self.tokens) / REQUESTS_PER_SECOND * 1000.0;
            self.refilled_ms + wait.ceil() as u64
        };
        let uploading = self.uploading();
        self.queue
            .iter()
            .filter(|(_, _, request)| !(uploading && Self::in_parts(request)))
            .map(|(not_before, _, _)| (*not_before).max(token_at))
            .chain(self.catch_up_wakeup())
            .chain(self.restoring_wakeup())
            .chain(self.unsettled.wakeup())
            .chain(self.missing_keys_wakeup())
            .chain(self.told_keys_wakeup())
            .chain(self.names_ask.as_ref().and_then(lost::NamesAsk::wakeup))
            .chain(self.trust_wakeup())
            .chain(self.statuses_wakeup())
            .chain(self.calls_wakeup())
            .chain(self.group_names.retry_at())
            .chain(self.posts_at)
            .chain(self.carries_at)
            .chain(self.unlisted_at.filter(|&at| at != 0))
            .chain(self.telling_wakeup())
            .chain(self.names_key_due_wakeup())
            .chain(self.renewing_wakeup())
            .chain(self.binding_wakeup())
            .chain(self.slots.values().filter_map(|s| s.turn_at))
            .chain(self.slots.values().filter_map(|s| s.outside.look_at))
            .chain(self.verification_wakeup().map(|at| self.waits_until(at)))
            .chain(self.sealing_wakeup())
            .min()
            .map(|at| at.saturating_sub(self.set_back_ms))
    }

    /// Lets time pass: sends requests whose turn has come.
    pub fn tick(&mut self, now_ms: u64) {
        let verified_at = self.verification_wakeup();
        self.set_time(now_ms);
        if verified_at.is_some_and(|at| now_ms >= at) {
            // The member may send now; nothing else marks the change.
            self.events.push(Event::CommunityChanged);
        }
        self.catch_up_tick();
        self.restoring_tick();
        self.missing_keys_tick();
        self.told_keys_tick();
        self.ask_for_names();
        self.attest_if_due();
        self.asking_tick();
        if self.posts_at.is_some_and(|at| self.now_ms >= at) {
            self.ask_posts();
        }
        self.calls_tick();
        if self.group_names.retry_due(self.now_ms) {
            self.ask_names();
        }
        self.telling_tick();
        self.settling_tick();
        if self.carries_at.is_some_and(|at| at <= self.now_ms) {
            self.carries_at = None;
            if self.member && !self.fetching_entries {
                self.carry_lost_branch();
                self.submit_next();
            }
        }
        if self
            .unlisted_at
            .is_some_and(|at| at != 0 && at <= self.now_ms)
        {
            self.unlisted_at = None;
            self.look_unlisted();
            if self.signed_in && self.unlisted_at.is_some() {
                self.unlisted_at = Some(0);
                self.fail(None, UNLISTED);
            }
        }
        self.names_key_due_tick();
        self.renewing_tick();
        self.binding_tick();
        self.look_outside();
        // One that is due isn't sent again after a split that dropped it.
        let (clock, now) = (self.server_clock, self.now);
        self.sent
            .retain(|t| !clock.is_due(t.text.kept_from(t.taken_at), t.text.lasting.after, now));
        let now_ms = self.now_ms;
        let turns: Vec<Id> = self
            .slots
            .iter_mut()
            .filter(|(_, s)| s.turn_at.is_some_and(|at| now_ms >= at))
            .map(|(&slot, s)| {
                s.turn_at = None;
                slot
            })
            .collect();
        for slot in turns {
            self.sync_slot(slot);
        }
        self.pump();
    }

    fn set_time(&mut self, now_ms: u64) {
        let before = self.now_ms;
        self.now_ms = self.waits_until(now_ms).max(before);
        self.set_back_ms = self.now_ms - now_ms;
        self.now = now_ms / 1000;
        self.away.not_after(self.now);
        self.calls_slept(self.now_ms - before);
        self.time_passed(self.now_ms - before);
    }

    /// The clock as last given, Unix ms.
    fn clock_ms(&self) -> u64 {
        self.now_ms - self.set_back_ms
    }

    /// When the clock says `at` (Unix ms), as waits count (`now_ms`).
    fn waits_until(&self, at: u64) -> u64 {
        at.saturating_add(self.set_back_ms)
    }

    /// Takes one frame from the server; `now_ms` is Unix milliseconds.
    /// After an error the connection's state is unknown: call
    /// [`Engine::disconnected`] and connect again.
    pub fn receive(&mut self, frame: &[u8], now_ms: u64) -> Result<(), ClientError> {
        self.set_time(now_ms);
        let result = self.receive_frame(frame);
        self.pump();
        result
    }

    fn receive_frame(&mut self, frame: &[u8]) -> Result<(), ClientError> {
        let frame = server_frame(frame)?;
        if frame.space != self.space {
            // Another space's engine on the same connection takes it.
            return Ok(());
        }
        match frame.frame {
            // The hub's, passed on by the home: taken as if from the hub.
            Some(Frame::FromHub(bytes)) => {
                let hub_space = match (&self.reading, self.relaying) {
                    (Some((_, space)), true) => *space,
                    _ => return Ok(()),
                };
                let inner = server_frame(&bytes)?;
                if inner.space != hub_space
                    || matches!(inner.frame, Some(Frame::FromHub(_) | Frame::RelayEnded(_)))
                {
                    return Err(ClientError::Malformed);
                }
                self.take_frame(inner.frame)
            }
            Some(Frame::RelayEnded(ended)) => {
                if self.relaying {
                    self.relay_ended(ended.reason);
                }
                Ok(())
            }
            other => self.take_frame(other),
        }
    }

    /// The relay through the home ended: what was in flight is lost, as on
    /// a dropped connection.
    fn relay_ended(&mut self, reason: String) {
        self.disconnected();
        self.events.push(Event::RelayEnded { reason });
    }

    fn take_frame(&mut self, frame: Option<Frame>) -> Result<(), ClientError> {
        match frame {
            Some(Frame::Challenge(c)) => self.challenged(c),
            Some(Frame::Response(r)) => {
                let dated = self.relay_dated.remove(&r.request_id);
                let Some((pending, request)) = self.requests.remove(&r.request_id) else {
                    return Ok(());
                };
                // A part before the last: its Ok sends the next; a refusal
                // is taken as the whole commit's.
                let (pending, request) = match pending {
                    Pending::CommitPart {
                        whole,
                        bytes,
                        index,
                    } => {
                        if matches!(r.result, Some(Reply::Ok(_))) {
                            self.parts_refused = 0;
                            self.send_part(whole, bytes, index + 1);
                            return Ok(());
                        }
                        *whole
                    }
                    pending => (pending, request),
                };
                if let (Some(dated), Some(reply)) = (dated, &r.result)
                    && !matches!(reply, Reply::Error(_))
                {
                    self.request_dates.was_taken(dated);
                }
                let clock_ms = self.clock_ms();
                match r.result {
                    Some(Reply::Error(e))
                        if e.code == ErrorCode::RateLimited as i32
                            && (!matches!(pending, Pending::Auth) || self.opens_own_space())
                            && !self.refusal_stands(&request)
                            // A change of a group: the group may move on
                            // meanwhile, and this one says for how long.
                            && !(e.wait_ms > 0 && matches!(pending, Pending::Commit { .. }))
                            // There may be newer keys by then.
                            && !matches!(pending, Pending::Call(call::PendingCall::Keys { .. }))
                            && !self.slowed(&pending, &e)
                            // Every other change would wait behind it.
                            && !carries_lost(&pending)
                            // Any answer to it will do.
                            && !matches!(pending, Pending::TokensOverdue(_))
                            // Made anew: there may be a newer one by then.
                            && !matches!(request, Request::SetStatus(_)) =>
                    {
                        // Sent again once the server's allowance refills; an
                        // upload in parts waits longer each time no place is
                        // free, up to a minute, as each try sends 8 MiB.
                        self.tokens = 0.0;
                        let wait = if Self::in_parts(&request) {
                            let doubled = RATE_LIMITED_WAIT_MS << self.parts_refused.min(6);
                            self.parts_refused += 1;
                            doubled.min(PARTS_REFUSED_MAX_WAIT_MS)
                        } else {
                            self.waits_for_its_turn()
                        };
                        let at = self.now_ms + wait;
                        if !self.taken_back_since(&pending) {
                            self.queue.push_back((at, pending, request));
                        }
                        Ok(())
                    }
                    // Nothing was done: this device's clock was set anew.
                    Some(Reply::Error(e))
                        if e.code == ErrorCode::Clock as i32
                            && self.reading.is_some()
                            && dated.is_some_and(|dated| {
                                self.request_dates.was_refused(dated, clock_ms)
                            }) =>
                    {
                        let tries = dated.map_or(0, |dated| dated.tries + 1);
                        self.send_relayed(pending, request, tries);
                        Ok(())
                    }
                    Some(Reply::Error(e)) if self.goes_again(&pending, &request, &e) => {
                        self.ask_again(pending, request, e.message);
                        Ok(())
                    }
                    result => {
                        self.too_fast = (0, 0);
                        self.server_failed.retain(|(failed, _)| *failed != request);
                        if let (Some(Reply::Messages(came)), Request::GetHistory(asked)) =
                            (&result, &request)
                        {
                            self.no_longer_there(asked.channel, &asked.ids, came);
                        }
                        match result {
                            Some(Reply::Error(e)) => self.failed(pending, e),
                            Some(reply) => self.answered(pending, reply),
                            None => Err(ClientError::Malformed),
                        }
                    }
                }
            }
            // Nothing of the community is followed here.
            Some(Frame::Event(_)) if self.only_signs_in => Ok(()),
            Some(Frame::Event(e)) => {
                // A server the log no longer names as the hub is followed
                // only for log entries: messages, commits and the rest
                // come from the hub alone.
                if self.moved_away().is_some()
                    && !matches!(e.event, Some(pb::event::Event::EntryAppended(_)))
                {
                    return Ok(());
                }
                self.news();
                self.event(e.event);
                Ok(())
            }
            Some(Frame::FromHub(_) | Frame::RelayEnded(_)) | None => Err(ClientError::Malformed),
        }
    }

    // -- Requests -----------------------------------------------------------

    /// Queues a request; [`Engine::pump`] sends it within the rate.
    fn request(&mut self, pending: Pending, request: Request) {
        // A replica serves reads only, and is no place to write to, but
        // for a failover to it and the reports one gathers.
        let failover = matches!(&request, Request::SubmitEntry(s)
            if s.entry.as_ref().is_some_and(is_failover));
        if self.is_reading()
            && !failover
            && !matches!(
                request,
                Request::OpenSpace(_)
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
                    | Request::GatherReports(_)
                    | Request::LeaveReport(_)
            )
        {
            if let Pending::Upload { handle, .. } = pending {
                self.events.push(Event::UploadRefused {
                    handle,
                    message: READING.into(),
                });
            }
            return;
        }
        let at = self.asks_at(&pending, &request);
        self.queue.push_back((at, pending, request));
    }

    /// How long a request refused as too fast waits. What was refused with it
    /// waits as long; a text waiting to be sent puts no wait off.
    fn waits_for_its_turn(&mut self) -> u64 {
        if self.open_channel.is_some() {
            return LOOKED_AT_WAIT_MS;
        }
        let (times, until) = &mut self.too_fast;
        if self.now_ms >= *until {
            *times += 1;
            let texts = |o: &Outgoing| matches!(o, Outgoing::Text(_));
            let mut channels = self.channels.values();
            let sends = channels.any(|ch| ch.outbox.iter().any(texts));
            let doubled = RATE_LIMITED_WAIT_MS << (*times - 1).min(6);
            let most = if sends {
                RATE_LIMITED_WAIT_MS
            } else {
                RATE_LIMITED_MAX_WAIT_MS
            };
            *until = self.now_ms + doubled.min(most);
        }
        *until - self.now_ms
    }

    /// Which queued request goes next, if any may now. They go oldest first,
    /// but reads of channels' messages step back behind everything else: a
    /// start asks for some of every channel, and what was just written would
    /// wait for them all. One request in [`READS_ONE_IN`] is a read all the
    /// same, so that whoever adds many people still sees messages. Reads of
    /// the channel the person looks at come before the others', as do those
    /// an edit waits for.
    fn next_request(&self) -> Option<usize> {
        let uploading = self.uploading();
        let (mut other, mut wanted, mut read) = (None, None, None);
        for (i, (at, _, request)) in self.queue.iter().enumerate() {
            if *at > self.now_ms || (uploading && Self::in_parts(request)) {
                continue;
            }
            let first = match request {
                Request::GetHistory(g) if self.wants_reads(g.channel) => &mut wanted,
                Request::GetHistory(_) => &mut read,
                _ => &mut other,
            };
            first.get_or_insert(i);
            if other.is_some() && wanted.is_some() {
                break;
            }
        }
        let reads = wanted.or(read);
        if self.since_read + 1 >= READS_ONE_IN {
            reads.or(other)
        } else {
            other.or(reads)
        }
    }

    fn wants_reads(&self, channel: Id) -> bool {
        self.open_channel == Some(channel)
            || self.channels.get(&channel).is_some_and(|ch| {
                ch.asking_deletions
                    && matches!(ch.outbox.front(), Some(Outgoing::Text(t)) if t.edits().is_some())
            })
    }

    /// Sends queued requests as the rate allows ([`Engine::next_request`]).
    fn pump(&mut self) {
        self.statuses_due();
        self.sealing_tick();
        self.start_uploads();
        let elapsed = self.now_ms.saturating_sub(self.refilled_ms) as f64 / 1000.0;
        self.tokens = (self.tokens + elapsed * REQUESTS_PER_SECOND).min(REQUEST_BURST);
        self.refilled_ms = self.now_ms;
        while self.tokens >= 1.0 {
            let Some(i) = self.next_request() else {
                return;
            };
            let (_, pending, request) = self.queue.remove(i).expect("found above");
            self.tokens -= 1.0;
            self.since_read = match request {
                Request::GetHistory(_) => 0,
                _ => self.since_read.saturating_add(1),
            };
            self.keep(kept_for(&request));
            if self.relaying {
                if goes_by_relay(&request) {
                    self.send_relayed(pending, request, 0);
                } else {
                    let refused = pb::Error {
                        code: ErrorCode::Malformed.into(),
                        message: NOT_BY_RELAY.into(),
                        ..Default::default()
                    };
                    // Nothing came that could be wrong.
                    let _ = self.failed(pending, refused);
                }
                continue;
            }
            if let (true, Request::SubmitCommit(commit)) = (Self::in_parts(&request), &request) {
                let bytes = commit.encode_to_vec();
                self.send_part(Box::new((pending, request)), bytes, 0);
                continue;
            }
            let id = self.next_id;
            self.next_id += 1;
            if !self.route_sealed(id, &request) {
                self.out.push(
                    pb::ClientFrame {
                        request_id: id,
                        space: self.space,
                        request: Some(request.clone()),
                    }
                    .encode_to_vec(),
                );
            }
            self.requests.insert(id, (pending, request));
        }
    }

    /// Sends a request to the hub through the home ([`Engine::relay_through`]):
    /// signed for the hub, in a `ToHub` frame, or several carrying its
    /// parts when it passes the frame limit; answered once, whole. `tries`:
    /// how often it was refused for its date.
    fn send_relayed(&mut self, pending: Pending, request: Request, tries: u8) {
        let Some((hub, hub_space)) = self.reading.clone() else {
            return;
        };
        let id = self.next_id;
        self.next_id += 1;
        let dated = self.request_dates.next(self.clock_ms(), tries);
        self.relay_dated.insert(id, dated);
        let signed = self.keys.device.sign(
            Purpose::HubRequest,
            pb::HubRequest {
                hub,
                space: hub_space,
                frame: Some(pb::ClientFrame {
                    request_id: id,
                    space: hub_space,
                    request: Some(request.clone()),
                }),
                time: dated.at,
                nonce: moose_core::keys::random_bytes::<16>().to_vec(),
                device_key: self.keys.device.public().to_vec(),
            }
            .encode_to_vec(),
        );
        let frame = |to_hub: pb::ToHub| {
            pb::ClientFrame {
                request_id: id,
                space: self.space,
                request: Some(Request::ToHub(to_hub)),
            }
            .encode_to_vec()
        };
        if signed.encoded_len() + 64 <= MAX_WHOLE_FRAME_BYTES {
            let whole = frame(pb::ToHub {
                request: Some(signed),
                ..Default::default()
            });
            self.out.push(whole);
        } else {
            let bytes = signed.encode_to_vec();
            let count = bytes.len().div_ceil(COMMIT_PART_BYTES);
            let parts: Vec<Vec<u8>> = bytes
                .chunks(COMMIT_PART_BYTES)
                .enumerate()
                .map(|(i, part)| {
                    frame(pb::ToHub {
                        request: None,
                        part: part.to_vec(),
                        more: i + 1 < count,
                    })
                })
                .collect();
            self.out.extend(parts);
        }
        self.requests.insert(id, (pending, request));
    }

    /// Whether a commit in parts is being sent. A connection takes one at
    /// a time: the next waits until this one has sent its last part.
    fn uploading(&self) -> bool {
        self.requests
            .values()
            .any(|(pending, _)| matches!(pending, Pending::CommitPart { .. }))
    }

    /// Whether a request is too large for one frame and goes in parts:
    /// a commit whose frame, with a little for the framing around it,
    /// would pass the whole-frame limit.
    fn in_parts(request: &Request) -> bool {
        matches!(request, Request::SubmitCommit(c) if c.encoded_len() + 64 > MAX_WHOLE_FRAME_BYTES)
    }

    /// Sends part `index` of a commit sent in parts: the last part is
    /// answered for the whole, each other part's `Ok` sends the next.
    fn send_part(&mut self, whole: Box<(Pending, Request)>, bytes: Vec<u8>, index: usize) {
        let count = bytes.len().div_ceil(COMMIT_PART_BYTES).max(1);
        let last = index + 1 == count;
        let start = index * COMMIT_PART_BYTES;
        let part = bytes[start..(start + COMMIT_PART_BYTES).min(bytes.len())].to_vec();
        let id = self.next_id;
        self.next_id += 1;
        self.out.push(
            pb::ClientFrame {
                request_id: id,
                space: self.space,
                request: Some(Request::SubmitCommitPart(pb::SubmitCommitPart {
                    index: index as u32,
                    last,
                    bytes: part,
                })),
            }
            .encode_to_vec(),
        );
        let entry = if last {
            *whole
        } else {
            (
                Pending::CommitPart {
                    whole,
                    bytes,
                    index,
                },
                Request::SubmitCommitPart(Default::default()),
            )
        };
        self.requests.insert(id, entry);
    }

    fn fail(&mut self, channel: Option<Id>, message: impl Into<String>) {
        self.events.push(Event::Failed {
            channel,
            message: message.into(),
            unsent: None,
        });
    }

    fn challenged(&mut self, c: pb::Challenge) -> Result<(), ClientError> {
        // A signature names the server, so it can't be replayed to another.
        if c.server_name != self.server_name {
            return Err(ClientError::WrongServer {
                expected: self.server_name.clone(),
                got: c.server_name,
            });
        }
        let signature = self.keys.device.sign(
            Purpose::LoginChallenge,
            pb::LoginChallenge {
                nonce: c.nonce,
                server_name: c.server_name,
            }
            .encode_to_vec(),
        );
        self.request(
            Pending::Auth,
            Request::Auth(pb::Auth {
                identity_document: Some(self.keys.document.clone()),
                device_key: self.keys.device.public().to_vec(),
                challenge_signature: Some(signature),
                hidden: self.hidden_said().into(),
                // By `keep_open`, which the app calls then.
                says_got: true,
            }),
        );
        Ok(())
    }

    fn answered(&mut self, pending: Pending, reply: Reply) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Call(pending), reply) => {
                use call::{CallReply, PendingCall};
                let reply = match (pending, reply) {
                    (PendingCall::Token { channel }, Reply::VoiceToken(token)) => {
                        CallReply::Token { channel, token }
                    }
                    (PendingCall::Token { channel }, Reply::CallTicket(issued)) => {
                        CallReply::Ticket {
                            channel,
                            via: issued.via,
                            ticket: issued.ticket.ok_or(ClientError::Malformed)?,
                        }
                    }
                    (PendingCall::Keys { channel }, Reply::CallKeysSent(sent)) => {
                        CallReply::Keys { channel, sent }
                    }
                    (PendingCall::Presence, Reply::Ok(_)) | (PendingCall::Gone, _) => return Ok(()),
                    _ => return Err(ClientError::Malformed),
                };
                self.call_reply(reply);
            }
            (Pending::Auth, Reply::Ready(ready)) => self.ready(ready),
            (Pending::MoveSpace { from, space }, Reply::MoveState(m)) => {
                let stage = match pb::move_state::State::try_from(m.state) {
                    Ok(pb::move_state::State::Ready) => MoveStage::Ready,
                    Ok(pb::move_state::State::Moved) => MoveStage::Moved,
                    _ => MoveStage::Copying,
                };
                self.events.push(Event::MoveProgress {
                    from,
                    space,
                    stage,
                    to: m.space,
                })
            }
            (Pending::KeepReplica { from, space }, Reply::ReplicaState(r)) => {
                let stage = match pb::replica_state::State::try_from(r.state) {
                    Ok(pb::replica_state::State::Ready) => MoveStage::Ready,
                    Ok(pb::replica_state::State::Hub) => MoveStage::Moved,
                    _ => MoveStage::Copying,
                };
                self.events.push(Event::ReplicaProgress {
                    from,
                    space,
                    stage,
                    to: r.space,
                })
            }
            (Pending::GatherReports { since }, Reply::GatheredReports(g)) => {
                self.ask_copy_head(since, g.reports);
            }
            (Pending::CopyHead { since, reports }, Reply::Head(head)) => {
                self.sign_failover(since, reports, Some(&head));
            }
            (Pending::Split, Reply::Entries(e)) => self.split_read(Some(e)),
            (Pending::LeaveReport, Reply::Ok(_)) => {}
            (Pending::KeepOpen, _) => {}
            (Pending::TokensOverdue(asked), _) => self.tokens_unanswered(asked),
            (Pending::CreateSpace, Reply::SpaceCreated(created)) => {
                self.events.push(Event::SpaceCreated {
                    space: created.space,
                })
            }
            (Pending::Head, Reply::Head(head)) => self.admit_at(head),
            (Pending::Entries, Reply::Entries(e)) => self.entries(e),
            (Pending::Submit(entry), Reply::EntryAccepted(_)) => {
                self.submitting = false;
                self.retried = false;
                self.joins_waited = 0;
                self.races = 0;
                self.offered = None;
                self.news();
                let plain = self.submitted.take().map(|asked| asked.change);
                self.change_landed(&entry);
                if self.took_over_a_shorter_log(&entry) {
                    return Ok(());
                }
                let changed = self.take_entry(&entry);
                self.named_names_key(&entry, plain.as_ref());
                self.after_entry(changed);
            }
            (Pending::Relay(entry), Reply::EntryAccepted(_)) => self.relayed(&entry),
            (Pending::GiveBack, Reply::EntryAccepted(_)) => self.given_back(),
            (Pending::LostJoin, Reply::Entries(e)) => self.join_found(e),
            (Pending::OwnKeysHead, Reply::Head(head)) => self.give_own_keys(&head),
            (Pending::OwnKeys, Reply::EntryAccepted(_)) => self.look_for_join(),
            (Pending::Attestations, Reply::Attestations(a)) => self.stored_attestations(a),
            (Pending::Presence, Reply::Online(o)) => {
                // The server answers between events on this connection:
                // those before the answer are in it, later ones follow it.
                self.online = o
                    .identities
                    .iter()
                    .filter_map(|k| PublicKey::from_bytes(k).ok())
                    .collect();
                self.presence_known = true;
                self.online_changed();
                self.events.push(Event::CommunityChanged);
            }
            (
                Pending::Statuses {
                    after,
                    through,
                    held,
                },
                Reply::Statuses(s),
            ) => self.statuses_read(after, through, held, s),
            (Pending::Status { sealed, hidden }, Reply::StatusKept(kept)) => {
                self.status_kept(sealed, hidden, kept);
            }
            (Pending::Idle, Reply::Ok(_)) => {}
            (Pending::Voice, Reply::Voice(v)) => {
                // As for presence: events before the answer are in it.
                self.voice.clear();
                // A call that went on while away keeps its start; one that
                // ended is forgotten, and one begun meanwhile isn't dated.
                let mut started = std::mem::take(&mut self.call_started);
                for room in v.rooms {
                    self.voice_changed(room, false);
                }
                started.retain(|channel, _| self.voice.contains_key(channel));
                self.call_started = started;
                self.voice_known = true;
                self.events.push(Event::CommunityChanged);
            }
            (Pending::Attest(signed), Reply::Ok(_)) => self.attested(&signed),
            (Pending::Publish, Reply::Ok(_)) => self.newest_set_held(),
            (Pending::PublishIdentity, Reply::Ok(_)) => {}
            (Pending::Commits { slot, searching }, Reply::Commits(commits)) => {
                let moved = false;
                self.commits(slot, searching, CommitsPage { commits, moved })?;
            }
            (
                Pending::Welcome {
                    slot,
                    candidate,
                    rest,
                },
                Reply::Welcome(w),
            ) => {
                self.welcome(slot, candidate, rest, &w.welcome, &w.tree)?;
            }
            (Pending::Claim { slot, device }, Reply::KeyPackage(p)) => {
                self.claimed(slot, device, p.package)?;
            }
            (Pending::Claims { slot, devices }, Reply::KeyPackages(p)) => {
                let mut packages = p.packages.into_iter();
                for device in devices {
                    let package = packages.next().unwrap_or_default();
                    if package.is_empty() {
                        self.found_unclaimable(device, true);
                    }
                    self.claimed(slot, device, package)?;
                }
            }
            (Pending::Commit { slot }, Reply::CommitAccepted(_)) => {
                let s = self.slots.entry(slot).or_default();
                if let Some(group) = &mut s.group {
                    group.merge_own_commit(&self.device)?;
                }
                if let Some(previous) = s.previous.take() {
                    previous.delete(&self.device)?;
                }
                s.sent_commit = None;
                let started = std::mem::take(&mut s.unordered);
                self.own_change_ordered(slot, started);
                self.added_anew(slot);
                self.change_taken(slot);
                self.moved_on(slot);
                self.keep(Keep::Now);
                if started && self.is_bounded(slot) && self.sending(slot) {
                    // What waits goes at once: a member who ends each new
                    // group has heard of this one by now.
                    self.slots.entry(slot).or_default().again = false;
                    self.follow_log(slot)?;
                    self.sync_slot(slot);
                } else {
                    self.slots.entry(slot).or_default().busy = false;
                    self.sync_slot(slot);
                }
            }
            (
                Pending::Send {
                    channel,
                    slot,
                    hash,
                    paid,
                    repeat,
                    names_key,
                    send_id,
                    ..
                },
                Reply::MessageAccepted(a),
            ) => {
                let sealed = !paid.is_empty();
                let s = self.slots.entry(slot).or_default();
                (s.busy, s.left, s.moving) = (false, 0, 0);
                if self.answered_before(channel, &send_id) {
                    self.sync_slot(slot);
                    return Ok(());
                }
                self.news();
                self.moved_on(slot);
                self.server_clock.heard(a.server_time, self.now);
                if sealed
                    && let Some(Outgoing::Text(text)) =
                        self.channels.get(&channel).and_then(|ch| ch.outbox.front())
                {
                    let send_id = text.send_id;
                    self.sealed_accepted(&send_id);
                }
                // Slow mode counts what the server knows this member sent:
                // texts, which go signed in where it is on, and deletions.
                if self.channels.get(&channel).is_some_and(
                    |ch| matches!(ch.outbox.front(), Some(Outgoing::Text(t)) if t.deletes.is_empty() || !sealed),
                ) {
                    self.sent_at(channel, a.server_time);
                }
                let ch = self.channels.entry(channel).or_default();
                let sent = ch.outbox.pop_front();
                if let Some(Outgoing::Control(content)) = &sent {
                    self.said(channel, content, (a.id, a.server_time));
                }
                if let Some(id) = names_key {
                    self.told_names_key(slot, id);
                }
                // One named since that was sealed is still to be told.
                self.tell_in(slot);
                if let Some(Outgoing::Text(text)) = &sent {
                    self.done_with(channel, text);
                    self.wrote(channel, text);
                    for file in text.files() {
                        self.secret_done(&file.blob);
                    }
                    if !a.deleted.contains(&a.id) {
                        self.name_in_deletion(channel, text, a.id, sealed, !repeat);
                    }
                }
                let ch = self.channels.entry(channel).or_default();
                if let Some(Outgoing::Pins(content)) = &sent
                    && ch.seen.insert(a.id)
                    && let Some(pb::content::Kind::Pins(list)) = &content.kind
                {
                    let me = self.keys.identity.public();
                    self.pins_seen(channel, a.id, me, list);
                }
                if let Some(Outgoing::Text(queued)) = &sent
                    && let Some(&(id, _)) = queued.deletes.first()
                {
                    let left = queued.deletes.iter().any(|(id, _)| !a.deleted.contains(id));
                    if left {
                        self.events.push(Event::DeletionKept { channel, id });
                    }
                    let deletes = queued.deletes.clone();
                    self.forget_sent(channel, &deletes[0].1);
                    let me = self.identity();
                    for &(id, of) in deletes.iter().filter(|(id, _)| a.deleted.contains(id)) {
                        self.heard_deletion(channel, a.id, (id, of), &me);
                    }
                    self.own_deleted(channel, |id| deletes.iter().any(|(of, _)| *of == id));
                }
                if let Some(Outgoing::Text(queued)) = &sent
                    && queued.deletes.is_empty()
                    && self.channels[&channel].seen.contains(&a.id)
                {
                    let reference = self.reference_of(queued);
                    self.events.push(Event::Stored { channel, reference });
                }
                // Stored by an earlier try, whose answer didn't arrive, and
                // deleted since: never sent again, and shown no more.
                let deleted = a.deleted.contains(&a.id);
                if let Some(Outgoing::Text(queued)) = &sent
                    && !deleted
                {
                    self.note_sent(channel, a.id, queued);
                    if repeat {
                        self.was_there(channel, a.id, queued);
                    }
                }
                let ch = self.channels.entry(channel).or_default();
                if let Some(Outgoing::Text(queued)) = sent
                    && !ch.seen.contains(&a.id)
                {
                    // Shown from here only where this try is what's
                    // stored: an earlier one has another envelope, and
                    // perhaps other uploads of the same files.
                    if !repeat || deleted {
                        ch.seen.insert(a.id);
                    }
                    if repeat && !deleted {
                        ch.late.insert(a.id);
                        self.ask_late(channel);
                    } else if let Some(shown) = rich::shown(&queued.content) {
                        let at = Sent {
                            channel,
                            id: a.id,
                            sender: self.keys.identity.public(),
                            device: self.keys.device.public(),
                            sent_at: self.now,
                            server_time: a.server_time,
                            disappears_after: queued.stays(self.now).unwrap_or(0),
                            nonce: queued.send_id.to_vec(),
                            hash,
                        };
                        let mut message = Message::new(at, shown, false);
                        message.server_knows = !sealed;
                        if matches!(message.kind, rich::Kind::Text) {
                            message.profile_key = self.profile_key.clone();
                            message.thread = queued.thread();
                            message.title = queued.title().to_owned();
                            if let Some(pb::content::Kind::Text(t)) = &queued.content.kind {
                                let me = self.identity();
                                message.webhook =
                                    self.webhook_shown(channel, &me, t, a.server_time);
                                message.webhook_gone =
                                    t.webhook.is_some() && message.webhook.is_none();
                                message.command.clone_from(&t.command);
                                message.first_sent_at = t.first_sent_at;
                            }
                        }
                        self.seen_from(&message.sender);
                        self.events.push(Event::Message(Box::new(message)));
                    }
                    if deleted {
                        // Shown first, so the app's copy waiting to be sent
                        // goes with it.
                        self.events
                            .push(Event::MessageDeleted { channel, id: a.id });
                    }
                    if queued.relay.is_some() {
                        self.relayed_one();
                    }
                }
                self.sync_slot(slot);
            }
            (Pending::WebhookPosts, Reply::WebhookPosts(p)) => self.take_posts(p.posts),
            (Pending::Tokens, Reply::SendTokens(t)) => self.tokens_came(t),
            (Pending::HostState | Pending::AskHost, Reply::HostState(h)) => {
                self.events.push(Event::HostState(h));
            }
            (Pending::LogAhead, Reply::Entries(e)) => self.looked_ahead(e),
            (Pending::LeftSegments { slot, channel, .. }, Reply::Segments(mut list)) => {
                list.segments.retain(|s| s.channel == channel);
                self.place(slot, &list.segments);
                self.hand_on_left(slot);
                self.settled_before_switch();
            }
            (Pending::Segments { slot, page, .. }, Reply::Segments(list)) => {
                if let Some(s) = self.slots.get_mut(&slot) {
                    s.segments_failed = 0;
                }
                self.segments(slot, &list.segments, page)?;
            }
            (Pending::Lease { slot, head }, Reply::CommitLease(_)) => {
                // Synced again from the start: the group and log may have
                // moved while the claim was under way.
                let s = self.slots.entry(slot).or_default();
                s.lease = Some(head);
                s.again = true;
                self.idle(slot);
            }
            (Pending::RestartLease { slot }, Reply::CommitLease(lease)) => {
                self.restart_claimed(slot, &lease);
            }
            (Pending::Groups, Reply::Groups(groups)) => self.named(groups),
            (Pending::Upload { handle, .. }, Reply::UploadReady(u)) => {
                self.uploaded(&u.blob, u.attach_secret.clone());
                self.events.push(Event::UploadReady {
                    handle,
                    blob: u.blob,
                    token: u.token,
                    attach_secret: u.attach_secret,
                });
            }
            (Pending::RemoveUpload, Reply::Ok(_)) => {}
            (Pending::SetWake | Pending::AddAnew, Reply::Ok(_)) => {}
            (Pending::ReportKey, Reply::Ok(_)) => {}
            (Pending::Reports, Reply::Reports(r)) => self.reports(r.reports),
            (Pending::CloseReport, Reply::Ok(_)) => self.fetch_reports(true),
            (Pending::ReportMessage(filing), Reply::Messages(m)) => {
                self.report_message(filing, m.messages);
            }
            (Pending::ReportKeys(filing, sealed), Reply::ReportKeys(k)) => {
                self.report_to(filing, sealed, k.keys);
            }
            (
                Pending::Report {
                    channel,
                    message,
                    reached,
                    moderators,
                },
                Reply::Ok(_),
            ) => self.events.push(Event::Reported {
                channel,
                message,
                reached,
                moderators,
            }),
            (Pending::History { channel, back }, Reply::Messages(m)) => match back {
                Some(back) => self.read_back(channel, m, back),
                None => {
                    self.history(channel, m.messages);
                }
            },
            (Pending::Posts { channel, before }, Reply::Messages(m)) => {
                self.posts_page(channel, before, m);
            }
            (
                Pending::Thread {
                    channel,
                    root,
                    before,
                },
                Reply::Messages(m),
            ) => self.thread_page(channel, root, before, m.messages),
            (Pending::Numbers { channel, ask }, Reply::Messages(m)) => {
                self.numbers_looked_at(channel, ask, &m.messages);
            }
            (Pending::ControlRows { channel }, Reply::Messages(m)) => {
                let ch = self.channels.entry(channel).or_default();
                let more = m.messages.len() >= BACK_PAGE as usize;
                ch.stays.rows_read(&m.messages, more);
                self.read_page(channel, m.messages);
            }
            (
                Pending::Deletions {
                    channel,
                    after,
                    stuck,
                    from,
                },
                Reply::Messages(m),
            ) => self.deletions(channel, m.messages, after, stuck, from),
            (Pending::PinLists { channel, page }, Reply::Messages(m)) => {
                // A full page with none that counts: read further back.
                let full = m.messages.len() >= PIN_PAGE as usize;
                let oldest = m.messages.iter().map(|m| m.id).min();
                let read = self.history(channel, m.messages);
                let (counted, unopened) = (read.pins_counted, read.unopened);
                if counted || unopened {
                    // Shown, or older than the list shown; or a list this
                    // device can't open yet, read again once a keyring
                    // opens it.
                } else if full
                    && page < PIN_PAGES
                    && let Some(before) = oldest
                {
                    self.ask_pins(channel, before, page + 1);
                } else {
                    // Read back as far as lists are read, and none counts:
                    // the channel pins nothing yet.
                    let ch = self.channels.entry(channel).or_default();
                    if ch.pins.is_none() {
                        ch.pins = Some((0, Vec::new()));
                        self.events.push(Event::Pins {
                            channel,
                            pins: Vec::new(),
                            by: None,
                            id: 0,
                        });
                    }
                }
            }
            (
                Pending::KeyringClaim {
                    channel,
                    message,
                    answer,
                    ..
                },
                Reply::Ok(_),
            ) => {
                let ch = self.channels.entry(channel).or_default();
                ch.late_answers.drop_request(message);
                ch.outbox.push_back(Outgoing::Control(*answer));
                self.sync_channel(channel);
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    fn failed(&mut self, pending: Pending, e: pb::Error) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            // Taken as the whole commit's before reaching here.
            Pending::CommitPart { .. } => {}
            // Removed since it signed in, by a change it didn't hear of or
            // couldn't follow: no server gives it that one any more.
            Pending::Entries
                if code == ErrorCode::NotAMember
                    && self.member
                    && self.community.is_some()
                    && !self.join_lost() =>
            {
                self.fetching_entries = false;
                self.no_longer_member();
            }
            Pending::Entries => {
                self.fetching_entries = false;
                self.fail(None, e.message);
                self.entries_failed_for_catch_up();
                self.giving_look_failed();
                self.attestations_failed();
            }
            Pending::CreateSpace => self.events.push(Event::SpaceRefused { message: e.message }),
            Pending::MoveSpace { .. } => self.events.push(Event::MoveRefused {
                message: e.message,
                again: false,
            }),
            Pending::KeepReplica { from, space } => self.events.push(Event::ReplicaRefused {
                from,
                space,
                message: e.message,
            }),
            // A server that gathers none (an older version, say): the
            // failover carries this member's report alone.
            Pending::GatherReports { since } => self.ask_copy_head(since, Vec::new()),
            Pending::CopyHead { since, reports } => self.sign_failover(since, reports, None),
            Pending::Split if matches!(code, ErrorCode::NotAMember | ErrorCode::Banned) => {
                self.split_kept_from_me();
            }
            Pending::Split => self.split_read(None),
            // Left again with the next round; a failover elsewhere then
            // counts this member's report only if it was left before.
            Pending::LeaveReport => {}
            // The next one is sent a minute later.
            Pending::KeepOpen => {}
            Pending::TokensOverdue(asked) => self.tokens_unanswered(asked),
            // The home or the hub refused the relay: the app reaches the
            // hub another way.
            Pending::Auth if self.relaying => self.relay_ended(e.message),
            // Being moved here: opened once its move lands.
            Pending::Auth if code == ErrorCode::SpaceMoving => {
                let at = self.now_ms + MOVING_RETRY_MS;
                self.moving_tries = self.moving_tries.saturating_add(1);
                if self.moving_tries == LEFT_TRIES {
                    self.fail(None, STILL_MOVING);
                }
                self.queue
                    .push_back((at, Pending::Auth, Request::OpenSpace(pb::OpenSpace {})));
            }
            Pending::Submit(entry) if matches!(open_change(&entry), Some(Change::HubMove(_))) => {
                self.submitting = false;
                self.retried = false;
                self.fail_over_again(&entry);
                self.events.push(Event::MoveRefused {
                    message: e.message,
                    again: code == ErrorCode::SpaceMoving || code == ErrorCode::StaleHead,
                });
                self.submit_next();
            }
            Pending::Upload { handle, sealed } => {
                if !sealed.is_some_and(|upload| self.sealed_upload_refused(*upload, code)) {
                    self.events.push(Event::UploadRefused {
                        handle,
                        message: e.message,
                    });
                }
            }
            // The sweep deletes it either way.
            Pending::RemoveUpload => {}
            // Asked again later, also of an older server, which may be a
            // newer one by then.
            Pending::AddAnew => {}
            // A server that doesn't take it (an older one) gives this
            // device no wakes until it connects again.
            Pending::SetWake => self.events.push(Event::WakeRefused {
                message: e.message,
                again: matches!(code, ErrorCode::SpaceMoved | ErrorCode::SpaceMoving),
            }),
            // Sent again on the next connection.
            Pending::ReportKey => {}
            Pending::Reports | Pending::CloseReport => self.fail(None, e.message),
            Pending::ReportMessage(moderation::Filing { channel, .. })
            | Pending::ReportKeys(moderation::Filing { channel, .. }, _)
            | Pending::Report { channel, .. } => self.fail(Some(channel), e.message),
            // Asked again at the next post's notice or sign-in.
            Pending::WebhookPosts => self.asking_posts = false,
            Pending::Auth if code == ErrorCode::DeviceRevoked => {
                self.fetching_entries = false;
                // What leaves it out, for the app to look into.
                if let Some(document) = e.newest_document {
                    self.offer_document(document);
                }
                self.events.push(Event::DeviceRevoked);
                self.fail(None, e.message);
            }
            // A community moved before this device joined it: joined at
            // its hub instead, with the same invite.
            Pending::Head | Pending::Submit(_)
                if code == ErrorCode::SpaceMoved && !self.member && !e.moved_domain.is_empty() =>
            {
                self.submitting = false;
                self.events.push(Event::JoinMoved {
                    domain: e.moved_domain,
                    space: e.moved_space,
                });
            }
            Pending::Auth | Pending::Head | Pending::Publish => {
                if matches!(pending, Pending::Publish) {
                    // Nobody can let this device in without them: they go
                    // again once it is in step the next time.
                    self.published = false;
                    self.packages_dated = None;
                }
                self.fetching_entries = false;
                self.fail(None, e.message);
            }
            Pending::Submit(entry) => {
                self.submitting = false;
                if matches!(
                    open_change(&entry),
                    Some(
                        Change::Found(_)
                            | Change::Join(_)
                            | Change::UpdateIdentity(_)
                            | Change::RotateIdentity(_)
                    )
                ) {
                    // The key packages it carried were never stored.
                    self.published = false;
                }
                // An identity update meeting another entry is caught up
                // and tried again for as long as entries keep landing first
                // (devices of one identity race to list each other); once
                // the log holds its document, it is dropped (submit_next).
                // A join is signed again on the new head in the same way.
                let tries = match open_change(&entry) {
                    Some(Change::UpdateIdentity(_)) if self.member => IDENTITY_RACES,
                    Some(Change::Join(_) | Change::RotateIdentity(_)) if !self.member => {
                        ADMISSION_RACES
                    }
                    _ => 0,
                };
                // The log may end at a change dated later than this device's
                // clock says, which only its members know.
                let early = code == ErrorCode::EntryRefused
                    && tries == ADMISSION_RACES
                    && !std::mem::replace(&mut self.joins_late, true);
                // Nor may that be late enough, for some seconds.
                let still_early = !early
                    && code == ErrorCode::EntryRefused
                    && tries == ADMISSION_RACES
                    && e.message
                        .contains(&EntryError::TimeWentBackwards.to_string());
                if still_early && self.joins_waited < JOINS_AGAIN {
                    self.joins_waited += 1;
                    self.submitted = None;
                    self.queue.push_back((
                        self.now_ms + JOINS_AGAIN_MS,
                        Pending::Head,
                        Request::GetHead(self.head_request()),
                    ));
                    return Ok(());
                }
                self.joins_waited = 0;
                let racing = early || code == ErrorCode::StaleHead && self.races < tries;
                self.races = if racing { self.races + 1 } else { 0 };
                let submitted = self.submitted.take();
                if let Some(Change::LostBranch(lost)) = open_change(&entry) {
                    let mut lost_at = lost.entries.iter().filter_map(decode_entry);
                    let ahead = lost_at.any(|e| e.created_at > self.now);
                    if code == ErrorCode::RateLimited || ahead && code == ErrorCode::NotPermitted {
                        self.carries_later(lost, ahead.then_some(e.message));
                        return Ok(());
                    }
                    if code == ErrorCode::NotPermitted {
                        self.carries_never(e.message);
                        return Ok(());
                    }
                }
                let submitted = match submitted {
                    // Another entry has its place: the log says what became
                    // of a person's change.
                    Some(asked) if asked.made.is_some() && code == ErrorCode::StaleHead => {
                        self.unanswered_refused(&entry, asked);
                        return Ok(());
                    }
                    other => other,
                };
                let deletes = open_change(&entry)
                    .as_ref()
                    .and_then(taken_over::deleted_by);
                if let (ErrorCode::NotFound, Some((channel, id))) = (code, deletes) {
                    self.retried = false;
                    self.nothing_to_delete(channel, id);
                    self.submit_next();
                    return Ok(());
                }
                let ends_tokens = |a: &Asked| renewing::only_renews(&a.change);
                if submitted.as_ref().is_some_and(ends_tokens) {
                    // Nobody asked for it, so nobody is told.
                    self.renewing_over();
                    self.retried = false;
                    if code == ErrorCode::StaleHead {
                        self.fetch_entries();
                    } else {
                        self.submit_next();
                    }
                    return Ok(());
                }
                if submitted.as_ref().is_some_and(|a| only_binds(&a.change)) {
                    self.retried = false;
                    if code == ErrorCode::StaleHead {
                        // Another entry landed first.
                        self.plan_binding();
                        self.fetch_entries();
                    } else {
                        self.binding_refused();
                        self.submit_next();
                    }
                    return Ok(());
                }
                let renews = |a: &Asked| self.renews_names_key(&a.change);
                if submitted.as_ref().is_some_and(renews) {
                    if self.names_keys.roots().is_empty() {
                        self.not_named_anew(code == ErrorCode::StaleHead);
                        return Ok(());
                    }
                    // Another entry landed first, or this server takes none
                    // like it: nobody asked for it, so nobody is told.
                    self.retried = false;
                    if code == ErrorCode::StaleHead {
                        self.fetch_entries();
                    } else {
                        self.submit_next();
                    }
                    return Ok(());
                }
                let submitted = submitted.or_else(|| open_change(&entry).map(Asked::from));
                let refused = submitted.clone();
                // A server that shows it as taken isn't sent another.
                let made = submitted.as_ref().is_some_and(|a| a.made.is_some());
                let seen = made && self.is_in_the_log(&entry);
                let change =
                    submitted.filter(|_| self.member && !seen && (!self.retried || racing));
                if let (Some(change), ErrorCode::EntryRefused | ErrorCode::StaleHead) =
                    (change, code)
                {
                    // Perhaps another entry landed first: catch up, then
                    // sign it once more on top of the new head.
                    self.signs_anew(&entry, change);
                    self.fetch_entries();
                } else if racing {
                    // Another entry landed between the head and the join.
                    self.request(Pending::Head, Request::GetHead(self.head_request()));
                } else {
                    let again = std::mem::take(&mut self.retried);
                    if self.member {
                        if let Some((channel, id)) = deletes.filter(|_| refuses_for_good(code))
                            && self.stays_undeleted(channel, id)
                        {
                            self.events.push(Event::DeletionRefused {
                                channel,
                                id,
                                message: e.message,
                                ask: false,
                            });
                            self.submit_next();
                            return Ok(());
                        }
                        let anew = code == ErrorCode::Clock && !again && !seen;
                        self.change_refused_for_good(&entry, refused, anew, e.message);
                        return Ok(());
                    }
                    self.changes.clear();
                    let admission = matches!(
                        open_change(&entry),
                        Some(Change::Join(_) | Change::Found(_) | Change::RotateIdentity(_))
                    );
                    if admission {
                        let rotating =
                            matches!(open_change(&entry), Some(Change::RotateIdentity(_)));
                        let message = if code == ErrorCode::StaleHead && rotating {
                            "Many changes reached this server at once. Try changing keys again."
                                .into()
                        } else if code == ErrorCode::StaleHead {
                            // The server's own text promises a retry.
                            "Many changes reached this server at once. Try joining again.".into()
                        } else {
                            e.message
                        };
                        self.events.push(Event::AdmissionRefused { message });
                    } else {
                        self.fail(None, e.message);
                    }
                }
            }
            Pending::Commits { slot, .. } => {
                self.idle(slot);
                self.group_refused(slot, code, e.message);
            }
            // The slot isn't busy with it: another step may be under way.
            // Of a channel closed to this member the log tells.
            Pending::History { channel, back } => {
                if code != ErrorCode::NotPermitted || self.can_read(channel) {
                    self.fail(Some(channel), e.message);
                }
                if back.is_some() {
                    self.newest_was_read(channel, true, false);
                }
            }
            Pending::Posts { channel, before } => self.events.push(Event::PostsRead {
                channel,
                before,
                next: None,
                posts: Vec::new(),
            }),
            Pending::Thread {
                channel,
                root,
                before,
            } => self.events.push(Event::ThreadRead {
                channel,
                root,
                before,
                next: None,
                ids: Vec::new(),
                had: Vec::new(),
            }),
            Pending::Numbers { channel, .. } => self.newest_was_read(channel, true, false),
            // Asked for again on the next connection.
            Pending::PinLists { .. } | Pending::ControlRows { .. } => {}
            Pending::Deletions { channel, from, .. } => {
                if from.is_none() {
                    self.deletions_answered(channel);
                }
            }
            Pending::Welcome {
                slot,
                candidate,
                rest,
            } => {
                if code == ErrorCode::NotFound {
                    let s = self.slots.entry(slot).or_default();
                    s.no_welcome.insert((candidate.group, candidate.epoch));
                }
                self.try_welcomes(slot, rest);
            }
            Pending::Relay(entry) => self.relay_refused(&entry, code),
            Pending::GiveBack => self.give_back_refused(code),
            Pending::LostJoin => self.join_still_lost(),
            Pending::OwnKeysHead | Pending::OwnKeys => self.look_for_join(),
            // Asked again on the next connection; a refused attestation is
            // made again at the next hourly one or on reconnecting.
            Pending::Attestations => self.attestations_failed(),
            // Made again in an hour.
            Pending::Attest(_) => {}
            // Shown as offline until the next connection asks again.
            Pending::Presence => {}
            // Not this server's owner, or a server that doesn't tell.
            Pending::HostState => {}
            Pending::AskHost => self.fail(None, e.message),
            Pending::Statuses { .. } => self.statuses_refused(code),
            Pending::Status { .. } => self.status_refused(code),
            // Told again when it changes, or on the next connection.
            Pending::Idle => {}
            // Shown as empty until the next connection asks again.
            Pending::Voice => {}
            // Each server also takes the document at sign-in and from the
            // log's entries; a refused push loses nothing.
            Pending::PublishIdentity => {}
            // Another reader answers it (ALREADY_DONE), or the request is
            // gone: nothing for this device to do, unless the request was
            // asked again and the claim may be held by a member it names.
            Pending::KeyringClaim {
                channel,
                message,
                asker,
                answer,
                unclaimed,
            } => {
                let ch = self.channels.entry(channel).or_default();
                let taken = code == ErrorCode::AlreadyDone;
                if taken && unclaimed {
                    ch.late_answers.drop_request(message);
                    ch.outbox.push_back(Outgoing::Control(*answer));
                    self.sync_channel(channel);
                } else {
                    if taken {
                        ch.late_answers.refused(message, self.now_ms);
                    } else {
                        ch.late_answers.drop_request(message);
                    }
                    self.answered.take_back(&asker, channel);
                }
            }
            Pending::Claim { slot, device } => {
                self.found_unclaimable(device, code == ErrorCode::NotFound);
                self.claimed(slot, device, Vec::new())?;
            }
            // Refused for what it asks, so one by one they would be too: all
            // are asked for together again.
            Pending::Claims { slot, .. } => {
                if let Some(s) = self.slots.get_mut(&slot) {
                    s.claims.clear();
                }
                if self.slots.get(&slot).is_some_and(|s| s.unordered) {
                    self.drop_unordered(slot)?;
                }
                let s = self.slots.entry(slot).or_default();
                s.turn_at = Some(self.now_ms + CLAIMS_AGAIN_MS);
                self.idle(slot);
            }
            Pending::Call(call::PendingCall::Presence | call::PendingCall::Gone) => {}
            Pending::Call(call::PendingCall::Token { channel }) => {
                self.call_reply(call::CallReply::JoinRefused { channel, error: e })
            }
            Pending::Call(call::PendingCall::Keys { channel }) => {
                self.call_reply(call::CallReply::KeysRefused { channel, error: e })
            }
            // It may have been ordered all the same: the group's commits say,
            // as after a lost connection.
            Pending::Commit { slot }
                if matches!(code, ErrorCode::Internal | ErrorCode::Unavailable) =>
            {
                self.slots.entry(slot).or_default().busy = false;
                self.refused_as_behind(slot);
            }
            Pending::Commit { slot } => {
                let s = self.slots.entry(slot).or_default();
                s.sent_commit = None;
                let head = s.group.as_ref().and_then(Group::head);
                let follows = head.filter(|_| !s.unordered).map(|h| h.sequence);
                if let Some(group) = &mut s.group {
                    group.discard_own_commit(&self.device)?;
                    self.keep(Keep::Now);
                }
                let s = self.slots.entry(slot).or_default();
                if s.unordered {
                    // Another commit was ordered first.
                    self.drop_unordered(slot)?;
                }
                self.slots.entry(slot).or_default().busy = false;
                match code {
                    ErrorCode::StaleEpoch | ErrorCode::StaleHead => {
                        if code == ErrorCode::StaleHead {
                            self.fetch_entries();
                        }
                        self.refused_as_behind(slot);
                    }
                    ErrorCode::RateLimited => {
                        let at = self.now_ms + u64::from(e.wait_ms).min(NOT_BEFORE_MOST_MS);
                        // One that followed an entry is told to wait once that
                        // allowance is used up as well.
                        let newest = self.slot_newest(slot);
                        let until = if follows.is_some_and(|head| head < newest) {
                            u64::MAX
                        } else {
                            newest
                        };
                        let s = self.slots.entry(slot).or_default();
                        s.not_before = Some((at, until));
                        s.turn_at = Some(at);
                        self.idle(slot);
                    }
                    // Looked at again once the move is through.
                    ErrorCode::SpaceMoving | ErrorCode::SpaceMoved => self.offer_later(slot),
                    _ => {
                        self.idle(slot);
                        self.fail(Some(self.lead(slot)), e.message);
                    }
                }
            }
            Pending::Tokens => self.tokens_refused(code),
            Pending::Send { channel, slot, .. } if self.slowed(&pending, &e) => {
                let s = self.slots.entry(slot).or_default();
                (s.busy, s.left) = (false, 0);
                self.held_by_slow_mode(channel, e.slow_mode_seconds.into());
                let ch = self.channels.entry(channel).or_default();
                if let Some(Outgoing::Text(text)) = ch.outbox.pop_front() {
                    self.give_back_slowed(channel, &text, e.message);
                }
                self.sync_slot(slot);
            }
            Pending::Send {
                channel,
                slot,
                paid,
                repeat,
                send_id,
                ..
            } => {
                if self.answered_before(channel, &send_id) {
                    self.idle(slot);
                    return Ok(());
                }
                if let Some(content) = self.take_telling(channel) {
                    // Made anew for each try.
                    let moving = matches!(code, ErrorCode::SpaceMoving | ErrorCode::SpaceMoved);
                    let behind = matches!(code, ErrorCode::StaleEpoch | ErrorCode::GroupBehind);
                    self.unsaid(channel, &content, moving || behind);
                    self.slots.entry(slot).or_default().busy = false;
                    match () {
                        () if behind => self.refused_as_behind(slot),
                        () if moving => self.offer_later(slot),
                        () => self.sync_slot(slot),
                    }
                    return Ok(());
                }
                // This try isn't stored; one before it may be.
                if let Some(Outgoing::Text(text)) = self
                    .channels
                    .get_mut(&channel)
                    .and_then(|ch| ch.outbox.front_mut())
                {
                    text.tried = repeat;
                }
                // Tokens that went stale, or a message the server takes
                // only signed in: the text stays queued and goes again.
                let deletion = matches!(
                    self.channels.get(&channel).and_then(|ch| ch.outbox.front()),
                    Some(Outgoing::Text(t)) if !t.deletes.is_empty()
                );
                let again = !paid.is_empty()
                    && if deletion {
                        self.sealed_deletion_refused(channel, code)
                    } else {
                        self.sealed_refused(channel, &paid, code)
                    };
                let s = self.slots.entry(slot).or_default();
                s.busy = false;
                if again || matches!(code, ErrorCode::StaleEpoch | ErrorCode::GroupBehind) {
                    // It would go again, but where to?
                    self.give_up_unreadable();
                }
                let front = self.channels.get(&channel).and_then(|ch| ch.outbox.front());
                let keys = matches!(front, Some(Outgoing::Control(_)));
                let refused = !again && code == ErrorCode::NotPermitted;
                let unlisted = !self.log_lists_this_device() && self.reads_texts(channel);
                let asks = refused && !unlisted && self.asks_the_log(channel, &send_id);
                let s = self.slots.entry(slot).or_default();
                match code {
                    _ if again => {
                        s.again = true;
                        self.sync_slot(slot);
                    }
                    // The group moved or must follow the log first; the
                    // text stays queued and is sealed again.
                    ErrorCode::StaleEpoch | ErrorCode::GroupBehind => {
                        self.refused_as_behind(slot);
                    }
                    // Still on its way here.
                    ErrorCode::SpaceMoving => self.offer_later(slot),
                    // Somebody waits for these keys, or to be given them.
                    ErrorCode::Internal | ErrorCode::Unavailable if keys && s.left < KEYS_TRIES => {
                        s.left += 1;
                        s.turn_at = Some(self.now_ms + MOVING_RETRY_MS);
                        self.idle(slot);
                    }
                    ErrorCode::SpaceMoved if s.left < LEFT_TRIES => {
                        s.left += 1;
                        self.offer_later(slot);
                    }
                    // Refused for this device alone, which the log doesn't
                    // list for now: it goes once the log does.
                    ErrorCode::NotPermitted if unlisted => {
                        self.idle(slot);
                        self.look_unlisted();
                    }
                    // The log may say why, and not have come yet: it decides
                    // whether the text waits or is given back.
                    ErrorCode::NotPermitted if asks => {
                        self.idle(slot);
                        self.fetch_entries();
                    }
                    _ => {
                        s.left = 0;
                        let ch = self.channels.entry(channel).or_default();
                        match ch.outbox.front() {
                            Some(Outgoing::Text(t))
                                if code == ErrorCode::NotFound && !t.deletes.is_empty() =>
                            {
                                if let Some(Outgoing::Text(text)) = ch.outbox.pop_front() {
                                    self.nothing_deleted(channel, &text);
                                }
                            }
                            Some(Outgoing::Text(_)) => {
                                if let Some(Outgoing::Text(text)) = ch.outbox.pop_front() {
                                    self.give_up_text(channel, &text, e.message);
                                    if e.files_missing
                                        && let Some(Event::Failed {
                                            unsent: Some(unsent),
                                            ..
                                        }) = self.events.last_mut()
                                    {
                                        unsent.files_missing = true;
                                    }
                                    if let Some(&(id, _)) = text.deletes.first()
                                        && refuses_for_good(code)
                                    {
                                        self.stays_undeleted(channel, id);
                                    }
                                    if text.relay.is_some() {
                                        self.relayed_one();
                                    }
                                }
                            }
                            Some(Outgoing::Pins(_)) => {
                                ch.outbox.pop_front();
                                self.fail(Some(channel), e.message);
                            }
                            // A refused keyring message is dropped, as
                            // before: the texts behind it still go.
                            Some(Outgoing::Control(content)) => {
                                let content = content.clone();
                                ch.outbox.pop_front();
                                self.unsaid(channel, &content, false);
                            }
                            Some(Outgoing::NamesKey) => {
                                ch.outbox.pop_front();
                                self.names_key_untold(slot);
                            }
                            None => {}
                        }
                        self.sync_slot(slot);
                    }
                }
            }
            Pending::LogAhead => self.settled_before_switch(),
            Pending::LeftSegments {
                slot,
                channel,
                tries,
            } => {
                let failed = matches!(code, ErrorCode::Internal | ErrorCode::Unavailable);
                match SEGMENTS_FAILED_WAITS_MS.get(tries).filter(|_| failed) {
                    Some(wait) => self.queue.push_back((
                        self.now_ms + wait,
                        Pending::LeftSegments {
                            slot,
                            channel,
                            tries: tries + 1,
                        },
                        Request::GetSegments(pb::GetSegments { channel, group: 0 }),
                    )),
                    None => self.settled_before_switch(),
                }
            }
            // The server failed at it: asked again a few times, as following
            // the group without an answer loses the keys it would bring.
            Pending::Segments { slot, of, page }
                if matches!(code, ErrorCode::Internal | ErrorCode::Unavailable)
                    && self
                        .slots
                        .get(&slot)
                        .is_some_and(|s| s.segments_failed < SEGMENTS_FAILED_WAITS_MS.len()) =>
            {
                let (channel, group) = of.map_or_else(|| (self.lead(slot), slot), |c| (c, 0));
                let s = self.slots.get_mut(&slot).expect("checked above");
                let at = self.now_ms + SEGMENTS_FAILED_WAITS_MS[s.segments_failed];
                s.segments_failed += 1;
                self.queue.push_back((
                    at,
                    Pending::Segments { slot, of, page },
                    Request::GetSegments(pb::GetSegments { channel, group }),
                ));
            }
            // The group is followed all the same, without the keys the answer
            // would have brought.
            Pending::Segments { slot, of, page } => {
                let waiting = of.is_some() || page.is_some();
                if of.is_none() {
                    self.group_refused(slot, code, e.message);
                }
                if waiting {
                    self.after_segments(slot, page)?;
                } else {
                    self.idle(slot);
                }
            }
            Pending::Lease { slot, head } => match code {
                // Another device holds the change, or made it: the sync
                // fetches a commit made, and the claim is tried for again.
                ErrorCode::AlreadyDone => {
                    let until = self.now_ms + LEASE_AGAIN_MS;
                    let s = self.slots.entry(slot).or_default();
                    s.lease_held_until = Some(until);
                    s.again = true;
                    self.idle(slot);
                }
                // Newer entries came while the claim was under way. The server
                // takes the change this device had its turn for all the same:
                // it is made without the claim, or whoever joins would wait
                // for as long as others keep joining.
                ErrorCode::StaleHead => {
                    let s = self.slots.entry(slot).or_default();
                    s.lease = Some(head);
                    s.again = true;
                    self.idle(slot);
                    self.fetch_entries();
                }
                _ => {
                    self.idle(slot);
                    self.group_refused(slot, code, e.message);
                }
            },
            // A server from before such claims, or nothing to claim any
            // more: the group is looked at again, and the server orders
            // one start of it whoever claims.
            Pending::RestartLease { slot } => {
                self.restart_claimed(slot, &pb::CommitLease::default())
            }
            // Entries wait meanwhile: asked again after a pause that
            // doubles with each refusal (a process behind another's head
            // refuses a sequence past its own).
            Pending::Groups => {
                if self.group_names.refused(self.now_ms) {
                    self.fail(
                        None,
                        format!("This server hasn't said how this community's encryption is grouped, so nothing new shows yet ({}). Trying again.", e.message),
                    );
                }
            }
        }
        Ok(())
    }

    // -- Signing in and the log ---------------------------------------------

    fn ready(&mut self, mut ready: pb::Ready) {
        self.moving_tries = 0;
        self.asking_begins();
        self.statuses_ready(std::mem::take(&mut ready.statuses), ready.hidden);
        if self.only_signs_in {
            self.signed_in = true;
            self.events.push(Event::SignedIn { member: false });
            return;
        }
        if let Some(side) = ready.superseded.take()
            && self.give_way(side)
        {
            return;
        }
        if let Some(side) = ready.lost_branch.take() {
            // Carried once caught up.
            self.offered_lost_branch(side);
        }
        self.unsettled.hub_says(&ready.takeovers);
        self.settle_before_switch(ready);
    }

    /// Where the server forms its groups the other way now, every group held
    /// is left ([`Engine::switch_mode`]) and with it the keys of a channel it
    /// ran for that this device doesn't know the start of yet
    /// ([`Engine::lacks`]). So that is asked first, for channels it has read
    /// ever since by the entries it missed too; the state saved until then is
    /// the one from before.
    fn settle_before_switch(&mut self, ready: pb::Ready) {
        let lacks = |slot: &Id| !self.lacks(*slot).is_empty();
        let needs = ready.shared_groups != self.shared() && self.slots.keys().any(lacks);
        let Some(log) = self.community.clone().filter(|_| needs) else {
            return self.ready_on(ready);
        };
        let head = ready.head.clone();
        self.before_switch = Some(Box::new(BeforeSwitch {
            ready,
            log,
            tracker: self.tracker.clone(),
            left: 0,
        }));
        self.look_ahead(head);
    }

    /// Asks for the entries this device missed up to `head`; once there are
    /// none, where the channels start. A log that differs from the server's
    /// says nothing of who may read.
    fn look_ahead(&mut self, head: Option<pb::Head>) {
        let (Some(ahead), Some(head)) = (&self.before_switch, head) else {
            return self.settled_before_switch();
        };
        let log = &ahead.log;
        if log.head_sequence < head.sequence {
            let after = log.head_sequence;
            return self.request(
                Pending::LogAhead,
                Request::GetEntries(pb::GetEntries {
                    after,
                    from_start: false,
                    limit: ENTRIES_PAGE,
                    reads_take_over: true,
                }),
            );
        }
        let same = log.head_sequence == head.sequence && log.head_hash[..] == head.hash[..];
        let mut asks = Vec::new();
        for (&slot, s) in self.slots.iter().filter(|_| same) {
            let of = s.group.as_ref().and_then(Group::head);
            let since = of.map_or(0, |h| h.sequence);
            let me = self.device.device_key();
            let lacks = self.lacks(slot).into_iter().map(|(channel, _)| channel);
            let reads = lacks.filter(|&c| ahead.tracker.read_since(c, &me, since));
            asks.extend(reads.map(|channel| (slot, channel)));
        }
        asks.dedup();
        if asks.is_empty() {
            return self.settled_before_switch();
        }
        self.before_switch.as_mut().expect("looked at above").left = asks.len();
        for (slot, channel) in asks {
            let tries = 0;
            self.request(
                Pending::LeftSegments {
                    slot,
                    channel,
                    tries,
                },
                Request::GetSegments(pb::GetSegments { channel, group: 0 }),
            );
        }
    }

    fn looked_ahead(&mut self, e: pb::Entries) {
        let Some(ahead) = &mut self.before_switch else {
            return;
        };
        let before = ahead.log.head_sequence;
        for entry in &e.entries {
            let Ok(applied) = ahead.log.apply(entry) else {
                return self.settled_before_switch();
            };
            ahead
                .tracker
                .observe(&ahead.log, &applied.effect, &|_| None);
        }
        if ahead.log.head_sequence == before {
            return self.settled_before_switch();
        }
        self.look_ahead(e.head);
    }

    /// One question of [`Engine::settle_before_switch`] is done with.
    fn settled_before_switch(&mut self) {
        let Some(mut ahead) = self.before_switch.take() else {
            return;
        };
        if ahead.left > 1 {
            ahead.left -= 1;
            self.before_switch = Some(ahead);
        } else {
            self.ready_on(ahead.ready);
        }
    }

    /// Goes on signing in, once nothing of the groups held is needed.
    fn ready_on(&mut self, ready: pb::Ready) {
        self.signed_in = true;
        self.names_keys_may_come();
        self.hub_clears = ready.message_timer;
        self.max_file = ready.max_file;
        self.door = ready.door;
        self.server_clock.heard(ready.server_time, self.now);
        self.sealing_reached();
        self.compare_heads(ready.head.as_ref());
        self.restoring.replaced = ready.keys_replaced;
        self.packages_held = (ready.last_resort_held, ready.key_packages_held);
        // Sent on the last connection, they may have been stored.
        self.offered = None;
        if ready.shared_groups != self.shared() {
            if self.log.is_empty() {
                // Nothing replayed yet: the tracker's skip before this
                // device is listed stays.
                self.assignment = Assignment::new(if ready.shared_groups {
                    GroupMode::Shared
                } else {
                    GroupMode::PerChannel
                });
            } else if let Err(e) = self.switch_mode(ready.shared_groups) {
                self.fail(
                    None,
                    format!("This device's encryption state couldn't be kept ({e})."),
                );
            }
        }
        // Signing in where this device last read the community as a
        // member, with no join under way, means it was removed meanwhile.
        if !ready.member
            && self.community.is_some()
            && matches!(self.intent, Intent::SignIn)
            && !self.join_lost()
        {
            let me = self.identity();
            if !self.removed && self.community.as_ref().is_some_and(|c| c.is_member(&me)) {
                self.no_longer_member();
            }
            // The log told of it already.
            self.removed = true;
            self.restores_no_more();
        }
        self.member = ready.member;
        self.tell_restored();
        self.events.push(Event::SignedIn {
            member: ready.member,
        });
        if ready.member {
            self.fetch_entries();
            // A pause left from before the connection dropped would ask a
            // second time.
            self.group_names.signed_in();
            self.ask_names();
            self.asking_posts = false;
            self.posts_wait_for_log = true;
            return;
        }
        match self.intent.clone() {
            // Its channels and invite follow once the founding lands
            // (caught_up).
            Intent::Found {
                claim_token, name, ..
            } if ready.needs_founding => {
                let found = self.found_change(pb::Found {
                    name,
                    owner_document: Some(self.keys.document.clone()),
                    ..Default::default()
                });
                let found = self.sign_founding(found);
                self.submit(found, claim_token);
            }
            // Its channel and invites follow once the founding lands
            // (caught_up).
            Intent::Start { kind, name, .. } if ready.needs_founding => {
                let found = self.found_change(pb::Found {
                    name,
                    owner_document: Some(self.keys.document.clone()),
                    kind: kind.into(),
                    ..Default::default()
                });
                let found = self.sign_founding(found);
                self.submit(found, String::new());
            }
            Intent::Found { .. } => self.events.push(Event::AdmissionRefused {
                message: "This server is already set up. Ask its owner for an invite.".into(),
            }),
            Intent::Start { .. } => self.events.push(Event::AdmissionRefused {
                message: "This conversation was already set up.".into(),
            }),
            Intent::Join { .. } | Intent::Rotate { .. } => {
                self.request(Pending::Head, Request::GetHead(self.head_request()))
            }
            Intent::SignIn => {}
        }
    }

    /// The head request before a join names the invite, so the server
    /// says whether its code is to be proven rather than shown.
    fn head_request(&self) -> pb::GetHead {
        match &self.intent {
            Intent::Join { invite_code } if !invite_code.is_empty() => pb::GetHead {
                invite_code_hash: moose_core::community::invite_code_hash(invite_code).to_vec(),
            },
            _ => pb::GetHead::default(),
        }
    }

    /// Takes only a community whose founding entry hashes to `root`, as
    /// the invite link (or the saved server list) named it.
    pub fn pin_root(&mut self, root: moose_core::community::Hash) {
        self.pinned_root = Some(root);
    }

    fn wrong_root(&self, root: &[u8]) -> bool {
        self.pinned_root
            .is_some_and(|pinned| pinned.as_slice() != root)
    }

    /// When the next change to `c` is dated. Whoever made the last one may
    /// have a clock some minutes ahead, and none may be dated before it.
    fn next_time(&self, c: &Community) -> u64 {
        self.now.max(c.head_time)
    }

    /// When a join is dated: once refused, as late as the server takes it,
    /// which is no earlier than any change it holds; by this device's own
    /// clock no later than one some minutes behind the server's would say.
    fn joins_at(&self) -> u64 {
        if self.joins_late {
            let latest = self
                .server_clock
                .at(self.now)
                .saturating_add(LATEST_SECONDS);
            latest.clamp(self.now, self.now + 2 * LATEST_SECONDS)
        } else {
            self.now
        }
    }

    /// Signs the Join, or the RotateIdentity, on top of the head the
    /// server gave.
    fn admit_at(&mut self, head: pb::Head) {
        if !matches!(self.intent, Intent::Join { .. } | Intent::Rotate { .. }) {
            return;
        }
        if self.wrong_root(&head.root_hash) {
            self.wrong_community = true;
            return self.events.push(Event::AdmissionRefused {
                message: WRONG_COMMUNITY.into(),
            });
        }
        let (Ok(previous), Ok(root)) = (
            <[u8; 32]>::try_from(head.hash.as_slice()),
            <[u8; 32]>::try_from(head.root_hash.as_slice()),
        ) else {
            return self.fail(None, "The server sent an invalid log head.");
        };
        let change = match self.intent.clone() {
            // The code of an invite with a code key, as the server's head
            // says, is proven, so the log never holds it; any other is
            // shown, as apps before 0.3.0 need (they read no proof).
            Intent::Join { invite_code } if head.invite_keyed && !invite_code.is_empty() => {
                Change::Join(pb::Join {
                    code_proof: moose_core::community::invite_proof(
                        &invite_code,
                        &root,
                        &self.keys.identity.public(),
                        &previous,
                    ),
                    code_hash: moose_core::community::invite_code_hash(&invite_code).to_vec(),
                    identity_document: Some(self.keys.document.clone()),
                    ..Default::default()
                })
            }
            Intent::Join { invite_code } => Change::Join(pb::Join {
                invite_code,
                identity_document: Some(self.keys.document.clone()),
                ..Default::default()
            }),
            Intent::Rotate { statement } => Change::RotateIdentity(pb::RotateIdentity {
                statement: Some(statement),
                new_document: Some(self.keys.document.clone()),
            }),
            _ => return,
        };
        let entry = sign_entry_with(
            &self.keys.identity,
            head.sequence + 1,
            Some(previous),
            self.joins_at(),
            change,
            None,
            self.own_commitment(),
        );
        self.submit(entry, String::new());
    }

    fn sign_founding(&self, found: Change) -> Signed {
        let commitment = self.own_commitment();
        sign_entry_with(
            &self.keys.identity,
            0,
            None,
            self.now,
            found,
            None,
            commitment,
        )
    }

    /// Submits an entry, carrying this device's key packages when the
    /// entry is what makes the device a reader.
    fn submit(&mut self, entry: Signed, claim_token: String) {
        let key_packages = match open_change(&entry) {
            Some(
                Change::Found(_)
                | Change::Join(_)
                | Change::UpdateIdentity(_)
                | Change::RotateIdentity(_),
            ) => {
                self.published = true;
                self.offered = self.key_packages();
                self.offered.clone()
            }
            _ => None,
        };
        self.submitting = true;
        self.submitted = None;
        self.request(
            Pending::Submit(entry.clone()),
            Request::SubmitEntry(pb::SubmitEntry {
                entry: Some(entry),
                claim_token,
                relay: None,
                key_packages,
            }),
        );
    }

    fn key_packages(&mut self) -> Option<pb::PublishKeyPackages> {
        if let Some(refused) = self.offered.take() {
            return Some(refused);
        }
        let packages: Result<Vec<_>, _> = (0..KEY_PACKAGES)
            .map(|_| self.device.key_package())
            .collect();
        match (packages, self.device.last_resort_key_package()) {
            (Ok(packages), Ok(last_resort)) => Some(pb::PublishKeyPackages {
                packages,
                last_resort,
            }),
            _ => {
                self.fail(None, "Couldn't make this device's encryption keys.");
                None
            }
        }
    }

    /// Signs and submits the next queued change on top of the log.
    /// A founding change naming a new names key, which seals a
    /// conversation's name (a community's stays plain for its invite
    /// page); the key is kept, so the setup after it is sealed too.
    fn found_change(&mut self, mut found: pb::Found) -> Change {
        let named = <names::KeyId>::try_from(found.names_key_id.as_slice())
            .ok()
            .and_then(|id| names::recover(&self.keys.identity, &id));
        let key = named.unwrap_or_else(|| {
            let (key, id) = names::new_key(&self.keys.identity);
            found.names_key_id = id.to_vec();
            key
        });
        self.offer_names_key(key);
        let community = found.kind == pb::SpaceKind::Community as i32;
        let mut change = Change::Found(found);
        names::seal_change(&mut change, &key, community);
        change
    }

    fn submit_next(&mut self) {
        if self.submitting
            || self.fetching_entries
            || self.giving_back()
            || self.log_differs()
            || self.group_names.pending().is_some()
            || self.unanswered.is_some()
            || (self.is_reading() && !self.changes.is_empty())
        {
            return;
        }
        self.look_at_changes();
        let Some(Asked { change, made, of }) = self.changes.pop_front() else {
            self.changes_landed.clear();
            return;
        };
        if matches!(change, Change::UpdateIdentity(_)) && !self.log_needs_document() {
            // Another of this identity's devices carried the document into
            // the log first: sent again, it would be refused as changing
            // nothing. Its key packages, which that entry would have
            // carried, go on their own. Its retry is over, so the next
            // change gets one of its own.
            self.retried = false;
            self.races = 0;
            self.publish_once_listed();
            return self.submit_next();
        }
        let Some(c) = &self.community else {
            self.changes.push_front(Asked { change, made, of });
            return;
        };
        let change = match change {
            // A move builds on the entry it is signed after.
            Change::HubMove(m) => Change::HubMove(pb::HubMove {
                base_sequence: c.head_sequence,
                ..m
            }),
            other => other,
        };
        let ends_tokens = renewing::only_renews(&change);
        if ends_tokens && !self.renewal_is_due() {
            self.renewing_over();
            return self.submit_next();
        }
        let binds = only_binds(&change);
        if binds && !self.may_bind() {
            // Bound since, or no longer for all to see that its member is there.
            self.plan_binding();
            return self.submit_next();
        }
        let renews = self.renews_names_key(&change);
        let change = if renews {
            // Another app has named a key, or the nickname is another.
            let anew = self.names_keys.roots().is_empty();
            let again = if anew {
                self.nickname_anew(c)
            } else {
                self.nickname_again(c)
            };
            let Some(change) = again else {
                let retried = std::mem::take(&mut self.retried);
                if anew && retried {
                    self.fail(None, self.no_names_key());
                }
                return self.submit_next();
            };
            change
        } else {
            change
        };
        if self.waits_for_names_key(c, &change) {
            // What allowed it without a key is so no more: someone came
            // meanwhile, who may hold it.
            self.fail(None, self.no_names_key());
            return self.submit_next();
        }
        let community = c.kind == pb::SpaceKind::Community;
        let plain = change.clone();
        let mut change = change;
        let (key, step) = if renews && self.names_keys.roots().is_empty() {
            let (key, step) = names::next_step(&self.keys.identity, c, &self.names_keys);
            if let Change::SetNickname(n) = &mut change
                && n.sealed_nickname == [0]
            {
                let mine = c.members.get(&self.identity());
                let plain = mine.map_or("", |m| m.nickname.as_str());
                n.sealed_nickname = names::seal(&key, names::Field::Nickname, plain.as_bytes());
            }
            (Some(key), Some(step))
        } else if ends_tokens || binds {
            // What it is for and nothing else.
            (None, None)
        } else {
            self.names_key_for(c, &change)
        };
        if let Some(key) = key {
            names::seal_change(&mut change, &key, community);
        }
        // Apps from before sealed names compare plain nicknames alone, and
        // refuse one equal to the member's current one as changing
        // nothing: a sealed nickname's placeholder differs from it.
        if let Change::SetNickname(n) = &mut change
            && !n.sealed_nickname.is_empty()
        {
            let current = PublicKey::from_bytes(&n.member)
                .ok()
                .and_then(|m| c.members.get(&m))
                .map(|m| m.nickname.as_str());
            if current == Some(n.nickname.as_str()) {
                n.nickname = names::other_placeholder(&n.nickname).to_owned();
            }
        }
        // What was lost to a failover, which more than one device may bring.
        let carrying = match &change {
            Change::LostBranch(_) => true,
            Change::Kick(_)
            | Change::Ban(_)
            | Change::Timeout(_)
            | Change::RevokeInvite(_)
            | Change::DeleteWebhook(_)
            | Change::RotateWebhook(_)
            | Change::DeleteChannel(_)
            | Change::ReplicaSet(_) => made.is_none(),
            Change::SetCommunity(s) => made.is_none() && taken_over::only_closes(s),
            _ => false,
        };
        let commitment = self.own_commitment();
        let sign = |change: Change, step: Option<pb::NamesKeyStep>| {
            let signed = |commitment| {
                let next = c.head_sequence + 1;
                let (head, at) = (Some(c.head_hash), self.next_time(c));
                let (change, step) = (change.clone(), step.clone());
                sign_entry_with(
                    &self.keys.identity,
                    next,
                    head,
                    at,
                    change,
                    step,
                    commitment,
                )
            };
            let entry = signed(commitment.clone());
            // One with no room for it leaves it to the next.
            if commitment.is_empty() || entry.body.len() <= moose_core::community::MAX_ENTRY_BYTES {
                entry
            } else {
                signed(Vec::new())
            }
        };
        let entry = if step.is_none() || names::writes_name(&plain, community) {
            sign(change, step)
        } else {
            // One that writes no name goes without where it has no room.
            Some(sign(change.clone(), step))
                .filter(|e| e.body.len() <= moose_core::community::MAX_ENTRY_BYTES)
                .unwrap_or_else(|| sign(change, None))
        };
        let closes = matches!(&plain, Change::SetCommunity(_));
        let closed = closes && c.join_policy != moose_core::community::JoinPolicy::Open;
        if carrying && (closed || c.clone().apply(&entry).is_err()) {
            // Another member's device carried it meanwhile.
            (self.retried, self.races) = (false, 0);
            return self.submit_next();
        }
        if renews && !self.names_key_stands(c, &entry) {
            return self.submit_next();
        }
        self.submit(entry, String::new());
        self.submitted = Some(Asked {
            change: plain,
            made,
            of,
        });
    }

    /// The key that seals the names `change` writes on top of `c`, and the
    /// step naming it where it is new: someone who holds the one before went,
    /// or goes by this change, whether or not it writes a name; or it writes
    /// one, and this device was never given the newest key; or it holds
    /// others that one doesn't open, which any entry joins. Where names are
    /// written anew ([`lost`]), the new one opens none.
    fn names_key_for(
        &self,
        c: &Community,
        change: &Change,
    ) -> (Option<NamesKey>, Option<pb::NamesKeyStep>) {
        let key = self.names_key();
        let removes = matches!(change, Change::Kick(_) | Change::Ban(_));
        let held = self.names_keys.roots().len();
        // Whoever leaves names no key, nor whoever could tell it to nobody.
        let due = (c.names_key_due || removes || held > 1)
            && !matches!(change, Change::Leave(_))
            && self.names_key_reaches(c);
        let community = c.kind == pb::SpaceKind::Community;
        let lacks = key.is_none() && names::writes_name(change, community);
        if (held > 0 && (due || lacks)) || (held == 0 && lacks && self.may_start_over(change)) {
            let (key, step) = names::next_step(&self.keys.identity, c, &self.names_keys);
            (Some(key), Some(step))
        } else {
            (key, None)
        }
    }

    /// Whether `change` writes a name this device can't seal, holding no
    /// names key: any message brings the log's first. One that lacks only
    /// the newest names another on top of what it holds, so nobody's key
    /// keeps anyone waiting; so does one where nobody is left to send any,
    /// or whose member said so ([`lost`]).
    fn waits_for_names_key(&self, c: &Community, change: &Change) -> bool {
        let community = c.kind == pb::SpaceKind::Community;
        c.names_key_newest.is_some()
            && names::writes_name(change, community)
            && self.names_keys.roots().is_empty()
            && !self.may_start_over(change)
    }

    fn fetch_entries(&mut self) {
        if self.fetching_entries || self.wrong_community {
            return;
        }
        self.fetching_entries = true;
        let (after, from_start) = match &self.community {
            Some(c) => (c.head_sequence, false),
            None => (0, true),
        };
        self.request(
            Pending::Entries,
            Request::GetEntries(pb::GetEntries {
                after,
                from_start,
                limit: ENTRIES_PAGE,
                reads_take_over: true,
            }),
        );
    }

    fn entries(&mut self, e: pb::Entries) {
        self.fetching_entries = false;
        let held = self.log.len();
        for entry in &e.entries {
            let _ = self.take_entry(entry);
            if self.wrong_community {
                return;
            }
        }
        let behind = match (&self.community, &e.head) {
            (Some(c), Some(head)) => c.head_sequence < head.sequence,
            (None, Some(_)) => true,
            _ => false,
        };
        // Asked on only from further on: entries that don't bring the log on
        // would come again just so.
        if behind && self.log.len() > held {
            return self.fetch_entries();
        }
        // Fetched again once the groups have their names.
        if behind && self.group_names.pending().is_some() {
            return;
        }
        if let Some(side) = self.pending_side.take()
            && self.give_way(side)
        {
            return;
        }
        if self.give_back_from(e.head.as_ref()) {
            return;
        }
        self.tell_restored();
        self.caught_up();
        self.load_if_answered();
        self.fetched_for_catch_up();
    }

    /// Gives way to `side`, the side of a split of this conversation's log
    /// that its server says won against the copy this engine follows, by
    /// the rule a failover settles splits by (the server stored it, and
    /// refuses writes), once the same rule picks it against this log too:
    /// this engine is rebuilt on the log up to the entry the side split
    /// at followed by the side's entries, then follows the hub that log
    /// names, raising [`Event::Superseded`]. Its own texts that copy took
    /// after the side's `messages_after` are sent again; where the side
    /// starts with a failover, the entries this log took after the split
    /// are carried over once caught up ([`Engine::carry_lost_branch`]).
    /// A log that doesn't reach the split yet settles it once caught up.
    /// False, changing nothing, where the side doesn't follow on from
    /// this log, this log holds it already, or the rule keeps this log's
    /// side.
    ///
    /// A side the old hub won by refusing a failover (`side.refused`) is
    /// given way to whatever the rule picks, but only where this log holds
    /// that failover right after the split and the failover named this
    /// engine's hub: so only the failover's own server, which could refuse
    /// this log's writes anyway, undoes it, and only back to the hub the
    /// log named before it.
    pub(crate) fn give_way(&mut self, side: pb::Superseded) -> bool {
        self.goes_over_to(side, None)
    }

    /// The person goes on with the hub's own log, `side` from where it parts
    /// from this one, though no rule says that it counts.
    pub(crate) fn go_on_with(&mut self, side: pb::Superseded, chosen: lacking::Chosen) -> bool {
        self.goes_over_to(side, Some(chosen))
    }

    fn goes_over_to(&mut self, side: pb::Superseded, chosen: Option<lacking::Chosen>) -> bool {
        let Some(from) = side.refused.as_ref().or(side.entries.first()) else {
            return false;
        };
        let Some((base, reaches, previous_hash)) = decode_entry(from).and_then(|e| {
            let (base, reaches) = split_at::<usize>(e.sequence, side.refused.is_some())?;
            Some((base, reaches, e.previous_hash))
        }) else {
            return false;
        };
        if self.log.len() <= reaches {
            // Settled once the log reaches the split.
            self.pending_side = Some(side);
            return false;
        }
        if entry_hash(&self.log[base]).as_slice() != previous_hash.as_slice() {
            return false;
        }
        let lost: Vec<Signed> = self.log.iter().skip(base + 1).cloned().collect();
        if let Some(first) = side.entries.first()
            && lost.first().map(entry_hash) == Some(entry_hash(first))
        {
            return false;
        }
        let Ok(at_fork) = Community::replay(&self.log[..=base]) else {
            return false;
        };
        match &side.refused {
            Some(refused) => {
                if lost.first().map(entry_hash) != Some(entry_hash(refused))
                    || !self.failover_to_hub(refused)
                {
                    return false;
                }
            }
            None => {
                if !lost.is_empty()
                    && chosen.is_none()
                    && moose_core::community::winning_side(&at_fork, &lost, &side.entries)
                        != Some(moose_core::community::Side::Theirs)
                {
                    return false;
                }
            }
        }
        let mut rebuilt = at_fork;
        if side.entries.iter().any(|e| rebuilt.apply(e).is_err()) {
            return false;
        }
        // The hub the rebuilt log names; one that names none is on the
        // server it was founded on, which no entry names: the server the
        // lost failover left (its signer's own report names it), else the
        // one this engine treats as its hub.
        let (to_domain, to_space) = match rebuilt.hub {
            Some(hub) => (hub.domain.to_string(), hub.space),
            None if chosen.is_some() => (self.hub_name().to_owned(), self.hub_space()),
            None => match lost.first().and_then(left_by_failover) {
                Some(domain) => (domain, side.space),
                None if lost.is_empty() => (self.hub_name().to_owned(), self.hub_space()),
                None => return false,
            },
        };
        let Ok(mut state) = pb::ClientState::decode(self.snapshot().as_slice()) else {
            return false;
        };
        state.log.truncate(base + 1);
        state.changes_landed.retain(|&at| at <= base as u64);
        // What the winning side holds is new here.
        opened::on_another_side(&mut state, base as u64);
        state.log.extend(side.entries.iter().cloned());
        if !lost.is_empty() {
            state.replay_from = state.replay_from.min(base as u64);
            if state.names_at > base as u64 {
                state.names_at = 0;
                state.names.clear();
            }
        }
        // Nor do the losing side's commits say anything of the hub's groups.
        state.groups_left.clear();
        state.space = to_space;
        let Ok(mut next) = Self::restore(&state.encode_to_vec(), &to_domain) else {
            return false;
        };
        next.set_time(self.clock_ms());
        // One failover's log says nothing of what was lost to one before.
        let before = std::mem::take(&mut next.lost_branch);
        next.lost_before.extend(before);
        if side.refused.is_none() && side.entries.first().is_some_and(is_failover) {
            let by_hand = lost.iter().filter(|e| taken_over::goes_by_hand(e));
            next.lost_before.extend(by_hand.cloned());
            next.lost_branch.clone_from(&lost);
        } else if chosen.is_none() {
            // This device's failover, which was refused, isn't made again.
            let from = 1;
            next.lost_before.extend(lost.iter().skip(from).cloned());
        }
        // A group that went on on the losing side can't follow the winner's.
        let slots = next.slots.iter();
        let split = slots.filter_map(|(&slot, s)| {
            let head = s.group.as_ref()?.head()?;
            (head.sequence > base as u64).then_some(slot)
        });
        for slot in split.collect::<Vec<_>>() {
            if let Some(group) = next.slots.get_mut(&slot).and_then(|s| s.group.as_mut()) {
                group.doubt_keys();
            }
            let _ = next.let_go(slot);
        }
        // The texts the losing copy took after the split are gone with it;
        // their files too, so they go again as text alone.
        next.fetching_entries = false;
        next.keep_what_the_app_set(self);
        next.gave_way(&self.here(), &self.moves(), base as u64 + 1, &lost);
        let mut events = std::mem::take(&mut self.events);
        events.append(&mut next.events);
        events.push(Event::Superseded {
            domain: to_domain,
            space: to_space,
        });
        next.events = events;
        let chosen = chosen.unwrap_or_default();
        for again in chosen.again {
            let mut again = next.made_now(again);
            // Of the whole log, which `next` reads on in once it has the
            // groups' names.
            if let Some(made) = &mut again.made {
                (made.on, made.hash) = (rebuilt.head_sequence, rebuilt.head_hash);
            }
            next.changes.push_back(again);
        }
        for message in chosen.left {
            next.events.push(Event::ChangeLost { message });
        }
        next.keep(Keep::State);
        *self = next;
        true
    }

    /// What the app sets once, as it starts an engine, and no snapshot holds,
    /// goes on as `before` had it.
    fn keep_what_the_app_set(&mut self, before: &mut Self) {
        self.profile_key = std::mem::take(&mut before.profile_key);
        self.own_profile = std::mem::take(&mut before.own_profile);
        self.own_former = std::mem::take(&mut before.own_former);
        self.behind = std::mem::take(&mut before.behind);
        self.binds_refused = before.binds_refused;
        self.lost_bindings = std::mem::take(&mut before.lost_bindings);
        let bound = before.community.as_ref().map(|c| c.bound.clone());
        self.all_bound_now(&bound.unwrap_or_default());
        self.relays = before.relays;
        self.open_channel = before.open_channel;
        self.sealing = std::mem::take(&mut before.sealing);
        self.away.goes_on_as(&before.away);
        self.statuses.goes_on_as(&before.statuses);
    }

    /// Whether `entry` is a failover that moved this conversation to the
    /// hub this engine follows.
    fn failover_to_hub(&self, entry: &Signed) -> bool {
        let Some(Change::HubMove(m)) = decode_entry(entry).and_then(|e| e.change) else {
            return false;
        };
        m.reason == pb::MoveReason::Failover as i32
            && m.space == self.hub_space()
            && moose_core::address::Host::parse(&m.to_domain)
                .is_ok_and(|to| to.to_string() == self.hub_name())
    }

    /// Carries the entries of the side this log lost to a failover over as
    /// `LostBranch` parts, each following on from the last, so what they
    /// took away (members removed, permissions taken) holds here too.
    /// Carried only as far as the log as it is takes them: another member
    /// may have carried them, or their start, already.
    fn carry_lost_branch(&mut self) {
        if self.is_reading() || self.carries_at.is_some() {
            return;
        }
        if self.lost_branch.is_empty() {
            return self.carry_offered_branch();
        }
        let Some(c) = &self.community else {
            return;
        };
        let Some(base) = c.failover_base.as_deref() else {
            return;
        };
        // Lost to a failover before the latest, whose log no entry carries.
        let first = self.lost_branch.first().and_then(decode_entry);
        let fits = first.is_some_and(|e| {
            let next = e.sequence == base.head_sequence + 1;
            e.sequence > base.head_sequence
                && (!next || e.previous_hash.as_slice() == base.head_hash.as_slice())
        });
        if !fits {
            return self.lost_before.append(&mut self.lost_branch);
        }
        let lost = c.left_to_carry(&self.lost_branch).to_vec();
        if self.carries_already() {
            return;
        }
        let carries = self.carry(&lost);
        // What no part takes is made again by hand. The rest is kept until all
        // of it is here: should the log lose track of where a part ended, it
        // goes from the split again.
        if carries == 0 {
            self.lost_branch.clear();
        }
        let taken = self.lost_branch.len().saturating_sub(lost.len() - carries);
        self.lost_branch.truncate(taken);
        self.lost_before.extend_from_slice(&lost[carries..]);
        self.keep(Keep::State);
    }

    /// The hub takes nothing of `lost` for good: what this device's log held
    /// of it is made again or told like all that no entry carries. Told
    /// `why` where that is anything.
    fn carries_never(&mut self, why: String) {
        self.retried = false;
        self.changes
            .retain(|a| !matches!(a.change, Change::LostBranch(_)));
        self.offered_branch.clear();
        if !self.lost_branch.is_empty() {
            self.fail(None, why);
            self.lost_before.append(&mut self.lost_branch);
            self.keep(Keep::State);
            self.make_lost_changes_again();
        }
        self.submit_next();
    }

    /// The same for what the hub offers.
    fn carry_offered_branch(&mut self) {
        let offered = std::mem::take(&mut self.offered_branch);
        let Some(c) = self.community.as_ref().filter(|_| !offered.is_empty()) else {
            return;
        };
        if self.carries_already() {
            return;
        }
        let rest = c.left_to_carry(&offered).to_vec();
        self.carry(&rest);
    }

    /// The server takes `lost` only later, as it is dated ahead where it says
    /// `why`: that is told once where it is this device's own, and offered
    /// again then. Other changes go on meanwhile.
    fn carries_later(&mut self, lost: pb::LostBranch, why: Option<String>) {
        self.retried = false;
        let wait = match why {
            Some(_) => CARRIES_AGAIN_MS,
            None => CARRIES_AGAIN_MS / 60,
        };
        if let Some(why) = why.filter(|_| !self.lost_branch.is_empty())
            && !std::mem::replace(&mut self.carries_later, true)
        {
            self.fail(None, why);
        }
        // Its later parts follow on from it.
        self.changes
            .retain(|a| !matches!(a.change, Change::LostBranch(_)));
        if self.lost_branch.is_empty() {
            self.offered_branch = lost.entries;
        }
        self.carries_at = Some(self.now_ms + wait);
        self.submit_next();
    }

    fn carries_already(&self) -> bool {
        let asked = self.changes.iter().chain(&self.submitted);
        { asked }.any(|a| matches!(a.change, Change::LostBranch(_)))
    }

    /// Queues `lost` in parts, and says how many entries of it the log takes.
    fn carry(&mut self, lost: &[Signed]) -> usize {
        let Some(mut c) = self.community.clone() else {
            return 0;
        };
        let mut parts: Vec<Vec<Signed>> = vec![Vec::new()];
        let mut size = 0;
        for entry in lost {
            let n = entry.encoded_len();
            if n > LOST_ENTRY_BYTES {
                // Past what one part carries: the rest no longer follows on.
                break;
            }
            if size > 0 && size + n > LOST_PART_BYTES {
                parts.push(Vec::new());
                size = 0;
            }
            size += n;
            let part = parts.last_mut().expect("one part at least");
            part.push(entry.clone());
        }
        let mut carries = 0;
        for entries in parts.into_iter().filter(|p| !p.is_empty()) {
            let n = entries.len();
            let change = Change::LostBranch(pb::LostBranch { entries });
            let entry = sign_entry(
                &self.keys.identity,
                c.head_sequence + 1,
                Some(c.head_hash),
                self.next_time(&c),
                change.clone(),
            );
            if c.apply(&entry).is_err() {
                break;
            }
            carries += n;
            self.changes.push_back(change.into());
        }
        carries
    }

    /// Notes what this device sent, now stored as message `id`: sent again if
    /// a failover drops it.
    fn note_sent(&mut self, channel: Id, id: u64, text: &Queued) {
        self.note_sent_at(channel, id, text, self.now);
    }

    /// The same, taken by a server at `taken_at`.
    fn note_sent_at(&mut self, channel: Id, id: u64, text: &Queued, taken_at: u64) {
        let (hub, space) = (self.hub_name().to_owned(), self.hub_space());
        let since = self.stay.unwrap_or(0);
        let noted = |t: &SentText| (t.channel, t.id, t.since) == (channel, id, since);
        if self.sent.iter().any(noted) {
            return;
        }
        if self.sent.len() >= SENT_KEPT
            && let Some(before) = self.sent.pop_front()
        {
            self.sent_long_before(&before);
        }
        let mut text = text.clone();
        if text.deletes.is_empty() {
            // The hub's says so, or it was given back.
            (text.edit, text.edited_in) = (None, 0);
        }
        self.sent.push_back(SentText {
            hub,
            space,
            since,
            id,
            channel,
            text,
            taken_at,
            earlier: Vec::new(),
            unread: false,
        });
    }

    /// Takes the losing side of this conversation's latest failover's
    /// split, as the hub offers it while some of it is yet to be carried
    /// ([`Engine::carry_lost_branch`] carries it as far as the log takes
    /// it), after a side of its own that this device holds.
    fn offered_lost_branch(&mut self, side: pb::LostBranch) {
        self.offered_branch = side.entries;
    }

    /// The log reaches the server's head: list this device if the log
    /// doesn't yet, publish key packages, bring every channel in step, and
    /// submit what is queued.
    fn caught_up(&mut self) {
        let me = self.identity();
        let Some(c) = &self.community else { return };
        let unnamed = c.names_key_id.is_none() && c.acts_as_owner(&me);
        let was = std::mem::replace(&mut self.member, c.is_member(&me));
        let head = c.head_sequence;
        if self.member && !was {
            // An app that starts from before this joins anew, without what is
            // written here from now on.
            self.keep(Keep::State);
        }
        if !self.member {
            self.unanswered = None;
            self.changes.retain(|asked| asked.made.is_none());
            return self.all_outside_ended();
        }
        self.removed = false;
        self.openings.start(head);
        self.carry_lost_branch();
        self.looks_for_given();
        self.settling_starts();
        // The join or founding is done; a later sign-in only signs in. A
        // founding goes on to what the log lacks of its setup, judged on
        // the whole log, so waits for a fetch under way.
        let founding = matches!(self.intent, Intent::Found { .. } | Intent::Start { .. });
        if !(founding && self.fetching_entries) {
            let intent = std::mem::replace(&mut self.intent, Intent::SignIn);
            let missing = self.setup_missing(&intent);
            self.changes.extend(missing.into_iter().map(Asked::from));
        }
        if self.signed_in {
            self.publish_report_key();
        }
        self.fetch_reports(false);
        if self.signed_in && std::mem::take(&mut self.posts_wait_for_log) {
            self.ask_posts();
        }
        // A log founded before names were sealed gets a key from its
        // owner's device, once a session.
        if unnamed && !self.naming_sent {
            self.naming_sent = true;
            let (key, id) = names::new_key(&self.keys.identity);
            self.offer_names_key(key);
            self.changes.push_back(names::naming(&id).into());
        }
        // One this device made may have landed as it closed, untold.
        if self.signed_in && !std::mem::replace(&mut self.names_key_looked, true) {
            self.plan_telling(telling::PAGES_COME_MS);
        }
        self.names_key_due_at = None;
        self.plan_names_key();
        self.plan_binding();
        if !self.presence_asked && self.signed_in {
            self.presence_asked = true;
            self.request(Pending::Presence, Request::GetPresence(pb::GetPresence {}));
            self.request(Pending::Voice, Request::GetVoice(pb::GetVoice {}));
        }
        let listed = self.log_lists_this_device();
        if self.log_needs_document() && !self.queued_identity_update() {
            // Only devices the log lists can read channels, and a change
            // another device made (a new or removed device) reaches this
            // log from whichever of the identity's devices connects.
            self.changes
                .push_front(Asked::from(Change::UpdateIdentity(pb::UpdateIdentity {
                    document: Some(self.keys.document.clone()),
                })));
        } else {
            self.publish_once_listed();
        }
        self.settle_unanswered();
        self.submit_next();
        self.give_up_unreadable();
        // An unlisted device is refused every channel until its entry lands.
        if listed {
            for id in self.text_channel_ids() {
                self.sync_channel(id);
            }
            self.sync_calls();
            self.attest_if_due();
        } else {
            self.calls_unlisted();
        }
    }

    /// What `intent` adds after its founding that the log lacks: for
    /// [`Intent::Found`], "#general", the "General" voice channel and the
    /// invite; for [`Intent::Start`], how long messages stay, the text channel
    /// and an invite for each invitee. Each is judged on its own (a text channel of any name
    /// counts, and an invite by its code, revoked or not), so a setup a
    /// restart cut off part way gets only what is missing. Empty for any
    /// other intent, or before the log is known.
    fn setup_missing(&self, intent: &Intent) -> Vec<Change> {
        use moose_core::community::{
            ChannelKind, invite_code_hash, invite_code_key, is_proven_code,
        };
        let Some(c) = &self.community else {
            return Vec::new();
        };
        let lacks = |kind| !c.channels.values().any(|ch| ch.kind == kind);
        let mut missing = Vec::new();
        let (text, invites) = match intent {
            Intent::Found { invite_code, .. } => ("general", vec![(None, invite_code)]),
            Intent::Start { name, invitees, .. } => (
                name.as_str(),
                invitees
                    .iter()
                    .map(|(identity, code)| (Some(identity), code))
                    .collect(),
            ),
            _ => return missing,
        };
        if lacks(ChannelKind::Text) {
            // Before there is a channel, so that nothing is written without it.
            if let Intent::Start { timer, .. } = intent
                && *timer != 0
                && c.message_timer == 0
            {
                missing.push(Change::SetCommunity(pb::SetCommunity {
                    message_timer_seconds: Some(*timer),
                    ..Default::default()
                }));
            }
            missing.push(Change::CreateChannel(pb::CreateChannel {
                kind: pb::ChannelKind::Text.into(),
                name: text.into(),
                ..Default::default()
            }));
        }
        if matches!(intent, Intent::Found { .. }) && lacks(ChannelKind::Voice) {
            missing.push(Change::CreateChannel(pb::CreateChannel {
                kind: pb::ChannelKind::Voice.into(),
                name: "General".into(),
                position: 1,
                ..Default::default()
            }));
        }
        for (invitee, code) in invites {
            let code_hash = invite_code_hash(code);
            if !c.invites.contains_key(&code_hash) {
                missing.push(Change::CreateInvite(pb::CreateInvite {
                    code_hash: code_hash.to_vec(),
                    invitee: invitee.map(|i| i.to_vec()).unwrap_or_default(),
                    code_key: if is_proven_code(code) {
                        invite_code_key(code).public().to_vec()
                    } else {
                        Vec::new()
                    },
                    ..Default::default()
                }));
            }
        }
        missing
    }

    /// Publishes this device's key packages, once, when the log lists it,
    /// unless the server still holds enough of the newest set. A device
    /// whose state was lost, or one whose server was restored from a
    /// backup, finds packages there it has no secrets for, so the count
    /// alone doesn't settle it.
    fn publish_once_listed(&mut self) {
        if !self.log_lists_this_device() {
            return;
        }
        if !self.published {
            self.published = true;
            let (reference, left) = &self.packages_held;
            let since = self.now.saturating_sub(KEY_PACKAGES_RENEW);
            let newest = (self.device)
                .newest_set_is(reference, since, self.now)
                .unwrap_or(false);
            if newest && *left >= KEY_PACKAGES_LOW {
                return self.newest_set_held();
            }
            if let Some(p) = self.key_packages() {
                self.request(Pending::Publish, Request::PublishKeyPackages(p));
            }
        }
    }

    /// The server holds this device's newest set of key packages. A device
    /// can wait for a place in a group without end, while others claim its
    /// packages and so make it publish more: [`SETS_KEPT_WAITING`] and
    /// [`SETS_KEPT_FOR`] bound what it keeps even then.
    fn newest_set_held(&mut self) {
        self.packages_dated = self.device.newest_set_dates(self.now);
        self.old_packages = true;
        self.forget_packages(SETS_KEPT_WAITING);
        self.forget_old_packages();
    }

    /// Deletes the secrets of key packages no welcome should need any more,
    /// as every save writes them all.
    ///
    /// Earlier sets are kept a while because a member may have claimed a
    /// package just before the server replaced it, and welcomes made while
    /// this device was away are opened after it publishes. So the newest
    /// [`SETS_KEPT`] stay, and older ones go only once the server holds the
    /// newest set and this device is in step in every channel it reads.
    fn forget_old_packages(&mut self) {
        let in_step = |id| self.channels.get(id).is_some_and(|ch| ch.ready);
        if self.old_packages && self.text_channel_ids().iter().all(in_step) {
            self.old_packages = false;
            self.forget_packages(SETS_KEPT);
        }
    }

    fn forget_packages(&mut self, sets: usize) {
        let since = self.now.saturating_sub(SETS_KEPT_FOR);
        match self.device.forget_packages(sets, since, self.now) {
            Ok(0) => {}
            Ok(_) => self.keep(Keep::Soon),
            Err(e) => self.fail(
                None,
                format!("Old encryption keys couldn't be deleted ({e})."),
            ),
        }
    }

    /// The log's document of this identity lists this device.
    pub fn log_lists_this_device(&self) -> bool {
        self.community
            .as_ref()
            .and_then(|c| c.members.get(&self.identity()))
            .is_some_and(|m| {
                m.identity
                    .document()
                    .devices
                    .iter()
                    .any(|d| d.device_key == self.keys.device.public())
            })
    }

    /// The log should take this device's document: it doesn't list this
    /// device, or holds an older document of this identity.
    fn log_needs_document(&self) -> bool {
        let logged = self
            .community
            .as_ref()
            .and_then(|c| c.members.get(&self.identity()))
            .map(|m| m.identity.document().version);
        match logged {
            Some(version) => !self.log_lists_this_device() || version < self.document_version(),
            None => false,
        }
    }

    /// The version of this device's own document.
    fn document_version(&self) -> u64 {
        moose_core::identity::verify_document(&self.keys.document).map_or(0, |d| d.version)
    }

    /// Sets the profile key sent with each text from now on: 32 bytes, or
    /// empty to send none.
    pub fn set_profile_key(&mut self, key: Vec<u8>) {
        if key.is_empty() || key.len() == 32 {
            self.profile_key = key;
        }
    }

    /// Takes a newer document of this identity, one the app stored at the
    /// home or read from it: sends it for the server to push to everyone
    /// who shares a space with this identity, and carries it into the log
    /// once caught up. An older or foreign document, or one that no longer
    /// lists this device, is ignored.
    pub fn set_document(&mut self, document: Signed, now_ms: u64) {
        self.set_time(now_ms);
        let newer = moose_core::identity::verify_document(&document).is_ok_and(|d| {
            d.identity_key == self.keys.identity.public()
                && d.version > self.document_version()
                && !moose_core::identity::version_leaps(d.version, self.now)
                && d.device(&self.keys.device.public()).is_ok()
        });
        if !newer {
            return;
        }
        self.keys.document = document.clone();
        if self.keys.renew_certificate() {
            let certificate = &self.keys.certificate;
            // Of this device, or `renew_certificate` had left it.
            let _ = self.device.set_certificate(certificate.clone());
            // The key packages the server holds show the one before.
            self.published = false;
            self.packages_dated = None;
            self.offered = None;
        }
        // A queued entry carries the newest document, not the one it was
        // queued with.
        for asked in &mut self.changes {
            if let Change::UpdateIdentity(u) = &mut asked.change {
                u.document = Some(document.clone());
            }
        }
        if self.signed_in {
            self.request(
                Pending::PublishIdentity,
                Request::PublishIdentity(pb::PublishIdentity {
                    identity_document: Some(document),
                }),
            );
            if self.member {
                self.caught_up();
            }
        }
        self.pump();
    }

    fn queued_identity_update(&self) -> bool {
        self.changes
            .iter()
            .any(|a| matches!(a.change, Change::UpdateIdentity(_)))
    }

    /// A member was taken out, who may have been the one that spoiled groups:
    /// one that waits to be replaced is now.
    fn rounds_forgotten(&mut self) {
        let now = self.now_ms;
        for s in self.slots.values_mut() {
            if std::mem::take(&mut s.rounds).waits() {
                s.turn_at = Some(now);
            }
        }
    }

    /// Applies one entry from the server: the next in sequence is replayed,
    /// a repeat is ignored, and a gap is filled by fetching.
    /// Returns the channels whose readers it changed.
    fn take_entry(&mut self, entry: &Signed) -> Vec<Id> {
        // Set aside until the groups' names come, then fetched again.
        if self.group_names.pending().is_some() {
            return Vec::new();
        }
        let sequence = self.log.len() as u64;
        // Its signature is checked once, by the replay below, which drops
        // a forged entry; a forged later sequence costs only a fetch.
        let Some(decoded) = decode_entry(entry) else {
            return Vec::new();
        };
        let next = decoded.sequence;
        if next <= sequence && !self.log_differs() && self.other_log(entry) {
            self.found_to_differ();
        }
        if self.log_differs() {
            self.parted_goes_on(entry);
        }
        if next < sequence {
            return Vec::new();
        }
        if next > sequence {
            self.fetch_entries();
            return Vec::new();
        }
        let opened = self.judge_opening(entry, &decoded);
        let blind = self.members_in_no_channel(&decoded);
        let passed_over = self.passed_over(&decoded);
        let applied = match &mut self.community {
            None => match Community::found(entry) {
                Ok((c, _)) if self.wrong_root(&c.root_hash) => {
                    self.wrong_community = true;
                    self.events.push(Event::AdmissionRefused {
                        message: WRONG_COMMUNITY.into(),
                    });
                    return Vec::new();
                }
                found => found.map(|(c, _)| {
                    self.community = Some(c);
                    Effect::AccessChanged
                }),
            },
            Some(c) => c.apply(entry).map(|a| a.effect),
        };
        let effect = match applied {
            Ok(effect) => effect,
            // Not tied to its author (no valid key, or its signature
            // fails): dropped, as a made-up entry stops no one.
            Err(_) if moose_core::community::open_entry(entry).is_err() => return Vec::new(),
            Err(e) => {
                // One on top of another log, which is told of by itself.
                if !self.log_differs() {
                    self.refused_entry(e);
                }
                return Vec::new();
            }
        };
        self.log.push(entry.clone());
        if matches!(decoded.change, Some(Change::Kick(_) | Change::Ban(_))) {
            self.rounds_forgotten();
        }
        let settled = self.openings_after(&decoded, &effect, opened);
        self.telling_after(&blind);
        self.statuses_after(&decoded);
        if !decoded.identity_commitment.is_empty()
            && let Ok(author) = PublicKey::from_bytes(&decoded.author)
        {
            self.bound_now(&author);
        }
        let slots: Vec<Id> = self.slots.keys().copied().collect();
        for slot in slots {
            self.moved_on(slot);
        }
        self.learn_names_keys();
        self.log_moved = true;
        self.offer_logged_document(&decoded);
        if let Effect::IdentityRotated { old, new } = &effect {
            self.renamed(*old, *new);
        }
        if let Effect::IdentityRotated { old, new } = &effect
            && *old != self.identity()
        {
            self.events.push(Event::MemberKeysChanged {
                old: *old,
                new: *new,
            });
        }
        if let Effect::IdentityRotated { old, .. } = &effect
            && *old == self.identity()
            && let Some(Change::RotateIdentity(pb::RotateIdentity {
                statement: Some(statement),
                ..
            })) = decoded.change.clone()
        {
            self.events.push(Event::KeysChanged { statement });
        }
        if let Effect::MessageDeleted {
            channel,
            message_id,
        } = &effect
            && let Ok(id) = <[u8; 8]>::try_from(message_id.as_slice())
        {
            let (channel, id) = (*channel, u64::from_be_bytes(id));
            // A thread's root takes its replies with it.
            let (elsewhere, deleted) = self.named_elsewhere(channel, id);
            self.drop_edits(channel, |t| match t.edits() {
                // By the number another hub gave, that may be another message.
                Some((_, of)) if elsewhere.contains(&t.send_id) => Some(of) == deleted,
                edits => {
                    edits.is_some_and(|(of, _)| of == id) || t.thread.is_some_and(|t| t.id == id)
                }
            });
            self.own_one_goes(channel, id);
            // Nor does the hub of a failover get it again.
            let there = self.log_stay();
            self.sent.retain(|t| {
                t.channel != channel
                    || t.stay() != there
                    || (t.id != id
                        && taken_over::target(&t.text.content) != Some(id)
                        && t.text.thread.is_none_or(|t| t.id != id))
            });
            self.deletion_landed(channel, id);
            if let Some(ch) = self.channels.get_mut(&channel) {
                ch.missing.done_with(id);
            }
            self.events.push(Event::MessageDeleted { channel, id });
        }
        if let Some(Change::LostBranch(carried)) = &decoded.change {
            let c = self.community.as_ref();
            let left_out = |e: &Signed| c.is_some_and(|c| c.left_out(e));
            let there = carried.entries.iter().filter(|e| !left_out(e));
            let there: Vec<Signed> = there.cloned().collect();
            self.lost_were_carried(&there, &passed_over);
        }
        if let (Some(change), Ok(by)) = (&decoded.change, PublicKey::from_bytes(&decoded.author)) {
            self.settles_what_was_left(change, &by);
        }
        if let Effect::HubMoved(_) = &effect
            && let Some(hub) = self.moved_away()
        {
            self.events.push(Event::Moved {
                domain: hub.domain.to_string(),
                space: hub.space,
            });
        }
        let c = self.community.as_ref().expect("applied above");
        let was_waiting = self.tracker.waiting();
        let mut changed = self.tracker.observe(c, &effect, &|_| None);
        if !self.tracker.waiting() {
            let change = self.assignment.update(c, &self.tracker, &changed);
            if self.shared() {
                if was_waiting && sequence > 0 {
                    // Started part way: the groups found here are named
                    // as the server named them, and what this entry
                    // changed is the starting state, not a change.
                    self.name_groups(sequence);
                } else {
                    self.groups_changed(&change, sequence);
                    for name in &change.changed {
                        changed.extend(self.slot_channels(*name));
                    }
                    changed.sort_unstable();
                    changed.dedup();
                }
            }
        }
        self.events.push(Event::CommunityChanged);
        // What waited there goes on.
        changed.extend(settled);
        changed
    }

    /// Syncs the text channels' `group` an event names, or the group of
    /// `channel` where it names none (per-channel mode).
    fn sync_group(&mut self, group: Id, channel: Id) {
        if let Some(slot) = self.named_slot(group, channel) {
            self.sync_slot(slot);
        }
    }

    /// The slot of the group an event names, as [`Engine::sync_group`].
    fn named_slot(&self, group: Id, channel: Id) -> Option<Id> {
        if self.shared() && group != 0 {
            Some(group)
        } else {
            self.slot_of(channel)
        }
    }

    /// Raises [`Event::OwnDocument`] for an applied entry carrying a newer
    /// document of this identity than this device's, which another of its
    /// devices put in the log (a device added, say), once per version; and
    /// for one at this device's own version that differs from its own (two
    /// devices changed it apart, as a move and a removal at an old home),
    /// once per such document, for the app to merge by the tie rule.
    fn offer_logged_document(&mut self, entry: &pb::CommunityEntry) {
        let Some(Change::UpdateIdentity(u)) = &entry.change else {
            return;
        };
        if let Some(document) = u.document.clone() {
            self.offer_document(document);
        }
    }

    /// [`Self::offer_logged_document`], for a document from anywhere.
    fn offer_document(&mut self, document: Signed) {
        let Ok(d) = moose_core::identity::verify_document(&document) else {
            return;
        };
        if d.identity_key != self.keys.identity.public() {
            return;
        }
        let own = self.document_version();
        if d.version > own && d.version > self.offered_version {
            self.offered_version = d.version;
            self.events.push(Event::OwnDocument { document });
        } else if d.version == own
            && document != self.keys.document
            && self.offered_fork != Some(d.digest)
        {
            self.offered_fork = Some(d.digest);
            self.events.push(Event::OwnDocument { document });
        }
    }

    /// After one entry: becoming a member starts everything; otherwise the
    /// channels whose readers changed follow, and queued changes go on.
    fn after_entry(&mut self, changed: Vec<Id>) {
        let me = self.identity();
        let member = self.community.as_ref().is_some_and(|c| c.is_member(&me));
        if !self.member && member {
            return self.caught_up();
        }
        if self.member && !member {
            return self.no_longer_member();
        }
        self.give_up_unreadable();
        for channel in changed {
            self.sync_channel(channel);
        }
        let head = self.log_head();
        let came = |e: &Early| e.tried.sequence < e.logged && e.logged <= head;
        let slots = self.slots.iter();
        let due = slots.filter(|(_, s)| s.group.is_none() && s.early.values().any(came));
        for slot in due.map(|(&id, _)| id).collect::<Vec<_>>() {
            self.sync_slot(slot);
        }
        self.appended_for_catch_up();
        self.tell_contested();
        self.tell_restored();
        // Who may be in a call may have changed.
        self.sync_calls();
        self.submit_next();
        self.plan_names_key();
        // Who moderates may have changed.
        self.update_trust();
    }

    /// Whether the log is to be fetched before the text `send_id`, which the
    /// server refused in `channel`, is given back: once for each.
    fn asks_the_log(&mut self, channel: Id, send_id: &[u8]) -> bool {
        let fetching = self.fetching_entries;
        let reads = self.reads_texts(channel);
        let Some(ch) = self.channels.get_mut(&channel).filter(|_| reads) else {
            return false;
        };
        let text = matches!(ch.outbox.front(), Some(Outgoing::Text(_)));
        let first = ch.refused.as_deref() != Some(send_id);
        if text && first {
            ch.refused = Some(send_id.to_vec());
        }
        text && (first || fetching)
    }

    /// Whether something waits because the log doesn't list this device: the
    /// person is told, once, after [`UNLISTED_MS`].
    fn look_unlisted(&mut self) {
        let waits = |o: &Outgoing| match o {
            Outgoing::Text(t) => Some(t.queued_at.saturating_mul(1_000)),
            _ => None,
        };
        let waiting = |(id, ch): (&Id, &Channel)| {
            let first = ch.outbox.iter().filter_map(waits).min()?;
            self.reads_texts(*id).then_some(first)
        };
        let first = self.channels.iter().filter_map(waiting).min();
        match first.filter(|_| self.member && !self.log_lists_this_device()) {
            None => self.unlisted_at = None,
            // Its own document may be on its way.
            Some(first) => {
                let at = first.saturating_add(UNLISTED_MS);
                let soonest = self.now_ms + NAMES_RETRY_MAX_MS;
                self.unlisted_at.get_or_insert(at.max(soonest));
            }
        }
    }

    /// Gives up what waits to be sent in a channel that was deleted, or closed
    /// to this member: nothing would send it any more, or say so. One with the
    /// server now is for its answer to settle. A device the log doesn't list
    /// for now, as after another one changed the account's document, keeps
    /// what waits: it goes once the log has this device again. Nor while the
    /// log is still being fetched, which may open the channel again.
    fn give_up_unreadable(&mut self) {
        if self.fetching_entries {
            return;
        }
        let waits = |(id, ch): (&Id, &Channel)| (!ch.outbox.is_empty()).then_some(*id);
        let waiting: Vec<Id> = self.channels.iter().filter_map(waits).collect();
        for channel in waiting {
            if self.reads_texts(channel) {
                continue;
            }
            let from = usize::from(self.with_server(channel));
            let ch = self.channels.get_mut(&channel).expect("listed");
            let from = from.min(ch.outbox.len());
            for item in ch.outbox.split_off(from) {
                if let Outgoing::Text(text) = item {
                    self.give_up_text(channel, &text, UNREADABLE);
                }
            }
        }
        self.look_unlisted();
    }

    fn no_longer_member(&mut self) {
        // Kicked, banned or left: nothing more is sent here.
        self.member = false;
        self.removed = true;
        self.restores_no_more();
        self.changes.clear();
        self.unanswered = None;
        self.all_outside_ended();
        let mut written = Vec::new();
        for (&id, ch) in &mut self.channels {
            for item in ch.outbox.drain(..) {
                if let Outgoing::Text(text) = item
                    && text.relay.is_none()
                {
                    written.push((id, text));
                }
            }
        }
        for (id, text) in written {
            self.unsent(id, &text, REMOVED);
        }
        self.tell_restored();
        self.fail(None, REMOVED);
    }

    fn refused_entry(&mut self, e: EntryError) {
        self.fail(
            None,
            format!("The server sent a change that doesn't follow the community's rules ({e})."),
        );
    }

    /// The readers of `channel` at log sequence `sequence`.
    fn readers_at(&self, channel: Id, sequence: u64) -> Option<Readers> {
        let entry = self.log.get(usize::try_from(sequence).ok()?)?;
        let mut readers = self.tracker.readers_at(channel, sequence)?;
        readers.head = Head {
            sequence,
            hash: entry_hash(entry),
        };
        Some(readers)
    }

    fn current_readers(&self, channel: Id) -> Option<Readers> {
        self.readers_at(channel, self.community.as_ref()?.head_sequence)
    }

    /// The readers of `channel` at the log's head, if this device is one.
    /// A device that may no longer read commits nothing: MLS can't commit
    /// one's own removal, so it leaves that to other members.
    fn readers_with_me(&self, channel: Id) -> Option<Readers> {
        self.current_readers(channel)
            .filter(|r| r.devices.contains_key(&self.device.device_key()))
    }

    fn can_read(&self, channel: Id) -> bool {
        let newest = self.community.as_ref().map(|c| c.head_sequence);
        newest.is_some_and(|newest| {
            let me = self.device.device_key();
            self.tracker.read_since(channel, &me, newest)
        })
    }

    // -- Events ---------------------------------------------------------------

    fn event(&mut self, event: Option<pb::event::Event>) {
        use pb::event::Event as E;
        match event {
            Some(E::Superseded(side)) => {
                self.give_way(side);
            }
            Some(E::LostBranch(side)) => {
                self.offered_lost_branch(side);
                if !self.fetching_entries && self.member {
                    self.carry_lost_branch();
                    self.submit_next();
                }
            }
            // While fetching, the fetch brings it, but for one in the place of
            // an entry this log holds: only what follows that is fetched.
            Some(E::EntryAppended(entry)) if self.fetching_entries => {
                let held = self.log.len() as u64;
                if decode_entry(&entry).is_some_and(|e| e.sequence < held) {
                    let _ = self.take_entry(&entry);
                }
            }
            Some(E::EntryAppended(entry)) => {
                let changed = self.take_entry(&entry);
                self.after_entry(changed);
            }
            Some(E::GroupBehind(b)) => {
                // Readers changed, or a device that had no key packages of use
                // published some: ask for every missing device again.
                self.unclaimable.clear();
                if self.community.as_ref().map(|c| c.head_sequence) < Some(b.head_sequence) {
                    self.fetch_entries();
                }
                let slot = self.named_slot(b.group, b.channel);
                if let Some(slot) = slot {
                    self.moved_on(slot);
                }
                // A notice that only names a device to add ranks no one.
                let most = self.community.as_ref().map_or(0, |c| c.channels.len());
                let room = self.slots.len() < most + MAX_UNKNOWN_CHANNELS;
                if let Some(slot) = slot
                    .filter(|_| !b.ranked.is_empty())
                    .filter(|slot| room || self.slots.contains_key(slot))
                {
                    let ranked = b
                        .ranked
                        .iter()
                        .filter_map(|k| PublicKey::from_bytes(k).ok())
                        .collect();
                    self.slots.entry(slot).or_default().ranked = Some((b.head_sequence, ranked));
                }
                self.sync_group(b.group, b.channel);
            }
            Some(E::ToAddAnew(a)) => self.asked_to_add_anew(&a),
            Some(E::CallKeys(from)) => self.call_keys_came(from),
            Some(E::Commit(c)) => {
                if let Some(slot) = self.named_slot(c.group, c.channel) {
                    self.moved_on(slot);
                }
                self.sync_group(c.group, c.channel);
            }
            Some(E::Presence(p)) => {
                if let Ok(who) = PublicKey::from_bytes(&p.identity) {
                    let changed = if p.online {
                        self.online.insert(who)
                    } else {
                        self.online.remove(&who)
                    };
                    if changed {
                        if p.online {
                            self.somebody_may_add_anew();
                        }
                        self.online_changed();
                        self.events.push(Event::CommunityChanged);
                    }
                }
            }
            Some(E::VoiceChanged(v)) => {
                self.voice_changed(v, true);
                self.events.push(Event::CommunityChanged);
            }
            Some(E::Message(m)) => {
                self.server_clock.heard(m.server_time, self.now);
                let channel = m.channel;
                self.arrived(m, true);
                self.ask_late(channel);
            }
            Some(E::InboxChanged(_)) => self.events.push(Event::InboxChanged),
            Some(E::StatusChanged(s)) => {
                if let Some(row) = s.row {
                    self.status_changed(row);
                }
            }
            Some(E::AccountActivity(a)) => {
                self.events
                    .push(Event::AccountActivity { active: a.active });
            }
            Some(E::ReportsChanged(_)) => self.fetch_reports(true),
            Some(E::WebhookPostsWaiting(_)) => self.ask_posts(),
            Some(E::RenewRights(_)) => self.asked_to_renew_rights(),
            Some(E::IdentityUpdated(document)) => {
                let own = moose_core::identity::verify_document(&document)
                    .is_ok_and(|d| d.identity_key == self.keys.identity.public());
                if own {
                    self.events.push(Event::OwnDocument { document });
                }
            }
            Some(E::Attestation(a)) => {
                if let (Ok(signer), Some(signed)) =
                    (PublicKey::from_bytes(&a.signer), a.attestation)
                {
                    self.heard_attestation(signer, &signed);
                }
            }
            _ => {}
        }
    }

    // -- Channel groups -------------------------------------------------------

    /// Whether text channels share groups by readers here.
    fn shared(&self) -> bool {
        self.assignment.mode() == GroupMode::Shared
    }

    /// The group slot that carries `channel`: in per-channel mode the
    /// channel's own, named by it; with shared groups the one the log
    /// assigns, if any (none while the groups' names are being asked for).
    fn slot_of(&self, channel: Id) -> Option<Id> {
        if !self.shared() {
            return Some(channel);
        }
        if self.group_names.pending().is_some() {
            return None;
        }
        self.assignment.group_of(channel)
    }

    /// The channels the group in `slot` carries now, by the log, in id
    /// order.
    fn slot_channels(&self, slot: Id) -> Vec<Id> {
        if !self.shared() {
            return vec![slot];
        }
        if self.group_names.pending().is_some() {
            return Vec::new();
        }
        self.assignment
            .group(slot)
            .map(|g| g.channels.iter().copied().collect())
            .unwrap_or_default()
    }

    /// The channel whose readers stand for the slot's: every channel a
    /// group carries has the same readers.
    fn lead(&self, slot: Id) -> Id {
        self.slot_channels(slot).first().copied().unwrap_or(slot)
    }

    /// The readers of the group in `slot` at log sequence `sequence`, as
    /// those of a channel it carried then.
    fn slot_readers_at(&self, slot: Id, sequence: u64) -> Option<Readers> {
        if !self.shared() {
            return self.readers_at(slot, sequence);
        }
        let names = self.assignment.names_at(sequence);
        let channel = *names.get(&slot)?.first()?;
        self.readers_at(channel, sequence)
    }

    /// The sequence the slot's group must be committed at, at least,
    /// before its channels open: the newest entry that changed the readers
    /// of a channel it carries, moved one into it or started it.
    fn slot_newest(&self, slot: Id) -> u64 {
        let readers = self
            .slot_channels(slot)
            .into_iter()
            .filter_map(|c| self.tracker.newest(c))
            .max()
            .unwrap_or(0);
        let group = if self.shared() {
            self.assignment.group(slot).map_or(0, |g| g.newest)
        } else {
            0
        };
        readers.max(group)
    }

    /// Whether this device may send in a channel the slot carries, and so
    /// move its group; a replica's it never moves, nor one whose followers
    /// go by another log.
    fn may_commit(&self, slot: Id) -> bool {
        let channels = self.slot_channels(slot);
        !self.is_reading() && !self.log_differs() && channels.into_iter().any(|c| self.may_send(c))
    }

    /// The `group` a request about the slot names: 0 (the channel's own)
    /// in per-channel mode.
    fn request_group(&self, slot: Id) -> u64 {
        if self.shared() { slot } else { 0 }
    }

    /// Brings the group carrying `channel` in step with the server and the
    /// log, then sends what is queued.
    fn sync_channel(&mut self, channel: Id) {
        if let Some(slot) = self.slot_of(channel) {
            self.sync_slot(slot);
        }
    }

    /// Brings the group in `slot` in step with the server and the log,
    /// then sends what is queued. One step runs at a time per slot.
    fn sync_slot(&mut self, slot: Id) {
        if !self.member || !self.signed_in || self.giving_back() || self.log_differs() {
            return;
        }
        // Voice channels carry no messages; their call keys come later.
        let text = |channel: &Id| {
            self.community
                .as_ref()
                .and_then(|c| c.channels.get(channel))
                .is_some_and(|ch| ch.kind == moose_core::community::ChannelKind::Text)
        };
        let channels = self.slot_channels(slot);
        if !channels.iter().any(text) {
            return;
        }
        if !channels.iter().any(|&c| self.can_read(c)) {
            // Its group is kept: a later entry may give the view back
            // before any member's commit removes this device.
            self.outside_ended(slot);
            self.tell_unlisted(&channels);
            return;
        }
        let s = self.slots.entry(slot).or_default();
        if s.busy {
            s.again = true;
            return;
        }
        if s.retry_at.is_some_and(|at| self.now_ms < at) {
            s.turn_at = s.retry_at;
            return;
        }
        s.retry_at = None;
        s.busy = true;
        s.again = false;
        self.get_next_commits(slot);
    }

    /// Fetches the commits this device goes on by. In no group it looks for a
    /// welcome, from where it came to be out.
    fn get_next_commits(&mut self, slot: Id) {
        let s = self.slots.entry(slot).or_default();
        s.seek = None;
        if let Some(group) = &s.group {
            let from = group.epoch();
            self.get_commits(slot, from, 0, false);
        } else if s.out_at.is_some() {
            self.look_through(slot, false);
        } else {
            // Once it was looked through before, from the group that stands.
            let (start, epoch) = s.seen;
            let from = if epoch.saturating_sub(start) <= WELCOME_SEARCH {
                start
            } else {
                0
            };
            self.get_commits(slot, from, WELCOME_SEARCH as u32, false);
        }
    }

    fn get_commits(&mut self, slot: Id, from_epoch: u64, limit: u32, searching: bool) {
        let (channel, group) = (self.lead(slot), self.request_group(slot));
        self.request(
            Pending::Commits { slot, searching },
            Request::GetCommits(pb::GetCommits {
                group,
                channel,
                from_epoch,
                limit,
            }),
        );
    }

    /// The server refused the slot's send or commit as behind its group or
    /// the log: brings both in step and tries again, ever later while that
    /// brings nothing new.
    fn refused_as_behind(&mut self, slot: Id) {
        let now = self.now_ms;
        let s = self.slots.entry(slot).or_default();
        let wait = REFUSED_WAITS_MS[s.refusals.min(REFUSED_WAITS_MS.len() - 1)];
        s.refusals += 1;
        s.retry_at = (wait > 0).then_some(now + wait);
        self.sync_slot(slot);
    }

    /// Something new came that the slot's group may follow: a send or
    /// commit refused as behind is tried again now.
    fn moved_on(&mut self, slot: Id) {
        let now = self.now_ms;
        if let Some(s) = self.slots.get_mut(&slot) {
            (s.refusals, s.moving) = (0, 0);
            if s.retry_at.take().is_some() {
                s.turn_at = Some(now);
            }
        }
    }

    /// The step ended: runs another sync if one was asked for meanwhile.
    fn idle(&mut self, slot: Id) {
        let s = self.slots.entry(slot).or_default();
        s.busy = false;
        if s.again {
            self.sync_slot(slot);
        }
    }

    /// What waits for the slot is offered again in a moment: the server is
    /// still being given the conversation. Where that goes on, the person is
    /// told what it waits for.
    fn offer_later(&mut self, slot: Id) {
        let s = self.slots.entry(slot).or_default();
        s.turn_at = Some(self.now_ms + MOVING_RETRY_MS);
        s.moving = s.moving.saturating_add(1);
        if s.moving == LEFT_TRIES {
            self.fail(Some(self.lead(slot)), STILL_MOVING);
        }
        self.idle(slot);
    }

    /// Marks each channel of the slot not ready: its group is gone.
    fn unready(&mut self, slot: Id) {
        for channel in self.slot_channels(slot) {
            self.channels.entry(channel).or_default().ready = false;
        }
    }

    /// Keeps the keys `group` holds for each channel it carries, for the
    /// group that carries the channel next, which went on without this
    /// device ([`Channel::left_out`]).
    fn keep_keys(channels: &mut BTreeMap<Id, Channel>, group: &Group) {
        for channel in group.channels() {
            let ch = channels.entry(channel).or_default();
            ch.kept_keys.extend(group.channel_keys(channel));
            ch.left_out = true;
        }
    }

    fn commits(&mut self, slot: Id, searching: bool, page: CommitsPage) -> Result<(), ClientError> {
        let mut came = BTreeSet::new();
        let read = self.read_commits(slot, searching, page, &mut came);
        // Once for the page: each asks the server for messages again.
        for channel in came {
            self.keys_came(channel);
        }
        read
    }

    /// Reads the page for [`Engine::commits`]; `came` gets the channels in
    /// use whose older messages may open now.
    fn read_commits(
        &mut self,
        slot: Id,
        searching: bool,
        page: CommitsPage,
        came: &mut BTreeSet<Id>,
    ) -> Result<(), ClientError> {
        let CommitsPage {
            commits: page,
            mut moved,
        } = page;
        let s = self.slots.entry(slot).or_default();
        s.seen = (page.start, page.epoch);
        let has_group = s.group.is_some();
        if !has_group {
            if page.epoch == 0 {
                return self.start_group(slot);
            }
            let reading = self.is_reading();
            let s = self.slots.entry(slot).or_default();
            s.outside.group_head = Some(page.head_sequence);
            // A replica is only behind its hub.
            let was_out = s.out_at.is_some();
            s.out_at = s.out_at.filter(|at| reading || at.stands(&page));
            let elsewhere = was_out && s.out_at.is_none();
            // A name formed again: the group the server keeps under it is
            // the one that ended before the log formed this one, which no
            // commit carries yet.
            if self.slots[&slot]
                .started_at
                .is_some_and(|at| page.head_sequence < at)
                && self.may_commit(slot)
            {
                return self.restart_group(slot, page.epoch);
            }
            let s = self.slots.get_mut(&slot).expect("present");
            if let Some(seek) = s.seek.take().filter(|_| !elsewhere) {
                return self.looked_at(slot, seek, &page);
            }
            if !searching && (elsewhere || page.epoch > WELCOME_SEARCH) {
                // Look among the newest commits for the one that added
                // this device.
                let from = page.epoch.saturating_sub(WELCOME_SEARCH);
                self.get_commits(slot, from, 0, true);
                return Ok(());
            }
            self.try_page(slot, &page);
            return Ok(());
        }
        if self.group_forked(slot, &page) {
            // At once: what is sealed in it opens for nobody here.
            self.doubt_group(slot);
            self.let_go(slot)?;
            self.slots.entry(slot).or_default().out_at = None;
            self.try_welcomes(slot, Vec::new());
            return Ok(());
        }
        if self.group_lost(slot, &page) {
            self.doubt_group(slot);
            return self.let_go_of_lost(slot, &page);
        }
        let head = self.community.as_ref().map_or(0, |c| c.head_sequence);
        let mut ask = None;
        for commit in &page.commits {
            let s = &self.slots[&slot];
            let group = s.group.as_ref().expect("checked above");
            if commit.epoch < group.epoch() {
                continue;
            }
            // The next epoch replaces this one's secrets, so every channel
            // the group ran for here is carried first.
            ask = self.ask_segments(slot);
            if ask.is_some() {
                break;
            }
            if let Some(sent) = self.slots[&slot].sent_commit.clone() {
                // The answer to this device's commit was lost with a
                // connection: it either landed here or lost to this one.
                let s = self.slots.get_mut(&slot).expect("present");
                s.sent_commit = None;
                let unordered = std::mem::take(&mut s.unordered);
                let group = s.group.as_mut().expect("checked above");
                if sent == commit.commit {
                    group.merge_own_commit(&self.device)?;
                    moved = true;
                    self.own_change_ordered(slot, unordered);
                    self.added_anew(slot);
                    came.extend(self.hand_on_left(slot));
                    self.keep(Keep::Now);
                    continue;
                }
                group.discard_own_commit(&self.device)?;
                self.keep(Keep::Now);
                if unordered {
                    self.drop_unordered(slot)?;
                    self.slots.get_mut(&slot).expect("present").again = true;
                    self.idle(slot);
                    return Ok(());
                }
            }
            let start = self.slots[&slot]
                .group
                .as_ref()
                .expect("checked above")
                .start();
            if replaces(slot, commit) && commit.epoch != start {
                return self.group_replaced(slot, commit, &page);
            }
            if commit.head_sequence > head {
                // The commit names entries this device hasn't replayed yet:
                // fetched again a few times, then the server is taken for
                // hiding them. A fetch that brings them syncs the group at
                // once; one still unanswered is waited for.
                let now = self.now_ms;
                let s = self.slots.get_mut(&slot).expect("present");
                let (fetches, due) = match s.beyond {
                    Some((h, n, at)) if h == commit.head_sequence => (n, at),
                    _ => (0, now),
                };
                if now < due {
                    s.turn_at = Some(due);
                } else if self.fetching_entries {
                    s.turn_at = Some(now + catch_up::RETRY_MS);
                } else if fetches < BEYOND_FETCHES {
                    let next = now + catch_up::RETRY_MS * 3u64.pow(fetches);
                    s.beyond = Some((commit.head_sequence, fetches + 1, next));
                    s.turn_at = Some(next);
                    self.fetch_entries();
                } else if !self.gossip.hiding {
                    self.hiding_found();
                }
                self.idle(slot);
                return Ok(());
            }
            // Taken out while the commit is judged, which reads the log.
            let mut group = self
                .slots
                .get_mut(&slot)
                .and_then(|s| s.group.take())
                .expect("checked above");
            let before = group.head().map_or(0, |h| h.sequence);
            let mut wrong_by = None;
            let readers = |h: Head| {
                self.slot_readers_at(slot, h.sequence)
                    .ok_or(EncryptionError::UnknownHead)
            };
            let result =
                (self.device).judge_commit(&mut group, &commit.commit, readers, &mut wrong_by);
            // Reading a commit uses up the secret it was sealed with, also
            // where it is refused.
            self.keep(Keep::Now);
            let s = self.slots.get_mut(&slot).expect("present");
            s.group = Some(group);
            let by = match result {
                Ok(by) => by,
                Err(e) => {
                    // Of a server that failed: both sides' groups went on, and
                    // nobody broke one.
                    let forked = self.stood_before_a_failover(slot);
                    self.doubt_group(slot);
                    if let Some(by) = wrong_by {
                        self.note_meddling(slot, by, before, commit.epoch);
                    } else if !forked && !self.log_differs() {
                        let by = apart::key(&commit.sent_by);
                        // Lacking keys, as in a group an earlier version
                        // joined, it can't read some that are as they should
                        // be, nor by a wrong clock.
                        let group = self.slots[&slot].group.as_ref();
                        let sure = group.is_some_and(|g| self.device.holds_its_keys(g))
                            && self.is_their_doing(&e);
                        self.note_broken(slot, by, before, commit.epoch, sure);
                    }
                    // A group that replaced this one later on is joined, also
                    // where this page ends before it; else this device
                    // replaces it, if it may send.
                    if page.start > commit.epoch {
                        return self.group_replaced(slot, commit, &page);
                    }
                    if self.may_commit(slot) {
                        return self.replace_in_turn(slot, page.epoch);
                    }
                    // One that went on at a hub that failed can't follow.
                    if !self.moved_between(before, commit.head_sequence) {
                        self.fail(
                            Some(self.lead(slot)),
                            format!("A change to this channel's encryption was refused ({e})."),
                        );
                    }
                    if self.is_reading() || self.log_differs() {
                        self.idle(slot);
                        return Ok(());
                    }
                    // It opens nothing more here: out of the group, it asks
                    // to be added anew.
                    self.let_go(slot)?;
                    self.slots.entry(slot).or_default().out_at = Some(OutAt::of(commit));
                    let seek = Seek::new(commit.epoch, self.log_head(), false);
                    return self.looked_at(slot, seek, &page);
                }
            };
            moved = true;
            s.beyond = None;
            s.refusals = 0;
            if let Some(group) = s.group.take_if(|g| !g.is_active()) {
                s.out_at = Some(OutAt::of(commit));
                // Removed from the group: it can't be read until re-added,
                // and a welcome back to the same group id needs the old
                // one gone from the store.
                let readers = group
                    .head()
                    .and_then(|h| self.slot_readers_at(slot, h.sequence))
                    .filter(|r| self.holds_me(r));
                if let Some(readers) = readers {
                    self.taken_out(slot, &group, &readers);
                    self.note_meddling(slot, by, before, commit.epoch);
                }
                group.delete(&self.device)?;
                self.unready(slot);
                break;
            }
            self.stepped(slot);
            self.added_anew(slot);
            came.extend(self.hand_on_left(slot));
        }
        // Before a commit of this device's own, too.
        if let Some((of, request)) = ask.or_else(|| self.ask_segments(slot)) {
            let page = Some(Box::new(CommitsPage {
                commits: page,
                moved,
            }));
            self.request(Pending::Segments { slot, of, page }, request);
            return Ok(());
        }
        let epoch = self.slots[&slot].group.as_ref().map_or(0, Group::epoch);
        if page.epoch > epoch && moved {
            self.get_next_commits(slot);
            return Ok(());
        }
        self.follow_log(slot)
    }

    /// Drops a group started here whose first commit another commit beat
    /// to the server, going back to the group it would have replaced.
    fn drop_unordered(&mut self, slot: Id) -> Result<(), ClientError> {
        let s = self.slots.entry(slot).or_default();
        s.unordered = false;
        if let Some(group) = s.group.take() {
            let was_given = |c: &Id| {
                let made = group.key_now(*c);
                let mut held = group.channel_keys(*c).into_iter();
                held.any(|k| made != Some((k.epoch, k.key)))
            };
            let given = group.start() > 0 || group.channels().iter().any(was_given);
            if s.previous.is_none() && given {
                // It replaced no group of this device's (a restart after
                // being left out): its keys are the ones kept from the
                // group replaced before. At epoch 0 too, where the server
                // was put back to before all of the group's changes.
                Self::keep_keys(&mut self.channels, &group);
            }
            group.delete(&self.device)?;
        }
        s.group = s.previous.take();
        Ok(())
    }

    /// Whether a refusal of a group's commits or segments means only that
    /// the group ended, or moved on, in entries this device hasn't
    /// replayed yet: with shared groups, a group's channels move between
    /// groups and a group ends, so the server may know a group no longer
    /// stands before this device does.
    fn behind_on_groups(&self, code: ErrorCode) -> bool {
        self.shared() && matches!(code, ErrorCode::NotPermitted | ErrorCode::NotFound)
    }

    /// A refusal of a group's commits or segments: caught up from once per
    /// log head where it may mean this device is behind, else told, so a
    /// refusal that stands doesn't send requests without end unseen.
    fn group_refused(&mut self, slot: Id, code: ErrorCode, message: String) {
        let head = self.community.as_ref().map_or(0, |c| c.head_sequence);
        let first = self
            .slots
            .get_mut(&slot)
            .is_none_or(|s| s.refused_at.replace(head) != Some(head));
        if first && self.behind_on_groups(code) {
            self.fetch_entries();
        } else {
            self.fail(Some(self.lead(slot)), message);
        }
    }

    /// Whether this device commits the change the slot's group needs now.
    /// One about to send does, at once; else the device the server ranked
    /// first does at once, the one ranked r after 10 s + 3 s × r, and one
    /// given no rank after 10 s + 3 s × its place among the group's readers
    /// by the same order, so a silent first choice hands over to one device
    /// at a time. A change that moves the group to a newer head (`claim`)
    /// is made only under the server's claim on it, so no two devices
    /// compute it; adding a device that has since published packages moves
    /// no head and needs none. A group's replacement after a commit every
    /// device refuses doesn't come here ([`Engine::replace_in_turn`]): the
    /// claim is keyed by log head, which the refused commit already covers.
    /// It and an orphaned group's start have turns of their own
    /// ([`Engine::start_turn`], [`Engine::claim_restart`]).
    ///
    /// The only device that reads there waits for nobody and claims nothing:
    /// a claim still held is one of a device that reads there no more, such
    /// as this person's from before a change of keys.
    /// Nor does a change that takes a device out: whoever was removed reads on
    /// until it is made, and a claim may be one of somebody who never makes
    /// it. Two who compute it cost less than that.
    /// `own`: one of this member's devices is to be added.
    fn my_turn(&mut self, slot: Id, claim: bool, own: bool) -> Turn {
        // A replica takes no commit, whatever is queued for the hub, and a
        // hub with another log none built on this one.
        if self.sending(slot) && !self.is_reading() && !self.log_differs() {
            return Turn::Now;
        }
        // A reader who may send in none of the group's channels never
        // commits there: the server would refuse its claim and commit.
        if !self.may_commit(slot) {
            return Turn::Later;
        }
        let Some(readers) = self.readers_with_me(self.lead(slot)) else {
            return Turn::Later;
        };
        let head = readers.head.sequence;
        let newest = self.slot_newest(slot);
        let (me, identity) = (self.device.device_key(), self.identity());
        if readers.devices.keys().eq([&me]) {
            return Turn::Now;
        }
        let now = self.now_ms;
        let s = self.slots.entry(slot).or_default();
        let group = s.group.as_ref();
        let present: Vec<PublicKey> = group.map_or_else(Vec::new, |g| {
            g.members().into_iter().map(|(_, d)| d).collect()
        });
        // The claim is on the group until a commit is made: entries that came
        // since are carried by it as well.
        let made = group.and_then(Group::head).map_or(0, |h| h.sequence);
        if s.lease == Some(head) || s.lease.is_some_and(|h| h > made) {
            return Turn::Now;
        }
        let removes = present.iter().any(|d| !readers.devices.contains_key(d));
        let since = match s.waiting {
            Some((h, since)) if h == newest => since,
            _ => {
                s.waiting = Some((newest, now));
                now
            }
        };
        let ranked = s.ranked.as_ref().filter(|(h, _)| *h == newest);
        let ranked = ranked.map(|(_, ranked)| ranked);
        let rank = ranked.and_then(|r| r.iter().position(|d| *d == me));
        let own = own && ranked.is_none();
        let wait = match rank {
            Some(0) => 0,
            Some(r) => TURN_WAIT_MS + TURN_STEP_MS * r as u64,
            None => {
                let order =
                    |d: &PublicKey| moose_e2ee::encryption::committer_order(slot, newest, d);
                let mine = order(&me);
                let before = |d: &&PublicKey| order(d) < mine;
                if own {
                    let mine = |d: &&PublicKey| readers.devices.get(d) == Some(&identity);
                    let place = present.iter().filter(before).filter(mine).count();
                    OWN_TURN_MS * (1 + place as u64)
                } else {
                    let place = readers.devices.keys().filter(before).count();
                    TURN_WAIT_MS + TURN_STEP_MS * place as u64
                }
            }
        };
        let held = s.lease_held_until.filter(|_| !removes);
        let at = (since + wait).max(held.unwrap_or(0));
        if now < at {
            s.turn_at = Some(at);
            return Turn::Later;
        }
        if !claim || removes {
            return Turn::Now;
        }
        self.request(
            Pending::Lease { slot, head },
            Request::ClaimCommit(pb::ClaimCommit {
                group: slot,
                head_sequence: head,
                restart_at: 0,
            }),
        );
        Turn::Claiming
    }

    /// Whether this device has texts or keyring messages queued in a
    /// channel the slot carries: they wait on the group being current.
    fn sending(&self, slot: Id) -> bool {
        self.slot_channels(slot)
            .iter()
            .any(|c| self.channels.get(c).is_some_and(|ch| !ch.outbox.is_empty()))
    }

    /// Whether this device may send in `channel`.
    fn may_send(&self, channel: Id) -> bool {
        let me = self.identity();
        self.can_read(channel)
            && self.community.as_ref().is_some_and(|c| {
                c.channel_permissions(&me, channel, self.now)
                    .contains(Permissions::SEND_MESSAGES)
            })
    }

    /// A group started here at group epoch `at` under `head`: one carrying
    /// the channel it is named by in per-channel mode, else one carrying no
    /// channel until the server's segments say where each starts.
    fn new_group(&self, slot: Id, at: u64, head: Head) -> Result<Group, EncryptionError> {
        if self.shared() {
            self.device.create_shared_group(slot, at, head)
        } else {
            self.device.create_group(slot, at, head)
        }
    }

    /// Every device refused an ordered commit (this one did): a new group
    /// replaces the slot's, starting at the server's epoch `at` under the
    /// log's current head, with every device the log entitles. It keeps
    /// the old group's keys, and each channel goes on in it from its epoch
    /// after the old group's epoch `at`, so history still opens.
    fn replace_group(&mut self, slot: Id, at: u64) -> Result<(), ClientError> {
        if self.contested() {
            self.outside(slot);
            return Ok(());
        }
        let Some(readers) = self.readers_with_me(self.lead(slot)) else {
            self.idle(slot);
            return Ok(());
        };
        let mut group = self.new_group(slot, at, readers.head)?;
        let s = self.slots.get_mut(&slot).expect("synced slot");
        let previous = s.group.take().expect("a group to replace");
        if self.assignment.mode() == GroupMode::Shared {
            for c in previous.carried() {
                let epoch = c.channel_start + at.saturating_sub(c.group_start);
                group.carry(c.channel, epoch + 1, at + 1, c.keys);
            }
        } else {
            group.adopt_keys(previous.epoch_keys());
        }
        s.previous = Some(previous);
        s.group = Some(group);
        s.unordered = true;
        self.follow_log(slot)
    }

    /// Gives `group` the keys kept for the channels it carries.
    fn takes_kept_keys(&mut self, group: &mut Group) {
        for channel in group.channels() {
            let ch = self.channels.entry(channel).or_default();
            group.adopt_channel_keys(channel, std::mem::take(&mut ch.kept_keys));
            (ch.inherited, ch.left_out) = (false, false);
        }
    }

    /// Starts a group at the slot's epoch `at` for a device that no group
    /// holds ([`Engine::outside`]), or that held the channels of a group
    /// formed again under a name the server keeps at an epoch past 0,
    /// keeping the keys it held.
    fn restart_group(&mut self, slot: Id, at: u64) -> Result<(), ClientError> {
        if !self.may_restart(slot) {
            self.idle(slot);
            return Ok(());
        }
        let Some(readers) = self.readers_with_me(self.lead(slot)) else {
            self.idle(slot);
            return Ok(());
        };
        let mut group = self.new_group(slot, at, readers.head)?;
        self.takes_kept_keys(&mut group);
        let s = self.slots.get_mut(&slot).expect("synced slot");
        s.group = Some(group);
        s.unordered = true;
        self.follow_log(slot)
    }

    /// Another device replaced the slot's group, which ended for this device
    /// at `commit`, one of the page's: it leaves the group, keeps its keys, and
    /// joins the newest one that lets it in, by its welcome (or waits to be
    /// added). The very newest may be one that nobody can join.
    fn group_replaced(
        &mut self,
        slot: Id,
        commit: &pb::GroupCommit,
        page: &pb::Commits,
    ) -> Result<(), ClientError> {
        let (now, log) = (self.now_ms, self.log_head());
        let s = self.slots.get_mut(&slot).expect("synced slot");
        s.rounds.over(now);
        s.out_at = Some(OutAt::of(commit));
        s.outside.replaced_at = Some(commit.epoch);
        s.outside.started_by.clear();
        if let Some(group) = s.group.take() {
            let before = group.head().map_or(0, |h| h.sequence);
            s.outside.stood_at = Some((before, commit.epoch));
            Self::keep_keys(&mut self.channels, &group);
            group.delete(&self.device)?;
            self.keep(Keep::Now);
        }
        self.unready(slot);
        self.looked_at(slot, Seek::new(commit.epoch, log, false), page)
    }

    fn log_head(&self) -> u64 {
        self.community.as_ref().map_or(0, |c| c.head_sequence)
    }

    /// Looks through the commits of the slot's group for one that lets this
    /// device in, however many pages they are: from the one it came to be out
    /// at, else from the group's first; and `starts` a group itself if there
    /// is none. Nobody should find a new group where they had a place.
    fn look_through(&mut self, slot: Id, starts: bool) {
        let log = self.log_head();
        let s = self.slots.entry(slot).or_default();
        let from = s.out_at.map_or(s.seen.0, |at| at.epoch);
        let looked = s.looked.filter(|l| l.log == log && l.from <= from);
        let from = looked.map_or(from, |l| l.until.max(from));
        s.seek = Some(Seek::new(from, log, starts));
        self.get_commits(slot, from, 0, false);
    }

    /// Joins the slot's group by a welcome in `page`. The commits of a large
    /// group may be a page each: where this one ends before the newest, the
    /// look goes on with those of the group that stands.
    fn try_page(&mut self, slot: Id, page: &pb::Commits) {
        let found = Candidate::among(&page.commits);
        let Some((first, last)) = page.commits.first().zip(page.commits.last()) else {
            return self.try_welcomes(slot, found);
        };
        if last.epoch + 1 >= page.epoch {
            return self.try_welcomes(slot, found);
        }
        let mut seek = Seek::new(first.epoch, self.log_head(), false);
        seek.found = found;
        seek.next = page.start.max(last.epoch + 1);
        let next = seek.next;
        self.slots.entry(slot).or_default().seek = Some(seek);
        self.get_commits(slot, next, 0, false);
    }

    /// One page of such a look.
    fn looked_at(
        &mut self,
        slot: Id,
        mut seek: Seek,
        page: &pb::Commits,
    ) -> Result<(), ClientError> {
        let there = page.commits.iter().filter(|c| c.epoch >= seek.next);
        let there: Vec<_> = there.cloned().collect();
        seek.found.extend(Candidate::among(&there));
        // Each that began while this device is out, not only the first.
        let out = &mut self.slots.entry(slot).or_default().outside;
        if let Some((before, noted)) = &mut out.stood_at {
            let starts = there.iter().filter(|c| c.epoch >= *noted);
            let starts = starts.filter(|c| replaces(slot, c));
            let starts = starts.filter_map(|c| Started::of(c, *before));
            out.started_by.extend(starts);
            let more = out.started_by.len().saturating_sub(STARTS_NOTED);
            out.started_by.drain(..more);
            *noted = there.last().map_or(*noted, |c| c.epoch + 1).max(*noted);
        }
        let s = self.slots.entry(slot).or_default();
        let last = there.last().map(|c| c.epoch + 1);
        // The server may order one while it puts the page together, which
        // then lacks it. Lacking it twice, it is gone.
        let lacks = last.is_none() && seek.next < page.epoch && !seek.asked_again;
        if lacks || last.is_some_and(|last| last < page.epoch) {
            seek.next = last.unwrap_or(seek.next);
            seek.asked_again = lacks;
            let next = seek.next;
            s.seek = Some(seek);
            self.get_commits(slot, next, 0, false);
            return Ok(());
        }
        // What it went on from was looked through before.
        let before = s
            .looked
            .filter(|l| l.log == seek.log && l.until >= seek.from);
        s.looked = Some(Looked {
            from: before.map_or(seek.from, |l| l.from.min(seek.from)),
            until: page.epoch,
            log: seek.log,
        });
        if seek.starts && seek.found.is_empty() {
            return self.start_again(slot, page.epoch);
        }
        self.try_welcomes(slot, seek.found);
        Ok(())
    }

    /// Starts the slot's group here, committed under the log's first entry
    /// so the server orders it; another device starting it first wins.
    fn start_group(&mut self, slot: Id) -> Result<(), ClientError> {
        if self.contested() {
            self.outside(slot);
            return Ok(());
        }
        if self.log.is_empty() {
            self.idle(slot);
            return Ok(());
        }
        match self.my_turn(slot, true, false) {
            Turn::Now => {}
            Turn::Later => {
                self.idle(slot);
                return Ok(());
            }
            Turn::Claiming => return Ok(()),
        }
        let first = &self.log[0];
        let start = Head {
            sequence: 0,
            hash: entry_hash(first),
        };
        let mut group = self.new_group(slot, 0, start)?;
        // Not only its first: where the server was put back to before all of
        // the group's changes, this device has the keys of what was read then.
        self.takes_kept_keys(&mut group);
        let s = self.slots.entry(slot).or_default();
        s.group = Some(group);
        s.unordered = true;
        self.follow_log(slot)
    }

    fn try_welcomes(&mut self, slot: Id, mut candidates: Vec<Candidate>) {
        let out_at = self.slots.get(&slot).and_then(|s| s.out_at);
        candidates.retain(|c| out_at.is_none_or(|at| c.epoch >= at.epoch));
        if let Some(s) = self.slots.get(&slot) {
            let head = self.community.as_ref().map(Head::of);
            candidates.retain(|c| {
                let welcome = (c.group.clone(), c.epoch);
                let early = s.early.get(&welcome).map(|e| e.tried);
                !s.no_welcome.contains(&welcome) && (early.is_none() || early != head)
            });
        }
        let Some(candidate) = candidates.pop() else {
            return self.outside(slot);
        };
        let epoch = candidate.epoch;
        let (channel, group) = (self.lead(slot), self.request_group(slot));
        self.request(
            Pending::Welcome {
                slot,
                candidate,
                rest: candidates,
            },
            Request::GetWelcome(pb::GetWelcome {
                group,
                open: false,
                channel,
                epoch,
            }),
        );
    }

    fn welcome(
        &mut self,
        slot: Id,
        candidate: Candidate,
        rest: Vec<Candidate>,
        welcome: &[u8],
        tree: &[u8],
    ) -> Result<(), ClientError> {
        let joined = {
            let this = &*self;
            let readers = |head: Head| {
                this.slot_readers_at(slot, head.sequence)
                    .filter(|r| r.head == head)
                    .ok_or(EncryptionError::UnknownHead)
            };
            if this.shared() {
                this.device
                    .join_shared_at(welcome, tree, candidate.head, readers)
            } else {
                this.device.join_at(welcome, tree, candidate.head, readers)
            }
        };
        // Opening a welcome uses up the key package it was made with.
        self.keep(Keep::Now);
        if self.is_no_way_in(slot, &candidate, &joined) {
            // One that opens with no package of this device's may be made with
            // one it lost.
            let lost = matches!(joined, Err(EncryptionError::NotWelcomed));
            let sure = !lost || self.could_be_added();
            let (by, before) = (candidate.sent_by, candidate.logged);
            self.note_broken(slot, by, before, candidate.epoch, sure);
        }
        match joined {
            // The group must be the one the ordered commit names, standing
            // where the server ordered it, or its epochs would name others'
            // and its commits would never be ordered.
            Ok(group)
                if group.epoch() != candidate.epoch + 1 || group.group_id() != candidate.group =>
            {
                group.delete(&self.device)?;
                self.try_welcomes(slot, rest);
            }
            Ok(mut group) => {
                self.takes_kept_keys(&mut group);
                let told = group.take_names_keys();
                let s = self.slots.entry(slot).or_default();
                s.group = Some(group);
                s.alone_with = AloneWith::of(&candidate);
                s.early.clear();
                s.unordered = false;
                s.busy = false;
                s.traced.clear();
                self.outside_ended(slot);
                for channel in self.slot_carries(slot) {
                    self.stands_in_another(slot, channel);
                }
                if let Some(told) = told {
                    self.learn_carried_names_keys(&CarriedNamesKeys::told(&told));
                }
                // Catch up with the commits after the one that added it.
                self.sync_slot(slot);
            }
            Err(e) => {
                let head = self.community.as_ref().map(Head::of);
                if let Some(tried) = head.filter(|_| e == EncryptionError::UnknownHead) {
                    let early = &mut self.slots.entry(slot).or_default().early;
                    early.retain(|_, e| e.tried == tried || e.logged > tried.sequence);
                    let logged = candidate.logged;
                    let welcome = (candidate.group, candidate.epoch);
                    early.insert(welcome, Early { tried, logged });
                }
                self.try_welcomes(slot, rest);
            }
        }
        Ok(())
    }

    /// Whether this device couldn't join by this welcome for what somebody did,
    /// and not only because it is for others.
    fn is_no_way_in(
        &self,
        slot: Id,
        candidate: &Candidate,
        joined: &Result<Group, EncryptionError>,
    ) -> bool {
        // A group as it was handed on says nothing of who spoiled it.
        let started =
            candidate.starts() && self.log_head() >= candidate.logged && !self.log_differs();
        match joined {
            Ok(group) => {
                started
                    && (group.epoch() != candidate.epoch + 1 || group.group_id() != candidate.group)
            }
            Err(EncryptionError::KeysWithheld) => true,
            // It leaves this device out, or no package of its opens it.
            Err(EncryptionError::NotWelcomed) => {
                started
                    && self
                        .left_out_by(slot)
                        .iter()
                        .any(|s| s.epoch == candidate.epoch)
            }
            Err(_) => started,
        }
    }

    /// With the group at the server's epoch: commits it to the log's
    /// readers if they changed, claiming key packages for devices to add;
    /// otherwise sends what is queued.
    fn follow_log(&mut self, slot: Id) -> Result<(), ClientError> {
        let Some(readers) = self.readers_with_me(self.lead(slot)) else {
            self.idle(slot);
            return Ok(());
        };
        let newest = self.slot_newest(slot);
        // A group that ended while an answer was out follows nothing.
        let Some((s, group)) = self
            .slots
            .get(&slot)
            .and_then(|s| s.group.as_ref().map(|g| (s, g)))
        else {
            return Ok(());
        };
        let members: BTreeSet<PublicKey> = group.members().into_iter().map(|(_, d)| d).collect();
        let mut returned = self.returned(group, &readers);
        returned.extend(self.asked_anew(slot, group));
        let missing: Vec<PublicKey> = readers
            .devices
            .keys()
            .filter(|d| !members.contains(d) || returned.contains(d))
            .filter(|d| match s.unordered {
                true => self.may_be_started_with(d),
                false => self.may_be_claimed(d),
            })
            .copied()
            .collect();
        let extra = members.iter().any(|d| !readers.devices.contains_key(d));
        let behind = group.head().is_none_or(|h| h.sequence < newest);
        let me = self.identity();
        let own = (missing.iter()).any(|d| readers.devices.get(d) == Some(&me));
        if s.unordered || extra || behind || !missing.is_empty() {
            let unordered = s.unordered;
            // Too many changes of this member's: one that follows a newer entry
            // has an allowance of its own.
            let held = s
                .not_before
                .filter(|(at, n)| self.now_ms < *at && newest <= *n);
            if let Some((at, _)) = held.filter(|_| !unordered) {
                self.slots.get_mut(&slot).expect("synced slot").turn_at = Some(at);
                if !behind && !extra {
                    return self.in_step(slot);
                }
                self.idle(slot);
                return Ok(());
            }
            // A group started here commits its first epoch at once: its
            // turn was taken before it was made.
            if !unordered {
                match self.my_turn(slot, behind || extra, own) {
                    Turn::Now => {}
                    // Meanwhile a group behind on no entry reads and sends
                    // as it is: only a device to add awaits the commit.
                    Turn::Later if !behind && !extra => return self.in_step(slot),
                    Turn::Later => {
                        self.idle(slot);
                        return Ok(());
                    }
                    Turn::Claiming => return Ok(()),
                }
            }
            let s = self.slots.get_mut(&slot).expect("synced slot");
            if missing.is_empty() {
                return self.commit(slot, &readers);
            }
            s.claims.clear();
            for device in missing {
                s.claims.insert(device, None);
            }
            let devices: Vec<PublicKey> = s.claims.keys().copied().collect();
            if devices.len() == 1 || self.is_bounded(slot) {
                self.claim_each(slot, devices);
                return Ok(());
            }
            for devices in devices.chunks(CLAIMS_IN_ONE) {
                let devices = devices.to_vec();
                let device_keys = devices.iter().map(PublicKey::to_vec).collect();
                self.request(
                    Pending::Claims { slot, devices },
                    Request::ClaimKeyPackages(pb::ClaimKeyPackages { device_keys }),
                );
            }
            return Ok(());
        }
        // Nothing awaits a commit: the next change's turn counts afresh.
        let s = self.slots.get_mut(&slot).expect("synced slot");
        s.waiting = None;
        s.turn_at = None;
        s.lease = None;
        s.lease_held_until = None;
        self.in_step(slot)
    }

    /// With shared groups: the channels the slot's group ran for where it
    /// stands, by the log, whose segment there isn't known: a group is joined
    /// without any, and a channel is placed in one, or moved out of it again,
    /// while this device is away. Each comes with the entry that took it out
    /// since, if one did. Only channels this device has read ever since that
    /// point: what it stopped reading in between, it gets no keys of.
    fn lacks(&self, slot: Id) -> Vec<(Id, Option<u64>)> {
        let Some(s) = self.slots.get(&slot).filter(|_| self.shared()) else {
            return Vec::new();
        };
        let ordered = s.group.as_ref().filter(|_| !s.unordered);
        let Some(group) = ordered.filter(|_| self.group_names.pending().is_none()) else {
            return Vec::new();
        };
        let head = group.head().map_or(0, |h| h.sequence);
        let me = self.device.device_key();
        let mut stays = self.assignment.stays_in(slot, head);
        stays.retain(|&(channel, until)| {
            let known = match until {
                None => group.channel_epoch(channel).is_some(),
                Some(until) => group
                    .leaving()
                    .any(|l| (l.channel, l.until) == (channel, until)),
            };
            !known && self.tracker.read_since(channel, &me, head)
        });
        stays
    }

    /// What to ask the server for the channels the slot's group lacks
    /// ([`Engine::lacks`]), if it wasn't asked yet: where each channel the
    /// group carries starts, once per group epoch; then, for one that
    /// doesn't say of (the group was replaced since, or the channel moved
    /// out), that channel's whole run.
    fn ask_segments(&mut self, slot: Id) -> Option<(Option<Id>, Request)> {
        let lacks = self.lacks(slot);
        let channel = self.lead(slot);
        let s = self.slots.get_mut(&slot)?;
        let epoch = s.group.as_ref()?.epoch();
        let (of, request) =
            if lacks.iter().any(|(_, until)| until.is_none()) && s.segments_asked != Some(epoch) {
                s.segments_asked = Some(epoch);
                (
                    None,
                    pb::GetSegments {
                        channel,
                        group: slot,
                    },
                )
            } else {
                let next = lacks.into_iter().find(|l| s.traced.insert(*l))?;
                let (channel, _) = next;
                (Some(channel), pb::GetSegments { channel, group: 0 })
            };
        Some((of, Request::GetSegments(request)))
    }

    /// Whether the slot's group carries every channel the log places there,
    /// or the server was asked all there is to ask; else asks it.
    fn carries_all(&mut self, slot: Id) -> bool {
        let Some((of, request)) = self.ask_segments(slot) else {
            return true;
        };
        let page = None;
        self.request(Pending::Segments { slot, of, page }, request);
        false
    }

    /// The channels the slot's group carries, by what this device knows.
    pub(crate) fn slot_carries(&self, slot: Id) -> Vec<Id> {
        let group = self.slots.get(&slot).and_then(|s| s.group.as_ref());
        group.map(Group::channels).unwrap_or_default()
    }

    /// The segments of the channels `slot`'s group carries now, or of one
    /// channel from its first: each channel the log places there that the
    /// group doesn't carry yet is carried from where its segment starts,
    /// with the keys it held, and one that moved out since gives its keys up
    /// to there. A segment is taken only for a channel the log places in
    /// the group: the server can delay a channel, never move it.
    fn place(&mut self, slot: Id, segments: &[pb::Segment]) {
        let channels = self.slot_channels(slot);
        let lacks = self.lacks(slot);
        let Some(group) = self.slots.get_mut(&slot).and_then(|s| s.group.as_mut()) else {
            return;
        };
        let carried = group.channels();
        let epoch = group.epoch();
        let current = segments.iter().filter(|s| {
            s.group == slot
                && s.ended_at_head == 0
                && channels.contains(&s.channel)
                && !carried.contains(&s.channel)
        });
        // The one that ran at the group's epoch, where that is over.
        let past = lacks.iter().filter_map(|&(channel, until)| {
            let at = |s: &pb::Segment| {
                let run = epoch.checked_sub(s.group_start)?;
                s.channel_start.checked_add(run)
            };
            let of = || segments.iter().filter(|s| s.channel == channel);
            let ran = of().find(|s| {
                let next = of().map(|n| n.channel_start);
                let next = next.filter(|n| *n > s.channel_start).min();
                // A channel's run in a group it left stands open until the
                // next one carries it.
                s.group == slot
                    && (s.ended_at_head != 0 || until.is_some())
                    && at(s).is_some_and(|e| next.is_none_or(|n| e < n))
            })?;
            Some((ran, until))
        });
        let mut taken = vec![];
        for (segment, until) in current.map(|s| (s, None)).chain(past) {
            if let Some(until) = until {
                group.follow_leaving(LeavingChannel {
                    channel: segment.channel,
                    channel_start: segment.channel_start,
                    group_start: segment.group_start,
                    until,
                });
                continue;
            }
            let ch = self.channels.entry(segment.channel).or_default();
            group.carry(
                segment.channel,
                segment.channel_start,
                segment.group_start,
                std::mem::take(&mut ch.kept_keys),
            );
            ch.inherited = false;
            ch.left_out = false;
            taken.push(segment.channel);
        }
        for channel in &taken {
            self.stands_in_another(slot, *channel);
        }
        if !taken.is_empty() {
            // The group was saved without the channel, whose keys no reload
            // finds again once another group has replaced this one: they are
            // saved before anything here is read or sent.
            self.keep(Keep::State);
        }
    }

    /// Takes the answer about segments ([`Engine::place`]) and goes on with
    /// what waited for it.
    fn segments(
        &mut self,
        slot: Id,
        segments: &[pb::Segment],
        page: Option<Box<CommitsPage>>,
    ) -> Result<(), ClientError> {
        self.place(slot, segments);
        for channel in self.hand_on_left(slot) {
            self.keys_came(channel);
        }
        self.after_segments(slot, page)
    }

    /// Goes on with what waited for an answer about segments.
    fn after_segments(
        &mut self,
        slot: Id,
        page: Option<Box<CommitsPage>>,
    ) -> Result<(), ClientError> {
        let held = self.slots.get(&slot).is_some_and(|s| s.group.is_some());
        match page {
            // A group that ended meanwhile reads nothing more.
            _ if !held => {
                self.idle(slot);
                Ok(())
            }
            Some(page) => self.commits(slot, false, *page),
            None => self.follow_log(slot),
        }
    }

    /// Hands on the keys the slot's group reached for channels on their way
    /// out of it ([`Group::leave`]): to the group that carries the channel
    /// now, else kept for it, as those held when it left were. The channels
    /// in use that got some, for [`Engine::keys_came`].
    fn hand_on_left(&mut self, slot: Id) -> Vec<Id> {
        let mut came = Vec::new();
        let group = self.slots.get_mut(&slot).and_then(|s| s.group.as_mut());
        let left = group.map(Group::take_left).unwrap_or_default();
        for (channel, mut keys) in left {
            let now = self.slot_of(channel).and_then(|to| self.slots.get_mut(&to));
            let carrying = now.into_iter().flat_map(|s| {
                let groups = [s.group.as_mut(), s.previous.as_mut()];
                groups.into_iter().flatten()
            });
            let mut handed = false;
            for group in carrying {
                let Some(start) = group.segment_start(channel) else {
                    continue;
                };
                // From there on the channel's epochs are that group's.
                keys.retain(|k| k.epoch < start);
                group.adopt_channel_keys(channel, keys.clone());
                handed = true;
            }
            let ch = self.channels.entry(channel).or_default();
            if handed {
                if ch.ready {
                    came.push(channel);
                }
            } else {
                let held = |k: &HeldKey| (k.epoch, k.key);
                keys.retain(|k| !ch.kept_keys.iter().any(|h| held(h) == held(k)));
                ch.kept_keys.extend(keys);
            }
            self.keep(Keep::Now);
        }
        came
    }

    /// The group follows the log (as far as devices with packages go):
    /// each channel it carries is ready, its history loads, messages that
    /// waited open, and queued texts go out.
    fn in_step(&mut self, slot: Id) -> Result<(), ClientError> {
        if !self.carries_all(slot) {
            return Ok(());
        }
        self.inside(slot);
        let open: Vec<Id> = {
            let group = self.slots.get(&slot).and_then(|s| s.group.as_ref());
            self.slot_channels(slot)
                .into_iter()
                .filter(|&c| group.is_some_and(|g| g.channel_epoch(c).is_some()))
                .collect()
        };
        for channel in open {
            let ch = self.channels.entry(channel).or_default();
            if !ch.ready {
                (ch.ready, ch.newest_read, ch.whole) = (true, false, None);
                self.events.push(Event::ChannelReady { channel });
                self.ask_newest(channel);
                self.ask_pins(channel, 0, 1);
                self.forget_old_packages();
                self.ask_deletions(channel);
            }
            let early = std::mem::take(&mut self.channels.entry(channel).or_default().early);
            for m in early {
                self.arrived(m, false);
            }
            self.ask_late(channel);
        }
        self.tell_in(slot);
        self.send_next(slot)
    }

    /// Whether `device` may be asked for: not where it had no key packages,
    /// or none of use, a while ago.
    fn may_be_claimed(&self, device: &PublicKey) -> bool {
        let wait = |times: usize| {
            let last = UNCLAIMABLE_WAITS_MS.len() - 1;
            UNCLAIMABLE_WAITS_MS[times.saturating_sub(1).min(last)]
        };
        let found = self.unclaimable.get(device);
        found.is_none_or(|u| self.now_ms.saturating_sub(u.at) >= wait(u.times))
    }

    fn claim_each(&mut self, slot: Id, devices: Vec<PublicKey>) {
        for device in devices {
            self.request(
                Pending::Claim { slot, device },
                Request::ClaimKeyPackage(pb::ClaimKeyPackage {
                    device_key: device.to_vec(),
                }),
            );
        }
    }

    /// The same for whoever starts a group: it would be without the device,
    /// so what was wrong with its packages before doesn't count.
    fn may_be_started_with(&self, device: &PublicKey) -> bool {
        let found = self.unclaimable.get(device);
        found.is_none_or(|u| !u.none || self.now_ms.saturating_sub(u.at) >= HAD_NONE_MS)
    }

    fn found_unclaimable(&mut self, device: PublicKey, none: bool) {
        let found = self.unclaimable.entry(device).or_default();
        (found.at, found.none) = (self.now_ms, none);
        found.times += 1;
    }

    /// `package` is empty where there is none.
    fn claimed(
        &mut self,
        slot: Id,
        device: PublicKey,
        package: Vec<u8>,
    ) -> Result<(), ClientError> {
        // The group ended while the claim was out (its channels went on
        // in another group): nothing is left to add the device to.
        let Some(s) = self.slots.get_mut(&slot).filter(|s| s.group.is_some()) else {
            return Ok(());
        };
        // Nor where the change it was for went without it.
        let Some(claim) = s.claims.get_mut(&device) else {
            return Ok(());
        };
        // A device with no package left is added later.
        *claim = Some(package);
        if s.claims.values().any(Option::is_none) {
            return Ok(());
        }
        match self.readers_with_me(self.lead(slot)) {
            Some(readers) => self.commit(slot, &readers),
            None => {
                self.idle(slot);
                Ok(())
            }
        }
    }

    /// The devices `group` holds whose member left the community and
    /// joined again since the group's head, before any commit took them
    /// out. Such a device may have joined with new app state, which can't
    /// read by the place the group holds for it, and once a commit names a
    /// head past the join nothing tells it from a device that reads: the
    /// commit that moves the head takes it out and adds it anew.
    fn returned(&self, group: &Group, readers: &Readers) -> BTreeSet<PublicKey> {
        let (Some(head), Some(c)) = (group.head(), &self.community) else {
            return BTreeSet::new();
        };
        let me = self.device.device_key();
        group
            .members()
            .into_iter()
            .filter(|(identity, device)| {
                *device != me
                    && readers.devices.get(device) == Some(identity)
                    && c.members
                        .get(identity)
                        .is_some_and(|m| m.joined_sequence > head.sequence)
            })
            .map(|(_, device)| device)
            .collect()
    }

    fn commit(&mut self, slot: Id, readers: &Readers) -> Result<(), ClientError> {
        // Named by a channel this device may send in, where the server
        // checks the sender's right to commit.
        let channel = self
            .slot_channels(slot)
            .into_iter()
            .find(|&c| self.may_send(c))
            .unwrap_or_else(|| self.lead(slot));
        let request_group = self.request_group(slot);
        let group = self.slots.get(&slot).and_then(|s| s.group.as_ref());
        let renew = group.map(|g| moose_e2ee::encryption::Renew {
            regardless: self.returned(g, readers),
            if_added: self.asked_anew(slot, g),
        });
        let names_key = self.names_key_carried(slot, Some(readers.head));
        let wrong = !self.clocks_agree() && self.server_clock.told;
        let wrong = wrong.then(|| (self.server_ahead(), self.slot_newest(slot)));
        let server_now = self.server_clock.at(self.now);
        let names_key = names_key.and_then(|id| self.names_keys.get(&id));
        // A group that ended while an answer was out commits nothing.
        let Some(s) = self.slots.get_mut(&slot).filter(|s| s.group.is_some()) else {
            return Ok(());
        };
        let claims = std::mem::take(&mut s.claims);
        let group = s.group.as_mut().expect("checked above");
        let epoch = group.epoch();
        // By a wrong clock others' packages aren't valid yet, or no more: a
        // group started so would leave them out, and is left to others. So
        // while the server is yet to say its time again.
        if let Some((ahead, newest)) = wrong
            && s.unordered
            && group.start() > 0
            && (claims.values().flatten()).any(|p| match ahead {
                Some(_) => moose_e2ee::encryption::addable_by(p, server_now),
                None => moose_e2ee::encryption::is_misdated(p),
            })
        {
            let wait = match (ahead, s.time_unheard) {
                (None, 0 | 1) => CLOCK_UNHEARD_WAIT_MS,
                _ => WRONG_CLOCK_WAIT_MS,
            };
            let at = self.now_ms + wait;
            (s.not_before, s.turn_at) = (Some((at, newest)), Some(at));
            self.drop_unordered(slot)?;
            self.idle(slot);
            if ahead.is_none() {
                let waits = &mut self.slots.get_mut(&slot).expect("present").time_unheard;
                *waits += 1;
                match *waits {
                    1 => self.events.push(Event::TimeUnheard),
                    2 => {
                        let message = "Your device's clock was changed, and this server hasn't said what time it is since. This channel's encryption can't be repaired until it does. Check your clock, then close Moose and open it again.";
                        self.fail(Some(channel), message.to_owned());
                    }
                    _ => {}
                }
                return Ok(());
            }
            let message = "Your device's clock is more than 5 minutes off, so it can't repair this channel's encryption. Set it to update automatically.";
            self.fail(Some(channel), message.to_owned());
            return Ok(());
        }
        let packages = |d: &PublicKey| claims.get(d).cloned().flatten().filter(|p| !p.is_empty());
        // A group started here is committed even alone, so the server
        // orders it.
        self.device.carry_newest_names_key(names_key);
        let made = (self.device).reconcile_renewing(
            group,
            readers,
            &renew.unwrap_or_default(),
            &packages,
            s.unordered,
        );
        self.device.carry_newest_names_key(None);
        let made = match made {
            Ok(made) => made,
            // What a member's own commit put into the group keeps anyone from
            // changing it: another takes its place.
            Err(_) if !s.unordered => return self.replace_in_turn(slot, epoch),
            Err(e) => {
                self.drop_unordered(slot)?;
                self.idle(slot);
                self.fail(
                    Some(channel),
                    format!("This channel's encryption couldn't be changed ({e})."),
                );
                return Ok(());
            }
        };
        s.time_unheard = 0;
        match made {
            Some(commit) => {
                s.sent_commit = Some(commit.commit.clone());
                let unreadable_at = s.unreadable_at.filter(|_| s.unordered);
                let had = |d: &PublicKey| {
                    claims
                        .get(d)
                        .is_some_and(|c| c.as_ref().is_some_and(|p| !p.is_empty()))
                };
                self.unclaimable.retain(|d, _| !had(d));
                // Sealing it used a secret up, and it may wait its turn.
                self.keep(Keep::Now);
                self.request(
                    Pending::Commit { slot },
                    Request::SubmitCommit(pb::SubmitCommit {
                        group: request_group,
                        channel,
                        epoch,
                        commit: commit.commit,
                        welcome: commit.welcome.unwrap_or_default(),
                        tree: commit.tree.unwrap_or_default(),
                        head_sequence: readers.head.sequence,
                        unreadable_at,
                    }),
                );
                Ok(())
            }
            // Nothing changes: the devices to add have no packages (a
            // listed device that never connected here), or none that can be
            // used; they are asked for again later, not with every message.
            None => {
                for device in claims.into_keys() {
                    // Counted already where the server had none.
                    if self.may_be_claimed(&device) {
                        self.found_unclaimable(device, false);
                    }
                }
                self.in_step(slot)
            }
        }
    }

    /// The server is hiding changes: every queued text fails, except one
    /// the server is already answering, and nothing else goes.
    fn stop_sending(&mut self) {
        let sending: BTreeSet<Id> = self
            .requests
            .values()
            .map(|(p, _)| p)
            .chain(self.queue.iter().map(|(_, p, _)| p))
            .filter_map(|p| match p {
                Pending::Send { channel, .. } => Some(*channel),
                _ => None,
            })
            .collect();
        let mut failed = Vec::new();
        for (&id, ch) in &mut self.channels {
            let keep = usize::from(sending.contains(&id)).min(ch.outbox.len());
            for item in ch.outbox.drain(keep..) {
                if let Outgoing::Text(text) = item {
                    failed.push((id, text));
                }
            }
        }
        for (id, text) in failed {
            self.hand_back(id, &text);
            self.unsent(id, &text, HIDING);
        }
    }

    /// Takes the message that tells keys from the head of what is queued in
    /// `channel`, if that is one.
    fn take_telling(&mut self, channel: Id) -> Option<pb::Content> {
        let outbox = &mut self.channels.get_mut(&channel)?.outbox;
        match outbox.pop_front_if(|next| told_keys::is_telling(next))? {
            Outgoing::Control(content) => Some(content),
            _ => None,
        }
    }

    /// Queues what is to be told of keys in a channel the slot's group carries,
    /// if it can go now, before what waits there.
    fn queue_telling(&mut self, slot: Id) -> Option<Id> {
        if self.gossip.hiding || self.sending_held() {
            return None;
        }
        self.slot_channels(slot).into_iter().find(|&channel| {
            let group = self.slots.get(&slot).and_then(|s| s.group.as_ref());
            if group.is_none_or(|g| g.channel_epoch(channel).is_none())
                || self.with_server(channel)
                || self.awaiting_trust(channel)
            {
                return false;
            }
            let Some(content) = self.tells_next(channel) else {
                return false;
            };
            let ch = self.channels.entry(channel).or_default();
            ch.outbox.push_front(Outgoing::Control(content));
            true
        })
    }

    /// Whether the person removed somebody and the server hasn't taken that
    /// yet: what they write after it isn't for whoever goes.
    fn is_removing(&self) -> bool {
        let sent = self.submitted.iter().filter(|_| self.submitting);
        self.changes.iter().chain(sent).any(|asked| {
            matches!(
                asked.change,
                Change::Kick(_) | Change::Ban(_) | Change::RemoveBot(_)
            )
        })
    }

    /// Seals and sends the oldest item queued in a channel the slot's
    /// group carries (the first such channel by id), if the group is
    /// ready.
    fn send_next(&mut self, slot: Id) -> Result<(), ClientError> {
        if self.is_reading() || self.log_differs() {
            // A replica takes no message: a send would go unanswered, and
            // the slot would follow nothing while it waits. Texts stay
            // queued for the hub. Nor does anything go to a server whose
            // record is another, until the person says that it counts: it may
            // know somebody as a member who was removed.
            self.idle(slot);
            return Ok(());
        }
        if self.is_removing() {
            // Whoever is on their way out is still in the group.
            let look = self.now_ms + catch_up::RETRY_MS;
            let s = self.slots.entry(slot).or_default();
            s.turn_at = s.turn_at.or(Some(look));
            self.idle(slot);
            return Ok(());
        }
        for channel in self.slot_channels(slot) {
            self.pass_waiting(channel);
            let outbox = self.channels.get(&channel).map(|ch| &ch.outbox);
            let tells = outbox
                .and_then(VecDeque::front)
                .is_some_and(told_keys::is_telling);
            // One that didn't go is made anew.
            if tells
                && !self.with_server(channel)
                && let Some(content) = self.take_telling(channel)
            {
                self.unsaid(channel, &content, true);
            }
        }
        let group = self.slots.get(&slot).and_then(|s| s.group.as_ref());
        let queued = self.slot_channels(slot).into_iter().find(|c| {
            group.is_some_and(|g| g.channel_epoch(*c).is_some())
                && self
                    .channels
                    .get(c)
                    .and_then(|ch| ch.outbox.front())
                    .is_some_and(|next| !self.waits(*c, next))
        });
        if self.slots.get(&slot).is_some_and(|s| s.again) {
            self.idle(slot);
            return Ok(());
        }
        // What the person wrote goes first.
        let Some(channel) = queued.or_else(|| self.queue_telling(slot)) else {
            self.idle(slot);
            return Ok(());
        };
        let ch = &self.channels[&channel];
        if ch.asking_deletions
            && matches!(ch.outbox.front(), Some(Outgoing::Text(t)) if t.edits().is_some())
        {
            // Its message may have been deleted on another device.
            self.idle(slot);
            return Ok(());
        }
        if self.with_server(channel) {
            // One at a time: the next goes once that is answered, wherever
            // the channel was when it left.
            let look = self.now_ms + catch_up::RETRY_MS;
            let s = self.slots.entry(slot).or_default();
            s.turn_at = s.turn_at.or(Some(look));
            self.idle(slot);
            return Ok(());
        }
        let taken_back = self.taken_back(channel);
        let refused = match self.channels[&channel].outbox.front() {
            Some(Outgoing::Text(text))
                if taken_back && (!text.tried || text.content.kind.is_none()) =>
            {
                // The server refused the only try, or no deletion here
                // waits to name it.
                Some(String::new())
            }
            Some(Outgoing::Text(text))
                if !taken_back && text.lasting.is_over(self.server_clock.at(self.now)) =>
            {
                Some(DISAPPEARED.into())
            }
            Some(Outgoing::Text(text)) if !taken_back && text.stays(self.now).is_none() => {
                Some(taken_over::TIME_LEFT.into())
            }
            Some(Outgoing::Text(text)) if !taken_back && self.deleted_unanswered(channel, text) => {
                Some(taken_over::MAY_BE_DELETED.into())
            }
            Some(Outgoing::Text(text)) if text.deletes.is_empty() && !taken_back => {
                // A forum post's title is judged on its own, so no term
                // matches across it and the body.
                self.automod_refusal(channel, text.title())
                    .or_else(|| self.automod_refusal(channel, text.said()))
            }
            _ => None,
        };
        if let Some(why) = refused {
            if let Some(Outgoing::Text(text)) = self
                .channels
                .get_mut(&channel)
                .and_then(|c| c.outbox.pop_front())
            {
                self.give_up_text(channel, &text, why);
            }
            return self.send_next(slot);
        }
        // A text goes sealed where the wallet pays for it; one waiting for
        // tokens goes once they come. A relayed webhook post goes signed in:
        // the server checks who may relay it. So does one with a file that
        // was uploaded signed in, whose uploader the server knows.
        let plain = match self.channels[&channel].outbox.front() {
            Some(Outgoing::Text(t)) if t.relay.is_none() && !t.signed => {
                let files = t.files().len();
                let sealed = t.secrets.iter().filter(|s| !s.is_empty()).count();
                let bytes = self.sealed_bytes(&t.content);
                (sealed == files).then(|| (files > 0, mentions::wake_hints(t.body()), bytes))
            }
            _ => None,
        };
        let mut mention = None;
        let deletion = match self.channels[&channel].outbox.front() {
            // One that went signed in stays so, as a text does.
            Some(Outgoing::Text(t)) if !t.deletes.is_empty() && t.signed => {
                Some((Pay::Signed, Signing::IfNeeded))
            }
            Some(Outgoing::Text(t)) if !t.deletes.is_empty() => Some((t.pay, t.signing)),
            _ => None,
        };
        let seal = if self.gossip.hiding {
            None
        } else if let Some((mut pay, signing)) = deletion {
            let plan = self.deletion_plan(channel, &mut pay, signing);
            let outbox = &mut self.channels.get_mut(&channel).expect("as above").outbox;
            if let Some(Outgoing::Text(t)) = outbox.front_mut() {
                t.pay = pay;
            }
            match plan {
                DeletionPlan::Sealed(class) => Some(class),
                DeletionPlan::Signed => None,
                DeletionPlan::Wait => {
                    self.idle(slot);
                    return Ok(());
                }
                DeletionPlan::Ask => {
                    if let Some(Outgoing::Text(t)) = outbox.pop_front() {
                        self.undeleted(channel, &t, TELLS_SERVER, true);
                        self.done_with(channel, &t);
                    }
                    return self.send_next(slot);
                }
            }
        } else if let Some((files, wake, bytes)) = plain {
            match self.text_plan(channel, files, wake.as_ref(), bytes) {
                TextPlan::Sealed { class, mention: of } => {
                    mention = of;
                    Some(class)
                }
                TextPlan::Signed => None,
                TextPlan::Wait => {
                    self.idle(slot);
                    return Ok(());
                }
            }
        } else {
            None
        };
        let gossip = self.log.last().cloned();
        let on_hold = self.sending_held();
        let awaiting = self.awaiting_trust(channel);
        let group = self.slots[&slot].group.as_ref().expect("checked above");
        let telling = self.names_key_telling.as_ref();
        let telling = telling.filter(|t| t.waits.contains(&slot)).map(|t| t.id);
        let carried_names_key = self.names_key_carried(slot, group.head());
        if matches!(
            self.channels[&channel].outbox.front(),
            Some(Outgoing::NamesKey)
        ) && (telling.is_none() || carried_names_key != telling)
        {
            // Told since by another message, or not to be told here yet.
            let ch = self.channels.get_mut(&channel).expect("checked above");
            ch.outbox.pop_front();
            return self.send_next(slot);
        }
        let newest_names_key = carried_names_key.and_then(|id| self.names_keys.get(&id));
        let ch = self.channels.get_mut(&channel).expect("checked above");
        let next = ch.outbox.front().expect("checked above");
        if self.gossip.hiding {
            if let Some(Outgoing::Text(text)) = ch.outbox.pop_front() {
                self.give_up_text(channel, &text, HIDING);
            }
            return self.send_next(slot);
        }
        if on_hold || awaiting {
            // Sent once the server's state is settled.
            self.idle(slot);
            return Ok(());
        }
        let control = matches!(next, Outgoing::Control(_) | Outgoing::NamesKey);
        let pins = matches!(next, Outgoing::Pins(_));
        let quiet = taken_back || matches!(next, Outgoing::Text(text) if text.quiet);
        let thread = match next {
            Outgoing::Text(text) => text.thread().map_or(0, |t| t.id),
            _ => 0,
        };
        let (content, send_id, webhook_post) = match next {
            Outgoing::Text(text) => {
                let mut content = if taken_back {
                    pb::Content::default()
                } else {
                    text.content.clone()
                };
                // The profile key goes on as each try is sealed, so a text
                // queued before a new key carries the new one.
                if let Some(pb::content::Kind::Text(t)) = &mut content.kind {
                    t.profile_key = self.profile_key.clone();
                }
                (
                    content,
                    text.send_id.to_vec(),
                    text.relay.map_or(0, |(_, post)| post),
                )
            }
            Outgoing::Control(content) | Outgoing::Pins(content) => (content.clone(), vec![], 0),
            Outgoing::NamesKey => (pb::Content::default(), vec![], 0),
        };
        let attachments = match next {
            Outgoing::Text(text) => text.files().iter().map(|a| a.blob.clone()).collect(),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => vec![],
        };
        let attach_secrets = match next {
            Outgoing::Text(text) => text.secrets.clone(),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => vec![],
        };
        let (delete_tag, deletes) = match next {
            // Nothing deletes a deletion; a relayed post isn't the relaying
            // member's own.
            Outgoing::Text(text) if text.deletes.is_empty() && !text.is_post() => {
                let me = &self.keys.identity;
                let own = moose_e2ee::encryption::message_ref(&me.public(), &text.send_id);
                let secret = deletion::secret(me, &own);
                (deletion::tag(&secret).to_vec(), vec![])
            }
            Outgoing::Text(text) => {
                let deletion = |(id, reference): &(u64, [u8; 16])| pb::Deletion {
                    id: *id,
                    secret: deletion::secret(&self.keys.identity, reference).to_vec(),
                };
                (vec![], text.deletes.iter().map(deletion).collect())
            }
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => (vec![], vec![]),
        };
        let wake_hints = match next {
            Outgoing::Text(text) => mentions::wake_hints(text.body()),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => None,
        };
        // Who stands behind a member key goes with every text, so whichever
        // of them another device opens tells it.
        let epoch = group.channel_epoch(channel).expect("checked above");
        let profile = match next {
            Outgoing::Text(t) if t.deletes.is_empty() => self.own_profile.clone(),
            _ => Vec::new(),
        };
        self.device.carry_profile(profile);
        self.device.carry_newest_names_key(newest_names_key);
        // Said of everything a person sends, for good too; a control message
        // or a pin list is never timed.
        let lasting = match next {
            Outgoing::Text(text) => text.lasting,
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => Lasting::default(),
        };
        let again = match next {
            // One sent again keeps the time it began with.
            Outgoing::Text(text) if !text.content_is_of_another() => text.stays(self.now),
            _ => None,
        };
        let lasting = again.map_or(lasting, Lasting::text);
        let disappears_after = Some(lasting.told(self.server_clock.at(self.now)));
        self.device.disappear_after(lasting.after);
        // Every try of a person's message seals its send id as the body's
        // nonce, so its reference is the same whichever try is stored.
        let sealed = match next {
            Outgoing::Text(text) => {
                self.device
                    .seal_once(group, channel, content, gossip, self.now, text.send_id)
            }
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => self
                .device
                .seal_in(group, channel, content, gossip, self.now),
        };
        self.device.carry_profile(Vec::new());
        self.device.carry_newest_names_key(None);
        self.device.disappear_after(0);
        let envelope = match sealed {
            Ok(envelope) => envelope,
            Err(EncryptionError::TooLarge) => {
                match ch.outbox.pop_front() {
                    Some(Outgoing::Text(text)) => {
                        self.give_up_text(channel, &text, "That message is too long to send.")
                    }
                    _ => self.fail(Some(channel), "That message is too long to send."),
                }
                return self.send_next(slot);
            }
            Err(e) => return Err(e.into()),
        };
        let hash = moose_e2ee::encryption::envelope_hash(&envelope);
        // One too long for the tokens held goes signed in.
        let count = moose_core::tokens::tokens_for_message(envelope.len());
        let payment = seal.and_then(|class| self.pay(channel, class, count));
        if deletion.is_some() && seal.is_some() && payment.is_none() {
            // Not one that deletes: it would tell who sent the messages.
            if let Some(Outgoing::Text(t)) = self
                .channels
                .get_mut(&channel)
                .and_then(|ch| ch.outbox.front_mut())
            {
                t.pay = t.pay.next();
            }
            return self.send_next(slot);
        }
        let sealed = payment.is_some();
        let mention = mention.filter(|_| sealed);
        let mention_payment = mention.and_then(|(of, class)| self.pay(of, class, 1));
        let paid = seal.filter(|_| sealed).map(|class| (channel, class));
        let paid = paid.into_iter().chain(mention).collect();
        let mut repeat = false;
        let head = self.community.as_ref().map_or(0, |c| c.head_sequence);
        let ch = self.channels.entry(channel).or_default();
        if let Some(Outgoing::Text(text)) = ch.outbox.front_mut() {
            repeat = std::mem::replace(&mut text.tried, true);
            if !repeat {
                text.tried_at = head;
            }
            let first_signed = !sealed && !std::mem::replace(&mut text.signed, !sealed);
            // Kept before it leaves: a restart that took a text sent signed
            // for a new one could send it sealed, and it would be there twice.
            if !repeat || first_signed {
                let text = text.saved();
                self.keep_queued(channel, text);
            }
        }
        self.request(
            Pending::Send {
                channel,
                slot,
                send_id: send_id.clone(),
                hash,
                paid,
                repeat,
                emptied: taken_back,
                names_key: carried_names_key,
            },
            Request::SendMessage(pb::SendMessage {
                pins,
                thread,
                channel,
                epoch,
                envelope,
                control,
                send_id,
                attachments,
                wake: wake_hints,
                webhook_post,
                quiet,
                payment,
                attach_secrets,
                mention_payment,
                delete_tag,
                deletes,
                disappears_after,
            }),
        );
        Ok(())
    }

    // -- Group names ------------------------------------------------------------

    /// Takes in what one entry changed in the groups: a channel that left a
    /// group (moved, or deleted) is no longer carried there, its keys kept
    /// for the group it moves to; a group with no channel left is dropped.
    /// Commits made before a channel moved may not be read yet, as after
    /// time away: its keys at the epochs they start are handed on too
    /// ([`Engine::hand_on_left`]), unless this device reads it no more.
    fn groups_changed(&mut self, change: &AssignmentChange, sequence: u64) {
        for &name in &change.started {
            self.slots.entry(name).or_default().started_at = Some(sequence);
        }
        let me = self.device.device_key();
        let readers = &self.tracker.readers;
        let reads = |c: Id| {
            let of = readers.get(&c);
            of.is_some_and(|r| r.devices.contains_key(&me))
        };
        let slots: Vec<Id> = self.slots.keys().copied().collect();
        for slot in slots {
            let channels = self.slot_channels(slot);
            let s = self.slots.get_mut(&slot).expect("listed");
            for group in [s.group.as_mut(), s.previous.as_mut()]
                .into_iter()
                .flatten()
            {
                for channel in group.channels() {
                    if channels.contains(&channel) {
                        continue;
                    }
                    let keys = group.leave(channel, sequence).unwrap_or_default();
                    let ch = self.channels.entry(channel).or_default();
                    ch.kept_keys.extend(keys);
                    ch.ready = false;
                }
                // One this device reads no more is followed no further.
                let leaving: Vec<Id> = group.leaving().map(|l| l.channel).collect();
                for channel in leaving.into_iter().filter(|&c| !reads(c)) {
                    group.uncarry(channel);
                }
            }
        }
        for name in &change.ended {
            if let Some(s) = self.slots.remove(name) {
                for group in [s.group, s.previous].into_iter().flatten() {
                    // Its state stays in the store, unused: nothing reads
                    // a group whose name holds no channel.
                    if let Err(e) = group.delete(&self.device) {
                        self.fail(
                            None,
                            format!("An ended encryption group couldn't be removed ({e})."),
                        );
                    }
                }
            }
        }
    }

    /// The tracker started working out readers at the entry at `sequence`,
    /// part way through the log, so the groups it worked out there carry
    /// names of its own: they are renamed by the names saved at that entry,
    /// else by the server's.
    fn name_groups(&mut self, sequence: u64) {
        self.group_names.start(sequence, &mut self.assignment);
        self.ask_names();
    }

    fn ask_names(&mut self) {
        if !self.signed_in {
            return;
        }
        if let Some(at) = self.group_names.pending() {
            self.request(Pending::Groups, Request::GetGroups(pb::GetGroups { at }));
        }
    }

    /// The server's names for the groups standing where the tracker
    /// started: taken only if they name exactly this device's own groups.
    fn named(&mut self, groups: pb::Groups) {
        match self.group_names.accept(groups, &mut self.assignment) {
            Ok(true) => {}
            Ok(false) => return,
            Err(_) => return self.fail(
                None,
                "This server named the channels' encryption groups wrongly, so nothing more is read here. Reconnect later, or ask the server's owner.",
            ),
        }
        // Entries after the one named were set aside; they come again.
        self.fetch_entries();
        for channel in self.text_channel_ids() {
            self.sync_channel(channel);
        }
    }

    /// The server shares groups by readers (or stopped): every group held
    /// was formed under the other mode. Each is left, its keys kept for the
    /// groups of the new mode, and the log is replayed to assign them.
    fn switch_mode(&mut self, shared: bool) -> Result<(), ClientError> {
        let mode = if shared {
            GroupMode::Shared
        } else {
            GroupMode::PerChannel
        };
        for (_, s) in std::mem::take(&mut self.slots) {
            for group in [s.group, s.previous].into_iter().flatten() {
                Self::keep_keys(&mut self.channels, &group);
                group.delete(&self.device)?;
                self.keep(Keep::Now);
            }
        }
        for ch in self.channels.values_mut() {
            ch.ready = false;
        }
        let log = std::mem::take(&mut self.log);
        let events = self.events.len();
        self.community = None;
        self.names_keys_named = 0;
        self.tracker = ReaderTracker::with_history();
        self.assignment = Assignment::new(mode);
        self.group_names.reset_checkpoint();
        self.openings.replay();
        for entry in &log {
            let _ = self.take_entry(entry);
        }
        let me = self.identity();
        self.openings.replayed(self.community.as_ref(), &me);
        self.events.truncate(events);
        Ok(())
    }

    // -- Messages -------------------------------------------------------------

    /// Whether anything is kept of `channel`: of each the log has, and of a
    /// few it may be about to bring.
    fn has_room_for(&self, channel: Id) -> bool {
        let known = |id: &Id| {
            self.community
                .as_ref()
                .is_some_and(|c| c.channels.contains_key(id))
        };
        self.channels.contains_key(&channel)
            || known(&channel)
            || self.channels.keys().filter(|&id| !known(id)).count() < MAX_UNKNOWN_CHANNELS
    }

    /// Opens a message as it arrives. One the group can't open yet waits
    /// for the group to catch up, once (`wait`), and on while another look
    /// at the group's commits is due; after that it is dropped.
    fn arrived(&mut self, m: pb::StoredMessage, wait: bool) {
        let channel = m.channel;
        if !self.has_room_for(channel) {
            return;
        }
        let slot = self.slot_of(channel);
        let newest = slot.map_or(0, |s| self.slot_newest(s));
        let may_read_history = self.reads_history(channel);
        // A group that doesn't carry the channel yet (it moved in, and the
        // group's commit after the move hasn't come) opens nothing of it.
        // Nor does one of this device's own that the server hasn't ordered:
        // at its epoch others still seal in the group it is to replace.
        let standing = slot.and_then(|s| self.slots.get(&s));
        let again = standing.is_some_and(|s| s.again);
        let may_fork = slot.is_some_and(|s| self.stood_before_a_failover(s));
        let stay = self.stay.unwrap_or(0);
        let group = standing
            .filter(|s| !s.unordered)
            .and_then(|s| s.group.as_ref())
            .and_then(|g| Some((g, g.channel_epoch(channel)?)));
        let ch = self.channels.entry(channel).or_default();
        ch.written_at = ch.written_at.max(written_at(&m));
        if ch.seen.contains(&m.id) {
            return;
        }
        let Some((group, now_epoch)) = group else {
            keep_early(&mut ch.early, m);
            return self.sync_channel(channel);
        };
        let mut unopened = apart::Unopened::of(group, &m);
        if let Some(text) = &mut unopened {
            text.key = self.told.find(channel, text);
        }
        let opened = match group.open_live(&m.envelope, newest) {
            Ok(opened) => Ok(opened),
            // Sealed at an epoch this device's group hasn't reached, or
            // under a log head it hasn't replayed: wait for the group.
            Err(EncryptionError::BehindLog) => Err(true),
            Err(EncryptionError::NoEpochKey(e)) if e > now_epoch => Err(true),
            // Sealed while the group went on without this device: shown with
            // history once another member's keyring brings the key. A control
            // message is shown to nobody, so nothing is missed.
            Err(EncryptionError::NoEpochKey(e))
                if (may_read_history || m.control) && e < now_epoch =>
            {
                if m.control {
                    ch.seen.insert(m.id);
                    return;
                }
                ch.missing.note(m.id, e, false);
                if let Some(text) = unopened {
                    ch.stays.unopened(m.id, text, true);
                    self.open_with_told(channel);
                }
                return self.ask_keyring(channel, false, None, BTreeSet::new());
            }
            // Another group may stand at this step here: its commits tell.
            Err(EncryptionError::BadMessage) if may_fork && m.epoch == now_epoch => Err(true),
            // The same, with a key from a keyring that may be a wrong one.
            Err(EncryptionError::BadMessage)
                if may_read_history
                    && !m.control
                    && m.epoch < now_epoch
                    && may_lack_key(group, channel, &m) =>
            {
                let from = group.vouchers(channel, m.epoch);
                ch.missing.note(m.id, m.epoch, true);
                if let Some(text) = unopened {
                    ch.stays.unopened(m.id, text, true);
                    self.open_with_told(channel);
                }
                return self.ask_keyring(channel, false, Some(m.epoch), from);
            }
            // The server accepted it at the group's epoch then; a commit
            // ordered after it has since moved this device on. Whoever is
            // gone sends nothing new.
            Err(EncryptionError::StaleEpoch(_)) => match group.open(&m.envelope) {
                Ok(o)
                    if self.community.as_ref().is_some_and(|c| {
                        c.is_member(&o.identity)
                            && c.sender_known(&o.identity, &o.device, m.server_time)
                    }) =>
                {
                    Ok(o)
                }
                // Unless they wrote it before they went, and this device
                // was behind as it came: the server's history shows that.
                Ok(o)
                    if !m.control
                        && o.channel == channel
                        && sent_by_member(self.community.as_ref(), &o, m.server_time) =>
                {
                    ch.late.insert(m.id);
                    return;
                }
                _ => Err(false),
            },
            Err(_) => Err(false),
        }
        // Sealed in another channel of the same group: the server moved it.
        .and_then(|opened| {
            if opened.channel == channel {
                Ok(opened)
            } else {
                Err(false)
            }
        });
        match opened {
            Ok(opened) => {
                ch.seen.insert(m.id);
                if m.control {
                    ch.stays.row_came(m.id);
                }
                self.unsettled
                    .read(&m, Some(&opened), &self.keys.identity.public(), &self.log);
                if m.deletion && ch.deletions_caught_up {
                    ch.heard_deletions = ch.heard_deletions.max(Some(m.id));
                }
                if !first_opening(
                    ch,
                    &mut self.opened_recent,
                    channel,
                    opened.body_id,
                    FirstOpening::of(&opened, m.id, stay),
                ) {
                    return;
                }
                self.offer_carried_names_keys(channel, &CarriedNamesKeys::of(&opened));
                let written = behind::Written {
                    server_time: m.server_time,
                    head: opened.gossip.as_ref(),
                };
                let (plain, sealed) = (&opened.profile, &opened.sealed_profile);
                self.offer_profile(&opened.identity, plain, sealed, &written);
                if opened.identity != self.identity() {
                    self.token_key_heard(opened.token_key);
                    if let Some(slot) = slot {
                        self.heard_beside(slot, opened.identity);
                    }
                }
                // A control message may come from a reader who may not
                // send, so it carries keys only, never text; keyring
                // contents travel only as control messages.
                if let Some(gossip) = opened.gossip.clone() {
                    self.heard(channel, m.id, opened.device, gossip, m.server_time);
                }
                if m.control {
                    self.control_content(channel, m.id, m.server_time, opened, newest);
                } else if self.is_gone(&m, &opened) {
                    // Deleted before the server that has it now took over.
                    self.delete_gone(&m, &opened);
                } else if let Some(mut message) = self.opened_content(&m, &opened, false) {
                    if message.sender == self.identity() && message.counts_for_slow_mode(&m) {
                        self.sent_at(channel, m.server_time);
                    }
                    message.held = self.automod_hold_post(
                        &message.sender,
                        channel,
                        &message.title,
                        &message.text,
                    );
                    self.seen_from(&message.sender);
                    self.events.push(Event::Message(Box::new(message)));
                }
            }
            Err(true) if wait => {
                keep_early(&mut ch.early, m);
                self.sync_channel(channel);
            }
            // It came while the commits fetched last were on their way.
            Err(true) if again => keep_early(&mut ch.early, m),
            Err(_) => {
                ch.deletions_caught_up &= !m.deletion;
                // Somebody may tell the key it is marked with, and the history has
                // it where there is no more room for it.
                let keeps = |text| ch.stays.unopened(m.id, text, may_read_history);
                if unopened.is_some_and(keeps) {
                    let now = self.now_in(channel);
                    let ch = self.channels.entry(channel).or_default();
                    ch.stays.ask_soon(now);
                    self.open_with_told(channel);
                } else {
                    ch.seen.insert(m.id);
                }
                self.fail(Some(channel), UNOPENED);
            }
        }
    }

    /// A control message as it arrives: a request for entries, or their
    /// delivery (head gossip), or a keyring request or answer.
    fn control_content(
        &mut self,
        channel: Id,
        id: u64,
        server_time: u64,
        opened: Opened,
        newest: u64,
    ) {
        match opened.content.kind.clone() {
            Some(pb::content::Kind::EntriesRequest(r)) => {
                self.entries_requested(channel, opened.device, &r);
            }
            Some(pb::content::Kind::EntriesDelivery(d)) => self.entries_delivered(opened.device, d),
            Some(pb::content::Kind::Measurements(m)) => {
                self.measured.take(opened.device, &m, server_time, self.now);
            }
            Some(kind @ (pb::content::Kind::KeysTold(_) | pb::content::Kind::KeysWanted(_))) => {
                let by = (opened.device, opened.identity, opened.epoch);
                self.keys_said(channel, (id, server_time), by, &kind);
            }
            _ => self.keyring_content(channel, id, &opened, newest, true),
        }
    }

    /// A keyring request from another device, which this device answers
    /// if it may, claiming it first so one reader answers (a request asked
    /// again, also a few more: [`Device::answers_claimed_request`]), or the
    /// answer to one of this device's own requests. It came `just_now`, or
    /// was read with the messages before.
    fn keyring_content(
        &mut self,
        channel: Id,
        id: u64,
        opened: &Opened,
        newest: u64,
        just_now: bool,
    ) {
        let readers = self.current_readers(channel);
        let mine = self.keys.device.public();
        let let_in = self.gets_no_keys(channel, &opened.identity);
        let asks_names = match &opened.content.kind {
            Some(pb::content::Kind::KeyringRequest(r)) => r.for_names && opened.device != mine,
            _ => false,
        };
        let answerable = |r: &Readers| r.history.contains(&opened.identity);
        if asks_names
            && readers.as_ref().is_some_and(answerable)
            && self.leaves_names_ask(&CarriedNamesKeys::of(opened), just_now)
        {
            return;
        }
        let group = self
            .slot_of(channel)
            .and_then(|slot| self.slots.get_mut(&slot))
            .and_then(|s| s.group.as_mut());
        let ch = self.channels.entry(channel).or_default();
        let (Some(group), Some(readers)) = (group, readers) else {
            return;
        };
        if let Some(pb::content::Kind::KeyringDelivery(d)) = &opened.content.kind {
            ch.late_answers.answered(d, &opened.identity);
        }
        match &opened.content.kind {
            Some(pb::content::Kind::KeyringRequest(_))
                if opened.device != mine && !let_in && !ch.keyring_claimed.contains(&id) =>
            {
                // Not entitled, behind the log, or named as a member whose
                // keys failed: another reader answers, or the requester
                // asks again later.
                if let Ok(answer) = self.device.answer_keyring(group, opened, &readers, newest) {
                    ch.keyring_claimed.insert(id);
                    let unclaimed = self.device.answers_claimed_request(opened, &readers);
                    let reading = |m: &&PublicKey| readers.history.contains(*m);
                    let among = readers.devices.values().filter(reading).count();
                    ch.late_answers.keep(id, opened, among);
                    let (asker, now) = (opened.identity, self.now_ms);
                    if asker != self.keys.identity.public()
                        && let Err(at) = self.answered.count(asker, channel, now)
                    {
                        return ch.late_answers.put_off(id, at);
                    }
                    self.request(
                        Pending::KeyringClaim {
                            channel,
                            message: id,
                            asker,
                            answer: Box::new(answer),
                            unclaimed,
                        },
                        Request::ClaimKeyringRequest(pb::ClaimKeyringRequest {
                            channel,
                            message_id: id,
                        }),
                    );
                }
            }
            Some(pb::content::Kind::KeyringDelivery(d)) if d.device_key == mine.to_vec() => {
                // One addressed to this device that can't be used brought no
                // key: others take whoever sent it to have answered. An
                // answer to a request forgotten says nothing of anybody.
                let Some(i) = ch.keyring.iter().position(|s| s.asked_for(d)) else {
                    return;
                };
                let newest_request = i + 1 == ch.keyring.len();
                let taken = self
                    .device
                    .accept_keyring_page(group, &ch.keyring[i], opened, &readers)
                    .unwrap_or_default();
                ch.missing
                    .answered(opened.identity, newest_request, &taken, group, channel);
                if taken.added == 0 {
                    // Whoever answered lacks what was asked for.
                    if newest_request {
                        self.ask_keyring(channel, false, None, BTreeSet::new());
                    }
                } else {
                    self.keys_came(channel);
                }
            }
            _ => {}
        }
    }

    /// Older messages of `channel` may open now, by keys its group took in; a
    /// later page of keys, if any is still missing or wrong, is asked for
    /// from there.
    fn keys_came(&mut self, channel: Id) {
        let slot = self.slot_of(channel).and_then(|slot| self.slots.get(&slot));
        let Some(group) = slot.and_then(|s| s.group.as_ref()) else {
            return;
        };
        let missing = self.channels.get(&channel).map(|ch| &ch.missing);
        let opens = missing.map_or_else(Vec::new, |m| m.may_open(group, channel));
        for ids in opens.chunks(MAX_PINS) {
            self.load_messages(channel, ids.to_vec());
        }
        self.unsettled.keys_came(channel);
        self.ask_newest(channel);
        // Pin lists and deletions sealed before this device's keys open now
        // too.
        self.ask_pins(channel, 0, 1);
        self.ask_deletions(channel);
    }

    /// Asks for `channel`'s newest page, and further back while what came
    /// shows less than a page ([`Engine::read_back`]).
    fn ask_newest(&mut self, channel: Id) {
        self.read_what_was_there(channel);
        self.ask_back(channel, 0, HISTORY_PAGE, Back::default());
    }

    /// Asks for the rows a page without them left out.
    fn ask_control_rows(&mut self, channel: Id) {
        self.request(
            Pending::ControlRows { channel },
            Request::GetHistory(pb::GetHistory {
                channel,
                limit: BACK_PAGE,
                control: pb::ControlRows::Only.into(),
                ..Default::default()
            }),
        );
    }

    fn ask_back(&mut self, channel: Id, before: u64, limit: u32, back: Back) {
        self.request(
            Pending::History {
                channel,
                back: Some(back),
            },
            Request::GetHistory(pb::GetHistory {
                channel,
                before,
                limit,
                deleted_roots: true,
                control: pb::ControlRows::Without.into(),
                ..Default::default()
            }),
        );
    }

    /// Reads a page of `channel` on the way back from its newest message:
    /// messages that show nothing (keys told, keyrings asked for) are
    /// stored among the others and must not stand for them. A server from
    /// 0.10 on leaves them out; past those of an older one, or deletions,
    /// it reads on, and notes where nothing shows, to go past that at once
    /// from then on.
    fn read_back(&mut self, channel: Id, page: pb::Messages, mut back: Back) {
        let pb::Messages {
            messages,
            control_apart,
            ..
        } = page;
        let slot = self.slot_of(channel);
        let slot = slot.and_then(|slot| self.slots.get(&slot));
        if slot.is_none_or(|s| s.group.is_none()) {
            // Nothing opens, so this says nothing of what is there: it is
            // read once the channel is ready again.
            self.history(channel, messages);
            return;
        }
        // Only of these is it sure that they show nothing, whatever this
        // device knows by now.
        let empty = messages.iter().all(|m| m.control || m.deletion);
        if control_apart && back.pages == 0 {
            self.ask_control_rows(channel);
        }
        let limit = if back.pages == 0 {
            HISTORY_PAGE
        } else {
            BACK_PAGE
        };
        let full = messages.len() >= limit as usize;
        let ids: Vec<u64> = messages.iter().map(|m| m.id).collect();
        let (oldest, newest) = (ids.iter().min().copied(), ids.iter().max().copied());
        back.newest = back.newest.max(newest);
        let shown = self.take_history(channel, messages).shown;
        back.shown += shown;
        back.pages += 1;
        if let (Some(newest), Some(oldest)) = (newest, oldest) {
            back.empty = match back.empty {
                _ if shown > 0 || !empty => None,
                None => Some((newest.saturating_add(1), oldest)),
                Some((before, _)) => Some((before, oldest)),
            };
        }
        let mut next = oldest;
        let known = self.channels.entry(channel).or_default().empty;
        if let (Some(before), Some((top, end))) = (&mut next, known)
            && (end.saturating_add(1)..=top).contains(before)
        {
            back.empty = Some((back.empty.map_or(top, |(b, _)| b.max(top)), end));
            *before = end;
        }
        if let Some((before, oldest)) = back.empty
            && known.is_none_or(|(b, o)| before.saturating_sub(oldest) > b.saturating_sub(o))
        {
            self.channels.entry(channel).or_default().empty = back.empty;
            self.keep(Keep::Soon);
        }
        let short = back.shown < HISTORY_PAGE as usize && back.pages < BACK_PAGES;
        match next {
            Some(before) if full && short => self.ask_back(channel, before, BACK_PAGE, back),
            _ => {
                self.channels.entry(channel).or_default().newest_read = true;
                self.events.push(Event::HistoryRead {
                    channel,
                    newest: back.newest,
                });
                self.newest_was_read(channel, false, !full);
            }
        }
    }

    /// Opens a page of `channel`'s history (any thread, pin lists or ids
    /// asked for) and shows what it holds.
    fn history(&mut self, channel: Id, messages: Vec<pb::StoredMessage>) -> PageRead {
        let newest = messages.iter().map(|m| m.id).max();
        let read = self.take_history(channel, messages);
        self.events.push(Event::HistoryRead { channel, newest });
        read
    }

    fn take_history(&mut self, channel: Id, messages: Vec<pb::StoredMessage>) -> PageRead {
        let newest = messages.iter().map(|m| m.id).max();
        let written = messages.iter().map(written_at).max();
        let read = self.read_page(channel, messages);
        // What this device reads from here on, it hears the deletion of.
        let ch = self.channels.entry(channel).or_default();
        ch.written_at = ch.written_at.max(written.unwrap_or(0));
        if ch.heard_deletions.is_none() {
            ch.heard_deletions = Some(newest.unwrap_or(0));
            ch.deletions_from = newest.unwrap_or(0);
            ch.deletions_caught_up = true;
        }
        read
    }

    fn read_page(&mut self, channel: Id, messages: Vec<pb::StoredMessage>) -> PageRead {
        let stay = self.stay.unwrap_or(0);
        let slot = self.slot_of(channel);
        let Some(group) = slot
            .and_then(|slot| self.slots.get_mut(&slot))
            .and_then(|s| s.group.as_mut())
        else {
            return PageRead {
                unopened: !messages.is_empty(),
                ..Default::default()
            };
        };
        let community = self.community.as_ref();
        let own = self.keys.identity.public();
        let clock = self.server_clock.at(self.now);
        let now_epoch = group.channel_epoch(channel);
        let reads = community.is_some_and(|c| {
            c.channel_permissions(&own, channel, self.now)
                .contains(Permissions::READ_MESSAGE_HISTORY)
        });
        let ch = self.channels.entry(channel).or_default();
        let mut keys_said = Vec::new();
        let mut unopened = false;
        let mut shown = 0;
        // Opened texts and pin lists, shown once the page is read.
        let mut pages = Vec::new();
        // Some text was sealed before this device's oldest key, so only
        // another member's keyring opens it.
        let mut missing_older = false;
        // The newest past epoch whose keys, held or offered, none
        // confirmed, failed to open a text stored at that epoch: a keyring
        // may have carried a wrong key, so the keys up to it are asked for
        // again.
        let mut wrong_key: Option<u64> = None;
        // The members whose keyrings offered the keys that failed.
        let mut failed_from = BTreeSet::new();
        // Keyring requests in this page, and the requests already answered
        // in it (by the seal key and the device each answer names), and by
        // whom.
        let mut requests = Vec::new();
        let mut answered = Vec::new();
        // Heads the texts gossiped, checked once the page is shown.
        let mut heads = Vec::new();
        let mut carried_keys = Vec::new();
        let mut profiles = Vec::new();
        let mut seen_before = Vec::new();
        for m in messages {
            if ch.seen.contains(&m.id) {
                shown += usize::from(!m.control && !m.deletion);
                // It may have been seen while this device's text still waited.
                let unread = |t: &SentText| t.unread && (t.channel, t.id) == (channel, m.id);
                if self.sent.iter().any(unread)
                    && let Ok(o) = group.open_history(&m.envelope, m.epoch)
                    && o.channel == channel
                {
                    seen_before.push((m, o));
                }
                continue;
            }
            if let Ok(hash) = <[u8; 32]>::try_from(m.deleted_hash.as_slice()) {
                shown += 1;
                self.events.push(Event::DeletedRoot {
                    channel,
                    id: m.id,
                    hash,
                    server_time: m.server_time,
                    replies: m.replies,
                    last_reply_at: m.last_reply_at,
                    last_reply: m.last_reply,
                });
                continue;
            }
            if !apart::is_of_some_key(&m) {
                self.unsettled.read(&m, None, &own, &self.log);
                if !m.control {
                    unopened = true;
                    shown += 1;
                }
                continue;
            }
            if m.control {
                self.unsettled.read(&m, None, &own, &self.log);
                // A request made while no reader was online waits here
                // for one to come.
                if let Ok(o) = group.open(&m.envelope)
                    && o.channel == channel
                    && sent_by_member(community, &o, m.server_time)
                {
                    carried_keys.push(CarriedNamesKeys::of(&o));
                    match &o.content.kind {
                        Some(pb::content::Kind::KeyringRequest(_)) => {
                            // Copies others store count against whoever
                            // made it.
                            if clock.saturating_sub(m.server_time) <= KEYRING_REQUEST_FRESH
                                && first_opening(
                                    ch,
                                    &mut self.opened_recent,
                                    channel,
                                    o.body_id,
                                    FirstOpening::of(&o, m.id, stay),
                                )
                            {
                                requests.push((m.id, o));
                            }
                        }
                        Some(pb::content::Kind::KeyringDelivery(d)) => {
                            answered.push((d.clone(), o.identity));
                        }
                        Some(pb::content::Kind::Measurements(r)) => {
                            self.measured.take(o.device, r, m.server_time, self.now);
                        }
                        Some(
                            kind @ (pb::content::Kind::KeysTold(_)
                            | pb::content::Kind::KeysWanted(_)),
                        ) => {
                            let by = (o.device, o.identity, o.epoch);
                            keys_said.push(((m.id, m.server_time), by, kind.clone()));
                        }
                        _ => {}
                    }
                }
                continue;
            }
            let mut marked = apart::Unopened::of(group, &m);
            if let Some(text) = &mut marked {
                text.key = match ch.stays.key_of(m.id) {
                    apart::TextKey::Unknown => self.told.find(channel, text),
                    known => known,
                };
            }
            let over = |t: &&mut apart::Unopened| now_epoch.is_some_and(|now| t.epoch < now);
            let told = marked.as_mut().filter(over).map(|t| &mut t.key);
            let opened = match told {
                Some(told @ &mut apart::TextKey::Told(key, from)) => {
                    let opened = group.open_told(&m.envelope, m.epoch, &key, from);
                    if opened.is_ok() && group.holds_key(channel, m.epoch, &key) {
                        self.told.done_with(channel, m.epoch, &key);
                    }
                    if matches!(opened, Err(EncryptionError::BadMessage)) {
                        // No other key opens what is marked with this one.
                        *told = apart::TextKey::Useless;
                    }
                    opened
                }
                _ => group.open_history(&m.envelope, m.epoch),
            };
            match marked {
                Some(text) if opened.is_err() => _ = ch.stays.unopened(m.id, text, reads),
                _ => ch.stays.done_with(m.id),
            }
            let o = match opened {
                // Sealed in another channel of the same group: the server
                // moved it.
                Ok(o) if o.channel != channel || !sent_by_member(community, &o, m.server_time) => {
                    ch.missing.done_with(m.id);
                    continue;
                }
                Ok(o) => o,
                Err(EncryptionError::NoEpochKey(epoch)) => {
                    self.unsettled.read(&m, None, &own, &self.log);
                    if group
                        .keys_unbroken_since(channel)
                        .is_none_or(|oldest| epoch < oldest)
                    {
                        missing_older = true;
                    }
                    if !m.pins && now_epoch.is_some_and(|now| epoch < now) {
                        ch.missing.note(m.id, epoch, false);
                    }
                    unopened = true;
                    shown += 1;
                    continue;
                }
                Err(EncryptionError::BadMessage) => {
                    self.unsettled.read(&m, None, &own, &self.log);
                    if now_epoch.is_some_and(|now| m.epoch < now)
                        && may_lack_key(group, channel, &m)
                    {
                        wrong_key = wrong_key.max(Some(m.epoch));
                        failed_from.extend(group.vouchers(channel, m.epoch));
                        if !m.pins {
                            ch.missing.note(m.id, m.epoch, true);
                        }
                    } else {
                        // No key a keyring brings opens it.
                        ch.missing.done_with(m.id);
                    }
                    unopened = true;
                    shown += 1;
                    continue;
                }
                Err(_) => {
                    self.unsettled.read(&m, None, &own, &self.log);
                    unopened = true;
                    shown += 1;
                    continue;
                }
            };
            ch.seen.insert(m.id);
            ch.missing.opened(m.id, self.now_ms);
            self.unsettled.read(&m, Some(&o), &own, &self.log);
            let opening = FirstOpening::of(&o, m.id, stay);
            if !first_opening(ch, &mut self.opened_recent, channel, o.body_id, opening) {
                continue;
            }
            carried_keys.push(CarriedNamesKeys::of(&o));
            if !o.profile.is_empty() || !o.sealed_profile.is_empty() {
                let profile = (o.profile.clone(), o.sealed_profile.clone());
                profiles.push((o.identity, profile, m.server_time, o.gossip.clone()));
            }
            if let Some(gossip) = o.gossip.clone() {
                heads.push((m.id, o.device, gossip, m.server_time));
            }
            pages.push((m, o));
        }
        if group.took_offered() {
            // A reload would have to ask for these keys again, and nobody
            // may be there, or allowed, to give them.
            self.keep(Keep::Now);
        }
        for (m, o) in seen_before {
            self.is_what_was_there(&m, &o);
        }
        pages.sort_by_key(|(m, _)| m.id);
        let mut pins_counted = false;
        let me = self.identity();
        for (m, o) in pages {
            if let Some(pb::content::Kind::Pins(list)) = &o.content.kind {
                pins_counted |= self.pins_seen(channel, m.id, o.identity, list);
            } else if self.is_gone(&m, &o) {
                self.delete_gone(&m, &o);
                shown += 1;
            } else if let Some(mut message) = self.opened_content(&m, &o, true) {
                if message.sender == me && message.counts_for_slow_mode(&m) {
                    self.sent_at(channel, m.server_time);
                }
                message.held =
                    self.automod_hold_post(&message.sender, channel, &message.title, &message.text);
                self.seen_from(&message.sender);
                shown += 1;
                self.events.push(Event::Message(Box::new(message)));
            }
        }
        for keys in carried_keys {
            self.offer_carried_names_keys(channel, &keys);
        }
        for (member, (plain, sealed), server_time, head) in profiles {
            let head = head.as_ref();
            let written = behind::Written { server_time, head };
            self.offer_profile(&member, &plain, &sealed, &written);
        }
        for (id, device, gossip, server_time) in heads {
            self.heard(channel, id, device, gossip, server_time);
        }
        let newest = slot.map_or(0, |s| self.slot_newest(s));
        for (id, request) in requests {
            let answers =
                |(d, by): &(pb::KeyringDelivery, PublicKey)| missing_keys::answers(&request, d, by);
            if !answered.iter().any(answers) {
                self.keyring_content(channel, id, &request, newest, false);
            }
        }
        keys_said.sort_by_key(|((id, _), ..)| *id);
        for (id, by, kind) in keys_said {
            self.keys_said(channel, id, by, &kind);
        }
        let now = self.now_in(channel);
        let ch = self.channels.entry(channel).or_default();
        ch.stays.ask_soon(now);
        self.ask_keyring(channel, missing_older, wrong_key, failed_from);
        PageRead {
            pins_counted,
            unopened,
            shown,
        }
    }

    /// What an opened, non-control message shows: a text, placed by its
    /// sealed thread, a reaction or an edit ([`rich::shown`]), or
    /// nothing. A pin list is taken in as one.
    fn opened_content(
        &mut self,
        m: &pb::StoredMessage,
        o: &Opened,
        history: bool,
    ) -> Option<Message> {
        if let Some(pb::content::Kind::Pins(list)) = &o.content.kind {
            self.pins_seen(m.channel, m.id, o.identity, list);
            return None;
        }
        self.own_change_heard(m, o);
        self.deleted_one_came(m, o);
        let shown = rich::shown(&o.content)?;
        if let (rich::Kind::Deletion { target }, Some(of)) = (&shown.kind, shown.target_ref) {
            self.heard_deletion(m.channel, m.id, (*target, of), &o.identity);
        }
        match (&shown.kind, shown.target_ref) {
            (rich::Kind::Deletion { .. }, Some(reference)) if o.identity == self.identity() => {
                if self.forget_sent(m.channel, &reference)
                    && let rich::Kind::Deletion { target } = shown.kind
                {
                    self.events.push(Event::DeletionKept {
                        channel: m.channel,
                        id: target,
                    });
                }
            }
            (rich::Kind::Deletion { .. }, _) => {}
            // The server takes a message that deletes from those who may
            // not send now, so it says nothing else.
            _ if m.deletion => return None,
            _ => {}
        }
        // A bot is no other person: whoever runs it may be one already.
        let of_bot = |c: &Community| c.is_bot(&o.identity);
        if o.identity != self.identity() && !self.community.as_ref().is_some_and(of_bot) {
            self.server_clock.signed(o.identity, o.sent_at);
        }
        let at = Sent {
            channel: m.channel,
            id: m.id,
            sender: o.identity,
            device: o.device,
            sent_at: o.sent_at,
            server_time: m.server_time,
            disappears_after: o.disappears_after,
            nonce: o.nonce.clone(),
            hash: o.id,
        };
        let mut message = Message::new(at, shown, history);
        message.replies = m.replies;
        message.last_reply_at = m.last_reply_at;
        message.last_reply = m.last_reply;
        if let Some(pb::content::Kind::Text(t)) = &o.content.kind {
            message.thread = match t.thread {
                0 => None,
                // A reference without its root's hash can be shown under no
                // root.
                id => Some(ThreadRef {
                    id,
                    hash: t.thread_hash.as_slice().try_into().ok()?,
                }),
            };
            if message.thread.is_none() && self.is_forum(m.channel) {
                message.title = t.title.chars().take(MAX_TITLE).collect();
            }
            message.webhook = self.webhook_shown(m.channel, &o.identity, t, m.server_time);
            message.webhook_gone = t.webhook.is_some() && message.webhook.is_none();
            message.command.clone_from(&t.command);
            // Never later than what it is sealed with.
            if t.first_sent_at < o.sent_at {
                message.first_sent_at = t.first_sent_at;
            }
        }
        Some(message)
    }

    /// This member deleted the message with ref `reference`, here or on
    /// another device: no try of it still queued here goes out, nor again
    /// after a split that dropped it. One already on its way goes; every
    /// app that saw the deletion knows it by its ref. Nor does an edit of
    /// it: answers whether the server may keep one ([`Engine::drop_edits`]).
    fn forget_sent(&mut self, channel: Id, reference: &[u8; 16]) -> bool {
        let me = self.identity();
        let named =
            |send_id: &[u8; 16]| moose_e2ee::encryption::message_ref(&me, send_id) == *reference;
        self.sent.retain(|t| !named(&t.text.send_id));
        self.drop_queued(channel, |t| named(&t.send_id));
        let edits = |t: &Queued| t.edits().is_some_and(|(_, of)| of == *reference);
        let left = self.drop_edits(channel, edits);
        // A deletion of it alone that waits here has nothing left to do.
        let ch = self.channels.get(&channel);
        let waits = |o: &Outgoing| matches!(o, Outgoing::Text(t) if edits(t));
        if ch.is_some_and(|ch| !ch.outbox.iter().any(waits)) {
            self.drop_queued(
                channel,
                |t| matches!(t.deletes[..], [(_, of)] if of == *reference),
            );
        }
        left
    }

    /// Takes in pin list `id` from `sender`: shown when its sender may
    /// manage messages in the channel by the log as replayed now, it is
    /// well formed, and it is newer than the list shown. True when it
    /// counted (shown, or older than the one shown).
    fn pins_seen(&mut self, channel: Id, id: u64, sender: PublicKey, list: &pb::PinList) -> bool {
        let may = self.community.as_ref().is_some_and(|c| {
            c.channel_permissions(&sender, channel, self.now)
                .contains(Permissions::MANAGE_MESSAGES)
        });
        let pins: Option<Vec<ThreadRef>> = list
            .messages
            .iter()
            .map(|p| {
                Some(ThreadRef {
                    id: p.id,
                    hash: p.hash.as_slice().try_into().ok()?,
                })
            })
            .collect();
        let (true, Some(pins)) = (may && list.messages.len() <= MAX_PINS, pins) else {
            return false;
        };
        let ch = self.channels.entry(channel).or_default();
        if ch.pins.as_ref().is_some_and(|(shown, _)| *shown >= id) {
            return true;
        }
        ch.pins = Some((id, pins.clone()));
        self.events.push(Event::Pins {
            channel,
            pins,
            by: Some(sender),
            id,
        });
        true
    }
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

/// Whether message `opening` of `channel`, whose signed body is `body`, is
/// shown: unless that body was opened before as another stored message.
/// The same stored message again is shown again, as when a reload reads
/// it anew; within one run of the engine `seen` keeps it from coming here
/// twice.
/// Notes it among the recent openings a snapshot keeps.
fn first_opening(
    ch: &mut Channel,
    recent: &mut VecDeque<(Id, [u8; 32])>,
    channel: Id,
    body: [u8; 32],
    opening: FirstOpening,
) -> bool {
    match ch.opened.entry(body) {
        std::collections::btree_map::Entry::Occupied(mut first) => {
            let first = first.get_mut();
            if first.id != opening.id {
                return false;
            }
            if first.reference.is_none() || first.since == u64::MAX {
                *first = opening;
            } else {
                first.last = opening.last;
            }
            true
        }
        std::collections::btree_map::Entry::Vacant(slot) => {
            slot.insert(opening);
            if recent.len() == OPENED_KEPT {
                recent.pop_front();
            }
            recent.push_back((channel, body));
            true
        }
    }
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
                engine.member && !engine.tracker.waiting(),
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
mod names_keys;
#[cfg(test)]
mod tests {
    use super::*;

    /// `cargo test --release -p moose-client engine_benchmark -- --ignored --nocapture`
    /// What goes out of a full queue, in order: each read's channel and the
    /// kind it is of, or 0 and the head a commit claim names.
    fn sent_in_order(e: &mut Engine) -> Vec<(u64, u64)> {
        let mut order = Vec::new();
        while !e.queue.is_empty() {
            let now = e.now_ms + 1000;
            e.tick(now);
            for frame in e.take().0 {
                let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
                match frame.request.unwrap() {
                    Request::GetHistory(g) => order.push((g.channel, g.before)),
                    Request::ClaimCommit(c) => order.push((0, c.head_sequence)),
                    _ => {}
                }
            }
        }
        order
    }

    fn queue_reads_then_claims(e: &mut Engine, channels: u64, claims: u64) {
        for channel in 1..=channels {
            for page in 1..=3 {
                e.ask_pins(channel, page, 1);
            }
        }
        for head_sequence in 1..=claims {
            let claim = pb::ClaimCommit {
                group: 1,
                head_sequence,
                restart_at: 0,
            };
            e.request(
                Pending::Lease { slot: 1, head: 0 },
                Request::ClaimCommit(claim),
            );
        }
    }

    #[test]
    fn what_isnt_a_read_passes_the_reads_of_all_channels_and_keeps_its_order() {
        let mut e = engine();
        queue_reads_then_claims(&mut e, 200, 3);
        let order = sent_in_order(&mut e);
        assert_eq!(order[..3], [(0, 1), (0, 2), (0, 3)]);
        let reads: Vec<_> = (1..=200)
            .flat_map(|c| (1..=3).map(move |page| (c, page)))
            .collect();
        assert_eq!(order[3..], reads);
    }

    #[test]
    fn the_open_channels_reads_keep_one_request_in_four() {
        let mut e = engine();
        queue_reads_then_claims(&mut e, 50, 100);
        e.set_open_channel(Some(30));
        let order = sent_in_order(&mut e);
        let at = |wanted| order.iter().position(|o| *o == wanted).unwrap();
        assert_eq!([at((30, 1)), at((30, 2)), at((30, 3))], [3, 7, 11]);
        // Then the others', so that nothing keeps any of them for good.
        assert_eq!(at((1, 1)), 15);
        let claims: Vec<_> = order.iter().filter(|o| o.0 == 0).map(|o| o.1).collect();
        assert_eq!(claims, (1..=100).collect::<Vec<_>>());
    }

    #[test]
    fn the_engine_looked_at_asks_again_first_where_a_connection_is_shared() {
        for (looked_at, sends, waits) in [
            (false, false, [1_000, 2_000, 4_000, 4_000]),
            (false, true, [1_000; 4]),
            (true, false, [100; 4]),
        ] {
            let mut e = engine();
            e.now_ms = T0;
            e.refilled_ms = T0;
            e.set_open_channel(looked_at.then_some(30));
            if sends {
                let ch = e.channels.entry(30).or_default();
                ch.outbox.push_back(Outgoing::Text(Queued::text("waits")));
            }
            let answer = |id, result| {
                pb::ServerFrame {
                    frame: Some(Frame::Response(pb::Response {
                        request_id: id,
                        result: Some(result),
                    })),
                    space: 0,
                }
                .encode_to_vec()
            };
            let ids = |e: &mut Engine| -> Vec<u64> {
                e.pump();
                let frames = e.take().0;
                let decode = |f: &Vec<u8>| pb::ClientFrame::decode(f.as_slice()).unwrap();
                frames.iter().map(|f| decode(f).request_id).collect()
            };
            e.queue.clear();
            e.ask_pins(1, 1, 1);
            e.ask_pins(2, 1, 1);
            let mut now = T0;
            for wait in waits {
                let asked = ids(&mut e);
                assert_eq!(asked.len(), 2, "{looked_at} {sends} {wait}");
                for id in asked {
                    // Both refused at once wait as one.
                    let busy = pb::Error {
                        code: ErrorCode::RateLimited as i32,
                        ..Default::default()
                    };
                    e.receive(&answer(id, Reply::Error(busy)), now).unwrap();
                }
                assert!(e.queue.iter().all(|(at, ..)| *at == now + wait), "{wait}");
                now += wait;
                (e.now_ms, e.refilled_ms) = (now, now);
                e.tokens = 2.0;
            }
            // One that is taken ends them.
            let id = ids(&mut e)[0];
            let none = Reply::Messages(pb::Messages::default());
            e.receive(&answer(id, none), now).unwrap();
            assert_eq!(e.too_fast, (0, 0));
        }
    }

    #[test]
    #[ignore = "run by hand with --release"]
    fn engine_benchmark_a_year_of_a_1000_member_community() {
        let start = std::time::Instant::now();
        let result =
            benchmark_engine(1000, 4000, &|| start.elapsed().as_secs_f64() * 1000.0).unwrap();
        println!("{result:?}");
        assert_eq!(result.entries, 4002);
        // The 3 s join target needs the network's share left over; the
        // browser takes about twice the native time.
        assert!(result.joined_ms < 1100.0, "{result:?}");
    }

    /// The engine of a member of a community of a few entries, signed in,
    /// with what it was built from.
    fn member() -> (Engine, moose_core::community::BenchmarkLog) {
        let built = moose_core::community::benchmark_log(3, 10).unwrap();
        let state = pb::ClientState {
            identity_seed: built.newcomer.to_seed().to_vec(),
            device_seed: built.newcomer_device.to_seed().to_vec(),
            document: Some(built.newcomer_document.clone()),
            certificate: Some(built.newcomer_certificate.clone()),
            log: built.log.clone(),
            ..Default::default()
        }
        .encode_to_vec();
        let mut e = Engine::restore(&state, "chat.example").unwrap();
        (e.member, e.signed_in, e.now_ms, e.now) = (true, true, T0, T0 / 1000);
        e.take();
        (e, built)
    }

    fn asked(frames: &[Vec<u8>]) -> Vec<(u64, Request)> {
        let decode = |f: &Vec<u8>| {
            let f = pb::ClientFrame::decode(f.as_slice()).unwrap();
            (f.request_id, f.request.unwrap())
        };
        frames.iter().map(decode).collect()
    }

    fn answered(id: u64, result: Reply) -> Vec<u8> {
        pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: id,
                result: Some(result),
            })),
            space: 0,
        }
        .encode_to_vec()
    }

    #[test]
    fn a_split_is_placed_only_where_a_log_can_reach() {
        assert_eq!(split_at::<u32>(0, false), None);
        assert_eq!(split_at::<u32>(3, false), Some((2, 2)));
        assert_eq!(split_at::<u32>(3, true), Some((2, 3)));
        let most = u64::from(u32::MAX);
        assert_eq!(split_at::<u32>(most + 1, false), Some((u32::MAX, u32::MAX)));
        assert_eq!(split_at::<u32>(most + 1, true), None);
        assert_eq!(split_at::<u32>(u64::MAX, true), None);
    }

    #[test]
    fn entries_that_bring_the_log_no_further_are_not_asked_for_again() {
        let (mut e, built) = member();
        let head = pb::Head {
            sequence: built.state.head_sequence + 1,
            ..Default::default()
        };
        e.fetch_entries();
        let mut at = T0;
        let mut fetches = 0;
        for _ in 0..5 {
            at += 1_000;
            e.tick(at);
            for (id, request) in asked(&e.take().0) {
                if !matches!(request, Request::GetEntries(_)) {
                    continue;
                }
                fetches += 1;
                let old = pb::Entries {
                    entries: vec![built.log[0].clone()],
                    head: Some(head.clone()),
                };
                e.receive(&answered(id, Reply::Entries(old)), at).unwrap();
            }
        }
        assert_eq!(fetches, 1);
    }

    #[test]
    fn an_entry_given_back_that_is_never_taken_or_refused_ends_with_its_message_marked() {
        // `takes`: after a minute, as a server put back to a backup does.
        for (slow_down, takes) in [(true, false), (false, false), (true, true)] {
            let (mut e, built) = member();
            let entry = sign_entry(
                &built.owner,
                built.state.head_sequence + 1,
                Some(built.state.head_hash),
                T0 / 1000,
                Change::CreateChannel(pb::CreateChannel {
                    name: "plans".into(),
                    ..Default::default()
                }),
            );
            let device = SigningKey::generate().public();
            e.heard(1, 5, device, entry.clone(), T0 / 1000);
            let mut events = Vec::new();
            let mut given_back = 0;
            for second in 1..=120 {
                let at = T0 + second * 1_000;
                e.tick(at);
                let (frames, told) = e.take();
                events.extend(told);
                for (id, request) in asked(&frames) {
                    let answer = match request {
                        Request::GetEntries(_) => Reply::Entries(pb::Entries::default()),
                        Request::SubmitEntry(s) if s.relay.is_some() => {
                            given_back += 1;
                            if !slow_down {
                                continue;
                            }
                            if takes && second > 61 {
                                Reply::EntryAccepted(pb::EntryAccepted::default())
                            } else {
                                Reply::Error(pb::Error {
                                    code: ErrorCode::RateLimited.into(),
                                    ..Default::default()
                                })
                            }
                        }
                        _ => continue,
                    };
                    e.receive(&answered(id, answer), at).unwrap();
                }
                let entries = vec![entry.clone()];
                e.entries_delivered(device, pb::EntriesDelivery { entries });
            }
            assert!(given_back > 0);
            assert!(e.heads_settled(), "slow down: {slow_down}");
            let marked = Event::Notice(Notice::InvalidState { channel: 1, id: 5 });
            assert_eq!(events.contains(&marked), !takes, "{events:?}");
            assert_eq!(e.log.last() == Some(&entry), takes);
            assert!(!events.contains(&Event::Notice(Notice::HidingChanges)));
        }
    }

    /// Its sender did nothing wrong: they are asked again for what they name
    /// later, and their message isn't marked.
    #[test]
    fn a_head_the_log_comes_to_while_its_sender_is_asked_is_waited_for_no_longer() {
        // Whether the server orders the change named, or another in its place.
        for same in [true, false] {
            let (mut e, built) = member();
            let named = |name: &str| {
                let change = Change::CreateChannel(pb::CreateChannel {
                    name: name.into(),
                    ..Default::default()
                });
                let (at, before) = (built.state.head_sequence + 1, built.state.head_hash);
                sign_entry(&built.owner, at, Some(before), T0 / 1000, change)
            };
            let entry = named("plans");
            let device = SigningKey::generate().public();
            e.heard(1, 5, device, entry.clone(), T0 / 1000);
            e.tick(T0 + 1_000);
            for (id, request) in asked(&e.take().0) {
                if matches!(request, Request::GetEntries(_)) {
                    let none = Reply::Entries(pb::Entries::default());
                    e.receive(&answered(id, none), T0 + 1_000).unwrap();
                }
            }
            assert!(!e.heads_settled(), "its sender is asked");
            let ordered = if same { entry } else { named("other") };
            let event = pb::event::Event::EntryAppended(ordered.clone());
            let frame = pb::ServerFrame {
                frame: Some(Frame::Event(pb::Event { event: Some(event) })),
                space: 0,
            };
            e.receive(&frame.encode_to_vec(), T0 + 2_000).unwrap();
            assert_eq!(e.log.last(), Some(&ordered));
            assert!(e.heads_settled(), "same: {same}");
            e.tick(T0 + 60_000);
            let marked = |e: &Event| matches!(e, Event::Notice(Notice::InvalidState { .. }));
            assert!(!e.take().1.iter().any(marked), "same: {same}");
        }
    }

    fn channel_made(
        built: &moose_core::community::BenchmarkLog,
        before: (u64, moose_core::community::Hash),
        name: &str,
    ) -> Signed {
        let change = Change::CreateChannel(pb::CreateChannel {
            name: name.into(),
            ..Default::default()
        });
        sign_entry(
            &built.owner,
            before.0 + 1,
            Some(before.1),
            T0 / 1000,
            change,
        )
    }

    /// The server takes `entry` as a change `e` made, which it answers also
    /// while `e` waits for the log.
    fn accepted(e: &mut Engine, entry: &Signed) {
        let submit = pb::SubmitEntry {
            entry: Some(entry.clone()),
            ..Default::default()
        };
        let asked = (Pending::Submit(entry.clone()), Request::SubmitEntry(submit));
        // Higher than any it asks by itself, and one a server may name.
        let number = 1 << 60;
        e.requests.insert(number, asked);
        let taken = Reply::EntryAccepted(pb::EntryAccepted::default());
        e.receive(&answered(number, taken), e.now_ms).unwrap();
    }

    /// The number of the first request of the kind `is` that `e` sends: it
    /// asks for much at once here, and only so much each second.
    fn asks(e: &mut Engine, is: fn(&Request) -> bool) -> u64 {
        for _ in 0..30 {
            e.tick(e.now_ms + 1_000);
            if let Some((id, _)) = asked(&e.take().0).into_iter().find(|(_, r)| is(r)) {
                return id;
            }
        }
        panic!("doesn't ask")
    }

    fn is_fetch(request: &Request) -> bool {
        matches!(request, Request::GetEntries(_))
    }

    /// Its sender didn't answer once, so only the server's answer counts:
    /// a change of this device that is taken before it says nothing.
    #[test]
    fn an_own_change_taken_before_the_log_came_marks_nobodys_message() {
        let (mut e, built) = member();
        let at = (built.state.head_sequence, built.state.head_hash);
        let device = SigningKey::generate().public();
        e.heard(1, 5, device, channel_made(&built, at, "never"), T0 / 1000);
        let none = Reply::Entries(pb::Entries::default());
        let id = asks(&mut e, is_fetch);
        e.receive(&answered(id, none), e.now_ms).unwrap();
        e.tick(e.now_ms + 11_000);
        let marked = |e: &Event| matches!(e, Event::Notice(Notice::InvalidState { .. }));
        assert_eq!(e.take().1.iter().filter(|e| marked(e)).count(), 1);
        assert!(e.heads_settled());

        let own = channel_made(&built, at, "own");
        let hash = moose_core::community::entry_hash(&own);
        let theirs = channel_made(&built, (at.0 + 1, hash), "theirs");
        e.heard(1, 6, device, theirs.clone(), T0 / 1000);
        let id = asks(&mut e, is_fetch);
        accepted(&mut e, &own);
        assert_eq!(e.log.last(), Some(&own));
        let both = Reply::Entries(pb::Entries {
            entries: vec![own, theirs.clone()],
            ..Default::default()
        });
        e.receive(&answered(id, both), e.now_ms).unwrap();
        assert_eq!(e.log.last(), Some(&theirs));
        assert!(e.heads_settled());
        assert!(!e.take().1.iter().any(marked));
    }

    /// While the groups' names are awaited no entry joins the log, so an own
    /// change that is taken says nothing of what the server holds.
    #[test]
    fn an_entry_set_aside_while_a_refusal_is_checked_hides_nothing() {
        let (mut e, built) = member();
        let at = (built.state.head_sequence, built.state.head_hash);
        let device = SigningKey::generate().public();
        let theirs = channel_made(&built, at, "theirs");
        e.heard(1, 5, device, theirs.clone(), T0 / 1000);
        let none = Reply::Entries(pb::Entries::default());
        let id = asks(&mut e, is_fetch);
        e.receive(&answered(id, none), e.now_ms).unwrap();
        let entries = vec![theirs];
        e.entries_delivered(device, pb::EntriesDelivery { entries });
        let given = asks(&mut e, |r| matches!(r, Request::SubmitEntry(_)));
        let refused = Reply::Error(pb::Error {
            code: ErrorCode::EntryRefused.into(),
            ..Default::default()
        });
        e.receive(&answered(given, refused), e.now_ms).unwrap();
        assert!(e.sending_held(), "the refusal is checked");
        e.group_names.start(at.0, &mut e.assignment);
        let other = channel_made(&built, at, "other");
        accepted(&mut e, &other);
        let hiding = Event::Notice(Notice::HidingChanges);
        assert!(!e.take().1.contains(&hiding));
        assert!(e.sending_held(), "still checked");
    }

    #[test]
    fn messages_of_channels_the_log_never_names_are_kept_for_a_few_only() {
        let (mut e, _) = member();
        let before = e.channels.len();
        for channel in 1_000_000..1_000_100 {
            let message = pb::StoredMessage {
                id: 1,
                channel,
                ..Default::default()
            };
            e.arrived(message, true);
        }
        assert_eq!(e.channels.len() - before, 16);
    }

    #[test]
    fn an_entry_not_tied_to_its_author_is_dropped_without_failing() {
        let built = moose_core::community::benchmark_log(3, 400).unwrap();
        let mut log = built.log.clone();
        let last = log.pop().unwrap();
        let state = pb::ClientState {
            identity_seed: built.newcomer.to_seed().to_vec(),
            device_seed: built.newcomer_device.to_seed().to_vec(),
            document: Some(built.newcomer_document.clone()),
            certificate: Some(built.newcomer_certificate.clone()),
            log,
            ..Default::default()
        }
        .encode_to_vec();
        let mut engine = Engine::restore(&state, "chat.example").unwrap();
        engine.events.clear();
        // A signature that fails, and an author that is no key.
        let mut forged = last.clone();
        forged.signature[0] ^= 1;
        let mut keyless = last.clone();
        let mut body = pb::CommunityEntry::decode(keyless.body.as_slice()).unwrap();
        body.author = vec![1, 2, 3];
        keyless.body = body.encode_to_vec();
        for entry in [&forged, &keyless] {
            engine.take_entry(entry);
            assert!(
                !engine
                    .events
                    .iter()
                    .any(|e| matches!(e, Event::Failed { .. })),
                "{:?}",
                engine.events
            );
        }
        assert_eq!(engine.log.len(), 401);
        engine.take_entry(&last);
        assert_eq!(engine.log.len(), 402);
        let me = engine.identity();
        assert!(engine.community.as_ref().unwrap().is_member(&me));
    }

    #[test]
    fn a_report_names_its_author_only_when_the_log_shows_that_device_as_theirs() {
        use moose_core::address::Address;
        use moose_core::community::{invite_code_hash, sign_entry};
        use moose_core::identity::{
            DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
        };
        use moose_core::keys::{Purpose, SigningKey};
        use moose_core::report;
        let built = moose_core::community::benchmark_log(3, 10).unwrap();
        // The author joins last, with a device whose key is known here.
        let (author, device) = (SigningKey::generate(), &SigningKey::generate());
        let (mut log, mut state) = (built.log.clone(), built.state.clone());
        let mut add = |by: &SigningKey, change| {
            let at = built.state.members[&built.newcomer.public()].joined_at + 1;
            let head = Some(state.head_hash);
            let entry = sign_entry(by, state.head_sequence + 1, head, at, change);
            state.apply(&entry).unwrap();
            log.push(entry);
        };
        let code = b"a code for the author".to_vec();
        add(
            &built.owner,
            pb::community_entry::Change::CreateInvite(pb::CreateInvite {
                code_hash: invite_code_hash(&code).to_vec(),
                ..Default::default()
            }),
        );
        let document = DocumentContent {
            recovery: RecoveryKey::generate().public(),
            address: Address::parse("author@home.example").unwrap(),
            display_name: "Author".into(),
            devices: vec![issue_device_certificate(&author, device.public(), "", 1)],
            revoked: vec![],
            version: 1,
        };
        add(
            &author,
            pb::community_entry::Change::Join(pb::Join {
                invite_code: code,
                identity_document: Some(sign_document(&author, &document)),
                ..Default::default()
            }),
        );
        let state = pb::ClientState {
            identity_seed: built.newcomer.to_seed().to_vec(),
            device_seed: built.newcomer_device.to_seed().to_vec(),
            document: Some(built.newcomer_document.clone()),
            certificate: Some(built.newcomer_certificate.clone()),
            log,
            ..Default::default()
        }
        .encode_to_vec();
        let mut engine = Engine::restore(&state, "chat.example").unwrap();
        let channel = *built.state.channels.keys().next().unwrap();
        let body = pb::SealedBody {
            group_id: channel.to_be_bytes().to_vec(),
            epoch: 3,
            sent_at: 1000,
            content: Some(pb::Content {
                kind: Some(pb::content::Kind::Text(pb::Text {
                    body: "buy now".into(),
                    ..Default::default()
                })),
            }),
            ..Default::default()
        };
        let signed = device.sign(Purpose::Message, body.encode_to_vec());
        // The same body the author's device signed, under its own
        // certificate, under one a stranger issued for that device, and
        // under one another member issued for it.
        let stranger = SigningKey::generate();
        let report_of = |id: u64, by: &SigningKey| {
            let sealed = pb::Sealed {
                body: Some(signed.clone()),
                device_certificate: Some(issue_device_certificate(by, device.public(), "", 1)),
                padding: Vec::new(),
            };
            let (_, seal_key) =
                report::verify_report_key(&report::report_key(&built.newcomer_device)).unwrap();
            pb::Report {
                id,
                channel,
                message: 42,
                created_at: 1,
                sealed: report::seal(
                    &seal_key,
                    &pb::ReportBody {
                        channel,
                        message: 42,
                        sealed_message: sealed.encode_to_vec(),
                        reason: pb::ReportReason::Spam.into(),
                        comment: String::new(),
                    },
                ),
                sender_device: device.public().to_vec(),
                epoch: 3,
                closed_at: 0,
                closed_by: Vec::new(),
                envelope: Vec::new(),
            }
        };
        engine.events.clear();
        engine.reports(vec![
            report_of(1, &author),
            report_of(2, &stranger),
            report_of(3, &built.owner),
        ]);
        let Some(Event::Reports(reports)) = engine.events.pop() else {
            panic!("{:?}", engine.events)
        };
        let shown: Vec<_> = reports
            .iter()
            .map(|r| (r.reported.as_ref().map(|x| x.sender), r.problem.is_some()))
            .collect();
        assert_eq!(
            shown,
            [(Some(author.public()), false), (None, true), (None, true)]
        );
    }

    #[test]
    fn the_view_is_shown_again_when_the_verification_wait_ends() {
        let built = moose_core::community::benchmark_log(3, 10).unwrap();
        let mut log = built.log.clone();
        let joined = built.state.members[&built.newcomer.public()].joined_at;
        log.push(moose_core::community::sign_entry(
            &built.owner,
            built.state.head_sequence + 1,
            Some(built.state.head_hash),
            joined + 1,
            pb::community_entry::Change::SetCommunity(pb::SetCommunity {
                verification_level: Some(pb::VerificationLevel::Wait.into()),
                ..Default::default()
            }),
        ));
        let state = pb::ClientState {
            identity_seed: built.newcomer.to_seed().to_vec(),
            device_seed: built.newcomer_device.to_seed().to_vec(),
            document: Some(built.newcomer_document.clone()),
            certificate: Some(built.newcomer_certificate.clone()),
            log,
            ..Default::default()
        }
        .encode_to_vec();
        let mut engine = Engine::restore(&state, "chat.example").unwrap();
        engine.tick((joined + 60) * 1000);
        assert_eq!(engine.verification_wait(), 540);
        let ends = (joined + 600) * 1000;
        assert!(engine.next_wakeup().is_some_and(|at| at <= ends));
        assert!(engine.take_log_moved(), "the restored log was replayed");
        engine.events.clear();
        engine.tick(ends);
        assert_eq!(engine.verification_wait(), 0);
        assert!(
            engine.events.contains(&Event::CommunityChanged),
            "{:?}",
            engine.events
        );
        // A change shown without a new entry leaves nothing to save.
        assert!(!engine.take_log_moved());
    }

    /// `cargo test --release -p moose-client join_benchmark -- --ignored --nocapture`
    #[test]
    #[ignore = "takes a minute; run by hand with --release"]
    fn join_benchmark_a_1000_member_community_of_3000_devices() {
        let start = std::time::Instant::now();
        let result = benchmark_join(1000, 4000, 3000, 50, 50.0, &|| {
            start.elapsed().as_secs_f64() * 1000.0
        })
        .unwrap();
        // Each part's WebAssembly time over its native time, as measured by
        // `benchmark_join` in Node (V8) at this size: the add and the join
        // are slower there than the replay, so each part is scaled by its
        // own ratio rather than the total by one.
        const REPLAY: f64 = 2.0;
        const ADD: f64 = 5.3;
        const JOIN: f64 = 3.1;
        const APPLY: f64 = 1.2;
        let browser = (REPLAY * result.replay_ms).max(ADD * result.add_ms + result.upload_ms)
            + result.download_ms
            + JOIN * result.join_ms;
        println!(
            "{result:?} total_ms {:.0} browser estimate {browser:.0}",
            result.total_ms()
        );
        // #general opens within 8 s in the browser, with 1.3 s left for
        // events, the claim, ordering and round trips.
        assert!(browser < 6_700.0, "{browser:.0} ms: {result:?}");
        // Each other device applies one commit per shared group entered:
        // within 0.4 s in the browser.
        assert!(APPLY * result.apply_ms < 400.0, "{result:?}");
        // A device away for a week in which 50 members joined: its
        // restore, the replay of the week's entries (bounded here by a
        // whole replay), and the 50 adds of that channel's group.
        let back = REPLAY * (result.restore_ms + result.replay_ms)
            + APPLY * result.away_ms
            + result.away_download_ms;
        println!("back after 50 joins: browser estimate {back:.0}");
        // A device away for a week in which 50 members joined opens a
        // channel within 20 s in the browser.
        assert!(back < 20_000.0, "{back:.0} ms: {result:?}");
    }

    #[test]
    fn the_join_benchmark_runs_on_a_small_community() {
        let start = std::time::Instant::now();
        let result = benchmark_join(3, 400, 4, 2, 50.0, &|| {
            start.elapsed().as_secs_f64() * 1000.0
        })
        .unwrap();
        assert!(result.add_bytes.iter().all(|&b| b > 0), "{result:?}");
        assert!(result.total_ms() >= result.download_ms + result.join_ms);
        assert!(result.away_ms > 0.0, "{result:?}");
    }

    #[test]
    fn a_document_that_hides_the_device_s_name_hides_it_in_key_packages_and_messages_too() {
        let mut e = engine();
        let names = |bytes: &[u8]| bytes.windows(6).any(|w| w == b"Laptop");
        let shown = |e: &Engine| {
            let d = &e.device;
            names(&d.key_package().unwrap()) || names(&d.last_resort_key_package().unwrap())
        };
        assert!(shown(&e));
        e.published = true;
        let hidden = moose_core::identity::hide_details(&e.keys.identity, &e.keys.document)
            .unwrap()
            .unwrap();
        e.set_document(hidden, 5_000);
        assert_eq!(e.document_version(), 2);
        assert!(!shown(&e));
        assert!(!names(&e.keys.certificate.body));
        assert!(!e.published, "the packages the server holds name it");

        // One saved with the certificate from before takes the document's.
        let keys = Keys {
            identity: SigningKey::from_seed(&e.keys.identity.to_seed()),
            device: SigningKey::from_seed(&e.keys.device.to_seed()),
            document: e.keys.document.clone(),
            certificate: issue_device_certificate(
                &e.keys.identity,
                e.keys.device.public(),
                "Laptop",
                1,
            ),
        };
        let again = Engine::new(keys, "chat.example", Intent::SignIn).unwrap();
        assert!(!shown(&again));
    }

    #[test]
    fn the_engine_benchmark_runs_on_a_small_log() {
        let start = std::time::Instant::now();
        let result = benchmark_engine(3, 400, &|| start.elapsed().as_secs_f64() * 1000.0).unwrap();
        assert_eq!(result.entries, 402);
    }
    use moose_core::address::Address;
    use moose_core::identity::{
        DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
    };

    pub(crate) fn engine() -> Engine {
        engine_of(&RecoveryKey::generate())
    }

    /// One whose person has this `recovery` key.
    pub(crate) fn engine_of(recovery: &RecoveryKey) -> Engine {
        let identity = SigningKey::generate();
        let device = SigningKey::generate();
        let certificate = issue_device_certificate(&identity, device.public(), "Laptop", 1);
        let document = sign_document(
            &identity,
            &DocumentContent {
                recovery: recovery.public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Someone".into(),
                devices: vec![certificate.clone()],
                revoked: vec![],
                version: 1,
            },
        );
        let keys = Keys {
            identity,
            device,
            document,
            certificate,
        };
        Engine::new(keys, "chat.example", Intent::SignIn).unwrap()
    }

    #[test]
    fn a_document_above_what_changes_lead_to_is_not_taken() {
        let mut e = engine();
        let now = 1_750_000_000;
        // The highest a version may be: 10 minutes ahead, in milliseconds.
        let most = (now + 600) * 1_000;
        for (version, taken) in [(most + 1, false), (most, true)] {
            let mut body = pb::IdentityDocument::decode(e.keys.document.body.as_slice()).unwrap();
            body.version = version;
            let document = e
                .keys
                .identity
                .sign(Purpose::IdentityDocument, body.encode_to_vec());
            e.set_document(document, now * 1_000);
            assert_eq!(e.document_version() == version, taken);
        }
    }

    /// Whether it says so itself or by the home that passes it on.
    #[test]
    fn a_number_too_high_to_count_on_from_is_refused() {
        let named = |n: u64| pb::Response {
            request_id: 99,
            result: Some(Reply::Commits(pb::Commits {
                epoch: n,
                ..Default::default()
            })),
        };
        let frame = |space, frame| {
            let frame = Some(frame);
            pb::ServerFrame { space, frame }.encode_to_vec()
        };
        for (n, taken) in [(1 << 61, true), ((1 << 61) + 1, false), (u64::MAX, false)] {
            let mut e = engine();
            let direct = frame(e.space, Frame::Response(named(n)));
            assert_eq!(e.receive(&direct, T0).is_ok(), taken, "{n}");
            e.reading = Some(("hub.example".into(), 8));
            e.relaying = true;
            let hub = frame(8, Frame::Response(named(n)));
            let passed_on = frame(e.space, Frame::FromHub(hub));
            assert_eq!(e.receive(&passed_on, T0).is_ok(), taken, "{n}");
        }
    }

    /// An old invite redeemed at a community's founding server once it
    /// moved: the server refuses the Join naming the hub, and the joiner is
    /// told to join there with the same invite rather than given up.
    #[test]
    fn a_join_at_a_community_that_moved_is_sent_on_to_its_hub() {
        let mut e = engine();
        e.intent = Intent::Join {
            invite_code: b"code".to_vec(),
        };
        e.take();
        e.admit_at(pb::Head {
            root_hash: vec![1; 32],
            sequence: 4,
            hash: vec![2; 32],
            invite_keyed: false,
        });
        e.pump();
        let (frames, _) = e.take();
        let asked = frames
            .iter()
            .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
            .find(|f| matches!(f.request, Some(Request::SubmitEntry(_))))
            .expect("the join is submitted");
        let moved = pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: asked.request_id,
                result: Some(Reply::Error(pb::Error {
                    code: ErrorCode::SpaceMoved as i32,
                    message: "This community moved to b.example.".into(),
                    moved_domain: "b.example".into(),
                    moved_space: 7,
                    ..Default::default()
                })),
            })),
            space: 0,
        };
        e.receive(&moved.encode_to_vec(), 1_800_000_000_000)
            .unwrap();
        let (frames, events) = e.take();
        assert!(frames.is_empty(), "nothing more is sent here");
        assert!(
            events.iter().any(
                |ev| matches!(ev, Event::JoinMoved { domain, space: 7 } if domain == "b.example")
            ),
            "{events:?}"
        );
        assert!(!events.iter().any(|ev| matches!(ev, Event::Failed { .. })));
    }

    #[test]
    fn a_join_proves_a_keyed_invites_code_and_shows_any_other() {
        use moose_core::community::{invite_code_hash, invite_proof, new_invite_code};
        let code = new_invite_code();
        for keyed in [true, false] {
            let mut e = engine();
            e.intent = Intent::Join {
                invite_code: code.clone(),
            };
            e.take();
            e.request(Pending::Head, Request::GetHead(e.head_request()));
            e.pump();
            let (frames, _) = e.take();
            let asked = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
            assert_eq!(
                asked.request,
                Some(Request::GetHead(pb::GetHead {
                    invite_code_hash: invite_code_hash(&code).to_vec(),
                }))
            );
            e.admit_at(pb::Head {
                root_hash: vec![1; 32],
                sequence: 4,
                hash: vec![2; 32],
                invite_keyed: keyed,
            });
            e.pump();
            let (frames, _) = e.take();
            let join = frames
                .iter()
                .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
                .find_map(|f| match f.request {
                    Some(Request::SubmitEntry(s)) => match decode_entry(&s.entry?)?.change {
                        Some(Change::Join(j)) => Some(j),
                        _ => None,
                    },
                    _ => None,
                })
                .expect("a join is submitted");
            if keyed {
                assert!(join.invite_code.is_empty());
                assert_eq!(join.code_hash, invite_code_hash(&code));
                assert_eq!(
                    join.code_proof,
                    invite_proof(&code, &[1; 32], &e.keys.identity.public(), &[2; 32])
                );
            } else {
                // A code of the keyed form, for an invite without a key, is
                // shown: apps before 0.3.0 replay no proof.
                assert_eq!(join.invite_code, code);
                assert!(join.code_proof.is_empty() && join.code_hash.is_empty());
            }
        }
    }

    #[test]
    fn a_commit_too_large_for_a_frame_goes_in_parts_one_at_a_time() {
        let mut e = engine();
        let commit = pb::SubmitCommit {
            unreadable_at: None,
            group: 0,
            channel: 7,
            epoch: 3,
            commit: vec![1; 100],
            welcome: vec![2; 12 * 1024 * 1024],
            tree: vec![3; 8 * 1024 * 1024],
            head_sequence: 9,
        };
        e.request(
            Pending::Commit { slot: 7 },
            Request::SubmitCommit(commit.clone()),
        );
        // A small one goes whole.
        let small = pb::SubmitCommit {
            welcome: vec![],
            tree: vec![],
            ..commit.clone()
        };
        e.request(
            Pending::Commit { slot: 8 },
            Request::SubmitCommit(small.clone()),
        );
        e.pump();
        let decode = |frames: Vec<Vec<u8>>| -> Vec<pb::ClientFrame> {
            frames
                .iter()
                .map(|f| pb::ClientFrame::decode(f.as_slice()).unwrap())
                .collect()
        };
        let part = |frame: &pb::ClientFrame| match &frame.request {
            Some(Request::SubmitCommitPart(p)) => p.clone(),
            other => panic!("not a part: {other:?}"),
        };
        let answer = |id, result| {
            pb::ServerFrame {
                frame: Some(Frame::Response(pb::Response {
                    request_id: id,
                    result: Some(result),
                })),
                space: 0,
            }
            .encode_to_vec()
        };
        let busy = pb::Error {
            code: ErrorCode::RateLimited as i32,
            ..Default::default()
        };
        // Only the first part goes until it is taken.
        let frames = decode(e.take().0);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1].request, Some(Request::SubmitCommit(small)));
        let first = part(&frames[0]);
        assert_eq!((first.index, first.last), (0, false));
        let mut whole = first.bytes.clone();
        // A refusal of a part waits and sends the whole again, from part 0.
        e.receive(&answer(frames[0].request_id, Reply::Error(busy)), T0)
            .unwrap();
        assert!(e.take().0.is_empty(), "nothing more is sent at once");
        assert!(matches!(
            e.queue.front(),
            Some((_, Pending::Commit { slot: 7 }, Request::SubmitCommit(c))) if *c == commit
        ));
        e.tick(T0 + RATE_LIMITED_WAIT_MS);
        let again = decode(e.take().0);
        assert_eq!(part(&again[0]).index, 0);
        // Each Ok sends the next part; the last is answered for the whole.
        let mut id = again[0].request_id;
        for n in 1..3u32 {
            e.receive(
                &answer(id, Reply::Ok(pb::Empty {})),
                T0 + RATE_LIMITED_WAIT_MS,
            )
            .unwrap();
            let next = decode(e.take().0);
            assert_eq!(next.len(), 1);
            assert!(next[0].encoded_len() <= 16 * 1024 * 1024);
            let p = part(&next[0]);
            assert_eq!((p.index, p.last), (n, n == 2));
            whole.extend_from_slice(&p.bytes);
            id = next[0].request_id;
        }
        assert_eq!(pb::SubmitCommit::decode(whole.as_slice()).unwrap(), commit);
        assert!(matches!(
            e.requests.get(&id),
            Some((Pending::Commit { slot: 7 }, _))
        ));
    }

    #[test]
    fn a_second_commit_in_parts_waits_until_the_first_has_sent_its_last_part() {
        let mut e = engine();
        let large = |channel| pb::SubmitCommit {
            unreadable_at: None,
            group: 0,
            channel,
            epoch: 3,
            commit: vec![1; 100],
            welcome: vec![2; 12 * 1024 * 1024],
            tree: vec![3; 8 * 1024 * 1024],
            head_sequence: 9,
        };
        for channel in [7, 8] {
            e.request(
                Pending::Commit { slot: channel },
                Request::SubmitCommit(large(channel)),
            );
        }
        let decode = |frames: Vec<Vec<u8>>| -> Vec<(u64, pb::SubmitCommitPart)> {
            frames
                .iter()
                .map(|f| {
                    let frame = pb::ClientFrame::decode(f.as_slice()).unwrap();
                    match frame.request {
                        Some(Request::SubmitCommitPart(p)) => (frame.request_id, p),
                        other => panic!("not a part: {other:?}"),
                    }
                })
                .collect()
        };
        let ok = |id| {
            pb::ServerFrame {
                frame: Some(Frame::Response(pb::Response {
                    request_id: id,
                    result: Some(Reply::Ok(pb::Empty {})),
                })),
                space: 0,
            }
            .encode_to_vec()
        };
        e.pump();
        let shape = |sent: &[(u64, pb::SubmitCommitPart)]| -> Vec<(u32, bool)> {
            sent.iter().map(|(_, p)| (p.index, p.last)).collect()
        };
        // The second commit's first part goes only once the first commit's
        // last part is out: never between its parts.
        let sent = decode(e.take().0);
        assert_eq!(shape(&sent), vec![(0, false)]);
        // Until the answer, no time passing lets the second go.
        e.tick(T0);
        assert_eq!(e.next_wakeup(), None);
        e.receive(&ok(sent[0].0), T0).unwrap();
        let sent = decode(e.take().0);
        assert_eq!(shape(&sent), vec![(1, false)]);
        e.receive(&ok(sent[0].0), T0).unwrap();
        let sent = decode(e.take().0);
        assert_eq!(shape(&sent), vec![(2, true), (0, false)]);
    }

    #[test]
    fn an_upload_in_parts_waits_longer_each_time_no_place_is_free() {
        let mut e = engine();
        e.request(
            Pending::Commit { slot: 7 },
            Request::SubmitCommit(pb::SubmitCommit {
                unreadable_at: None,
                group: 0,
                channel: 7,
                epoch: 3,
                commit: vec![1; 100],
                welcome: vec![2; 12 * 1024 * 1024],
                tree: vec![3; 8 * 1024 * 1024],
                head_sequence: 9,
            }),
        );
        let answer = |id, result| {
            pb::ServerFrame {
                frame: Some(Frame::Response(pb::Response {
                    request_id: id,
                    result: Some(result),
                })),
                space: 0,
            }
            .encode_to_vec()
        };
        let busy = || {
            Reply::Error(pb::Error {
                code: ErrorCode::RateLimited as i32,
                ..Default::default()
            })
        };
        let first_id = |e: &mut Engine| {
            let frames = e.take().0;
            assert_eq!(frames.len(), 1);
            pb::ClientFrame::decode(frames[0].as_slice())
                .unwrap()
                .request_id
        };
        e.pump();
        let mut now = T0;
        // 1 s, 2 s, 4 s ... between tries, up to a minute.
        for wait in [1_000, 2_000, 4_000, 8_000, 16_000, 32_000, 60_000, 60_000] {
            let id = first_id(&mut e);
            e.receive(&answer(id, busy()), now).unwrap();
            assert_eq!(e.queue.front().map(|(at, _, _)| *at), Some(now + wait));
            now += wait;
            e.tick(now);
        }
        // A part taken starts the waits again from a second.
        let id = first_id(&mut e);
        e.receive(&answer(id, Reply::Ok(pb::Empty {})), now)
            .unwrap();
        let id = first_id(&mut e);
        e.receive(&answer(id, busy()), now).unwrap();
        assert_eq!(e.queue.front().map(|(at, _, _)| *at), Some(now + 1_000));
    }

    #[test]
    fn a_conversations_engine_takes_only_its_own_spaces_frames() {
        let mut e = engine();
        e.space = 5;
        e.open_space(T0);
        let (frames, _) = e.take();
        let open = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
        assert_eq!(open.space, 5);
        let ready = |space| {
            pb::ServerFrame {
                frame: Some(Frame::Response(pb::Response {
                    request_id: open.request_id,
                    result: Some(Reply::Ready(pb::Ready {
                        member: true,
                        ..Default::default()
                    })),
                })),
                space,
            }
            .encode_to_vec()
        };
        // The community's answer to a request of the same number.
        e.receive(&ready(0), T0).unwrap();
        assert!(!e.take().1.contains(&Event::SignedIn { member: true }));
        e.receive(&ready(5), T0).unwrap();
        assert!(e.take().1.contains(&Event::SignedIn { member: true }));
    }

    #[test]
    fn a_refused_space_says_so_apart_from_other_failures() {
        let mut e = engine();
        e.create_space(pb::SpaceKind::Direct, T0);
        let (frames, _) = e.take();
        let asked = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
        let refusal = pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: asked.request_id,
                result: Some(Reply::Error(pb::Error {
                    code: ErrorCode::NotPermitted.into(),
                    message: "Too many conversations.".into(),
                    ..Default::default()
                })),
            })),
            space: 0,
        };
        e.receive(&refusal.encode_to_vec(), T0).unwrap();
        assert_eq!(
            e.take().1,
            vec![Event::SpaceRefused {
                message: "Too many conversations.".into()
            }]
        );
    }

    fn voice_frame(
        event: Option<pb::VoiceChanged>,
        answer: Option<(u64, Vec<pb::VoiceChanged>)>,
    ) -> Vec<u8> {
        let frame = match (event, answer) {
            (Some(v), _) => Frame::Event(pb::Event {
                event: Some(pb::event::Event::VoiceChanged(v)),
            }),
            (None, Some((request_id, rooms))) => Frame::Response(pb::Response {
                request_id,
                result: Some(Reply::Voice(pb::Voice { rooms })),
            }),
            _ => unreachable!(),
        };
        pb::ServerFrame {
            frame: Some(frame),
            space: 0,
        }
        .encode_to_vec()
    }

    fn in_call(channel: Id, who: &[&SigningKey]) -> pb::VoiceChanged {
        pb::VoiceChanged {
            channel,
            participants: who
                .iter()
                .map(|k| pb::VoiceParticipant {
                    identity: k.public().as_bytes().to_vec(),
                    device: k.public().as_bytes().to_vec(),
                })
                .collect(),
        }
    }

    fn ask_voice(e: &mut Engine, request_id: u64) {
        e.requests.insert(
            request_id,
            (Pending::Voice, Request::GetVoice(pb::GetVoice {})),
        );
    }

    #[test]
    fn only_a_call_seen_starting_after_the_calls_were_listed_is_dated() {
        let mut e = engine();
        let bea = SigningKey::generate();
        let gil = SigningKey::generate();
        // Before the listing, an event can't tell a new call from one
        // under way.
        e.receive(&voice_frame(Some(in_call(1, &[&bea])), None), T0)
            .unwrap();
        ask_voice(&mut e, 7);
        e.receive(
            &voice_frame(None, Some((7, vec![in_call(1, &[&bea])]))),
            T0 + 1,
        )
        .unwrap();
        assert!(
            e.call_started().is_empty(),
            "a call found on connecting rang"
        );
        // A call beginning in another channel is dated; a second person
        // joining doesn't move its start.
        e.receive(&voice_frame(Some(in_call(2, &[&gil])), None), T0 + 5)
            .unwrap();
        e.receive(&voice_frame(Some(in_call(2, &[&gil, &bea])), None), T0 + 9)
            .unwrap();
        assert_eq!(e.call_started().get(&2), Some(&(T0 + 5)));
        assert_eq!(e.call_started().get(&1), None);
        // An ended call is forgotten, and the next one dated anew.
        e.receive(&voice_frame(Some(in_call(2, &[])), None), T0 + 20)
            .unwrap();
        assert_eq!(e.call_started().get(&2), None);
        e.receive(&voice_frame(Some(in_call(2, &[&bea])), None), T0 + 30)
            .unwrap();
        assert_eq!(e.call_started().get(&2), Some(&(T0 + 30)));
    }

    #[test]
    fn a_reconnect_keeps_the_start_of_a_call_still_going_and_dates_none_found() {
        let mut e = engine();
        let bea = SigningKey::generate();
        ask_voice(&mut e, 7);
        e.receive(&voice_frame(None, Some((7, vec![]))), T0)
            .unwrap();
        e.receive(&voice_frame(Some(in_call(1, &[&bea])), None), T0 + 5)
            .unwrap();
        e.receive(&voice_frame(Some(in_call(2, &[&bea])), None), T0 + 6)
            .unwrap();
        e.disconnected();
        // Events after reconnecting and before the listing date nothing.
        e.receive(&voice_frame(Some(in_call(3, &[&bea])), None), T0 + 8)
            .unwrap();
        ask_voice(&mut e, 8);
        e.receive(
            &voice_frame(
                None,
                Some((8, vec![in_call(1, &[&bea]), in_call(3, &[&bea])])),
            ),
            T0 + 9,
        )
        .unwrap();
        assert_eq!(
            e.call_started()
                .iter()
                .map(|(k, v)| (*k, *v))
                .collect::<Vec<_>>(),
            vec![(1, T0 + 5)],
        );
    }

    #[test]
    fn an_answer_to_a_call_that_was_left_is_ignored() {
        let mut e = engine();
        e.requests.insert(
            9,
            (
                Pending::Call(call::PendingCall::Keys { channel: 1 }),
                Request::SendCallKeys(pb::SendCallKeys::default()),
            ),
        );
        let frame = pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: 9,
                result: Some(Reply::CallKeysSent(pb::CallKeysSent::default())),
            })),
            space: 0,
        };
        e.receive(&frame.encode_to_vec(), T0).unwrap();
        assert!(e.take().1.is_empty());
    }

    #[test]
    fn an_inbox_change_is_passed_on() {
        let mut e = engine();
        let frame = pb::ServerFrame {
            frame: Some(Frame::Event(pb::Event {
                event: Some(pb::event::Event::InboxChanged(pb::InboxChanged {})),
            })),
            space: 0,
        };
        e.receive(&frame.encode_to_vec(), T0).unwrap();
        assert_eq!(e.take().1, vec![Event::InboxChanged]);
    }

    #[test]
    fn a_restored_conversations_engine_keeps_its_space() {
        let mut e = engine();
        e.space = 5;
        let restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
        assert_eq!(restored.space(), 5);
    }

    #[test]
    fn a_restore_uses_shared_group_names_from_where_reader_history_begins() {
        use crate::names_keys::{Read, channel};

        let mut r = Read::owned();
        let by = r.owner_key();
        r.e.switch_mode(true).unwrap();
        let early = r.log().head_sequence;
        let early_hash = r.log().head_hash;
        let early_names = r.e.assignment.names_at(early);
        r.write(&by, channel("second"), None);
        let late = r.log().head_sequence;
        let late_names = r.e.assignment.names_at(late);
        let (&slot, channels) = late_names.first_key_value().unwrap();
        assert_eq!(channels.len(), 2);
        let mut group = r.e.new_group(slot, 2, Head::of(r.log())).unwrap();
        for &channel in channels {
            group.carry(channel, 2, 2, Vec::new());
        }
        r.e.slots.entry(slot).or_default().group = Some(group);
        assert_eq!(r.e.replay_from(), late);

        r.e.restore_stays(&[pb::ChannelStay {
            channel: r.channel,
            stood: vec![pb::StoodUnder {
                epoch: 1,
                keys: vec![1; 32],
                head: early,
                head_hash: early_hash.to_vec(),
                ..Default::default()
            }],
            ..Default::default()
        }]);
        let bytes = r.e.snapshot();
        let mut state = pb::ClientState::decode(bytes.as_slice()).unwrap();
        assert_eq!(state.replay_from, early);
        assert_eq!(state.names_at, early);
        let restored = Engine::restore(&bytes, "chat.example").unwrap();
        assert_eq!(restored.group_names.pending(), None);
        assert_eq!(restored.assignment.names_at(late), late_names);
        assert!(restored.slots[&slot].group.is_some());

        // An earlier snapshot saved readers and group names at the newer head.
        state.replay_from = late;
        state.names_at = late;
        state.names = late_names
            .iter()
            .map(|(&group, channels)| pb::GroupNames {
                group,
                channels: channels.iter().copied().collect(),
            })
            .collect();
        let names = pb::Groups {
            groups: early_names
                .into_iter()
                .map(|(group, channels)| pb::GroupChannels {
                    group,
                    channels: channels.into_iter().collect(),
                })
                .collect(),
        };
        let head = pb::Head {
            sequence: late,
            hash: r.log().head_hash.to_vec(),
            ..Default::default()
        };
        let entries = Reply::Entries(pb::Entries {
            head: Some(head.clone()),
            entries: state.log[early as usize + 1..].to_vec(),
        });
        let snapshot = state.encode_to_vec();
        for wrong_names in [true, false] {
            let mut restored = Engine::restore(&snapshot, "chat.example").unwrap();
            assert_eq!(restored.group_names.pending(), Some(early));
            // What this device would call the groups meanwhile isn't saved.
            let saved = pb::ClientState::decode(restored.snapshot().as_slice()).unwrap();
            assert!(saved.names.is_empty() && saved.names_at == 0);
            let challenge = pb::ServerFrame {
                space: 0,
                frame: Some(Frame::Challenge(pb::Challenge {
                    server_name: "chat.example".into(),
                    ..Default::default()
                })),
            };
            let now = r.e.now_ms;
            restored.receive(&challenge.encode_to_vec(), now).unwrap();
            let auth = asked(&restored.take().0)
                .into_iter()
                .find(|(_, request)| matches!(request, Request::Auth(_)))
                .unwrap()
                .0;
            let ready = Reply::Ready(pb::Ready {
                head: Some(head.clone()),
                member: true,
                shared_groups: true,
                ..Default::default()
            });
            restored.receive(&answered(auth, ready), now).unwrap();
            let requests = asked(&restored.take().0);
            let naming = requests
                .iter()
                .find(|(_, request)| matches!(request, Request::GetGroups(_)))
                .unwrap();
            assert!(matches!(naming.1, Request::GetGroups(pb::GetGroups { at }) if at == early));
            let fetch = requests
                .iter()
                .find(|(_, request)| is_fetch(request))
                .unwrap()
                .0;
            restored
                .receive(&answered(fetch, entries.clone()), now)
                .unwrap();
            assert_eq!(restored.log_head(), early);

            let supplied = if wrong_names {
                pb::Groups::default()
            } else {
                names.clone()
            };
            restored
                .receive(&answered(naming.0, Reply::Groups(supplied)), now)
                .unwrap();
            if wrong_names {
                assert_eq!(restored.group_names.pending(), Some(early));
                assert_eq!(restored.log_head(), early);
                let (frames, events) = restored.take();
                assert!(asked(&frames).iter().all(|(_, request)| !is_fetch(request)));
                assert!(events.iter().any(|event| matches!(
                    event, Event::Failed { message, .. } if message.contains("groups wrongly")
                )));
                continue;
            }
            let resumed = asks(&mut restored, is_fetch);
            restored
                .receive(&answered(resumed, entries.clone()), restored.now_ms)
                .unwrap();
            assert_eq!(restored.group_names.pending(), None);
            assert_eq!(restored.log_head(), late);
            assert_eq!(restored.assignment.names_at(late), late_names);
            assert!(restored.readers_at(r.channel, early).is_some());
            assert!(restored.slots[&slot].group.is_some());
        }
    }

    #[test]
    fn a_zero_replay_limit_can_keep_names_from_when_the_device_was_first_listed() {
        let mut r = crate::names_keys::Read::joined();
        r.e.switch_mode(true).unwrap();
        let bytes = r.e.snapshot();
        let state = pb::ClientState::decode(bytes.as_slice()).unwrap();
        assert_eq!(state.replay_from, 0);
        assert!(state.names_at > 0);
        assert!(!state.names.is_empty());

        let restored = Engine::restore(&bytes, "chat.example").unwrap();
        assert_eq!(restored.group_names.pending(), None);
        assert_eq!(restored.log_head(), r.e.log_head());
        assert_eq!(
            restored.assignment.names_at(state.names_at),
            r.e.assignment.names_at(state.names_at)
        );
    }

    #[test]
    fn keys_a_state_saved_before_vouchers_were_recorded_holds_come_back_unchecked() {
        let mut e = engine();
        e.inherit_keys(BTreeMap::from([(3, vec![HeldKey::confirmed(4, [7; 32])])]));
        // As an earlier version saved it: no keys_checked.
        let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
        for g in &mut state.groups {
            g.keys_checked = false;
        }
        let restored = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        assert_eq!(
            restored.epoch_keys(),
            BTreeMap::from([(3, vec![HeldKey::unchecked(4, [7; 32])])])
        );
    }

    #[test]
    fn an_unchecked_key_stays_where_an_earlier_version_reads_it() {
        let mut e = engine();
        e.inherit_keys(BTreeMap::from([(3, vec![HeldKey::confirmed(4, [7; 32])])]));
        // Saved by an earlier version, which reads only epoch_keys.
        let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
        for g in &mut state.groups {
            g.keys_checked = false;
        }
        let restored = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        let state = pb::ClientState::decode(restored.snapshot().as_slice()).unwrap();
        let g = state.groups.iter().find(|g| g.channel == 3).unwrap();
        let epochs: Vec<u64> = g.epoch_keys.iter().map(|k| k.epoch).collect();
        assert_eq!(epochs, [4]);
        // Read back as itself, not as a confirmed key beside it.
        let again = Engine::restore(&restored.snapshot(), "chat.example").unwrap();
        assert_eq!(
            again.epoch_keys(),
            BTreeMap::from([(3, vec![HeldKey::unchecked(4, [7; 32])])])
        );
    }

    #[test]
    fn a_key_one_member_vouched_for_stays_where_an_earlier_version_reads_it() {
        // A key carried over from 0.4.0 that one member's message opened
        // is vouched for, not confirmed: going back to 0.4.0 must still
        // find it, or that epoch's history no longer opens there.
        let mut e = engine();
        let vouched = HeldKey {
            epoch: 5,
            key: [7; 32],
            vouched_by: vec![SigningKey::generate().public()],
            unchecked: false,
        };
        e.inherit_keys(BTreeMap::from([(
            3,
            vec![
                HeldKey::confirmed(4, [6; 32]),
                vouched.clone(),
                HeldKey::confirmed(6, [8; 32]),
            ],
        )]));
        let state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
        let g = state.groups.iter().find(|g| g.channel == 3).unwrap();
        let epochs: Vec<u64> = g.epoch_keys.iter().map(|k| k.epoch).collect();
        assert_eq!(epochs, [4, 5, 6]);
        let restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
        assert!(restored.epoch_keys()[&3].contains(&vouched));
    }

    #[test]
    fn inherited_keys_of_a_channel_with_no_group_survive_a_restore_as_vouched_for() {
        let mut e = engine();
        let keys = vec![
            HeldKey::confirmed(4, [7; 32]),
            HeldKey {
                epoch: 5,
                key: [8; 32],
                vouched_by: vec![SigningKey::generate().public()],
                unchecked: false,
            },
            HeldKey::unchecked(6, [9; 32]),
        ];
        e.inherit_keys(BTreeMap::from([(3, keys.clone())]));
        let restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
        assert_eq!(restored.epoch_keys(), BTreeMap::from([(3, keys)]));
    }

    #[test]
    fn queued_texts_keep_their_send_ids_across_a_restore() {
        let mut e = engine();
        let texts = [Queued::text("first"), Queued::text("second")];
        assert_ne!(texts[0].send_id, texts[1].send_id);
        e.channels
            .entry(1)
            .or_default()
            .outbox
            .extend(texts.iter().cloned().map(Outgoing::Text));
        let restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
        let kept: Vec<(String, [u8; 16])> = restored.channels[&1]
            .outbox
            .iter()
            .map(|o| match o {
                Outgoing::Text(t) => (t.body().to_owned(), t.send_id),
                Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => {
                    panic!("a control message was kept")
                }
            })
            .collect();
        assert_eq!(
            kept,
            texts.map(|t| (t.body().to_owned(), t.send_id)).to_vec()
        );
    }

    #[test]
    fn a_text_not_sent_is_given_back_whole_by_the_reference_it_was_queued_under() {
        let mut e = engine();
        let post = pb::Content {
            kind: Some(pb::content::Kind::Text(pb::Text {
                body: "words".into(),
                title: "Title".into(),
                ..Default::default()
            })),
        };
        let given_up = |e: &mut Engine| {
            let mut found = e.take().1.into_iter().filter_map(|ev| match ev {
                Event::Failed { unsent, .. } => unsent,
                _ => None,
            });
            found
                .next()
                .map(|u| (u.reference, u.text.title, u.text.body))
        };
        let whole = |reference| Some((reference, "Title".to_owned(), "words".to_owned()));
        // Refused at once: no such channel, and no forum.
        let reference = e.send_content(1, post.clone(), None, T0);
        assert_eq!(given_up(&mut e), whole(reference));
        // Queued, then kept through a restart, then given up.
        let mut queued = Queued::placed(post, None);
        queued.queued_at = 7;
        let reference = e.reference_of(&queued);
        let ch = e.channels.entry(1).or_default();
        ch.outbox.push_back(Outgoing::Text(queued));
        let mut restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
        let listed = restored.queued();
        assert_eq!(
            listed
                .iter()
                .map(|u| (u.channel, u.reference, u.queued_at))
                .collect::<Vec<_>>(),
            [(1, reference, 7)]
        );
        restored.stop_sending();
        assert_eq!(given_up(&mut restored), whole(reference));
        assert!(restored.queued().is_empty());
    }

    #[test]
    fn a_text_removed_elsewhere_leaves_the_queue_alone_and_for_good() {
        let mut e = engine();
        let reaction = pb::Content {
            kind: Some(pb::content::Kind::Reaction(pb::Reaction {
                emoji: "x".into(),
                ..Default::default()
            })),
        };
        let texts = [Queued::text("removed"), Queued::placed(reaction, None)];
        let [removed, kept] = [texts[0].send_id, texts[1].send_id];
        let outbox = &mut e.channels.entry(1).or_default().outbox;
        outbox.extend(texts.map(Outgoing::Text));
        let saved = e.snapshot();
        let waiting = |e: &Engine| -> Vec<[u8; 16]> {
            let texts = e.channels[&1].outbox.iter().filter_map(|o| match o {
                Outgoing::Text(t) => Some(t.send_id),
                _ => None,
            });
            texts.collect()
        };
        let done = e.forget_queued(&removed).unwrap();
        assert_eq!(waiting(&e), [kept]);
        assert!(e.forget_queued(&removed).is_none());
        // Kept beside the state saved before, it says the same there.
        let mut restored = Engine::restore(&saved, "chat.example").unwrap();
        assert_eq!(waiting(&restored), [removed, kept]);
        restored.queue_again(&done).unwrap();
        assert_eq!(waiting(&restored), [kept]);
    }

    #[test]
    fn what_another_engine_left_to_send_is_taken_over_once_and_kept() {
        let mut e = engine();
        let mut left = Queued::text("left");
        left.tried = true;
        // Its file was uploaded before the other ended.
        let Some(pb::content::Kind::Text(text)) = &mut left.content.kind else {
            panic!("no text");
        };
        text.attachments.push(pb::Attachment {
            blob: vec![1; 16],
            name: "a.txt".into(),
            ..Default::default()
        });
        let content = left.content.clone();
        let id = left.send_id;
        let since = pb::QueuedSince {
            channel: 1,
            text: Some(left.saved()),
            done: false,
        }
        .encode_to_vec();
        assert!(e.take_over(&since, T0).unwrap());
        assert!(e.take_over(&since, T0).unwrap());
        let waiting: Vec<[u8; 16]> = e.queued().iter().map(|u| u.send_id).collect();
        assert_eq!(waiting, [id]);
        assert!(matches!(e.channels[&1].outbox.front(),
            Some(Outgoing::Text(t)) if t.content == content));
        // The app keeps it as this engine's from now on.
        let kept = e.take_queued();
        assert_eq!(kept.len(), 1);
        let kept = pb::QueuedSince::decode(kept[0].as_slice()).unwrap();
        assert!(!kept.done && kept.text.unwrap().tried);
        let done = no_longer_queued(1, &[7; 16]).encode_to_vec();
        assert!(!e.take_over(&done, T0).unwrap());
        assert!(e.take_over(b"\xff", T0).is_err());
    }

    #[test]
    fn the_log_says_after_a_restart_which_messages_moderators_deleted() {
        let mut r = crate::names_keys::Read::owned();
        let (channel, by) = (r.channel, r.owner_key());
        assert_eq!(r.e.deleted_by_log(), []);
        let gone = pb::DeleteMessage {
            channel,
            message_id: 7u64.to_be_bytes().to_vec(),
        };
        r.write(&by, Change::DeleteMessage(gone), None);
        let kept = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        assert_eq!(kept.deleted_by_log(), [(channel, 7)]);
    }

    #[test]
    fn a_text_taken_over_that_had_arrived_before_is_said_to_be_stored() {
        let mut r = crate::names_keys::Read::owned();
        let (channel, now) = (r.channel, r.e.now_ms);
        let mut left = Queued::text("left");
        left.tried = true;
        let reference = r.e.reference_of(&left);
        let since = pb::QueuedSince {
            channel,
            text: Some(left.saved()),
            done: false,
        };
        // The other engine sent it, and this one was given it.
        r.e.channels.entry(channel).or_default().seen.insert(5);
        assert!(r.e.take_over(&since.encode_to_vec(), now).unwrap());
        assert!(r.send_queued(r.log().head_sequence).is_some());
        r.accept(5, now / 1_000);
        let events = r.e.take().1;
        assert!(events.iter().any(|e| matches!(e,
            Event::Stored { channel: c, reference: r } if (*c, *r) == (channel, reference))));
        assert!(!events.iter().any(|e| matches!(e, Event::Message(_))));
        assert!(r.e.queued().is_empty());
    }

    #[test]
    fn a_message_sent_again_while_its_first_try_is_still_queued_goes_once() {
        let mut e = engine();
        e.channels
            .entry(1)
            .or_default()
            .outbox
            .push_back(Outgoing::Text(Queued::text("once")));
        let first = e.queued().remove(0);
        let content = pb::Content {
            kind: Some(pb::content::Kind::Text(first.text.clone())),
        };
        let again = e.send_again(1, content, None, first.send_id, T0);
        assert_eq!(again, first.reference);
        assert_eq!(e.queued().len(), 1);
        assert!(e.take().1.is_empty());
    }

    #[test]
    fn a_queued_reaction_stays_one_across_a_restore_and_an_older_saved_text_keeps_its_files() {
        let reaction = pb::Content {
            kind: Some(pb::content::Kind::Reaction(pb::Reaction {
                target: 4,
                emoji: "👍".into(),
                ..Default::default()
            })),
        };
        let mut e = engine();
        let in_thread = ThreadRef {
            id: 3,
            hash: [2; 32],
        };
        let queued = Queued::placed(reaction.clone(), Some(in_thread));
        e.channels
            .entry(1)
            .or_default()
            .outbox
            .push_back(Outgoing::Text(queued.clone()));
        let restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
        match restored.channels[&1].outbox.front() {
            Some(Outgoing::Text(t)) => {
                assert_eq!(t.content, reaction);
                assert_eq!(t.send_id, queued.send_id);
                assert_eq!(t.thread(), Some(in_thread));
            }
            _ => panic!("the reaction wasn't kept"),
        }
    }

    #[test]
    fn a_side_its_server_says_won_is_given_way_to_only_where_a_failover_wins_against_this_log() {
        let mut e = engine();
        let me = &SigningKey::from_seed(&e.keys.identity.to_seed());
        let at = 1_700_000_000;
        let found = sign_entry(
            me,
            0,
            None,
            at,
            Change::Found(pb::Found {
                names_key_id: Default::default(),
                sealed_name: Default::default(),
                name: "Chat".into(),
                owner_document: Some(e.keys.document.clone()),
                kind: pb::SpaceKind::Group.into(),
            }),
        );
        let channel = |at, name: &str| {
            sign_entry(
                me,
                1,
                Some(entry_hash(&found)),
                at,
                Change::CreateChannel(pb::CreateChannel {
                    kind: pb::ChannelKind::Text.into(),
                    name: name.into(),
                    ..Default::default()
                }),
            )
        };
        // Two entries a member signed at one sequence: no failover
        // explains the split, so the entry this log accepted stays.
        let (accepted, other) = (channel(at + 1, "accepted"), channel(at + 2, "other"));
        let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
        state.log = vec![found.clone(), accepted.clone()];
        state.space = 3;
        e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        e.take();
        let superseded = |entries: Vec<Signed>| {
            pb::ServerFrame {
                frame: Some(Frame::Event(pb::Event {
                    event: Some(pb::event::Event::Superseded(pb::Superseded {
                        domain: "elsewhere.example".into(),
                        space: 7,
                        entries,
                        messages_after: 0,
                        refused: None,
                    })),
                })),
                space: 3,
            }
            .encode_to_vec()
        };
        e.receive(&superseded(vec![other.clone()]), T0).unwrap();
        // A side starting past this log's head waits for the log to
        // reach it.
        let past = sign_entry(
            me,
            5,
            Some([1; 32]),
            at + 3,
            Change::CreateChannel(Default::default()),
        );
        e.receive(&superseded(vec![past]), T0).unwrap();
        assert!(
            !e.take()
                .1
                .iter()
                .any(|ev| matches!(ev, Event::Superseded { .. }))
        );
        assert_eq!((e.server_name.as_str(), e.space), ("chat.example", 3));
        assert_eq!(e.log, vec![found, accepted]);
        assert!(e.lost_branch.is_empty());
    }

    fn given_back(events: Vec<Event>) -> Vec<String> {
        let unsent = events.into_iter().filter_map(|event| match event {
            Event::Failed { unsent, .. } => unsent.map(|u| u.text.body),
            _ => None,
        });
        unsent.collect()
    }

    #[test]
    fn a_split_won_by_a_failover_rebuilds_the_log_and_sends_again_only_texts_it_dropped() {
        let mut e = engine();
        let me = &e.keys.identity;
        let at = 1_700_000_000;
        let found = sign_entry(
            me,
            0,
            None,
            at,
            Change::Found(pb::Found {
                names_key_id: Default::default(),
                sealed_name: Default::default(),
                name: "Chat".into(),
                owner_document: Some(e.keys.document.clone()),
                kind: pb::SpaceKind::Group.into(),
            }),
        );
        let (at_fork, _) = Community::found(&found).unwrap();
        let channel = Change::CreateChannel(pb::CreateChannel {
            kind: pb::ChannelKind::Text.into(),
            name: "chat".into(),
            ..Default::default()
        });
        let lost = sign_entry(me, 1, Some(entry_hash(&found)), at + 1, channel);
        let report = moose_core::community::sign_reachability(
            me,
            &at_fork,
            &moose_core::address::Host::parse("chat.example").unwrap(),
            at - moose_core::community::FAILOVER_AFTER_SECONDS,
            at + 1,
        );
        let moved = sign_entry(
            me,
            1,
            Some(entry_hash(&found)),
            at + 1,
            Change::HubMove(pb::HubMove {
                space: 7,
                to_domain: "b.example".into(),
                reason: pb::MoveReason::Failover as i32,
                base_sequence: 0,
                reachability: vec![report],
            }),
        );
        let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
        state.log = vec![found.clone(), lost.clone()];
        state.space = 3;
        e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        // Texts the losing copy took, before and after the failover's
        // replica last copied its messages (id 7).
        for (id, body) in [(6, "copied"), (8, "dropped"), (9, "")] {
            e.sent.push_back(SentText {
                hub: "chat.example".into(),
                space: 3,
                since: 0,
                id,
                channel: 1,
                text: Queued::text(body),
                taken_at: 0,
                earlier: Vec::new(),
                unread: false,
            });
        }
        e.take();

        // The side names the hub its server gives; the app follows the
        // one the rebuilt log names.
        let event = pb::ServerFrame {
            frame: Some(Frame::Event(pb::Event {
                event: Some(pb::event::Event::Superseded(pb::Superseded {
                    domain: "elsewhere.example".into(),
                    space: 9,
                    entries: vec![moved.clone()],
                    messages_after: 7,
                    refused: None,
                })),
            })),
            space: 3,
        };
        e.receive(&event.encode_to_vec(), T0).unwrap();
        assert!(e.take().1.contains(&Event::Superseded {
            domain: "b.example".into(),
            space: 7
        }));
        assert_eq!((e.server_name.as_str(), e.space), ("b.example", 7));
        assert_eq!(e.log, vec![found, moved]);
        assert_eq!(e.lost_branch, vec![lost]);
        // The channel went with the log, so the person gets the text back.
        (e.signed_in, e.member, e.fetching_entries) = (true, true, false);
        e.settling_starts();
        // Nothing can be looked up there, so both.
        assert_eq!(given_back(e.take().1), ["copied", "dropped"]);
        assert!(e.sent.is_empty());
    }

    #[test]
    fn a_failover_the_old_hub_refused_is_undone_only_by_the_failovers_own_server() {
        let base = engine();
        let me = &base.keys.identity;
        let at = 1_700_000_000;
        let found = sign_entry(
            me,
            0,
            None,
            at,
            Change::Found(pb::Found {
                names_key_id: Default::default(),
                sealed_name: Default::default(),
                name: "Chat".into(),
                owner_document: Some(base.keys.document.clone()),
                kind: pb::SpaceKind::Group.into(),
            }),
        );
        let (at_fork, _) = Community::found(&found).unwrap();
        let failover = |signed_at: u64| {
            let report = moose_core::community::sign_reachability(
                me,
                &at_fork,
                &moose_core::address::Host::parse("a.example").unwrap(),
                at - moose_core::community::FAILOVER_AFTER_SECONDS,
                signed_at,
            );
            sign_entry(
                me,
                1,
                Some(entry_hash(&found)),
                signed_at,
                Change::HubMove(pb::HubMove {
                    space: 7,
                    to_domain: "b.example".into(),
                    reason: pb::MoveReason::Failover as i32,
                    base_sequence: 0,
                    reachability: vec![report],
                }),
            )
        };
        let moved = failover(at + 1);
        // The conversation moved on from b.example to d.example's space 9.
        let moved_on = sign_entry(
            me,
            2,
            Some(entry_hash(&moved)),
            at + 2,
            Change::HubMove(pb::HubMove {
                space: 9,
                to_domain: "d.example".into(),
                reason: pb::MoveReason::Manual as i32,
                base_sequence: 1,
                reachability: vec![],
            }),
        );
        // This log follows `log`'s hub, `hub` as `space`.
        let following = |log: &[Signed], hub: &str, space: u64| {
            let mut state = pb::ClientState::decode(base.snapshot().as_slice()).unwrap();
            state.log = log.to_vec();
            state.space = space;
            let mut e = Engine::restore(&state.encode_to_vec(), hub).unwrap();
            e.sent.push_back(SentText {
                hub: hub.into(),
                space,
                since: log.len() as u64 - 1,
                id: 8,
                channel: 1,
                text: Queued::text("written at b"),
                taken_at: 0,
                earlier: Vec::new(),
                unread: false,
            });
            e.take();
            e
        };
        let told = |refused: &Signed, space: u64| {
            pb::ServerFrame {
                frame: Some(Frame::Event(pb::Event {
                    event: Some(pb::event::Event::Superseded(pb::Superseded {
                        domain: "a.example".into(),
                        space: 3,
                        entries: vec![],
                        messages_after: 7,
                        refused: Some(refused.clone()),
                    })),
                })),
                space,
            }
            .encode_to_vec()
        };
        let unchanged = |e: &mut Engine, log: &[Signed], hub: &str, space: u64| {
            assert!(
                !e.take()
                    .1
                    .iter()
                    .any(|ev| matches!(ev, Event::Superseded { .. }))
            );
            assert_eq!((e.server_name.as_str(), e.space), (hub, space));
            assert_eq!(e.log, log);
        };

        // The hub the conversation moved on to can't undo the failover
        // before it, nor can b.example undo another failover to it, one
        // this log doesn't hold.
        let log = [found.clone(), moved.clone(), moved_on];
        let mut e = following(&log, "d.example", 9);
        e.receive(&told(&moved, 9), T0).unwrap();
        unchanged(&mut e, &log, "d.example", 9);
        let log = [found.clone(), moved.clone()];
        let mut e = following(&log, "b.example", 7);
        e.receive(&told(&failover(at + 2), 7), T0).unwrap();
        unchanged(&mut e, &log, "b.example", 7);

        // b.example undoes its own: the log goes back to the split, the app
        // follows the hub the failover left, and sends again what it wrote
        // at b. What it heard deleted there doesn't count at the hub, whose
        // own messages have the same numbers.
        let ch = e.channels.entry(1).or_default();
        (ch.heard_deletions, ch.deletions_from) = (Some(9_000), 8_000);
        let ch = e.channels.entry(2).or_default();
        (ch.heard_deletions, ch.deletions_from) = (Some(5), 3);
        e.receive(&told(&moved, 7), T0).unwrap();
        let heard = [1, 2].map(|c| {
            (
                e.channels[&c].heard_deletions,
                e.channels[&c].deletions_from,
            )
        });
        assert_eq!(heard, [(Some(0), 0); 2]);
        assert!(e.take().1.contains(&Event::Superseded {
            domain: "a.example".into(),
            space: 3
        }));
        assert_eq!((e.server_name.as_str(), e.space), ("a.example", 3));
        assert_eq!(e.log, vec![found.clone()]);
        assert!(e.lost_branch.is_empty());
        // The channel went with the log, so the person gets the text back.
        (e.signed_in, e.member, e.fetching_entries) = (true, true, false);
        e.settling_starts();
        assert_eq!(given_back(e.take().1), ["written at b"]);
    }

    #[test]
    fn the_lost_side_a_hub_offers_is_carried_from_where_the_log_carried_it_to() {
        let e = engine();
        let me = &SigningKey::from_seed(&e.keys.identity.to_seed());
        let at = T0 / 1000;
        let found = sign_entry(
            me,
            0,
            None,
            at,
            Change::Found(pb::Found {
                names_key_id: Default::default(),
                sealed_name: Default::default(),
                name: "Chat".into(),
                owner_document: Some(e.keys.document.clone()),
                kind: pb::SpaceKind::Group.into(),
            }),
        );
        let (at_fork, _) = Community::found(&found).unwrap();
        let channel = |sequence, previous: &Signed, name: &str| {
            sign_entry(
                me,
                sequence,
                Some(entry_hash(previous)),
                at,
                Change::CreateChannel(pb::CreateChannel {
                    kind: pb::ChannelKind::Text.into(),
                    name: name.into(),
                    ..Default::default()
                }),
            )
        };
        let first = channel(1, &found, "first");
        let second = channel(2, &first, "second");
        let report = moose_core::community::sign_reachability(
            me,
            &at_fork,
            &moose_core::address::Host::parse("chat.example").unwrap(),
            at - moose_core::community::FAILOVER_AFTER_SECONDS,
            at,
        );
        let moved = sign_entry(
            me,
            1,
            Some(entry_hash(&found)),
            at,
            Change::HubMove(pb::HubMove {
                space: 7,
                to_domain: "b.example".into(),
                reason: pb::MoveReason::Failover as i32,
                base_sequence: 0,
                reachability: vec![report],
            }),
        );
        let carried = sign_entry(
            me,
            2,
            Some(entry_hash(&moved)),
            at,
            Change::LostBranch(pb::LostBranch {
                entries: vec![first.clone()],
            }),
        );
        let offered = pb::ServerFrame {
            frame: Some(Frame::Event(pb::Event {
                event: Some(pb::event::Event::LostBranch(pb::LostBranch {
                    entries: vec![first.clone(), second.clone()],
                })),
            })),
            space: 7,
        }
        .encode_to_vec();
        let saved = e.snapshot();
        let submitted = |log: Vec<Signed>| {
            let mut state = pb::ClientState::decode(saved.as_slice()).unwrap();
            state.log = log;
            state.space = 7;
            let mut e = Engine::restore(&state.encode_to_vec(), "b.example").unwrap();
            e.take();
            e.receive(&offered, T0).unwrap();
            e.take()
                .0
                .iter()
                .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
                .find_map(|f| match f.request {
                    Some(Request::SubmitEntry(s)) => decode_entry(&s.entry.unwrap())?.change,
                    _ => None,
                })
        };
        // Nothing carried yet: all of it, at once.
        assert_eq!(
            submitted(vec![found.clone(), moved.clone()]),
            Some(Change::LostBranch(pb::LostBranch {
                entries: vec![first, second.clone()]
            }))
        );
        // Another device carried the first entry: the rest.
        assert_eq!(
            submitted(vec![found, moved, carried]),
            Some(Change::LostBranch(pb::LostBranch {
                entries: vec![second]
            }))
        );
    }

    #[test]
    fn a_failover_goes_to_the_replica_read_once_the_hub_was_out_of_reach_for_15_minutes() {
        let mut e = engine();
        let found = sign_entry(
            &e.keys.identity,
            0,
            None,
            T0 / 1000,
            Change::Found(pb::Found {
                names_key_id: Default::default(),
                sealed_name: Default::default(),
                name: "Chat".into(),
                owner_document: Some(e.keys.document.clone()),
                kind: pb::SpaceKind::Group.into(),
            }),
        );
        let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
        state.log = vec![found];
        state.space = 3;
        e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        e.member = true;
        let now = T0 + 1000;
        let since = now - moose_core::community::FAILOVER_AFTER_SECONDS * 1000;
        // Not while reaching the hub.
        assert!(!e.fail_over(since, now));
        e.read_at("home.example", 9).unwrap();
        e.take();
        // Nor before it signed in there.
        assert!(!e.fail_over(since, now));
        e.signed_in = true;
        assert!(!e.fail_over(since + 1000, now));
        assert!(e.fail_over(since, now));
        // Other members' reports are gathered at the replica's server
        // first: one for another conversation is left out.
        let (frames, _) = e.take();
        let gather = frames
            .iter()
            .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
            .find(|f| matches!(f.request, Some(Request::GatherReports(_))))
            .expect("reports are gathered first");
        assert_eq!(gather.space, 9);
        let elsewhere = {
            let other = sign_entry(
                &e.keys.identity,
                0,
                None,
                T0 / 1000 + 1,
                Change::Found(pb::Found {
                    name: "Another".into(),
                    owner_document: Some(e.keys.document.clone()),
                    kind: pb::SpaceKind::Group.into(),
                    names_key_id: Default::default(),
                    sealed_name: Default::default(),
                }),
            );
            moose_core::community::sign_reachability(
                &e.keys.identity,
                &Community::found(&other).unwrap().0,
                &moose_core::address::Host::parse("chat.example").unwrap(),
                since / 1000,
                now / 1000,
            )
        };
        e.receive(
            &pb::ServerFrame {
                frame: Some(Frame::Response(pb::Response {
                    request_id: gather.request_id,
                    result: Some(Reply::GatheredReports(pb::GatheredReports {
                        reports: vec![elsewhere],
                    })),
                })),
                space: 9,
            }
            .encode_to_vec(),
            now,
        )
        .unwrap();
        copy_ends(&mut e, None, now);
        let (frames, _) = e.take();
        let mut asked = 0;
        let submitted = frames
            .iter()
            .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
            .find_map(|f| match f.request {
                Some(Request::SubmitEntry(s)) => {
                    asked = f.request_id;
                    Some((f.space, s.entry.unwrap()))
                }
                _ => None,
            })
            .expect("the failover is sent to the replica");
        assert_eq!(submitted.0, 9);
        match decode_entry(&submitted.1).and_then(|d| d.change) {
            Some(Change::HubMove(m)) => assert_eq!(m.reachability.len(), 1),
            other => panic!("not a move: {other:?}"),
        }
        let mut c = e.community.clone().unwrap();
        c.apply(&submitted.1).unwrap();
        assert_eq!(
            c.hub,
            Some(moose_core::community::Hub {
                domain: moose_core::address::Host::parse("home.example").unwrap(),
                space: 9,
            })
        );
        // The replica's server lost the hub a little later than this device.
        let refusal = pb::Error {
            code: ErrorCode::NotPermitted as i32,
            ..Default::default()
        };
        answer_at_9(&mut e, asked, Reply::Error(refusal), now);
        let gathers = |e: &mut Engine, at: u64| {
            e.tick(at);
            let frames = e.take().0.into_iter();
            let asked = frames.map(|f| pb::ClientFrame::decode(f.as_slice()).unwrap().request);
            asked
                .filter(|r| matches!(r, Some(Request::GatherReports(_))))
                .count()
        };
        assert_eq!(gathers(&mut e, now + 59_000), 0);
        assert_eq!(gathers(&mut e, now + 60_000), 1);
    }

    /// Answers, as space 9, where the copy's log ends: at entry `at` of
    /// this one, else at its last.
    pub(crate) fn copy_ends(e: &mut Engine, at: Option<usize>, now: u64) {
        let (frames, _) = e.take();
        let asked = frames
            .iter()
            .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
            .find(|f| matches!(f.request, Some(Request::GetHead(_))))
            .expect("it asks where the copy ends");
        let at = at.unwrap_or(e.log.len() - 1);
        let head = pb::Head {
            root_hash: e.community.as_ref().unwrap().root_hash.to_vec(),
            sequence: at as u64,
            hash: entry_hash(&e.log[at]).to_vec(),
            ..Default::default()
        };
        answer_at_9(e, asked.request_id, Reply::Head(head), now);
    }

    pub(crate) fn answer_at_9(e: &mut Engine, request_id: u64, reply: Reply, now: u64) {
        let frame = pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id,
                result: Some(reply),
            })),
            space: 9,
        };
        e.receive(&frame.encode_to_vec(), now).unwrap();
    }

    #[test]
    fn a_failover_keeps_the_gathered_reports_it_can_carry_past_one_out_of_date() {
        let mut e = engine();
        let (bob, carol) = (engine().keys, engine().keys);
        let t = T0 / 1000;
        let mut log = vec![sign_entry(
            &e.keys.identity,
            0,
            None,
            t,
            Change::Found(pb::Found {
                name: "Chat".into(),
                owner_document: Some(e.keys.document.clone()),
                names_key_id: Default::default(),
                sealed_name: Default::default(),
                kind: pb::SpaceKind::Group.into(),
            }),
        )];
        for keys in [&bob, &carol] {
            let code = keys.identity.public().as_bytes().to_vec();
            for (by, change) in [
                (
                    &e.keys.identity,
                    Change::CreateInvite(pb::CreateInvite {
                        code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
                        ..Default::default()
                    }),
                ),
                (
                    &keys.identity,
                    Change::Join(pb::Join {
                        invite_code: code.clone(),
                        identity_document: Some(keys.document.clone()),
                        ..Default::default()
                    }),
                ),
            ] {
                let previous = entry_hash(log.last().unwrap());
                log.push(sign_entry(by, log.len() as u64, Some(previous), t, change));
            }
        }
        let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
        state.log = log;
        state.space = 3;
        e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        e.member = true;
        let now = T0 + 10_000;
        let since = now - moose_core::community::FAILOVER_AFTER_SECONDS * 1000;
        e.read_at("home.example", 9).unwrap();
        e.take();
        e.signed_in = true;
        assert!(e.fail_over(since, now));
        let (frames, _) = e.take();
        let gather = frames
            .iter()
            .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
            .find(|f| matches!(f.request, Some(Request::GatherReports(_))))
            .expect("reports are gathered first");
        let c = e.community.clone().unwrap();
        let hub = moose_core::address::Host::parse("chat.example").unwrap();
        let report = |keys: &Keys, at: u64| {
            moose_core::community::sign_reachability(
                &keys.identity,
                &c,
                &hub,
                at - moose_core::community::FAILOVER_AFTER_SECONDS,
                at,
            )
        };
        // Bob's report is fresh; Carol's, from over an hour ago, is one the
        // move refuses.
        let gathered = vec![report(&carol, now / 1000 - 3601), report(&bob, now / 1000)];
        e.receive(
            &pb::ServerFrame {
                frame: Some(Frame::Response(pb::Response {
                    request_id: gather.request_id,
                    result: Some(Reply::GatheredReports(pb::GatheredReports {
                        reports: gathered,
                    })),
                })),
                space: 9,
            }
            .encode_to_vec(),
            now,
        )
        .unwrap();
        copy_ends(&mut e, None, now);
        let (frames, _) = e.take();
        let entry = frames
            .iter()
            .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
            .find_map(|f| match f.request {
                Some(Request::SubmitEntry(s)) => s.entry,
                _ => None,
            })
            .expect("the failover is sent to the replica");
        let Some(Change::HubMove(m)) = decode_entry(&entry).and_then(|d| d.change) else {
            panic!("not a move");
        };
        let reporters: std::collections::BTreeSet<_> = m
            .reachability
            .iter()
            .map(|r| {
                moose_core::community::verify_reachability(&c, r)
                    .unwrap()
                    .member
            })
            .collect();
        // The core counts which members reported, in any order.
        assert_eq!(
            reporters,
            [e.keys.identity.public(), bob.identity.public()].into()
        );
        c.clone().apply(&entry).unwrap();
    }

    fn head_requests(engine: &mut Engine, n: usize) {
        for _ in 0..n {
            engine.request(Pending::Head, Request::GetHead(pb::GetHead::default()));
        }
    }

    pub(crate) const T0: u64 = 1_800_000_000_000;

    #[test]
    fn once_a_server_is_hiding_changes_queued_texts_fail_but_one_being_sent_is_left() {
        let mut e = engine();
        for (channel, texts) in [(1, ["sending", "queued"]), (2, ["first", "second"])] {
            e.channels.entry(channel).or_default().outbox.extend([
                Outgoing::Text(Queued::text(texts[0])),
                Outgoing::Control(pb::Content::default()),
                Outgoing::Text(Queued::text(texts[1])),
            ]);
        }
        // Channel 1's front text is with the server.
        e.request(
            Pending::Send {
                channel: 1,
                slot: 1,
                send_id: Vec::new(),
                hash: [0; 32],
                paid: Vec::new(),
                repeat: false,
                emptied: false,
                names_key: None,
            },
            Request::GetHead(pb::GetHead::default()),
        );
        e.stop_sending();
        let mut failed = BTreeMap::new();
        for ev in e.take().1 {
            if let Event::Failed {
                channel: Some(c), ..
            } = ev
            {
                *failed.entry(c).or_insert(0) += 1;
            }
        }
        assert_eq!(failed, BTreeMap::from([(1, 1), (2, 2)]));
        assert!(matches!(
            e.channels[&1].outbox.iter().collect::<Vec<_>>()[..],
            [Outgoing::Text(t)] if t.body() == "sending"
        ));
        assert!(e.channels[&2].outbox.is_empty());
    }

    #[test]
    fn an_edit_with_the_server_as_its_message_goes_says_nothing_should_it_go_again() {
        let edit = |target, body: &str| {
            Outgoing::Text(Queued::new(pb::Content {
                kind: Some(pb::content::Kind::Edit(pb::Edit {
                    target,
                    target_ref: vec![target as u8; 16],
                    body: body.into(),
                    ..Default::default()
                })),
            }))
        };
        let mut e = engine();
        e.channels.entry(1).or_default().outbox.extend([
            edit(4, "with the server"),
            edit(4, "queued"),
            edit(5, "of another"),
        ]);
        if let Some(Outgoing::Text(t)) = e.channels.get_mut(&1).unwrap().outbox.front_mut() {
            t.tried = true;
        }
        e.request(
            Pending::Send {
                channel: 1,
                slot: 1,
                send_id: Vec::new(),
                hash: [0; 32],
                paid: Vec::new(),
                repeat: false,
                emptied: false,
                names_key: None,
            },
            Request::GetHead(pb::GetHead::default()),
        );
        e.pump();
        // One the server has, to go again should a split drop it.
        let Outgoing::Text(text) = edit(4, "had") else {
            panic!("an edit is a text");
        };
        e.sent.push_back(SentText {
            hub: "chat.example".into(),
            space: 0,
            since: 0,
            id: 9,
            channel: 1,
            text,
            taken_at: 0,
            earlier: Vec::new(),
            unread: false,
        });
        // Another device's deletion; the server may keep the first edit.
        assert!(e.forget_sent(1, &[4; 16]));
        let left = |e: &Engine| -> Vec<String> {
            let queued = e.channels[&1].outbox.iter();
            queued
                .map(|o| match o {
                    Outgoing::Text(t) => t.said().to_owned(),
                    _ => panic!("no text"),
                })
                .collect()
        };
        assert_eq!(left(&e), ["", "of another"]);
        assert!(e.sent.is_empty());
        let restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
        assert_eq!(left(&restored), ["", "of another"]);
        // Nor does the same request go again, words and all, as the server
        // was only busy.
        let request_id = *e.requests.keys().next().expect("the send is in flight");
        let busy = pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id,
                result: Some(Reply::Error(pb::Error {
                    code: ErrorCode::RateLimited as i32,
                    ..Default::default()
                })),
            })),
            ..Default::default()
        };
        e.receive(&busy.encode_to_vec(), T0).unwrap();
        assert!(!e.with_server(1));
    }

    #[test]
    fn a_deletion_that_is_refused_gives_back_the_edit_it_kept_from_going() {
        let mut e = engine();
        let mut deletion = Queued::new(pb::Content::default());
        deletion.deletes = vec![(4, [4; 16])];
        let edit = pb::Edit {
            target: 4,
            target_ref: vec![4; 16],
            body: "words".into(),
            ..Default::default()
        };
        deletion.edit = Some(Box::new(edit.clone()));
        let deletion = Queued::restored(deletion.saved(), deletion.send_id);
        e.give_up_text(1, &deletion, "Not now.");
        let refused =
            |event: &Event| matches!(event, Event::EditRefused { edit: e, .. } if e.edit == edit);
        assert!(e.take().1.iter().any(refused));
    }

    #[test]
    fn a_refused_control_message_is_dropped_and_the_texts_behind_it_still_go() {
        let mut e = engine();
        e.channels.entry(1).or_default().outbox.extend([
            Outgoing::Control(pb::Content::default()),
            Outgoing::Text(Queued::text("text")),
        ]);
        e.request(
            Pending::Send {
                channel: 1,
                slot: 1,
                send_id: Vec::new(),
                hash: [0; 32],
                paid: Vec::new(),
                repeat: false,
                emptied: false,
                names_key: None,
            },
            Request::GetHead(pb::GetHead::default()),
        );
        e.pump();
        let request_id = *e.requests.keys().next().expect("the send is in flight");
        let refusal = pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id,
                result: Some(Reply::Error(pb::Error {
                    code: ErrorCode::NotPermitted.into(),
                    message: "refused".into(),
                    ..Default::default()
                })),
            })),
            space: 0,
        };
        e.receive(&refusal.encode_to_vec(), T0).unwrap();
        let left: Vec<&str> = e.channels[&1]
            .outbox
            .iter()
            .map(|o| match o {
                Outgoing::Text(t) => t.body(),
                Outgoing::Control(_) | Outgoing::NamesKey => "control",
                Outgoing::Pins(_) => "pins",
            })
            .collect();
        assert_eq!(left, ["text"]);
    }

    #[test]
    fn a_message_queued_while_reading_a_replica_leaves_the_channel_free() {
        let mut e = engine();
        e.assignment = Assignment::new(GroupMode::PerChannel);
        let head = Head {
            sequence: 0,
            hash: [0; 32],
        };
        let group = e.device.create_group(7, 0, head).unwrap();
        let slot = e.slots.entry(7).or_default();
        slot.group = Some(group);
        slot.busy = true;
        let ch = e.channels.entry(7).or_default();
        ch.outbox
            .push_back(Outgoing::Control(pb::Content::default()));
        e.reading = Some(("hub.example".into(), 5));
        e.send_next(7).unwrap();
        assert!(!e.slots[&7].busy);
    }

    #[test]
    fn requests_stay_within_the_servers_allowance() {
        // The server allows each connection 20 requests a second, in
        // bursts of 60 (gateway.rs); every request must still go out.
        let mut e = engine();
        head_requests(&mut e, 200);
        let mut sent = Vec::new();
        let mut now = T0;
        loop {
            e.tick(now);
            sent.extend(e.take().0.iter().map(|_| now));
            match e.next_wakeup() {
                Some(at) => now = at.max(now + 1),
                None => break,
            }
        }
        assert_eq!(sent.len(), 200);
        let (mut tokens, mut last) = (60.0_f64, T0);
        for t in sent {
            tokens = (tokens + (t - last) as f64 / 1000.0 * 20.0).min(60.0);
            last = t;
            assert!(tokens >= 1.0, "refused at {} ms", t - T0);
            tokens -= 1.0;
        }
    }

    #[test]
    fn a_clock_set_back_a_month_holds_up_no_request_and_no_wait() {
        const MONTH_MS: u64 = 30 * 86_400_000;
        let mut e = engine();
        e.tick(T0 + MONTH_MS);
        head_requests(&mut e, 200);
        // Set right: the waits go on from there.
        let mut now = T0;
        let mut sent = 0;
        while sent < 200 {
            e.tick(now);
            sent += e.take().0.len();
            let Some(at) = e.next_wakeup() else { break };
            assert!(at < T0 + 60_000, "waits {} ms", at - T0);
            now = at.max(now + 1);
        }
        assert_eq!(sent, 200);
        assert_eq!(e.now, now / 1000, "what it signs is dated by the clock");
    }

    #[test]
    fn a_space_whose_opening_is_refused_as_too_fast_is_opened_a_second_later() {
        let mut e = engine();
        e.space = 9;
        e.open_space(T0);
        let (frames, _) = e.take();
        let first = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
        let refusal = pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: first.request_id,
                result: Some(Reply::Error(pb::Error {
                    code: ErrorCode::RateLimited.into(),
                    message: "Slow down.".into(),
                    ..Default::default()
                })),
            })),
            space: 9,
        };
        e.receive(&refusal.encode_to_vec(), T0 + 10).unwrap();
        let (_, events) = e.take();
        assert!(events.is_empty());
        e.tick(T0 + 1_010);
        let (frames, _) = e.take();
        assert_eq!(frames.len(), 1);
        let again = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
        assert_eq!(again.request, Some(Request::OpenSpace(pb::OpenSpace {})));
    }

    /// A server that takes a request dated within 5 minutes of `real`, and
    /// says the time is `says`: what it was asked, and after how many tries.
    fn relayed_at(e: &mut Engine, real: u64, clock: u64, steady: u64, says: u64) -> (u64, usize) {
        // The app asks before anything tells the engine of its clock.
        e.set_time(clock);
        head_requests(e, 1);
        e.pump();
        for tries in 1.. {
            let (frames, _) = e.take();
            let [frame] = &frames[..] else {
                return (0, tries - 1);
            };
            let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
            let Some(Request::ToHub(asked)) = frame.request else {
                panic!("not through the home")
            };
            let asked = pb::HubRequest::decode(asked.request.unwrap().body.as_slice()).unwrap();
            let taken = asked.time.abs_diff(real / 1_000) <= 300;
            let result = if taken {
                Reply::Head(pb::Head::default())
            } else {
                Reply::Error(pb::Error {
                    code: ErrorCode::Clock.into(),
                    ..Default::default()
                })
            };
            let answer = pb::ServerFrame {
                frame: Some(Frame::Response(pb::Response {
                    request_id: frame.request_id,
                    result: Some(result),
                })),
                space: 9,
            };
            e.steady(clock, steady);
            e.server_clock.heard(says / 1_000, clock / 1_000);
            let _ = e.receive(&answer.encode_to_vec(), clock);
            if taken {
                return (asked.time, tries);
            }
        }
        unreachable!()
    }

    fn relayed() -> Engine {
        let mut e = engine();
        e.space = 9;
        e.reading = Some(("hub.example".into(), 5));
        e.relaying = true;
        e.steady(T0, 7_000);
        e.tick(T0);
        e
    }

    const HOUR_MS: u64 = 3_600_000;

    #[test]
    fn requests_through_the_home_go_on_when_the_clock_is_set() {
        // The two servers' own clocks are minutes apart.
        for ahead in [0, 240_000] {
            let mut e = relayed();
            let mut now = 0;
            let mut at = |e: &mut Engine, clock: u64| {
                now += 60_000;
                let real = T0 + ahead + now;
                relayed_at(e, real, clock + now, 7_000 + now, real)
            };
            assert_eq!(at(&mut e, T0), (T0 / 1_000 + 60, 1));
            let back = T0 - 30 * HOUR_MS;
            assert_eq!(at(&mut e, back), (T0 / 1_000 + 120, 2), "found once");
            assert_eq!(at(&mut e, back), (T0 / 1_000 + 180, 1), "and kept");
            assert_eq!(at(&mut e, T0 - 20 * HOUR_MS).0, T0 / 1_000 + 240);
            assert_eq!(at(&mut e, T0 + 30 * HOUR_MS).0, T0 / 1_000 + 300);
            // Right again, it is what counts.
            assert_ne!(at(&mut e, T0).0, 0);
            assert_eq!(at(&mut e, T0), (T0 / 1_000 + 420, 1));
            assert_eq!(at(&mut e, T0 + 30 * HOUR_MS), (T0 / 1_000 + 480, 2));
        }
    }

    #[test]
    fn a_server_that_lies_about_the_time_gets_no_request_dated_so() {
        let mut e = relayed();
        let day = 24 * HOUR_MS;
        let real = T0 + 60_000;
        assert_eq!(relayed_at(&mut e, real, real, 67_000, real + day).1, 1);
        // It refuses what is dated right, and gives up nothing for it.
        for _ in 0..3 {
            let (at, tries) = relayed_at(&mut e, real + day, real, 67_000, real + day);
            assert_eq!((at, tries), (0, 1));
        }
        assert_eq!(relayed_at(&mut e, real, real, 67_000, real + day).1, 1);
        // Nor where the clock was set: two dates are all there are.
        let back = real - 30 * HOUR_MS;
        for _ in 0..3 {
            let (at, tries) = relayed_at(&mut e, real + day, back, 67_000, real + day);
            assert!(at == 0 && tries <= 2, "{at} after {tries}");
        }
    }

    /// One asleep for long has the right time, though the clock nobody sets
    /// stood still.
    #[test]
    fn after_a_long_sleep_this_devices_clock_counts() {
        let mut e = relayed();
        assert_eq!(relayed_at(&mut e, T0, T0, 7_000, T0).1, 1);
        let woken = T0 + 9 * HOUR_MS;
        assert_eq!(relayed_at(&mut e, woken, woken, 8_000, woken).1, 1);
        // With its own clock wrong as well there is no right date to be had:
        // it is said, and nothing goes round in circles.
        let mut e = relayed();
        assert_eq!(relayed_at(&mut e, T0, T0, 7_000, T0).1, 1);
        let wrong = woken - 30 * HOUR_MS;
        for steady in [8_000, 9_000, 10_000] {
            let (at, tries) = relayed_at(&mut e, woken, wrong, steady, woken);
            assert!(at == 0 && tries <= 2, "{at} after {tries}");
        }
        assert_eq!(relayed_at(&mut e, woken, woken, 11_000, woken).1, 1);
    }

    #[test]
    fn a_relay_the_home_refuses_as_too_fast_ends_and_is_not_asked_again() {
        let mut e = engine();
        e.space = 9;
        e.reading = Some(("hub.example".into(), 5));
        e.relaying = true;
        e.open_space(T0);
        let (frames, _) = e.take();
        let first = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
        let refusal = pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: first.request_id,
                result: Some(Reply::Error(pb::Error {
                    code: ErrorCode::RateLimited.into(),
                    ..Default::default()
                })),
            })),
            space: 9,
        };
        e.receive(&refusal.encode_to_vec(), T0 + 10).unwrap();
        let (_, events) = e.take();
        assert!(matches!(events[..], [Event::RelayEnded { .. }]));
        e.tick(T0 + 1_010);
        assert!(e.take().0.is_empty());
    }

    #[test]
    fn a_request_refused_as_too_fast_goes_again_a_second_later() {
        let mut e = engine();
        e.tick(T0);
        head_requests(&mut e, 1);
        e.tick(T0);
        let (frames, _) = e.take();
        let first = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
        let refusal = pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: first.request_id,
                result: Some(Reply::Error(pb::Error {
                    code: ErrorCode::RateLimited.into(),
                    message: "Slow down.".into(),
                    reference: String::new(),
                    ..Default::default()
                })),
            })),
            space: 0,
        };
        e.receive(&refusal.encode_to_vec(), T0 + 10).unwrap();
        let (frames, events) = e.take();
        assert!(frames.is_empty() && events.is_empty());
        assert_eq!(e.next_wakeup(), Some(T0 + 1_010));
        e.tick(T0 + 1_010);
        let (frames, _) = e.take();
        assert_eq!(frames.len(), 1);
        let again = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
        assert_ne!(again.request_id, first.request_id);
        assert_eq!(again.request, first.request);
    }

    #[test]
    fn group_names_refused_are_asked_again_after_a_doubling_pause_and_told_on_the_third() {
        let mut e = engine();
        e.signed_in = true;
        e.group_names.start(7, &mut e.assignment);
        // Answers the one request sent with a refusal; returns the events.
        let refuse = |e: &mut Engine, at: u64| -> Vec<Event> {
            let (frames, _) = e.take();
            assert_eq!(frames.len(), 1);
            let asked = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
            assert!(
                matches!(
                    asked.request,
                    Some(Request::GetGroups(pb::GetGroups { at: 7 }))
                ),
                "asked {:?}",
                asked.request
            );
            let refusal = pb::ServerFrame {
                frame: Some(Frame::Response(pb::Response {
                    request_id: asked.request_id,
                    result: Some(Reply::Error(pb::Error {
                        code: ErrorCode::NotFound.into(),
                        message: "Not there yet.".into(),
                        reference: String::new(),
                        ..Default::default()
                    })),
                })),
                space: 0,
            };
            e.receive(&refusal.encode_to_vec(), at).unwrap();
            let (frames, events) = e.take();
            assert!(frames.is_empty());
            events
        };
        e.ask_names();
        e.tick(T0);
        assert!(refuse(&mut e, T0).is_empty());
        assert_eq!(e.next_wakeup(), Some(T0 + 2_000));
        e.tick(T0 + 1_999);
        assert!(e.take().0.is_empty(), "not asked before the pause ends");
        e.tick(T0 + 2_000);
        assert!(refuse(&mut e, T0 + 2_000).is_empty());
        assert_eq!(e.next_wakeup(), Some(T0 + 6_000));
        e.tick(T0 + 6_000);
        let told = refuse(&mut e, T0 + 6_000);
        assert!(
            matches!(&told[..], [Event::Failed { channel: None, message, .. }] if message.contains("Not there yet.")),
            "{told:?}"
        );
        assert_eq!(e.next_wakeup(), Some(T0 + 14_000));
    }

    #[test]
    fn a_call_ticket_for_a_server_no_member_calls_home_is_not_presented() {
        // A conversation whose other member, Ann, has her home at
        // near.example.
        let ann = SigningKey::generate();
        let ann_device = SigningKey::generate();
        let document = sign_document(
            &ann,
            &DocumentContent {
                recovery: RecoveryKey::generate().public(),
                address: Address::parse("ann@near.example").unwrap(),
                display_name: "Ann".into(),
                devices: vec![issue_device_certificate(
                    &ann,
                    ann_device.public(),
                    "Laptop",
                    1,
                )],
                revoked: vec![],
                version: 1,
            },
        );
        let found = sign_entry(
            &ann,
            0,
            None,
            1,
            Change::Found(pb::Found {
                names_key_id: Default::default(),
                sealed_name: Default::default(),
                name: "Chat".into(),
                owner_document: Some(document),
                kind: pb::SpaceKind::Group.into(),
            }),
        );
        let (mut conversation, founded) = Community::found(&found).unwrap();
        // Ann names keep.example to keep copies of it.
        conversation
            .apply(&sign_entry(
                &ann,
                1,
                Some(founded.hash),
                2,
                Change::ReplicaSet(pb::ReplicaSet {
                    add: vec!["keep.example".into()],
                    remove: vec![],
                    homes: pb::ReplicaHomes::On.into(),
                }),
            ))
            .unwrap();
        let mut e = engine();
        e.community = Some(conversation);
        let mut issue = |via: &str| {
            e.seed_call(2);
            e.answered(
                Pending::Call(call::PendingCall::Token { channel: 2 }),
                Reply::CallTicket(pb::CallTicketIssued {
                    ticket: Some(Signed::default()),
                    via: via.into(),
                }),
            )
            .unwrap();
            std::mem::take(&mut e.events)
        };
        let sent = issue("evil.example");
        assert!(
            matches!(&sent[..], [Event::CallLeft { channel: 2, .. }]),
            "{sent:?}"
        );
        let sent = issue("near.example");
        assert!(
            matches!(&sent[..], [Event::CallTicket { channel: 2, via, .. }] if via == "near.example"),
            "{sent:?}"
        );
        let sent = issue("keep.example");
        assert!(
            matches!(&sent[..], [Event::CallTicket { channel: 2, via, .. }] if via == "keep.example"),
            "{sent:?}"
        );
    }

    #[test]
    fn a_text_that_cannot_be_opened_yet_is_not_given_up() {
        let mut e = engine();
        let me = SigningKey::from_seed(&e.keys.identity.to_seed());
        let found = Change::Found(pb::Found {
            name: "Chat".into(),
            owner_document: Some(e.keys.document.clone()),
            kind: pb::SpaceKind::Group.into(),
            ..Default::default()
        });
        let found = sign_entry(&me, 0, None, 1, found);
        let (mut community, founded) = Community::found(&found).unwrap();
        let create = Change::CreateChannel(pb::CreateChannel {
            kind: pb::ChannelKind::Text.into(),
            name: "general".into(),
            ..Default::default()
        });
        let create = sign_entry(&me, 1, Some(founded.hash), 2, create);
        community.apply(&create).unwrap();
        let channel = *community.channels.keys().next().unwrap();
        e.community = Some(community);
        let head = Head {
            sequence: 0,
            hash: [0; 32],
        };
        // The channel came from another group: it is at epoch 5, and the
        // group that carries it at 50.
        let mut group = e.device.create_shared_group(channel, 50, head).unwrap();
        let offered = HeldKey {
            epoch: 3,
            key: [1; 32],
            vouched_by: vec![SigningKey::generate().public()],
            unchecked: false,
        };
        group.carry(channel, 5, 50, vec![offered]);
        e.slots.entry(channel).or_default().group = Some(group);
        let text = |id: u64, epoch: u64| {
            let envelope = pb::Envelope {
                group_id: channel.to_be_bytes().to_vec(),
                epoch,
                nonce: vec![0; 24],
                ciphertext: vec![0; 64],
                key_mark: vec![1; 32],
            };
            pb::StoredMessage {
                id,
                channel,
                epoch,
                envelope: envelope.encode_to_vec(),
                ..Default::default()
            }
        };
        let early = |e: &Engine| e.channels[&channel].early.len();

        // The group gets there with the commits that follow.
        e.arrived(text(1, 6), true);
        assert_eq!(early(&e), 1);
        // Those fetched last were on their way when it came.
        e.slots.get_mut(&channel).unwrap().again = true;
        e.arrived(text(2, 6), false);
        assert_eq!(early(&e), 2);
        e.slots.get_mut(&channel).unwrap().again = false;
        // The group is this device's own, which no server has ordered: the
        // text was sealed in the one before it.
        e.slots.get_mut(&channel).unwrap().unordered = true;
        e.arrived(text(3, 5), true);
        assert_eq!(early(&e), 3);
        e.slots.get_mut(&channel).unwrap().unordered = false;
        // The key a member offered for it is a wrong one.
        e.arrived(text(4, 3), true);
        assert!(e.channels[&channel].missing.remembers(4));
        assert!(e.events.is_empty(), "{:?}", e.events);

        // Nothing to come opens these: the group has been there, and no
        // look at it is due.
        e.arrived(text(5, 6), false);
        e.arrived(text(6, 5), true);
        assert_eq!(e.events.len(), 2, "{:?}", e.events);
    }

    /// The questions for deletions `e` has waiting: after which message,
    /// and how many pages it read past one it couldn't open.
    fn deletions_asked(e: &mut Engine) -> Vec<(u64, u8)> {
        let asked = std::mem::take(&mut e.queue);
        asked
            .into_iter()
            .filter_map(|(_, pending, _)| match pending {
                Pending::Deletions { after, stuck, .. } => Some((after, stuck)),
                _ => None,
            })
            .collect()
    }

    /// A full page of deletions after `after`, none of which opens.
    fn deletions_after(after: u64) -> Vec<pb::StoredMessage> {
        let deletion = |n| pb::StoredMessage {
            id: after + n,
            deletion: true,
            ..Default::default()
        };
        (1..=u64::from(DELETIONS_PAGE)).map(deletion).collect()
    }

    #[test]
    fn a_device_updated_from_an_older_version_asks_for_every_deletion_whatever_it_opens_first() {
        let mut e = engine();
        e.deletions_missed = true;
        e.load_thread(1, 9_000, 0);
        assert_eq!(deletions_asked(&mut e), [(0, 0)]);
        e.ask_deletions(1);
        assert_eq!(deletions_asked(&mut e), [(0, 0)]);
    }

    #[test]
    fn deletions_already_heard_are_asked_for_again_from_a_message_that_came_back() {
        let mut e = engine();
        let ch = e.channels.entry(1).or_default();
        (ch.heard_deletions, ch.deletions_from) = (Some(9_000), 8_000);
        // Not connected: they are asked for as the channel is next read.
        e.hear_deletions_again(1, 5_000);
        assert_eq!(deletions_asked(&mut e), []);
        let ch = e.channels.entry(1).or_default();
        assert_eq!(
            (ch.heard_deletions, ch.deletions_from),
            (Some(5_000), 5_000)
        );
        ch.ready = true;
        e.hear_deletions_again(1, 6_000);
        assert_eq!(deletions_asked(&mut e), [(5_000 - DELETIONS_OVERLAP, 0)]);
        // A channel that never heard of any asks from there too.
        e.hear_deletions_again(2, 70);
        assert_eq!(e.channels[&2].heard_deletions, Some(70));
    }

    #[test]
    fn deletions_asked_for_before_older_ones_are_heard_again_do_not_stand_for_those() {
        let mut r = crate::names_keys::Read::owned();
        let channel = r.channel;
        let head = Head {
            sequence: 0,
            hash: [0; 32],
        };
        let group = r.e.device.create_shared_group(channel, 1, head).unwrap();
        r.e.slots.entry(channel).or_default().group = Some(group);
        let e = &mut r.e;
        let ch = e.channels.entry(channel).or_default();
        (ch.heard_deletions, ch.deletions_from, ch.ready) = (Some(9_000), 8_000, true);
        e.ask_deletions(channel);
        e.hear_deletions_again(channel, 5_000);
        let asked = [9_000, 5_000].map(|heard| (heard - DELETIONS_OVERLAP, 0));
        assert_eq!(deletions_asked(e), asked);
        // The first is answered, with one that opened before.
        let one = |id| pb::StoredMessage {
            id,
            deletion: true,
            ..Default::default()
        };
        let ch = e.channels.entry(channel).or_default();
        ch.seen.extend([6_000, 9_500]);
        e.deletions(channel, vec![one(9_500)], asked[0].0, 0, None);
        let heard = |e: &Engine| {
            let ch = &e.channels[&channel];
            (ch.heard_deletions, ch.deletions_caught_up)
        };
        assert_eq!(heard(e), (Some(5_000), false));
        // The connection drops before the second is: it is asked for again.
        e.disconnected();
        e.queue.clear();
        e.ask_deletions(channel);
        assert_eq!(deletions_asked(e), asked[1..]);
        e.deletions(channel, vec![one(6_000), one(9_500)], asked[1].0, 0, None);
        assert_eq!(heard(e), (Some(9_500), true));
    }

    #[test]
    fn a_server_that_gives_the_same_deletions_again_is_not_asked_without_end() {
        let mut e = engine();
        for from in [None, Some(50)] {
            e.channels.entry(1).or_default().deletions_from = 9_000;
            e.deletions(1, deletions_after(100), 100, 0, from);
            assert_eq!(deletions_asked(&mut e), [(200, 1)]);
            e.deletions(1, deletions_after(100), 200, 1, from);
            assert_eq!(deletions_asked(&mut e), []);
        }
    }

    #[test]
    fn deletions_nobody_can_open_are_given_up_after_ten_more_pages() {
        let mut e = engine();
        let (mut after, mut stuck) = (0, 0);
        for page in 1..=11 {
            assert_eq!(e.channels.entry(1).or_default().heard_deletions, None);
            e.deletions(1, deletions_after(after), after, stuck, None);
            let asked = deletions_asked(&mut e);
            assert_eq!(asked.len(), 1, "after page {page}");
            (after, stuck) = asked[0];
        }
        assert_eq!(e.channels[&1].heard_deletions, Some(1_100));
    }
}
