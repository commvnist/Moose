//! Everybody, in each way they can be known, at every place that gives the page
//! a name.

use moose_client::{Engine, Intent, Keys};
use moose_core::community::{Community, invite_code_hash, sign_entry_with};
use moose_core::identity::{
    DocumentContent, RecoveryKey, issue_device_certificate, sign_document, verify_document,
};
use moose_core::keys::SigningKey;
use moose_core::member;
use moose_core::secrets::Secrets;
use moose_proto::v1::community_entry::Change;

use super::*;

const NOW: u64 = 1_800_000_000;

fn document(key: &SigningKey, name: &str, address: &str) -> Signed {
    let content = DocumentContent {
        recovery: RecoveryKey::from_seed([7; 32]).public(),
        address: Address::parse(address).unwrap(),
        display_name: name.into(),
        devices: vec![],
        revoked: vec![],
        version: 1,
    };
    sign_document(key, &content)
}

/// What a text of `member`'s says where `who`, called `name`, is behind it.
fn says(name: &str, who: &SigningKey, member: &SigningKey) -> Vec<u8> {
    let address = format!("{}@home.example", name.to_lowercase());
    let document = verify_document(&document(who, name, &address)).unwrap();
    member::bound_profile(who, &document, member)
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
        log.write(&by, found, Vec::new());
        log
    }

    fn signed(&self, by: &SigningKey, change: Change, bound: Vec<u8>) -> Signed {
        let head = self.entries.last().map(moose_core::community::entry_hash);
        let next = self.entries.len() as u64;
        sign_entry_with(by, next, head, NOW, change, None, bound)
    }

    fn write(&mut self, by: &SigningKey, change: Change, bound: Vec<u8>) {
        let entry = self.signed(by, change, bound);
        self.entries.push(entry);
        Community::replay(&self.entries).unwrap();
    }

    fn by_owner(&mut self, change: Change) {
        let by = SigningKey::from_seed(&self.owner.to_seed());
        self.write(&by, change, Vec::new());
    }
}

