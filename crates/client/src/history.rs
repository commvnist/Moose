//! The log held, its head, and trust in it.
//!
//! Catching up with a log head another member gossiped ([`catch_up`]) keeps
//! the entries this device fetches and gives back, and whether the server is
//! hiding changes. Trust in the log ([`trust`]) keeps what moderators
//! attested, what this member signed, and the person's choices while nobody
//! in charge is seen. Whether the server keeps a removal from another member
//! ([`kept_back`]) is told by the heads they name.
//!
//! [`History`] reads what it is lent ([`Around`]) and asks and tells through
//! [`Out`]. What reaches into another module is left to the engine
//! (`engine/history.rs`), which is told by the type returned: [`Left`] of a
//! catch-up, [`Waiting`] of what trust or the person let go.

use moose_core::community::{Community, Id};
use moose_core::keys::{PublicKey, Signer};
use moose_proto::v1::{self as pb, client_frame::Request};

use crate::groups::Groups;
use crate::out::{Clock, Out};
use crate::outbox::Outbox;
use crate::session::Session;
use crate::{Accounts, ENTRIES_PAGE, Keys, Outgoing, Pending, Whose};
use catch_up::Gossip;
use kept_back::Watch;
use trust::{Attestations, AwayAnswers};

pub(crate) mod catch_up;
pub(crate) mod kept_back;
mod replay;
pub(crate) mod trust;

pub(crate) use replay::Replay;

/// Whether `next` is words the person wrote that wait for the person, or for
/// somebody in charge while a channel is open against the rules or the owner
/// is away: a deletion takes words away, an edit of a message deleted since
/// says none, and the rest carries none. Shared by history's owner-away
/// question and groups' outbox ordering so both keep one rule.
pub(crate) fn text_waits_for_person(
    next: &Outgoing,
    opening: bool,
    waits_for_owner: bool,
    says_nothing: bool,
) -> bool {
    (opening || waits_for_owner)
        && matches!(next, Outgoing::Text(text) if text.deletes.is_empty() && !says_nothing)
}

/// Everything history may read.
pub(crate) struct Around<'a> {
    me: PublicKey,
    device: PublicKey,
    /// This device, which signs what it attests and vouches for.
    signer: Signer<'a>,
    session: &'a Session,
    replay: &'a Replay,
    accounts: &'a Accounts,
    groups: &'a Groups,
    outbox: &'a Outbox,
    /// The time as last given.
    clock: Clock,
}

impl<'a> Around<'a> {
    pub(crate) fn new(
        keys: &'a Keys,
        session: &'a Session,
        (replay, accounts): (&'a Replay, &'a Accounts),
        groups: &'a Groups,
        outbox: &'a Outbox,
        clock: Clock,
    ) -> Self {
        Self {
            me: keys.id(),
            device: keys.device.public(),
            signer: keys.signer(),
            session,
            replay,
            accounts,
            groups,
            outbox,
            clock,
        }
    }

    fn community(&self) -> Option<&'a Community> {
        self.replay.community.as_ref()
    }

    /// Who signed what came, by the log and by what is known beside it.
    fn whose(&self) -> Whose<'a> {
        Whose {
            log: self.community(),
            accounts: self.accounts,
        }
    }

    /// The server's time, as far as this device knows it.
    fn server_now(&self) -> u64 {
        self.session.server_clock().at(self.clock.now)
    }

    /// Whether the log lists this device.
    fn listed(&self) -> bool {
        let c = self.community();
        c.is_some_and(|c| c.lists_device(&self.me, &self.device))
    }
}

/// What a step of catching up leaves for the engine to do.
#[must_use = "what the catch-up leaves is still to be done"]
pub(crate) enum Left {
    Nothing,
    /// The catch-up under way is over: what it held goes, and then the next
    /// head is looked at ([`History::next_heard`]).
    Ended,
    /// `content` is to be queued for `channel` and sent.
    Ask {
        channel: Id,
        content: Box<pb::Content>,
    },
    /// Nothing more is sent.
    Stop,
}

/// Whether what is queued is to be looked at again, as it may go now.
#[must_use = "what waited may have to be sent"]
pub(crate) enum Waiting {
    Stays,
    GoesNow,
}

/// One engine's history: the log it is catching up with, what moderators
/// attested, and the person's choices while nobody in charge was seen.
#[derive(Default)]
pub(crate) struct History {
    /// Catch-up state of one connection: heads heard, what is fetched and
    /// given back.
    gossip: Gossip,
    /// What moderators attested, and when this device last attested.
    attestations: Attestations,
    /// The person's choices about sending while nobody in charge is seen.
    away: AwayAnswers,
    /// What others' heads say of what the server keeps from them.
    watch: Watch,
    /// Entries are being fetched from the server.
    fetching_entries: bool,
    /// The server's log started elsewhere: nothing more is fetched.
    wrong_community: bool,
}

impl History {
    /// Built anew, it is used as `before` was: the away answers saved go on.
    pub(crate) fn restored(state: &pb::ClientState) -> Self {
        Self {
            away: AwayAnswers::restored(state),
            ..Default::default()
        }
    }

    pub(crate) fn save(&self, state: &mut pb::ClientState) {
        self.away.save(state);
    }

