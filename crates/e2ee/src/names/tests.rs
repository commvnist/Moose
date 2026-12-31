use super::*;

use moose_identity::address::{Address, Host};
use moose_crypto::keys::Purpose;
use moose_identity::identity::{
    self, DocumentContent, RecoveryKey, sign_document, sign_rotation,
};
use moose_log::community::{
    Applied, EntryError, FAILOVER_AFTER_SECONDS, Id, check_lengths, invite_code_hash, open_entry,
    sign_entry, sign_entry_with, sign_reachability,
};
use moose_proto::Message as _;
use moose_proto::v1::Signed;
use moose_proto::v1::community_entry::Change as PbChange;

struct Person {
    key: SigningKey,
    recovery: RecoveryKey,
}

impl Clone for Person {
    fn clone(&self) -> Self {
        Self {
            key: SigningKey::from_seed(&self.key.to_seed()),
            recovery: RecoveryKey::parse(&self.recovery.to_display()).unwrap(),
        }
    }
}

impl Person {
    fn new() -> Self {
        Self {
            key: SigningKey::generate(),
            recovery: RecoveryKey::generate(),
        }
    }

    fn id(&self) -> PublicKey {
        self.key.public()
    }

    fn document_by(&self, key: &SigningKey, version: u64) -> Signed {
        sign_document(
            key,
            &DocumentContent {
                recovery: self.recovery.public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Someone".into(),
                devices: vec![],
                revoked: vec![],
                version,
            },
        )
    }

    fn document(&self) -> Signed {
        self.document_by(&self.key, 1)
    }
}

#[derive(Clone)]
struct Log {
    entries: Vec<Signed>,
    state: Community,
    time: u64,
}

impl Log {
    fn found(owner: &Person) -> Self {
        Self::found_kind(owner, pb::SpaceKind::Community)
    }

    fn found_kind(owner: &Person, kind: pb::SpaceKind) -> Self {
        let change = PbChange::Found(pb::Found {
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Friends".into(),
            owner_document: Some(owner.document()),
            kind: kind as i32,
        });
        let first = sign_entry(&owner.key, 0, None, 1000, change);
        let (state, _) = Community::found(&first).unwrap();
        Log {
            entries: vec![first],
            state,
            time: 1000,
        }
    }

    fn next(&mut self, author: &SigningKey, change: PbChange) -> Signed {
        self.time += 10;
        sign_entry(
            author,
            self.state.head_sequence + 1,
            Some(self.state.head_hash),
            self.time,
            change,
        )
    }

    fn try_key(&mut self, author: &SigningKey, change: PbChange) -> Result<Applied, EntryError> {
        let signed = self.next(author, change);
        let applied = self.state.apply(&signed)?;
        self.entries.push(signed);
        Ok(applied)
    }

    fn try_by(&mut self, author: &Person, change: PbChange) -> Result<Applied, EntryError> {
        self.try_key(&author.key, change)
    }

    fn by(&mut self, author: &Person, change: PbChange) -> Applied {
        self.try_by(author, change).unwrap()
    }

    fn admit(&mut self, inviter: &Person, person: &Person) {
        let code = person.id().to_vec();
        self.by(inviter, invite(&code, 0, 0));
        self.by(person, join(person, &code));
    }
}

fn invite(code: &[u8], expires_at: u64, max_uses: u32) -> PbChange {
    PbChange::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        expires_at,
        max_uses,
        ..Default::default()
    })
}

fn invite_for(code: &[u8], invitee: &Person) -> PbChange {
    PbChange::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        invitee: invitee.id().to_vec(),
        ..Default::default()
    })
}

fn join(person: &Person, code: &[u8]) -> PbChange {
    PbChange::Join(pb::Join {
        invite_code: code.to_vec(),
        identity_document: Some(person.document()),
        ..Default::default()
    })
}

fn channel(name: &str, category: Id) -> PbChange {
    PbChange::CreateChannel(pb::CreateChannel {
        forum: false,
        sealed_name: Default::default(),
        sealed_topic: Default::default(),
        kind: pb::ChannelKind::Text as i32,
        name: name.into(),
        category,
        topic: String::new(),
        position: 0,
        ..Default::default()
    })
}

fn kick(member: &Person) -> PbChange {
    PbChange::Kick(pb::Kick {
        member: member.id().to_vec(),
        ..Default::default()
    })
}

