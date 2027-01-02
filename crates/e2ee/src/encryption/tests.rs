use openmls_traits::signatures::Signer as _;
use std::time::{SystemTime, UNIX_EPOCH};

use super::spoiling::Spoiling;
use super::*;
use moose_identity::testing::Person;
use moose_log::community::{Applied, sign_approved, sign_entry};
use moose_log::testing::steps;
use moose_mls_wire::encryption::leaf_key;
use moose_proto::v1::community_entry::Change;
use openmls_traits::OpenMlsProvider;

/// A person's device as the groups know it.
trait InGroups {
    fn device_key(&self) -> PublicKey;
    fn device(&self) -> Device;
}

impl InGroups for Person {
    fn device_key(&self) -> PublicKey {
        self.device.public()
    }

    fn device(&self) -> Device {
        device_of(&self.device, self.id())
    }
}

/// The device whose key is `key`, which names `account` as its own.
fn device_of(key: &SigningKey, account: PublicKey) -> Device {
    Device::new(SigningKey::from_seed(&key.to_seed()), account).unwrap()
}

struct Log {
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
        Log { state, time: 1000 }
    }

    fn by(&mut self, author: &Person, change: Change) -> Applied {
        self.time += 10;
        let (next, head) = (self.state.head_sequence + 1, Some(self.state.head_hash));
        let asks = self.state.needs_second(&author.id(), &change, self.time);
        let way = asks.then_some((&author.password, &self.state.root_hash));
        let signed = sign_approved(author.signer(), way, next, head, self.time, change, None);
        self.state.apply(&signed).unwrap()
    }

    /// Whether the log would take `change` by `author` next.
    fn accepts(&self, author: &Person, change: &Change) -> bool {
        let signed = sign_entry(
            author.signer(),
            self.state.head_sequence + 1,
            Some(self.state.head_hash),
            self.time + 10,
            change.clone(),
        );
        self.state.clone().apply(&signed).is_ok()
    }

    fn admit(&mut self, owner: &Person, person: &Person) {
        let code = person.id().to_vec();
        self.by(
            owner,
            Change::CreateInvite(pb::CreateInvite {
                code_hash: moose_log::community::invite_code_hash(&code).to_vec(),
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

    /// The id of a new text channel.
    fn channel(&mut self, owner: &Person) -> Id {
        self.by(
            owner,
            Change::CreateChannel(pb::CreateChannel {
                forum: false,
                sealed_name: Default::default(),
                sealed_topic: Default::default(),
                kind: pb::ChannelKind::Text as i32,
                name: "general".into(),
                category: 0,
                topic: String::new(),
                position: 0,
                ..Default::default()
            }),
        );
        *self.state.channels.keys().max().unwrap()
    }

    fn readers(&self, channel: Id) -> Readers {
        Readers::of_channel(&self.state, channel, &|_| None)
    }
}

fn text(body: &str) -> pb::Content {
    pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            thread: 0,
            thread_hash: vec![],
            title: String::new(),
            body: body.into(),
            ..Default::default()
        })),
    }
}

fn body(opened: &Opened) -> &str {
    match &opened.content.kind {
        Some(pb::content::Kind::Text(t)) => &t.body,
        other => panic!("expected text, got {other:?}"),
    }
}

fn deny_everyone(channel: Id, deny: Permissions) -> Change {
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(pb::set_overwrite::Subject::Role(
            moose_log::community::EVERYONE,
        )),
        allow: 0,
        deny: deny.0,
    })
}

/// A channel group of the owner and `others`, each joined from the
/// owner's welcome; returns the owner's group and theirs.
fn group_of(
    owner: &Person,
    others: &[&Person],
    readers: &Readers,
) -> (Device, Group, Vec<(Device, Group)>) {
    let owner_device = owner.device();
    let mut group = owner_device.create_group(1, 0, readers.head).unwrap();
    let devices: Vec<Device> = others.iter().map(|p| p.device()).collect();
    let packages: BTreeMap<PublicKey, Vec<u8>> = devices
        .iter()
        .map(|d| (d.device_key(), d.key_package().unwrap()))
        .collect();
    let Some(commit) = owner_device
        .reconcile(&mut group, readers, &|d| packages.get(d).cloned(), false)
        .unwrap()
    else {
        assert!(others.is_empty(), "a commit adding the others");
        return (owner_device, group, vec![]);
    };
    group.merge_own_commit(&owner_device).unwrap();
    let joined = devices
        .into_iter()
        .map(|d| {
            let g = d
                .join_at(
                    commit.welcome.as_ref().unwrap(),
                    commit.tree.as_deref().unwrap(),
                    commit_head_hint(&commit.commit),
                    |_| Ok(readers.clone()),
                )
                .unwrap();
            (d, g)
        })
        .collect();
    (owner_device, group, joined)
}

// -- Readers ------------------------------------------------------------------

#[test]
fn readers_are_the_devices_of_members_who_may_view_and_history_needs_its_permission() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    assert_eq!(readers.devices.len(), 3);
    assert_eq!(readers.devices[&bob.device_key()], bob.id());
    assert_eq!(readers.history.len(), 3);
    assert_eq!(readers.head, Head::of(&log.state));

    log.by(
        &owner,
        deny_everyone(channel, Permissions::READ_MESSAGE_HISTORY),
    );
    let readers = log.readers(channel);
    assert_eq!(readers.devices.len(), 3);
    assert_eq!(readers.history, BTreeSet::from([owner.id()]));

    log.by(
        &owner,
        Change::Kick(pb::Kick {
            member: carol.id().to_vec(),
            ..Default::default()
        }),
    );
    let readers = log.readers(channel);
    assert!(!readers.devices.contains_key(&carol.device_key()));

    // The devices of a newer chain replace the joined one's.
    let replacement = SigningKey::generate().public();
    let readers = Readers::of_channel(&log.state, channel, &|id| {
        (*id == bob.id()).then(|| vec![replacement])
    });
    assert_eq!(readers.devices.get(&replacement), Some(&bob.id()));
    assert!(!readers.devices.contains_key(&bob.device_key()));
}

#[test]
fn a_device_the_log_took_off_is_no_reader() {
    let (owner, mut bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let phone = bob.add_device().public();
    log.by(&bob, steps(&bob, 1));
    assert_eq!(log.readers(channel).devices.get(&phone), Some(&bob.id()));
    bob.remove(&phone);
    log.by(&bob, steps(&bob, 2));
    let readers = log.readers(channel);
    assert!(
        !readers.devices.contains_key(&phone),
        "the removed device reads no more"
    );
    assert_eq!(readers.devices.get(&bob.device_key()), Some(&bob.id()));
}

// -- Groups -------------------------------------------------------------------

#[test]
fn members_added_by_the_log_exchange_messages_signed_by_their_devices() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, owner_group, mut joined) = group_of(&owner, &[&bob], &readers);
    let (bob_device, bob_group) = joined.pop().unwrap();
    assert_eq!(owner_group.epoch(), bob_group.epoch());
    assert_eq!(bob_group.head(), Some(readers.head));
    assert_eq!(bob_group.members().len(), 2);

    let sealed = owner_device
        .seal(&owner_group, text("hi bob"), None, 5000)
        .unwrap();
    let opened = bob_group.open(&sealed).unwrap();
    assert_eq!(body(&opened), "hi bob");
    assert_eq!(
        (opened.identity, opened.device),
        (owner.id(), owner.device_key())
    );
    assert_eq!(opened.sent_at, 5000);

    let reply = bob_device.seal(&bob_group, text("hi"), None, 5001).unwrap();
    assert_eq!(owner_group.open(&reply).unwrap().identity, bob.id());

    // A group with nothing to change makes no commit.
    let mut owner_group = owner_group;
    assert!(
        owner_device
            .reconcile(&mut owner_group, &readers, &|_| None, false)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_welcome_listing_a_device_the_log_does_not_entitle_is_refused() {
    let (owner, bob, mallory) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    // The owner's device adds a stranger by claiming readers the log
    // does not give.
    let mut forged = log.readers(channel);
    forged.devices.insert(mallory.device_key(), mallory.id());
    let owner_device = owner.device();
    let mut group = owner_device.create_group(1, 0, forged.head).unwrap();
    let (bob_device, mallory_device) = (bob.device(), mallory.device());
    let packages = BTreeMap::from([
        (bob.device_key(), bob_device.key_package().unwrap()),
        (mallory.device_key(), mallory_device.key_package().unwrap()),
    ]);
    let commit = owner_device
        .reconcile(&mut group, &forged, &|d| packages.get(d).cloned(), false)
        .unwrap()
        .unwrap();
    let honest = log.readers(channel);
    let refused = bob_device.join_at(
        commit.welcome.as_ref().unwrap(),
        commit.tree.as_deref().unwrap(),
        commit_head_hint(&commit.commit),
        |_| Ok(honest.clone()),
    );
    assert_eq!(refused.err(), Some(EncryptionError::NotEntitled));
}

/// Opening a welcome uses up the key package it was made with, before
/// anything is known of the head it names. Where the log only isn't there yet,
/// or is another side's of a split, the same welcome has to let this device in
/// later, also after a restart; every other refusal is final.
#[test]
fn a_welcome_refused_for_a_log_behind_opens_once_the_log_is_there() {
    type Answer = Result<Readers, EncryptionError>;
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let owner_device = owner.device();
    let mut behind = readers.clone();
    behind.head.sequence -= 1;
    let mut elsewhere = readers.clone();
    elsewhere.head.hash = [7; 32];
    let mut without_owner = readers.clone();
    without_owner.devices.remove(&owner.device_key());
    let honest = || Ok(readers.clone());

    for restarted in [false, true] {
        // What the log answers first, how that is refused, and whether the
        // same welcome opens after it.
        let unknown = || EncryptionError::UnknownHead;
        let left_out = EncryptionError::NotEntitled;
        let cases: [(&str, Answer, EncryptionError, bool); 4] = [
            ("no entry yet", Err(unknown()), unknown(), true),
            ("an older head", Ok(behind.clone()), unknown(), true),
            ("another entry", Ok(elsewhere.clone()), unknown(), true),
            ("not entitled", Ok(without_owner.clone()), left_out, false),
        ];
        for (case, first, error, opens) in cases {
            let mut bob_device = bob.device();
            let (_, commit, _) = adding(&owner_device, &[&bob_device], &readers);
            owner_device.forget_group(&group_id(1, 0));
            let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
            let hint = commit_head_hint(&commit.commit);
            let held = |device: &Device| device.packages().unwrap().len();
            let refused = bob_device.join_at(&welcome, &tree, hint, |_| first);
            assert_eq!(refused.err(), Some(error), "{case}");
            if restarted {
                let store = bob_device.export_store();
                bob_device = bob.device();
                bob_device.import_store(store);
            }
            assert_eq!(held(&bob_device), usize::from(opens), "{case}");
            let again = bob_device.join_at(&welcome, &tree, hint, |_| honest());
            let expected = (!opens).then_some(EncryptionError::NotWelcomed);
            assert_eq!(again.err(), expected, "{case}");
            // Once it let the device in, the package is gone.
            assert_eq!(held(&bob_device), 0, "{case}");
        }
    }

    // Refused before the log is asked: another commit's tree, none, and a
    // group of this id that this device still holds.
    let not_asked = |_| -> Answer { panic!("asked the log") };
    let bob_device = bob.device();
    for case in ["another tree", "no tree", "the group is here"] {
        let (_, commit, _) = adding(&owner_device, &[&bob_device], &readers);
        owner_device.forget_group(&group_id(1, 0));
        let (_, other, _) = adding(&owner_device, &[&bob.device()], &readers);
        owner_device.forget_group(&group_id(1, 0));
        let hint = commit_head_hint(&commit.commit);
        let (welcome, right) = (commit.welcome.unwrap(), commit.tree.unwrap());
        let tree = match case {
            "another tree" => other.tree.unwrap(),
            "no tree" => vec![],
            _ => right.clone(),
        };
        if case == "the group is here" {
            bob_device.create_group(1, 0, readers.head).unwrap();
        }
        let refused = bob_device.join_at(&welcome, &tree, hint, not_asked);
        assert!(refused.is_err(), "{case}");
        bob_device.forget_group(&group_id(1, 0));
        let again = bob_device.join_at(&welcome, &right, hint, |_| honest());
        assert_eq!(again.err(), Some(EncryptionError::NotWelcomed), "{case}");
    }

    // Of two welcomes made with one package, the second opens where the first
    // named an entry that isn't here.
    let package = bob_device.key_package().unwrap();
    let [first, second] = [1, 2].map(|channel| {
        let mut group = owner_device.create_group(channel, 0, readers.head).unwrap();
        let made = |_: &PublicKey| Some(package.clone());
        let commit = owner_device.reconcile(&mut group, &readers, &made, false);
        let commit = commit.unwrap().unwrap();
        owner_device.forget_group(&group_id(channel, 0));
        (commit.welcome.unwrap(), commit.tree.unwrap())
    });
    let refused = bob_device.join(&first.0, &first.1, |_| Err(EncryptionError::UnknownHead));
    assert_eq!(refused.err(), Some(EncryptionError::UnknownHead));
    (bob_device.join(&second.0, &second.1, |_| honest())).unwrap();
    let again = bob_device.join(&first.0, &first.1, |_| honest());
    assert_eq!(again.err(), Some(EncryptionError::NotWelcomed));

    // Where the entry never comes, the package goes with those of its time.
    let bob_device = bob.device();
    spoiling::PACKAGES_MADE_AGO.set(1_000);
    let (_, commit, _) = adding(&owner_device, &[&bob_device], &readers);
    owner_device.forget_group(&group_id(1, 0));
    let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
    let refused = bob_device.join(&welcome, &tree, |_| Err(EncryptionError::UnknownHead));
    assert_eq!(refused.err(), Some(EncryptionError::UnknownHead));
    for ago in [500, 0] {
        spoiling::PACKAGES_MADE_AGO.set(ago);
        bob_device.last_resort_key_package().unwrap();
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    assert_eq!(bob_device.forget_packages(1, 0, now.as_secs()), Ok(1));
    let again = bob_device.join(&welcome, &tree, |_| honest());
    assert_eq!(again.err(), Some(EncryptionError::NotWelcomed));

    // What isn't a welcome or a tree at all takes nothing.
    let bob_device = bob.device();
    let (_, commit, _) = adding(&owner_device, &[&bob_device], &readers);
    let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
    let hint = commit_head_hint(&commit.commit);
    for (welcome, tree) in [(&tree, &tree), (&welcome, &welcome)] {
        let refused = bob_device.join_at(welcome, tree, hint, |_| honest());
        assert_eq!(refused.err(), Some(EncryptionError::Malformed));
    }
    (bob_device.join_at(&welcome, &tree, hint, |_| honest())).unwrap();
}

/// Whoever is let into a channel's group learns the names keys with that, and
/// nobody else does by what is sent.
#[test]
fn a_welcome_tells_the_names_keys_to_those_it_adds() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (first, newest) = ([5; 32], [6; 32]);
    for carried in [None, Some(newest)] {
        let (mut owner_device, bob_device) = (owner.device(), bob.device());
        owner_device.carry_names_key(first);
        owner_device.carry_newest_names_key(carried);
        let mut group = owner_device.create_group(1, 0, readers.head).unwrap();
        let package = bob_device.key_package().unwrap();
        let commit = owner_device
            .reconcile(&mut group, &readers, &|_| Some(package.clone()), false)
            .unwrap()
            .unwrap();
        let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
        for sent in [&commit.commit, &welcome, &tree] {
            for key in [first, newest] {
                assert!(!sent.windows(32).any(|w| w == key));
            }
        }
        let hint = commit_head_hint(&commit.commit);
        let joined = bob_device.join_at(&welcome, &tree, hint, |_| Ok(readers.clone()));
        let mut joined = joined.unwrap();
        let told = joined.take_names_keys();
        let told = told.map(|t| (t.by, t.first, t.newest));
        assert_eq!(told, Some((owner.id(), Some(first), carried)));
        assert!(joined.take_names_keys().is_none(), "once");
    }
}

/// 0.10.0 joins by such a welcome with this very call.
#[test]
fn a_welcome_that_tells_names_keys_is_joined_by_apps_that_know_of_none() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (mut owner_device, bob_device) = (owner.device(), bob.device());
    owner_device.carry_names_key([5; 32]);
    owner_device.carry_newest_names_key(Some([6; 32]));
    let (group, commit, _) = adding(&owner_device, &[&bob_device], &readers);
    let welcome = MlsMessageIn::tls_deserialize_exact(commit.welcome.unwrap()).unwrap();
    let MlsMessageBodyIn::Welcome(welcome) = welcome.extract() else {
        panic!("a welcome");
    };
    let tree = RatchetTreeIn::tls_deserialize_exact(commit.tree.unwrap()).unwrap();
    let config = MlsGroupJoinConfig::builder()
        .use_ratchet_tree_extension(false)
        .build();
    let provider = &bob_device.provider;
    let staged = StagedWelcome::new_from_welcome(provider, &config, welcome, Some(tree)).unwrap();
    let joined = staged.into_group(provider).unwrap();
    assert_eq!((joined.members().count(), group.members().len()), (2, 1));
}

#[test]
fn a_commit_adding_a_device_the_receivers_replay_does_not_entitle_is_refused() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut owner_group, mut joined) = group_of(&owner, &[&bob], &readers);
    let (bob_device, mut bob_group) = joined.pop().unwrap();
    let epoch = bob_group.epoch();

    // The owner's device claims carol may read, though the log says not.
    let mut forged = readers.clone();
    forged.devices.insert(carol.device_key(), carol.id());
    let package = carol.device().key_package().unwrap();
    let commit = owner_device
        .reconcile(&mut owner_group, &forged, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    let mut wrong_by = None;
    let judged = |_| Ok(readers.clone());
    let refused = bob_device.judge_commit(&mut bob_group, &commit.commit, judged, &mut wrong_by);
    assert_eq!(refused, Err(EncryptionError::NotEntitled));
    assert_eq!(wrong_by, Some(owner.id()));
    assert_eq!(bob_group.epoch(), epoch);
}

#[test]
fn a_removed_device_reads_nothing_sealed_after_its_removal() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut owner_group, mut joined) = group_of(&owner, &[&bob, &carol], &readers);
    let (carol_device, mut carol_group) = joined.pop().unwrap();
    let (bob_device, mut bob_group) = joined.pop().unwrap();

    log.by(
        &owner,
        Change::Kick(pb::Kick {
            member: bob.id().to_vec(),
            ..Default::default()
        }),
    );
    let after = log.readers(channel);
    let commit = owner_device
        .reconcile(&mut owner_group, &after, &|_| None, false)
        .unwrap()
        .unwrap();
    assert!(commit.welcome.is_none());
    owner_group.merge_own_commit(&owner_device).unwrap();
    carol_device
        .process_commit(&mut carol_group, &commit.commit, |_| Ok(after.clone()))
        .unwrap();
    // Bob's own replay may lag; he applies his removal either way.
    bob_device
        .process_commit(&mut bob_group, &commit.commit, |_| Ok(after.clone()))
        .unwrap();
    assert!(!bob_group.is_active());
    assert_eq!(owner_group.members().len(), 2);
    assert_eq!(carol_group.head(), Some(after.head));

    let secret = owner_device
        .seal(&owner_group, text("after bob"), None, 6000)
        .unwrap();
    assert_eq!(body(&carol_group.open(&secret).unwrap()), "after bob");
    assert_eq!(
        bob_group.open(&secret).unwrap_err(),
        EncryptionError::NoEpochKey(owner_group.epoch())
    );
}

#[test]
fn a_commit_that_keeps_a_device_the_log_removed_is_refused() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut owner_group, mut joined) = group_of(&owner, &[&bob, &carol], &readers);
    let (carol_device, mut carol_group) = joined.pop().unwrap();

    log.by(
        &owner,
        Change::Kick(pb::Kick {
            member: bob.id().to_vec(),
            ..Default::default()
        }),
    );
    let after = log.readers(channel);
    // The owner's device commits the new head but keeps bob.
    let mut stale = after.clone();
    stale.devices.insert(bob.device_key(), bob.id());
    let commit = owner_device
        .reconcile(&mut owner_group, &stale, &|_| None, false)
        .unwrap()
        .unwrap();
    let refused =
        carol_device.process_commit(&mut carol_group, &commit.commit, |_| Ok(after.clone()));
    assert_eq!(refused, Err(EncryptionError::NotEntitled));
}

// -- Messages -----------------------------------------------------------------

#[test]
fn a_changed_misdirected_or_misattributed_envelope_does_not_open() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, owner_group, mut joined) = group_of(&owner, &[&bob], &readers);
    let (_, bob_group) = joined.pop().unwrap();
    let sealed = owner_device.seal(&owner_group, text("x"), None, 1).unwrap();

    let mut changed = pb::Envelope::decode(sealed.as_slice()).unwrap();
    *changed.ciphertext.last_mut().unwrap() ^= 1;
    assert_eq!(
        bob_group.open(&changed.encode_to_vec()).unwrap_err(),
        EncryptionError::BadMessage
    );

    let mut other_group = pb::Envelope::decode(sealed.as_slice()).unwrap();
    other_group.group_id = 2u64.to_be_bytes().to_vec();
    assert_eq!(
        bob_group.open(&other_group.encode_to_vec()).unwrap_err(),
        EncryptionError::BadMessage
    );

    // A member who signs with their own device but names another one is
    // caught by the signature.
    let epoch = owner_group.epoch();
    let key = confirmed(owner_group.epoch_keys())[&epoch];
    let envelope = envelope_by(
        &key,
        &1u64.to_be_bytes(),
        epoch,
        &bob.device,
        (owner.id(), owner.device_key()),
        text("I am the owner"),
    );
    assert_eq!(
        bob_group.open(&envelope).unwrap_err(),
        EncryptionError::BadMessage
    );
}

#[test]
fn a_device_refuses_a_ciphertext_over_64_kib() {
    let device = Person::new().device();
    let group = device
        .create_group(
            1,
            0,
            Head {
                sequence: 0,
                hash: [0; 32],
            },
        )
        .unwrap();
    // The largest text that seals fills the ciphertext limit exactly; one
    // byte more is refused.
    let ciphertext_len = |n: usize| {
        device
            .seal(&group, text(&"x".repeat(n)), None, 1)
            .map(|e| pb::Envelope::decode(e.as_slice()).unwrap().ciphertext.len())
    };
    let largest = (0..MAX_CIPHERTEXT_BYTES)
        .rev()
        .find(|&n| ciphertext_len(n).is_ok())
        .unwrap();
    assert_eq!(ciphertext_len(largest), Ok(MAX_CIPHERTEXT_BYTES));
    assert_eq!(ciphertext_len(largest + 1), Err(EncryptionError::TooLarge));
}

#[test]
fn every_message_seals_to_a_power_of_two_of_at_least_512_bytes_and_opens() {
    let device = Person::new().device();
    let head = Head {
        sequence: 0,
        hash: [0; 32],
    };
    let group = device.create_group(1, 0, head).unwrap();
    let near_buckets = (10..=16).flat_map(|bit| (1usize << bit) - 400..(1 << bit) - 300);
    let mut sizes = BTreeSet::new();
    for n in (0..1200).chain(near_buckets) {
        let Ok(envelope) = device.seal(&group, text(&"x".repeat(n)), None, 1) else {
            continue;
        };
        let len = pb::Envelope::decode(envelope.as_slice())
            .unwrap()
            .ciphertext
            .len();
        // Only the largest bucket may fall a few bytes short.
        assert!(
            len.is_power_of_two() && len >= MIN_CIPHERTEXT_BYTES
                || (MAX_CIPHERTEXT_BYTES - 2..MAX_CIPHERTEXT_BYTES).contains(&len),
            "{n} chars seal to {len} bytes"
        );
        sizes.insert(len);
        let opened = group.open(&envelope).unwrap();
        assert_eq!(body(&opened).len(), n);
    }
    // The least there is, with the room for who wrote it.
    assert_eq!(sizes.first(), Some(&MIN_CIPHERTEXT_BYTES));
    assert!(sizes.contains(&MAX_CIPHERTEXT_BYTES), "{sizes:?}");
}

/// The server sees how long a message is. Someone with a picture, one without
/// and one whose account has had many secrets write the same text at the same
/// length, whatever it says and whatever log entry goes with it.
#[test]
fn a_message_is_as_long_whoever_of_the_members_wrote_it() {
    let head = Head {
        sequence: 0,
        hash: [0; 32],
    };
    let at = 1_750_000_000;
    let someone = Person::new();
    // Each with whether their texts bring a key to a picture and description.
    let mut writers = vec![(someone.device(), false), (someone.device(), true)];
    writers.push((Person::new().device(), false));
    let mut late = someone.device();
    late.carry_secret(u64::MAX);
    writers.push((late, true));
    let groups: Vec<_> = writers
        .iter()
        .map(|(device, _)| device.create_group(1, 0, head).unwrap())
        .collect();
    let compare = |n: usize, entry: usize| {
        let gossip = (entry > 0).then(|| Signed {
            body: vec![1; entry],
            signature: vec![2; 64],
            second: Vec::new(),
        });
        let sizes = writers
            .iter()
            .zip(&groups)
            .map(|((device, pictured), group)| {
                let mut content = text(&"x".repeat(n));
                if let (true, Some(pb::content::Kind::Text(text))) = (*pictured, &mut content.kind)
                {
                    text.profile_key = vec![7; 32];
                }
                let sealed = device.seal(group, content, gossip.clone(), at).unwrap();
                sealed.len()
            });
        let sizes: Vec<_> = sizes.collect();
        assert!(
            sizes.windows(2).all(|w| w[0] == w[1]),
            "{n} {entry}: {sizes:?}"
        );
    };
    // Each length up to where the third size begins, then some of every size.
    (0..2_800).for_each(|n| compare(n, 0));
    for entry in [120, 300, 2_000, 14_000] {
        (0..45_000).step_by(311).for_each(|n| compare(n, entry));
    }
    // Each size of the entry, with a short text and one about as long as takes
    // a byte more for its length.
    for entry in 0..600 {
        [5, 80, 100, 127].iter().for_each(|n| compare(*n, entry));
    }
    // Where the length of the body itself takes one byte more.
    (14_900..15_500).for_each(|n| compare(n, 0));
}

#[test]
fn padding_lands_on_the_bucket_wherever_a_length_prefix_changes_size() {
    for base in 0..MAX_CIPHERTEXT_BYTES {
        for target in [base, base + 2, base + 129, base + 130, base + 16_386] {
            if let Some(p) = padding_for(base, target) {
                let field = if p == 0 { 0 } else { 1 + prefix_len(p) + p };
                assert_eq!(base + field, target, "{base} to {target} with {p}");
            }
        }
    }
    // A gap of 1 or 2 (an empty field is not encoded), or of 130 (127 or
    // 128 bytes plus a prefix of the other size), has no exact padding.
    assert_eq!(padding_for(10, 11), None);
    assert_eq!(padding_for(10, 12), None);
    assert_eq!(padding_for(10, 140), None);
}

#[test]
fn every_sealed_length_pads_to_a_bucket_or_at_most_two_bytes_under_the_largest() {
    for base in 0..=MAX_CIPHERTEXT_BYTES - TAG_BYTES {
        let p = padding(base).unwrap();
        let field = if p == 0 { 0 } else { 1 + prefix_len(p) + p };
        let len = base + field + TAG_BYTES;
        assert!(
            len.is_power_of_two() && len >= MIN_CIPHERTEXT_BYTES
                || (MAX_CIPHERTEXT_BYTES - 2..MAX_CIPHERTEXT_BYTES).contains(&len),
            "{base} pads to {len}"
        );
    }
    assert_eq!(padding(MAX_CIPHERTEXT_BYTES - TAG_BYTES + 1), None);
}

fn prefix_len(len: usize) -> usize {
    pb::Sealed {
        padding: vec![0; len],
        ..Default::default()
    }
    .encoded_len()
        - len
        - 1
}

// -- History ------------------------------------------------------------------

