//! What two sources say of who has one address, compared.
//!
//! A document proves only that whoever holds its key claims its address, so
//! two that name different keys, or different recovery keys for one key, are
//! a contradiction unless the person's own recovery key signed the way from
//! one to the other. What counts as theirs is only what this account holds
//! already (`held`): a document made to deceive vouches for itself at will.

use moose_proto::v1::Signed;

use super::{Document, IdentityError, Recovery, RecoveryChange, decode, verify_rotation};
use crate::member::Profile;
use moose_crypto::keys::{PublicKey, Purpose};

/// How many key changes in a row are followed.
const MOST_ROTATIONS: usize = 8;

/// A key someone is known by, the recovery key named with it, and the
/// changes of recovery key that document carried, as signed.
#[derive(Clone, Debug)]
pub struct Held {
    pub key: PublicKey,
    pub recovery: PublicKey,
    pub changes: Vec<Signed>,
}

impl From<&Profile> for Held {
    fn from(behind: &Profile) -> Self {
        Self {
            key: behind.identity_key,
            recovery: behind.recovery.sign_key,
            // The home's document has them.
            changes: Vec::new(),
        }
    }
}

impl From<&Document> for Held {
    fn from(document: &Document) -> Self {
        Self {
            key: document.identity_key,
            recovery: document.recovery.sign_key,
            changes: document.recovery_changes.clone(),
        }
    }
}

/// What a comparison gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Compared {
    /// One person, who has the key `held` names, or had the one `seen` does
    /// before it.
    Same,
    /// `seen` has the newer key, to which the person's recovery key moved
    /// `held`.
    Moved,
    /// The statements that moved these keys, if there are any, would tell.
    Unsettled(Vec<PublicKey>),
    /// Somebody else, as far as anyone can prove.
    Differs,
}

/// Compares `held`, which this account goes by, with what is `seen`.
/// `statements` are the rotation statements read so far, and `none` the keys
/// for which their homes have none.
pub fn compare(held: &Held, seen: &Held, statements: &[Signed], none: &[PublicKey]) -> Compared {
    let mut wanted = Vec::new();
    // What is seen may be newer: each step from `held` on is signed by the
    // recovery key reached until there, wherever it was read.
    let both: Vec<&Signed> = held.changes.iter().chain(&seen.changes).collect();
    match walk(held, seen, &both, statements) {
        Walk::There if held.key == seen.key => return Compared::Same,
        Walk::There => return Compared::Moved,
        Walk::At(key) => wanted.push(key),
        Walk::Elsewhere => {}
    }
    // Or older. Whoever made it chose the recovery key it starts from, and
    // may have that sign anything, so which key replaced which is taken from
    // what `held` carries alone.
    let own: Vec<&Signed> = held.changes.iter().collect();
    if leads(seen.recovery, held.recovery, &own) {
        match walk(seen, held, &own, statements) {
            Walk::There => return Compared::Same,
            Walk::At(key) => wanted.push(key),
            Walk::Elsewhere => {}
        }
    }
    wanted.retain(|key| !none.contains(key));
    if wanted.is_empty() {
        Compared::Differs
    } else {
        Compared::Unsettled(wanted)
    }
}

enum Walk {
    There,
    /// No statement moves this key on.
    At(PublicKey),
    Elsewhere,
}

/// Follows, from the key and recovery key of `from`, what the recovery key
/// in use at each step signed, to those of `to`.
fn walk(from: &Held, to: &Held, changes: &[&Signed], statements: &[Signed]) -> Walk {
    let (mut key, mut recovery) = (from.key, from.recovery);
    let mut rotations = 0;
    // Each change replaces the key that signed it, and none comes back.
    let mut replaced = Vec::new();
    loop {
        if key == to.key && recovery == to.recovery {
            return Walk::There;
        }
        let next = changes
            .iter()
            .filter_map(|change| replaced_by(change, &recovery, &key))
            .find(|next| *next != recovery && !replaced.contains(next));
        if let Some(next) = next {
            replaced.push(recovery);
            recovery = next;
            continue;
        }
        if key == to.key || rotations == MOST_ROTATIONS {
            return Walk::Elsewhere;
        }
        let signer = Recovery {
            sign_key: recovery,
            seal_key: [0; 32],
        };
        let moved = statements
            .iter()
            .filter_map(|s| verify_rotation(&signer, s).ok())
            .find(|r| r.old_identity_key == key);
        match moved {
            Some(rotation) => key = rotation.new_identity_key,
            None => return Walk::At(key),
        }
        rotations += 1;
    }
}

