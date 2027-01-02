//! An account from its first step on, by what the app is given. What fails
//! makes a JavaScript error, which there is none of outside a browser.

use moose_core::chain::MAX_DEVICES;
use moose_core::keys::Signer;

use super::*;

const NOW: f64 = 1_800_000_000_000.0;
const HOUR: f64 = 3_600_000.0;

fn read(json: &str) -> Value {
    serde_json::from_str(json).unwrap()
}

fn text(json: &Value) -> String {
    json.as_str().unwrap().to_owned()
}

/// Somebody with an account, as their app keeps it.
pub(crate) struct Somebody {
    pub(crate) account: String,
    pub(crate) id: String,
    pub(crate) secrets: String,
    pub(crate) device: SigningKey,
    recovery: String,
    export_key: String,
    vault_key: String,
}

impl Somebody {
    pub(crate) fn new() -> Self {
        let (vault_key, export_key) = (crate::vault_key(), b64(&[5; 64]));
        let given = json!({
            "label": "Laptop", "browser": true,
            "vaultKey": vault_key, "exportKey": export_key, "upload": b64(b"upload"),
            "wrapped": crate::wrap_for_password(&vault_key, &export_key).ok().unwrap(),
        });
        let made = read(&new_account(&given.to_string(), 1_000.0).ok().unwrap());
        Self {
            account: text(&made["account"]),
            id: text(&made["id"]),
            secrets: text(&made["secrets"]),
            device: signing_key(made["deviceSeed"].as_str().unwrap())
                .ok()
                .unwrap(),
            recovery: text(&made["recovery"]),
            export_key,
            vault_key,
        }
    }

    pub(crate) fn key(&self) -> PublicKey {
        public_key(&self.id).ok().unwrap()
    }

    pub(crate) fn steps(&self) -> Vec<Signed> {
        state_of(&self.account).ok().unwrap().signed()
    }

    pub(crate) fn signer(&self) -> Signer<'_> {
        Signer {
            account: self.key(),
            device: &self.device,
        }
    }

    fn seed(&self) -> String {
        b64(&self.device.to_seed())
    }

    /// As [`crate::Session`] is made of it.
    pub(crate) fn keys(&self) -> String {
        json!({"account": self.account, "deviceSeed": self.seed(), "secrets": self.secrets})
            .to_string()
    }

    fn shown(&self) -> Value {
        let secrets = Some(self.secrets.clone());
        read(&read_account(&self.account, secrets, NOW).ok().unwrap())
    }

    /// Another device that this one lets in.
    fn let_in(&mut self) -> SigningKey {
        let new = SigningKey::generate();
        let agrees = consent(&b64(&new.to_seed()), &self.id).ok().unwrap();
        let given = json!({
            "device": b64(new.public().as_bytes()), "consent": agrees,
            "label": "Phone", "browser": false, "startedFrom": 7,
        });
        let (account, seed) = (&self.account, self.seed());
        let step = let_in_step(account, &seed, &self.secrets, &given.to_string(), 2_000.0);
        self.account = text(&read(&step.ok().unwrap())["account"]);
        new
    }

    /// What a renewal is given, with what `more` says.
    fn renewal(&self, more: Value) -> (Value, String) {
        let (vault_key, export_key) = (crate::vault_key(), b64(&[6; 64]));
        let mut given = json!({
            "vaultKey": vault_key, "exportKey": export_key, "upload": b64(b"another"),
            "wrapped": crate::wrap_for_password(&vault_key, &export_key).ok().unwrap(),
        });
        for (name, value) in more.as_object().unwrap() {
            given[name] = value.clone();
        }
        let (account, seed) = (&self.account, self.seed());
        let made = renewal_step(account, &seed, &self.secrets, &given.to_string(), NOW);
        (read(&made.ok().unwrap()), vault_key)
    }
}

fn b64_of(key: &PublicKey) -> String {
    b64(key.as_bytes())
}

