//! A device was stolen. Whoever has it has all that it held: its key, the
//! chain, the account's secrets, its session, the tokens and passes it had
//! fetched, the account code, and where the password is weak that too. With
//! root at the server they have its database besides, and its keys. What they
//! can't do, before the device is removed, after that, and after the server
//! was put back to a backup.
//!
//! Set MOOSE_TEST_DATABASE_URL as for the gateway tests.

#[path = "common/app.rs"]
mod app;
mod common;

use app::{App, run};
use common::home::*;
use common::restore::{back_up, put_back, waited_out};
use common::tokens::{Class, fetch_tokens, pass_for, payment, sealed, sealed_text};
use common::*;
use moose_core::account::{Suite, VaultKey};
use moose_core::chain::Offer;
use moose_core::community::sign_approved;
use moose_core::permissions::Permissions;
use moose_core::secrets::open_as_device;
use moose_core::testing::{deputy, offer, take_over};
use moose_core::ways::password_way;
use opaque_ke::{ClientLogin, ServerLogin, ServerLoginParameters, ServerRegistration, ServerSetup};
use serde_json::json;

const CODE: &[u8] = b"welcome";
/// What OPAQUE takes is the account code and the password.
const WEAK: &str = "code-1 sunshine";
const STRONG: &str = "code-1 vat-oxide-plural-hinge";
/// What a removal makes of it: the password stays, the code is another.
const WEAK_SINCE: &str = "code-2 sunshine";
const STRONG_SINCE: &str = "code-2 vat-oxide-plural-hinge";
/// What a thief tries first, with the code that the device knew.
const TRIES: [&str; 3] = ["code-1 123456", "code-1 sunshine", "code-1 password"];

/// Ada's community. She has a laptop and a phone, which was stolen; Mallory
/// is the thief's own account, a member like Bob.
struct Town {
    server: TestServer,
    http: Http,
    root: [u8; 32],
    ada: Person,
    token: String,
    /// Ada at the phone.
    phone: Person,
    phones: String,
    bob: Person,
    mallory: Person,
    channel: u64,
    admins: u64,
}

impl Town {
    async fn new(password: &str) -> Self {
        let pool = fresh_database().await;
        let server = TestServer::start_configured(pool, |c| c.behind_proxy = true).await;
        let http = Http::spread(&server);
        let (mut ada, token) = register(&http, "ada", password, claim(&server)).await;
        let (phone, phones) = another_at(&http, &token, &mut ada).await;
        let (mut client, _) = Client::login(&server, &ada).await;
        let claims = server.claim_token.clone().unwrap();
        let founds = found(&ada);
        client.submit_with_token(founds, &claims).await.unwrap();
        let channel = Change::CreateChannel(pb::CreateChannel {
            name: "general".into(),
            ..Default::default()
        });
        let mut made = vec![];
        for change in [channel, role("Admins", Permissions::ADMINISTRATOR)] {
            let entry = client.approved(&ada, change).await;
            made.push(client.submit(entry).await.unwrap().sequence);
        }
        let entry = client.entry(ada.signer(), invite(CODE)).await;
        client.submit(entry).await.unwrap();
        let [bob, mallory] = [Person::new(), Person::new()];
        for who in [&bob, &mallory] {
            let (mut client, _) = Client::login(&server, who).await;
            let entry = client.entry(who.signer(), join(who, CODE)).await;
            client.submit(entry).await.unwrap();
        }
        let root = entry_hash(&client.entries().await.unwrap()[0]);
        Self {
            server,
            http,
            root,
            ada,
            token,
            phone,
            phones,
            bob,
            mallory,
            channel: made[0],
            admins: made[1],
        }
    }

    /// Ada removes the phone at the laptop, as she does with what was stolen.
    async fn removes_the_phone(&mut self, since: &str) {
        let off = [self.phone.device.public()];
        take_off(&self.http, &self.token, &mut self.ada, &off, since).await;
        let (mut client, _) = Client::login(&self.server, &self.ada).await;
        let entry = client.entry(self.ada.signer(), self.ada.steps()).await;
        client.submit(entry).await.unwrap();
    }