fn ban(member: &Person) -> PbChange {
    PbChange::Ban(pb::Ban {
        sealed_reason: Default::default(),
        member: member.id().to_vec(),
        reason: String::new(),
    })
}

fn rotate(statement: Signed, new_document: Signed) -> PbChange {
    PbChange::RotateIdentity(pb::RotateIdentity {
        statement: Some(statement),
        new_document: Some(new_document),
    })
}

fn community_copies(add: &[&str], remove: &[&str]) -> PbChange {
    PbChange::ReplicaSet(pb::ReplicaSet {
        add: add.iter().map(|d| d.to_string()).collect(),
        remove: remove.iter().map(|d| d.to_string()).collect(),
        homes: pb::ReplicaHomes::Off as i32,
    })
}

fn community_kept_on_b() -> (Log, [Person; 4]) {
    let people = [Person::new(), Person::new(), Person::new(), Person::new()];
    let mut log = Log::found(&people[0]);
    for (n, person) in people[1..].iter().enumerate() {
        let code = [n as u8];
        log.by(&people[0], invite_for(&code, person));
        log.by(person, join(person, &code));
    }
    log.by(&people[0], community_copies(&["b.example"], &[]));
    (log, people)
}

fn failover(to: &str, space: u64, base_sequence: u64, reports: Vec<Signed>) -> PbChange {
    PbChange::HubMove(pb::HubMove {
        space,
        to_domain: to.into(),
        reason: pb::MoveReason::Failover as i32,
        base_sequence,
        reachability: reports,
    })
}

fn report(log: &Log, member: &Person, since_before: u64) -> Signed {
    let at = log.time + 10;
    sign_reachability(
        &member.key,
        &log.state,
        &Host::parse("a.example").unwrap(),
        at - since_before,
        at,
    )
}

fn after_fork(log: &Log, at_fork: &Log) -> Vec<Signed> {
    log.entries[at_fork.entries.len()..].to_vec()
}

fn offer(log: &Log, owner: &Person, to: PublicKey) -> PbChange {
    PbChange::SetCommunity(log.state.offer(&owner.recovery, &to).unwrap())
}

fn take_over(from: &Person) -> PbChange {
    PbChange::TakeOver(pb::TakeOver {
        from: from.id().to_vec(),
    })
}

fn time_out(member: &Person, until: u64) -> PbChange {
    PbChange::Timeout(pb::Timeout {
        member: member.id().to_vec(),
        until,
        ..Default::default()
    })
}


const KEY: NamesKey = [3; 32];

fn held(key: NamesKey) -> NamesKeys {
    NamesKeys {
        keys: [(check(&key), key)].into(),
        roots: vec![key],
    }
}

#[test]
fn a_sealed_name_opens_only_under_its_key_and_field() {
    let sealed = seal(&KEY, Field::ChannelName, "général".as_bytes());
    assert_eq!(
        open_text(&KEY, Field::ChannelName, &sealed).as_deref(),
        Some("général")
    );
    assert_eq!(open_text(&[4; 32], Field::ChannelName, &sealed), None);
    // Moved into another kind of field, it doesn't open.
    assert_eq!(open_text(&KEY, Field::RoleName, &sealed), None);
    let mut changed = sealed.clone();
    *changed.last_mut().unwrap() ^= 1;
    assert_eq!(open_text(&KEY, Field::ChannelName, &changed), None);
    assert_eq!(open_text(&KEY, Field::ChannelName, &sealed[..20]), None);
}

#[test]
fn sealed_names_are_padded_to_a_power_of_two_of_at_least_32_bytes() {
    let overhead = 8 + 24 + 16;
    let len = |n: usize| seal(&KEY, Field::ChannelTopic, &vec![b'a'; n]).len() - overhead;
    assert_eq!(
        [0, 1, 28, 29, 60, 61, 1000].map(len),
        [32, 32, 32, 64, 64, 128, 1024]
    );
}

#[test]
fn a_sealed_value_longer_than_its_field_allows_shows_the_placeholder() {
    let long = seal(&KEY, Field::Nickname, &[b'n'; 33]);
    assert_eq!(
        show(&held(KEY), Field::Nickname, PLACEHOLDER, &long),
        PLACEHOLDER
    );
    let fits = seal(&KEY, Field::Nickname, &[b'n'; 32]);
    assert_eq!(
        show(&held(KEY), Field::Nickname, PLACEHOLDER, &fits),
        "n".repeat(32)
    );
    // Nothing sealed: the plain text; no key: the placeholder.
    assert_eq!(
        show(&NamesKeys::default(), Field::Nickname, "Al", &[]),
        "Al"
    );
    assert_eq!(
        show(&NamesKeys::default(), Field::Nickname, PLACEHOLDER, &fits),
        PLACEHOLDER
    );
}