#[test]
fn a_new_account_says_what_it_was_made_of() {
    let me = Somebody::new();
    let is = me.shown();
    assert_eq!((&is["id"], &is["number"]), (&json!(me.id), &json!(0)));
    assert_eq!(is["hex"], json!(hex(&me.key())));
    let [device] = &is["devices"].as_array().unwrap()[..] else {
        panic!("{is}");
    };
    assert_eq!(device["device"], json!(b64_of(&me.device.public())));
    assert_eq!(
        (&device["label"], &device["kind"]),
        (&json!("Laptop"), &json!("browser"))
    );
    assert_eq!(
        (&device["gone"], &device["letInBy"]),
        (&Value::Null, &Value::Null)
    );
    let password = way_public(Some(me.export_key.clone()), None).ok().unwrap();
    let recovery = way_public(None, Some(me.recovery.clone())).ok().unwrap();
    assert_eq!(
        is["ways"],
        json!({"password": password, "recovery": recovery})
    );
    assert_eq!(is["vaultId"], json!(vault_id(&me.vault_key).ok().unwrap()));
    assert!(is["waiting"].is_null() && is["owesRenewal"] == json!(false));
    // Without the secrets nobody reads what its devices are called.
    let bare = read(&read_account(&me.account, None, NOW).ok().unwrap());
    assert!(bare["devices"][0]["label"].is_null());
}

#[test]
fn devices_come_in_and_go() {
    let mut me = Somebody::new();
    let before = me.account.clone();
    let phone = me.let_in();
    let is = me.shown();
    let second = &is["devices"][1];
    assert_eq!(
        (&second["label"], &second["startedFrom"]),
        (&json!("Phone"), &json!(7))
    );
    assert_eq!(second["letInBy"], json!(b64_of(&me.device.public())));
    let all = let_in_by(&me.account, &b64_of(&me.device.public()))
        .ok()
        .unwrap();
    assert!(
        read(&all)
            .as_array()
            .unwrap()
            .contains(&json!(b64_of(&phone.public())))
    );
    let offer = read(&offer_account(&before, &me.account, NOW).ok().unwrap());
    assert_eq!(offer, json!({"is": "newer", "account": me.account}));
    let back = read(&offer_account(&me.account, &before, NOW).ok().unwrap());
    assert_eq!(back, json!({"is": "known"}));
    let head = text(&is["head"]);
    assert!(account_reaches(&me.account, 1, &head).ok().unwrap());
    assert!(!account_reaches(&before, 1, &head).ok().unwrap());

    let out = sign_out_step(&me.account, &b64(&phone.to_seed()), 3_000.0);
    me.account = text(&read(&out.ok().unwrap())["account"]);
    let is = me.shown();
    let by = b64_of(&phone.public());
    assert_eq!(is["devices"][1]["gone"], json!({"at": 3, "by": by}));
    assert_eq!(is["owesRenewal"], json!(true));

    // By a way, on a device that nobody lets in.
    let ways = [
        (Some(me.export_key.clone()), None),
        (None, Some(me.recovery.clone())),
    ];
    for (n, (password, recovery)) in ways.into_iter().enumerate() {
        let new = b64(&SigningKey::generate().to_seed());
        let given = json!({"label": "Tablet", "browser": true}).to_string();
        let step = come_in_step(
            &me.account,
            &new,
            &me.secrets,
            password,
            recovery,
            &given,
            NOW,
        );
        let step = read(&step.ok().unwrap());
        // The server is given the one step.
        assert_eq!(
            steps_of(step["step"].as_str().unwrap())
                .ok()
                .unwrap()
                .steps
                .len(),
            1
        );
        me.account = text(&step["account"]);
        assert_eq!(me.shown()["devices"][n + 2]["label"], json!("Tablet"));
    }
}