/// Whether `changes` lead from `recovery` to `own`.
fn leads(mut recovery: PublicKey, own: PublicKey, changes: &[&Signed]) -> bool {
    for _ in 0..=changes.len() {
        if recovery == own {
            return true;
        }
        let mut next = changes.iter().filter_map(|c| change_by(c, &recovery));
        match next.next() {
            Some((_, to)) => recovery = to,
            None => return false,
        }
    }
    false
}

/// The recovery key that `recovery` named in its place for `key`.
fn replaced_by(change: &Signed, recovery: &PublicKey, key: &PublicKey) -> Option<PublicKey> {
    change_by(change, recovery)
        .filter(|(of, _)| of == key)
        .map(|(_, to)| to)
}

/// The identity key a change signed by `recovery` is of, and the recovery key
/// it names.
fn change_by(change: &Signed, recovery: &PublicKey) -> Option<(PublicKey, PublicKey)> {
    let read = || -> Result<_, IdentityError> {
        let body = recovery.verify(Purpose::RecoveryChange, change)?;
        let change: RecoveryChange = decode(body)?;
        let to = Recovery::parse(change.new_recovery.as_ref())?;
        Ok((PublicKey::from_bytes(&change.identity_key)?, to.sign_key))
    };
    read().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::Address;
    use crate::identity::{
        DocumentContent, RecoveryKey, change_recovery, issue_device_certificate, rotate_identity,
        sign_document, sign_recovery_change, sign_rotation, verify_document,
    };
    use moose_crypto::keys::SigningKey;

    /// Someone's keys as they change, and every statement they made.
    struct Person {
        identity: SigningKey,
        recovery: RecoveryKey,
        document: Signed,
        statements: Vec<Signed>,
    }

    fn claiming(identity: &SigningKey, recovery: &RecoveryKey) -> Signed {
        sign_document(
            identity,
            &DocumentContent {
                recovery: recovery.public(),
                address: Address::parse("ada@chat.example").unwrap(),
                display_name: "Ada".into(),
                devices: vec![],
                revoked: vec![],
                version: 1,
            },
        )
    }

    impl Person {
        fn new() -> Self {
            let (identity, recovery) = (SigningKey::generate(), RecoveryKey::generate());
            let document = claiming(&identity, &recovery);
            let statements = Vec::new();
            Self {
                identity,
                recovery,
                document,
                statements,
            }
        }

        fn held(&self) -> Held {
            Held::from(&verify_document(&self.document).unwrap())
        }

        fn change_keys(&mut self) {
            let new = SigningKey::generate();
            let device = SigningKey::generate().public();
            let certificate = issue_device_certificate(&new, device, "Laptop", 1);
            let (statement, next) =
                rotate_identity(&self.recovery, &self.document, &new, &certificate, 1).unwrap();
            (self.identity, self.document) = (new, next);
            self.statements.push(statement);
        }

        fn change_recovery(&mut self) {
            let new = RecoveryKey::generate();
            self.document =
                change_recovery(&self.identity, &self.document, &self.recovery, &new, 1).unwrap();
            self.recovery = new;
        }
    }

    fn holding(identity: &SigningKey, recovery: &RecoveryKey) -> Held {
        Held::from(&verify_document(&claiming(identity, recovery)).unwrap())
    }

    #[test]
    fn what_someone_changed_themselves_is_the_same_person_at_every_step_and_either_way() {
        // Every order of up to three changes, each from every state before.
        for order in 0..8 {
            let mut ada = Person::new();
            let mut states = vec![ada.held()];
            for step in 0..3 {
                if order & (1 << step) == 0 {
                    ada.change_keys();
                } else {
                    ada.change_recovery();
                }
                states.push(ada.held());
            }
            for (i, older) in states.iter().enumerate() {
                for newer in &states[i..] {
                    let moved = compare(older, newer, &ada.statements, &[]);
                    let expected = if older.key == newer.key {
                        Compared::Same
                    } else {
                        Compared::Moved
                    };
                    assert_eq!(moved, expected, "{order:b}");
                    assert_eq!(
                        compare(newer, older, &ada.statements, &[]),
                        Compared::Same,
                        "{order:b}, held newer"
                    );
                }
            }
        }
    }

    #[test]
    fn each_key_change_in_a_row_is_asked_for_by_its_own_key() {
        let mut ada = Person::new();
        let first = ada.held();
        ada.change_keys();
        let second = ada.held();
        ada.change_recovery();
        ada.change_keys();
        let last = ada.held();
        let asked =
            |statements: &[Signed], none: &[PublicKey]| compare(&first, &last, statements, none);
        assert_eq!(asked(&[], &[]), Compared::Unsettled(vec![first.key]));
        assert_eq!(
            asked(&ada.statements[..1], &[]),
            Compared::Unsettled(vec![second.key])
        );
        assert_eq!(asked(&ada.statements, &[]), Compared::Moved);
        // A home that has none for one of them leaves it open for good.
        assert_eq!(asked(&[], &[first.key]), Compared::Differs);
        assert_eq!(
            asked(&ada.statements[..1], &[second.key]),
            Compared::Differs
        );
        // Asked for from the older one also where the newer is held.
        assert_eq!(
            compare(&second, &first, &[], &[]),
            Compared::Unsettled(vec![second.key, first.key])
        );
    }

    #[test]
    fn a_key_made_up_for_someone_differs_whatever_it_signs_for_itself() {
        let ada = Person::new();
        let (key, recovery) = (SigningKey::generate(), RecoveryKey::generate());
        let theirs = holding(&key, &recovery);
        let one = ada.identity.public();
        let statements = [
            sign_rotation(&recovery, one, key.public(), 1),
            sign_rotation(&recovery, key.public(), one, 1),
        ];
        let mut carrying = theirs.clone();
        for of in [one, key.public()] {
            let to = ada.recovery.public();
            (carrying.changes).push(sign_recovery_change(&recovery, of, to, 1));
        }
        for seen in [&theirs, &carrying] {
            let none = [one, key.public()];
            assert_eq!(
                compare(&ada.held(), seen, &statements, &none),
                Compared::Differs
            );
            assert_eq!(
                compare(seen, &ada.held(), &statements, &none),
                Compared::Differs
            );
        }
    }

    #[test]
    fn a_stolen_key_that_was_replaced_leads_nowhere() {
        let mut ada = Person::new();
        let stolen = SigningKey::from_seed(&ada.identity.to_seed());
        ada.change_keys();
        ada.change_recovery();
        // Its thief names a recovery key of their own, and says it became
        // Ada's.
        let recovery = RecoveryKey::generate();
        let mut theirs = holding(&stolen, &recovery);
        let now = ada.identity.public();
        for of in [stolen.public(), now] {
            let to = ada.recovery.public();
            (theirs.changes).push(sign_recovery_change(&recovery, of, to, 1));
        }
        let mut statements = ada.statements.clone();
        statements.insert(0, sign_rotation(&recovery, stolen.public(), now, 1));
        let none = [stolen.public(), now];
        assert_eq!(
            compare(&ada.held(), &theirs, &statements, &none),
            Compared::Differs
        );
        // And moves it to a key of their own, in a log or a home of theirs.
        let own = SigningKey::generate();
        let moved = [sign_rotation(&recovery, stolen.public(), own.public(), 1)];
        let mut first = Person::new();
        first.identity = SigningKey::from_seed(&stolen.to_seed());
        first.document = claiming(&stolen, &first.recovery);
        assert_eq!(
            compare(&first.held(), &holding(&own, &recovery), &moved, &none),
            Compared::Differs
        );
    }

    #[test]
    fn one_key_with_two_recovery_keys_that_no_change_links_differs() {
        let ada = Person::new();
        let theirs = holding(&ada.identity, &RecoveryKey::generate());
        assert_eq!(compare(&ada.held(), &theirs, &[], &[]), Compared::Differs);
        assert_eq!(compare(&theirs, &ada.held(), &[], &[]), Compared::Differs);
    }

    #[test]
    fn a_long_row_of_key_changes_ends() {
        let mut ada = Person::new();
        let first = ada.held();
        for _ in 0..=MOST_ROTATIONS {
            ada.change_keys();
        }
        let none = [ada.identity.public()];
        assert_eq!(
            compare(&first, &ada.held(), &ada.statements, &none),
            Compared::Differs
        );
        // Two that move a key back and forth don't turn for good.
        let (one, two) = (SigningKey::generate(), SigningKey::generate());
        let recovery = RecoveryKey::generate();
        let round = [
            sign_rotation(&recovery, one.public(), two.public(), 1),
            sign_rotation(&recovery, two.public(), one.public(), 1),
        ];
        let held = holding(&one, &recovery);
        assert_eq!(
            compare(&held, &Person::new().held(), &round, &[]),
            Compared::Differs
        );
    }
}