#[test]
fn a_change_sealed_twice_keeps_its_first_seal() {
    let mut change = Change::CreateChannel(pb::CreateChannel {
        name: "plans".into(),
        ..Default::default()
    });
    seal_change(&mut change, &KEY, false);
    let once = change.clone();
    seal_change(&mut change, &KEY, false);
    assert_eq!(change, once);
    let Change::CreateChannel(c) = change else {
        unreachable!()
    };
    assert_eq!(c.name, PLACEHOLDER);
    assert!(c.sealed_topic.is_empty(), "an empty topic stays unsealed");
    assert_eq!(
        open_text(&KEY, Field::ChannelName, &c.sealed_name).as_deref(),
        Some("plans")
    );
}

#[test]
fn a_communitys_own_name_stays_plain_for_its_invite_page() {
    let mut found = Change::Found(pb::Found {
        name: "Book club".into(),
        names_key_id: key_id([1; 8], &KEY).to_vec(),
        ..Default::default()
    });
    seal_change(&mut found, &KEY, true);
    let Change::Found(f) = found else {
        unreachable!()
    };
    assert_eq!((f.name.as_str(), f.sealed_name.len()), ("Book club", 0));
    let mut rename = Change::SetCommunity(pb::SetCommunity {
        name: Some("Books".into()),
        ..Default::default()
    });
    seal_change(&mut rename, &KEY, true);
    let Change::SetCommunity(r) = rename else {
        unreachable!()
    };
    assert_eq!((r.name.as_deref(), r.sealed_name), (Some("Books"), None));
}

#[test]
fn clearing_a_topic_writes_no_name_and_stays_unsealed() {
    let mut change = Change::EditChannel(pb::EditChannel {
        channel: 1,
        topic: Some(String::new()),
        ..Default::default()
    });
    let before = change.clone();
    seal_change(&mut change, &KEY, true);
    assert_eq!(change, before);
}

#[test]
fn a_names_key_is_derived_again_only_by_the_identity_that_named_it() {
    let identity = SigningKey::generate();
    let (key, id) = new_key(&identity);
    assert!(names(&id, &key));
    assert_eq!(recover(&identity, &id), Some(key));
    assert_eq!(recover(&SigningKey::generate(), &id), None);
    // Each naming draws its own salt, so its own key.
    let (other, other_id) = new_key(&identity);
    assert_ne!((other, other_id), (key, id));
    assert!(!names(&id, &other));
}

#[test]
fn a_conversations_founding_seals_its_name_only_under_the_key_it_names() {
    let found = |id: Vec<u8>| {
        let mut change = Change::Found(pb::Found {
            name: "Trip".into(),
            names_key_id: id,
            ..Default::default()
        });
        seal_change(&mut change, &KEY, false);
        let Change::Found(f) = change else {
            unreachable!()
        };
        f
    };
    let named = found(key_id([1; 8], &KEY).to_vec());
    assert_eq!(named.name, PLACEHOLDER);
    assert_eq!(
        open_text(&KEY, Field::CommunityName, &named.sealed_name).as_deref(),
        Some("Trip")
    );
    // Naming another key, or none, it stays as written.
    for id in [key_id([1; 8], &[4; 32]).to_vec(), Vec::new()] {
        let f = found(id);
        assert_eq!((f.name.as_str(), f.sealed_name.len()), ("Trip", 0));
    }
}

// -- Sealed names across the log ------------------------------------------------

// -- Sealed names ---------------------------------------------------------------

