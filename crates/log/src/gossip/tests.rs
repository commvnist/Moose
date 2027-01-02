use super::*;
use crate::community::{
    invite_code_hash, sign_approved, sign_attestation, sign_entry, verify_attestation,
};
use crate::testing::Person;
use moose_proto::Message as _;
use moose_proto::v1 as pb;
use moose_proto::v1::community_entry::Change;

/// A log as the server holds it, entry `i` at sequence `i`.
#[derive(Clone)]
struct Log {
    entries: Vec<Signed>,
    state: Community,
    time: u64,
}

impl Log {
    fn found(owner: &Person) -> Self {
        let change = Change::Found(pb::Found {
            name: "Friends".into(),
            steps: owner.state.signed(),
            ..Default::default()
        });
        let first = sign_entry(owner.signer(), 0, None, 1000, change);
        let (state, _) = Community::found(&first).unwrap();
        Log {
            entries: vec![first],
            state,
            time: 1000,
        }
    }

    /// Signs the next entry without appending it.
    fn next(&self, author: &Person, change: Change) -> Signed {
        let (next, at) = (self.state.head_sequence + 1, self.time + 10);
        let asks = self.state.needs_second(&author.id(), &change, at);
        let way = asks.then_some((&author.password, &self.state.root_hash));
        let head = Some(self.state.head_hash);
        sign_approved(author.signer(), way, next, head, at, change, None)
    }

    fn push(&mut self, signed: Signed) -> Signed {
        self.state.apply(&signed).unwrap();
        self.time += 10;
        self.entries.push(signed.clone());
        signed
    }

    fn by(&mut self, author: &Person, change: Change) -> Signed {
        let signed = self.next(author, change);
        self.push(signed)
    }

    fn admit(&mut self, owner: &Person, person: &Person) {
        let code = person.id().to_vec();
        self.by(
            owner,
            Change::CreateInvite(pb::CreateInvite {
                code_hash: invite_code_hash(&code).to_vec(),
                expires_at: 0,
                max_uses: 0,
                ..Default::default()
            }),
        );
        self.by(
            person,
            Change::Join(pb::Join {
                invite_code: code,
                steps: person.state.signed(),
                ..Default::default()
            }),
        );
    }

    fn rename(&mut self, author: &Person, name: &str) -> Signed {
        self.by(
            author,
            Change::SetCommunity(pb::SetCommunity {
                name: Some(name.into()),
                ..Default::default()
            }),
        )
    }

    fn after(&self, sequence: u64) -> Vec<Signed> {
        self.entries[sequence as usize + 1..].to_vec()
    }
}

/// The owner and bob are members; `client` is bob's view, behind the
/// server by the entries added after it was taken.
fn community() -> (Person, Person, Log) {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    (owner, bob, log)
}

#[test]
fn a_held_head_needs_nothing_and_a_later_one_needs_the_entries_between() {
    let (owner, _, mut log) = community();
    let client = log.clone();
    let head = log.entries.last().unwrap().clone();
    assert_eq!(
        need(
            &client.state,
            &client.entries,
            &Heard::gossiped(&head).unwrap()
        ),
        Need::Nothing
    );
    log.rename(&owner, "A");
    let later = log.rename(&owner, "B");
    assert_eq!(
        need(
            &client.state,
            &client.entries,
            &Heard::gossiped(&later).unwrap()
        ),
        Need::Entries {
            after: client.state.head_sequence,
            through: client.state.head_sequence + 2
        }
    );
}

#[test]
fn a_heard_entry_conflicting_with_a_held_one_marks_its_author_only_if_it_signed_both() {
    let (owner, bob, log) = community();
    let held = log.entries.last().unwrap();
    // Bob signed the held join; he also signs another entry at its place.
    let mut before = log.clone();
    before.entries.pop();
    before.state = Community::replay(&before.entries).unwrap();
    let other = before.next(&bob, Change::Leave(pb::Leave {}));
    assert_eq!(equivocation(held, &other), Some(bob.id()));
    assert_eq!(
        need(&log.state, &log.entries, &Heard::gossiped(&other).unwrap()),
        Need::Conflict {
            equivocator: Some(bob.id())
        }
    );
    // The owner's entry at that place proves nothing against bob or the
    // owner: different authors.
    let owners = before.next(&owner, Change::Leave(pb::Leave {}));
    assert_eq!(
        need(&log.state, &log.entries, &Heard::gossiped(&owners).unwrap()),
        Need::Conflict { equivocator: None }
    );
}

