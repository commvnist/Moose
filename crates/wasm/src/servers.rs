//! The list of servers an account has joined, as the vault item `servers`
//! holds it and as every device keeps it: `[{server, addedAt, removedAt?}]`,
//! times in milliseconds. A server is in the list while its latest adding
//! is later than its latest removal; a removal is kept as a tombstone, so a
//! device that comes back from offline learns of it instead of adding the
//! server back. Other fields an entry carries (a later version's) are kept
//! from the latest entry that has any, so a device that doesn't know them
//! never drops them.
//!
//! The same rules keep the account's other lists, each keyed on its own
//! field: friends (`identity`) and conversations (`conversation`).

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

/// One server's latest adding and removal (0: never), and the other
/// fields of the latest entry that has any, changed at `extra_at`.
#[derive(Clone, Debug, Default, PartialEq)]
struct Times {
    added: u64,
    removed: u64,
    extra: Map<String, Value>,
    extra_at: u64,
}

impl Times {
    fn latest(&self) -> u64 {
        self.added.max(self.removed)
    }
}

fn times_of(list: &Value, key: &str, into: &mut BTreeMap<String, Times>) {
    for entry in list.as_array().into_iter().flatten() {
        let Some(server) = entry.get(key).and_then(Value::as_str) else {
            continue;
        };
        let at = |field| entry.get(field).and_then(Value::as_u64).unwrap_or(0);
        let (added, removed) = (at("addedAt"), at("removedAt"));
        let times = into.entry(server.to_owned()).or_default();
        let mut extra = entry.as_object().cloned().unwrap_or_default();
        for known in [key, "addedAt", "removedAt"] {
            extra.remove(known);
        }
        if !extra.is_empty() && added.max(removed) >= times.extra_at {
            times.extra = extra;
            times.extra_at = added.max(removed);
        }
        times.added = times.added.max(added);
        times.removed = times.removed.max(removed);
    }
}

/// `list` with `server` added (`present`) or removed at `now`, stamped
/// past the server's last change so the newest choice wins even when this
/// clock reads earlier than the device that made the last one. An adding
/// may name the community's `root` (its founding entry's hash).
pub fn mark(list: &Value, server: &str, present: bool, now: u64, root: Option<&str>) -> Value {
    let mut extra = Map::new();
    if let Some(root) = root {
        extra.insert("root".into(), json!(root));
    }
    mark_by(list, "server", server, present, now, extra)
}

/// `list`, keyed on `key`, with entry `id` added (`present`, carrying the
/// fields in `extra`) or removed at `now`, as [`mark`] does for servers.
pub fn mark_by(
    list: &Value,
    key: &str,
    id: &str,
    present: bool,
    now: u64,
    extra: Map<String, Value>,
) -> Value {
    let mut all = BTreeMap::new();
    times_of(list, key, &mut all);
    let times = all.get(id).cloned().unwrap_or_default();
    let at = now.max(times.latest() + 1);
    let field = if present { "addedAt" } else { "removedAt" };
    let mut entry = if present { extra } else { Map::new() };
    for known in [key, "addedAt", "removedAt"] {
        entry.remove(known);
    }
    entry.insert(key.into(), json!(id));
    entry.insert(field.into(), json!(at));
    merge_by(list, &json!([entry]), key)
}

/// Both lists in one: each server with the later adding and the later
/// removal either list holds. Entries that aren't `{server: string, ...}`
/// are dropped. The result is ordered by when each server was added, so
/// it reads the same whichever list came first.
pub fn merge(a: &Value, b: &Value) -> Value {
    merge_by(a, b, "server")
}