    /// The next entry, `change` by `who`, approved by `way`.
    async fn signed(&self, who: &Person, way: Option<&SigningKey>, change: Change) -> Signed {
        let head = self.server.app.community.head().await.unwrap();
        let before = Some(head.hash.try_into().unwrap());
        let way = way.map(|way| (way, &self.root));
        sign_approved(
            who.signer(),
            way,
            head.sequence + 1,
            before,
            now(),
            change,
            None,
        )
    }

    /// Whether the server takes `entry` from `who`.
    async fn takes(&self, who: &Person, entry: &Signed) -> bool {
        let (id, device) = (who.id(), who.device.public());
        let log = &self.server.app.community;
        let taken = log.submit(&id, &device, entry, &[], "", None, None, None, now());
        taken.await.is_ok()
    }

    async fn held(&self) -> AccountState {
        let held = chain_held(&self.server.pool, &self.ada.id()).await;
        held.unwrap()
    }

    /// The community as any app reads it from the log.
    async fn community(&self) -> Community {
        let (mut client, _) = Client::login(&self.server, &self.bob).await;
        Community::replay(&client.entries().await.unwrap()).unwrap()
    }

    /// Each change that would hand the community to the thief, or a part of it.
    fn prizes(&self) -> Vec<(&'static str, Change)> {
        let (mallory, admins) = (self.mallory.id(), self.admins);
        let everyone = Change::EditRole(pb::EditRole {
            role: 0,
            permissions: Some(Permissions::ADMINISTRATOR.0),
            ..Default::default()
        });
        let roles = Change::SetMemberRoles(pb::SetMemberRoles {
            member: mallory.to_vec(),
            roles: vec![admins],
        });
        vec![
            ("the community is offered", offer(mallory)),
            ("a deputy is named", deputy(Some(mallory))),
            ("a role is given", roles),
            ("everybody is an admin", everyone),
            (
                "a role is made",
                role(
                    "More",
                    Permissions::MANAGE_SERVER.union(Permissions::MANAGE_ROLES),
                ),
            ),
        ]
    }

    /// Each of them at the phone, signed by all that the thief has, and
    /// taken over by Mallory though nobody offered it.
    async fn attempts(&self, ways: &[&SigningKey]) -> Vec<(String, Person, Signed)> {
        let none = std::iter::once(None);
        let ways: Vec<_> = none.chain(ways.iter().copied().map(Some)).collect();
        let mut all = vec![];
        for (n, way) in ways.iter().enumerate() {
            for (what, change) in self.prizes() {
                let entry = self.signed(&self.phone, *way, change).await;
                all.push((format!("{what}, way {n}"), self.phone.clone(), entry));
            }
            let over = take_over(&self.ada);
            let entry = self.signed(&self.mallory, *way, over).await;
            all.push((format!("taken, way {n}"), self.mallory.clone(), entry));
        }
        all
    }

    /// Nobody but Ada has any power.
    async fn is_adas(&self) {
        let community = self.community().await;
        assert_eq!(community.owner, self.ada.id());
        assert_eq!((community.offered_to, community.deputy), (None, None));
        assert!(community.members[&self.mallory.id()].roles.is_empty());
        for who in [&self.bob, &self.mallory] {
            assert!(!community.acts_as_owner(&who.id()));
        }
    }
}

fn role(name: &str, permissions: Permissions) -> Change {
    Change::CreateRole(pb::CreateRole {
        name: name.into(),
        permissions: permissions.0,
        ..Default::default()
    })
}

/// The keys that the thief has or makes, none of which is a way of Ada's.
fn no_ways(town: &Town) -> [SigningKey; 4] {
    [
        same_key(&town.phone.device),
        same_key(&town.mallory.password),
        town.mallory.recovery.signing_key(),
        SigningKey::generate(),
    ]
}

/// What root reads on the server's disk of Ada's account.
struct Disk {
    setup: ServerSetup<Suite>,
    record: Vec<u8>,
    ways: Vec<Vec<u8>>,
    devices: Vec<Vec<u8>>,
}