#[test]
fn an_attested_head_the_log_does_not_hold_conflicts_without_an_equivocator() {
    let (_, bob, log) = community();
    let mut attested = verify_attestation(
        &log.state,
        &bob.id(),
        &sign_attestation(bob.signer(), &log.state, 5000),
    )
    .unwrap();
    assert_eq!(
        need(&log.state, &log.entries, &Heard::attested(&attested)),
        Need::Nothing
    );
    attested.head_hash = [9; 32];
    assert_eq!(
        need(&log.state, &log.entries, &Heard::attested(&attested)),
        Need::Conflict { equivocator: None }
    );
}

#[test]
fn the_servers_entries_reach_a_heard_head_with_nothing_to_resubmit() {
    let (owner, _, mut log) = community();
    let client = log.clone();
    log.rename(&owner, "A");
    let head = log.rename(&owner, "B");
    let caught = catch_up(
        &client.state,
        &Heard::gossiped(&head).unwrap(),
        &log.after(client.state.head_sequence),
        &[],
    );
    assert_eq!(caught.outcome, Outcome::Reached);
    assert_eq!(caught.community.head_hash, log.state.head_hash);
    assert_eq!(caught.appended.len(), 2);
    assert!(caught.resubmit.is_empty());
}

#[test]
fn entries_the_server_withholds_are_taken_from_the_member_and_resubmitted() {
    let (owner, bob, mut log) = community();
    let client = log.clone();
    let rename = log.rename(&owner, "A");
    let kick = log.by(
        &owner,
        Change::Kick(pb::Kick {
            member: bob.id().to_vec(),
            ..Default::default()
        }),
    );
    let head = log.rename(&owner, "C");
    // The server shows bob's client only the rename, hiding the kick and
    // what follows; the owner's message gossips the head.
    let caught = catch_up(
        &client.state,
        &Heard::gossiped(&head).unwrap(),
        std::slice::from_ref(&rename),
        &log.after(client.state.head_sequence),
    );
    assert_eq!(caught.outcome, Outcome::Reached);
    assert_eq!(caught.community.head_hash, log.state.head_hash);
    assert!(!caught.community.is_member(&bob.id()));
    assert_eq!(caught.resubmit, vec![kick, head]);
    assert_eq!(caught.appended.len(), 3);
}

#[test]
fn a_made_up_head_stops_no_one_and_keeps_what_the_server_supplied() {
    let (owner, bob, mut log) = community();
    let client = log.clone();
    let rename = log.rename(&owner, "A");
    // Bob invents a later entry by the owner that the owner never signed:
    // he can only sign it himself, and as a member he may not rename.
    let fake = log.next(
        &bob,
        Change::SetCommunity(pb::SetCommunity {
            name: Some("Mine".into()),
            ..Default::default()
        }),
    );
    let caught = catch_up(
        &client.state,
        &Heard::gossiped(&fake).unwrap(),
        std::slice::from_ref(&rename),
        &[rename.clone(), fake.clone()],
    );
    assert_eq!(caught.outcome, Outcome::Unreached);
    assert_eq!(caught.community.head_hash, log.state.head_hash);
    assert_eq!(caught.appended, vec![rename]);
    assert!(caught.resubmit.is_empty());
}

