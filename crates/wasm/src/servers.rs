//! The list of servers an account has joined, as the vault item `servers`
//! holds it and as every device keeps it: `[{server, addedAt, removedAt?}]`,
//! times in milliseconds. A server is in the list while its latest adding
//! is later than its latest removal; a removal is kept as a tombstone, so a
//! device that comes back from offline learns of it instead of adding the
//! server back.

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// One server's latest adding and removal (0: never).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Times {
    added: u64,
    removed: u64,
}

fn times_of(list: &Value, into: &mut BTreeMap<String, Times>) {
    for entry in list.as_array().into_iter().flatten() {
        let Some(server) = entry.get("server").and_then(Value::as_str) else {
            continue;
        };
        let at = |field| entry.get(field).and_then(Value::as_u64).unwrap_or(0);
        let times = into.entry(server.to_owned()).or_default();
        times.added = times.added.max(at("addedAt"));
        times.removed = times.removed.max(at("removedAt"));
    }
}

/// Both lists in one: each server with the later adding and the later
/// removal either list holds. Entries that aren't `{server: string, ...}`
/// are dropped. The result is ordered by when each server was added, so
/// it reads the same whichever list came first.
pub fn merge(a: &Value, b: &Value) -> Value {
    let mut all = BTreeMap::new();
    times_of(a, &mut all);
    times_of(b, &mut all);
    let mut entries: Vec<(String, Times)> = all.into_iter().collect();
    entries.sort_by(|(s1, t1), (s2, t2)| t1.added.cmp(&t2.added).then_with(|| s1.cmp(s2)));
    Value::Array(
        entries
            .into_iter()
            .map(|(server, t)| {
                let mut entry = json!({ "server": server, "addedAt": t.added });
                if t.removed > 0 {
                    entry["removedAt"] = json!(t.removed);
                }
                entry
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
}
