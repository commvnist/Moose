//! What is said of people where two logs part, as the person reads it.

use moose_core::community::Community;
use moose_core::keys::PublicKey;
use moose_proto::v1::community_entry::Change;

use super::Restoring;
use super::host::RestoringView;

/// One who is here and gave no name.
const UNNAMED: &str = "someone unnamed";

/// One who left and whom nothing here names.
pub(crate) const GONE: &str = "someone who isn't here any more";

/// `who`, as [`Restoring::who_in`] says it, at the head of a sentence. A name stays as
/// it is.
pub(crate) fn first(who: &str) -> String {
    if [UNNAMED, GONE].iter().any(|is| who.starts_with(is)) {
        who.replacen('s', "S", 1)
    } else {
        who.to_owned()
    }
}

impl Restoring {
    /// Whether `c` takes `change` by this member next, which it then holds. Where
    /// that takes their password or recovery key, they are asked for it as they
    /// start over.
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
        let taken = c.check_meant(&entry);
        taken.and_then(|()| c.foresee(&entry).map(|_| ())).is_ok()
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

    /// What `member` is called by the record `c` ([`crate::Engine::called`]).
    pub(crate) fn who_in(
        &self,
        view: &RestoringView<'_>,
        c: &Community,
        member: &PublicKey,
    ) -> String {
        if *member == view.identity() {
            return "You".to_owned();
        }
        match view.called_in(Some(c), member) {
            Some(name) => name,
            None if c.is_member(member) => UNNAMED.to_owned(),
            None => GONE.to_owned(),
        }
    }
}