#[test]
fn sealed_names_replay_beside_placeholders_and_show_only_under_the_named_key() {
    let owner = Person::new();
    let bob = Person::new();
    let (key, id) = new_key(&owner.key);
    let mut found = PbChange::Found(pb::Found {
        name: "Friends".into(),
        owner_document: Some(owner.document()),
        names_key_id: id.to_vec(),
        ..Default::default()
    });
    seal_change(&mut found, &key, false);
    let first = sign_entry(&owner.key, 0, None, 1000, found);
    let (state, _) = Community::found(&first).unwrap();
    let mut log = Log {
        entries: vec![first],
        state,
        time: 1000,
    };
    log.admit(&owner, &bob);
    let sealed = |log: &mut Log, mut change: PbChange| {
        seal_change(&mut change, &key, false);
        log.by(&owner, change);
    };
    sealed(
        &mut log,
        PbChange::CreateChannel(pb::CreateChannel {
            name: "plans".into(),
            topic: "the trip".into(),
            ..Default::default()
        }),
    );
    let channel = log.state.head_sequence;
    sealed(
        &mut log,
        PbChange::SetNickname(pb::SetNickname {
            member: bob.id().to_vec(),
            nickname: "B".into(),
            ..Default::default()
        }),
    );
    // As in replays from before sealed names, the plain value alone decides
    // whether a nickname changes: the same placeholder sealed again is
    // refused (writers use the other placeholder).
    let mut again = PbChange::SetNickname(pb::SetNickname {
        member: bob.id().to_vec(),
        nickname: "C".into(),
        ..Default::default()
    });
    seal_change(&mut again, &key, false);
    assert!(matches!(
        log.try_by(&owner, again),
        Err(EntryError::Invalid("the nickname changes nothing"))
    ));
    // A plain rename by an app without the key drops the sealed name.
    log.by(
        &owner,
        PbChange::CreateRole(pb::CreateRole {
            name: "Mods".into(),
            ..Default::default()
        }),
    );

    let c = &log.state;
    assert_eq!(c.names_key_id, Some(id));
    assert_eq!(
        (c.name.as_str(), c.channels[&channel].name.as_str()),
        (PLACEHOLDER, PLACEHOLDER)
    );
    let shown = shown(c, &NamesKeys::of(c, [key]));
    assert_eq!(shown.name, "Friends");
    assert_eq!(shown.channels[&channel].name, "plans");
    assert_eq!(shown.channels[&channel].topic, "the trip");
    assert_eq!(shown.members[&bob.id()].nickname, "B");
    assert!(shown.roles.values().any(|r| r.name == "Mods"));
    // Another key, or none: placeholders, plain names still shown.
    for other in [None, Some(new_key(&owner.key).0)] {
        let unread = super::shown(c, &NamesKeys::of(c, other));
        assert_eq!(unread.channels[&channel].name, PLACEHOLDER);
        assert!(unread.roles.values().any(|r| r.name == "Mods"));
    }
}

#[test]
fn the_first_names_key_is_named_once() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    assert_eq!(log.state.names_key_id, None);
    let (first, second) = (new_key(&owner.key).1, new_key(&owner.key).1);
    log.by(&owner, naming(&first));
    log.by(&owner, naming(&second));
    assert_eq!(log.state.names_key_id, Some(first));
    assert_eq!(log.state.names_key_newest, Some(first));
}

/// A log whose names are sealed, as an app writes it: the keys each person
/// holds, and a new key with the first name after one is due.
struct Named {
    log: Log,
    key: NamesKey,
}

impl Named {
    fn found(owner: &Person) -> Self {
        Self::on(Log::found(owner), owner)
    }

    fn on(mut log: Log, owner: &Person) -> Self {
        let (key, id) = new_key(&owner.key);
        log.by(owner, naming(&id));
        Named { log, key }
    }

    fn keys(&self, given: NamesKey) -> NamesKeys {
        NamesKeys::of(&self.log.state, [given])
    }

    /// `change` as `author`'s app signs it, under a new key where one is due
    /// or `renew` asks for it.
    fn signed(&mut self, author: &Person, mut change: PbChange, renew: bool) -> Signed {
        let mut step = None;
        if renew || self.log.state.names_key_due {
            let held = self.keys(self.key);
            let (key, next) = next_step(&author.key, &self.log.state, &held);
            (self.key, step) = (key, Some(next));
        }
        seal_change(&mut change, &self.key, false);
        let entry = self.log.next(&author.key, change);
        match step {
            Some(step) => with_step(author, &entry, step),
            None => entry,
        }
    }

    /// Takes `entry` as a server takes a new one.
    fn take(&mut self, entry: Signed) {
        self.log.state.check_new(&entry).unwrap();
        check_lengths(&open_entry(&entry).unwrap().0, entry.body.len()).unwrap();
        self.log.state.apply(&entry).unwrap();
        self.log.entries.push(entry);
    }