/// What the page is given by an app that holds `log` and `lost`, and read
/// `profiles`, the first of each key the one that stands for it.
fn session(log: &Log, lost: Vec<Signed>, read: &[(&SigningKey, Vec<Vec<u8>>)]) -> Session {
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
    state.stay_since = Some(0);
    state.unsettled = Some(pb::Unsettled {
        lost_before: lost,
        ..Default::default()
    });
    for (key, profiles) in read {
        let Some((first, others)) = profiles.split_first() else {
            continue;
        };
        state.member_profiles.push(first.clone());
        state.behind_keys.push(pb::BehindKey {
            member_key: key.public().to_vec(),
            uncounted: true,
            others: others.to_vec(),
            ..Default::default()
        });
    }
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
        Lost,
    }
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Known {
        Unbound,
        Bound,
        Doubted,
    }
    for is in [Is::Here, Is::Left, Is::Banned, Is::Lost] {
        for member_key in [false, true] {
            for wrote in [false, true] {
                for known in [Known::Unbound, Known::Bound, Known::Doubted] {
                    // What binds a key is in the log.
                    if is == Is::Lost && known == Known::Bound {
                        continue;
                    }
                    let what = format!("{is:?}, member key {member_key}, wrote {wrote}, {known:?}");
                    let mut log = Log::founded();
                    let [key, ada, eve] = std::array::from_fn(|_| SigningKey::generate());
                    let made = member::address(&key.public()).to_string();
                    let address = if member_key { &made } else { "al@a.example" };
                    let join = Change::Join(pb::Join {
                        invite_code: key.public().to_vec(),
                        identity_document: Some(document(&key, "Alice", address)),
                        ..Default::default()
                    });
                    let mut lost = Vec::new();
                    if is == Is::Lost {
                        lost.push(log.signed(&key, join, Vec::new()));
                    } else {
                        log.by_owner(Change::CreateInvite(pb::CreateInvite {
                            code_hash: invite_code_hash(&key.public().to_vec()).to_vec(),
                            ..Default::default()
                        }));
                        let salt = member::salt(&key);
                        let to = member::commitment(&salt, &key.public(), &ada.public());
                        let bound = if known == Known::Unbound {
                            Vec::new()
                        } else {
                            to.to_vec()
                        };
                        log.write(&key, join, bound);
                    }
                    match is {
                        Is::Left => log.write(&key, Change::Leave(pb::Leave {}), Vec::new()),
                        Is::Banned => log.by_owner(Change::Ban(pb::Ban {
                            member: key.public().to_vec(),
                            ..Default::default()
                        })),
                        _ => {}
                    }
                    let mut texts = Vec::new();
                    if wrote {
                        texts.push(says("Ada", &ada, &key));
                    }
                    if known == Known::Doubted {
                        texts.push(says("Eve", &eve, &key));
                    }
                    let session = session(&log, lost, &[(&key, texts)]);

                    let (name, unsure) = match (member_key, wrote, known) {
                        (false, ..) => (Some("Alice"), None),
                        (true, true, Known::Bound) => (Some("Ada"), None),
                        (true, true, Known::Unbound) => (Some("Ada"), Some("unconfirmed")),
                        (true, true, Known::Doubted) if is != Is::Lost => {
                            (Some("Ada"), Some("doubted"))
                        }
                        (true, false, Known::Doubted) if is == Is::Lost => {
                            (Some("Eve"), Some("unconfirmed"))
                        }
                        (true, _, Known::Doubted) => (None, Some("doubted")),
                        (true, false, _) => (None, None),
                    };
                    let instead = match unsure {
                        Some(_) => "Someone",
                        None => UNNAMED,
                    };
                    let id = hex(&key.public());

                    let said = session.name_of(&id).map(|said| read(&said));
                    let given = name.is_some() || unsure.is_some();
                    let whole = json!({"name": name.unwrap_or(instead), "keysChanged": unsure});
                    assert_eq!(said, given.then_some(whole), "{what}");

                    let view = read(&session.view(NOW as f64 * 1000.0));
                    let community = &view["community"];
                    let of = |list: &str| {
                        let all = community[list].as_array().unwrap();
                        all.iter().find(|m| m["id"] == json!(id)).cloned()
                    };
                    let member = of("members");
                    assert_eq!(member.is_some(), is == Is::Here, "{what}");
                    if let Some(m) = member {
                        assert_eq!(m["name"], json!(name.unwrap_or(instead)), "{what}");
                        assert_eq!(m["keysChanged"], json!(unsure), "{what}");
                        assert_eq!(m["memberKey"], json!(member_key), "{what}");
                        let mark = (member_key && name.is_none()).then(|| mark_of(&made));
                        assert_eq!(m["unnamed"], json!(mark), "{what}");
                    }
                    let ban = of("bans");
                    assert_eq!(ban.is_some(), is == Is::Banned, "{what}");
                    if let Some(b) = ban {
                        assert_eq!(b["name"], json!(name), "{what}");
                        assert_eq!(b["keysChanged"], json!(unsure), "{what}");
                    }

                    let former = session.former(&json!([id]).to_string()).ok().unwrap();
                    let former = &read(&former)[&id];
                    assert_eq!(former["name"], json!(name.unwrap_or(instead)), "{what}");
                    assert_eq!(former["keysChanged"], json!(unsure), "{what}");

                    let claims = read(&session.claims(&json!([id]).to_string()).ok().unwrap());
                    // Only of whom it is certain who they are.
                    let certain =
                        is == Is::Here && (!member_key || known != Known::Unbound && wrote);
                    let claimed = claims
                        .as_array()
                        .unwrap()
                        .first()
                        .map(|c| c["name"].clone());
                    assert_eq!(claimed, certain.then(|| json!(name)), "{what}");
                }
            }
        }
    }
}