#[test]
fn a_heard_entry_that_conflicts_with_the_servers_follows_the_server_and_proves_equivocation() {
    let (owner, _, mut log) = community();
    let client = log.clone();
    let server_side = log.next(
        &owner,
        Change::SetCommunity(pb::SetCommunity {
            name: Some("Server's".into()),
            ..Default::default()
        }),
    );
    let gossiped = log.next(
        &owner,
        Change::SetCommunity(pb::SetCommunity {
            name: Some("Gossiped".into()),
            ..Default::default()
        }),
    );
    log.push(server_side.clone());
    let caught = catch_up(
        &client.state,
        &Heard::gossiped(&gossiped).unwrap(),
        std::slice::from_ref(&server_side),
        std::slice::from_ref(&gossiped),
    );
    assert_eq!(caught.outcome, Outcome::FollowedServer);
    assert_eq!(caught.community.name, "Server's");
    assert_eq!(caught.equivocator, Some(owner.id()));
    assert!(caught.resubmit.is_empty());
}

#[test]
fn a_member_chain_that_stops_short_of_the_heard_head_appends_none_of_it() {
    let (owner, _, mut log) = community();
    let client = log.clone();
    let first = log.rename(&owner, "A");
    let head = log.rename(&owner, "B");
    let caught = catch_up(
        &client.state,
        &Heard::gossiped(&head).unwrap(),
        &[],
        &[first],
    );
    assert_eq!(caught.outcome, Outcome::Unreached);
    assert_eq!(caught.community.head_hash, client.state.head_hash);
    assert!(caught.appended.is_empty() && caught.resubmit.is_empty());
}

/// Every server refuses such an entry when another member passes it on, so
/// the client neither gives it back nor takes the refusal for a hidden
/// change.
#[test]
fn a_member_passing_on_what_every_server_refuses_is_not_followed() {
    let (owner, bob, mut log) = moderators();
    let alice = Person::new();
    log.admit(&owner, &alice);
    let until = log.time + 1000;
    log.by(
        &owner,
        Change::Timeout(pb::Timeout {
            member: bob.id().to_vec(),
            until,
            ..Default::default()
        }),
    );
    let kick = log.next(
        &bob,
        Change::Kick(pb::Kick {
            member: alice.id().to_vec(),
            ..Default::default()
        }),
    );
    let heard = Heard::gossiped(&kick).unwrap();
    let from_member = std::slice::from_ref(&kick);
    let caught = catch_up(&log.state, &heard, &[], from_member);
    assert_eq!(caught.outcome, Outcome::Unreached);
    assert!(caught.resubmit.is_empty());
}

// -- Attestation clocks -----------------------------------------------------------

#[test]
fn only_a_moderators_attestation_of_a_held_head_counts() {
    let (owner, bob, log) = community();
    let owners = verify_attestation(
        &log.state,
        &owner.id(),
        &sign_attestation(owner.signer(), &log.state, 5000),
    )
    .unwrap();
    let bobs = verify_attestation(
        &log.state,
        &bob.id(),
        &sign_attestation(bob.signer(), &log.state, 6000),
    )
    .unwrap();
    assert_eq!(
        moderator_last_seen(
            &log.state,
            &log.entries,
            &[(owner.id(), owners.clone()), (bob.id(), bobs)],
            &bob.id(),
            6000,
        ),
        Some(5000)
    );
    // A head past the log, or another entry at a held sequence, counts
    // for nothing.
    let mut ahead = owners.clone();
    ahead.head_sequence += 1;
    let mut other = owners;
    other.head_hash = [9; 32];
    assert_eq!(
        moderator_last_seen(
            &log.state,
            &log.entries,
            &[(owner.id(), ahead), (owner.id(), other)],
            &bob.id(),
            6000,
        ),
        None
    );
}

/// The owner and Bob, a moderator, and a log that says so.
fn moderators() -> (Person, Person, Log) {
    let (owner, bob, mut log) = community();
    make_moderator(&mut log, &owner, &bob);
    (owner, bob, log)
}

fn make_moderator(log: &mut Log, owner: &Person, member: &Person) {
    log.by(
        owner,
        Change::CreateRole(pb::CreateRole {
            name: "Moderators".into(),
            permissions: Permissions::KICK_MEMBERS.0,
            ..Default::default()
        }),
    );
    let role = log.state.head_sequence;
    log.by(
        owner,
        Change::SetMemberRoles(pb::SetMemberRoles {
            member: member.id().to_vec(),
            roles: vec![role],
        }),
    );
}