    fn write(&mut self, author: &Person, change: PbChange) {
        let entry = self.signed(author, change, false);
        self.take(entry);
    }

    /// The channel names, as whoever was given `key` reads them.
    fn read(&self, key: NamesKey) -> Vec<String> {
        let shown = shown(&self.log.state, &self.keys(key));
        shown.channels.into_values().map(|c| c.name).collect()
    }
}

#[test]
fn a_name_written_after_someone_went_opens_with_no_key_they_held() {
    let (owner, bob) = (Person::new(), Person::new());
    let removed = sign_document(
        &bob.key,
        &DocumentContent {
            recovery: bob.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: vec![],
            revoked: vec![SigningKey::generate().public()],
            version: 2,
        },
    );
    let new_key = SigningKey::generate();
    let statement = sign_rotation(&bob.recovery, bob.id(), new_key.public(), 1000);
    let revoke = PbChange::RevokeInvite(pb::RevokeInvite {
        code_hash: invite_code_hash(b"link").to_vec(),
    });
    let update = PbChange::UpdateIdentity(pb::UpdateIdentity {
        document: Some(removed),
    });
    let gone = [
        ("kicked", &owner.key, kick(&bob)),
        ("banned", &owner.key, ban(&bob)),
        ("left", &bob.key, PbChange::Leave(pb::Leave {})),
        ("device removed", &bob.key, update),
        (
            "keys changed",
            &new_key,
            rotate(statement, bob.document_by(&new_key, 1)),
        ),
        ("link revoked", &owner.key, revoke),
        ("banned from outside", &owner.key, ban(&Person::new())),
    ];
    for (how, author, change) in gone {
        let mut n = Named::found(&owner);
        n.log.admit(&owner, &bob);
        n.log.by(&owner, invite(b"link", 0, 0));
        n.write(&owner, channel("before", 0));
        let theirs = n.key;
        n.log.try_key(author, change).unwrap();
        n.write(&owner, channel("after", 0));
        assert_eq!(n.read(theirs), ["before", PLACEHOLDER], "{how}");
        assert_eq!(n.read(n.key), ["before", "after"], "{how}");
        // One new key serves every name until the next one goes.
        let newest = n.key;
        n.write(&owner, channel("later", 0));
        assert_eq!(n.key, newest, "{how}");
    }
}

#[test]
fn whoever_is_banned_cannot_read_why() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut n = Named::found(&owner);
    n.log.admit(&owner, &bob);
    let theirs = n.key;
    let entry = n.signed(&owner, ban_for(&bob, "spam"), true);
    n.take(entry);
    let reason = |key| shown(&n.log.state, &n.keys(key)).bans[&bob.id()].clone();
    assert_eq!(
        (reason(theirs).as_str(), reason(n.key).as_str()),
        (PLACEHOLDER, "spam")
    );
    // They never held the key it named: the next name needs no other.
    assert!(!n.log.state.names_key_due);
}

fn ban_for(member: &Person, reason: &str) -> PbChange {
    PbChange::Ban(pb::Ban {
        member: member.id().to_vec(),
        reason: reason.into(),
        ..Default::default()
    })
}

#[test]
fn the_newest_key_opens_every_name_before_it() {
    let owner = Person::new();
    let mut n = Named::found(&owner);
    let mut given = Vec::new();
    for name in ["one", "two", "three", "four"] {
        let entry = n.signed(&owner, channel(name, 0), true);
        n.take(entry);
        given.push(n.key);
    }
    assert_eq!(n.read(n.key), ["one", "two", "three", "four"]);
    assert_eq!(n.read(given[1]), ["one", "two", PLACEHOLDER, PLACEHOLDER]);
    // Whoever was given each on its own keeps but the newest.
    let keys = NamesKeys::of(&n.log.state, given);
    assert_eq!(keys.roots(), [n.key]);
    assert_eq!(keys.newest(&n.log.state), Some(n.key));

    // A step whose older key doesn't open parts the names before it from
    // those after; the next writer who holds both keys joins them again.
    let (alone, mut step) = next_step(&owner.key, &n.log.state, &NamesKeys::default());
    step.older.push(pb::OlderKey {
        key_id: n.log.state.names_key_newest.unwrap().to_vec(),
        sealed: vec![7; 112],
    });
    let entry = n.log.next(&owner.key, channel("five", 0));
    n.take(with_step(&owner, &entry, step));
    let mut keys = NamesKeys::of(&n.log.state, [alone]);
    assert_eq!(keys.roots(), [alone]);
    assert!(keys.learn(&n.log.state, n.key));
    assert_eq!(keys.roots(), [alone, n.key]);
    assert_eq!(keys.newest(&n.log.state), Some(alone));
    let (joined, step) = next_step(&owner.key, &n.log.state, &keys);
    let entry = n.log.next(&owner.key, channel("six", 0));
    n.take(with_step(&owner, &entry, step));
    let all = ["one", "two", "three", "four", "five", "six"];
    assert_eq!(n.read(joined), all);
    assert!(NamesKeys::of(&n.log.state, [joined]).holds(&alone));
}

