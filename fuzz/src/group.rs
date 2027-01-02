//! A small group: the devices of the first three people, seen from the first
//! two, and what the server hands them.

use std::collections::{BTreeMap, BTreeSet};

use moose_crypto::keys::PublicKey;
use moose_e2ee::encryption::{
    CarriedChannel, Commit, Device, EncryptionError, Group, Head, HeldKey, Readers, commit_frame,
    commit_head_hint, key_package_owner, key_package_ref, parse_group_id, trim_welcome,
};
use moose_proto::v1 as pb;

use crate::patch::patched;
use crate::people::people;
use crate::reach::reached;
use crate::records::Records;

/// The channel the group carries from its start.
pub const CHANNEL: u64 = 7;
/// One it carries from [`HISTORY_START`] on, with keys from before.
pub const OLDER: u64 = 8;
pub const HISTORY_START: u64 = 10;

pub type Store = Vec<(Vec<u8>, Vec<u8>)>;

pub struct Small {
    pub first: Device,
    pub second: Device,
    pub firsts: Group,
    pub seconds: Group,
    pub readers: Readers,
    /// The second's store and group, to go back to.
    kept: (Store, Vec<u8>, Vec<CarriedChannel>, Option<Head>),
}

fn device(n: usize) -> Device {
    let person = &people()[n];
    let key = moose_crypto::keys::SigningKey::from_seed(&person.device.to_seed());
    Device::new(key, person.public()).expect("a new device")
}

fn readers(sequence: u64, who: &[usize]) -> Readers {
    let people = who.iter().map(|&n| &people()[n]);
    Readers {
        head: Head {
            sequence,
            hash: [sequence as u8; 32],
        },
        devices: people
            .clone()
            .map(|p| (p.device.public(), p.public()))
            .collect(),
        history: people.map(|p| p.public()).collect::<BTreeSet<_>>(),
    }
}

/// The key of an epoch from before the group, by its number.
pub fn older_key(epoch: u64) -> [u8; 32] {
    [epoch as u8 + 100; 32]
}

impl Small {
    pub fn new() -> Self {
        let devices = [device(0), device(1), device(2)];
        let packages: BTreeMap<PublicKey, Vec<u8>> = devices
            .iter()
            .map(|d| (d.device_key(), d.key_package().expect("a key package")))
            .collect();
        let readers = readers(1, &[0, 1, 2]);
        let [first, second, _] = devices;
        let mut firsts = first
            .create_group(CHANNEL, 0, readers.head)
            .expect("a new group");
        let Commit { welcome, tree, .. } = first
            .reconcile(&mut firsts, &readers, &|d| packages.get(d).cloned(), false)
            .expect("the others can be added")
            .expect("there are others to add");
        firsts.merge_own_commit(&first).expect("its own commit");
        let (welcome, tree) = (welcome.expect("a welcome"), tree.expect("a tree"));
        let mut seconds = second
            .join(&welcome, &tree, |_| Ok(readers.clone()))
            .expect("the welcome is for it");
        let now = seconds.epoch();
        for group in [&mut firsts, &mut seconds] {
            group.carry(OLDER, HISTORY_START, now, vec![]);
        }
        let kept = (
            second.export_store(),
            seconds.group_id().to_vec(),
            seconds.carried(),
            seconds.head(),
        );
        Small {
            first,
            second,
            firsts,
            seconds,
            readers,
            kept,
        }
    }

    /// The second's group as it was at first.
    fn go_back(&mut self) {
        let (store, id, carried, head) = &self.kept;
        self.second = device(1);
        self.second.import_store(store.clone());
        self.seconds = self
            .second
            .load_group(id, carried.clone(), *head)
            .expect("the kept group loads");
    }

    /// Forgets every key of the older channel but those of `epochs`.
    pub fn reset_older(&mut self, epochs: &[u64]) {
        let keys = |&epoch: &u64| HeldKey::confirmed(epoch, older_key(epoch));
        let keys = epochs.iter().map(keys).collect();
        self.seconds.uncarry(OLDER);
        self.seconds
            .carry(OLDER, HISTORY_START, self.seconds.epoch(), keys);
    }

    fn still_opens(&self) {
        let good = self
            .first
            .seal(&self.firsts, text("hello"), None, 0)
            .expect("the first can send");
        self.seconds
            .open_live(&good, 1)
            .expect("the group opens the next good message");
    }
}

impl Default for Small {
    fn default() -> Self {
        Self::new()
    }
}

pub fn text(body: &str) -> pb::Content {
    pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            body: body.into(),
            ..Default::default()
        })),
    }
}

/// Whether every device in `group` is that of the account it names, by what
/// the log is said to name.
fn stand(group: &Group, said: &Readers) -> bool {
    let members = group.members().into_iter();
    { members }.all(|(identity, device)| said.devices.get(&device) == Some(&identity))
}