#[test]
fn a_new_reader_entitled_to_history_gets_the_keyring_and_reads_older_messages() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut owner_group, _) = group_of(&owner, &[], &readers);
    let before = owner_device
        .seal(&owner_group, text("before bob"), None, 1)
        .unwrap();

    log.admit(&owner, &bob);
    let after = log.readers(channel);
    let bob_device = bob.device();
    let package = bob_device.key_package().unwrap();
    let commit = owner_device
        .reconcile(&mut owner_group, &after, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    owner_group.merge_own_commit(&owner_device).unwrap();
    let mut bob_group = bob_device
        .join_at(
            commit.welcome.as_ref().unwrap(),
            commit.tree.as_deref().unwrap(),
            commit_head_hint(&commit.commit),
            |_| Ok(after.clone()),
        )
        .unwrap();
    assert!(matches!(
        bob_group.open(&before),
        Err(EncryptionError::NoEpochKey(_))
    ));

    let (secret, ask) = bob_device.keyring_request();
    let request = owner_group
        .open(&bob_device.seal(&bob_group, ask, None, 2).unwrap())
        .unwrap();
    // A request is not answered while the group lags the log.
    assert_eq!(
        owner_device
            .answer_keyring(&owner_group, &request, &after, after.head.sequence + 1)
            .unwrap_err(),
        EncryptionError::BehindLog
    );
    let answer = owner_device
        .answer_keyring(&owner_group, &request, &after, after.head.sequence)
        .unwrap();
    let delivery = bob_group
        .open(&owner_device.seal(&owner_group, answer, None, 3).unwrap())
        .unwrap();
    assert!(
        bob_device
            .accept_keyring(&mut bob_group, &secret, &delivery, &after)
            .unwrap()
            >= 1
    );
    assert_eq!(body(&bob_group.open(&before).unwrap()), "before bob");
}

/// A keyring delivery to `request` from whoever seals it, carrying `keys`
/// as given: what a member who chooses the keys itself sends.
fn forged_keyring(requester: &Person, ask: &pb::Content, keys: Vec<pb::EpochKey>) -> pb::Content {
    let Some(pb::content::Kind::KeyringRequest(ask)) = &ask.kind else {
        unreachable!()
    };
    let seal_key: [u8; 32] = ask.seal_key.as_slice().try_into().unwrap();
    pb::Content {
        kind: Some(pb::content::Kind::KeyringDelivery(pb::KeyringDelivery {
            device_key: requester.device_key().to_vec(),
            request_seal_key: ask.seal_key.clone(),
            sealed_keyring: seal_keyring(&seal_key, &pb::Keyring { keys }.encode_to_vec()),
        })),
    }
}

/// The owner and Carol share a channel; the owner seals `before` at
/// `old_epoch`; then Bob and Dave join, too late to derive its key.
struct Newcomers {
    owner: Device,
    owner_group: Group,
    carol: Device,
    carol_group: Group,
    bob_person: Person,
    bob: Device,
    bob_group: Group,
    dave: Device,
    dave_group: Group,
    old_epoch: u64,
    before: Vec<u8>,
    readers: Readers,
}

impl Newcomers {
    /// `plant` runs while `old_epoch` is current, with Carol's device and
    /// group: what a member seals then.
    fn new(plant: impl FnOnce(&Device, &Group) -> Vec<Vec<u8>>) -> (Self, Vec<Vec<u8>>) {
        let (owner, carol, bob, dave) =
            (Person::new(), Person::new(), Person::new(), Person::new());
        let mut log = Log::found(&owner);
        log.admit(&owner, &carol);
        let channel = log.channel(&owner);
        let readers = log.readers(channel);
        let (owner_device, mut owner_group, mut joined) = group_of(&owner, &[&carol], &readers);
        let (carol_device, mut carol_group) = joined.pop().unwrap();
        let old_epoch = owner_group.epoch();
        let before = owner_device
            .seal(&owner_group, text("before bob"), None, 1)
            .unwrap();
        let planted = plant(&carol_device, &carol_group);

        log.admit(&owner, &bob);
        log.admit(&owner, &dave);
        let after = log.readers(channel);
        let (bob_device, dave_device) = (bob.device(), dave.device());
        let packages: BTreeMap<PublicKey, Vec<u8>> = [&bob_device, &dave_device]
            .iter()
            .map(|d| (d.device_key(), d.key_package().unwrap()))
            .collect();
        let commit = owner_device
            .reconcile(
                &mut owner_group,
                &after,
                &|d| packages.get(d).cloned(),
                false,
            )
            .unwrap()
            .unwrap();
        owner_group.merge_own_commit(&owner_device).unwrap();
        carol_device
            .process_commit(&mut carol_group, &commit.commit, |_| Ok(after.clone()))
            .unwrap();
        let join = |d: &Device| {
            d.join_at(
                commit.welcome.as_ref().unwrap(),
                commit.tree.as_deref().unwrap(),
                commit_head_hint(&commit.commit),
                |_| Ok(after.clone()),
            )
            .unwrap()
        };
        let (bob_group, dave_group) = (join(&bob_device), join(&dave_device));
        let newcomers = Self {
            owner: owner_device,
            owner_group,
            carol: carol_device,
            carol_group,
            bob_person: bob,
            bob: bob_device,
            bob_group,
            dave: dave_device,
            dave_group,
            old_epoch,
            before,
            readers: after,
        };
        (newcomers, planted)
    }

    /// Bob's keyring request: its secret, its content, and the request as
    /// the owner opens it.
    fn bob_asks(&self) -> (KeyringSecret, pb::Content, Opened) {
        let (secret, ask) = self.bob.keyring_request();
        let request = self
            .owner_group
            .open(
                &self
                    .bob
                    .seal(&self.bob_group, ask.clone(), None, 2)
                    .unwrap(),
            )
            .unwrap();
        (secret, ask, request)
    }

    /// Carol answers Bob's request with `key` for the old epoch.
    fn carol_answers(&mut self, secret: &KeyringSecret, ask: &pb::Content, key: [u8; 32]) {
        let forged = forged_keyring(
            &self.bob_person,
            ask,
            vec![pb::EpochKey {
                epoch: self.old_epoch,
                key: key.to_vec(),
            }],
        );
        let forged = self
            .bob_group
            .open(&self.carol.seal(&self.carol_group, forged, None, 3).unwrap())
            .unwrap();
        self.bob
            .accept_keyring(&mut self.bob_group, secret, &forged, &self.readers)
            .unwrap();
    }

    /// The owner answers Bob's request honestly; how many keys were new.
    fn owner_answers(&mut self, secret: &KeyringSecret, request: &Opened) -> usize {
        let answer = self
            .owner
            .answer_keyring(
                &self.owner_group,
                request,
                &self.readers,
                self.readers.head.sequence,
            )
            .unwrap();
        let delivery = self
            .bob_group
            .open(&self.owner.seal(&self.owner_group, answer, None, 5).unwrap())
            .unwrap();
        self.bob
            .accept_keyring(&mut self.bob_group, secret, &delivery, &self.readers)
            .unwrap()
    }

    /// The keys for `epoch` that Bob's answer to a request from Dave
    /// carries, in order.
    fn keys_bob_serves(&self, epoch: u64) -> Vec<[u8; 32]> {
        let (secret, ask) = self.dave.keyring_request();
        let request = self
            .bob_group
            .open(&self.dave.seal(&self.dave_group, ask, None, 30).unwrap())
            .unwrap();
        let answer = self
            .bob
            .answer_keyring(
                &self.bob_group,
                &request,
                &self.readers,
                self.readers.head.sequence,
            )
            .unwrap();
        let Some(pb::content::Kind::KeyringDelivery(d)) = answer.kind else {
            unreachable!()
        };
        let keyring = open_keyring(&secret.0, &d.sealed_keyring).unwrap();
        pb::Keyring::decode(keyring.as_slice())
            .unwrap()
            .keys
            .into_iter()
            .filter(|k| k.epoch == epoch)
            .map(|k| k.key.try_into().unwrap())
            .collect()
    }

    /// Dave asks Bob for keys, and takes Bob's answer; the oldest epoch
    /// Dave then holds or was offered a key for.
    fn dave_asks_bob(&mut self, at: u64) -> Option<u64> {
        let (dave_secret, dave_ask) = self.dave.keyring_request();
        let request = self
            .bob_group
            .open(
                &self
                    .dave
                    .seal(&self.dave_group, dave_ask, None, at)
                    .unwrap(),
            )
            .unwrap();
        let answer = self
            .bob
            .answer_keyring(
                &self.bob_group,
                &request,
                &self.readers,
                self.readers.head.sequence,
            )
            .unwrap();
        let delivery = self
            .dave_group
            .open(
                &self
                    .bob
                    .seal(&self.bob_group, answer, None, at + 1)
                    .unwrap(),
            )
            .unwrap();
        self.dave
            .accept_keyring(&mut self.dave_group, &dave_secret, &delivery, &self.readers)
            .unwrap();
        self.dave_group.keys_unbroken_since(self.dave_group.name())
    }
}

/// A text `device` signs as sent in `channel` at `epoch`, sealed under
/// `key`: what a member who chose a key itself can seal, at any time. Its
/// body commits to no key, as 0.4.0 and earlier sealed.
fn sealed_under(device: &Device, channel: Id, epoch: u64, key: [u8; 32], body: &str) -> Vec<u8> {
    let group_id = channel.to_be_bytes().to_vec();
    let signed = pb::SealedBody {
        group_id: group_id.clone(),
        epoch,
        sent_at: 4,
        content: Some(text(body)),
        nonce: vec![9; 16],
        ..Default::default()
    };
    let sealed = pb::Sealed {
        body: Some(device.key.sign(Purpose::Message, signed.encode_to_vec())),
        account: device.identity.to_vec(),
        device: device.key.public().to_vec(),
        padding: Vec::new(),
    };
    enveloped(&sealed.encode_to_vec(), channel, epoch, key)
}

/// The same, whose body says which key it is sealed with.
fn sealed_with(device: &Device, channel: Id, epoch: u64, key: [u8; 32], body: &str) -> Vec<u8> {
    let signed = pb::SealedBody {
        group_id: channel.to_be_bytes().to_vec(),
        epoch,
        sent_at: 4,
        content: Some(text(body)),
        nonce: vec![9; 16],
        key_commitment: key_commitment(&key).to_vec(),
        ..Default::default()
    };
    let sealed = pb::Sealed {
        body: Some(device.key.sign(Purpose::Message, signed.encode_to_vec())),
        account: device.identity.to_vec(),
        device: device.key.public().to_vec(),
        padding: Vec::new(),
    };
    enveloped(&sealed.encode_to_vec(), channel, epoch, key)
}

/// A message's `Sealed`, `sealed`, put in an envelope of `channel` at
/// `epoch` under `key`: what a member who holds a message's plaintext can
/// seal again under a key of its choosing.
fn enveloped(sealed: &[u8], channel: Id, epoch: u64, key: [u8; 32]) -> Vec<u8> {
    let group_id = channel.to_be_bytes().to_vec();
    let nonce = [5u8; 24];
    let ciphertext = XChaCha20Poly1305::new((&key).into())
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: sealed,
                aad: &envelope_aad(&group_id, epoch),
            },
        )
        .unwrap();
    pb::Envelope {
        group_id,
        epoch,
        nonce: nonce.to_vec(),
        ciphertext,
        ..Default::default()
    }
    .encode_to_vec()
}

/// The keys `group` holds for its channel's `epoch`, confirmed or not.
fn held_keys(group: &Group, epoch: u64) -> Vec<[u8; 32]> {
    group
        .epoch_keys()
        .into_iter()
        .filter(|k| k.epoch == epoch)
        .map(|k| k.key)
        .collect()
}

/// The first confirmed key of each epoch of `keys`.
fn confirmed(keys: Vec<HeldKey>) -> BTreeMap<u64, [u8; 32]> {
    let mut first = BTreeMap::new();
    for k in keys.into_iter().filter(HeldKey::is_confirmed) {
        first.entry(k.epoch).or_insert(k.key);
    }
    first
}

#[test]
fn a_wrong_keyring_from_one_member_does_not_keep_out_the_right_one_nor_spread() {
    let (mut n, _) = Newcomers::new(|_, _| Vec::new());
    let old_epoch = n.old_epoch;
    let (secret, ask, request) = n.bob_asks();
    // Carol answers first, with a key of her choosing for the old epoch.
    n.carol_answers(&secret, &ask, [0; 32]);
    // Unproven, her key is passed on to no one.
    assert_ne!(n.dave_asks_bob(10), Some(old_epoch));

    // The owner's honest answer still counts, and the old text opens.
    assert!(n.owner_answers(&secret, &request) >= 1);
    assert_eq!(
        body(
            &n.bob_group
                .open_history(&n.before, old_epoch, |_| true)
                .unwrap()
        ),
        "before bob"
    );
    // Proven by the text it opened, the owner's key is the one held and
    // passed on.
    assert_eq!(
        held_keys(&n.bob_group, old_epoch),
        vec![confirmed(n.owner_group.epoch_keys())[&old_epoch]]
    );
    assert_eq!(n.dave_asks_bob(20), Some(old_epoch));
    assert_eq!(
        body(
            &n.dave_group
                .open_history(&n.before, old_epoch, |_| true)
                .unwrap()
        ),
        "before bob"
    );
}

#[test]
fn however_many_keys_one_member_makes_up_the_right_one_is_tried_and_held() {
    for after in [false, true] {
        let (mut n, _) = Newcomers::new(|_, _| Vec::new());
        let old_epoch = n.old_epoch;
        let (secret, ask, request) = n.bob_asks();
        if after {
            assert!(n.owner_answers(&secret, &request) >= 1);
        }
        for made_up in 1..=20 {
            n.carol_answers(&secret, &ask, [made_up; 32]);
        }
        if !after {
            assert!(n.owner_answers(&secret, &request) >= 1);
        }
        assert_eq!(
            body(
                &n.bob_group
                    .open_history(&n.before, old_epoch, |_| true)
                    .unwrap()
            ),
            "before bob"
        );
        assert_eq!(
            held_keys(&n.bob_group, old_epoch),
            vec![confirmed(n.owner_group.epoch_keys())[&old_epoch]]
        );
    }
}

#[test]
fn another_members_text_sealed_again_under_a_wrong_key_confirms_nothing_and_does_not_open() {
    let wrong = [7; 32];
    let (mut n, _) = Newcomers::new(|_, _| Vec::new());
    let (old_epoch, channel) = (n.old_epoch, n.bob_group.name());
    // Carol, who holds the old epoch's key, takes the owner's signed text
    // and seals it again under a key of her choosing; the server stores it
    // at that epoch. She offers Bob that key.
    let plaintext = n.carol_group.sealed_plaintext(&n.before).unwrap();
    let resealed = enveloped(&plaintext, channel, old_epoch, wrong);
    let (secret, ask, _) = n.bob_asks();
    n.carol_answers(&secret, &ask, wrong);
    // The owner's signature commits to the owner's key, not Carol's.
    assert!(
        n.bob_group
            .open_history(&resealed, old_epoch, |_| true)
            .is_err()
    );
    assert!(!n.bob_group.holds_confirmed_key(channel, old_epoch));
    assert!(held_keys(&n.bob_group, old_epoch).is_empty());
}

/// `envelope`, marked as sealed with `key`.
fn marked(envelope: &[u8], key: [u8; 32]) -> Vec<u8> {
    let mut e = pb::Envelope::decode(envelope).unwrap();
    e.key_mark = key_mark(&key, &e.nonce).to_vec();
    e.encode_to_vec()
}

#[test]
fn a_told_key_opens_what_is_marked_with_it_and_says_nothing_of_who_wrote_that() {
    let wrong = [7; 32];
    let (mut n, _) = Newcomers::new(|_, _| Vec::new());
    let (old, channel) = (n.old_epoch, n.bob_group.name());
    let right = confirmed(n.owner_group.epoch_keys())[&old];
    let carol = n.carol.identity();
    let bob = &mut n.bob_group;
    assert!(
        bob.open_told(&n.before, old, (&wrong, carol), |_| true)
            .is_err()
    );
    assert!(held_keys(bob, old).is_empty());
    let opened = bob
        .open_told(&n.before, old, (&right, carol), |_| true)
        .unwrap();
    assert_eq!(
        (body(&opened), opened.identity),
        ("before bob", n.owner.identity())
    );
    // As the owner's own text shows, and not Carol's word.
    assert_eq!(bob.own_keys(channel, old), [right]);
    // One she made up opens what she sealed with it, as hers.
    let made_up = marked(&sealed_with(&n.carol, channel, old, wrong, "apart"), wrong);
    assert!(bob.open_history(&made_up, old, |_| true).is_err());
    let opened = bob
        .open_told(&made_up, old, (&wrong, carol), |_| true)
        .unwrap();
    assert_eq!((body(&opened), opened.identity), ("apart", carol));
    assert_eq!(bob.own_keys(channel, old), [right]);
    assert!(bob.holds_key(channel, old, &wrong));
    assert_eq!(
        body(&bob.open_history(&n.before, old, |_| true).unwrap()),
        "before bob"
    );
}

/// A cipher that doesn't bind its key lets somebody make one that opens
/// differently under two: with the mark it opens under one at most.
#[test]
fn a_text_marked_with_another_key_than_it_is_sealed_with_opens_nowhere() {
    let (one, other) = ([7; 32], [8; 32]);
    let (mut n, _) = Newcomers::new(|_, _| Vec::new());
    let (old, channel, carol) = (n.old_epoch, n.bob_group.name(), n.carol.identity());
    let text = sealed_with(&n.carol, channel, old, one, "made up");
    let bob = &mut n.bob_group;
    for key in [one, other] {
        assert!(
            bob.open_told(&marked(&text, other), old, (&key, carol), |_| true)
                .is_err()
        );
    }
    // Nor with a key that isn't the one its writer signed for.
    let plaintext = pb::Envelope::decode(text.as_slice()).unwrap();
    let plaintext = opened_by(&plaintext, &one).unwrap().0;
    let again = marked(&enveloped(&plaintext, channel, old, other), other);
    assert!(
        bob.open_told(&again, old, (&other, carol), |_| true)
            .is_err()
    );
    // What says nothing of its key, as before marks were made, is told none.
    assert!(bob.open_told(&text, old, (&one, carol), |_| true).is_err());
    assert!(held_keys(bob, old).is_empty());
    // Whoever holds the key by other ways is no less strict.
    bob.adopt_channel_keys(channel, vec![HeldKey::confirmed(old, one)]);
    assert!(
        bob.open_history(&marked(&text, other), old, |_| true)
            .is_err()
    );
    assert!(bob.open_history(&text, old, |_| true).is_ok());
    assert!(bob.open_history(&marked(&text, one), old, |_| true).is_ok());
}

#[test]
fn no_two_texts_are_marked_alike() {
    let (n, _) = Newcomers::new(|_, _| Vec::new());
    let mark = || {
        let sealed = n.owner.seal(&n.owner_group, text("same"), None, 4).unwrap();
        pb::Envelope::decode(sealed.as_slice()).unwrap().key_mark
    };
    let (a, b) = (mark(), mark());
    assert_eq!((a.len(), b.len()), (32, 32));
    assert_ne!(a, b);
}

#[test]
fn a_told_key_takes_the_place_of_none_that_opened_a_text() {
    let (mut n, _) = Newcomers::new(|_, _| Vec::new());
    let (old, channel, carol) = (n.old_epoch, n.bob_group.name(), n.carol.identity());
    let bob = &mut n.bob_group;
    let held: Vec<_> = (1..=MAX_HELD as u8).map(|k| [k; 32]).collect();
    let keys = held.iter().map(|k| HeldKey::confirmed(old, *k));
    bob.adopt_channel_keys(channel, keys.collect());
    let right = confirmed(n.owner_group.epoch_keys())[&old];
    let opened = bob
        .open_told(&n.before, old, (&right, carol), |_| true)
        .unwrap();
    assert_eq!(body(&opened), "before bob");
    assert_eq!(held_keys(bob, old), held);
}

#[test]
fn a_request_that_names_epochs_is_answered_with_their_keys_alone() {
    let held = |k: u8| Held {
        key: Zeroizing::new([k; 32]),
        vouched_by: vec![],
        unchecked: false,
    };
    let keys = (1..=9).map(|k| (u64::from(k), vec![held(k)])).collect();
    let epochs = |named: &[u64], before| {
        let page = keyring_page(&keys, named, before);
        page.keys.iter().map(|k| k.epoch).collect::<Vec<_>>()
    };
    assert_eq!(epochs(&[3, 7, 40], None), [7, 3]);
    assert_eq!(epochs(&[40], None), [0; 0]);
    assert_eq!(epochs(&[8, 2], Some(4)), [8, 2, 3, 1]);
    assert_eq!(epochs(&[], Some(3)), [2, 1]);
    assert_eq!(epochs(&[], None).len(), 9);
}

#[test]
fn a_text_from_a_version_without_key_commitments_opens_but_confirms_no_key() {
    let (mut n, _) = Newcomers::new(|_, _| Vec::new());
    let (old_epoch, channel) = (n.old_epoch, n.bob_group.name());
    let right = confirmed(n.owner_group.epoch_keys())[&old_epoch];
    // The owner's text as an earlier version sealed it: its body names no key.
    let legacy = sealed_under(&n.owner, channel, old_epoch, right, "from 0.4.0");
    let (secret, ask, _) = n.bob_asks();
    n.carol_answers(&secret, &ask, right);
    assert_eq!(
        body(
            &n.bob_group
                .open_history(&legacy, old_epoch, |_| true)
                .unwrap()
        ),
        "from 0.4.0"
    );
    assert_eq!(held_keys(&n.bob_group, old_epoch), vec![right]);
    assert!(!n.bob_group.holds_confirmed_key(channel, old_epoch));
    // A text whose body commits to the key confirms it.
    assert_eq!(
        body(
            &n.bob_group
                .open_history(&n.before, old_epoch, |_| true)
                .unwrap()
        ),
        "before bob"
    );
    assert!(n.bob_group.holds_confirmed_key(channel, old_epoch));
}

/// Whoever names an account it isn't of, or was taken off, shows nothing by
/// what it signed. The text itself opens, for the caller to drop.
#[test]
fn a_text_by_a_device_its_account_does_not_list_confirms_no_key() {
    let (mut n, _) = Newcomers::new(|_, _| Vec::new());
    let (old, channel) = (n.old_epoch, n.bob_group.name());
    let right = confirmed(n.owner_group.epoch_keys())[&old];
    let (secret, ask, _) = n.bob_asks();
    n.carol_answers(&secret, &ask, right);
    let carol = n.carol.identity();
    let bob = &mut n.bob_group;
    let opened = bob.open_history(&n.before, old, |_| false).unwrap();
    assert_eq!(body(&opened), "before bob");
    assert!(held_keys(bob, old).is_empty());
    let told = bob.open_told(&n.before, old, (&right, carol), |_| false);
    assert_eq!(body(&told.unwrap()), "before bob");
    assert!(held_keys(bob, old).is_empty());
    bob.open_history(&n.before, old, |o| o.identity == n.owner.identity())
        .unwrap();
    assert_eq!(held_keys(bob, old), vec![right]);
    assert!(bob.holds_confirmed_key(channel, old));
}

#[test]
fn a_text_sent_later_under_a_wrong_key_for_an_old_epoch_makes_that_key_held_nowhere() {
    let (mut n, _) = Newcomers::new(|_, _| Vec::new());
    let (old_epoch, now) = (n.old_epoch, n.bob_group.epoch());
    let wrong = [7; 32];
    let (secret, ask, request) = n.bob_asks();
    n.carol_answers(&secret, &ask, wrong);
    n.owner_answers(&secret, &request);
    // Carol sends, now, a text naming the old epoch sealed under her key;
    // the server stores it at the epoch now. Bob reads newest first.
    let channel = n.bob_group.name();
    let planted = sealed_under(&n.carol, channel, old_epoch, wrong, "planted");
    assert_eq!(
        body(&n.bob_group.open_history(&planted, now, |_| true).unwrap()),
        "planted"
    );
    assert_eq!(
        body(
            &n.bob_group
                .open_history(&n.before, old_epoch, |_| true)
                .unwrap()
        ),
        "before bob"
    );
    assert_eq!(
        held_keys(&n.bob_group, old_epoch),
        vec![confirmed(n.owner_group.epoch_keys())[&old_epoch]]
    );
    // What Bob passes on opens the old text, and holds no key of Carol's.
    n.dave_asks_bob(10);
    assert_eq!(
        body(
            &n.dave_group
                .open_history(&n.before, old_epoch, |_| true)
                .unwrap()
        ),
        "before bob"
    );
    assert!(!held_keys(&n.dave_group, old_epoch).contains(&wrong));
}

#[test]
fn a_wrong_key_planted_in_its_epoch_stands_beside_the_right_one_until_that_is_confirmed() {
    let wrong = [7; 32];
    let (mut n, sealed) = Newcomers::new(|carol, group| {
        let epoch = group.channel_epoch(group.name()).unwrap();
        vec![
            sealed_under(carol, group.name(), epoch, wrong, "planted"),
            carol.seal(group, text("carol then"), None, 2).unwrap(),
        ]
    });
    let [planted, carol_then] = <[Vec<u8>; 2]>::try_from(sealed).unwrap();
    let old_epoch = n.old_epoch;
    let (secret, ask, request) = n.bob_asks();
    n.carol_answers(&secret, &ask, wrong);
    n.owner_answers(&secret, &request);
    // Stored while its epoch was current, the planted text opens with
    // Carol's key, which she alone vouches for; so does the owner's text
    // with the owner's key.
    assert_eq!(
        body(
            &n.bob_group
                .open_history(&planted, old_epoch, |_| true)
                .unwrap()
        ),
        "planted"
    );
    assert_eq!(
        body(
            &n.bob_group
                .open_history(&n.before, old_epoch, |_| true)
                .unwrap()
        ),
        "before bob"
    );
    assert!(
        !n.bob_group
            .holds_confirmed_key(n.bob_group.name(), old_epoch)
    );
    // Bob passes on both, so Dave opens the owner's text.
    n.dave_asks_bob(10);
    assert_eq!(
        body(
            &n.dave_group
                .open_history(&n.before, old_epoch, |_| true)
                .unwrap()
        ),
        "before bob"
    );

    // Carol's honest text of the time opens with the owner's key, which
    // she did not vouch for: it is confirmed, and only it is passed on.
    assert_eq!(
        body(
            &n.bob_group
                .open_history(&carol_then, old_epoch, |_| true)
                .unwrap()
        ),
        "carol then"
    );
    assert!(
        n.bob_group
            .holds_confirmed_key(n.bob_group.name(), old_epoch)
    );
    let right = confirmed(n.owner_group.epoch_keys())[&old_epoch];
    assert_eq!(n.keys_bob_serves(old_epoch), vec![right]);
}

#[test]
fn a_keyring_goes_only_to_a_reader_entitled_to_history_and_opens_only_for_its_requester() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    log.by(
        &owner,
        deny_everyone(channel, Permissions::READ_MESSAGE_HISTORY),
    );
    let readers = log.readers(channel);
    let (owner_device, owner_group, mut joined) = group_of(&owner, &[&bob, &carol], &readers);
    let (carol_device, mut carol_group) = joined.pop().unwrap();
    let (bob_device, bob_group) = joined.pop().unwrap();

    let (_, ask) = bob_device.keyring_request();
    let request = owner_group
        .open(&bob_device.seal(&bob_group, ask, None, 1).unwrap())
        .unwrap();
    assert_eq!(
        owner_device
            .answer_keyring(&owner_group, &request, &readers, readers.head.sequence)
            .unwrap_err(),
        EncryptionError::NotEntitled
    );

    // With history allowed again, bob is answered; carol, who sees the
    // delivery too, cannot use it.
    let mut allowed = readers.clone();
    allowed.history.insert(bob.id());
    let (_, ask) = bob_device.keyring_request();
    let request = owner_group
        .open(&bob_device.seal(&bob_group, ask, None, 2).unwrap())
        .unwrap();
    let answer = owner_device
        .answer_keyring(&owner_group, &request, &allowed, readers.head.sequence)
        .unwrap();
    let delivery = carol_group
        .open(&owner_device.seal(&owner_group, answer, None, 3).unwrap())
        .unwrap();
    let (carol_secret, _) = carol_device.keyring_request();
    assert_eq!(
        carol_device
            .accept_keyring(&mut carol_group, &carol_secret, &delivery, &allowed)
            .unwrap_err(),
        EncryptionError::Malformed
    );
}