/// `entry`, by `author`, signed again with `step` in it.
fn with_step(author: &Person, entry: &Signed, step: pb::NamesKeyStep) -> Signed {
    let mut entry = open_entry(entry).unwrap().0;
    entry.names_key = Some(step);
    let body = entry.encode_to_vec();
    author.key.sign(Purpose::CommunityEntry, body)
}

#[test]
fn a_names_key_that_breaks_its_rules_is_refused_when_made_and_passed_over_in_replay() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut n = Named::found(&owner);
    n.log.admit(&owner, &bob);
    let good = next_step(&owner.key, &n.log.state, &n.keys(n.key)).1;
    let leave = PbChange::Leave(pb::Leave {});
    let named = |key_id: Vec<u8>| pb::NamesKeyStep {
        key_id,
        ..good.clone()
    };
    let mut many = good.clone();
    many.older = vec![good.older[0].clone(); MAX_OLDER + 1];
    let mut short = good.clone();
    short.older[0].key_id.pop();
    let first = n.log.state.names_key_id.unwrap();
    let again = key_id([9; 8], &n.key);
    let cases = [
        ("a short id", &owner, channel("a", 0), named(vec![1; 15])),
        ("no id", &owner, channel("a", 0), named(vec![])),
        ("too many older keys", &owner, channel("a", 0), many),
        ("a short older id", &owner, channel("a", 0), short),
        (
            "the key there is",
            &owner,
            channel("a", 0),
            named(first.into()),
        ),
        (
            "it by a new id",
            &owner,
            channel("a", 0),
            named(again.into()),
        ),
        ("someone leaving", &bob, leave, good.clone()),
    ];
    for (what, author, change, step) in cases {
        let plain = n.log.clone().next(&author.key, change);
        let stepped = with_step(author, &plain, step);
        n.log.state.check_new(&plain).unwrap();
        assert!(n.log.state.check_new(&stepped).is_err(), "{what}");
        let replayed = |entry: &Signed| {
            let mut c = n.log.state.clone();
            c.apply(entry).unwrap();
            c.head_hash = [0; 32];
            format!("{c:?}")
        };
        assert_eq!(replayed(&stepped), replayed(&plain), "{what}");
    }
    // By someone who wasn't a member before it, too.
    let carol = Person::new();
    n.log.by(&owner, invite(b"carol", 0, 0));
    let entry = n.log.next(&carol.key, join(&carol, b"carol"));
    let entry = with_step(&carol, &entry, good);
    assert!(n.log.state.check_new(&entry).is_err());
    n.log.state.apply(&entry).unwrap();
    assert!(n.log.state.names_steps.is_empty());
}

/// A server restored from a backup is given back what releases that know no
/// steps stored, a conversation's too.
#[test]
fn an_entry_whose_names_key_breaks_its_rules_is_still_given_back() {
    let owner = Person::new();
    for kind in [pb::SpaceKind::Community, pb::SpaceKind::Group] {
        let mut n = Named::on(Log::found_kind(&owner, kind), &owner);
        let entry = n.log.next(&owner.key, channel("a", 0));
        let entry = with_step(&owner, &entry, pb::NamesKeyStep::default());
        n.log.state.check_relayed(&entry, &owner.id()).unwrap();
        assert!(n.log.state.check_new(&entry).is_err());
    }
}

