use super::*;

use moose_identity::secrets::Secrets;
use moose_log::community::{
    EntryError, check_lengths, invite_code_hash, open_entry, sign_entry, sign_entry_with,
};
use moose_proto::v1::Signed;
use moose_proto::v1::community_entry::Change as PbChange;

use moose_log::testing::*;

const KEY: NamesKey = [3; 32];

fn held(key: NamesKey) -> NamesKeys {
    NamesKeys {
        keys: [(check(&key), key)].into(),
        roots: vec![key],
        sealed: BTreeMap::new(),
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
    let beside = seal_change(&mut change, &KEY, false);
    let once = change.clone();
    assert!(seal_change(&mut change, &KEY, false).is_empty());
    assert_eq!(change, once);
    let Change::CreateChannel(c) = change else {
        unreachable!()
    };
    assert_eq!(c.name, PLACEHOLDER);
    assert!(c.topic_hash.is_empty(), "an empty topic stays unsealed");
    // The entry has the hash alone, and the name goes beside it.
    assert_eq!(beside.len(), 1);
    assert_eq!(c.name_hash, hash_of(&beside[0]));
    assert_eq!(
        open_text(&KEY, Field::ChannelName, &beside[0]).as_deref(),
        Some("plans")
    );
}

/// Whoever isn't given a name holds its hash, and may guess what it says.
#[test]
fn the_hash_of_a_name_says_neither_what_it_is_nor_that_two_are_alike() {
    let hash = || {
        let mut change = Change::CreateChannel(pb::CreateChannel {
            name: "ok".into(),
            ..Default::default()
        });
        seal_change(&mut change, &KEY, false);
        let Change::CreateChannel(c) = change else {
            unreachable!()
        };
        c.name_hash
    };
    let (one, same) = (hash(), hash());
    assert_ne!(one, same);
    // Not even with the key, which every member has: the nonce is drawn, and
    // only whoever is given the name learns it.
    assert_ne!(one, hash_of(&seal(&KEY, Field::ChannelName, b"ok")));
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
fn a_names_key_is_derived_again_only_from_the_secrets_that_named_it() {
    let secrets = Secrets::generate();
    let (key, id) = new_key(secrets.newest());
    assert!(names(&id, &key));
    assert_eq!(recover(&secrets, &id), Some(key));
    // By the newer secrets too, which hold the ones before.
    assert_eq!(recover(&secrets.renewed(), &id), Some(key));
    assert_eq!(recover(&Secrets::generate(), &id), None);
    // Each naming draws its own salt, so its own key.
    let (other, other_id) = new_key(secrets.newest());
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
    let (key, id) = new_key(owner.secrets.newest());
    let mut found = PbChange::Found(pb::Found {
        name: "Friends".into(),
        steps: owner.state.signed(),
        names_key_id: id.to_vec(),
        ..Default::default()
    });
    seal_change(&mut found, &key, false);
    let first = sign_entry(owner.signer(), 0, None, 1000, found);
    let (state, _) = Community::found(&first).unwrap();
    let mut log = Log {
        entries: vec![first],
        state,
        time: 1000,
    };
    log.admit(&owner, &bob);
    let mut beside = Vec::new();
    let mut sealed = |log: &mut Log, mut change: PbChange| {
        beside.extend(seal_change(&mut change, &key, false));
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
    let mut named = PbChange::SetNickname(pb::SetNickname {
        member: bob.id().to_vec(),
        nickname: "B".into(),
        ..Default::default()
    });
    seal_change(&mut named, &key, false);
    log.by(&owner, named.clone());
    assert!(matches!(
        log.try_by(&owner, named),
        Err(EntryError::Invalid("the name changes nothing"))
    ));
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
    let shown = shown(c, &holding(c, NamesKeys::of(c, [key]), &beside));
    assert_eq!(shown.name, "Friends");
    assert_eq!(shown.channels[&channel].name, "plans");
    assert_eq!(shown.channels[&channel].topic, "the trip");
    assert_eq!(shown.members[&bob.id()].nickname, "B");
    assert!(shown.roles.values().any(|r| r.name == "Mods"));
    // Another key, or none: placeholders, plain names still shown.
    for other in [None, Some(new_key(owner.secrets.newest()).0)] {
        let unread = super::shown(c, &holding(c, NamesKeys::of(c, other), &beside));
        assert_eq!(unread.channels[&channel].name, PLACEHOLDER);
        assert!(unread.roles.values().any(|r| r.name == "Mods"));
    }
    // With the key but without the name, which wasn't given.
    let unseen = super::shown(c, &NamesKeys::of(c, [key]));
    assert_eq!(unseen.channels[&channel].name, PLACEHOLDER);
    assert_eq!(unseen.name, "Friends");
}

#[test]
fn the_first_names_key_is_named_once() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    assert_eq!(log.state.names_key_id, None);
    let (first, second) = (
        new_key(owner.secrets.newest()).1,
        new_key(owner.secrets.newest()).1,
    );
    log.by(&owner, naming(&first));
    log.by(&owner, naming(&second));
    assert_eq!(log.state.names_key_id, Some(first));
    assert_eq!(log.state.names_key_newest, Some(first));
}

/// `keys` with those of the names `beside` that `log` holds the hashes of.
fn holding(log: &Community, mut keys: NamesKeys, beside: &[Vec<u8>]) -> NamesKeys {
    for place in log.named_places() {
        let hashes = log.hashes_at(place);
        let here = |sealed: &&Vec<u8>| hashes.iter().any(|(_, h)| *h == hash_of(sealed));
        for sealed in beside.iter().filter(here) {
            keys.keep(place, sealed.clone());
        }
    }
    keys
}

/// A log whose names are sealed, as an app writes it: the keys each person
/// holds, and a new key with the first name after one is due.
struct Named {
    log: Log,
    key: NamesKey,
    /// The names that went beside its entries.
    beside: Vec<Vec<u8>>,
}

impl Named {
    fn found(owner: &Person) -> Self {
        Self::on(Log::found(owner), owner)
    }

    fn on(mut log: Log, owner: &Person) -> Self {
        let (key, id) = new_key(owner.secrets.newest());
        log.by(owner, naming(&id));
        let beside = Vec::new();
        Named { log, key, beside }
    }

    fn keys(&self, given: NamesKey) -> NamesKeys {
        let log = &self.log.state;
        holding(log, NamesKeys::of(log, [given]), &self.beside)
    }

    /// `change` as `author`'s app signs it, under a new key where one is due
    /// or `renew` asks for it.
    fn signed(&mut self, author: &Person, mut change: PbChange, renew: bool) -> Signed {
        let mut step = None;
        if renew || self.log.state.names_key_due {
            let held = self.keys(self.key);
            let (key, next) = next_step(author.secrets.newest(), &self.log.state, &held);
            (self.key, step) = (key, Some(next));
        }
        let beside = seal_change(&mut change, &self.key, false);
        self.beside.extend(beside);
        let at = self.log.time + 10;
        let asks = self.log.state.needs_second(&author.id(), &change, at);
        let way = asks.then_some(&author.password);
        let entry = self.log.next_with(author.signer(), way, change);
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
        shown.channels.values().map(|c| c.name.clone()).collect()
    }
}

#[test]
fn a_name_written_after_someone_went_opens_with_no_key_they_held() {
    let (owner, mut bob) = (Person::new(), Person::new());
    let phone = bob.add_device();
    let mut without = bob.clone();
    without.remove(&phone.public());
    let mut signed_out = bob.clone();
    signed_out.take(bob.draft(&phone, None, |draft| draft.remove(&phone.public())));
    let mut back = bob.clone();
    back.come_back();
    let revoke = PbChange::RevokeInvite(pb::RevokeInvite {
        code_hash: invite_code_hash(b"link").to_vec(),
    });
    let gone = [
        ("kicked", owner.signer(), kick(&bob)),
        ("banned", owner.signer(), ban(&bob)),
        ("left", bob.signer(), PbChange::Leave(pb::Leave {})),
        ("device removed", without.signer(), steps(&without, 2)),
        ("device signed out", owner.signer(), steps(&signed_out, 2)),
        ("all devices changed", back.signer(), steps(&back, 2)),
        ("link revoked", owner.signer(), revoke),
        ("banned from outside", owner.signer(), ban(&Person::new())),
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
    let (alone, mut step) = next_step(owner.secrets.newest(), &n.log.state, &NamesKeys::default());
    step.older.push(pb::OlderKey {
        key_id: n.log.state.names_key_newest.unwrap().to_vec(),
        sealed: vec![7; 112],
    });
    let entry = n.log.next(owner.signer(), channel("five", 0));
    n.take(with_step(&owner, &entry, step));
    let mut keys = NamesKeys::of(&n.log.state, [alone]);
    assert_eq!(keys.roots(), [alone]);
    assert!(keys.learn(&n.log.state, n.key));
    assert_eq!(keys.roots(), [alone, n.key]);
    assert_eq!(keys.newest(&n.log.state), Some(alone));
    let (joined, step) = next_step(owner.secrets.newest(), &n.log.state, &keys);
    let entry = n.log.next(owner.signer(), channel("six", 0));
    n.take(with_step(&owner, &entry, step));
    let all = ["one", "two", "three", "four", "five", "six"];
    assert_eq!(n.read(joined), all);
    assert!(NamesKeys::of(&n.log.state, [joined]).holds(&alone));
}

/// `entry`, by `author`, signed again with `step` in it.
#[test]
fn a_names_key_that_breaks_its_rules_is_refused_when_made_and_passed_over_in_replay() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut n = Named::found(&owner);
    n.log.admit(&owner, &bob);
    let good = next_step(owner.secrets.newest(), &n.log.state, &n.keys(n.key)).1;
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
        let plain = n.log.clone().next(author.signer(), change);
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
    let entry = n.log.next(carol.signer(), join(&carol, b"carol"));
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
        let entry = n.log.next(owner.signer(), channel("a", 0));
        let entry = with_step(&owner, &entry, pb::NamesKeyStep::default());
        n.log.state.check_relayed(&entry, &owner.id()).unwrap();
        assert!(n.log.state.check_new(&entry).is_err());
    }
}

/// Whoever holds a removed device has the key that was there.
#[test]
fn a_new_names_key_is_due_for_every_device_removed_however_many_went_before() {
    let mut owner = Person::new();
    let mut n = Named::found(&owner);
    n.write(&owner, channel("before", 0));
    let bring = |n: &mut Named, owner: &Person, due: bool| {
        let held = n.log.state.account(&owner.id()).unwrap().steps().len();
        n.log.by(owner, steps(owner, held));
        assert_eq!(n.log.state.names_key_due, due);
    };
    for _ in 0..30 {
        let device = owner.add_device();
        bring(&mut n, &owner, false);
        owner.remove(&device.public());
        bring(&mut n, &owner, true);
        n.write(&owner, channel("after", 0));
        assert!(!n.log.state.names_key_due);
    }
    // Steps that take no device off.
    owner.step();
    bring(&mut n, &owner, false);
    owner.renew(&[]);
    bring(&mut n, &owner, false);
}

#[test]
fn a_new_names_key_is_judged_as_at_its_entrys_own_time() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut n = Named::found(&owner);
    n.log.admit(&owner, &bob);
    n.log.by(&owner, offer(bob.id()));
    let until = n.log.time + 100;
    n.log.by(&owner, time_out(&bob, until));
    let step = next_step(bob.secrets.newest(), &n.log.state, &n.keys(n.key)).1;
    let takes = n.log.next(bob.signer(), take_over(&owner));
    assert!(n.log.state.clone().apply(&takes).is_err());

    n.log.time = until + 1;
    let takes = n.log.next(bob.signer(), take_over(&owner));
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
    let shown = |n: &Named, key: &NamesKey| open_name(key, &sealed, &n.log.state.steps_to_name());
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
    let first = recover(&owner.secrets, &n.log.state.names_key_id.unwrap()).unwrap();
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
    for i in 0..10_000 {
        let (key, step) = next_step(owner.secrets.newest(), &n.log.state, &held);
        time += 10;
        let entry = sign_entry_with(
            owner.signer(),
            n.log.state.head_sequence + 1,
            Some(n.log.state.head_hash),
            time,
            PbChange::SetCommunity(pb::SetCommunity::default()),
            Some(step),
        );
        n.log.state.check_new(&entry).unwrap();
        n.log.state.apply(&entry).unwrap();
        assert_eq!(n.log.state.names_steps.len(), i + 1);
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

#[test]
fn tag_names_are_sealed_and_open_again() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    let forum = log
        .by(
            &owner,
            PbChange::CreateChannel(pb::CreateChannel {
                name: "ideas".into(),
                forum: true,
                ..Default::default()
            }),
        )
        .sequence;
    let tag = |id, name: &str| pb::ForumTag {
        id,
        name: name.into(),
        name_hash: Vec::new(),
    };
    let mut change = Change::EditChannel(pb::EditChannel {
        channel: forum,
        tags: Some(pb::ForumTags {
            tags: vec![tag(1, "bug"), tag(2, "question")],
        }),
        ..Default::default()
    });
    assert!(writes_name(&change, true));
    let beside = seal_change(&mut change, &KEY, true);
    let Change::EditChannel(edit) = &change else {
        unreachable!()
    };
    for (tag, sealed) in edit.tags.as_ref().unwrap().tags.iter().zip(&beside) {
        assert_eq!(tag.name, PLACEHOLDER);
        assert_eq!(tag.name_hash, hash_of(sealed));
        assert_eq!(open_text(&KEY, Field::ChannelName, sealed), None);
    }
    log.by(&owner, change);
    // Those of both tags, and the owner's own.
    let with = holding(&log.state, held(KEY), &beside);
    assert_eq!(names_under(&log.state, &with).len(), 3);
    let names = |keys: &NamesKeys| {
        let channel = &shown(&log.state, keys).channels[&forum];
        channel
            .tags
            .iter()
            .map(|t| t.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&with), ["bug", "question"]);
    assert_eq!(names(&NamesKeys::default()), [PLACEHOLDER; 2]);
}

/// The server holds the rules and reads none of them, not how many there are
/// nor that there are none any more.
#[test]
fn automod_rules_are_sealed() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut n = Named::found(&owner);
    n.log.admit(&owner, &bob);
    let rule = |term: &str| pb::AutomodRule {
        name: "Quokka talk".into(),
        trigger: Some(pb::automod_rule::Trigger::Keywords(pb::Keywords {
            terms: vec![term.into()],
            allow: vec![],
        })),
        ..Default::default()
    };
    let set = |rules: Vec<pb::AutomodRule>| {
        PbChange::SetCommunity(pb::SetCommunity {
            automod: Some(pb::AutomodRules { rules }),
            ..Default::default()
        })
    };
    let mut lengths = BTreeSet::new();
    for rules in [vec![rule("zyzzyva")], vec![rule("other"); 10], vec![]] {
        assert!(writes_name(&set(rules.clone()), true));
        n.write(&owner, set(rules.clone()));
        let entry = n.log.entries.last().unwrap();
        for word in ["zyzzyva", "Quokka"] {
            let mut bytes = entry.body.windows(word.len());
            assert!(!bytes.any(|held| held == word.as_bytes()), "{word}");
        }
        lengths.insert(entry.body.len());
        let c = &n.log.state;
        assert_eq!(c.automod, None, "the replay opens nothing");
        let opened = shown(c, &n.keys(n.key));
        assert_eq!(opened.automod, Some(rules.clone()));
        let of = |text| {
            let matched = c.automod_match(&rules, &bob.id(), 1, text);
            matched.map(str::to_owned)
        };
        let hits = rules.first().is_some_and(|r| *r == rule("zyzzyva"));
        assert_eq!(of("a zyzzyva!"), hits.then(|| "Quokka talk".to_owned()));
        // Nobody who holds another key reads them.
        assert_eq!(shown(c, &NamesKeys::default()).automod, None);
    }
    assert_eq!(lengths.len(), 1, "their length tells nothing");

    // Whoever seals more than may be is passed over by every app.
    let many = pb::AutomodRules {
        rules: vec![rule("other"); 11],
    };
    let sealed = seal(&n.key, Field::Automod, &many.encode_to_vec());
    assert_eq!(open_automod(&n.keys(n.key), &sealed), None);
}
