//! Everybody, in each way they can be known, at every place that gives the page
//! a name.

use moose_client::{Engine, Intent, Keys};
use moose_core::community::{Community, first_device, invite_code_hash, sign_entry};
use moose_core::identity::{DocumentContent, RecoveryKey, issue_device_certificate, sign_document};
use moose_core::keys::{Signer, SigningKey};
use moose_core::secrets::Secrets;
use moose_proto::v1::community_entry::Change;

use super::*;

const NOW: u64 = 1_800_000_000;

fn document(key: &SigningKey, name: &str, address: &str) -> Signed {
    let device = first_device(key).public();
    let content = DocumentContent {
        recovery: RecoveryKey::from_seed([7; 32]).public(),
        address: Address::parse(address).unwrap(),
        display_name: name.into(),
        devices: vec![issue_device_certificate(key, device, "Laptop", 1)],
        revoked: vec![],
        version: 1,
    };
    sign_document(key, &content)
}

struct Log {
    owner: SigningKey,
    entries: Vec<Signed>,
}

impl Log {
    fn founded() -> Self {
        let owner = SigningKey::generate();
        let found = Change::Found(pb::Found {
            name: "Friends".into(),
            owner_document: Some(document(&owner, "Olga", "olga@home.example")),
            ..Default::default()
        });
        let entries = Vec::new();
        let mut log = Self { owner, entries };
        let by = SigningKey::from_seed(&log.owner.to_seed());
        log.write(&by, found);
        log
    }

    fn signed(&self, by: &SigningKey, change: Change) -> Signed {
        let head = self.entries.last().map(moose_core::community::entry_hash);
        let next = self.entries.len() as u64;
        let signer = Signer {
            account: by.public(),
            device: &first_device(by),
        };
        sign_entry(signer, next, head, NOW, change)
    }

    fn write(&mut self, by: &SigningKey, change: Change) {
        let entry = self.signed(by, change);
        self.entries.push(entry);
        Community::replay(&self.entries).unwrap();
    }

    fn by_owner(&mut self, change: Change) {
        let by = SigningKey::from_seed(&self.owner.to_seed());
        self.write(&by, change);
    }
}

/// What the page is given by an app that holds `log`.
fn session(log: &Log) -> Session {
    let (identity, device) = (SigningKey::generate(), SigningKey::generate());
    let certificate = issue_device_certificate(&identity, device.public(), "Laptop", 1);
    let keys = Keys {
        secrets: Secrets::first(identity.to_seed()),
        document: sign_document(
            &identity,
            &DocumentContent {
                recovery: RecoveryKey::generate().public(),
                address: Address::parse("me@home.example").unwrap(),
                display_name: "Me".into(),
                devices: vec![certificate.clone()],
                revoked: vec![],
                version: 1,
            },
        ),
        identity,
        device,
        certificate,
    };
    let e = Engine::new(keys, "chat.example", Intent::SignIn).unwrap();
    let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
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
            let (mut log, key) = (Log::founded(), SigningKey::generate());
            let code = key.public().to_vec();
            log.by_owner(Change::CreateInvite(pb::CreateInvite {
                code_hash: invite_code_hash(&code).to_vec(),
                ..Default::default()
            }));
            let join = Change::Join(pb::Join {
                invite_code: code,
                identity_document: Some(document(&key, name, "al@home.example")),
                ..Default::default()
            });
            log.write(&key, join);
            match is {
                Is::Here => {}
                Is::Left => log.write(&key, Change::Leave(pb::Leave {})),
                Is::Banned => log.by_owner(Change::Ban(pb::Ban {
                    member: key.public().to_vec(),
                    ..Default::default()
                })),
            }
            let session = session(&log);
            let id = hex(&key.public());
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
                assert_eq!(m["address"], json!("al@home.example"), "{what}");
            }
            let ban = of("bans");
            assert_eq!(ban.is_some(), is == Is::Banned, "{what}");
            if let Some(b) = ban {
                assert_eq!(b["name"], json!(known), "{what}");
            }

            let former = session.former(&json!([id]).to_string()).ok().unwrap();
            let former = &read(&former)[&id];
            assert_eq!(former["name"], json!(shown), "{what}");
            assert_eq!(former["address"], json!("al@home.example"), "{what}");

            let claims = read(&session.claims(&json!([id]).to_string()).ok().unwrap());
            let claimed = claims.as_array().unwrap().first();
            let claimed = claimed.map(|c| c["name"].clone());
            assert_eq!(claimed, (is == Is::Here).then(|| json!(name)), "{what}");
        }
    }
}