/// `who`'s attestation of the log's head, made at `at`.
fn attested(log: &Log, who: &Person, at: u64) -> (PublicKey, Attested) {
    let signed = sign_attestation(who.signer(), &log.state, at);
    let attested = verify_attestation(&log.state, &who.id(), &signed).unwrap();
    (who.id(), attested)
}

#[test]
fn the_newest_attestation_counts_and_none_from_the_future() {
    let (owner, bob, log) = moderators();
    let now = 7000;
    let ahead = now + ATTESTED_AHEAD_SECONDS;
    let heard = [
        attested(&log, &owner, 5000),
        attested(&log, &bob, 4000),
        attested(&log, &owner, ahead + 1),
    ];
    let last =
        |heard: &[_], now| moderator_last_seen(&log.state, &log.entries, heard, &bob.id(), now);
    assert_eq!(last(&heard, now), Some(5000));
    // Clocks differ by a little, and its time comes.
    assert_eq!(last(&heard, now + 1), Some(ahead + 1));
    // In whichever order one member's are heard.
    let (newer, older) = (&heard[0], attested(&log, &owner, 4000));
    assert_eq!(last(&[newer.clone(), older.clone()], now), Some(5000));
    assert_eq!(last(&[older, newer.clone()], now), Some(5000));
}

#[test]
fn trust_warns_after_a_day_and_pauses_after_a_week_counted_from_joining_at_the_earliest() {
    let joined = 1_000_000;
    assert_eq!(
        trust(
            SpaceKind::Community,
            joined + WARN_AFTER_SECONDS,
            None,
            joined
        ),
        Trust::Fine
    );
    assert_eq!(
        trust(
            SpaceKind::Community,
            joined + WARN_AFTER_SECONDS + 1,
            None,
            joined
        ),
        Trust::Warn
    );
    assert_eq!(
        trust(
            SpaceKind::Community,
            joined + PAUSE_AFTER_SECONDS,
            None,
            joined
        ),
        Trust::Warn
    );
    assert_eq!(
        trust(
            SpaceKind::Community,
            joined + PAUSE_AFTER_SECONDS + 1,
            None,
            joined
        ),
        Trust::Paused
    );
    // An attestation older than joining does not shorten the clock.
    assert_eq!(
        trust(
            SpaceKind::Community,
            joined + WARN_AFTER_SECONDS,
            Some(joined - 10),
            joined
        ),
        Trust::Fine
    );
    let seen = joined + 50;
    assert_eq!(
        trust(
            SpaceKind::Community,
            seen + WARN_AFTER_SECONDS + 1,
            Some(seen),
            joined
        ),
        Trust::Warn
    );
}

#[test]
fn a_pause_applies_only_where_everyone_cannot_view() {
    let (owner, _, mut log) = community();
    for name in ["open", "staff"] {
        log.by(
            &owner,
            Change::CreateChannel(pb::CreateChannel {
                forum: false,
                sealed_name: Default::default(),
                sealed_topic: Default::default(),
                kind: pb::ChannelKind::Text as i32,
                name: name.into(),
                category: 0,
                topic: String::new(),
                position: 0,
                ..Default::default()
            }),
        );
    }
    let mut ids = log.state.channels.keys().copied();
    let (open, staff) = (ids.next().unwrap(), ids.next().unwrap());
    log.by(
        &owner,
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(staff)),
            subject: Some(pb::set_overwrite::Subject::Role(crate::community::EVERYONE)),
            allow: 0,
            deny: Permissions::VIEW_CHANNEL.0,
        }),
    );
    assert!(!sending_paused(&log.state, open, Trust::Paused));
    assert!(sending_paused(&log.state, staff, Trust::Paused));
    assert!(!sending_paused(&log.state, staff, Trust::Warn));
}

#[test]
fn a_member_chain_to_another_entry_at_the_heard_sequence_does_not_reach_it() {
    let (owner, _, mut log) = community();
    let client = log.clone();
    let rename = |name: &str| {
        Change::SetCommunity(pb::SetCommunity {
            name: Some(name.into()),
            ..Default::default()
        })
    };
    let heard = log.next(&owner, rename("Heard"));
    let other = log.next(&owner, rename("Other"));
    log.push(other.clone());
    let caught = catch_up(
        &client.state,
        &Heard::gossiped(&heard).unwrap(),
        &[],
        &[other],
    );
    assert_eq!(caught.outcome, Outcome::Unreached);
    assert_eq!(caught.community.head_hash, client.state.head_hash);
    assert!(caught.resubmit.is_empty());
}