#[test]
fn a_ban_reason_carried_from_a_lost_side_stays_readable_under_the_key_named_there() {
    let (at_fork, [owner, bob, carol, _]) = community_kept_on_b();
    let mut n = Named::on(at_fork, &owner);
    let at_fork = n.log.clone();
    let mut new = at_fork.clone();
    let reports = vec![report(&at_fork, &owner, FAILOVER_AFTER_SECONDS)];
    let head = at_fork.state.head_sequence;
    new.by(&owner, failover("b.example", 7, head, reports));
    // An invite revoked there: its link may hold the key used here.
    let mut revoking = at_fork.clone();
    let code_hash = revoking.state.invites.keys().next().unwrap().to_vec();
    let revoke = PbChange::RevokeInvite(pb::RevokeInvite { code_hash });
    revoking.by(&owner, revoke);
    let mut with_revoked = new.clone();
    assert!(!with_revoked.state.names_key_due);
    let entries = after_fork(&revoking, &at_fork);
    with_revoked.by(&bob, PbChange::LostBranch(pb::LostBranch { entries }));
    assert!(with_revoked.state.names_key_due);

    let entry = n.signed(&owner, ban_for(&carol, "spam"), true);
    n.take(entry);
    let entries = after_fork(&n.log, &at_fork);
    new.by(&bob, PbChange::LostBranch(pb::LostBranch { entries }));
    let c = &new.state;
    // That key opens what it sealed there, and seals nothing written here.
    assert_eq!(c.names_key_newest, at_fork.state.names_key_newest);
    assert!(c.names_key_due);
    let shown = shown(c, &NamesKeys::of(c, [n.key]));
    assert_eq!(shown.bans[&carol.id()], "spam");
}

/// A link carries the key of the side that went on, which opens the names
/// written there.
#[test]
fn the_newest_key_held_is_the_logs_own_whatever_a_lost_side_named() {
    let (at_fork, [owner, bob, carol, _]) = community_kept_on_b();
    let mut lost = Named::on(at_fork, &owner);
    let at_fork = lost.log.clone();
    let mut new = Named {
        log: at_fork.clone(),
        key: lost.key,
    };
    let reports = vec![report(&at_fork, &owner, FAILOVER_AFTER_SECONDS)];
    let head = at_fork.state.head_sequence;
    new.log.by(&owner, failover("b.example", 7, head, reports));
    let entry = new.signed(&owner, channel("plans", 0), true);
    new.take(entry);
    let entry = lost.signed(&owner, ban_for(&carol, "spam"), true);
    lost.take(entry);
    let entries = after_fork(&lost.log, &at_fork);
    new.log
        .by(&bob, PbChange::LostBranch(pb::LostBranch { entries }));
    let c = &new.log.state;
    for given in [[lost.key, new.key], [new.key, lost.key]] {
        let mut keys = NamesKeys::of(c, given);
        assert_eq!(keys.newest(c), Some(new.key));
        // The next key opens both.
        let (key, step) = next_step(&owner.key, c, &keys);
        let entry = sign_entry_with(
            &owner.key,
            c.head_sequence + 1,
            Some(c.head_hash),
            c.head_time + 10,
            channel("next", 0),
            Some(step),
            Vec::new(),
        );
        let mut c = c.clone();
        c.check_new(&entry).unwrap();
        c.apply(&entry).unwrap();
        assert!(keys.learn(&c, key));
        assert_eq!(keys.roots(), [key]);
    }
}

/// Past [`identity::MAX_REVOKED`], a document's list of removed devices
/// grows no more.
#[test]
fn a_new_names_key_is_due_for_every_device_removed_however_many_went_before() {
    let owner = Person::new();
    let mut n = Named::found(&owner);
    let devices: Vec<SigningKey> = (0..3).map(|_| SigningKey::generate()).collect();
    let mut content = DocumentContent {
        recovery: owner.recovery.public(),
        address: Address::parse("someone@home.example").unwrap(),
        display_name: "Someone".into(),
        devices: devices
            .iter()
            .map(|d| identity::issue_device_certificate(&owner.key, d.public(), "", 1))
            .collect(),
        revoked: (0..identity::MAX_REVOKED)
            .map(|_| SigningKey::generate().public())
            .collect(),
        version: 2,
    };
    let update = |content: &DocumentContent| {
        PbChange::UpdateIdentity(pb::UpdateIdentity {
            document: Some(sign_document(&owner.key, content)),
        })
    };
    n.write(&owner, update(&content));
    n.write(&owner, channel("before", 0));
    assert!(!n.log.state.names_key_due);
    for device in &devices[..2] {
        identity::revoke_device(&mut content, &device.public());
        content.version += 1;
        n.log.by(&owner, update(&content));
        assert!(n.log.state.names_key_due);
        n.write(&owner, channel("after", 0));
        assert!(!n.log.state.names_key_due);
    }
    // One that only changes what it says of itself.
    content.display_name = "Else".into();
    content.version += 1;
    n.log.by(&owner, update(&content));
    assert!(!n.log.state.names_key_due);
}