#[test]
fn only_a_reader_entitled_to_history_and_holding_older_keys_answers_a_keyring_request() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    log.by(
        &owner,
        deny_everyone(channel, Permissions::READ_MESSAGE_HISTORY),
    );
    let readers = log.readers(channel);
    let (owner_device, owner_group, mut joined) = group_of(&owner, &[&bob, &carol], &readers);
    let (carol_device, carol_group) = joined.pop().unwrap();
    let (bob_device, bob_group) = joined.pop().unwrap();
    // Bob may read history; Carol may not.
    let mut allowed = readers.clone();
    allowed.history.insert(bob.id());
    assert!(!allowed.history.contains(&carol.id()));

    let (_, ask) = bob_device.keyring_request();
    let sealed = bob_device.seal(&bob_group, ask, None, 1).unwrap();
    // Carol's device would send keys Bob refuses: it doesn't answer.
    let request = carol_group.open(&sealed).unwrap();
    assert_eq!(
        carol_device
            .answer_keyring(&carol_group, &request, &allowed, readers.head.sequence)
            .unwrap_err(),
        EncryptionError::NotEntitled
    );
    // The owner, entitled and holding the keys, answers.
    let request = owner_group.open(&sealed).unwrap();
    assert!(
        owner_device
            .answer_keyring(&owner_group, &request, &allowed, readers.head.sequence)
            .is_ok()
    );
    // Asked for keys older than any the owner holds, it has nothing to
    // send, so it leaves the request to a reader who has.
    let oldest = *confirmed(owner_group.epoch_keys()).keys().next().unwrap();
    let (_, ask) = bob_device.keyring_request_before(oldest);
    let request = owner_group
        .open(&bob_device.seal(&bob_group, ask, None, 2).unwrap())
        .unwrap();
    assert_eq!(
        owner_device
            .answer_keyring(&owner_group, &request, &allowed, readers.head.sequence)
            .unwrap_err(),
        EncryptionError::NothingToShare
    );
}

// -- Channels sharing a group --------------------------------------------------

/// A shared group named 1 of the owner and Bob, carrying `channels` from
/// its first epoch; returns both devices and groups.
fn shared_of(channels: &[Id]) -> (Device, Group, Device, Group, Readers) {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let owner_device = owner.device();
    let mut group = owner_device
        .create_shared_group(1, 0, readers.head)
        .unwrap();
    let bob_device = bob.device();
    let package = bob_device.key_package().unwrap();
    let commit = owner_device
        .reconcile(&mut group, &readers, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    group.merge_own_commit(&owner_device).unwrap();
    let mut bob_group = bob_device
        .join_shared_at(
            commit.welcome.as_ref().unwrap(),
            commit.tree.as_deref().unwrap(),
            commit_head_hint(&commit.commit),
            |_| Ok(readers.clone()),
        )
        .unwrap();
    for &c in channels {
        group.carry(c, 1, 1, Vec::new());
        bob_group.carry(c, 1, 1, Vec::new());
    }
    (owner_device, group, bob_device, bob_group, readers)
}

#[test]
fn two_channels_of_one_group_seal_under_different_keys_and_each_opens_only_its_own() {
    let (owner_device, group, _, bob_group, _) = shared_of(&[10, 20]);
    let in_10 = owner_device
        .seal_in(&group, 10, text("ten"), None, 1)
        .unwrap();
    let in_20 = owner_device
        .seal_in(&group, 20, text("twenty"), None, 1)
        .unwrap();
    let opened = bob_group.open_live(&in_10, 0).unwrap();
    assert_eq!((opened.channel, body(&opened)), (10, "ten"));
    assert_eq!(bob_group.open(&in_20).unwrap().channel, 20);
    // The same group epoch, but each channel its own key.
    let (k10, k20) = (
        confirmed(group.channel_keys(10)),
        confirmed(group.channel_keys(20)),
    );
    assert_eq!(k10.keys().collect::<Vec<_>>(), vec![&1]);
    assert_ne!(k10[&1], k20[&1]);
    // A channel the group doesn't carry seals nothing.
    assert_eq!(
        owner_device
            .seal_in(&group, 30, text("thirty"), None, 1)
            .unwrap_err(),
        EncryptionError::NotCarried(30)
    );
}

#[test]
fn a_keyring_asked_in_one_channel_opens_that_channels_history_and_not_its_neighbours() {
    let (owner, carol) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let owner_device = owner.device();
    let mut group = owner_device
        .create_shared_group(1, 0, readers.head)
        .unwrap();
    owner_device
        .reconcile(&mut group, &readers, &|_| None, true)
        .unwrap()
        .unwrap();
    group.merge_own_commit(&owner_device).unwrap();
    group.carry(10, 1, 1, Vec::new());
    group.carry(20, 1, 1, Vec::new());
    let old_10 = owner_device
        .seal_in(&group, 10, text("ten"), None, 1)
        .unwrap();
    let old_20 = owner_device
        .seal_in(&group, 20, text("twenty"), None, 1)
        .unwrap();

    // Carol joins at group epoch 2: she holds both channels' keys from 2.
    log.admit(&owner, &carol);
    let after = log.readers(channel);
    let carol_device = carol.device();
    let package = carol_device.key_package().unwrap();
    let commit = owner_device
        .reconcile(&mut group, &after, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    group.merge_own_commit(&owner_device).unwrap();
    let mut carol_group = carol_device
        .join_shared_at(
            commit.welcome.as_ref().unwrap(),
            commit.tree.as_deref().unwrap(),
            commit_head_hint(&commit.commit),
            |_| Ok(after.clone()),
        )
        .unwrap();
    carol_group.carry(10, 1, 1, Vec::new());
    carol_group.carry(20, 1, 1, Vec::new());
    assert_eq!(carol_group.channel_epoch(10), Some(2));
    assert!(matches!(
        carol_group.open(&old_10),
        Err(EncryptionError::NoEpochKey(1))
    ));

    // She asks in channel 20; the answer, sealed there, carries its keys.
    let (secret, ask) = carol_device.keyring_request();
    let request = group
        .open(
            &carol_device
                .seal_in(&carol_group, 20, ask, None, 2)
                .unwrap(),
        )
        .unwrap();
    assert_eq!(request.channel, 20);
    let answer = owner_device
        .answer_keyring(&group, &request, &after, after.head.sequence)
        .unwrap();
    let delivery = carol_group
        .open(&owner_device.seal_in(&group, 20, answer, None, 3).unwrap())
        .unwrap();
    assert_eq!(
        carol_device
            .accept_keyring(&mut carol_group, &secret, &delivery, &after)
            .unwrap(),
        1
    );
    assert_eq!(body(&carol_group.open(&old_20).unwrap()), "twenty");
    assert!(matches!(
        carol_group.open(&old_10),
        Err(EncryptionError::NoEpochKey(1))
    ));
}

#[test]
fn a_key_a_keyring_carries_for_an_epoch_not_yet_reached_never_seals_there() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut owner_group, mut joined) = group_of(&owner, &[&bob, &carol], &readers);
    let (carol_device, mut carol_group) = joined.pop().unwrap();
    let (bob_device, mut bob_group) = joined.pop().unwrap();
    let next = owner_group.epoch() + 1;
    // Bob plants a key of his choosing for the next epoch.
    bob_group.adopt_keys(vec![HeldKey::confirmed(next, [0x42u8; 32])]);
    let (secret, ask) = carol_device.keyring_request();
    let request = bob_group
        .open(&carol_device.seal(&carol_group, ask, None, 1).unwrap())
        .unwrap();
    let answer = bob_device
        .answer_keyring(&bob_group, &request, &readers, readers.head.sequence)
        .unwrap();
    let delivery = carol_group
        .open(&bob_device.seal(&bob_group, answer, None, 2).unwrap())
        .unwrap();
    carol_device
        .accept_keyring(&mut carol_group, &secret, &delivery, &readers)
        .unwrap();
    assert!(!confirmed(carol_group.epoch_keys()).contains_key(&next));
    // Planted beside the keyring all the same, the derived key wins.
    carol_group.adopt_keys(vec![HeldKey::confirmed(next, [0x42u8; 32])]);
    log.by(
        &owner,
        Change::Kick(pb::Kick {
            member: bob.id().to_vec(),
            ..Default::default()
        }),
    );
    let after = log.readers(channel);
    let commit = owner_device
        .reconcile(&mut owner_group, &after, &|_| None, false)
        .unwrap()
        .unwrap();
    owner_group.merge_own_commit(&owner_device).unwrap();
    carol_device
        .process_commit(&mut carol_group, &commit.commit, |_| Ok(after.clone()))
        .unwrap();
    assert_eq!(carol_group.epoch(), next);
    let sealed = carol_device
        .seal(&carol_group, text("after bob"), None, 6000)
        .unwrap();
    assert!(
        bob_group.open(&sealed).is_err(),
        "a removed device read a message sealed after its removal"
    );
    assert_eq!(body(&owner_group.open(&sealed).unwrap()), "after bob");
}

#[test]
fn a_channel_placed_in_a_group_counts_its_own_epochs_and_keeps_its_keys_when_it_moves() {
    let (owner_device, mut group, _, _, readers) = shared_of(&[10]);
    // Channel 10 reached its epoch 7 elsewhere; it joins this group at
    // group epoch 1 as channel epoch 8, carrying its old keys.
    let old_key = [7u8; 32];
    group.carry(20, 8, 1, vec![HeldKey::confirmed(7, old_key)]);
    assert_eq!(group.channel_epoch(20), Some(8));
    assert_eq!(group.channel_epoch(10), Some(1));
    let sealed = owner_device
        .seal_in(&group, 20, text("moved"), None, 1)
        .unwrap();
    assert_eq!(pb::Envelope::decode(sealed.as_slice()).unwrap().epoch, 8);
    // The next group epoch is the channel's next.
    let mut moved = readers.clone();
    moved.head.sequence += 1;
    owner_device
        .reconcile(&mut group, &moved, &|_| None, false)
        .unwrap()
        .unwrap();
    group.merge_own_commit(&owner_device).unwrap();
    assert_eq!(group.channel_epoch(20), Some(9));
    // Moving on, it takes every key it held, the old one included.
    let keys = confirmed(group.uncarry(20).unwrap());
    assert_eq!(keys.keys().copied().collect::<Vec<_>>(), vec![7, 8, 9]);
    assert_eq!(keys[&7], old_key);
    assert_eq!(group.channel_epoch(20), None);
    assert!(matches!(
        group.open(&sealed),
        Err(EncryptionError::BadMessage)
    ));
}

/// Bob reads the group's commits after the channel moved out at entry
/// `until`: he gets its keys up to there, however he came to follow it, and
/// none from the first commit that knows of the move on.
#[test]
fn a_channel_that_left_a_group_gives_its_keys_up_to_the_entry_that_moved_it() {
    let (owner_device, mut group, bob_device, mut bob_group, readers) = shared_of(&[10, 20]);
    let until = readers.head.sequence + 2;
    let held = bob_group.leave(20, until).unwrap();
    assert_eq!(held.iter().map(|k| k.epoch).collect::<Vec<_>>(), [1]);
    assert!(bob_group.take_left().is_empty(), "handed on when it left");
    // A group loaded again is told anew, before the commits are read.
    let mut kept: Vec<LeavingChannel> = bob_group.leaving().collect();
    assert_eq!(kept.len(), 1);
    bob_group.uncarry(20);
    assert_eq!(bob_group.leaving().count(), 0);
    bob_group.follow_leaving(kept.remove(0));
    let again = bob_group.take_left().remove(0).1;
    assert_eq!((again[0].epoch, again[0].key), (1, held[0].key));

    // The head that moved it is `until`: one commit before, one at it, and
    // one after.
    let mut gained = Vec::new();
    for step in 1..=3 {
        let mut at = readers.clone();
        at.head.sequence += step;
        let commit = owner_device
            .reconcile(&mut group, &at, &|_| None, false)
            .unwrap()
            .unwrap();
        group.merge_own_commit(&owner_device).unwrap();
        bob_device
            .process_commit(&mut bob_group, &commit.commit, |_| Ok(at.clone()))
            .unwrap();
        gained.extend(bob_group.take_left());
        assert_eq!(bob_group.leaving().count(), usize::from(step < 2));
    }
    assert_eq!(gained.len(), 1);
    let (channel, keys) = gained.remove(0);
    assert_eq!((channel, keys.len()), (20, 1));
    let sent = group.channel_keys(20);
    let right = sent.iter().find(|k| k.epoch == 2).unwrap();
    assert_eq!((keys[0].epoch, keys[0].key), (2, right.key));
    // Only messages show whether the epoch was the channel's.
    assert!(!keys[0].is_confirmed());
    assert!(bob_group.channel_keys(20).is_empty());
}

#[test]
fn a_restored_group_keeps_each_channels_segment_and_keys() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let owner_device = owner.device();
    let mut group = owner_device
        .create_shared_group(4, 0, readers.head)
        .unwrap();
    owner_device
        .reconcile(&mut group, &readers, &|_| None, true)
        .unwrap()
        .unwrap();
    group.merge_own_commit(&owner_device).unwrap();
    group.carry(10, 1, 1, Vec::new());
    group.carry(20, 5, 1, vec![HeldKey::confirmed(4, [4u8; 32])]);
    let sealed = owner_device
        .seal_in(&group, 20, text("kept"), None, 1)
        .unwrap();
    let store = owner_device.export_store();
    let carried = group.carried();
    drop((owner_device, group));
    let restored = owner.device();
    restored.import_store(store);
    let group = restored
        .load_group(&group_id(4, 0), carried.clone(), None)
        .unwrap();
    assert_eq!(group.carried(), carried);
    assert_eq!(group.channel_epoch(20), Some(5));
    assert_eq!(body(&group.open_live(&sealed, 0).unwrap()), "kept");
    let _ = bob;
}

// -- State ----------------------------------------------------------------------

#[test]
fn a_device_restored_from_its_exported_store_keeps_its_groups_and_epoch_keys() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, owner_group, mut joined) = group_of(&owner, &[&bob], &readers);
    let (bob_device, bob_group) = joined.pop().unwrap();
    let sealed = owner_device
        .seal(&owner_group, text("kept"), None, 1)
        .unwrap();

    let store = bob_device.export_store();
    let carried = bob_group.carried();
    drop((bob_device, bob_group));
    let restored = bob.device();
    restored.import_store(store);
    let group = restored.load_group(&group_id(1, 0), carried, None).unwrap();
    assert_eq!(body(&group.open(&sealed).unwrap()), "kept");
    assert_eq!(group.members().len(), 2);
}

/// `cargo test --release -p moose-e2ee benchmark_3000_leaves -- --ignored --nocapture`
#[test]
#[ignore = "takes minutes; run by hand with --release"]
fn benchmark_3000_leaves() {
    let start = std::time::Instant::now();
    let result = benchmark(3000, 0, &|| start.elapsed().as_secs_f64() * 1000.0).unwrap();
    println!("{result:?}");
    // Creating a full-size group: under 10 s natively, and its commit,
    // welcome and tree fit the server's 32 MiB.
    assert!(result.create_ms < 10_000.0, "{result:?}");
    assert!(
        result.create_bytes.iter().sum::<usize>() <= 32 * 1024 * 1024,
        "{result:?}"
    );
}

#[test]
fn the_benchmark_runs_on_a_small_group() {
    let start = std::time::Instant::now();
    let result = benchmark(4, 2, &|| start.elapsed().as_secs_f64() * 1000.0).unwrap();
    assert_eq!(result.size, 4);
    assert!(result.later_adds_ms > 0.0, "{result:?}");
}

#[test]
fn a_signed_body_moved_into_another_epochs_envelope_does_not_open() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut owner_group, mut joined) = group_of(&owner, &[&bob], &readers);
    let (bob_device, mut bob_group) = joined.pop().unwrap();
    let first_epoch = owner_group.epoch();
    let original = owner_device
        .seal(&owner_group, text("old"), None, 1)
        .unwrap();

    log.admit(&owner, &carol);
    let after = log.readers(channel);
    let package = carol.device().key_package().unwrap();
    let commit = owner_device
        .reconcile(&mut owner_group, &after, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    owner_group.merge_own_commit(&owner_device).unwrap();
    bob_device
        .process_commit(&mut bob_group, &commit.commit, |_| Ok(after.clone()))
        .unwrap();

    // Bob takes the owner's signed plaintext from the old epoch and seals
    // it under the new epoch's key, as if the owner had sent it now.
    let envelope = pb::Envelope::decode(original.as_slice()).unwrap();
    let old_key = confirmed(bob_group.epoch_keys())[&first_epoch];
    let inner = XChaCha20Poly1305::new((&old_key).into())
        .decrypt(
            XNonce::from_slice(&envelope.nonce),
            Payload {
                msg: &envelope.ciphertext,
                aad: &envelope_aad(&1u64.to_be_bytes(), first_epoch),
            },
        )
        .unwrap();
    let epoch = bob_group.epoch();
    let key = confirmed(bob_group.epoch_keys())[&epoch];
    let nonce = [9u8; 24];
    let moved = pb::Envelope {
        group_id: 1u64.to_be_bytes().to_vec(),
        epoch,
        nonce: nonce.to_vec(),
        ciphertext: XChaCha20Poly1305::new((&key).into())
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &inner,
                    aad: &envelope_aad(&1u64.to_be_bytes(), epoch),
                },
            )
            .unwrap(),
        ..Default::default()
    };
    assert_eq!(
        owner_group.open(&moved.encode_to_vec()).unwrap_err(),
        EncryptionError::BadMessage
    );
}

#[test]
fn a_key_package_that_names_another_account_is_not_added() {
    let (owner, bob, mallory) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    // Bob's device, which bob's account lists, names mallory's.
    let impostor = device_of(&bob.device, mallory.id());
    let package = impostor.key_package().unwrap();
    let owner_device = owner.device();
    let mut group = owner_device.create_group(1, 0, readers.head).unwrap();
    assert!(
        owner_device
            .reconcile(&mut group, &readers, &|_| Some(package.clone()), false)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_keyring_cannot_replace_an_epoch_key_the_device_already_holds() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, owner_group, mut joined) = group_of(&owner, &[&bob], &readers);
    let (bob_device, mut bob_group) = joined.pop().unwrap();
    let epoch = bob_group.epoch();

    // A member answers with a wrong key for the current epoch.
    let (secret, ask) = bob_device.keyring_request();
    let pb::content::Kind::KeyringRequest(ask) = ask.kind.unwrap() else {
        unreachable!()
    };
    let keyring = pb::Keyring {
        keys: vec![pb::EpochKey {
            epoch,
            key: vec![0; 32],
        }],
    };
    let seal_key: [u8; 32] = ask.seal_key.as_slice().try_into().unwrap();
    let delivery = pb::Content {
        kind: Some(pb::content::Kind::KeyringDelivery(pb::KeyringDelivery {
            device_key: bob.device_key().to_vec(),
            request_seal_key: ask.seal_key.clone(),
            sealed_keyring: seal_keyring(&seal_key, &keyring.encode_to_vec()),
        })),
    };
    let delivery = bob_group
        .open(&owner_device.seal(&owner_group, delivery, None, 1).unwrap())
        .unwrap();
    assert_eq!(
        bob_device
            .accept_keyring(&mut bob_group, &secret, &delivery, &readers)
            .unwrap(),
        0
    );
    let later = owner_device
        .seal(&owner_group, text("still readable"), None, 2)
        .unwrap();
    assert_eq!(body(&bob_group.open(&later).unwrap()), "still readable");

    // A keyring too short to be a sealed box is malformed, not a wrong key.
    let short = pb::Content {
        kind: Some(pb::content::Kind::KeyringDelivery(pb::KeyringDelivery {
            device_key: bob.device_key().to_vec(),
            request_seal_key: ask.seal_key.clone(),
            sealed_keyring: vec![0; 10],
        })),
    };
    let short = bob_group
        .open(&owner_device.seal(&owner_group, short, None, 3).unwrap())
        .unwrap();
    assert_eq!(
        bob_device
            .accept_keyring(&mut bob_group, &secret, &short, &readers)
            .unwrap_err(),
        EncryptionError::Malformed
    );
}

#[test]
fn a_leaf_that_names_another_device_than_its_own_key_is_not_added() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    // Mallory's key signs a key package that names bob and his device.
    let mallory = SigningKey::generate();
    let provider = Provider::new().unwrap();
    let credential = CredentialWithKey {
        credential: BasicCredential::new(credential(&bob.id(), &bob.device_key())).into(),
        signature_key: mallory.public().to_vec().into(),
    };
    let bundle = KeyPackage::builder()
        .leaf_node_capabilities(capabilities())
        .build(CIPHERSUITE, &provider, &DeviceSigner(&mallory), credential)
        .unwrap();
    let package = MlsMessageOut::from(bundle.key_package().clone())
        .to_bytes()
        .unwrap();
    let owner_device = owner.device();
    let mut group = owner_device.create_group(1, 0, readers.head).unwrap();
    assert!(
        owner_device
            .reconcile(&mut group, &readers, &|_| Some(package.clone()), false)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_commit_naming_an_older_head_than_the_groups_is_refused() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let before = log.readers(channel);
    let (owner_device, mut owner_group, mut joined) = group_of(&owner, &[&bob, &carol], &before);
    let (carol_device, mut carol_group) = joined.pop().unwrap();

    log.by(
        &owner,
        Change::Kick(pb::Kick {
            member: bob.id().to_vec(),
            ..Default::default()
        }),
    );
    let after = log.readers(channel);
    let removal = owner_device
        .reconcile(&mut owner_group, &after, &|_| None, false)
        .unwrap()
        .unwrap();
    owner_group.merge_own_commit(&owner_device).unwrap();
    carol_device
        .process_commit(&mut carol_group, &removal.commit, |_| Ok(after.clone()))
        .unwrap();

    // A commit back at the head before the kick, re-adding bob. Carol's
    // replay answers truthfully for that older head.
    let bob_again = bob.device();
    let package = bob_again.key_package().unwrap();
    let rollback = owner_device
        .reconcile(&mut owner_group, &before, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    let epoch = carol_group.epoch();
    let refused = carol_device.process_commit(&mut carol_group, &rollback.commit, |head| {
        Ok(if head == before.head {
            before.clone()
        } else {
            after.clone()
        })
    });
    assert_eq!(refused, Err(EncryptionError::UnknownHead));
    assert_eq!(carol_group.epoch(), epoch);
    assert_eq!(carol_group.head(), Some(after.head));
}

#[test]
fn a_commit_whose_update_path_moves_a_leaf_to_a_device_the_log_does_not_entitle_is_refused() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut owner_group, mut joined) = group_of(&owner, &[&bob], &readers);
    let (bob_device, mut bob_group) = joined.pop().unwrap();

    // Bob's leaf moves to a device that his account doesn't list.
    let unlisted = SigningKey::generate();
    let credential = CredentialWithKey {
        credential: BasicCredential::new(credential(&bob.id(), &unlisted.public())).into(),
        signature_key: unlisted.public().to_vec().into(),
    };
    let bundle = bob_group
        .mls
        .self_update_with_new_signer(
            &bob_device.provider,
            &DeviceSigner(&bob_device.key),
            NewSignerBundle {
                signer: &DeviceSigner(&unlisted),
                credential_with_key: credential,
            },
            LeafNodeParameters::default(),
        )
        .unwrap();
    let (commit, _, _) = bundle.into_messages();
    let epoch = owner_group.epoch();
    let refused =
        owner_device.process_commit(&mut owner_group, &commit.to_bytes().unwrap(), |_| {
            Ok(readers.clone())
        });
    assert_eq!(refused, Err(EncryptionError::NotEntitled));
    assert_eq!(owner_group.epoch(), epoch);
}

/// An envelope at `epoch` of `group`, sealed with `key` and signed by
/// `signer`, which says it is of the account and the device `named`: built by
/// hand as a device holding a leaked or stale key could.
fn envelope_by(
    key: &[u8; 32],
    group_id: &[u8],
    epoch: u64,
    signer: &SigningKey,
    named: (PublicKey, PublicKey),
    content: pb::Content,
) -> Vec<u8> {
    let body = pb::SealedBody {
        group_id: group_id.to_vec(),
        epoch,
        sent_at: 1,
        content: Some(content),
        nonce: vec![0; 16],
        key_commitment: key_commitment(key).to_vec(),
        ..Default::default()
    };
    let sealed = pb::Sealed {
        body: Some(signer.sign(Purpose::Message, body.encode_to_vec())),
        account: named.0.to_vec(),
        device: named.1.to_vec(),
        padding: Vec::new(),
    };
    let nonce = [7u8; 24];
    let ciphertext = XChaCha20Poly1305::new(key.into())
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &sealed.encode_to_vec(),
                aad: &envelope_aad(group_id, epoch),
            },
        )
        .unwrap();
    pb::Envelope {
        group_id: group_id.to_vec(),
        epoch,
        nonce: nonce.to_vec(),
        ciphertext,
        key_mark: key_mark(key, &nonce).to_vec(),
    }
    .encode_to_vec()
}

/// Or one message could be made that opens as another for somebody else. Those
/// stored by apps that named none are still read.
#[test]
fn a_live_message_names_its_key_twice() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (_, owner_group, mut joined) = group_of(&owner, &[&bob], &readers);
    let (bob_device, bob_group) = joined.pop().unwrap();
    let newest = readers.head.sequence;
    let epoch = owner_group.epoch();
    let key = confirmed(owner_group.epoch_keys())[&epoch];
    let sealed = bob_device.seal(&bob_group, text("hello"), None, 2).unwrap();
    assert!(owner_group.open_live(&sealed, newest).is_ok());
    let mut without = pb::Envelope::decode(sealed.as_slice()).unwrap();
    without.key_mark.clear();
    let without = without.encode_to_vec();
    assert!(!is_marked(&without) && is_marked(&sealed));
    assert_eq!(
        owner_group.open_live(&without, newest).unwrap_err(),
        EncryptionError::Malformed
    );
    assert!(owner_group.open(&without).is_ok());
    // Marked, and with a body that names no key.
    let plain = owner_group.sealed_plaintext(&sealed).unwrap();
    let mut plain = pb::Sealed::decode(plain.as_slice()).unwrap();
    let mut body = pb::SealedBody::decode(plain.body.unwrap().body.as_slice()).unwrap();
    body.key_commitment.clear();
    let signer = SigningKey::from_seed(&bob.device.to_seed());
    plain.body = Some(signer.sign(Purpose::Message, body.encode_to_vec()));
    let unnamed = enveloped(&plain.encode_to_vec(), bob_group.name(), epoch, key);
    let unnamed = marked(&unnamed, key);
    assert_eq!(
        owner_group.open_live(&unnamed, newest).unwrap_err(),
        EncryptionError::BadMessage
    );
}

#[test]
fn a_live_message_opens_only_at_a_head_the_log_allows_the_current_epoch_and_from_a_current_member()
{
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut owner_group, mut joined) = group_of(&owner, &[&bob, &carol], &readers);
    let (carol_device, mut carol_group) = joined.pop().unwrap();
    let (bob_device, bob_group) = joined.pop().unwrap();
    let old_epoch = bob_group.epoch();
    let old_key = confirmed(bob_group.epoch_keys())[&old_epoch];

    let live = owner_device
        .seal(&owner_group, text("now"), None, 1)
        .unwrap();
    assert_eq!(
        body(&carol_group.open_live(&live, readers.head.sequence).unwrap()),
        "now"
    );

    log.by(
        &owner,
        Change::Kick(pb::Kick {
            member: bob.id().to_vec(),
            ..Default::default()
        }),
    );
    let after = log.readers(channel);
    // Until the removal is committed, nothing opens live, even from a
    // member who stays.
    assert_eq!(
        carol_group
            .open_live(&live, after.head.sequence)
            .unwrap_err(),
        EncryptionError::BehindLog
    );
    let removal = owner_device
        .reconcile(&mut owner_group, &after, &|_| None, false)
        .unwrap()
        .unwrap();
    owner_group.merge_own_commit(&owner_device).unwrap();
    carol_device
        .process_commit(&mut carol_group, &removal.commit, |_| Ok(after.clone()))
        .unwrap();

    // Bob, never applying his removal, still seals at his last epoch: that
    // is history, not a live message.
    let stale = bob_device
        .seal(&bob_group, text("still here"), None, 2)
        .unwrap();
    assert_eq!(
        carol_group
            .open_live(&stale, after.head.sequence)
            .unwrap_err(),
        EncryptionError::StaleEpoch(old_epoch)
    );
    assert_eq!(body(&carol_group.open(&stale).unwrap()), "still here");

    // Holding the current epoch's key (leaked to him) does not make bob a
    // member.
    let epoch = carol_group.epoch();
    let current_key = confirmed(carol_group.epoch_keys())[&epoch];
    assert_ne!(current_key, old_key);
    let leaked = envelope_by(
        &current_key,
        &1u64.to_be_bytes(),
        epoch,
        &bob.device,
        (bob.id(), bob.device_key()),
        text("let me in"),
    );
    assert_eq!(
        carol_group
            .open_live(&leaked, after.head.sequence)
            .unwrap_err(),
        EncryptionError::NotEntitled
    );
}