    /// What the app chose about sending while nobody in charge is seen goes
    /// on as `before` had it.
    pub(crate) fn goes_on_as(&mut self, before: &Self) {
        self.away.goes_on_as(&before.away);
    }

    /// The clock says `now`: answers before it was set back stand.
    pub(crate) fn not_after(&mut self, now: u64) {
        self.away.not_after(now);
    }

    /// Forgets what belonged to one connection: heads are heard again from
    /// the next messages. Attestations already heard stay, and who was seen to
    /// lack a removal.
    pub(crate) fn disconnected(&mut self) {
        self.fetching_entries = false;
        self.gossip = Gossip::default();
        self.attestations.reconnected();
    }

    /// Asks the server for the entries past the log held, unless they are
    /// asked for already; its next answer settles it.
    pub(crate) fn fetch(&mut self, community: Option<&Community>, out: &mut Out) {
        if self.fetching_entries || self.wrong_community {
            return;
        }
        self.fetching_entries = true;
        let (after, from_start) = match community {
            Some(c) => (c.head_sequence, false),
            None => (0, true),
        };
        out.ask(
            Pending::Entries,
            Request::GetEntries(pb::GetEntries {
                after,
                from_start,
                limit: ENTRIES_PAGE,
            }),
        );
    }

    pub(crate) fn fetching_entries(&self) -> bool {
        self.fetching_entries
    }

    pub(crate) fn set_fetching_entries(&mut self, fetching: bool) {
        self.fetching_entries = fetching;
    }

    pub(crate) fn wrong_community(&self) -> bool {
        self.wrong_community
    }

    pub(crate) fn mark_wrong_community(&mut self) {
        self.wrong_community = true;
    }

    /// Whether the server was found to hide changes.
    pub(crate) fn hiding(&self) -> bool {
        self.gossip.hiding
    }

    #[cfg(test)]
    pub(crate) fn set_hiding(&mut self, hiding: bool) {
        self.gossip.hiding = hiding;
    }
}

#[cfg(test)]
mod tests {
    use moose_core::community::{BenchmarkLog, benchmark_log};
    use moose_core::keys::SigningKey;
    use moose_e2ee::encryption::ReaderTracker;
    use moose_proto::v1::community_entry::Change;

    use super::catch_up::MEMBER_ANSWER_WAIT_MS;
    use super::*;
    use crate::signing::{keys_of, sign_entry};
    use crate::{Event, Intent, Notice};

    const NOW: u64 = 1_800_000_000;

    /// The keys, session and log of a member of a community of a few entries.
    fn member(built: &BenchmarkLog) -> (Keys, Session, Replay) {
        let keys = keys_of(&built.newcomer);
        let mut session = Session::new("chat.example", Intent::SignIn);
        session.set_member(true);
        let replay = Replay {
            log: built.log.clone(),
            community: Some(built.state.clone()),
            tracker: ReaderTracker::with_history(),
            log_moved: false,
        };
        (keys, session, replay)
    }

    #[test]
    fn a_head_the_server_stops_short_of_is_asked_of_its_sender_and_marked_if_they_say_nothing() {
        let built = benchmark_log(3, 10).unwrap();
        let (keys, session, replay) = member(&built);
        let (groups, outbox) = (Groups::default(), Outbox::default());
        let accounts = Accounts::default();
        let mut out = Out::default();
        (out.clock.now, out.clock.now_ms) = (NOW, NOW * 1000);
        let around = |clock| {
            let known = (&replay, &accounts);
            Around::new(&keys, &session, known, &groups, &outbox, clock)
        };
        let head = built.state.head_sequence;
        let change = Change::CreateChannel(pb::CreateChannel {
            name: "more".into(),
            ..Default::default()
        });
        let hash = Some(built.state.head_hash);
        let entry = sign_entry(&built.owner, head + 1, hash, NOW, change);
        let sender = SigningKey::generate().public();
        let mut history = History::default();

        let now = around(out.clock);
        let left = history.heard(&now, &mut out, (1, 5), sender, entry, NOW);
        assert!(matches!(left, Left::Nothing));
        assert!(history.fetching_entries(), "the server is asked first");

        // It has nothing past this log.
        history.set_fetching_entries(false);
        let left = history.fetched_for_catch_up(&now, &mut out);
        let Left::Ask {
            channel: 1,
            content,
        } = left
        else {
            panic!("the sender is asked in the channel of the message");
        };
        let Some(pb::content::Kind::EntriesRequest(asked)) = content.kind else {
            panic!("it asks for entries");
        };
        assert_eq!((asked.after, asked.through), (head, head + 1));
        assert_eq!(asked.device, sender.to_vec());
        let due = NOW * 1000 + MEMBER_ANSWER_WAIT_MS;
        assert_eq!(history.catch_up_wakeup(), Some(due));

        out.clock.now_ms = due;
        let left = history.catch_up_tick(&around(out.clock), &mut out);
        assert!(matches!(left, Left::Ended));
        let (_, events) = out.take();
        assert!(matches!(
            events[..],
            [Event::Notice(Notice::InvalidState { channel: 1, id: 5 })]
        ));
        let left = history.next_heard(&around(out.clock), &mut out);
        assert!(matches!(left, Left::Nothing));
        assert!(history.heads_settled());
    }
}