impl Disk {
    async fn of(server: &TestServer) -> Self {
        let pool = &server.pool;
        let setup: Vec<u8> = sqlx::query_scalar(
            "SELECT value FROM server_settings WHERE name = 'opaque_server_setup'",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        let record =
            sqlx::query_scalar("SELECT opaque_record FROM home_accounts WHERE name = 'ada'");
        let ways = sqlx::query_scalar("SELECT sealed FROM account_wraps WHERE name = 'ada'");
        let devices = sqlx::query_scalar("SELECT sealed FROM device_wraps WHERE name = 'ada'");
        Self {
            setup: ServerSetup::<Suite>::deserialize(&setup).unwrap(),
            record: record.fetch_one(pool).await.unwrap(),
            ways: ways.fetch_all(pool).await.unwrap(),
            devices: devices.fetch_all(pool).await.unwrap(),
        }
    }

    /// Tries `password` at home, as both sides of a sign-in: no server counts
    /// how often. What it opens with, where it is right.
    fn tries(&self, password: &str) -> Option<Vec<u8>> {
        let mut rng = rand_core::OsRng;
        let client = ClientLogin::<Suite>::start(&mut rng, password.as_bytes()).unwrap();
        let record = ServerRegistration::<Suite>::deserialize(&self.record).unwrap();
        let answer = ServerLogin::start(
            &mut rng,
            &self.setup,
            Some(record),
            client.message,
            b"ada",
            ServerLoginParameters::default(),
        )
        .unwrap();
        let state = client.state;
        let done = state.finish(
            &mut rng,
            password.as_bytes(),
            answer.message,
            Default::default(),
        );
        done.ok().map(|done| done.export_key.to_vec())
    }

    /// Whether anything here gives the vault's key to who has `device` and
    /// `exports`, what passwords opened with.
    fn opens_to(&self, device: &SigningKey, exports: &[Vec<u8>]) -> bool {
        let by_device = self
            .devices
            .iter()
            .any(|s| open_as_device(device, s).is_some());
        let mut by_password = exports.iter().flat_map(|export| {
            let open = |wrap: &Vec<u8>| VaultKey::unwrap_with_password(export, wrap).is_ok();
            self.ways.iter().map(open)
        });
        by_device || by_password.any(|opened| opened)
    }
}

/// Chains of Ada's account that the thief makes at the phone with `ways`:
/// each goes on from what the phone knew or from what Ada made since, where
/// the rules let it.
fn forged(was: &Person, since: &AccountState, ways: &[SigningKey]) -> Vec<Vec<Signed>> {
    let tablet = SigningKey::generate();
    let secrets = was.secrets.renewed();
    let mut all = vec![];
    for from in [&was.state, since] {
        let mut thief = was.clone();
        thief.state = from.clone();
        for at in [from_date(from), now(), now() + 8 * 24 * 60 * 60] {
            thief.at = at;
            let lets_in = |draft| adding(draft, &tablet, "phone", &secrets);
            let mut steps = vec![thief.draft(&thief.device, None, lets_in)];
            for way in ways {
                let off: Vec<_> = from.devices().keys().copied().collect();
                let off = off.into_iter().filter(|d| *d != thief.device.public());
                let (next, theirs) = (entered_alone("mine"), RecoveryKey::generate());
                let (_, renews) = renewed(&thief, way, &next, |draft| {
                    off.fold(draft, |draft, device| draft.remove(&device))
                });
                steps.push(renews);
                let (_, brings) = renewed(&thief, way, &next, |draft| {
                    draft.recovery(&theirs.signing_key())
                });
                steps.push(brings);
                steps.push(thief.draft(&tablet, Some(way), lets_in));
            }
            all.extend(steps.into_iter().map(|step| {
                let mut chain = from.signed();
                chain.push(step);
                chain
            }));
        }
    }
    all
}

/// The date of the newest step: nothing may be dated before it.
fn from_date(chain: &AccountState) -> u64 {
    let newest = chain.steps().last().unwrap();
    let step = pb::AccountStep::decode(newest.body.as_slice()).unwrap();
    step.made_at
}

/// That who holds `chain` follows none of `forged`.
fn follows_none(chain: &AccountState, forged: &[Vec<Signed>]) {
    for steps in forged {
        let offered = chain.offer(steps);
        let follows = matches!(offered, Ok(Offer::Newer(_) | Offer::Replaces(_)));
        assert!(!follows, "{offered:?}");
    }
}

// -- After the device was removed ---------------------------------------------

#[tokio::test]
async fn thief_after_removal() {
    let mut town = Town::new(WEAK).await;
    let http = Http::spread(&town.server);
    // Fetched before, for later.
    let (mut open, _) = Client::login(&town.server, &town.phone).await;
    let pass = pass_for(&mut open, town.channel).await.unwrap();
    let (answer, tokens) = fetch_tokens(&mut open, &[(Class::Send, town.channel, 2)]).await;
    let ticket = password_login(&http, "ada", WEAK).await.token();
    let read = |pass: &pb::TokenPayment| {
        Request::GetHistory(pb::GetHistory {
            channel: town.channel,
            pass: Some(pass.clone()),
            ..Default::default()
        })
    };
    sealed(&town.server, read(&pass)).await.unwrap();
    assert_eq!(http.get_as("/v1/account/vault", &ticket).await.status, 200);
    let (asks, pays) = (read(&pass), payment(&answer, &tokens[0][..1]));
    let text = sealed_text(town.channel, 1, vec![1; 64], vec![1; 16], pays);
    town.removes_the_phone(WEAK_SINCE).await;

    assert!(open.closes().await, "its connection");
    for (what, request) in [("a pass", asks), ("a token", text)] {
        let refused = sealed(&town.server, request).await.unwrap_err();
        assert_eq!(code(&refused), ErrorCode::StaleToken, "{what}");
    }
    for token in [&town.phones, &ticket] {
        let vault = http.get_as("/v1/account/vault", token).await;
        assert_eq!(vault.status, 401, "{vault:?}");
    }
    let refused = sign_in(&http, &town.phone).await;
    assert_eq!((refused.status, refused.code()), (403, "DEVICE_REVOKED"));
    // The password is right, and the code is the one from before.
    assert_eq!(password_login(&http, "ada", WEAK).await.status, 401);
    assert_eq!(password_login(&http, "ada", WEAK_SINCE).await.status, 200);

    // It lists itself again, brings others, or signs, also by the old way.
    let held = town.held().await;
    let ways = [same_key(&town.phone.password), same_key(&town.phone.device)];
    let (mut bobs, _) = Client::login(&town.server, &town.bob).await;
    let forged = forged(&town.phone, &held, &ways);
    follows_none(&held, &forged);
    for steps in forged {
        let account = pb::Account {
            account: town.ada.id().to_vec(),
            steps,
        };
        // Refused, or answered with what the giver lacks.
        let _ = bobs.give_steps(account).await;
        assert_eq!(town.held().await.head(), held.head());
    }
    let joins = town
        .signed(&town.phone, None, join(&town.phone, CODE))
        .await;
    assert!(!town.takes(&town.phone, &joins).await);
    let asks_in = town.signed(&town.phone, None, invite(b"theirs")).await;
    assert!(!town.takes(&town.phone, &asks_in).await);
    let ways: Vec<_> = ways.iter().collect();
    for (what, who, entry) in town.attempts(&ways).await {
        assert!(!town.takes(&who, &entry).await, "{what}");
    }
    town.is_adas().await;
}

/// With the server's disk from before and after: nothing on it opens what came
/// after the removal, and no app that knows of it follows another chain.
async fn with_root_after_removal(before: &str, since: &str, guessed: bool) {
    let mut town = Town::new(before).await;
    let was = Disk::of(&town.server).await;
    town.removes_the_phone(since).await;
    let is = Disk::of(&town.server).await;

    let device = &town.phone.device;
    assert!(was.opens_to(device, &[]), "it read the vault until then");
    let found: Vec<_> = TRIES.iter().filter_map(|try_| was.tries(try_)).collect();
    assert_eq!(found.len(), usize::from(guessed));
    assert!(TRIES.iter().all(|try_| is.tries(try_).is_none()));
    assert!(is.tries(before).is_none(), "the right one, by the old code");
    assert!(is.tries(since).is_some());
    assert!(!is.opens_to(device, &found));

    let mut ways: Vec<_> = found.iter().map(|export| password_way(export)).collect();
    assert_eq!(
        ways.iter()
            .any(|way| way.public() == town.phone.password.public()),
        guessed
    );
    ways.extend(no_ways(&town));
    let forged = forged(&town.phone, &town.ada.state, &ways);
    follows_none(&town.ada.state, &forged);
    follows_none(&town.held().await, &forged);

    // Past the server's own checks, as an app reads the log.
    let community = town.community().await;
    let ways: Vec<_> = ways.iter().collect();
    for (what, _, entry) in town.attempts(&ways).await {
        assert!(community.clone().apply(&entry).is_err(), "{what}");
    }
    for steps in forged {
        let given = Change::Account(pb::Account {
            account: town.ada.id().to_vec(),
            steps,
        });
        let entry = town.signed(&town.mallory, None, given).await;
        let mut after = community.clone();
        if after.apply(&entry).is_ok() {
            let lists = |device: &SigningKey| after.lists_device(&town.ada.id(), &device.public());
            assert!(lists(&town.ada.device) && !lists(&town.phone.device));
        }
    }
}

#[tokio::test]
async fn thief_with_root_after_removal_strong() {
    with_root_after_removal(STRONG, STRONG_SINCE, false).await;
}

/// The password is found at once in the record from before. The one since
/// takes the new code as well, which the phone never had.
#[tokio::test]
async fn thief_with_root_after_removal_weak() {
    with_root_after_removal(WEAK, WEAK_SINCE, true).await;
}

// -- While the device is on the account -----------------------------------------

/// What the phone can do to the account with keys that are no way of Ada's.
fn seizes(town: &Town) -> Vec<Signed> {
    let (thief, laptop) = (&town.phone, town.ada.device.public());
    let (next, theirs) = (entered_alone("mine"), RecoveryKey::generate());
    let recovery = theirs.signing_key();
    let mut all = vec![
        thief.draft(&thief.device, None, |draft| draft.remove(&laptop)),
        thief.draft(&thief.device, None, |draft| draft.recovery(&recovery)),
        thief.draft(&thief.device, None, |draft| draft.password(&recovery)),
    ];
    for way in &no_ways(town) {
        let (_, renews) = renewed(thief, way, &next, |draft| draft.remove(&laptop));
        let (_, brings) = renewed(thief, way, &next, |draft| draft.recovery(&recovery));
        all.extend([renews, brings]);
    }
    all
}

#[tokio::test]
async fn thief_without_root_never_owns() {
    let mut town = Town::new(STRONG).await;
    let http = Http::spread(&town.server);
    let ways = no_ways(&town);
    let ways: Vec<_> = ways.iter().collect();
    for (what, who, entry) in town.attempts(&ways).await {
        assert!(!town.takes(&who, &entry).await, "{what}");
    }
    let held = town.held().await;
    for step in seizes(&town) {
        assert!(held.apply(&step).is_err());
        let sent = send_step(
            &http,
            &town.phones,
            town.ada.id(),
            &step,
            Default::default(),
        )
        .await;
        assert!(sent.status >= 400, "{sent:?}");
    }
    assert_eq!(town.held().await.head(), held.head());
    town.is_adas().await;

    // It lets another device in, which can do no more, and both go at once.
    let (tablet, tablets) = another_at(&http, &town.phones, &mut town.phone).await;
    let prize = town.signed(&tablet, None, offer(town.mallory.id())).await;
    assert!(!town.takes(&tablet, &prize).await);
    town.ada.state = town.phone.state.clone();
    let off = [town.phone.device.public(), tablet.device.public()];
    take_off(&http, &town.token, &mut town.ada, &off, STRONG_SINCE).await;
    for token in [&town.phones, &tablets] {
        assert_eq!(me(&http, token).await, 401);
    }
    town.is_adas().await;
}

/// The server passes on what it should refuse. Bob's app takes none of it.
#[tokio::test]
async fn thief_with_root_strong_never_owns() {
    let town = Town::new(STRONG).await;
    let disk = Disk::of(&town.server).await;
    assert!(TRIES.iter().all(|try_| disk.tries(try_).is_none()));
    assert!(disk.tries(STRONG).is_some());

    let mut app = App::open(&town.server, &town.bob, moose_client::Intent::SignIn).await;
    run("the community", [&mut app], |[a]| {
        a.engine.community().is_some()
    })
    .await;
    let head = app.head();
    let community = app.engine.community().unwrap().clone();
    let ways = no_ways(&town);
    let ways: Vec<_> = ways.iter().collect();
    let attempts = town.attempts(&ways).await;
    for (what, _, entry) in &attempts {
        assert!(community.clone().apply(entry).is_err(), "{what}");
    }
    let held = town.held().await;
    let chains = seizes(&town).into_iter().map(|step| {
        assert!(held.apply(&step).is_err());
        pb::event::Event::AccountSteps(pb::Account {
            account: town.ada.id().to_vec(),
            steps: [held.signed(), vec![step]].concat(),
        })
    });
    let entries = attempts.into_iter().map(|(_, _, entry)| entry);
    let events = chains.chain(entries.map(pb::event::Event::EntryAppended));
    for event in events.collect::<Vec<_>>() {
        let event = pb::Event {
            event: Some(event),
            names: Vec::new(),
        };
        let frame = pb::ServerFrame {
            frame: Some(Frame::Event(event)),
            space: 0,
        };
        // An app may say that it can't read on.
        let now = app.clock();
        let _ = app.engine.receive(&frame.encode_to_vec(), now);
        let community = app.engine.community().unwrap();
        assert_eq!((app.head(), community.owner), (head, town.ada.id()));
        assert_eq!((community.offered_to, community.deputy), (None, None));
        assert!(community.lists_device(&town.ada.id(), &town.ada.device.public()));
    }
}

// -- After a restore --------------------------------------------------------------

/// The server is back to where the phone was on the account. The thief comes
/// first, with the password from before; then Ada opens her laptop.
#[tokio::test]
async fn thief_after_restore() {
    let mut town = Town::new(WEAK).await;
    back_up(&town.server).await;
    town.removes_the_phone(WEAK_SINCE).await;
    town.server = waited_out(put_back(town.server, true).await, 3).await;
    let http = Http::spread(&town.server);
    town.http = Http::spread(&town.server);

    let phones = session(&http, &town.phone).await;
    let mut thief = town.phone.clone();
    let (tablet, tablets) = another_at(&http, &phones, &mut thief).await;
    let (third, thirds) = come_by_password(&http, "ada", WEAK, &mut thief).await;
    let ticket = password_login(&http, "ada", WEAK).await.token();
    let ways = no_ways(&town);
    let ways: Vec<_> = ways.iter().collect();
    for (what, who, entry) in town.attempts(&ways).await {
        assert!(!town.takes(&who, &entry).await, "{what}");
    }
    assert_eq!(town.held().await.head(), thief.state.head());

    let steps = town.ada.state.signed();
    let (_, ready) = Client::login_giving(&town.server, &town.ada, steps).await;
    ready.unwrap();
    assert_eq!(town.held().await.head(), town.ada.state.head());
    for token in [&phones, &tablets, &thirds] {
        assert_eq!(me(&http, token).await, 401);
    }
    for who in [&town.phone, &tablet, &third] {
        let refused = sign_in(&http, who).await;
        assert_eq!((refused.status, refused.code()), (403, "DEVICE_REVOKED"));
    }
    let vault = http.get_as("/v1/account/vault", &ticket).await;
    assert_eq!(vault.status, 401, "{vault:?}");

    // The record is still the one from before, until Ada gives back hers.
    assert_eq!(password_login(&http, "ada", WEAK).await.status, 409);
    let token = session(&http, &town.ada).await;
    let (base, _) = vault_of(&http, &token).await;
    let back = last_renewal(&town.ada, base, &VAULT);
    let back = http.put_as("/v1/account/kept", &token, json!(back)).await;
    assert_eq!(back.status, 204, "{back:?}");
    assert_eq!(password_login(&http, "ada", WEAK).await.status, 401);
    let disk = Disk::of(&town.server).await;
    assert!(TRIES.iter().all(|try_| disk.tries(try_).is_none()));
    assert!(!disk.opens_to(&town.phone.device, &[]));

    let old = [same_key(&town.phone.password)];
    let held = town.held().await;
    let mut forged = forged(&town.phone, &held, &old);
    forged.push(thief.state.signed());
    follows_none(&held, &forged);
    let (mut bobs, _) = Client::login(&town.server, &town.bob).await;
    for steps in forged {
        let account = pb::Account {
            account: town.ada.id().to_vec(),
            steps,
        };
        let _ = bobs.give_steps(account).await;
    }
    assert_eq!(town.held().await.head(), held.head());
    town.is_adas().await;
}