#[test]
fn a_keyring_from_a_member_whose_identity_may_not_read_history_is_refused() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    log.by(
        &owner,
        deny_everyone(channel, Permissions::READ_MESSAGE_HISTORY),
    );
    let readers = log.readers(channel);
    assert!(!readers.history.contains(&carol.id()));
    let (_, _, mut joined) = group_of(&owner, &[&bob, &carol], &readers);
    let (carol_device, carol_group) = joined.pop().unwrap();
    let (bob_device, mut bob_group) = joined.pop().unwrap();

    // Carol's replay wrongly lets both of them read history, so she
    // answers him.
    let mut wrong = readers.clone();
    wrong.history.insert(bob.id());
    wrong.history.insert(carol.id());
    let (secret, ask) = bob_device.keyring_request();
    let request = carol_group
        .open(&bob_device.seal(&bob_group, ask, None, 1).unwrap())
        .unwrap();
    let answer = carol_device
        .answer_keyring(&carol_group, &request, &wrong, readers.head.sequence)
        .unwrap();
    let delivery = bob_group
        .open(&carol_device.seal(&carol_group, answer, None, 2).unwrap())
        .unwrap();
    let mut entitled = readers.clone();
    entitled.history.insert(bob.id());
    assert_eq!(
        bob_device
            .accept_keyring(&mut bob_group, &secret, &delivery, &entitled)
            .unwrap_err(),
        EncryptionError::NotEntitled
    );
    // From a device no longer in the channel, the same.
    let mut carol_gone = entitled.clone();
    carol_gone.history.insert(carol.id());
    carol_gone.devices.remove(&carol.device_key());
    assert_eq!(
        bob_device
            .accept_keyring(&mut bob_group, &secret, &delivery, &carol_gone)
            .unwrap_err(),
        EncryptionError::NotEntitled
    );
    // Once carol may read history, her keyring is taken.
    let mut carol_allowed = entitled.clone();
    carol_allowed.history.insert(carol.id());
    assert!(
        bob_device
            .accept_keyring(&mut bob_group, &secret, &delivery, &carol_allowed)
            .is_ok()
    );
}

#[test]
fn a_commit_carrying_an_update_proposal_to_a_device_the_log_does_not_entitle_is_refused() {
    // The API never stores another member's proposal; this builds the case
    // with OpenMLS directly, as a later proposal path or a hostile client
    // could, so the receiver's own check is what refuses it.
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut owner_group, mut joined) = group_of(&owner, &[&bob, &carol], &readers);
    let (carol_device, mut carol_group) = joined.pop().unwrap();
    let (bob_device, mut bob_group) = joined.pop().unwrap();

    let unlisted = SigningKey::generate();
    let (proposal, _) = bob_group
        .mls
        .propose_self_update_with_new_signer(
            &bob_device.provider,
            &DeviceSigner(&bob_device.key),
            NewSignerBundle {
                signer: &DeviceSigner(&unlisted),
                credential_with_key: CredentialWithKey {
                    credential: BasicCredential::new(credential(&bob.id(), &unlisted.public()))
                        .into(),
                    signature_key: unlisted.public().to_vec().into(),
                },
            },
            LeafNodeParameters::default(),
        )
        .unwrap();
    let proposal = proposal.to_bytes().unwrap();
    for (device, group) in [
        (&owner_device, &mut owner_group),
        (&carol_device, &mut carol_group),
    ] {
        let message = MlsMessageIn::tls_deserialize_exact(proposal.as_slice()).unwrap();
        let processed = group
            .mls
            .process_message(
                &device.provider,
                message.try_into_protocol_message().unwrap(),
            )
            .unwrap();
        let ProcessedMessageContent::ProposalMessage(queued) = processed.into_content() else {
            panic!("expected a proposal");
        };
        group
            .mls
            .store_pending_proposal(device.provider.storage(), *queued)
            .unwrap();
    }
    let bundle = owner_group
        .mls
        .commit_builder()
        .consume_proposal_store(true)
        .load_psks(owner_device.provider.storage())
        .unwrap()
        .build(
            owner_device.provider.rand(),
            owner_device.provider.crypto(),
            &DeviceSigner(&owner_device.key),
            |_| true,
        )
        .unwrap()
        .stage_commit(&owner_device.provider)
        .unwrap();
    let (commit, _, _) = bundle.into_messages();
    let epoch = carol_group.epoch();
    let refused =
        carol_device.process_commit(&mut carol_group, &commit.to_bytes().unwrap(), |_| {
            Ok(readers.clone())
        });
    assert_eq!(refused, Err(EncryptionError::NotEntitled));
    assert_eq!(carol_group.epoch(), epoch);
}

/// Devices that each name an account they aren't of, and how: `bob`, a member,
/// lets in a phone and takes it off again.
fn made_up_accounts(
    log: &mut Log,
    owner: &Person,
    bob: &mut Person,
) -> [(&'static str, Device); 4] {
    let phone = bob.add_device();
    log.by(bob, steps(bob, 1));
    bob.remove(&phone.public());
    log.by(bob, steps(bob, 2));
    let (stranger, new) = (Person::new(), SigningKey::generate());
    [
        ("an account that isn't there", stranger.device()),
        ("a member who doesn't list it", device_of(&new, bob.id())),
        ("whom it was taken off", device_of(&phone, bob.id())),
        ("another than its own", device_of(&bob.device, owner.id())),
    ]
}

/// Anybody can make a leaf that names any account. It is held against the log
/// wherever one comes in.
#[test]
fn leaf_with_made_up_account_is_refused() {
    let (owner, mut bob) = (Person::new(), Person::new());
    let (carol, dave, erin) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    for person in [&bob, &carol, &dave, &erin] {
        log.admit(&owner, person);
    }
    let channel = log.channel(&owner);
    let devices = made_up_accounts(&mut log, &owner, &mut bob);
    let truth = log.readers(channel);
    for (what, device) in devices {
        let leaf = (device.identity(), device.device_key());
        let package = device.key_package().unwrap();
        // A key package to add.
        let owner_device = owner.device();
        let mut alone = owner_device.create_group(1, 0, truth.head).unwrap();
        let commit = owner_device.reconcile(&mut alone, &truth, &|_| Some(package.clone()), false);
        assert!(commit.unwrap().is_none(), "{what}: a package");

        // A commit that adds it, by an app that does so all the same.
        let mut lies = truth.clone();
        lies.devices.insert(leaf.1, leaf.0);
        let lied = |_| Ok(lies.clone());
        let told = |_| Ok(truth.clone());
        let refused = Err(EncryptionError::NotEntitled);
        let (owner_device, mut owner_group, mut joined) =
            group_of(&owner, &[&carol, &erin], &truth);
        let (erin_device, mut erin_group) = joined.pop().unwrap();
        let (carol_device, mut carol_group) = joined.pop().unwrap();
        let its = |d: &PublicKey| (*d == leaf.1).then(|| package.clone());
        let adds = owner_device.reconcile(&mut owner_group, &lies, &its, false);
        let adds = adds.unwrap().unwrap();
        owner_group.merge_own_commit(&owner_device).unwrap();
        assert!(owner_group.members().contains(&leaf), "{what}");
        let (epoch, members) = (carol_group.epoch(), carol_group.members());
        let taken = carol_device.process_commit(&mut carol_group, &adds.commit, told);
        assert_eq!(taken, refused, "{what}: a commit that adds it");
        assert_eq!(
            (carol_group.epoch(), carol_group.members()),
            (epoch, members)
        );

        // What a later commit leaves in the group, where a member's app took
        // the first, and a welcome to it.
        let taken = erin_device.process_commit(&mut erin_group, &adds.commit, lied);
        assert_eq!(taken, Ok(owner.id()), "{what}");
        let dave_device = dave.device();
        let daves = dave_device.last_resort_key_package().unwrap();
        let his = |d: &PublicKey| (*d == dave.device_key()).then(|| daves.clone());
        let next = owner_device.reconcile(&mut owner_group, &lies, &his, false);
        let next = next.unwrap().unwrap();
        owner_group.merge_own_commit(&owner_device).unwrap();
        let taken = erin_device.process_commit(&mut erin_group, &next.commit, told);
        assert_eq!(taken, refused, "{what}: a commit that leaves it");
        let (welcome, tree) = (next.welcome.unwrap(), next.tree.unwrap());
        let hint = commit_head_hint(&next.commit);
        let joins = dave_device.join_at(&welcome, &tree, hint, told);
        assert_eq!(
            joins.map(|_| ()),
            Err(EncryptionError::NotEntitled),
            "{what}: a welcome"
        );
        // It is this leaf alone that they are refused for.
        assert!(
            dave_device.join_at(&welcome, &tree, hint, lied).is_ok(),
            "{what}"
        );
        // Whoever commits by the log takes it out.
        let out = owner_device.reconcile(&mut owner_group, &truth, &|_| None, false);
        assert!(out.unwrap().is_some(), "{what}");
        owner_group.merge_own_commit(&owner_device).unwrap();
        assert!(!owner_group.members().contains(&leaf), "{what}");
    }
}

/// As a live message it is refused. As history it opens, and the log says that
/// the device isn't the account's.
#[test]
fn message_with_made_up_account_is_refused() {
    let (owner, mut bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let devices = made_up_accounts(&mut log, &owner, &mut bob);
    let readers = log.readers(channel);
    let (_, owner_group, mut joined) = group_of(&owner, &[&bob], &readers);
    let (_, bob_group) = joined.pop().unwrap();
    let epoch = owner_group.epoch();
    let key = confirmed(owner_group.epoch_keys())[&epoch];
    let newest = readers.head.sequence;
    let message = |signer: &SigningKey, named| {
        let content = text("who am I?");
        envelope_by(&key, &1u64.to_be_bytes(), epoch, signer, named, content)
    };
    let known = |opened: &Opened| {
        let (account, device) = (&opened.identity, &opened.device);
        log.state.sender_known(account, device, log.time)
    };
    for (what, device) in devices {
        let named = (device.identity(), device.device_key());
        let message = message(&device.key, named);
        let live = bob_group.open_live(&message, newest);
        assert_eq!(live, Err(EncryptionError::NotEntitled), "{what}");
        let opened = bob_group.open(&message).unwrap();
        assert_eq!((opened.identity, opened.device), named, "{what}");
        assert!(!known(&opened), "{what}");
    }
    let good = message(&bob.device, (bob.id(), bob.device_key()));
    let opened = bob_group.open_live(&good, newest).unwrap();
    assert!(known(&opened));
}

#[test]
fn readers_change_with_a_kick_or_a_history_overwrite_and_not_with_a_rename() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let start = log.readers(channel);
    log.by(
        &owner,
        Change::SetCommunity(pb::SetCommunity {
            name: Some("Renamed".into()),
            ..Default::default()
        }),
    );
    let renamed = log.readers(channel);
    assert_ne!(renamed.head, start.head);
    assert!(!renamed.changed_since(&start));
    log.by(
        &owner,
        deny_everyone(channel, Permissions::READ_MESSAGE_HISTORY),
    );
    let no_history = log.readers(channel);
    assert!(no_history.changed_since(&renamed));
    log.by(
        &owner,
        Change::Kick(pb::Kick {
            member: bob.id().to_vec(),
            ..Default::default()
        }),
    );
    assert!(log.readers(channel).changed_since(&no_history));
}

#[test]
fn the_largest_entries_answer_seals_beside_the_largest_gossiped_entry() {
    let person = Person::new();
    let device = person.device();
    let group = device
        .create_group(
            1,
            0,
            Head {
                sequence: 0,
                hash: [0; 32],
            },
        )
        .unwrap();
    let largest = Signed {
        body: vec![7; moose_log::community::MAX_ENTRY_BYTES],
        signature: vec![0; 64],
        second: Vec::new(),
    };
    let entries = moose_log::gossip::answer(&vec![largest.clone(); 20], 0, u64::MAX);
    assert!(entries.len() > 1);
    let content = pb::Content {
        kind: Some(pb::content::Kind::EntriesDelivery(pb::EntriesDelivery {
            entries,
        })),
    };
    device
        .seal(&group, content, Some(largest), u64::MAX)
        .unwrap();
}

#[test]
fn a_keyring_pages_back_newest_first_and_its_largest_page_seals_beside_the_largest_entry() {
    let held = |epochs: std::ops::RangeInclusive<u64>| -> BTreeMap<u64, Vec<Held>> {
        epochs
            .map(|e| (e, vec![Held::confirmed([e as u8; 32])]))
            .collect()
    };
    let keys = held(1..=MAX_KEYRING_KEYS as u64 + 5);
    let newest = keyring_page(&keys, &[], None);
    assert_eq!(newest.keys.len(), MAX_KEYRING_KEYS);
    assert_eq!(newest.keys[0].epoch, MAX_KEYRING_KEYS as u64 + 5);
    let oldest_received = newest.keys.last().unwrap().epoch;
    assert_eq!(oldest_received, 6);
    let next = keyring_page(&keys, &[], Some(oldest_received));
    assert_eq!(
        next.keys.iter().map(|k| k.epoch).collect::<Vec<_>>(),
        vec![5, 4, 3, 2, 1]
    );
    assert!(keyring_page(&keys, &[], Some(1)).keys.is_empty());
    let with_zero = held(0..=MAX_KEYRING_KEYS as u64 + 5);
    assert!(keyring_page(&with_zero, &[], Some(0)).keys.is_empty());

    // The largest page, sealed to a request key and delivered beside the
    // largest gossiped entry, fits a sealed message.
    let person = Person::new();
    let device = person.device();
    let group = device
        .create_group(
            1,
            0,
            Head {
                sequence: 0,
                hash: [0; 32],
            },
        )
        .unwrap();
    let (secret, _) = device.keyring_request();
    let public = *x25519_dalek::PublicKey::from(&secret.0).as_bytes();
    let content = pb::Content {
        kind: Some(pb::content::Kind::KeyringDelivery(pb::KeyringDelivery {
            device_key: person.device_key().to_vec(),
            request_seal_key: public.to_vec(),
            sealed_keyring: seal_keyring(&public, &newest.encode_to_vec()),
        })),
    };
    let largest = Signed {
        body: vec![7; moose_log::community::MAX_ENTRY_BYTES],
        signature: vec![0; 64],
        second: Vec::new(),
    };
    device
        .seal(&group, content, Some(largest), u64::MAX)
        .unwrap();
}

#[test]
fn a_keyring_answer_holds_only_the_epochs_below_the_one_asked() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut owner_group, _) = group_of(&owner, &[], &readers);
    log.admit(&owner, &bob);
    let after = log.readers(channel);
    let bob_device = bob.device();
    let package = bob_device.key_package().unwrap();
    let commit = owner_device
        .reconcile(&mut owner_group, &after, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    owner_group.merge_own_commit(&owner_device).unwrap();
    let bob_group = bob_device
        .join_at(
            commit.welcome.as_ref().unwrap(),
            commit.tree.as_deref().unwrap(),
            commit_head_hint(&commit.commit),
            |_| Ok(after.clone()),
        )
        .unwrap();
    let newest = owner_group.epoch();
    assert!(newest >= 1);

    let (secret, ask) = bob_device.keyring_request_before(newest);
    let request = owner_group
        .open(&bob_device.seal(&bob_group, ask, None, 2).unwrap())
        .unwrap();
    let answer = owner_device
        .answer_keyring(&owner_group, &request, &after, after.head.sequence)
        .unwrap();
    let Some(pb::content::Kind::KeyringDelivery(d)) = answer.kind else {
        panic!("not a keyring delivery");
    };
    let opened = open_keyring(&secret.0, &d.sealed_keyring).unwrap();
    let keyring = pb::Keyring::decode(opened.as_slice()).unwrap();
    let epochs: Vec<u64> = keyring.keys.iter().map(|k| k.epoch).collect();
    assert_eq!(epochs, (0..newest).rev().collect::<Vec<_>>());
}

/// Applies `change` by `author` and checks the tracker against a full
/// recomputation of every channel, and that it reports exactly the
/// channels whose readers changed.
fn track(log: &mut Log, tracker: &mut ReaderTracker, author: &Person, change: Change) {
    let before: BTreeMap<Id, Readers> = log
        .state
        .channels
        .keys()
        .map(|&c| (c, log.readers(c)))
        .collect();
    let applied = log.by(author, change);
    let mut changed = tracker.observe(&log.state, &applied.effect, &|_| None);
    changed.sort();
    ASSIGNED.with(|a| a.borrow_mut().take_in(log, tracker, &changed));
    let mut expected = Vec::new();
    for &channel in log.state.channels.keys() {
        let now = log.readers(channel);
        assert_eq!(tracker.readers[&channel], now, "channel {channel}");
        if before.get(&channel).is_none_or(|b| now.changed_since(b)) {
            expected.push(channel);
            assert_eq!(tracker.newest(channel), Some(log.state.head_sequence));
        }
    }
    assert_eq!(changed, expected);
    assert_eq!(tracker.readers.len(), log.state.channels.len());

    // Every channel's readers at every earlier head are found again, as a
    // commit or welcome naming that head needs them.
    let now: BTreeMap<Id, Readers> = log
        .state
        .channels
        .keys()
        .map(|&c| (c, log.readers(c)))
        .collect();
    SEEN.with(|seen| {
        let mut seen = seen.borrow_mut();
        if seen
            .last()
            .is_some_and(|(s, _)| *s >= log.state.head_sequence)
        {
            seen.clear();
        }
        seen.push((log.state.head_sequence, now.clone()));
        for (sequence, then) in seen.iter() {
            for &channel in log.state.channels.keys() {
                let found = tracker.readers_at(channel, *sequence);
                match then.get(&channel) {
                    None => assert!(found.is_none(), "channel {channel} at {sequence}"),
                    Some(expected) => {
                        let found = found.expect("readers at an earlier head");
                        assert_eq!(
                            (&found.devices, &found.history),
                            (&expected.devices, &expected.history),
                            "channel {channel} at {sequence}"
                        );
                    }
                }
            }
        }
    });

    // Trackers that skipped reader work until a device was listed agree
    // with the full one from then on, for every channel that device reads.
    WAITERS.with(|waiters| {
        for w in waiters.borrow_mut().iter_mut() {
            let was_waiting = w.tracker.waiting();
            let mut changed = w.tracker.observe(&log.state, &applied.effect, &|_| None);
            if was_waiting && !w.tracker.waiting() {
                // Every channel is new to it, for the engine to follow.
                changed.sort();
                assert_eq!(changed, now.keys().copied().collect::<Vec<_>>());
            }
            if w.tracker.waiting() {
                assert!(
                    !log.state.members.contains_key(&w.identity)
                        || log.state.head_sequence < w.from
                        || !now.values().any(|r| r.devices.contains_key(&w.device)),
                    "a tracker still waits for a device that reads"
                );
                continue;
            }
            let rebuilt = *w.rebuilt.get_or_insert(log.state.head_sequence);
            // Its assignment, built from the state where it stopped waiting,
            // agrees with the full one once it takes the others' names.
            let first = w.assignment.is_none();
            let assignment = w
                .assignment
                .get_or_insert_with(|| Assignment::new(GroupMode::Shared));
            assignment.update(&log.state, &w.tracker, &changed);
            ASSIGNED.with(|a| {
                let full = &a.borrow().shared;
                if first {
                    let names = full
                        .groups()
                        .iter()
                        .map(|(&name, g)| (name, g.channels.clone()))
                        .collect();
                    assignment.rename(&names).expect("the same groups");
                }
                assert_eq!(groups_of(assignment), groups_of(full));
                for (&name, g) in full.groups() {
                    assert!(assignment.group(name).unwrap().newest >= g.newest);
                }
            });
            for (&channel, readers) in &now {
                assert_eq!(w.tracker.readers[&channel], *readers, "channel {channel}");
                if !readers.devices.contains_key(&w.device) {
                    continue;
                }
                let (full, skipped) = (tracker.newest(channel), w.tracker.newest(channel));
                if w.from == 0 {
                    assert_eq!(skipped, full, "newest of channel {channel}");
                } else {
                    // Never older than the true newest change: a group is
                    // never taken as up to date when it isn't.
                    assert!(skipped >= full, "newest of channel {channel}");
                }
                SEEN.with(|seen| {
                    for (sequence, then) in seen.borrow().iter() {
                        let found = w.tracker.readers_at(channel, *sequence);
                        if *sequence < rebuilt {
                            assert!(found.is_none(), "channel {channel} at {sequence}");
                        } else if let Some(expected) = then.get(&channel) {
                            let found = found.expect("readers since the rebuild");
                            assert_eq!(found.devices, expected.devices);
                            assert_eq!(found.history, expected.history);
                        }
                    }
                });
            }
        }
    });
}

/// Starts `track`'s assignments from the entry `log` stands at.
fn start_assigned(log: &Log, tracker: &ReaderTracker, changed: &[Id]) {
    ASSIGNED.with(|a| {
        let mut a = a.borrow_mut();
        *a = Assigned::default();
        a.take_in(log, tracker, changed);
    });
}

/// A tracker that skips reader work until `device` is listed.
struct Waiter {
    identity: PublicKey,
    device: PublicKey,
    from: u64,
    tracker: ReaderTracker,
    /// The sequence at which it stopped waiting.
    rebuilt: Option<u64>,
    /// Its shared assignment, from when it stopped waiting.
    assignment: Option<Assignment>,
}

/// Each group's name and channels.
fn groups_of(a: &Assignment) -> Vec<(Id, Vec<Id>)> {
    a.groups()
        .iter()
        .map(|(&name, g)| (name, g.channels.iter().copied().collect()))
        .collect()
}

/// The assignments `track` keeps beside its tracker: shared and
/// per-channel ones told only the channels whose readers changed, and a
/// shared one told every channel after every entry.
struct Assigned {
    shared: Assignment,
    full: Assignment,
    per_channel: Assignment,
    /// The shared assignment's groups after each entry it took in.
    names: Vec<(u64, BTreeMap<Id, BTreeSet<Id>>)>,
}

impl Default for Assigned {
    fn default() -> Self {
        Assigned {
            shared: Assignment::new(GroupMode::Shared),
            full: Assignment::new(GroupMode::Shared),
            per_channel: Assignment::new(GroupMode::PerChannel),
            names: Vec::new(),
        }
    }
}

impl Assigned {
    /// Takes in the entry `log` just applied, and checks the assignments.
    fn take_in(&mut self, log: &Log, tracker: &ReaderTracker, changed: &[Id]) {
        let state = &log.state;
        let text: Vec<Id> = state
            .channels
            .iter()
            .filter(|(_, c)| c.kind == moose_log::community::ChannelKind::Text)
            .map(|(&id, _)| id)
            .collect();
        let before = self.shared.clone();
        let change = self.shared.update(state, tracker, changed);
        // Digests shared by channels that changed alike are those each has.
        let mut plain = before.clone();
        assert_eq!(plain.update_one_by_one(state, tracker, changed), change);
        assert_eq!(plain, self.shared);
        // The groups after every entry so far, deleted channels' included,
        // are still answered for that entry.
        self.names.push((
            state.head_sequence,
            self.shared
                .groups()
                .iter()
                .map(|(&n, g)| (n, g.channels.clone()))
                .collect(),
        ));
        for (sequence, names) in &self.names {
            assert_eq!(
                &self.shared.names_at(*sequence),
                names,
                "names at {sequence}"
            );
        }
        let all: Vec<Id> = state.channels.keys().copied().collect();
        self.full.update(state, tracker, &all);
        let mut plain = self.per_channel.clone();
        let change_here = self.per_channel.update(state, tracker, changed);
        assert_eq!(
            plain.update_one_by_one(state, tracker, changed),
            change_here
        );
        assert_eq!(plain, self.per_channel);

        // One group per channel, named by it, committed at the channel's
        // newest change, as before shared groups.
        assert_eq!(self.per_channel.groups().len(), text.len());
        for &channel in &text {
            assert_eq!(self.per_channel.group_of(channel), Some(channel));
            assert_eq!(
                Some(self.per_channel.group(channel).unwrap().newest),
                tracker.newest(channel),
                "channel {channel}"
            );
        }

        // Every text channel in exactly one group; a group's channels read
        // by the same devices; no two groups read by the same devices; a
        // group committed no earlier than any of its channels' changes.
        let mut seen = BTreeSet::new();
        let mut reader_sets = Vec::new();
        for (&name, g) in self.shared.groups() {
            assert!(!g.channels.is_empty());
            let readers = &tracker.readers[g.channels.first().unwrap()].devices;
            for &channel in &g.channels {
                assert!(seen.insert(channel), "channel {channel} twice");
                assert_eq!(self.shared.group_of(channel), Some(name));
                assert_eq!(&tracker.readers[&channel].devices, readers);
                assert!(Some(g.newest) >= tracker.newest(channel));
            }
            assert!(
                !reader_sets.contains(&readers),
                "two groups, one reader set"
            );
            reader_sets.push(readers);
        }
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), text);

        // Told every channel, or only those that changed: the same.
        assert_eq!(groups_of(&self.full), groups_of(&self.shared));
        for &channel in &text {
            for sequence in 0..=state.head_sequence {
                assert_eq!(
                    self.full.group_at(channel, sequence),
                    self.shared.group_at(channel, sequence)
                );
            }
        }

        // What it reports is what changed.
        for &channel in &text {
            let (was, now) = (before.group_of(channel), self.shared.group_of(channel));
            let placed = change.placed.iter().find(|p| p.channel == channel);
            if was == now {
                assert!(placed.is_none(), "channel {channel} reported placed");
            } else {
                let placed = placed.expect("a placement reported");
                assert_eq!((placed.from, Some(placed.to)), (was, now));
                assert_eq!(self.shared.group_at(channel, state.head_sequence), now);
                assert!(change.changed.contains(&placed.to));
            }
        }
        for name in &change.started {
            assert!(before.group(*name).is_none() && self.shared.group(*name).is_some());
        }
        for name in before.groups().keys() {
            assert_eq!(
                self.shared.group(*name).is_none(),
                change.ended.contains(name),
                "group {name}"
            );
        }
    }
}

impl Waiter {
    fn new(identity: PublicKey, device: PublicKey, from: u64) -> Self {
        Waiter {
            identity,
            device,
            from,
            tracker: ReaderTracker::with_history().waiting_for(identity, device, from),
            rebuilt: None,
            assignment: None,
        }
    }
}