/// What the server is given beside the step is what the step says of it, and
/// each way and device opens the new vault key with its own.
#[test]
fn a_renewal_gives_the_new_vault_key_to_both_ways_and_every_device_left() {
    for by_recovery in [false, true] {
        let mut me = Somebody::new();
        let (phone, other) = (me.let_in(), me.let_in());
        let new = crate::new_recovery_key();
        let mut more = json!({"remove": [b64_of(&phone.public())], "newRecovery": new});
        match by_recovery {
            true => more["approveRecovery"] = json!(me.recovery),
            false => more["approveExportKey"] = json!(me.export_key),
        }
        let (made, vault_key) = me.renewal(more);
        let before = std::mem::replace(&mut me.account, text(&made["account"]));
        me.secrets = text(&made["secrets"]);
        let is = me.shown();
        assert_eq!(is["vaultId"], json!(vault_id(&vault_key).ok().unwrap()));
        let wraps = &made["wraps"];
        let wrap = |name: &str| wraps[name].as_str().unwrap_or_default();
        let (password, recovery, waiting) = (wrap("password"), wrap("recovery"), wrap("waiting"));
        let says = kept(&b64(b"another"), password, recovery, waiting)
            .ok()
            .unwrap();
        assert_eq!(is["kept"], json!(says));
        let opens = |wrapped, key: &str| crate::unwrap_for_recovery(wrapped, key).ok().unwrap();
        // The password alone replaces no recovery key at once.
        match by_recovery {
            true => assert_eq!((opens(recovery, &new), waiting), (vault_key.clone(), "")),
            false => {
                assert_eq!(opens(recovery, &me.recovery), vault_key);
                assert_eq!(opens(waiting, &new), vault_key);
                let due = is["waiting"]["due"].as_u64().unwrap();
                assert_eq!(due, NOW as u64 / 1000 + 7 * 86_400);
                let later = read_account(&me.account, None, NOW + 7.0 * 86_400_000.0);
                let later = read(&later.ok().unwrap());
                assert!(later["waiting"].is_null());
                assert_eq!(later["byPassword"], is["waiting"]);
                assert_eq!(later["ways"]["recovery"], later["byPassword"]["key"]);
            }
        }
        let devices = made["devices"].as_object().unwrap();
        assert_eq!(devices.len(), 2);
        let sealed = devices[&b64_of(&other.public())].as_str().unwrap();
        let opened = crate::open_as_device(&b64(&other.to_seed()), sealed)
            .ok()
            .unwrap();
        assert_eq!(read(&opened.unwrap())["vaultKey"], json!(vault_key));
        // What its devices are called is read on.
        assert_eq!(is["devices"][2]["label"], json!("Phone"));
        assert_eq!(is["owesRenewal"], json!(false));
        let offer = read(&offer_account(&before, &me.account, NOW).ok().unwrap());
        assert_eq!(offer["is"], json!("newer"));
    }
}

#[test]
fn whoever_comes_in_by_the_recovery_key_may_take_all_others_off_at_once() {
    let mut me = Somebody::new();
    let all: Vec<String> = [me.device.public(), me.let_in().public()]
        .iter()
        .map(b64_of)
        .collect();
    me.device = SigningKey::generate();
    let (made, _) = me.renewal(json!({
        "approveRecovery": me.recovery, "remove": all,
        "comesIn": {"label": "Tablet", "browser": false},
    }));
    let devices = made["devices"].as_object().unwrap();
    assert!(devices.len() == 1 && devices.contains_key(&b64_of(&me.device.public())));
    assert!(made["wraps"]["waiting"].is_null());
}

