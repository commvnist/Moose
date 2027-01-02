//! What is said of people where two logs part, as the person reads it.

use moose_core::community::Community;
use moose_core::keys::PublicKey;
use moose_core::names::{OTHER_PLACEHOLDER, PLACEHOLDER};
use moose_proto::v1::community_entry::Change;

use super::Restoring;
use super::host::RestoringView;

/// What stands for the name of somebody who has none here.
const SOMEONE: &str = "someone";

/// One who left and whom nothing here names.
pub(crate) const GONE: &str = "someone who isn't here any more";

/// `who`, as [`Restoring::who_in`] says it, at the head of a sentence. A name stays as
/// it is.
pub(crate) fn first(who: &str) -> String {
    match who.strip_prefix(SOMEONE) {
        Some(rest)
            if [" unnamed (", " (", " who isn't here"]
                .iter()
                .any(|is| rest.starts_with(is)) =>
        {
            format!("Someone{rest}")
        }
        _ => who.to_owned(),
    }
}

impl Restoring {
    /// Whether `c` takes `change` by this member next, which it then holds.
    pub(crate) fn takes(
        &self,
        view: &RestoringView<'_>,
        c: &mut Community,
        change: &Change,
    ) -> bool {
        view.keys().list_in(c, view.next_time(c));
        let entry = moose_core::community::sign_entry(
            view.keys().signer(),
            c.head_sequence + 1,
            Some(c.head_hash),
            view.next_time(c),
            change.clone(),
        );
        let taken = c.check_new(&entry);
        taken.and_then(|()| c.apply(&entry).map(|_| ())).is_ok()
    }

    /// [`Restoring::who_in`] the record shown now.
    #[cfg(test)]
    pub(crate) fn who(&self, view: &RestoringView<'_>, member: &PublicKey) -> String {
        match view.shown_community() {
            Some(c) => self.who_in(view, &c, member),
            None if *member == view.identity() => "You".to_owned(),
            None => GONE.to_owned(),
        }
    }

    /// What people call `member` in the record `shown`, its names opened, with
    /// the word that says so where it isn't certain who they are: a nickname, or
    /// else what they are called ([`crate::Engine::called`]).
    pub(crate) fn who_in(
        &self,
        view: &RestoringView<'_>,
        shown: &Community,
        member: &PublicKey,
    ) -> String {
        if *member == view.identity() {
            return "You".to_owned();
        }
        let here = shown.members.get(member);
        let nickname = here.map(|m| m.nickname.as_str());
        let nickname = nickname.filter(|n| !matches!(*n, "" | PLACEHOLDER | OTHER_PLACEHOLDER));
        let called = view.called_in(Some(shown), member);
        let name = nickname.map(str::to_owned).or(called.name);
        let address = moose_core::member::address(member);
        let mark = address.name().get(2..8).unwrap_or_default();
        match (name, called.unsure.map(crate::Unsure::words)) {
            (Some(name), None) => name,
            (Some(name), Some(word)) => format!("{name} ({word})"),
            (None, Some(word)) => format!("{SOMEONE} ({mark}, {word})"),
            (None, None) if here.is_some() => format!("{SOMEONE} unnamed ({mark})"),
            (None, None) => GONE.to_owned(),
        }
    }
}