thread_local! {
    /// Each channel's readers after every entry `track` took in, by
    /// sequence, in the test running on this thread.
    static SEEN: std::cell::RefCell<Vec<(u64, BTreeMap<Id, Readers>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Trackers `track` also feeds, in the test running on this thread.
    static WAITERS: std::cell::RefCell<Vec<Waiter>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Assignments `track` also feeds, in the test running on this thread.
    static ASSIGNED: std::cell::RefCell<Assigned> = std::cell::RefCell::new(Assigned::default());
}

#[test]
fn the_reader_tracker_matches_a_full_recomputation_after_every_kind_of_entry() {
    let (owner, bob, mut carol, dave, mut erin) = (
        Person::new(),
        Person::new(),
        Person::new(),
        Person::new(),
        Person::new(),
    );
    let mut log = Log::found(&owner);
    let mut tracker = ReaderTracker::with_history();
    tracker.observe(&log.state, &Effect::AccessChanged, &|_| None);
    let general = log.channel(&owner);
    let changed = tracker.observe(&log.state, &Effect::AccessChanged, &|_| None);
    start_assigned(&log, &tracker, &changed);
    // A joining device, a device added later, and a restored device whose
    // groups all stand at sequence 12 or later.
    let erins_phone = SigningKey::generate();
    let phone = erins_phone.public();
    WAITERS.with(|w| {
        *w.borrow_mut() = vec![
            Waiter::new(erin.id(), erin.device_key(), 0),
            Waiter::new(erin.id(), phone, 0),
            Waiter::new(owner.id(), owner.device_key(), 12),
        ]
    });
    let code = |p: &Person| p.id().to_vec();
    for p in [&bob, &carol, &dave, &erin] {
        track(
            &mut log,
            &mut tracker,
            &owner,
            Change::CreateInvite(pb::CreateInvite {
                code_hash: moose_log::community::invite_code_hash(&code(p)).to_vec(),
                expires_at: 0,
                max_uses: 0,
                ..Default::default()
            }),
        );
        track(
            &mut log,
            &mut tracker,
            p,
            Change::Join(pb::Join {
                invite_code: code(p),
                steps: p.state.signed(),
                ..Default::default()
            }),
        );
    }
    track(
        &mut log,
        &mut tracker,
        &owner,
        Change::CreateChannel(pb::CreateChannel {
            forum: false,
            sealed_name: Default::default(),
            sealed_topic: Default::default(),
            kind: pb::ChannelKind::Text as i32,
            name: "staff".into(),
            category: 0,
            topic: String::new(),
            position: 0,
            ..Default::default()
        }),
    );
    let staff = log.state.head_sequence;
    track(
        &mut log,
        &mut tracker,
        &owner,
        deny_everyone(staff, Permissions::VIEW_CHANNEL),
    );
    track(
        &mut log,
        &mut tracker,
        &owner,
        deny_everyone(general, Permissions::READ_MESSAGE_HISTORY),
    );
    track(
        &mut log,
        &mut tracker,
        &owner,
        Change::SetCommunity(pb::SetCommunity {
            name: Some("Renamed".into()),
            ..Default::default()
        }),
    );
    track(
        &mut log,
        &mut tracker,
        &owner,
        Change::Kick(pb::Kick {
            member: bob.id().to_vec(),
            ..Default::default()
        }),
    );
    // Carol lets in a tablet. Then comes a chain of hers that parted before
    // that and was renewed, as she came back by her recovery key: it takes the
    // place of the first, and the tablet reads no channel.
    let mut back = carol.clone();
    let tablet = carol.add_device().public();
    track(&mut log, &mut tracker, &carol, steps(&carol, 1));
    let owner_of = |tracker: &ReaderTracker, device: &PublicKey| {
        let readers = &tracker.readers[&general];
        readers.devices.get(device).copied()
    };
    assert_eq!(owner_of(&tracker, &tablet), Some(carol.id()));
    back.come_back();
    track(&mut log, &mut tracker, &back, steps(&back, 1));
    assert_eq!(owner_of(&tracker, &back.device_key()), Some(carol.id()));
    assert_eq!(owner_of(&tracker, &tablet), None);
    assert_eq!(owner_of(&tracker, &carol.device_key()), None);
    track(&mut log, &mut tracker, &dave, Change::Leave(pb::Leave {}));

    // A role that lets its holders into the staff channel, given to Erin,
    // then a device added to her account, then the role taken away.
    track(
        &mut log,
        &mut tracker,
        &owner,
        Change::CreateRole(pb::CreateRole {
            name: "staff".into(),
            permissions: Permissions::SEND_MESSAGES.0,
            ..Default::default()
        }),
    );
    let role = log.state.head_sequence;
    let allow_role = |target: pb::set_overwrite::Target, allow: Permissions| {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(target),
            subject: Some(pb::set_overwrite::Subject::Role(role)),
            allow: allow.0,
            deny: 0,
        })
    };
    let erins = erin.id().to_vec();
    let set_roles = |roles: Vec<Id>| {
        Change::SetMemberRoles(pb::SetMemberRoles {
            member: erins.clone(),
            roles,
        })
    };
    track(
        &mut log,
        &mut tracker,
        &owner,
        allow_role(
            pb::set_overwrite::Target::Channel(staff),
            Permissions::VIEW_CHANNEL,
        ),
    );
    track(&mut log, &mut tracker, &owner, set_roles(vec![role]));
    erin.let_in(&erins_phone);
    track(&mut log, &mut tracker, &erin, steps(&erin, 1));
    assert_eq!(
        tracker.readers[&staff].devices.get(&phone),
        Some(&erin.id())
    );
    track(&mut log, &mut tracker, &owner, set_roles(vec![]));

    // An open channel before a hidden one, the role given to Erin, then
    // let into the hidden channel by an overwrite (every member worked
    // out again), then taken away.
    let channel = |name: &str| {
        Change::CreateChannel(pb::CreateChannel {
            kind: pb::ChannelKind::Text as i32,
            name: name.into(),
            ..Default::default()
        })
    };
    track(&mut log, &mut tracker, &owner, channel("lobby"));
    track(&mut log, &mut tracker, &owner, channel("vault"));
    let vault = log.state.head_sequence;
    track(
        &mut log,
        &mut tracker,
        &owner,
        deny_everyone(vault, Permissions::VIEW_CHANNEL),
    );
    track(&mut log, &mut tracker, &owner, set_roles(vec![role]));
    track(
        &mut log,
        &mut tracker,
        &owner,
        allow_role(
            pb::set_overwrite::Target::Channel(vault),
            Permissions::VIEW_CHANNEL,
        ),
    );
    track(&mut log, &mut tracker, &owner, set_roles(vec![]));

    // A category whose overwrites reach only its synced channels, and a
    // channel moved into it.
    track(
        &mut log,
        &mut tracker,
        &owner,
        Change::CreateCategory(pb::CreateCategory {
            sealed_name: Default::default(),
            name: "private".into(),
            position: 0,
        }),
    );
    let category = log.state.head_sequence;
    track(
        &mut log,
        &mut tracker,
        &owner,
        Change::CreateChannel(pb::CreateChannel {
            kind: pb::ChannelKind::Text as i32,
            name: "inside".into(),
            category,
            ..Default::default()
        }),
    );
    track(
        &mut log,
        &mut tracker,
        &owner,
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Category(category)),
            subject: Some(pb::set_overwrite::Subject::Role(
                moose_log::community::EVERYONE,
            )),
            allow: 0,
            deny: Permissions::VIEW_CHANNEL.0,
        }),
    );
    track(
        &mut log,
        &mut tracker,
        &owner,
        Change::EditChannel(pb::EditChannel {
            channel: general,
            category: Some(category),
            synced_with_category: Some(true),
            ..Default::default()
        }),
    );
    track(
        &mut log,
        &mut tracker,
        &owner,
        Change::DeleteChannel(pb::DeleteChannel { channel: staff }),
    );
    assert!(tracker.newest(staff).is_none());
    WAITERS.with(|w| {
        let rebuilt: Vec<Option<u64>> = w.borrow().iter().map(|w| w.rebuilt).collect();
        assert!(rebuilt.iter().all(Option::is_some), "{rebuilt:?}");
    });
}

/// Channels with the same overwrites share the readers worked out for one of
/// them: roles, members, categories and channels change at random among
/// channels that often have the same ones.
#[test]
fn the_reader_tracker_matches_a_full_recomputation_among_channels_that_are_alike() {
    for seed in 1..=8u64 {
        let mut state = seed;
        let mut roll = move |below: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize % below
        };
        let owner = Person::new();
        let mut log = Log::found(&owner);
        let mut tracker = ReaderTracker::with_history();
        let changed = tracker.observe(&log.state, &Effect::AccessChanged, &|_| None);
        WAITERS.with(|w| w.borrow_mut().clear());
        SEEN.with(|s| s.borrow_mut().clear());
        start_assigned(&log, &tracker, &changed);
        let mut people: Vec<Person> = Vec::new();
        let (mut roles, mut channels, mut categories) = (vec![], vec![], vec![]);
        let mut accepted = 0;
        for step in 0..70 {
            let what = if step < 12 { step % 4 } else { 4 + roll(8) };
            let sight = [Permissions::VIEW_CHANNEL, Permissions::READ_MESSAGE_HISTORY];
            let change = match what {
                0 | 4 => {
                    let person = Person::new();
                    let code = person.id().to_vec();
                    let invite = Change::CreateInvite(pb::CreateInvite {
                        code_hash: moose_log::community::invite_code_hash(&code).to_vec(),
                        ..Default::default()
                    });
                    track(&mut log, &mut tracker, &owner, invite);
                    let join = Change::Join(pb::Join {
                        invite_code: code,
                        steps: person.state.signed(),
                        ..Default::default()
                    });
                    track(&mut log, &mut tracker, &person, join);
                    people.push(person);
                    continue;
                }
                1 => Change::CreateRole(pb::CreateRole {
                    name: format!("role {step}"),
                    permissions: Permissions::SEND_MESSAGES.0,
                    ..Default::default()
                }),
                2 => Change::CreateCategory(pb::CreateCategory {
                    name: format!("category {step}"),
                    ..Default::default()
                }),
                3 | 5 => Change::CreateChannel(pb::CreateChannel {
                    kind: pb::ChannelKind::Text as i32,
                    name: format!("channel {step}"),
                    category: categories[roll(categories.len())],
                    ..Default::default()
                }),
                6 => Change::SetMemberRoles(pb::SetMemberRoles {
                    member: people[roll(people.len())].id().to_vec(),
                    roles: vec![roles[roll(roles.len())]],
                }),
                7 if people.len() > 2 => {
                    let gone = people.swap_remove(roll(people.len()));
                    track(&mut log, &mut tracker, &gone, Change::Leave(pb::Leave {}));
                    continue;
                }
                8 => Change::EditChannel(pb::EditChannel {
                    channel: channels[roll(channels.len())],
                    category: Some(categories[roll(categories.len())]),
                    synced_with_category: Some(roll(3) > 0),
                    ..Default::default()
                }),
                _ => {
                    use pb::set_overwrite::{Subject, Target};
                    let sight = sight[roll(2)].0;
                    let allows = roll(2) == 0;
                    Change::SetOverwrite(pb::SetOverwrite {
                        target: Some(match roll(2) {
                            0 => Target::Category(categories[roll(categories.len())]),
                            _ => Target::Channel(channels[roll(channels.len())]),
                        }),
                        subject: Some(match roll(3) {
                            0 => Subject::Role(moose_log::community::EVERYONE),
                            1 => Subject::Role(roles[roll(roles.len())]),
                            _ => Subject::Member(people[roll(people.len())].id().to_vec()),
                        }),
                        allow: if allows { sight } else { 0 },
                        deny: if allows { 0 } else { sight },
                    })
                }
            };
            // One that would change nothing is refused.
            if !log.accepts(&owner, &change) {
                continue;
            }
            accepted += 1;
            track(&mut log, &mut tracker, &owner, change);
            let made = log.state.head_sequence;
            match what {
                1 => roles.push(made),
                2 => categories.push(made),
                3 | 5 => channels.push(made),
                _ => {}
            }
        }
        assert!(accepted > 30, "seed {seed}: {accepted}");
    }
}

/// A log with Bob and Carol admitted, followed by a tracker and a shared
/// assignment.
struct Assigning {
    owner: Person,
    log: Log,
    tracker: ReaderTracker,
    assignment: Assignment,
}

impl Assigning {
    fn new() -> Self {
        let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
        let mut log = Log::found(&owner);
        log.admit(&owner, &bob);
        log.admit(&owner, &carol);
        let mut tracker = ReaderTracker::default();
        tracker.observe(&log.state, &Effect::AccessChanged, &|_| None);
        Assigning {
            owner,
            log,
            tracker,
            assignment: Assignment::new(GroupMode::Shared),
        }
    }

    fn by_owner(&mut self, change: Change) -> AssignmentChange {
        let applied = self.log.by(&self.owner, change);
        let changed = self
            .tracker
            .observe(&self.log.state, &applied.effect, &|_| None);
        self.assignment
            .update(&self.log.state, &self.tracker, &changed)
    }

    fn text(&mut self, name: &str) -> Id {
        self.by_owner(Change::CreateChannel(pb::CreateChannel {
            kind: pb::ChannelKind::Text as i32,
            name: name.into(),
            ..Default::default()
        }));
        self.log.state.head_sequence
    }

    fn view(&mut self, channel: Id, open: bool) -> AssignmentChange {
        let deny = if open {
            Permissions(0)
        } else {
            Permissions::VIEW_CHANNEL
        };
        self.by_owner(deny_everyone(channel, deny))
    }

    fn groups(&self) -> Vec<(Id, Vec<Id>)> {
        groups_of(&self.assignment)
    }
}

fn placed(channel: Id, from: Option<Id>, to: Id) -> Placement {
    Placement { channel, from, to }
}

#[test]
fn channels_read_by_the_same_devices_share_a_group_and_split_when_one_is_hidden() {
    let mut a = Assigning::new();
    let general = a.text("general");
    let random = a.text("random");
    let staff = a.text("staff");
    // A new channel with the same readers joins the group, without a new one.
    assert_eq!(a.groups(), vec![(general, vec![general, random, staff])]);

    // Hiding staff: the two channels still open keep the group, and staff
    // starts its own, named by itself.
    let change = a.view(staff, false);
    assert_eq!(
        a.groups(),
        vec![(general, vec![general, random]), (staff, vec![staff])]
    );
    assert_eq!(change.placed, vec![placed(staff, Some(general), staff)]);
    assert_eq!(change.started, vec![staff]);
    // general's group keeps its readers: only the new group needs a commit.
    assert_eq!(change.changed, vec![staff]);
    let hid = a.log.state.head_sequence;
    assert_eq!(a.assignment.group_at(staff, hid - 1), Some(general));
    assert_eq!(a.assignment.group_at(staff, hid), Some(staff));

    // Hiding random too moves it into staff's group: equal readers, no
    // new group.
    let change = a.view(random, false);
    assert_eq!(
        a.groups(),
        vec![(general, vec![general]), (staff, vec![random, staff])]
    );
    assert_eq!(change.placed, vec![placed(random, Some(general), staff)]);
    assert!(change.started.is_empty() && change.ended.is_empty());

    // Opening staff again: it moves back to general's group. Opening
    // random leaves staff's group with no channel, and it ends.
    let change = a.view(staff, true);
    assert_eq!(
        a.groups(),
        vec![(general, vec![general, staff]), (staff, vec![random])]
    );
    assert_eq!(change.placed, vec![placed(staff, Some(staff), general)]);
    let change = a.view(random, true);
    assert_eq!(a.groups(), vec![(general, vec![general, random, staff])]);
    assert_eq!(change.ended, vec![staff]);
    assert_eq!(change.changed, vec![general]);
}

#[test]
fn the_larger_class_keeps_a_group_whatever_its_name_and_a_deleted_anchor_keeps_naming_it() {
    let mut a = Assigning::new();
    let general = a.text("general");
    let random = a.text("random");
    let staff = a.text("staff");
    // Hiding the channel the group is named by: the two others keep it,
    // still named general.
    let change = a.view(general, false);
    // general names a group still standing, so its own new group takes the
    // next free name: one past the highest id in the space.
    assert_eq!(change.started, vec![staff + 1]);
    assert_eq!(
        a.groups(),
        vec![(general, vec![random, staff]), (staff + 1, vec![general])]
    );

    // Deleting general: its group ends; the group it named stands.
    let change = a.by_owner(Change::DeleteChannel(pb::DeleteChannel {
        channel: general,
    }));
    assert_eq!(change.ended, vec![staff + 1]);
    assert_eq!(a.groups(), vec![(general, vec![random, staff])]);
    assert_eq!(a.assignment.group_of(general), None);

    // A tie between classes of one channel each: the lower channel keeps it.
    let change = a.view(staff, false);
    assert_eq!(
        a.groups(),
        vec![(general, vec![random]), (staff, vec![staff])]
    );
    assert_eq!(change.placed, vec![placed(staff, Some(general), staff)]);
}

#[test]
fn groups_whose_readers_become_equal_merge_into_the_lower_named() {
    let mut a = Assigning::new();
    let general = a.text("general");
    let staff = a.text("staff");
    let vault = a.text("vault");
    a.view(staff, false);
    // vault hidden: it joins staff's group.
    a.view(vault, false);
    assert_eq!(
        a.groups(),
        vec![(general, vec![general]), (staff, vec![staff, vault])]
    );
    // Hiding general makes its readers equal staff's: general's group,
    // the lower named, takes staff and vault in.
    let change = a.view(general, false);
    assert_eq!(a.groups(), vec![(general, vec![general, staff, vault])]);
    assert_eq!(
        change.placed,
        vec![
            placed(staff, Some(staff), general),
            placed(vault, Some(staff), general)
        ]
    );
    assert_eq!(change.ended, vec![staff]);
    assert_eq!(change.changed, vec![general]);
}

#[test]
fn per_channel_mode_gives_each_text_channel_its_own_group_and_voice_none() {
    let mut a = Assigning::new();
    a.assignment = Assignment::new(GroupMode::PerChannel);
    let general = a.text("general");
    let random = a.text("random");
    a.by_owner(Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Voice as i32,
        name: "talk".into(),
        ..Default::default()
    }));
    let talk = a.log.state.head_sequence;
    assert_eq!(
        a.groups(),
        vec![(general, vec![general]), (random, vec![random])]
    );
    assert_eq!(a.assignment.group_of(talk), None);
    let change = a.view(random, false);
    assert!(change.placed.is_empty());
    assert_eq!(change.changed, vec![random]);
}

#[test]
fn a_device_given_names_that_dont_match_its_groups_refuses_them() {
    let mut a = Assigning::new();
    let general = a.text("general");
    let staff = a.text("staff");
    a.view(staff, false);
    let named = |pairs: &[(Id, &[Id])]| -> BTreeMap<Id, BTreeSet<Id>> {
        pairs
            .iter()
            .map(|(n, c)| (*n, c.iter().copied().collect()))
            .collect()
    };
    // A device that starts here: its groups are named by their lowest
    // channels until it takes the others' names.
    let all: Vec<Id> = a.log.state.channels.keys().copied().collect();
    let started = || {
        let mut fresh = Assignment::new(GroupMode::Shared);
        fresh.update(&a.log.state, &a.tracker, &all);
        fresh
    };
    let mut renamed = started();
    for wrong in [
        named(&[(general, &[general, staff])]),
        named(&[(general, &[general]), (staff, &[])]),
        named(&[(general, &[general]), (staff, &[staff]), (99, &[staff])]),
        named(&[(1, &[general]), (2, &[general])]),
        // Names no history makes, which would bring the next fallback name
        // to the end of the range.
        named(&[(general, &[general]), ((1 << 62) + 1, &[staff])]),
    ] {
        assert_eq!(renamed.rename(&wrong), Err(NamesMismatch), "{wrong:?}");
        assert_eq!(renamed, started());
    }
    let right = named(&[(7, &[general]), (general, &[staff])]);
    renamed.rename(&right).unwrap();
    assert_eq!(
        groups_of(&renamed),
        vec![(general, vec![staff]), (7, vec![general])]
    );
    assert_eq!(
        renamed.group_at(staff, a.log.state.head_sequence),
        Some(general)
    );
    // Once it has taken in a later entry, names are no longer taken.
    let mut later = started();
    let applied = a
        .log
        .by(&a.owner, deny_everyone(general, Permissions::VIEW_CHANNEL));
    let changed = a.tracker.observe(&a.log.state, &applied.effect, &|_| None);
    later.update(&a.log.state, &a.tracker, &changed);
    let names = later
        .groups()
        .iter()
        .map(|(&n, g)| (n, g.channels.clone()))
        .collect();
    assert_eq!(later.rename(&names), Err(NamesMismatch));
}

#[test]
fn shared_assignment_holds_its_rules_through_random_changes() {
    for seed in 1..=24u64 {
        let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move |n: u64| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng % n
        };
        let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
        let mut log = Log::found(&owner);
        log.admit(&owner, &bob);
        log.admit(&owner, &carol);
        let mut tracker = ReaderTracker::with_history();
        let changed = tracker.observe(&log.state, &Effect::AccessChanged, &|_| None);
        // Restored devices whose groups stand later in the log: they build
        // their first assignment there, mid-way through the changes.
        WAITERS.with(|w| {
            *w.borrow_mut() = vec![
                Waiter::new(owner.id(), owner.device_key(), 20),
                Waiter::new(bob.id(), bob.device_key(), 35),
            ]
        });
        SEEN.with(|s| s.borrow_mut().clear());
        start_assigned(&log, &tracker, &changed);
        log.by(
            &owner,
            Change::CreateRole(pb::CreateRole {
                name: "staff".into(),
                ..Default::default()
            }),
        );
        let role = log.state.head_sequence;
        let changed = tracker.observe(&log.state, &Effect::AccessChanged, &|_| None);
        ASSIGNED.with(|a| a.borrow_mut().take_in(&log, &tracker, &changed));
        for step in 0..40 {
            let channels: Vec<Id> = log.state.channels.keys().copied().collect();
            let pick = |n: u64| channels[n as usize % channels.len().max(1)];
            let change = match (next(7), channels.is_empty()) {
                (0, _) | (_, true) => Change::CreateChannel(pb::CreateChannel {
                    kind: if next(4) == 0 {
                        pb::ChannelKind::Voice
                    } else {
                        pb::ChannelKind::Text
                    } as i32,
                    name: format!("c{step}"),
                    ..Default::default()
                }),
                (1, _) => deny_everyone(pick(next(64)), Permissions::VIEW_CHANNEL),
                (2, _) => deny_everyone(pick(next(64)), Permissions(0)),
                (3, _) => Change::SetOverwrite(pb::SetOverwrite {
                    target: Some(pb::set_overwrite::Target::Channel(pick(next(64)))),
                    subject: Some(pb::set_overwrite::Subject::Role(role)),
                    allow: Permissions::VIEW_CHANNEL.0,
                    deny: 0,
                }),
                (4, _) => Change::SetMemberRoles(pb::SetMemberRoles {
                    member: if next(2) == 0 { &bob } else { &carol }.id().to_vec(),
                    roles: if next(2) == 0 { vec![role] } else { vec![] },
                }),
                (5, _) => Change::DeleteChannel(pb::DeleteChannel {
                    channel: pick(next(64)),
                }),
                _ => Change::CreateChannel(pb::CreateChannel {
                    kind: pb::ChannelKind::Text as i32,
                    name: format!("t{step}"),
                    ..Default::default()
                }),
            };
            // Changes the log refuses (one that changes nothing) are skipped.
            if log.accepts(&owner, &change) {
                track(&mut log, &mut tracker, &owner, change);
            }
        }
        ASSIGNED.with(|a| {
            let a = a.borrow();
            assert!(!a.shared.groups().is_empty(), "seed {seed}");
        });
    }
}

/// Two channels read by the same people through a role: once it is deleted,
/// each keeps another of them, and they are no longer alike.
#[test]
fn channels_that_were_read_alike_part_where_one_entry_changes_them_differently() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let (plans, notes) = (log.channel(&owner), log.channel(&owner));
    let mut tracker = ReaderTracker::with_history();
    let changed = tracker.observe(&log.state, &Effect::AccessChanged, &|_| None);
    start_assigned(&log, &tracker, &changed);
    let [both, first, second] = ["both", "first", "second"].map(|name| {
        let role = Change::CreateRole(pb::CreateRole {
            name: name.into(),
            ..Default::default()
        });
        track(&mut log, &mut tracker, &owner, role);
        log.state.head_sequence
    });
    for (channel, own) in [(plans, first), (notes, second)] {
        let closed = deny_everyone(channel, Permissions::VIEW_CHANNEL);
        track(&mut log, &mut tracker, &owner, closed);
        for role in [both, own] {
            let open = Change::SetOverwrite(pb::SetOverwrite {
                target: Some(pb::set_overwrite::Target::Channel(channel)),
                subject: Some(pb::set_overwrite::Subject::Role(role)),
                allow: Permissions::VIEW_CHANNEL.0,
                deny: 0,
            });
            track(&mut log, &mut tracker, &owner, open);
        }
    }
    for (who, own) in [(&bob, first), (&carol, second)] {
        let roles = Change::SetMemberRoles(pb::SetMemberRoles {
            member: who.id().to_vec(),
            roles: vec![both, own],
        });
        track(&mut log, &mut tracker, &owner, roles);
    }
    let group_of = |id| ASSIGNED.with(|a| a.borrow().shared.group_of(id));
    assert_eq!(group_of(plans), group_of(notes));
    // Digests are shared after an entry that changed one person alone.
    let head = |log: &Log| log.state.head_sequence;
    let alike = tracker
        .observed_alike(head(&log))
        .expect("carol's roles changed");
    assert_eq!(alike.get(&plans), alike.get(&notes));
    assert!(alike.contains_key(&plans));
    let gone = Change::DeleteRole(pb::DeleteRole { role: both });
    track(&mut log, &mut tracker, &owner, gone);
    assert!(tracker.observed_alike(head(&log)).is_none());
    assert_ne!(log.readers(plans).devices, log.readers(notes).devices);
    assert_ne!(group_of(plans), group_of(notes));
}

/// Two groups of two channels each, one read by Bob and one by Carol: Dana
/// comes to read one channel of each by the same entry, and those two have
/// different readers still.
#[test]
fn channels_that_change_alike_stay_apart_where_others_read_them() {
    let people: [Person; 4] = std::array::from_fn(|_| Person::new());
    let [owner, bob, carol, dana] = &people;
    let mut log = Log::found(owner);
    for who in [bob, carol, dana] {
        log.admit(owner, who);
    }
    let channels: [Id; 4] = std::array::from_fn(|_| log.channel(owner));
    let mut tracker = ReaderTracker::with_history();
    let changed = tracker.observe(&log.state, &Effect::AccessChanged, &|_| None);
    start_assigned(&log, &tracker, &changed);
    let role = Change::CreateRole(pb::CreateRole {
        name: "guests".into(),
        ..Default::default()
    });
    track(&mut log, &mut tracker, owner, role);
    let guests = log.state.head_sequence;
    let opens = |channel, subject| {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(channel)),
            subject: Some(subject),
            allow: Permissions::VIEW_CHANNEL.0,
            deny: 0,
        })
    };
    for (channel, who) in channels.into_iter().zip([bob, bob, carol, carol]) {
        let closed = deny_everyone(channel, Permissions::VIEW_CHANNEL);
        track(&mut log, &mut tracker, owner, closed);
        let who = pb::set_overwrite::Subject::Member(who.id().to_vec());
        track(&mut log, &mut tracker, owner, opens(channel, who));
    }
    let [plans, more_plans, notes, more_notes] = channels;
    for channel in [plans, notes] {
        let guests = pb::set_overwrite::Subject::Role(guests);
        track(&mut log, &mut tracker, owner, opens(channel, guests));
    }
    let group_of = |id| ASSIGNED.with(|a| a.borrow().shared.group_of(id));
    assert_eq!(group_of(plans), group_of(more_plans));
    assert_eq!(group_of(notes), group_of(more_notes));
    let given = Change::SetMemberRoles(pb::SetMemberRoles {
        member: dana.id().to_vec(),
        roles: vec![guests],
    });
    track(&mut log, &mut tracker, owner, given);
    let alike = tracker
        .observed_alike(log.state.head_sequence)
        .expect("one person");
    assert!(alike.contains_key(&plans));
    assert_eq!(alike.get(&plans), alike.get(&notes));
    assert_ne!(group_of(plans), group_of(notes));
}

/// One role opens the view of one channel and the history of another: both
/// are read alike while Carol has it, and not once it is taken from her.
#[test]
fn channels_part_where_a_role_taken_away_opened_them_differently() {
    let (owner, carol) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &carol);
    let (history, view) = (log.channel(&owner), log.channel(&owner));
    let mut tracker = ReaderTracker::with_history();
    let changed = tracker.observe(&log.state, &Effect::AccessChanged, &|_| None);
    start_assigned(&log, &tracker, &changed);
    let role = Change::CreateRole(pb::CreateRole {
        name: "keyholders".into(),
        ..Default::default()
    });
    track(&mut log, &mut tracker, &owner, role);
    let keyholders = log.state.head_sequence;
    let rights = [
        (history, Permissions::READ_MESSAGE_HISTORY),
        (view, Permissions::VIEW_CHANNEL),
    ];
    for (channel, right) in rights {
        track(
            &mut log,
            &mut tracker,
            &owner,
            deny_everyone(channel, right),
        );
        let opens = Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(channel)),
            subject: Some(pb::set_overwrite::Subject::Role(keyholders)),
            allow: right.0,
            deny: 0,
        });
        track(&mut log, &mut tracker, &owner, opens);
    }
    let group_of = |id| ASSIGNED.with(|a| a.borrow().shared.group_of(id));
    let roles = |roles| {
        Change::SetMemberRoles(pb::SetMemberRoles {
            member: carol.id().to_vec(),
            roles,
        })
    };
    for _ in 0..2 {
        track(&mut log, &mut tracker, &owner, roles(vec![keyholders]));
        assert_eq!(group_of(history), group_of(view));
        track(&mut log, &mut tracker, &owner, roles(vec![]));
        assert_ne!(log.readers(history).devices, log.readers(view).devices);
        assert_ne!(group_of(history), group_of(view));
    }
}