#[test]
fn a_new_names_key_is_judged_as_at_its_entrys_own_time() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut n = Named::found(&owner);
    n.log.admit(&owner, &bob);
    let offered = offer(&n.log, &owner, bob.id());
    n.log.by(&owner, offered);
    let until = n.log.time + 100;
    n.log.by(&owner, time_out(&bob, until));
    let step = next_step(&bob.key, &n.log.state, &n.keys(n.key)).1;
    let takes = n.log.next(&bob.key, take_over(&owner));
    assert!(n.log.state.clone().apply(&takes).is_err());

    n.log.time = until + 1;
    let takes = n.log.next(&bob.key, take_over(&owner));
    let takes = with_step(&bob, &takes, step);
    n.log.state.check_new(&takes).unwrap();
    n.log.state.apply(&takes).unwrap();
    assert_eq!(n.log.state.names_steps.len(), 1);
}

#[test]
fn an_invites_preview_leads_from_the_newest_key_to_a_name_sealed_under_an_older_one() {
    let owner = Person::new();
    let mut n = Named::found(&owner);
    let rename = PbChange::SetCommunity(pb::SetCommunity {
        name: Some("Friends".into()),
        ..Default::default()
    });
    let entry = n.signed(&owner, rename, true);
    n.take(entry);
    let sealed = n.log.state.sealed_name.clone();
    let mut keys = vec![n.key];
    let shown =
        |n: &Named, key: &NamesKey| open_name(key, &sealed, &n.log.state.steps_to_name());
    assert!(n.log.state.steps_to_name().is_empty());
    assert_eq!(shown(&n, &n.key).as_deref(), Some("Friends"));
    for i in 0..3 {
        let entry = n.signed(&owner, channel(&format!("c{i}"), 0), true);
        n.take(entry);
        keys.push(n.key);
    }
    let steps = n.log.state.steps_to_name();
    assert_eq!(steps.len(), 3);
    assert!(steps.iter().all(|s| s.older.len() == 1));
    // A link from between, too; not one from before the name.
    for key in &keys {
        assert_eq!(shown(&n, key).as_deref(), Some("Friends"));
    }
    assert_eq!(open_name(&keys[3], &sealed, &[]), None);
    assert_eq!(shown(&n, &[7; 32]), None);
    let first = recover(&owner.key, &n.log.state.names_key_id.unwrap()).unwrap();
    assert_eq!(shown(&n, &first), None);
    // Steps a server made up lead nowhere.
    let mut made_up = steps.clone();
    made_up[1].older[0].sealed = seal(&[7; 32], Field::OlderKey, &[7; 32]);
    assert_eq!(open_name(&keys[3], &sealed, &made_up), None);
}

/// Opening the newest of 10,000 keys, and each one before it.
#[test]
#[ignore = "a measurement: run it with --release --nocapture"]
fn measure_10_000_names_keys() {
    let owner = Person::new();
    let mut n = Named::found(&owner);
    let mut held = n.keys(n.key);
    let mut time = n.log.time;
    for _ in 0..10_000 {
        let (key, step) = next_step(&owner.key, &n.log.state, &held);
        time += 10;
        let entry = sign_entry_with(
            &owner.key,
            n.log.state.head_sequence + 1,
            Some(n.log.state.head_hash),
            time,
            PbChange::SetCommunity(pb::SetCommunity::default()),
            Some(step),
            Vec::new(),
        );
        n.log.state.check_new(&entry).unwrap();
        n.log.state.apply(&entry).unwrap();
        held.learn(&n.log.state, key);
        n.key = key;
    }
    let started = std::time::Instant::now();
    let keys = n.keys(n.key);
    println!(
        "opened to {:?} in {:?}",
        keys.roots().len(),
        started.elapsed()
    );
    let started = std::time::Instant::now();
    let copy = n.log.state.clone();
    println!(
        "copied {} in {:?}",
        copy.names_steps.len(),
        started.elapsed()
    );
}