/// Both lists, keyed on `key`, in one, as [`merge`] does for servers.
pub fn merge_by(a: &Value, b: &Value, key: &str) -> Value {
    let mut all = BTreeMap::new();
    times_of(a, key, &mut all);
    times_of(b, key, &mut all);
    let mut entries: Vec<(String, Times)> = all.into_iter().collect();
    entries.sort_by(|(s1, t1), (s2, t2)| t1.added.cmp(&t2.added).then_with(|| s1.cmp(s2)));
    Value::Array(
        entries
            .into_iter()
            .map(|(server, t)| {
                let mut entry = t.extra;
                entry.insert(key.into(), json!(server));
                entry.insert("addedAt".into(), json!(t.added));
                if t.removed > 0 {
                    entry.insert("removedAt".into(), json!(t.removed));
                }
                Value::Object(entry)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn present(list: &Value) -> Vec<&str> {
        list.as_array()
            .unwrap()
            .iter()
            .filter(|e| {
                e["addedAt"].as_u64() > e.get("removedAt").and_then(Value::as_u64).or(Some(0))
            })
            .map(|e| e["server"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn servers_added_on_two_devices_are_all_kept_in_the_order_added() {
        let laptop = json!([{ "server": "a.example", "addedAt": 1 }, { "server": "c.example", "addedAt": 10 }]);
        let phone = json!([{ "server": "a.example", "addedAt": 1 }, { "server": "b.example", "addedAt": 20 }]);
        let merged = merge(&laptop, &phone);
        assert_eq!(present(&merged), ["a.example", "c.example", "b.example"]);
        assert_eq!(merged, merge(&phone, &laptop));
    }

    #[test]
    fn a_server_left_on_one_device_is_gone_from_one_that_was_offline() {
        let offline_laptop = json!([{ "server": "a.example", "addedAt": 1 }, { "server": "b.example", "addedAt": 20 }]);
        let phone = json!([
            { "server": "a.example", "addedAt": 1 },
            { "server": "b.example", "addedAt": 20, "removedAt": 40 },
        ]);
        for merged in [
            merge(&offline_laptop, &phone),
            merge(&phone, &offline_laptop),
        ] {
            assert_eq!(present(&merged), ["a.example"]);
            // The removal stays, so a third device that still lists the
            // server loses it too.
            assert_eq!(present(&merge(&merged, &offline_laptop)), ["a.example"]);
        }
    }

    #[test]
    fn joining_again_after_leaving_brings_a_server_back_everywhere() {
        let left = json!([{ "server": "b.example", "addedAt": 20, "removedAt": 40 }]);
        let rejoined = json!([{ "server": "b.example", "addedAt": 50 }]);
        let merged = merge(&left, &rejoined);
        assert_eq!(present(&merged), ["b.example"]);
        assert_eq!(
            merged,
            json!([{ "server": "b.example", "addedAt": 50, "removedAt": 40 }])
        );
        assert_eq!(merged, merge(&rejoined, &left));
    }

    #[test]
    fn entries_that_are_not_servers_are_dropped() {
        let damaged = json!([{ "addedAt": 5 }, "b.example", { "server": 7 }, { "server": "a.example", "addedAt": 1 }]);
        assert_eq!(
            merge(&damaged, &json!(null)),
            json!([{ "server": "a.example", "addedAt": 1 }])
        );
    }

    /// What an app from 0.10 on puts in each list it saves.
    #[test]
    fn an_element_without_the_lists_key_is_dropped_and_changes_nothing() {
        let counted = json!([
            { "server": "a.example", "addedAt": 1 },
            { "vault": { "n": 12 } },
        ]);
        let plain = json!([{ "server": "a.example", "addedAt": 1 }]);
        assert_eq!(merge(&counted, &json!([])), plain);
        assert_eq!(merge(&plain, &counted), plain);
        let friend = json!([{ "identity": "aa", "addedAt": 3 }, { "vault": { "n": 2 } }]);
        let merged = merge_by(&friend, &friend, "identity");
        assert_eq!(merged, json!([{ "identity": "aa", "addedAt": 3 }]));
    }

    #[test]
    fn a_choice_made_on_a_clock_behind_the_last_one_still_wins() {
        let left = json!([{ "server": "b.example", "addedAt": 20, "removedAt": 40 }]);
        let rejoined = mark(&left, "b.example", true, 30, None);
        assert_eq!(present(&rejoined), ["b.example"]);
        let left_again = mark(&rejoined, "b.example", false, 10, Some("ignored"));
        assert_eq!(present(&left_again), Vec::<&str>::new());
        let first = mark(&json!([]), "c.example", true, 5, Some("cc"));
        assert_eq!(
            first,
            json!([{ "server": "c.example", "addedAt": 5, "root": "cc" }])
        );
    }

    #[test]
    fn fields_a_later_version_adds_are_kept_from_the_latest_entry_with_them() {
        let old = json!([{ "server": "b.example", "addedAt": 20, "root": "aa" }]);
        let newer = json!([{ "server": "b.example", "addedAt": 50, "root": "bb" }]);
        let plain = json!([{ "server": "b.example", "addedAt": 60 }]);
        for merged in [merge(&old, &newer), merge(&newer, &old)] {
            assert_eq!(
                merged,
                json!([{ "server": "b.example", "addedAt": 50, "root": "bb" }])
            );
        }
        assert_eq!(merge(&plain, &newer)[0]["root"], "bb");
    }

    #[test]
    fn a_friend_list_keeps_the_latest_conversation_and_removals_by_identity() {
        let laptop = mark_by(&json!([]), "identity", "aa", true, 10, Map::new());
        let dm = json!({ "dm": { "host": "c.example", "space": 7 }, "addedAt": 1 });
        let phone = mark_by(
            &laptop,
            "identity",
            "aa",
            true,
            20,
            dm.as_object().unwrap().clone(),
        );
        assert_eq!(
            phone,
            json!([{ "identity": "aa", "addedAt": 20, "dm": { "host": "c.example", "space": 7 } }])
        );
        let removed = mark_by(
            &phone,
            "identity",
            "aa",
            false,
            5,
            dm.as_object().unwrap().clone(),
        );
        let merged = merge_by(&laptop, &removed, "identity");
        assert_eq!(merged[0]["removedAt"], 21);
        assert_eq!(merged[0]["dm"]["space"], 7);
        assert!(
            merge_by(
                &merged,
                &json!([{ "server": "x", "addedAt": 99 }]),
                "identity"
            )
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["identity"] == "aa")
        );
    }
}