/// An assignment that wasn't told of an entry shares no digest from then
/// on: those it holds may be old ones.
#[test]
fn an_assignment_that_missed_an_entry_works_out_each_channel() {
    let people: [Person; 3] = std::array::from_fn(|_| Person::new());
    let [owner, bob, carol] = &people;
    let mut log = Log::found(owner);
    log.admit(owner, bob);
    log.admit(owner, carol);
    let (plans, notes) = (log.channel(owner), log.channel(owner));
    let mut tracker = ReaderTracker::with_history();
    tracker.observe(&log.state, &Effect::AccessChanged, &|_| None);
    let mut assignment = Assignment::new(GroupMode::Shared);
    assignment.update(&log.state, &tracker, &[plans, notes]);
    let one_channel = |channel, who: &Person| {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(channel)),
            subject: Some(pb::set_overwrite::Subject::Member(who.id().to_vec())),
            allow: 0,
            deny: Permissions::VIEW_CHANNEL.0,
        })
    };
    // The first of these the assignment isn't told of; the next changes no
    // reader.
    let left_out = one_channel(notes, bob);
    let nothing = Change::CreateCategory(pb::CreateCategory {
        name: "projects".into(),
        ..Default::default()
    });
    let entries = [
        left_out,
        nothing,
        Change::Kick(pb::Kick {
            member: carol.id().to_vec(),
            ..Default::default()
        }),
    ];
    for (n, change) in entries.into_iter().enumerate() {
        let applied = log.by(owner, change);
        let changed = tracker.observe(&log.state, &applied.effect, &|_| None);
        if n > 0 {
            assignment.update(&log.state, &tracker, &changed);
        }
    }
    let alike = tracker
        .observed_alike(log.state.head_sequence)
        .expect("one went");
    assert_eq!(alike.get(&plans), alike.get(&notes));
    assert_ne!(log.readers(plans).devices, log.readers(notes).devices);
    assert_ne!(assignment.group_of(plans), assignment.group_of(notes));
}

/// A tracker, and what it must know of the log since it was begun, found
/// for each channel on its own.
struct Followed {
    tracker: ReaderTracker,
    /// Each channel's readers after each entry since it was begun.
    since: Vec<(u64, BTreeMap<Id, Readers>)>,
    /// The newest entry that changed each channel's readers.
    newest: BTreeMap<Id, u64>,
}

impl Followed {
    /// One begun at `log`'s head, working every channel out at once.
    fn begun(log: &Log) -> Self {
        let mut it = Followed {
            tracker: ReaderTracker::with_history(),
            since: vec![],
            newest: BTreeMap::new(),
        };
        it.take_in(log, &Effect::AccessChanged);
        it
    }

    /// Takes in the newest entry, then compares all the tracker holds.
    fn take_in(&mut self, log: &Log, effect: &Effect) {
        let mut changed = self.tracker.observe(&log.state, effect, &|_| None);
        changed.sort();
        let head = log.state.head_sequence;
        let now: BTreeMap<Id, Readers> = log
            .state
            .channels
            .keys()
            .map(|&c| (c, log.readers(c)))
            .collect();
        let before = self.since.last().map(|(_, readers)| readers);
        let expected: Vec<Id> = now
            .iter()
            .filter(|(c, readers)| {
                before
                    .and_then(|b| b.get(c))
                    .is_none_or(|b| readers.changed_since(b))
            })
            .map(|(&c, _)| c)
            .collect();
        assert_eq!(changed, expected, "channels changed at {head}");
        self.newest.retain(|c, _| now.contains_key(c));
        self.newest.extend(expected.iter().map(|&c| (c, head)));
        assert_eq!(self.tracker.newest_change, self.newest, "newest at {head}");
        assert_eq!(self.tracker.readers, now, "readers at {head}");
        for &channel in now.keys() {
            let access: BTreeMap<PublicKey, (bool, bool)> = log
                .state
                .members
                .keys()
                .map(|m| (*m, log.state.channel_permissions(m, channel, 0)))
                .filter(|(_, p)| p.contains(Permissions::VIEW_CHANNEL))
                .map(|(m, p)| (m, (true, p.contains(Permissions::READ_MESSAGE_HISTORY))))
                .collect();
            let seen = self.tracker.observed_access(channel);
            assert_eq!(seen, access, "access to {channel} at {head}");
        }
        self.since.push((head, now));
        for (sequence, then) in &self.since {
            for &channel in self.newest.keys() {
                let found = self.tracker.readers_at(channel, *sequence);
                let found = found.map(|r| (r.devices, r.history));
                let expected = then.get(&channel).map(|r| (&r.devices, &r.history));
                assert_eq!(
                    found.as_ref().map(|(devices, history)| (devices, history)),
                    expected,
                    "channel {channel} at {sequence}, from {head}"
                );
            }
        }
    }
}

/// The readers decide who is given a channel's keys, and channels without
/// rules share one working out: whatever an entry does, and wherever a
/// device starts in the log, each channel must have those it has by itself.
#[test]
fn channels_worked_out_together_have_the_readers_each_has_by_itself() {
    use moose_log::community::{EVERYONE, sign_card};
    use pb::set_overwrite::{Subject, Target};
    let mut done: BTreeMap<u64, u32> = BTreeMap::new();
    // States with two or more channels no rule touches: no bot, and with one.
    let mut shared = [0, 0];
    // Tries to list a device of somebody else's: refused, and taken.
    let mut others = [0, 0];
    for seed in 1..=20u64 {
        let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move |n: u64| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng >> 16) % n
        };
        let owner = Person::new();
        let mut people: Vec<Person> = (0..4).map(|_| Person::new()).collect();
        // A bot removed never comes back, so each one added is new.
        let mut bots = vec![Person::bot(1)];
        let mut log = Log::found(&owner);
        for p in &people {
            log.admit(&owner, p);
        }
        for name in ["one", "two"] {
            log.by(
                &owner,
                Change::CreateRole(pb::CreateRole {
                    name: name.into(),
                    ..Default::default()
                }),
            );
        }
        let mut all = Followed::begun(&log);
        let mut later = Followed::begun(&log);
        for step in 0..70 {
            let state = &log.state;
            let mut one_of =
                |ids: Vec<Id>| ids.get(next(ids.len().max(1) as u64) as usize).copied();
            let channel = one_of(state.channels.keys().copied().collect()).unwrap_or(0);
            let category = one_of(state.categories.keys().copied().collect()).unwrap_or(0);
            let role = one_of(state.roles.keys().copied().collect()).unwrap_or(EVERYONE);
            let who = next(people.len() as u64) as usize;
            let member = people[who].id().to_vec();
            let bot = &bots[next(bots.len() as u64) as usize];
            // Nothing, seeing, history, or both.
            let mut some = || {
                Permissions(
                    [
                        0,
                        Permissions::VIEW_CHANNEL.0,
                        Permissions::READ_MESSAGE_HISTORY.0,
                    ][next(3) as usize],
                )
            };
            let (allow, deny) = (some(), some());
            let grants = vec![pb::ChannelGrant {
                channel,
                permissions: (Permissions::VIEW_CHANNEL | allow).0,
            }];
            let kind = next(20);
            let mut author = &owner;
            let mut moved = None;
            let change = match kind {
                0..=2 => Change::CreateChannel(pb::CreateChannel {
                    kind: pb::ChannelKind::Text as i32,
                    name: format!("c{step}"),
                    category: if next(2) == 0 { category } else { 0 },
                    ..Default::default()
                }),
                3 => Change::CreateCategory(pb::CreateCategory {
                    name: format!("k{step}"),
                    ..Default::default()
                }),
                4 => Change::DeleteCategory(pb::DeleteCategory { category }),
                5 => Change::DeleteChannel(pb::DeleteChannel { channel }),
                6 | 7 => Change::EditChannel(pb::EditChannel {
                    channel,
                    category: (next(2) == 0).then_some(category),
                    synced_with_category: Some(next(3) > 0),
                    ..Default::default()
                }),
                // Rules of a channel or a category, for everyone, a role or
                // a member; empty ones take the rule away.
                8..=10 => Change::SetOverwrite(pb::SetOverwrite {
                    target: Some(if next(2) == 0 {
                        Target::Category(category)
                    } else {
                        Target::Channel(channel)
                    }),
                    subject: Some(match next(3) {
                        0 => Subject::Member(member),
                        1 => Subject::Role(role),
                        _ => Subject::Role(EVERYONE),
                    }),
                    allow: if allow == deny { 0 } else { allow.0 },
                    deny: deny.0,
                }),
                11 => Change::EditRole(pb::EditRole {
                    role,
                    permissions: Some((Permissions::VIEW_CHANNEL | allow).minus(deny).0),
                    ..Default::default()
                }),
                12 => Change::SetMemberRoles(pb::SetMemberRoles {
                    member,
                    roles: if role == EVERYONE { vec![] } else { vec![role] },
                }),
                13 => {
                    let bot = &bots[bots.len() - 1];
                    Change::AddBot(pb::AddBot {
                        card: Some(sign_card(
                            &bot.device,
                            bot.state.signed(),
                            "Bot",
                            [7; 32],
                            &[],
                        )),
                        grants,
                    })
                }
                14 => {
                    let bot = bot.id().to_vec();
                    if next(2) == 0 {
                        Change::RemoveBot(pb::RemoveBot { bot })
                    } else {
                        Change::EditBot(pb::EditBot {
                            bot,
                            grants,
                            card: None,
                        })
                    }
                }
                15 => match next(3) {
                    0 => Change::Kick(pb::Kick {
                        member,
                        ..Default::default()
                    }),
                    1 => Change::Ban(pb::Ban {
                        member,
                        ..Default::default()
                    }),
                    _ => Change::Unban(pb::Unban { member }),
                },
                16 => Change::Timeout(pb::Timeout {
                    member,
                    until: if next(2) == 0 { log.time + 500 } else { 0 },
                    ..Default::default()
                }),
                17 => {
                    author = &people[who];
                    let code = author.id().to_vec();
                    Change::Join(pb::Join {
                        invite_code: code,
                        steps: author.state.signed(),
                        ..Default::default()
                    })
                }
                // A device more, which may be somebody else's, or one fewer. Or
                // all of them change, as somebody comes back by the recovery
                // key, or the one that signs is signed out, which the owner
                // brings.
                _ => {
                    let (person, another) = (&people[who], next(people.len() as u64));
                    let another = &people[another as usize];
                    let mut then = person.clone();
                    let (own, skip) = (person.device_key(), person.state.steps().len());
                    let signs = person.state.device(&own).is_some();
                    let fewer = { person.state.devices().keys() }.find(|d| **d != own);
                    let mut by_owner = false;
                    let mut takes = false;
                    match (kind, next(2) == 0, fewer) {
                        _ if !signs => _ = then.come_back(),
                        (19, true, _) => _ = then.come_back(),
                        (19, false, _) => {
                            let out = then.draft(&then.device, None, |d| d.remove(&own));
                            then.take(out);
                            by_owner = true;
                        }
                        (_, true, Some(device)) => _ = then.remove(device),
                        _ => {
                            let theirs = another.device_key();
                            takes = next(2) == 0
                                && another.id() != person.id()
                                && person.state.device(&theirs).is_none()
                                && !person.state.was_device(&theirs);
                            match takes {
                                true => _ = then.let_in(&another.device),
                                false => _ = then.add_device(),
                            }
                        }
                    }
                    // The account of somebody who is out goes on too, and the
                    // log hears of it when they are back.
                    if !state.is_member(&person.id()) {
                        people[who] = then;
                        continue;
                    }
                    if takes {
                        let listed = state.lists_device(&another.id(), &another.device_key());
                        let accepted = log.accepts(&then, &steps(&then, skip));
                        assert!(!(listed && accepted), "two members list one device");
                        others[usize::from(accepted)] += 1;
                    }
                    let change = steps(&then, skip);
                    author = match (by_owner, moved.insert(then)) {
                        (true, _) => &owner,
                        (false, then) => then,
                    };
                    change
                }
            };
            // Those the log refuses are skipped.
            if !log.accepts(author, &change) {
                continue;
            }
            let applied = log.by(author, change);
            if let Some(person) = moved {
                people[who] = person;
            }
            if kind == 13 {
                bots.push(Person::bot(1));
            }
            *done.entry(kind).or_default() += 1;
            all.take_in(&log, &applied.effect);
            later.take_in(&log, &applied.effect);
            // One more device starts here; now and then, it is followed on.
            let begun = Followed::begun(&log);
            if step % 12 == 0 {
                later = begun;
            }
            let state = &log.state;
            let free = |c: &&moose_log::community::Channel| state.overwrites_of(c).is_empty();
            if state.channels.values().filter(free).count() > 1 {
                shared[usize::from(state.members.values().any(|m| m.bot.is_some()))] += 1;
            }
        }
    }
    assert!(done.len() == 20, "kinds never taken: {done:?}");
    assert!(shared.iter().all(|&n| n > 50), "{shared:?}");
    assert!(others.iter().all(|&n| n > 0), "{others:?}");
}

/// Someone whose account no longer lists any device reads nowhere, also for a
/// tracker that never saw them change before.
#[test]
fn a_member_without_a_device_is_no_reader() {
    let (founder, mut bob) = (Person::new(), Person::new());
    let mut log = Log::found(&founder);
    let general = log.channel(&founder);
    log.admit(&founder, &bob);
    let mut followed = Followed::begun(&log);
    let own = bob.device_key();
    bob.take(bob.draft(&bob.device, None, |draft| draft.remove(&own)));
    let applied = log.by(&founder, steps(&bob, 1));
    followed.take_in(&log, &applied.effect);
    let readers = &followed.tracker.readers[&general];
    let founders = (founder.device_key(), founder.id());
    assert_eq!(readers.devices, BTreeMap::from([founders]));
}

/// Two people, of whom the second has the higher id or the lower one.
fn two_people(higher: bool) -> (Person, Person) {
    loop {
        let (one, other) = (Person::new(), Person::new());
        if (other.id() > one.id()) == higher {
            return (one, other);
        }
    }
}

/// Someone lists another member's device as their own, as only a changed app
/// does that has the device's key, with an id that is higher or lower than the
/// owner's. The log takes it only while the owner is out, and then the owner
/// comes back on another device. Every app holds the same readers, wherever it
/// began, and the owner reads on through any change of access.
#[test]
fn a_device_is_never_taken_from_the_member_who_lists_it() {
    for higher in [true, false] {
        for early in [true, false] {
            let founder = Person::new();
            let (mut alice, mut mallory) = two_people(higher);
            let device = alice.device_key();
            let mut log = Log::found(&founder);
            let general = log.channel(&founder);
            // Whether she was there before Alice makes no difference.
            let mut joining = [&mallory, &alice];
            if !early {
                joining.reverse();
            }
            for person in joining {
                log.admit(&founder, person);
            }
            let mut all = vec![Followed::begun(&log)];
            let holds = |log: &Log, device| log.readers(general).devices.get(&device).copied();
            let mut then = |log: &mut Log, author: &Person, change: Change, device, owner| {
                let applied = log.by(author, change);
                for followed in &mut all {
                    followed.take_in(log, &applied.effect);
                }
                all.push(Followed::begun(log));
                let at = log.state.head_sequence;
                let held = holds(log, device);
                assert_eq!(held, owner, "at {at}, higher {higher}, early {early}");
            };
            let mut takes = mallory.clone();
            takes.let_in(&alice.device);
            assert!(!log.accepts(&takes, &steps(&takes, 1)));
            let role = Change::CreateRole(pb::CreateRole {
                name: "staff".into(),
                ..Default::default()
            });
            then(&mut log, &founder, role, device, Some(alice.id()));
            let hidden = deny_everyone(general, Permissions::VIEW_CHANNEL);
            then(&mut log, &founder, hidden, device, None);
            let shown = deny_everyone(general, Permissions(0));
            then(&mut log, &founder, shown, device, Some(alice.id()));

            let leaves = Change::Leave(pb::Leave {});
            then(&mut log, &alice, leaves, device, None);
            mallory = takes;
            let lists = steps(&mallory, 1);
            then(&mut log, &mallory, lists, device, Some(mallory.id()));
            let returns = |alice: &Person| {
                Change::Join(pb::Join {
                    invite_code: alice.id().to_vec(),
                    steps: alice.state.signed(),
                    ..Default::default()
                })
            };
            assert!(!log.accepts(&alice, &returns(&alice)));
            alice.come_back();
            let next_device = alice.device_key();
            let back = returns(&alice);
            then(&mut log, &alice, back, next_device, Some(alice.id()));
            assert_eq!(holds(&log, device), Some(mallory.id()));

            let mut takes = mallory.clone();
            takes.let_in(&alice.device);
            assert!(!log.accepts(&takes, &steps(&takes, 2)));
            let kick = Change::Kick(pb::Kick {
                member: mallory.id().to_vec(),
                ..Default::default()
            });
            then(&mut log, &founder, kick, device, None);
            assert_eq!(holds(&log, next_device), Some(alice.id()));
        }
    }
}

/// The log takes a device listed before its owner joins, and then not the
/// owner with it until the other is out.
#[test]
fn a_device_listed_before_its_owner_joins_is_theirs_once_the_other_is_out() {
    for higher in [true, false] {
        let founder = Person::new();
        let (alice, mut mallory) = two_people(higher);
        let device = alice.device_key();
        let mut log = Log::found(&founder);
        let general = log.channel(&founder);
        log.admit(&founder, &mallory);
        mallory.let_in(&alice.device);
        log.by(&mallory, steps(&mallory, 1));
        let code = alice.id().to_vec();
        let invite = Change::CreateInvite(pb::CreateInvite {
            code_hash: moose_log::community::invite_code_hash(&code).to_vec(),
            ..Default::default()
        });
        log.by(&founder, invite);
        let mut all = Followed::begun(&log);
        let joins = Change::Join(pb::Join {
            invite_code: code,
            steps: alice.state.signed(),
            ..Default::default()
        });
        let holds = |log: &Log| log.readers(general).devices.get(&device).copied();
        assert!(!log.accepts(&alice, &joins));
        assert_eq!(holds(&log), Some(mallory.id()));
        let kick = Change::Kick(pb::Kick {
            member: mallory.id().to_vec(),
            ..Default::default()
        });
        let applied = log.by(&founder, kick);
        all.take_in(&log, &applied.effect);
        assert_eq!(holds(&log), None);
        let applied = log.by(&alice, joins);
        all.take_in(&log, &applied.effect);
        assert_eq!(holds(&log), Some(alice.id()));
    }
}

#[test]
fn a_commits_framing_names_its_group_and_epoch_and_nothing_else_passes_for_one() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let owner_device = owner.device();
    let mut group = owner_device.create_group(channel, 0, readers.head).unwrap();
    let package = bob.device().key_package().unwrap();
    let commit = owner_device
        .reconcile(&mut group, &readers, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    assert_eq!(
        commit_frame(&commit.commit),
        Some((group_id(channel, 0).to_vec(), 0))
    );
    group.merge_own_commit(&owner_device).unwrap();
    let sealed = owner_device.seal(&group, text("hi"), None, 5000).unwrap();
    // An MLS message of the group at this epoch that is no commit.
    let application = group
        .mls
        .create_message(
            &owner_device.provider,
            &DeviceSigner(&owner_device.key),
            b"not a commit",
        )
        .unwrap()
        .to_bytes()
        .unwrap();
    assert!(MlsMessageIn::tls_deserialize_exact(&application).is_ok());
    for not_a_commit in [
        vec![],
        vec![0xAB; 64],
        package,
        commit.welcome.unwrap(),
        sealed,
        application,
    ] {
        assert_eq!(commit_frame(&not_a_commit), None);
    }
}

#[test]
fn a_last_resort_key_package_adds_its_device_to_more_than_one_group() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, bob_device) = (owner.device(), bob.device());
    let last_resort = bob_device.last_resort_key_package().unwrap();
    let ordinary = bob_device.key_package().unwrap();
    for (package, reusable) in [(last_resort, true), (ordinary, false)] {
        for n in 0..2u8 {
            let id = u64::from(reusable) * 2 + u64::from(n);
            let mut group = owner_device.create_group(id, 0, readers.head).unwrap();
            let commit = owner_device
                .reconcile(&mut group, &readers, &|_| Some(package.clone()), false)
                .unwrap()
                .unwrap();
            let joined = bob_device.join_at(
                commit.welcome.as_ref().unwrap(),
                commit.tree.as_deref().unwrap(),
                commit_head_hint(&commit.commit),
                |_| Ok(readers.clone()),
            );
            assert_eq!(
                joined.is_ok(),
                n == 0 || reusable,
                "join {n}, reusable {reusable}"
            );
        }
    }
}

#[test]
fn a_group_replacing_another_opens_what_it_sealed_and_counts_its_epochs_on() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, old, _) = group_of(&owner, &[&bob], &readers);
    assert_eq!(old.epoch(), 1);
    let before = owner_device.seal(&old, text("before"), None, 1).unwrap();

    // Replaced at the epoch the old group is at: the old group's key for
    // that epoch stays, and the new group's first epoch has none.
    let mut new = owner_device.create_group(1, 1, readers.head).unwrap();
    new.adopt_keys(old.epoch_keys());
    assert_eq!((new.start(), new.epoch()), (1, 1));
    assert_eq!(body(&new.open(&before).unwrap()), "before");
    let package = bob.device().key_package().unwrap();
    let commit = owner_device
        .reconcile(&mut new, &readers, &|_| Some(package.clone()), true)
        .unwrap()
        .unwrap();
    new.merge_own_commit(&owner_device).unwrap();
    assert_eq!(new.epoch(), 2);
    assert_eq!(
        commit_frame(&commit.commit),
        Some((group_id(1, 1).to_vec(), 0))
    );
    let after = owner_device.seal(&new, text("after"), None, 2).unwrap();
    assert_eq!(body(&new.open(&before).unwrap()), "before");
    assert_eq!(body(&new.open(&after).unwrap()), "after");
    // The old group can't open what the new one sealed.
    assert!(old.open(&after).is_err());
}

#[test]
fn a_group_replacing_another_seals_only_under_keys_of_its_own() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut old, _) = group_of(&owner, &[&bob], &readers);
    assert_eq!(old.epoch(), 1);

    // Until its first commit its only key is the replaced group's.
    let mut new = owner_device.create_group(1, 1, readers.head).unwrap();
    new.adopt_keys(old.epoch_keys());
    assert_eq!(
        owner_device.seal(&new, text("x"), None, 1).unwrap_err(),
        EncryptionError::NoEpochKey(1)
    );

    // After it, a key kept for the number it reached is not used either.
    owner_device
        .reconcile(&mut new, &readers, &|_| None, true)
        .unwrap()
        .unwrap();
    new.merge_own_commit(&owner_device).unwrap();
    let kept = vec![HeldKey::confirmed(new.epoch(), [0x42; 32])];
    new.adopt_keys(kept.clone());
    old.adopt_keys(kept);
    let sealed = owner_device.seal(&new, text("y"), None, 2).unwrap();
    assert_eq!(body(&new.open(&sealed).unwrap()), "y");
    assert!(old.open(&sealed).is_err());
}

#[test]
fn older_keys_are_asked_for_from_the_newest_gap_in_those_held() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let (_, mut group, _) = group_of(&owner, &[&bob], &log.readers(channel));
    let channel = group.name();
    let now = group.epoch();
    // Kept from before the group went on without this device.
    group.carry(channel, 10, now, Vec::new());
    let kept = |epochs: &[u64]| {
        epochs
            .iter()
            .map(|&e| HeldKey::confirmed(e, [1; 32]))
            .collect()
    };
    group.adopt_channel_keys(channel, kept(&[3, 4, 5, 9]));
    assert_eq!(group.keys_unbroken_since(channel), Some(9));
    group.adopt_channel_keys(channel, kept(&[6, 7, 8]));
    assert_eq!(group.keys_unbroken_since(channel), Some(3));
}

// -- Calls --------------------------------------------------------------------

/// The id of a new voice channel.
fn voice_channel(log: &mut Log, owner: &Person) -> Id {
    log.by(
        owner,
        Change::CreateChannel(pb::CreateChannel {
            forum: false,
            sealed_name: Default::default(),
            sealed_topic: Default::default(),
            kind: pb::ChannelKind::Voice as i32,
            name: "lounge".into(),
            category: 0,
            topic: String::new(),
            position: 0,
            ..Default::default()
        }),
    );
    *log.state.channels.keys().max().unwrap()
}

#[test]
fn only_members_who_may_connect_get_keys_of_a_call() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = voice_channel(&mut log, &owner);
    log.by(&owner, deny_everyone(channel, Permissions::CONNECT));
    let call = Readers::of_call(&log.state, channel, &|_| None, log.time);
    assert!(
        log.readers(channel).devices.contains_key(&bob.device_key()),
        "bob may still view the channel"
    );
    assert!(
        !call.devices.contains_key(&bob.device_key()),
        "but may not join its call"
    );
    assert!(call.devices.contains_key(&owner.device_key()));
    assert!(call.history.is_empty(), "a call shares no history");
}

// -- Welcomes and trees -------------------------------------------------------

/// The owner's commit adding `others` to a new group, with the packages
/// it used, by device.
fn adding(
    owner: &Device,
    others: &[&Device],
    readers: &Readers,
) -> (Group, Commit, BTreeMap<PublicKey, Vec<u8>>) {
    let mut group = owner.create_group(1, 0, readers.head).unwrap();
    let packages: BTreeMap<PublicKey, Vec<u8>> = others
        .iter()
        .map(|d| (d.device_key(), d.key_package().unwrap()))
        .collect();
    let commit = owner
        .reconcile(&mut group, readers, &|d| packages.get(d).cloned(), false)
        .unwrap()
        .unwrap();
    (group, commit, packages)
}

#[test]
fn a_welcome_carries_no_tree_and_its_tree_travels_beside_it() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (bob_device, carol_device) = (bob.device(), carol.device());
    let (_, commit, _) = adding(&owner.device(), &[&bob_device, &carol_device], &readers);
    let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
    // Without the tree the welcome can't be joined: it isn't inside.
    // (A failed join spends the package, so another device tries it.)
    assert!(
        carol_device
            .join(&welcome, &[], |_| Ok(readers.clone()))
            .is_err()
    );
    let joined = bob_device
        .join(&welcome, &tree, |_| Ok(readers.clone()))
        .unwrap();
    assert_eq!(joined.epoch(), 1);
}

#[test]
fn a_tree_other_than_the_one_the_welcome_names_is_refused() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (bob_device, carol_device) = (bob.device(), carol.device());
    let (_, commit, _) = adding(&owner.device(), &[&bob_device, &carol_device], &readers);
    // A tree of the same members, made by another commit: as a server
    // passing on someone else's tree would hand it over.
    let (_, other, _) = adding(&owner.device(), &[&bob.device(), &carol.device()], &readers);
    let refused = bob_device.join(
        commit.welcome.as_ref().unwrap(),
        other.tree.as_ref().unwrap(),
        |_| Ok(readers.clone()),
    );
    match refused {
        Err(EncryptionError::Mls(m)) => assert!(m.contains("tree hash does not match"), "{m}"),
        other => panic!(
            "expected a refused tree, got {:?}",
            other.map(|g| g.epoch())
        ),
    }
}