#[test]
fn an_answer_holds_the_asked_range_capped_and_nothing_past_the_log() {
    let (owner, _, mut log) = community();
    for i in 0..3 {
        log.rename(&owner, &format!("N{i}"));
    }
    let head = log.state.head_sequence;
    let got = answer(&log.entries, head - 2, head);
    assert_eq!(got, log.entries[(head - 1) as usize..].to_vec());
    assert_eq!(answer(&log.entries, head - 2, head + 10).len(), 2);
    assert!(answer(&log.entries, head, head + 1).is_empty());
    assert!(answer(&log.entries, u64::MAX - 1, u64::MAX).is_empty());
    assert!(answer(&log.entries, 3, 1).is_empty());
    // Entries stop at the byte budget.
    let big = Signed {
        body: vec![7; crate::community::MAX_ENTRY_BYTES],
        signature: vec![0; 64],
        second: Vec::new(),
    };
    let many = vec![big.clone(); 10];
    let got = answer(&many, 0, u64::MAX);
    let encoded = pb::EntriesDelivery {
        entries: got.clone(),
    }
    .encoded_len();
    assert!(encoded <= MAX_ANSWER_BYTES, "{encoded}");
    assert!(
        pb::EntriesDelivery {
            entries: many[1..got.len() + 2].to_vec()
        }
        .encoded_len()
            > MAX_ANSWER_BYTES
    );
    let huge = Signed {
        body: vec![7; MAX_ANSWER_BYTES + 1],
        signature: vec![],
        second: Vec::new(),
    };
    // One that fits no message ends it: the server gives that one.
    assert!(answer(&[big.clone(), huge.clone(), big.clone()], 0, 2).is_empty());
    let before = answer(&[big.clone(), big.clone(), huge, big.clone()], 0, 3);
    assert_eq!(before, [big]);
}

#[test]
fn a_message_gossips_the_newest_entry_that_leaves_it_room() {
    let (owner, _, mut log) = community();
    let small = log.rename(&owner, "A");
    assert_eq!(to_gossip(&log.entries), Some(&small));
    let mut carol = Person::new();
    while carol.state.steps().len() < 100 {
        carol.step();
    }
    log.admit(&owner, &carol);
    let [.., invites, joins] = &log.entries[..] else {
        unreachable!()
    };
    assert!(joins.body.len() > crate::community::MAX_ENTRY_BYTES);
    assert_eq!(to_gossip(&log.entries), Some(invites));
    assert_eq!(to_gossip(std::slice::from_ref(joins)), None);
    assert_eq!(to_gossip(&[]), None);
    // Who names the last but one may hold the long one after it.
    let newest = log.state.head_sequence;
    assert!(!message_lacks(&log.entries, newest - 1, newest));
    assert!(message_lacks(&log.entries, newest - 2, newest));
    assert!(!message_lacks(&log.entries, newest, newest));
    assert!(!message_lacks(&log.entries, u64::MAX, u64::MAX));
}

#[test]
fn without_the_owner_it_takes_two_moderators_each_holding_any_moderation_permission() {
    let (owner, bob, mut log) = moderators();
    let alice = Person::new();
    log.admit(&owner, &alice);
    make_moderator(&mut log, &owner, &alice);
    let reader = Person::new();
    let last = |me: &Person, heard: &[(&Person, u64)]| {
        let heard: Vec<_> = heard
            .iter()
            .map(|(who, at)| attested(&log, who, *at))
            .collect();
        moderator_last_seen(&log.state, &log.entries, &heard, &me.id(), 6000)
    };
    let two = [(&bob, 6000), (&alice, 4000)];
    assert_eq!(last(&reader, &[(&bob, 6000), (&bob, 5000)]), None);
    assert_eq!(last(&reader, &two), Some(4000));
    let with_owner = [two[0], two[1], (&owner, 5000)];
    assert_eq!(last(&reader, &with_owner), Some(5000));
    assert_eq!(last(&reader, &with_owner[1..]), Some(5000));
    // A reader's own says nothing of what is hidden from them, but the
    // owner's: nobody removes the owner.
    assert_eq!(last(&alice, &two), None);
    assert_eq!(last(&owner, &with_owner), Some(5000));
}

