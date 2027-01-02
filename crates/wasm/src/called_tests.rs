//! Everybody, in each way they can be known, at every place that gives the page
//! a name.

use moose_core::community::{Community, invite_code_hash, sign_entry};
use moose_proto::v1::Signed;
use moose_proto::v1::community_entry::Change;

use super::*;
use crate::account::tests::Somebody;

const NOW: u64 = 1_800_000_000;

struct Log {
    owner: Somebody,
    entries: Vec<Signed>,
}

impl Log {
    fn founded() -> Self {
        let owner = Somebody::new("olga", "Olga");
        let found = Change::Found(pb::Found {
            name: "Friends".into(),
            steps: owner.steps(),
            ..Default::default()
        });
        let entries = vec![sign_entry(owner.signer(), 0, None, NOW, found)];
        Self { owner, entries }
    }

    fn write(&mut self, by: &Somebody, change: Change) {
        let entry = self.signed(by, change);
        self.entries.push(entry);
        Community::replay(&self.entries).unwrap();
    }

    fn signed(&self, by: &Somebody, change: Change) -> Signed {
        let head = self.entries.last().map(moose_core::community::entry_hash);
        let next = self.entries.len() as u64;
        sign_entry(by.signer(), next, head, NOW, change)
    }

    fn by_owner(&mut self, change: Change) {
        let entry = self.signed(&self.owner, change);
        self.entries.push(entry);
        Community::replay(&self.entries).unwrap();
    }
}

/// What the page is given by an app that holds `log`.
fn session(log: &Log) -> Session {
    let session = Session::new(&Somebody::new("me", "Me").keys(), "chat.example", "{}");
    let saved = session.ok().unwrap().engine.snapshot();
    let mut state = pb::ClientState::decode(saved.as_slice()).unwrap();
    state.log = log.entries.clone();
    Session::restore(&state.encode_to_vec(), "chat.example")
        .ok()
        .unwrap()
}

fn read(json: &str) -> Value {
    serde_json::from_str(json).unwrap()
}

#[test]
fn everybody_is_called_the_same_at_every_place_that_names_them() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Is {
        Here,
        Left,
        Banned,
    }
    for is in [Is::Here, Is::Left, Is::Banned] {
        for name in ["Alice", ""] {
            let what = format!("{is:?}, called {name:?}");
            let (mut log, key) = (Log::founded(), Somebody::new("al", name));
            let code = key.key().to_vec();
            log.by_owner(Change::CreateInvite(pb::CreateInvite {
                code_hash: invite_code_hash(&code).to_vec(),
                ..Default::default()
            }));
            let join = Change::Join(pb::Join {
                invite_code: code,
                steps: key.steps(),
                ..Default::default()
            });
            log.write(&key, join);
            match is {
                Is::Here => {}
                Is::Left => log.write(&key, Change::Leave(pb::Leave {})),
                Is::Banned => log.by_owner(Change::Ban(pb::Ban {
                    member: key.key().to_vec(),
                    ..Default::default()
                })),
            }
            let session = session(&log);
            let id = hex(&key.key());
            let known = (!name.is_empty()).then_some(name);
            let shown = known.unwrap_or(UNNAMED);
            assert_eq!(session.name_of(&id).as_deref(), known, "{what}");

            let view = read(&session.view(NOW as f64 * 1000.0));
            let of = |list: &str| {
                let all = view["community"][list].as_array().unwrap();
                all.iter().find(|m| m["id"] == json!(id)).cloned()
            };
            let member = of("members");
            assert_eq!(member.is_some(), is == Is::Here, "{what}");
            if let Some(m) = member {
                assert_eq!(m["name"], json!(shown), "{what}");
                assert_eq!(m["loginName"], json!("al"), "{what}");
            }
            let ban = of("bans");
            assert_eq!(ban.is_some(), is == Is::Banned, "{what}");
            if let Some(b) = ban {
                assert_eq!(b["name"], json!(known), "{what}");
            }

            let former = session.former(&json!([id]).to_string()).ok().unwrap();
            let former = &read(&former)[&id];
            assert_eq!(former["name"], json!(shown), "{what}");
            assert_eq!(former["loginName"], json!("al"), "{what}");
        }
    }
}