#[test]
fn a_trimmed_welcome_holds_only_the_named_packages_entries_and_still_joins() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (bob_device, carol_device) = (bob.device(), carol.device());
    let (_, commit, packages) = adding(&owner.device(), &[&bob_device, &carol_device], &readers);
    let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
    let bob_ref = key_package_ref(&packages[&bob.device_key()]).unwrap();
    let carol_ref = key_package_ref(&packages[&carol.device_key()]).unwrap();
    let for_bob = trim_welcome(&welcome, &[vec![9; 32], bob_ref.clone()]).unwrap();
    assert!(for_bob.len() < welcome.len());
    let both = trim_welcome(&welcome, &[bob_ref, carol_ref]).unwrap();
    assert_eq!(
        both, welcome,
        "naming every entry keeps the welcome as it was"
    );
    // Carol's entry is gone from Bob's copy.
    assert!(
        carol_device
            .join(&for_bob, &tree, |_| Ok(readers.clone()))
            .is_err()
    );
    let joined = bob_device
        .join(&for_bob, &tree, |_| Ok(readers.clone()))
        .unwrap();
    assert_eq!(joined.epoch(), 1);
    assert_eq!(trim_welcome(&welcome, &[vec![9; 32]]), None);
    assert_eq!(trim_welcome(&[1, 2, 3], &[vec![9; 32]]), None);
    assert_eq!(key_package_ref(&[1, 2, 3]), None);
}

// -- Add-only commits ------------------------------------------------------------

#[test]
fn an_add_only_commit_whose_authenticated_head_is_altered_in_transit_is_refused() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut owner_group, mut joined) = group_of(&owner, &[&bob], &readers);
    let (bob_device, mut bob_group) = joined.pop().unwrap();
    log.admit(&owner, &carol);
    let after = log.readers(channel);
    let package = carol.device().key_package().unwrap();
    let commit = owner_device
        .reconcile(&mut owner_group, &after, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    assert_eq!(commit_head_hint(&commit.commit), Some(after.head));
    let at = commit
        .commit
        .windows(HEAD_AAD.len())
        .position(|w| w == HEAD_AAD)
        .unwrap();
    let mut altered = commit.commit.clone();
    altered[at + HEAD_AAD.len() + 7] ^= 1;
    let epoch = bob_group.epoch();
    let refused = bob_device.process_commit(&mut bob_group, &altered, |_| Ok(after.clone()));
    assert!(
        matches!(refused, Err(EncryptionError::Mls(_))),
        "{refused:?}"
    );
    assert_eq!(bob_group.epoch(), epoch);
    bob_device
        .process_commit(&mut bob_group, &commit.commit, |_| Ok(after.clone()))
        .unwrap();
    assert_eq!(bob_group.head(), Some(after.head));
}

/// A device's replay, answering truthfully at these heads and at no other.
fn replay(heads: &[&Readers]) -> impl Fn(Head) -> Result<Readers, EncryptionError> {
    let heads: Vec<Readers> = heads.iter().map(|r| (*r).clone()).collect();
    move |head| {
        heads
            .iter()
            .find(|r| r.head == head)
            .cloned()
            .ok_or(EncryptionError::UnknownHead)
    }
}

#[test]
fn a_welcome_hint_older_than_the_group_context_head_is_ignored() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let first = log.readers(channel);
    let (owner_device, mut owner_group, _) = group_of(&owner, &[&bob], &first);
    // An entry that changes no reader: a commit moves the context's head.
    log.channel(&owner);
    let moved = log.readers(channel);
    owner_device
        .reconcile(&mut owner_group, &moved, &|_| None, false)
        .unwrap()
        .unwrap();
    owner_group.merge_own_commit(&owner_device).unwrap();
    let carol_device = carol.device();
    let package = carol_device.key_package().unwrap();
    let commit = owner_device
        .reconcile(&mut owner_group, &moved, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    // Whoever delivers the commit names the first head instead.
    let group = carol_device
        .join_at(
            commit.welcome.as_ref().unwrap(),
            commit.tree.as_deref().unwrap(),
            Some(first.head),
            replay(&[&first, &moved]),
        )
        .unwrap();
    assert_eq!(group.head(), Some(moved.head));
}

#[test]
fn a_welcome_hint_naming_a_head_at_which_a_member_is_not_entitled_is_refused() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let first = log.readers(channel);
    let (owner_device, mut owner_group, _) = group_of(&owner, &[&bob], &first);
    let carol_device = carol.device();
    let package = carol_device.key_package().unwrap();
    let commit = owner_device
        .reconcile(&mut owner_group, &first, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    // Bob is kicked later; whoever delivers the commit names that head.
    log.by(
        &owner,
        Change::Kick(pb::Kick {
            member: bob.id().to_vec(),
            ..Default::default()
        }),
    );
    let later = log.readers(channel);
    let refused = carol_device.join_at(
        commit.welcome.as_ref().unwrap(),
        commit.tree.as_deref().unwrap(),
        Some(later.head),
        replay(&[&first, &later]),
    );
    assert_eq!(refused.err(), Some(EncryptionError::NotEntitled));
    // Nothing was kept: no group, so no epoch key.
    assert_eq!(
        carol_device.load_group(&group_id(1, 0), vec![], None).err(),
        Some(EncryptionError::Malformed)
    );
}

#[test]
fn an_add_only_commit_naming_a_head_older_than_the_last_add_named_is_refused() {
    let (owner, bob, carol, dave) = (Person::new(), Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    for person in [&bob, &carol, &dave] {
        log.admit(&owner, person);
    }
    let channel = log.channel(&owner);
    let first = log.readers(channel);
    let (owner_device, mut owner_group, mut joined) = group_of(&owner, &[&bob], &first);
    let (bob_device, mut bob_group) = joined.pop().unwrap();
    log.channel(&owner);
    let middle = log.readers(channel);
    log.channel(&owner);
    let last = log.readers(channel);
    // Carol is added at the last head: the group context keeps the first.
    let package = carol.device().key_package().unwrap();
    let add = owner_device
        .reconcile(&mut owner_group, &last, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    owner_group.merge_own_commit(&owner_device).unwrap();
    bob_device
        .process_commit(
            &mut bob_group,
            &add.commit,
            replay(&[&first, &middle, &last]),
        )
        .unwrap();
    assert_eq!(bob_group.head(), Some(last.head));
    // Dave is added back at the middle head.
    let package = dave.device().key_package().unwrap();
    let rollback = owner_device
        .reconcile(&mut owner_group, &middle, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    assert_eq!(commit_head_hint(&rollback.commit), Some(middle.head));
    let epoch = bob_group.epoch();
    let refused = bob_device.process_commit(
        &mut bob_group,
        &rollback.commit,
        replay(&[&first, &middle, &last]),
    );
    assert_eq!(refused, Err(EncryptionError::UnknownHead));
    assert_eq!(bob_group.epoch(), epoch);
    assert_eq!(bob_group.head(), Some(last.head));
}

/// Applies `commit` in each of `members`' groups.
fn apply_all(members: &mut [(Device, Group)], commit: &Commit, readers: &Readers) {
    for (device, group) in members {
        device
            .process_commit(group, &commit.commit, |_| Ok(readers.clone()))
            .unwrap();
    }
}

/// Takes `person`'s device and group out of `members`.
fn take(members: &mut Vec<(Device, Group)>, person: &Person) -> (Device, Group) {
    let at = members
        .iter()
        .position(|(d, _)| d.device_key() == person.device_key())
        .unwrap();
    members.remove(at)
}

#[test]
fn a_commit_with_a_path_after_an_add_without_one_reaches_the_added_device() {
    let people: Vec<Person> = (0..7).map(|_| Person::new()).collect();
    let [owner, bob, carol, xavier, erin, frank, dave] = &people[..] else {
        unreachable!()
    };
    let mut log = Log::found(owner);
    for person in &people[1..] {
        log.admit(owner, person);
    }
    let channel = log.channel(owner);
    let kick = |log: &mut Log, person: &Person| {
        log.by(
            owner,
            Change::Kick(pb::Kick {
                member: person.id().to_vec(),
                ..Default::default()
            }),
        );
    };
    // Leaves 0 to 5, each add taking the leftmost blank leaf: the owner,
    // Bob, Carol, Xavier, Erin, Frank.
    let first = log.readers(channel);
    let (owner_device, mut owner_group, mut others) = group_of(owner, &[bob], &first);
    for person in [carol, xavier, erin, frank] {
        let device = person.device();
        let package = device.key_package().unwrap();
        let add = owner_device
            .reconcile(&mut owner_group, &first, &|_| Some(package.clone()), false)
            .unwrap()
            .unwrap();
        owner_group.merge_own_commit(&owner_device).unwrap();
        apply_all(&mut others, &add, &first);
        let group = device
            .join_at(
                add.welcome.as_ref().unwrap(),
                add.tree.as_deref().unwrap(),
                commit_head_hint(&add.commit),
                |_| Ok(first.clone()),
            )
            .unwrap();
        others.push((device, group));
    }
    // Xavier's removal leaves leaf 3 blank.
    kick(&mut log, xavier);
    let readers = log.readers(channel);
    let removal = owner_device
        .reconcile(&mut owner_group, &readers, &|_| None, false)
        .unwrap()
        .unwrap();
    owner_group.merge_own_commit(&owner_device).unwrap();
    take(&mut others, xavier);
    apply_all(&mut others, &removal, &readers);
    // Carol's path (from leaf 2) sets the parent of leaves 0 to 3 and the
    // root; the parent of leaves 2 and 3 stays blank, as leaf 3 is.
    log.channel(owner);
    let readers = log.readers(channel);
    let (carol_device, mut carol_group) = take(&mut others, carol);
    let path = carol_device
        .reconcile(&mut carol_group, &readers, &|_| None, false)
        .unwrap()
        .unwrap();
    carol_group.merge_own_commit(&carol_device).unwrap();
    others.push((owner_device, owner_group));
    apply_all(&mut others, &path, &readers);
    others.push((carol_device, carol_group));
    // Dave takes leaf 3 by an add without a path: an unmerged leaf of the
    // two parents Carol set.
    let dave_device = dave.device();
    let package = dave_device.key_package().unwrap();
    let (owner_device, mut owner_group) = take(&mut others, owner);
    let add = owner_device
        .reconcile(
            &mut owner_group,
            &readers,
            &|_| Some(package.clone()),
            false,
        )
        .unwrap()
        .unwrap();
    owner_group.merge_own_commit(&owner_device).unwrap();
    apply_all(&mut others, &add, &readers);
    let dave_group = dave_device
        .join_at(
            add.welcome.as_ref().unwrap(),
            add.tree.as_deref().unwrap(),
            commit_head_hint(&add.commit),
            |_| Ok(readers.clone()),
        )
        .unwrap();
    others.push((owner_device, owner_group));
    others.push((dave_device, dave_group));
    // Frank's removal, committed by Erin (leaf 4): her path reaches the
    // left half through the parent Carol set, whose key Dave never got.
    kick(&mut log, frank);
    let readers = log.readers(channel);
    let (erin_device, mut erin_group) = take(&mut others, erin);
    take(&mut others, frank);
    let removal = erin_device
        .reconcile(&mut erin_group, &readers, &|_| None, false)
        .unwrap()
        .unwrap();
    erin_group.merge_own_commit(&erin_device).unwrap();
    apply_all(&mut others, &removal, &readers);
    let sealed = erin_device
        .seal(&erin_group, text("after"), None, 1)
        .unwrap();
    for (_, group) in &others {
        assert_eq!(group.head(), Some(readers.head));
        assert_eq!(body(&group.open(&sealed).unwrap()), "after");
    }
}

/// MLS's variable-length size prefix (RFC 9420, section 2.1.2).
fn mls_size(n: usize) -> Vec<u8> {
    match n {
        0..=0x3f => vec![n as u8],
        0x40..=0x3fff => (0x4000 | n as u16).to_be_bytes().to_vec(),
        _ => (0x8000_0000 | n as u32).to_be_bytes().to_vec(),
    }
}

/// `person`'s device's key package with its init key replaced by
/// `init_key`, signed again by the device so it validates.
fn key_package_with_init_key(person: &Person, init_key: &[u8]) -> Vec<u8> {
    let package = person.device().key_package().unwrap();
    // MLSMessage: version and wire format, then KeyPackageTBS, then the
    // Ed25519 signature (size prefix 0x4040, 64 bytes).
    let (header, rest) = package.split_at(4);
    let (tbs, signature) = rest.split_at(rest.len() - 66);
    assert_eq!(&signature[..2], &[0x40, 0x40]);
    // KeyPackageTBS: version and ciphersuite, then the init key.
    let old_len = HPKE_PUBLIC_KEY_BYTES;
    assert_eq!(&tbs[4..6], mls_size(old_len).as_slice());
    let mut forged = tbs[..4].to_vec();
    forged.extend(mls_size(init_key.len()));
    forged.extend_from_slice(init_key);
    forged.extend_from_slice(&tbs[6 + old_len..]);
    let label = b"MLS 1.0 KeyPackageTBS";
    let mut content = mls_size(label.len());
    content.extend_from_slice(label);
    content.extend(mls_size(forged.len()));
    content.extend_from_slice(&forged);
    let signature = DeviceSigner(&person.device).sign(&content).unwrap();
    let mut out = header.to_vec();
    out.extend(forged);
    out.extend(mls_size(signature.len()));
    out.extend_from_slice(&signature);
    out
}

#[test]
fn a_key_package_whose_init_key_is_not_the_suites_length_is_refused() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let device = owner.device();
    // The forged package is well formed: with a full-length key it adds.
    let good = key_package_with_init_key(&bob, &[7; HPKE_PUBLIC_KEY_BYTES]);
    assert!(key_package_ref(&good).is_some());
    assert!(key_package_owner(&good).is_some());
    for (start, short) in [vec![7; 32], vec![7; HPKE_PUBLIC_KEY_BYTES - 1]]
        .into_iter()
        .enumerate()
    {
        let package = key_package_with_init_key(&bob, &short);
        assert_eq!(key_package_ref(&package), None);
        assert_eq!(key_package_owner(&package), None);
        let mut group = device
            .create_group(channel, start as u64, readers.head)
            .unwrap();
        let added = device
            .reconcile(&mut group, &readers, &|_| Some(package.clone()), false)
            .unwrap();
        assert!(added.is_none(), "no device added");
    }
}

/// `content` signed as MLS's SignWithLabel does (RFC 9420, section 5.1.2).
fn sign_with_label(person: &Person, label: &[u8], content: &[u8]) -> Vec<u8> {
    let mut signed = mls_size(label.len());
    signed.extend_from_slice(label);
    signed.extend(mls_size(content.len()));
    signed.extend_from_slice(content);
    let signature = DeviceSigner(&person.device).sign(&signed).unwrap();
    let mut out = mls_size(signature.len());
    out.extend_from_slice(&signature);
    out
}

/// `person`'s device's key package with its leaf node's encryption key
/// replaced by `key`, the leaf and the package signed again by the device
/// so both validate.
fn key_package_with_leaf_key(person: &Person, key: &[u8]) -> KeyPackage {
    let package = person.device().key_package().unwrap();
    let (header, rest) = package.split_at(4);
    let tbs = &rest[..rest.len() - 66];
    // KeyPackageTBS: version, ciphersuite, the init key, the leaf node,
    // then the package's extensions (none).
    let leaf_at = 6 + HPKE_PUBLIC_KEY_BYTES;
    assert_eq!(tbs.last(), Some(&0));
    let leaf = &tbs[leaf_at..tbs.len() - 1];
    // LeafNode: its TBS (the encryption key first) and its signature.
    let leaf_tbs = &leaf[..leaf.len() - 66];
    assert_eq!(&leaf_tbs[..2], mls_size(HPKE_PUBLIC_KEY_BYTES).as_slice());
    let mut forged_leaf = mls_size(key.len());
    forged_leaf.extend_from_slice(key);
    forged_leaf.extend_from_slice(&leaf_tbs[2 + HPKE_PUBLIC_KEY_BYTES..]);
    let signature = sign_with_label(person, b"MLS 1.0 LeafNodeTBS", &forged_leaf);
    forged_leaf.extend(signature);
    let mut forged = tbs[..leaf_at].to_vec();
    forged.extend(forged_leaf);
    forged.push(0);
    let signature = sign_with_label(person, b"MLS 1.0 KeyPackageTBS", &forged);
    let mut bytes = header.to_vec();
    bytes.extend(forged);
    bytes.extend(signature);
    let MlsMessageBodyIn::KeyPackage(package) = MlsMessageIn::tls_deserialize_exact(&bytes)
        .unwrap()
        .extract()
    else {
        unreachable!()
    };
    package
        .validate(Provider::default().crypto(), ProtocolVersion::Mls10)
        .unwrap()
}

#[test]
fn a_key_package_no_commit_can_add_keeps_nobody_else_out() {
    let (owner, carol, bob, mallory) = (Person::new(), Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    for person in [&carol, &bob, &mallory] {
        log.admit(&owner, person);
    }
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let sent = |package: KeyPackage| MlsMessageOut::from(package).to_bytes().unwrap();
    let carols = |group: &Group| {
        let mut members = group.mls.members();
        let leaf = members.find(|m| m.signature_key == carol.device_key().as_bytes());
        leaf.unwrap().encryption_key
    };
    // Built as `able` says, by the device itself.
    let built = |able: Capabilities| {
        let device = mallory.device();
        let package = KeyPackage::builder().leaf_node_capabilities(able).build(
            CIPHERSUITE,
            &device.provider,
            &DeviceSigner(&device.key),
            device.credential(),
        );
        sent(package.unwrap().key_package().clone())
    };
    let bobs = bob.device().key_package().unwrap();
    type Bad<'a> = &'a dyn Fn(&Group) -> Vec<u8>;
    let bad: [Bad; 7] = [
        // With the key of a leaf there, or of another package.
        &|group| sent(key_package_with_leaf_key(&mallory, &carols(group))),
        &|_| {
            let bobs = verify_key_package(&Provider::default(), &bobs).unwrap();
            let key = leaf_key(bobs.leaf_node()).unwrap();
            sent(key_package_with_leaf_key(&mallory, &key))
        },
        // Of an app that knows of no heads.
        &|_| {
            built(
                Capabilities::builder()
                    .ciphersuites(vec![CIPHERSUITE])
                    .build(),
            )
        },
        &|_| key_package_with_init_key(&mallory, &NO_KEY),
        &|_| sent(key_package_with_leaf_key(&mallory, &NO_KEY)),
        // Run out before everybody will have taken the commit.
        &|_| sent(key_package_for(&mallory, COMMITS_KEPT_DAYS * 24 * 60 * 60)),
        // With the key of a node above the leaves.
        &|group| {
            let above = parent_keys(&group.mls).remove(0);
            sent(key_package_with_leaf_key(&mallory, &above))
        },
    ];
    for (n, bad) in bad.iter().enumerate() {
        let (owner_device, mut group, _) = group_of(&owner, &[&carol], &readers);
        // The first commit with keys above the leaves.
        let none = |_: &PublicKey| None;
        let made = owner_device.reconcile(&mut group, &readers, &none, true);
        assert!(made.unwrap().is_some());
        group.merge_own_commit(&owner_device).unwrap();
        let bad = bad(&group);
        let packages = |d: &PublicKey| match *d {
            d if d == bob.device_key() => Some(bobs.clone()),
            d if d == mallory.device_key() => Some(bad.clone()),
            _ => None,
        };
        let made = owner_device.reconcile(&mut group, &readers, &packages, false);
        assert!(made.unwrap().is_some(), "{n}");
        group.merge_own_commit(&owner_device).unwrap();
        let inside: BTreeSet<_> = group.members().into_iter().map(|(who, _)| who).collect();
        assert!(inside.is_superset(&[owner.id(), carol.id()].into()));
        // Of two packages with one key, the first is added.
        assert_eq!(inside.len(), 3, "{n}");
        assert!(n == 1 || inside.contains(&bob.id()), "{n}");
    }
}

#[test]
fn a_device_to_add_anew_stays_where_its_package_cannot_be_used() {
    let (owner, carol, bob) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &carol);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let sent = |package: KeyPackage| MlsMessageOut::from(package).to_bytes().unwrap();
    let place = |group: &Group, person: &Person| {
        let mut members = group.mls.members();
        let leaf = members.find(|m| m.signature_key == person.device_key().as_bytes());
        leaf.unwrap().encryption_key
    };
    let (owner_device, mut group, _) = group_of(&owner, &[&carol, &bob], &readers);
    let mut damaged = carol.device().key_package().unwrap();
    *damaged.last_mut().unwrap() ^= 1;
    let bad = [
        damaged,
        sent(key_package_for(&carol, COMMITS_KEPT_DAYS * 24 * 60 * 60)),
        sent(key_package_with_leaf_key(&carol, &place(&group, &bob))),
        bob.device().key_package().unwrap(),
    ];
    let once = carol.device();
    let (once, always) = (
        once.key_package().unwrap(),
        once.last_resort_key_package().unwrap(),
    );
    let anew: BTreeSet<_> = [carol.device_key()].into();
    let mut renew = |renew: &Renew, package: &[u8]| {
        let packages = |_: &PublicKey| Some(package.to_vec());
        let made = owner_device.reconcile_renewing(&mut group, &readers, renew, &packages, false);
        let made = made.unwrap().is_some();
        if made {
            group.merge_own_commit(&owner_device).unwrap();
        }
        (made, group.members().len(), group.added().clone())
    };
    let if_added = Renew {
        if_added: anew.clone(),
        ..Default::default()
    };
    for (n, package) in bad.iter().enumerate() {
        assert!(!renew(&if_added, package).0, "{n}");
    }
    // By one package again and again, though its leaf stays the same then.
    for package in [&once, &always, &always] {
        assert_eq!(renew(&if_added, package), (true, 3, anew.clone()));
    }
    let regardless = Renew {
        regardless: anew,
        ..Default::default()
    };
    assert_eq!(renew(&regardless, &bad[0]), (true, 2, BTreeSet::new()));
}

#[test]
fn a_tree_holding_a_key_not_of_the_suites_length_is_refused_by_joiners_and_members() {
    let (owner, carol, bob, mallory) = (Person::new(), Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    for person in [&carol, &bob, &mallory] {
        log.admit(&owner, person);
    }
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, mut group, mut joined) = group_of(&owner, &[&carol], &readers);
    let (carol_device, mut carol_group) = joined.pop().unwrap();
    let epoch = carol_group.epoch();

    // A member's device past this check adds Mallory's device with a
    // short leaf key, beside Bob's honest one, as `reconcile` would.
    let bob_device = bob.device();
    let MlsMessageBodyIn::KeyPackage(bobs) =
        MlsMessageIn::tls_deserialize_exact(bob_device.key_package().unwrap())
            .unwrap()
            .extract()
    else {
        unreachable!()
    };
    let bobs = bobs
        .validate(owner_device.provider.crypto(), ProtocolVersion::Mls10)
        .unwrap();
    let mallorys = key_package_with_leaf_key(&mallory, &[7; 32]);
    group.mls.set_aad(head_aad(readers.head));
    let bundle = group
        .mls
        .commit_builder()
        .consume_proposal_store(false)
        .propose_adds(vec![mallorys, bobs])
        .load_psks(owner_device.provider.storage())
        .unwrap()
        .build(
            owner_device.provider.rand(),
            owner_device.provider.crypto(),
            &DeviceSigner(&owner_device.key),
            |_| true,
        )
        .unwrap()
        .stage_commit(&owner_device.provider)
        .unwrap();
    let (commit, welcome, _) = bundle.into_messages();
    let tree = group
        .mls
        .pending_commit()
        .unwrap()
        .export_ratchet_tree(
            owner_device.provider.crypto(),
            group.mls.export_ratchet_tree(),
        )
        .unwrap()
        .unwrap();
    let (commit, welcome) = (
        commit.to_bytes().unwrap(),
        welcome.unwrap().to_bytes().unwrap(),
    );
    let tree = openmls::prelude::tls_codec::Serialize::tls_serialize_detached(&tree).unwrap();

    // A member refuses the commit...
    assert_eq!(
        carol_device.process_commit(&mut carol_group, &commit, |_| Ok(readers.clone())),
        Err(EncryptionError::Malformed)
    );
    assert_eq!(carol_group.epoch(), epoch);
    // ...and a joiner the welcome with its tree.
    let refused = bob_device.join_at(&welcome, &tree, commit_head_hint(&commit), |_| {
        Ok(readers.clone())
    });
    assert_eq!(refused.err(), Some(EncryptionError::Malformed));
}

/// A commit of `device`'s with an update path and nothing else, for which its
/// app made the key pairs `spoils` counts (the path's nodes from below, then
/// its leaf) with the public key `with`. Merged into its own group.
fn spoiled_commit(
    device: &Device,
    group: &mut Group,
    head: Head,
    spoils: std::ops::Range<usize>,
    with: &[u8],
) -> Vec<u8> {
    let crypto = Spoiling {
        spoils,
        with: with.to_vec(),
        ..Spoiling::of(device)
    };
    let bundle = group
        .mls
        .commit_builder()
        .consume_proposal_store(false)
        .propose_group_context_extensions(head_extensions(head).unwrap())
        .unwrap()
        .load_psks(device.provider.storage())
        .unwrap()
        .build(
            device.provider.rand(),
            &crypto,
            &DeviceSigner(&device.key),
            |_| true,
        )
        .unwrap()
        .stage_commit(&device.provider)
        .unwrap();
    group.pending_head = Some(head);
    let commit = bundle.into_messages().0.to_bytes().unwrap();
    group.merge_own_commit(device).unwrap();
    commit
}

/// `owner`'s new group of everybody in `packages`: its first commit, and what
/// each of `joiners` makes of the welcome.
fn started_with(
    owner: &Device,
    readers: &Readers,
    packages: &BTreeMap<PublicKey, Vec<u8>>,
    joiners: &[&Device],
    changes: impl FnOnce(&mut Commit),
) -> (Group, Vec<Result<Group, EncryptionError>>) {
    let mut group = owner.create_group(1, 0, readers.head).unwrap();
    let commit = owner.reconcile(&mut group, readers, &|d| packages.get(d).cloned(), true);
    let mut commit = commit.unwrap().unwrap();
    group.merge_own_commit(owner).unwrap();
    changes(&mut commit);
    let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
    let hint = commit_head_hint(&commit.commit);
    let joins = |d: &&Device| d.join_at(&welcome, &tree, hint, |_| Ok(readers.clone()));
    (group, joiners.iter().map(joins).collect())
}

/// Else a later commit can't be read there, and whoever made it looks guilty.
#[test]
fn a_welcome_without_the_keys_above_a_device_lets_it_in_nowhere() {
    for size in 2..=9 {
        let people: Vec<Person> = (0..size).map(|_| Person::new()).collect();
        let mut log = Log::found(&people[0]);
        for person in &people[1..] {
            log.admit(&people[0], person);
        }
        let channel = log.channel(&people[0]);
        let readers = log.readers(channel);
        let mut owner = people[0].device();
        owner.renews = true;
        let others: Vec<Device> = people[1..].iter().map(Person::device).collect();
        let others: Vec<&Device> = others.iter().collect();
        for withholds in [true, false] {
            owner.withholds = withholds;
            let packages = (others.iter())
                .map(|d| (d.device_key(), d.key_package().unwrap()))
                .collect();
            let (group, joined) = started_with(&owner, &readers, &packages, &others, |_| {});
            assert!(owner.holds_its_keys(&group));
            for (device, joined) in others.iter().zip(joined) {
                match joined {
                    Err(e) => assert!(withholds && e == EncryptionError::KeysWithheld, "{e}"),
                    Ok(group) => {
                        assert!(!withholds && device.holds_its_keys(&group));
                        group.delete(device).unwrap();
                    }
                }
            }
            group.delete(&owner).unwrap();
        }
    }
}

/// Its leaf is one it made, and signed, with a key that this welcome gives it
/// no hold of.
#[test]
fn a_welcome_to_another_leaf_of_a_device_than_its_own_lets_it_in_nowhere() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (mut starter, bob) = (owner.device(), bob.device());
    let [older, newer] = [(); 2].map(|()| bob.key_package().unwrap());
    let [older_key, newer_key] =
        [&older, &newer].map(|p| verify_key_package(&bob.provider, p).unwrap());
    let of = |p: &KeyPackage| p.hpke_init_key().as_slice().to_vec();
    starter.misdirects = Some((of(&older_key), of(&newer_key)));
    let packages = [(bob.device_key(), older)].into();
    let (_, joined) = started_with(&starter, &readers, &packages, &[&bob], |commit| {
        let [from, to] =
            [&older_key, &newer_key].map(|p| p.hash_ref(bob.provider.crypto()).unwrap());
        let welcome = commit.welcome.as_mut().unwrap();
        let at = welcome
            .windows(from.as_slice().len())
            .position(|w| w == from.as_slice())
            .unwrap();
        welcome[at..][..to.as_slice().len()].copy_from_slice(to.as_slice());
    });
    assert_eq!(
        joined[0].as_ref().err(),
        Some(&EncryptionError::KeysWithheld)
    );
}

/// Whoever comes and goes, and whoever changes the group.
#[test]
fn every_member_of_a_changing_group_holds_the_keys_the_tree_gives_it() {
    let people: Vec<Person> = (0..9).map(|_| Person::new()).collect();
    let mut log = Log::found(&people[0]);
    for person in &people[1..] {
        log.admit(&people[0], person);
    }
    let channel = log.channel(&people[0]);
    let all = log.readers(channel);
    let mut readers = all.clone();
    for person in &people[5..] {
        readers.devices.remove(&person.device_key());
    }
    let others: Vec<_> = people[1..5].iter().collect();
    let (device, group, joined) = group_of(&people[0], &others, &readers);
    let mut devices: Vec<(Device, Option<Group>)> = std::iter::once((device, group))
        .chain(joined)
        .map(|(d, g)| (d, Some(g)))
        .collect();
    devices.extend(people[5..].iter().map(|p| (p.device(), None)));
    let (mut added, mut with_path) = (0, 0);
    for step in 0..60 {
        let at = OsRng.next_u32() as usize % 9;
        let inside = |(_, (_, g)): &(usize, &(Device, Option<Group>))| g.is_some();
        let by: Vec<usize> = (devices.iter().enumerate())
            .filter(inside)
            .map(|(n, _)| n)
            .filter(|n| *n != at)
            .collect();
        let by = by[OsRng.next_u32() as usize % by.len()];
        let key = devices[at].0.device_key();
        match readers.devices.remove(&key) {
            Some(_) if readers.devices.len() > 1 => {}
            _ => drop(readers.devices.insert(key, all.devices[&key])),
        }
        let package = devices[at].0.key_package().unwrap();
        let (device, group) = &mut devices[by];
        let commit = device
            .reconcile(
                group.as_mut().unwrap(),
                &readers,
                &|d| (*d == key).then(|| package.clone()),
                step % 3 == 0,
            )
            .unwrap();
        let Some(commit) = commit else { continue };
        group.as_mut().unwrap().merge_own_commit(device).unwrap();
        let hint = commit_head_hint(&commit.commit);
        with_path += usize::from(hint.is_none());
        for (n, (device, held)) in devices.iter_mut().enumerate() {
            if let (Some(group), true) = (held.as_mut(), n != by) {
                device
                    .process_commit(group, &commit.commit, |_| Ok(readers.clone()))
                    .unwrap();
            }
            if let Some(group) = held.take_if(|g| !g.is_active()) {
                group.delete(device).unwrap();
            }
            if let (None, Some(welcome), true) = (&held, &commit.welcome, n == at) {
                let tree = commit.tree.as_ref().unwrap();
                let joined = device.join_at(welcome, tree, hint, |_| Ok(readers.clone()));
                *held = Some(joined.unwrap());
                added += 1;
            }
            if let Some(group) = held {
                assert!(device.holds_its_keys(group), "device {n}, step {step}");
            }
        }
    }
    assert!(added > 5 && with_path > 5, "{added}, {with_path}");
}

/// A member whose clock is a little behind refuses the commit that adds one,
/// and would blame whoever made it.
#[test]
fn a_package_valid_only_from_now_on_is_left_for_later() {
    let (owner, bob) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner, bob) = (owner.device(), bob.device());
    let now = Lifetime::new(0).not_after();
    for (since, fits) in [(now, false), (now - 5 * 60, false), (now - 11 * 60, true)] {
        let package = bob.key_package_dated(since, now + 90 * 24 * 60 * 60);
        assert_eq!(addable_from(&package).is_none(), fits);
        assert_eq!(key_package_adds(&package), fits);
        let mut group = owner.create_group(1, 0, readers.head).unwrap();
        let commit = owner.reconcile(&mut group, &readers, &|_| Some(package.clone()), true);
        assert_eq!(commit.unwrap().unwrap().welcome.is_some(), fits);
        group.delete(&owner).unwrap();
    }
}