#[test]
fn a_direct_conversation_only_warns_after_a_week_and_never_pauses() {
    let joined = 1_000_000;
    let direct = |age| trust(SpaceKind::Direct, joined + age, None, joined);
    assert_eq!(direct(WARN_AFTER_SECONDS + 1), Trust::Fine);
    assert_eq!(direct(PAUSE_AFTER_SECONDS), Trust::Fine);
    assert_eq!(direct(PAUSE_AFTER_SECONDS + 1), Trust::Warn);
    assert_eq!(direct(10 * PAUSE_AFTER_SECONDS), Trust::Warn);
    assert_eq!(
        trust(
            SpaceKind::Group,
            joined + PAUSE_AFTER_SECONDS + 1,
            None,
            joined
        ),
        Trust::Paused
    );
}

#[test]
fn a_group_conversation_pauses_even_where_everyone_may_view() {
    let (owner, _, mut log) = community();
    log.by(
        &owner,
        Change::CreateChannel(pb::CreateChannel {
            forum: false,
            sealed_name: Default::default(),
            sealed_topic: Default::default(),
            kind: pb::ChannelKind::Text as i32,
            name: "chat".into(),
            category: 0,
            topic: String::new(),
            position: 0,
            ..Default::default()
        }),
    );
    let chat = *log.state.channels.keys().next().unwrap();
    assert!(!sending_paused(&log.state, chat, Trust::Paused));
    log.state.kind = SpaceKind::Group;
    assert!(sending_paused(&log.state, chat, Trust::Paused));
    assert!(!sending_paused(&log.state, chat, Trust::Warn));
}

#[test]
fn others_read_where_someone_but_the_two_of_them_does() {
    let (owner, one, mut log) = community();
    let text = |name: &str| {
        Change::CreateChannel(pb::CreateChannel {
            kind: pb::ChannelKind::Text as i32,
            name: name.into(),
            ..Default::default()
        })
    };
    log.by(&owner, text("chat"));
    let chat = *log.state.channels.keys().next().unwrap();
    assert!(!others_read(&log.state, chat, &one.id(), 0));
    let two = Person::new();
    log.admit(&owner, &two);
    assert!(others_read(&log.state, chat, &one.id(), 0));
    // For the owner, either of them alone is another.
    assert!(others_read(&log.state, chat, &owner.id(), 0));
    let hide = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(chat)),
        subject: Some(pb::set_overwrite::Subject::Member(two.id().to_vec())),
        allow: 0,
        deny: Permissions::VIEW_CHANNEL.0,
    });
    log.by(&owner, hide);
    assert!(!others_read(&log.state, chat, &one.id(), 0));
    assert_eq!(other_moderators(&log.state, &one.id()), 0);
    make_moderator(&mut log, &owner, &two);
    assert_eq!(other_moderators(&log.state, &one.id()), 1);
}

#[test]
fn a_new_owner_counts_from_taking_over_and_the_owner_before_no_more() {
    let (owner, bob, mut log) = community();
    let before = attested(&log, &owner, 5000);
    log.by(&owner, crate::community::offer_to(&bob.id()));
    let from = owner.id().to_vec();
    log.by(&bob, Change::TakeOver(pb::TakeOver { from }));
    let taken = log.state.head_time;
    let reader = Person::new().id();
    let last =
        |heard: &[_], now| moderator_last_seen(&log.state, &log.entries, heard, &reader, now);
    // Else sending would pause until the new owner's first attestation.
    assert_eq!(last(std::slice::from_ref(&before), 6000), Some(taken));
    let heard = [before, attested(&log, &bob, 5500)];
    assert_eq!(last(&heard, 6000), Some(5500));
}