#[test]
fn steps_ahead_or_that_parted_are_not_taken() {
    let mut me = Somebody::new();
    let base = me.account.clone();
    let _ = me.let_in();
    let held = me.account.clone();
    let is = |held: &str, other: &str, now: f64| {
        text(&read(&offer_account(held, other, now).ok().unwrap())["is"])
    };
    // The phone came in at 2 s.
    let let_in = |account: &str, now: f64| {
        let new = SigningKey::generate();
        let agrees = consent(&b64(&new.to_seed()), &me.id).ok().unwrap();
        let given = json!({
            "device": b64_of(&new.public()), "consent": agrees, "label": "Tablet", "browser": false,
        });
        let made = let_in_step(account, &me.seed(), &me.secrets, &given.to_string(), now);
        text(&read(&made.ok().unwrap())["account"])
    };
    let ahead = let_in(&held, NOW + HOUR);
    assert_eq!(is(&held, &ahead, NOW), "ahead");
    let read_ahead = read(&read_account(&ahead, None, NOW).ok().unwrap());
    assert_eq!(read_ahead["ahead"], json!(true));
    assert_eq!(is(&held, &ahead, NOW + HOUR), "newer");
    // Two went on from one place.
    let other = let_in(&base, NOW);
    assert_eq!(is(&held, &other, NOW), "parted");
    // A renewal takes the place of what was signed without it.
    me.account = base;
    let (renewed, _) = me.renewal(json!({"approveExportKey": me.export_key}));
    let renewed = text(&renewed["account"]);
    assert_eq!(is(&held, &renewed, NOW), "replaces");
    assert_eq!(is(&renewed, &held, NOW), "older");
    assert_eq!(is(&held, &Somebody::new().account, NOW), "wrong");
}

/// An item names its sender; whose it is the sender's account says.
#[test]
fn an_inbox_item_is_by_a_device_its_senders_account_lists() {
    use crate::inbox::{inbox_item, inbox_item_is_by, open_inbox_item};
    let mut me = Somebody::new();
    let (phone, eve) = (me.let_in(), Somebody::new());
    let kind = json!({"type": "friendRequest"}).to_string();
    let told = json!({"name": "Ann", "namesKey": null, "title": ""});
    let item = |id: &str, device: &SigningKey| {
        let seed = b64(&device.to_seed());
        inbox_item(
            id,
            &seed,
            &b64(&[1; 16]),
            &eve.account,
            NOW,
            &kind,
            &told.to_string(),
        )
        .ok()
        .unwrap()
    };
    let is_by = |item: &str, account: &str| inbox_item_is_by(item, account, NOW).ok().unwrap();
    let mine = item(&me.id, &phone);
    let opened = read(&open_inbox_item(&mine, &eve.secrets).ok().unwrap());
    assert_eq!((&opened["sender"], &opened["told"]), (&json!(me.id), &told));
    // Nobody but the recipient reads what its sender is called.
    let others = read(&open_inbox_item(&mine, &me.secrets).ok().unwrap());
    assert_eq!(others["told"], Value::Null);
    assert!(is_by(&mine, &me.account));
    assert!(!is_by(&mine, &eve.account));
    assert!(!is_by(&item(&me.id, &eve.device), &me.account));
    let out = sign_out_step(&me.account, &b64(&phone.to_seed()), NOW);
    let out = text(&read(&out.ok().unwrap())["account"]);
    assert!(!is_by(&mine, &out), "the phone is gone");
}

#[test]
fn a_sign_in_and_an_order_are_what_the_server_checks() {
    let me = Somebody::new();
    let (host, challenge) = (Host::parse("home.example").unwrap(), [9; 32]);
    let given = b64(&challenge);
    let signed = sign_in(&me.seed(), "home.example", &me.id, &given)
        .ok()
        .unwrap();
    let expected = account::sign_in(&me.device, &host, &me.key(), &challenge);
    assert_eq!(signed, b64(&expected));
    let (key, way) = (
        me.recovery.clone(),
        RecoveryKey::parse(&me.recovery).unwrap(),
    );
    let order = way_order(None, Some(key), "home.example", "delete", &me.id, &given);
    let expected = WayOrder::Delete.sign(&way.signing_key(), &host, &me.key(), &challenge);
    assert_eq!(order.ok().unwrap(), b64(&expected));
}

#[test]
fn an_account_takes_as_many_devices_as_it_may_have() {
    let mut me = Somebody::new();
    for _ in 1..MAX_DEVICES {
        let _ = me.let_in();
    }
    assert_eq!(me.shown()["devices"].as_array().unwrap().len(), MAX_DEVICES);
}