#[test]
fn the_keys_of_a_package_are_read_where_they_stand() {
    let bytes = Person::new().device().key_package().unwrap();
    let package = verify_key_package(&Provider::new().unwrap(), &bytes).unwrap();
    let keys = [
        package.hpke_init_key().as_slice().to_vec(),
        leaf_key(package.leaf_node()).unwrap(),
    ];
    assert_eq!(key_package_keys(&bytes).unwrap(), [&keys[0][..], &keys[1]]);
    // Where the server looks for them among those it holds.
    assert_eq!((PACKAGE_KEYS_AT, HPKE_PUBLIC_KEY_BYTES), ([10, 1228], 1216));
    let at = PACKAGE_KEYS_AT.map(|at| &bytes[at..at + HPKE_PUBLIC_KEY_BYTES]);
    assert_eq!(at, [&keys[0][..], &keys[1]]);
    // The same lengths in four bytes each.
    let mut longer = bytes[..8].to_vec();
    for key in &keys {
        longer.extend((0x8000_0000 | key.len() as u32).to_be_bytes());
        longer.extend(key);
    }
    assert_eq!(key_package_keys(&longer).unwrap(), [&keys[0][..], &keys[1]]);
    // No app adds a package written so: it would hide from the server's look.
    let mut odd = bytes[..8].to_vec();
    odd.extend((0x8000_0000 | HPKE_PUBLIC_KEY_BYTES as u32).to_be_bytes());
    odd.extend(&bytes[10..]);
    assert!(verify_key_package(&Provider::new().unwrap(), &odd).is_err());
    for cut in [0, 8, 9, 20, 1226, 1300] {
        assert_eq!(key_package_keys(&bytes[..cut]), None);
    }
}

/// Whether that is the reader's clock or whoever made the change, only the
/// dates say.
#[test]
fn a_change_refused_for_a_packages_dates_says_which() {
    let people: [Person; 3] = std::array::from_fn(|_| Person::new());
    let [owner, bob, cat] = &people;
    let mut log = Log::found(owner);
    log.admit(owner, bob);
    let channel = log.channel(owner);
    let (mut device, mut group, mut joined) = group_of(owner, &[bob], &log.readers(channel));
    log.admit(owner, cat);
    let readers = log.readers(channel);
    let until = Lifetime::new(3).not_after();
    let package = cat.device().key_package_dated(until - 60 * 60, until);
    device.adds_any = true;
    let commit = device.reconcile(&mut group, &readers, &|_| Some(package.clone()), false);
    let commit = commit.unwrap().unwrap().commit;
    while Lifetime::new(0).not_after() <= until {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let (bob, group) = &mut joined[0];
    let read = bob.judge_commit(group, &commit, |_| Ok(readers.clone()), &mut None);
    assert_eq!(read.unwrap_err(), EncryptionError::RanOut(until));
}

/// As long as a key, and none.
const NO_KEY: [u8; HPKE_PUBLIC_KEY_BYTES] = [0xff; HPKE_PUBLIC_KEY_BYTES];

/// A channel's group of five, its log, and a sixth member outside it.
/// `at` gives the person, device and group at a leaf.
struct Five {
    people: Vec<Person>,
    readers: Readers,
    at: BTreeMap<u32, (usize, Device, Group)>,
}

impl Five {
    fn new() -> Self {
        let people: Vec<Person> = (0..6).map(|_| Person::new()).collect();
        let mut log = Log::found(&people[0]);
        for person in &people[1..] {
            log.admit(&people[0], person);
        }
        let channel = log.channel(&people[0]);
        let mut readers = log.readers(channel);
        readers.devices.remove(&people[5].device_key());
        let others: Vec<_> = people[1..5].iter().collect();
        let (device, group, joined) = group_of(&people[0], &others, &readers);
        let everyone = std::iter::once((device, group)).chain(joined);
        let at = everyone.enumerate();
        let at = at.map(|(n, (d, g))| (g.own_leaf(), (n, d, g))).collect();
        Self {
            people,
            readers,
            at,
        }
    }

    fn key(&self, leaf: u32) -> PublicKey {
        self.at[&leaf].1.device_key()
    }

    /// The device at `leaf` commits what brings the group to the readers,
    /// adding whoever is missing, and every other device takes it.
    fn commit(&mut self, leaf: u32) -> Option<Commit> {
        let people = &self.people;
        let packages = |d: &PublicKey| {
            let person = people.iter().find(|p| p.device_key() == *d);
            let device = self.at.values().find(|(_, own, _)| own.device_key() == *d);
            let package = match device {
                Some((_, device, _)) => device.key_package(),
                None => person?.device().key_package(),
            };
            package.ok()
        };
        let packages: BTreeMap<_, _> = (self.readers.devices.keys())
            .filter_map(|d| Some((*d, packages(d)?)))
            .collect();
        let (_, device, group) = self.at.get_mut(&leaf).unwrap();
        let commit = device
            .reconcile(group, &self.readers, &|d| packages.get(d).cloned(), true)
            .unwrap()?;
        group.merge_own_commit(device).unwrap();
        for (other, (_, device, group)) in &mut self.at {
            if *other != leaf && group.is_active() {
                let readers = self.readers.clone();
                device
                    .process_commit(group, &commit.commit, |_| Ok(readers))
                    .unwrap();
            }
        }
        Some(commit)
    }

    /// The device at leaf 3 commits with a leaf key of its choice, which
    /// every other device takes.
    fn spoil(&mut self, key: &[u8]) {
        let head = self.readers.head;
        let (_, device, group) = self.at.get_mut(&3).unwrap();
        let commit = spoiled_commit(device, group, head, 3..4, key);
        for (leaf, (_, device, group)) in &mut self.at {
            if *leaf != 3 {
                let readers = self.readers.clone();
                device
                    .process_commit(group, &commit, |_| Ok(readers))
                    .unwrap();
            }
        }
    }

    fn holds(&self, leaf: u32, device: &PublicKey) -> bool {
        let members = self.at[&leaf].2.members();
        members.iter().any(|(_, d)| d == device)
    }
}

#[test]
fn a_member_whose_own_commit_left_a_key_nothing_seals_to_stops_nobody() {
    // Whoever stands beside them renews the group's keys.
    let mut five = Five::new();
    five.spoil(&NO_KEY);
    let theirs = five.key(3);
    five.commit(2).unwrap();
    assert!(!five.at[&3].2.is_active());
    assert!(!five.holds(0, &theirs) && five.holds(0, &five.key(2)));
    // The log still entitles that device: the next commit adds it anew.
    five.commit(0).unwrap();
    assert!(five.holds(2, &theirs) && five.holds(4, &theirs));

    // Somebody else removes the one beside them, or them.
    for gone in [2, 3] {
        let mut five = Five::new();
        five.spoil(&NO_KEY);
        let (gone, stays) = (five.key(gone), five.key(1));
        five.readers.devices.remove(&gone);
        five.commit(0).unwrap();
        assert!(!five.holds(1, &gone) && five.holds(4, &stays));
        five.commit(1).unwrap();
        five.commit(4).unwrap();
        assert_eq!(five.at[&0].2.members().len(), 4);
    }
}

#[test]
fn a_member_whose_leaf_repeats_a_key_of_the_tree_keeps_nobody_from_joining() {
    let mut five = Five::new();
    // The key of the node above leaves 0 and 1, which 0's commit made.
    five.commit(0).unwrap();
    let key = parent_keys(&five.at[&3].2.mls).remove(0);
    five.spoil(&key);
    let late = &five.people[5];
    let (late, id) = (late.device(), late.id());
    five.readers.devices.insert(late.device_key(), id);
    let packages = |d: &PublicKey| (*d == late.device_key()).then(|| late.key_package().unwrap());
    let (_, device, group) = five.at.get_mut(&4).unwrap();
    let commit = device.reconcile(group, &five.readers, &packages, false);
    let commit = commit.unwrap().unwrap();
    let joined = late.join_at(
        &commit.welcome.unwrap(),
        &commit.tree.unwrap(),
        commit_head_hint(&commit.commit),
        |_| Ok(five.readers.clone()),
    );
    let members = joined.unwrap().members();
    assert_eq!(members.len(), 5);
    assert!(!members.iter().any(|(_, d)| *d == five.key(3)));
}

/// Five devices, where the one at leaf 3 put a key of its choice (made of
/// the group as it was) into the node above it and leaf 2: only leaf 2 can
/// tell, and the others have taken the commit.
fn spoiled_above(key: impl Fn(&Five) -> Vec<u8>) -> Five {
    // Which node of the path the spoiled pair is for is up to chance.
    for _ in 0..200 {
        let mut five = Five::new();
        five.commit(0).unwrap();
        let key = key(&five);
        let head = five.readers.head;
        let (_, device, group) = five.at.get_mut(&3).unwrap();
        let commit = spoiled_commit(device, group, head, 0..1, &key);
        let readers = five.readers.clone();
        let takes = |five: &mut Five, leaf| {
            let (_, device, group) = five.at.get_mut(&leaf).unwrap();
            let taken = device.process_commit(group, &commit, |_| Ok(readers.clone()));
            taken.is_ok()
        };
        if [0, 1, 4].map(|leaf| takes(&mut five, leaf)) == [true; 3] {
            assert!(!takes(&mut five, 2));
            return five;
        }
    }
    panic!("never that node");
}

#[test]
fn a_group_whose_shared_keys_a_member_spoiled_says_so_to_who_would_change_it() {
    // Nothing can be sealed to one: who has it beside their way up makes no
    // commit.
    let five = &mut spoiled_above(|_| NO_KEY.to_vec());
    let readers = five.readers.clone();
    let (_, device, group) = five.at.get_mut(&0).unwrap();
    assert!(device.reconcile(group, &readers, &|_| None, true).is_err());
    // Two are the same: no one could join by a commit that adds them.
    let five = &mut spoiled_above(|five| parent_keys(&five.at[&3].2.mls).remove(0));
    let late = five.people[5].device();
    let (id, package) = (five.people[5].id(), late.key_package().unwrap());
    let mut readers = five.readers.clone();
    readers.devices.insert(late.device_key(), id);
    let (_, device, group) = five.at.get_mut(&4).unwrap();
    let added = device.reconcile(group, &readers, &|_| Some(package.clone()), false);
    assert!(added.is_err());
}

/// `person`'s device's key package, valid for `seconds` from now.
fn key_package_for(person: &Person, seconds: u64) -> KeyPackage {
    let device = person.device();
    let package = KeyPackage::builder()
        .leaf_node_capabilities(capabilities())
        .key_package_lifetime(Lifetime::new(seconds))
        .build(
            CIPHERSUITE,
            &device.provider,
            &DeviceSigner(&device.key),
            device.credential(),
        );
    package.unwrap().key_package().clone()
}

#[test]
fn a_device_that_never_committed_keeps_nobody_from_joining_once_its_package_ran_out() {
    let (owner, quiet, late) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &quiet);
    log.admit(&owner, &late);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let device = owner.device();
    let mut group = device.create_group(channel, 0, readers.head).unwrap();
    let package = key_package_for(&quiet, 2);
    let ends = package.life_time().not_after();
    device
        .build_commit(&mut group, readers.head, &[], &[package])
        .unwrap();
    group.pending_head = Some(readers.head);
    group.merge_own_commit(&device).unwrap();
    while Lifetime::new(0).not_after() <= ends {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let late = late.device();
    let packages = |d: &PublicKey| (*d == late.device_key()).then(|| late.key_package().unwrap());
    let commit = device.reconcile(&mut group, &readers, &packages, false);
    let commit = commit.unwrap().unwrap();
    let joined = late.join_at(
        &commit.welcome.unwrap(),
        &commit.tree.unwrap(),
        commit_head_hint(&commit.commit),
        |_| Ok(readers.clone()),
    );
    assert_eq!(joined.unwrap().members().len(), 3);
}

/// Times opening 1,000 texts from one sender, a round at a time.
#[test]
#[ignore = "timing, run by hand with --release"]
fn time_opening_1000_texts_from_one_sender() {
    let (owner, carol) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &carol);
    let channel = log.channel(&owner);
    let readers = log.readers(channel);
    let (owner_device, owner_group, mut joined) = group_of(&owner, &[&carol], &readers);
    let (_, carol_group) = joined.pop().unwrap();
    let sealed: Vec<_> = (0..1000u64)
        .map(|i| {
            owner_device
                .seal(&owner_group, text(&format!("t{i}")), None, i)
                .unwrap()
        })
        .collect();
    for round in 0..7 {
        let start = std::time::Instant::now();
        for s in &sealed {
            carol_group.open(s).unwrap();
        }
        eprintln!(
            "TIMING round={round} ms={:.1}",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
}

#[test]
fn keys_one_member_planted_hold_one_place_and_never_keep_the_right_key_unheld() {
    // Carol seals four texts under four wrong keys while the epoch is
    // current, then answers Bob's request with those four keys.
    let wrongs = [[7u8; 32], [8; 32], [9; 32], [10; 32]];
    let (mut n, sealed) = Newcomers::new(|carol, group| {
        let epoch = group.channel_epoch(group.name()).unwrap();
        let mut v: Vec<Vec<u8>> = wrongs
            .iter()
            .map(|k| sealed_under(carol, group.name(), epoch, *k, "planted"))
            .collect();
        v.push(carol.seal(group, text("carol then"), None, 2).unwrap());
        v
    });
    let carol_then = sealed.last().unwrap().clone();
    let old_epoch = n.old_epoch;
    let (secret, ask, request) = n.bob_asks();
    let forged = forged_keyring(
        &n.bob_person,
        &ask,
        wrongs
            .iter()
            .map(|k| pb::EpochKey {
                epoch: old_epoch,
                key: k.to_vec(),
            })
            .collect(),
    );
    let forged = n
        .bob_group
        .open(&n.carol.seal(&n.carol_group, forged, None, 3).unwrap())
        .unwrap();
    n.bob
        .accept_keyring(&mut n.bob_group, &secret, &forged, &n.readers)
        .unwrap();
    n.owner_answers(&secret, &request);
    // Bob reads newest first: Carol's four planted texts, then the rest.
    for p in &sealed[..4] {
        n.bob_group.open_history(p, old_epoch, |_| true).unwrap();
    }
    assert_eq!(
        body(
            &n.bob_group
                .open_history(&n.before, old_epoch, |_| true)
                .unwrap()
        ),
        "before bob"
    );
    assert_eq!(
        body(
            &n.bob_group
                .open_history(&carol_then, old_epoch, |_| true)
                .unwrap()
        ),
        "carol then"
    );
    let right = confirmed(n.owner_group.epoch_keys())[&old_epoch];
    let held = held_keys(&n.bob_group, old_epoch);
    assert!(held.contains(&right), "right key not held: {held:?}");
    assert_eq!(
        held.iter().filter(|k| wrongs.contains(k)).count(),
        1,
        "one place for Carol's keys"
    );
    assert!(
        n.bob_group
            .holds_confirmed_key(n.bob_group.name(), old_epoch)
    );
    assert_eq!(n.keys_bob_serves(old_epoch), vec![right]);
    n.dave_asks_bob(10);
    assert_eq!(
        body(
            &n.dave_group
                .open_history(&n.before, old_epoch, |_| true)
                .unwrap()
        ),
        "before bob"
    );
}

#[test]
fn a_key_that_opens_another_members_text_takes_an_unconfirmed_place_in_a_full_epoch() {
    // Four members each have a key of their own held for epoch 5, as
    // keys only they vouch for; a fifth offers the right one.
    let members: Vec<PublicKey> = (0..5).map(|_| SigningKey::generate().public()).collect();
    let mut carried = Carried {
        channel_start: 0,
        group_start: 0,
        keys: BTreeMap::new(),
        candidates: BTreeMap::new(),
    };
    for (i, m) in members[..4].iter().enumerate() {
        carried.keep(HeldKey {
            epoch: 5,
            key: [i as u8; 32],
            vouched_by: vec![*m],
            unchecked: false,
        });
    }
    assert!(carried.offer(5, members[4], [9; 32]));
    // Its own text opening with it proves nothing: still a candidate.
    carried.opened_with(5, KeyUsed::Candidate(0), &members[4], true, true);
    assert_eq!(carried.keys[&5].len(), MAX_HELD);
    assert!(!carried.keys[&5].iter().any(|h| *h.key == [9; 32]));
    // Nor does another member's text whose body commits to no key.
    carried.opened_with(5, KeyUsed::Candidate(0), &members[0], true, false);
    assert!(!carried.keys[&5].iter().any(|h| *h.key == [9; 32]));
    // Another member's text opening with it confirms it, in a place an
    // unconfirmed key held.
    carried.opened_with(5, KeyUsed::Candidate(0), &members[0], true, true);
    let held = &carried.keys[&5];
    assert_eq!(held.len(), MAX_HELD);
    assert_eq!(*held[0].key, [9; 32]);
    assert!(held[0].is_confirmed());
}

#[test]
fn a_channel_moving_between_groups_keeps_each_key_as_vouched_for() {
    let wrong = [7; 32];
    let (mut n, sealed) = Newcomers::new(|carol, group| {
        let epoch = group.channel_epoch(group.name()).unwrap();
        vec![sealed_under(carol, group.name(), epoch, wrong, "planted")]
    });
    let old_epoch = n.old_epoch;
    let (secret, ask, request) = n.bob_asks();
    n.carol_answers(&secret, &ask, wrong);
    n.owner_answers(&secret, &request);
    n.bob_group
        .open_history(&sealed[0], old_epoch, |_| true)
        .unwrap();
    n.bob_group
        .open_history(&n.before, old_epoch, |_| true)
        .unwrap();
    let channel = n.bob_group.name();
    assert!(!n.bob_group.holds_confirmed_key(channel, old_epoch));
    // The channel moves: the group that carries it next takes its keys.
    let c = n.bob_group.carried().remove(0);
    let kept = n.bob_group.uncarry(channel).unwrap();
    n.bob_group
        .carry(channel, c.channel_start, c.group_start, kept);
    assert!(!n.bob_group.holds_confirmed_key(channel, old_epoch));
    let right = confirmed(n.owner_group.epoch_keys())[&old_epoch];
    let mut served = n.keys_bob_serves(old_epoch);
    served.sort();
    let mut both = vec![right, wrong];
    both.sort();
    assert_eq!(served, both);
    assert_eq!(
        body(
            &n.bob_group
                .open_history(&n.before, old_epoch, |_| true)
                .unwrap()
        ),
        "before bob"
    );
}

#[test]
fn a_request_asked_again_after_keys_fail_is_answered_by_another_reader_only() {
    let (mut n, _) = Newcomers::new(|_, _| Vec::new());
    let old_epoch = n.old_epoch;
    let (secret, ask, _) = n.bob_asks();
    n.carol_answers(&secret, &ask, [7; 32]);
    assert!(matches!(
        n.bob_group.open_history(&n.before, old_epoch, |_| true),
        Err(EncryptionError::BadMessage)
    ));
    let failed = n.bob_group.vouchers(n.bob_group.name(), old_epoch);
    assert_eq!(failed, BTreeSet::from([n.carol.identity()]));
    let failed: Vec<_> = failed.into_iter().collect();
    let (_, again) = n.bob.keyring_request_for(None, &[], &failed);
    let sealed = n.bob.seal(&n.bob_group, again, None, 4).unwrap();
    let head = n.readers.head.sequence;
    let at_carol = n.carol_group.open(&sealed).unwrap();
    assert!(matches!(
        n.carol
            .answer_keyring(&n.carol_group, &at_carol, &n.readers, head),
        Err(EncryptionError::NothingToShare)
    ));
    let at_owner = n.owner_group.open(&sealed).unwrap();
    assert!(
        n.owner
            .answer_keyring(&n.owner_group, &at_owner, &n.readers, head)
            .is_ok()
    );
    // Carol may claim it anyway; the owner, the one reader it doesn't
    // name, answers it all the same.
    assert!(n.owner.answers_claimed_request(&at_owner, &n.readers));
}

#[test]
fn a_key_kept_before_vouchers_were_recorded_needs_texts_of_two_members_to_be_confirmed() {
    let (carol, dave) = (
        SigningKey::generate().public(),
        SigningKey::generate().public(),
    );
    let mut carried = Carried {
        channel_start: 0,
        group_start: 0,
        keys: BTreeMap::new(),
        candidates: BTreeMap::new(),
    };
    carried.keep(HeldKey::unchecked(5, [7; 32]));
    let confirmed = |c: &Carried| c.keys[&5].iter().any(Held::is_confirmed);
    assert!(!confirmed(&carried));
    // Carol's text opens with it first: she vouches for it, as if her
    // keyring had offered it.
    carried.opened_with(5, KeyUsed::Held(0), &carol, true, true);
    assert!(!confirmed(&carried));
    carried.opened_with(5, KeyUsed::Held(0), &carol, true, true);
    assert!(!confirmed(&carried));
    assert_eq!(carried.held_keys()[0].vouched_by, vec![carol]);
    carried.opened_with(5, KeyUsed::Held(0), &dave, true, true);
    assert!(confirmed(&carried));
}

#[test]
fn key_packages_go_by_when_they_were_replaced_and_never_the_set_in_use() {
    const DAY: u64 = 24 * 60 * 60;
    let (now, month) = (1_000 * DAY, 970 * DAY);
    let kept = |started: &[u64], sets| oldest_kept(started.to_vec(), sets, month, now);
    // Away for 60 days, then a new set: what was sealed to the old one
    // meanwhile can still be opened.
    assert_eq!(kept(&[940 * DAY, now], 3), None);
    // Both replaced over a month ago, the older of them goes.
    assert_eq!(
        kept(&[900 * DAY, 940 * DAY, 960 * DAY, now], 3),
        Some(940 * DAY)
    );
    // The newest three and the one before them.
    let daily: Vec<u64> = (990..=1_000).map(|d| d * DAY).collect();
    assert_eq!(kept(&daily, 3), Some(997 * DAY));
    // Made while the clock ran a year ahead: they push out none made since.
    let ahead = [1_365 * DAY, 1_366 * DAY, 1_367 * DAY, 1_368 * DAY, now];
    assert_eq!(kept(&ahead, 3), None);
}

#[test]
fn one_person_counts_for_two_devices_however_many_they_list() {
    let key = |n: u8| SigningKey::from_seed(&[n; 32]).public();
    let mut readers = Readers {
        head: Head {
            sequence: 0,
            hash: [0; 32],
        },
        devices: (1..=12).map(|n| (key(n), key(100 + n))).collect(),
        history: Default::default(),
    };
    assert_eq!(readers.counted(), 12);
    readers.devices.extend((20..60).map(|n| (key(n), key(101))));
    assert_eq!(readers.counted(), 13);
}

/// As a server put back to a backup counts on from before: what was written
/// under each opens with that one alone. One that somebody else offered goes.
#[test]
fn an_epoch_begun_again_leaves_the_keys_this_device_had_of_it() {
    let device = Person::new().device();
    let head = Head {
        sequence: 1,
        hash: [0; 32],
    };
    let mut group = device.create_group(7, 0, head).unwrap();
    let (epoch, own) = group.key_now(7).unwrap();
    let (checked, doubted, offered) = ([1; 32], [2; 32], [3; 32]);
    group.adopt_channel_keys(
        7,
        vec![
            HeldKey::confirmed(epoch, checked),
            HeldKey::unchecked(epoch, doubted),
            HeldKey {
                vouched_by: vec![Person::new().id()],
                ..HeldKey::confirmed(epoch, offered)
            },
        ],
    );
    assert!(group.holds_key(7, epoch, &offered));
    // Also once a text opened with it, as this member's own does.
    let used = KeyUsed::Held(2);
    let writer = Person::new().id();
    let carried = group.channels.get_mut(&7).unwrap();
    assert_eq!(*carried.keys[&epoch][2].key, doubted);
    carried.opened_with(epoch, used, &writer, true, true);
    assert!(!carried.keys[&epoch][2].is_confirmed());
    assert_eq!(carried.held_keys()[2].vouched_by, [writer]);
    group.derive_channel_keys();
    assert_eq!(group.own_keys(7, epoch), [own, checked, doubted]);
    assert!(!group.holds_key(7, epoch, &offered));
}
