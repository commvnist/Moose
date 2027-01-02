//! The steps of an account at every way by which they come to the server: who
//! may bring them, dated when, and what becomes of a device that they take
//! off, also where the server was put back to a backup in between.
//!
//! Set MOOSE_TEST_DATABASE_URL as for the gateway tests.

mod common;
#[path = "steps/dates.rs"]
mod dates;
#[path = "steps/removed.rs"]
mod removed;
#[path = "steps/restored.rs"]
mod restored;
#[path = "steps/rules.rs"]
mod rules;
#[path = "steps/ticket.rs"]
mod ticket;

use common::home::*;
use common::restore::{back_up, put_back, waited_out};
use common::*;
use moose_server::community::Failure;
use serde_json::{Value, json};

const CODE: &[u8] = b"welcome";

/// A community whose owner is connected, and which has an invite.
struct Here {
    server: TestServer,
    /// Whose requests come from many networks.
    http: Http,
    owner: Person,
    root: Vec<u8>,
}

/// What became of something sent: done, or refused with a code.
type Done = Result<(), String>;

fn refused(code: &str) -> Done {
    Err(code.to_string())
}

fn by_gateway<T>(result: Result<T, pb::Error>) -> Done {
    let named = |e: pb::Error| code(&e).as_str_name().to_string();
    let short = |name: String| name.trim_start_matches("ERROR_CODE_").to_string();
    result.map(|_| ()).map_err(|e| short(named(e)))
}

fn by_http(reply: HttpReply) -> Done {
    match reply.status {
        200..=299 => Ok(()),
        _ => Err(reply.code().to_string()),
    }
}

/// A step that only adds a device to `person`'s account.
fn more(draft: StepDraft, person: &Person) -> StepDraft {
    adding(draft, &SigningKey::generate(), "another", &person.secrets)
}

/// `account` with `more` after what it holds.
fn followed_by(person: &Person, more: &[Signed]) -> pb::Account {
    let mut account = person.account();
    account.steps.extend_from_slice(more);
    account
}

impl Here {
    async fn new() -> Self {
        Self::with(|_| {}).await
    }

    async fn with(configure: impl FnOnce(&mut Config)) -> Self {
        let (server, owner, mut client) = founded_with(|c| {
            c.behind_proxy = true;
            configure(c);
        })
        .await;
        let entry = client.entry(owner.signer(), invite(CODE)).await;
        client.submit(entry).await.unwrap();
        let root = entry_hash(&client.entries().await.unwrap()[0]).to_vec();
        Self {
            http: Http::spread(&server),
            server,
            owner,
            root,
        }
    }

    /// Who uses the account at a connection of their own.
    async fn client(&self, person: &Person) -> Client {
        Client::login(&self.server, person).await.0
    }

    /// `person` is in the community from now on.
    async fn joins(&self, person: &Person) {
        let mut client = self.client(person).await;
        let entry = client.entry(person.signer(), join(person, CODE)).await;
        client.submit(entry).await.unwrap();
    }

    /// Somebody new in the community with an account.
    async fn member(&self) -> Person {
        let person = Person::new();
        self.joins(&person).await;
        person
    }

    /// Somebody new in the community who registered as `name` with the
    /// password "pw", at the laptop and at the phone that they let in, both
    /// signed in. The community's log knows both.
    async fn at_two(&self, name: &str) -> AtTwo {
        let (mut laptop, token) = register(&self.http, name, "pw", invited(CODE)).await;
        let (phone, phones) = another_at(&self.http, &token, &mut laptop).await;
        self.joins(&laptop).await;
        AtTwo {
            laptop,
            token,
            phone,
            phones,
        }
    }

    /// The community's log learns where `person`'s account is by now.
    async fn logged(&self, person: &Person) {
        let mut client = self.client(person).await;
        let entry = client.entry(person.signer(), person.steps()).await;
        client.submit(entry).await.unwrap();
    }

    /// Hands in an entry that says `change`, signed by `person`'s device, as
    /// that device does where it is connected.
    async fn submits(&self, person: &Person, change: Change) -> Done {
        let entry = self.signed(person, change).await;
        self.hands_in(person, &entry, None).await
    }

    /// The same, where `by` gives it back to the server.
    async fn relays(&self, by: &Person, person: &Person, change: Change) -> Done {
        let entry = self.signed(person, change).await;
        let head = self.server.app.community.head().await.unwrap();
        let relay = vouch(by, &self.root, head.sequence + 1, &entry);
        self.hands_in(by, &entry, Some(relay)).await
    }

    async fn signed(&self, person: &Person, change: Change) -> Signed {
        let head = self.server.app.community.head().await.unwrap();
        let before = Some(head.hash.try_into().unwrap());
        sign_entry(person.signer(), head.sequence + 1, before, now(), change)
    }