/// What a record changes; the rest of the tag picks the readers that the
/// log is said to name, and which of the two commits.
pub const COMMIT: u8 = 0;
pub const WELCOME: u8 = 1;
pub const TREE: u8 = 2;
pub const PACKAGE: u8 = 3;
/// Bytes of its own for every reader.
pub const RAW: u8 = 4;
pub const KINDS: u8 = 5;

struct Handed {
    small: Small,
    /// Adds the fourth person; removes the third.
    commits: [Commit; 2],
    package: Vec<u8>,
    joiner: Store,
}

impl Handed {
    fn new() -> Self {
        let mut small = Small::new();
        let joiner = device(3);
        let package = joiner.key_package().expect("a key package");
        let mut commit = |sequence, who: &[usize]| {
            let commit = small
                .first
                .reconcile(
                    &mut small.firsts,
                    &readers(sequence, who),
                    &|_| Some(package.clone()),
                    false,
                )
                .expect("the change can be committed")
                .expect("there is a change");
            small
                .firsts
                .discard_own_commit(&small.first)
                .expect("it isn't ordered yet");
            commit
        };
        let commits = [commit(2, &[0, 1, 2, 3]), commit(3, &[0, 1])];
        Handed {
            commits,
            package,
            joiner: joiner.export_store(),
            small,
        }
    }

    fn take(&mut self, tag: u8, bytes: &[u8]) {
        let choice = tag / KINDS;
        let said = match choice / 2 % 4 {
            0 => readers(2, &[0, 1, 2, 3]),
            1 => readers(3, &[0, 1]),
            2 => readers(2, &[0, 1, 3]),
            _ => readers(2, &[1, 2]),
        };
        let commit = &self.commits[usize::from(choice % 2)];
        let [added, _] = &self.commits;
        let welcome = added.welcome.as_deref().expect("it adds a device");
        let tree = added.tree.as_deref().expect("it adds a device");
        match tag % KINDS {
            COMMIT => self.commit(&patched(&commit.commit, bytes), said),
            WELCOME => self.join(&patched(welcome, bytes), tree, said),
            TREE => self.join(welcome, &patched(tree, bytes), said),
            PACKAGE => self.package(&patched(&self.package, bytes)),
            _ => {
                let _ = parse_group_id(bytes);
                self.join(bytes, tree, said.clone());
                self.join(welcome, bytes, said.clone());
                self.commit(bytes, said);
                self.package(bytes);
            }
        }
    }

    fn commit(&mut self, commit: &[u8], said: Readers) {
        let _ = (commit_frame(commit), commit_head_hint(commit));
        let small = &mut self.small;
        let taken = small
            .second
            .process_commit(&mut small.seconds, commit, |_| Ok(said.clone()));
        if taken.is_ok() {
            assert!(stand(&small.seconds, &said), "a stranger's leaf was taken");
            reached("commit");
        } else {
            small.still_opens();
        }
        // Reading one uses up the secret it was sealed with, taken or not.
        if commit_frame(commit).is_some() {
            small.go_back();
        }
    }

    fn join(&self, welcome: &[u8], tree: &[u8], said: Readers) {
        if let Some(own) = key_package_ref(&self.package)
            && let Some(trimmed) = trim_welcome(welcome, &[own])
        {
            assert!(trimmed.len() <= welcome.len(), "a trimmed welcome grew");
        }
        let joiner = device(3);
        joiner.import_store(self.joiner.clone());
        let hint = commit_head_hint(&self.commits[0].commit);
        let joined: Result<Group, EncryptionError> =
            joiner.join_at(welcome, tree, hint, |_| Ok(said.clone()));
        if let Ok(group) = joined {
            assert!(group.is_active());
            assert!(stand(&group, &said), "joined a stranger's leaf");
            reached("joined");
            joiner
                .seal(&group, text("hello"), None, 0)
                .expect("who joined can send");
        }
    }

    fn package(&mut self, package: &[u8]) {
        let _ = key_package_ref(package);
        let owner = key_package_owner(package);
        let said = readers(2, &[0, 1, 2, 3]);
        let small = &mut self.small;
        let added =
            small
                .first
                .reconcile(&mut small.firsts, &said, &|_| Some(package.to_vec()), false);
        if added.is_ok_and(|commit| commit.is_some_and(|c| c.welcome.is_some())) {
            let owner = owner.expect("whose it is can be read");
            assert_eq!(said.devices.get(&owner.1), Some(&owner.0), "a stranger's");
            reached("added");
        }
        let _ = small.firsts.discard_own_commit(&small.first);
        small.still_opens();
    }
}

/// Commits, welcomes, trees and key packages, changed on the way.
pub fn handed(data: &[u8]) {
    thread_local! {
        static HANDED: std::cell::RefCell<Handed> = std::cell::RefCell::new(Handed::new());
    }
    HANDED.with_borrow_mut(|handed| {
        for (tag, bytes) in Records(data).take(4) {
            handed.take(tag, bytes);
        }
    });
}
