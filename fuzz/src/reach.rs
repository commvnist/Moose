//! What an input got to, noted only while a seed is judged: a target whose
//! seeds stop short of its reader would go on finding nothing.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt::Debug;

thread_local! {
    static SEEN: RefCell<Option<BTreeSet<String>>> = const { RefCell::new(None) };
}

pub fn reached(what: impl AsRef<str>) {
    SEEN.with_borrow_mut(|seen| {
        if let Some(seen) = seen {
            seen.insert(what.as_ref().to_owned());
        }
    });
}

/// Notes `what` if `result` is good, and gives it back.
pub fn read<T, E>(what: &str, result: Result<T, E>) -> Result<T, E> {
    if result.is_ok() {
        reached(what);
    }
    result
}

/// What `run` reaches.
pub fn watch(run: impl FnOnce()) -> BTreeSet<String> {
    SEEN.set(Some(BTreeSet::new()));
    run();
    SEEN.take().unwrap_or_default()
}

/// A variant's name, empty unless a seed is judged.
pub fn variant(value: &impl Debug) -> String {
    if SEEN.with_borrow(Option::is_none) {
        return String::new();
    }
    let all = format!("{value:?}");
    let end = all.find(|c: char| !c.is_alphanumeric());
    all[..end.unwrap_or(all.len())].to_owned()
}