    async fn hands_in(&self, by: &Person, entry: &Signed, relay: Option<pb::Relay>) -> Done {
        let log = &self.server.app.community;
        let (id, device) = (by.id(), by.device.public());
        let taken = log.submit(
            &id,
            &device,
            entry,
            &[],
            "",
            relay.as_ref(),
            None,
            None,
            now(),
        );
        match taken.await {
            Ok(_) => Ok(()),
            Err(Failure::Refused(e)) => {
                let name = e.code.as_str_name();
                Err(name.trim_start_matches("ERROR_CODE_").to_string())
            }
            Err(e) => panic!("{e:?}"),
        }
    }

    async fn held(&self, person: &Person) -> AccountState {
        let held = chain_held(&self.server.pool, &person.id()).await;
        held.expect("the server holds the account")
    }

    /// Notes that the server was put back to a backup `days` ago, and lost
    /// nothing that its log would wait for.
    async fn was_put_back(&self, days: u64) {
        self.was_put_back_to(days, None).await;
    }

    /// The same, to a backup made at `backup`.
    async fn was_put_back_to(&self, days: u64, backup: Option<u64>) {
        let mark = json!({
            "at": now() - days * 24 * 60 * 60 - 60,
            "backup": backup,
            "went_back": true,
            "steps_moved": true,
        });
        sqlx::query(
            "INSERT INTO server_settings (name, value) VALUES ('restored', $1)
             ON CONFLICT (name) DO UPDATE SET value = $1",
        )
        .bind(mark.to_string().into_bytes())
        .execute(&self.server.pool)
        .await
        .unwrap();
    }
}

/// Somebody signed in at two devices.
struct AtTwo {
    laptop: Person,
    token: String,
    /// The same person at the phone.
    phone: Person,
    phones: String,
}

impl AtTwo {
    fn phone_key(&self) -> PublicKey {
        self.phone.device.public()
    }
}

/// The ways by which one step comes to an account that is here.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Door {
    /// `POST /v1/account/steps`.
    Steps,
    /// Another member's app gives it, which learned of it somewhere.
    Give,
    /// It comes along as the device signs in at the gateway.
    SignIn,
    /// In the community's log, whose member it is.
    Entry,
    /// With whoever joins the community.
    Join,
}

const DOORS: [Door; 5] = [
    Door::Steps,
    Door::Give,
    Door::SignIn,
    Door::Entry,
    Door::Join,
];

impl Here {
    /// What the server says to a step of somebody new at each door. They have
    /// a laptop, which signs, and a phone since `since`, and `step` makes it.
    /// Refused, it changes nothing.
    async fn at_each_door(
        &self,
        since: u64,
        step: impl Fn(&Person, &Person) -> Signed,
    ) -> Vec<(Door, Done)> {
        let bob = self.member().await;
        let mut all = Vec::new();
        for door in DOORS {
            let mut laptop = Person::at(since);
            let phone = laptop.another_device();
            laptop.at = now();
            account_for(&self.server.pool, &laptop).await;
            if door != Door::Join {
                self.joins(&laptop).await;
            }
            let step = step(&laptop, &phone);
            let done = self.brought(door, &bob, &laptop, &step).await;
            let held = self.held(&laptop).await;
            let more = usize::from(done.is_ok());
            let before = laptop.state.steps().len();
            assert_eq!(held.steps().len(), before + more, "{door:?}: {done:?}");
            all.push((door, done));
        }
        all
    }

    async fn brought(&self, door: Door, bob: &Person, person: &Person, step: &Signed) -> Done {
        let account = followed_by(person, std::slice::from_ref(step));
        match door {
            Door::Steps => {
                let token = session(&self.http, person).await;
                let body = pb::AccountStep::decode(step.body.as_slice()).unwrap();
                let adds = { body.add.iter() }.map(|add| PublicKey::from_bytes(&add.key).unwrap());
                let adds: Vec<_> = adds.collect();
                let sealed = sealed_to(person, &adds);
                by_http(send_step(&self.http, &token, person.id(), step, sealed).await)
            }
            Door::Give => by_gateway(self.client(bob).await.give_steps(account).await),
            Door::SignIn => {
                let steps = account.steps;
                by_gateway(Client::login_giving(&self.server, person, steps).await.1)
            }
            Door::Entry => self.submits(person, Change::Account(account)).await,
            Door::Join => {
                let join = Change::Join(pb::Join {
                    sealed_name: sealed_name(),
                    invite_code: CODE.to_vec(),
                    steps: account.steps,
                    ..Default::default()
                });
                self.submits(person, join).await
            }
        }
    }
}

/// That each of `all` was refused with `code`. A log says of all steps that
/// don't hold that it refuses the entry.
fn each_refused(all: Vec<(Door, Done)>, code: &str) {
    for (door, done) in all {
        assert_eq!(done, door.refused(code), "{door:?}");
    }
}

impl Door {
    fn refused(self, code: &str) -> Done {
        match self {
            Door::Entry | Door::Join => refused("ENTRY_REFUSED"),
            _ => refused(code),
        }
    }
}

/// That each of `all` ended as `expected`.
fn each(all: Vec<(Door, Done)>, expected: Done) {
    for (door, done) in all {
        assert_eq!(done, expected, "{door:?}");
    }
}
