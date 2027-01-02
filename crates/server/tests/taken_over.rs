//! Members' apps after a failover to a copy that lacked what the hub took
//! last: its newest texts, and the newest changes to the encryption. Two real
//! servers on real PostgreSQL (MOOSE_TEST_DATABASE_URL), the copy cut off from
//! its hub at a moment the test chooses, and every app the client engine.

mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use common::kept::*;
use common::*;
use moose_client::{Engine, Event, Intent, Keep, Keys, Signing, ThreadRef, rich};
use moose_core::address::Host;
use moose_core::community::{FAILOVER_AFTER_SECONDS, sign_reachability};
use moose_core::identity::RecoveryKey;
use moose_server::config::NetworkConfig;
use moose_server::network::Invite;
use tokio::sync::watch;

const A: &str = "a.example";
const B: &str = "b.example";
const DOMAINS: [&str; 2] = [A, B];
const PATIENCE: Duration = Duration::from_secs(60);

struct Line {
    domain: String,
    socket: Socket,
    addr: SocketAddr,
    /// Space 0's engine, which signs in.
    home: Box<Engine>,
}

/// One device in the conversation.
struct App {
    name: &'static str,
    person: Person,
    /// In a box, as the futures of tests would fill the stack with it.
    engine: Box<Engine>,
    line: Option<Line>,
    /// Its engine's space: in space 0 that one signs in itself.
    space: u64,
    /// What it shows, as an app keeps it: by number, dropped where it is
    /// told to read again.
    shown: BTreeMap<u64, String>,
    /// The newest edit of each text and its number: read back, one comes
    /// before its text.
    edited: BTreeMap<u64, (u64, String)>,
    /// Every text it was ever told to show.
    heard: Vec<String>,
    unsent: Vec<String>,
    /// The words of edits it says were lost, and what it says of reactions.
    lost: Vec<String>,
    copied: BTreeMap<u64, u64>,
    /// The newest message told with each text.
    told: BTreeMap<String, moose_client::Message>,
    reactions: Vec<(u64, String)>,
    /// What came as new rather than as history.
    rang: Vec<String>,
    /// Where it was led, and whether it is there already, as one that gave
    /// way to the other side of a split is.
    led: Option<(String, u64, bool)>,
}

/// Erin's home is a, everybody else's b.
fn address(name: &str) -> String {
    format!("{name}@{}", if name == "erin" { A } else { B })
}

fn keys_of(person: &Person, name: &str) -> Keys {
    Keys {
        identity: SigningKey::from_seed(&person.identity.to_seed()),
        device: SigningKey::from_seed(&person.device.to_seed()),
        document: person.document_at(&address(name), 1),
        certificate: issue_device_certificate(
            &person.identity,
            person.device.public(),
            "Laptop",
            1,
        ),
    }
}

fn clock() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    now.as_millis() as u64
}

impl App {
    fn new(name: &'static str, person: Person, space: u64, intent: Intent) -> Self {
        let keys = keys_of(&person, name);
        let engine = match space {
            0 => Engine::new(keys, A, intent),
            _ => Engine::in_space(keys, A, space, intent),
        };
        let engine = engine.unwrap();
        Self {
            name,
            person,
            engine: Box::new(engine),
            line: None,
            space,
            shown: BTreeMap::new(),
            edited: BTreeMap::new(),
            heard: Vec::new(),
            unsent: Vec::new(),
            lost: Vec::new(),
            copied: BTreeMap::new(),
            told: BTreeMap::new(),
            reactions: Vec::new(),
            rang: Vec::new(),
            led: None,
        }
    }

    /// Connects to `server`, named `domain`, following its conversation there.
    async fn connect(&mut self, server: &TestServer, domain: &str) {
        self.connect_to(server.addr, domain).await;
    }

    async fn connect_to(&mut self, addr: std::net::SocketAddr, domain: &str) {
        self.engine.disconnected();
        let url = format!("ws://{addr}/v1/gateway");
        let (socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let home = Engine::new(keys_of(&self.person, self.name), domain, Intent::SignIn);
        self.line = Some(Line {
            domain: domain.into(),
            socket,
            addr,
            home: Box::new(home.unwrap()),
        });
    }

    fn leave(&mut self) {
        self.line = None;
        self.engine.disconnected();
    }

    fn take(&mut self, event: Event) {
        match event {
            Event::Message(m) => {
                self.heard.push(m.text.clone());
                if !m.history {
                    self.rang.push(m.text.clone());
                }
                if m.kind == rich::Kind::Text {
                    self.told.insert(m.text.clone(), (*m).clone());
                }
                match m.kind {
                    rich::Kind::Text => {
                        let mut text = m.text.clone();
                        if let Some((_, edited)) = self.edited.get(&m.id) {
                            text.clone_from(edited);
                            self.told.insert(text.clone(), (*m).clone());
                        }
                        self.shown.insert(m.id, text);
                    }
                    rich::Kind::Edit { target } => {
                        let newest = self.edited.get(&target);
                        if newest.is_some_and(|(id, _)| *id > m.id) {
                            return;
                        }
                        self.edited.insert(target, (m.id, m.text.clone()));
                        let of = self.told.values().find(|t| t.id == target).cloned();
                        self.told.extend(of.map(|of| (m.text.clone(), of)));
                        self.shown.insert(target, m.text);
                    }
                    rich::Kind::Deletion { target } => {
                        self.shown.remove(&target);
                    }
                    rich::Kind::Reaction { target, emoji, .. } => {
                        self.reactions.push((target, emoji))
                    }
                    rich::Kind::PostState { .. } | rich::Kind::Vote { .. } => {}
                }
            }
            Event::MessageDeleted { id, .. } => {
                self.shown.remove(&id);
            }
            Event::Failed {
                unsent, message, ..
            } => {
                eprintln!("{}: {message}", self.name);
                self.unsent.extend(unsent.map(|u| u.text.body));
            }
            Event::ChangeLost { message } => {
                eprintln!("{}: {message}", self.name);
                if message.contains("Reactions") {
                    self.lost.push(message);
                }
            }
            Event::EditRefused { edit, .. } => self.lost.push(edit.edit.body),
            Event::ReadAnew => self.clear(),
            Event::Superseded { domain, space } => {
                self.clear();
                self.led = Some((domain, space, true));
            }
            Event::Moved { domain, space } => self.led = Some((domain, space, false)),
            Event::CopiedThrough {
                channel,
                id: Some(id),
                ..
            } => {
                self.copied.insert(channel, id);
                self.engine.copied_through_kept(channel);
            }
            _ => {}
        }
    }

    fn clear(&mut self) {
        self.shown.clear();
        self.edited.clear();
        self.told.clear();
        self.reactions.clear();
    }

    async fn turn(&mut self) {
        let Some(mut line) = self.line.take() else {
            return;
        };
        loop {
            let mut quiet = true;
            let (home, signed_in) = match self.space {
                0 => (vec![], vec![]),
                _ => line.home.take(),
            };
            if signed_in
                .iter()
                .any(|e| matches!(e, Event::SignedIn { .. }))
            {
                self.engine.open_space(clock());
            }
            let (own, events) = self.engine.take();
            let _: Keep = self.engine.take_keep();
            for event in events {
                self.take(event);
            }
            for frame in home.into_iter().chain(own) {
                quiet = false;
                if let Err(e) = line.socket.send(WsMessage::Binary(frame.into())).await {
                    return self.again(line, e).await;
                }
            }
            for (_, frame) in self.engine.take_sealed() {
                quiet = false;
                let url = format!("http://{}/v1/sealed", line.addr);
                let post = reqwest::Client::new().post(url).body(frame).send();
                let answer = post.await.unwrap().bytes().await.unwrap();
                self.engine.receive(&answer, clock()).unwrap();
            }
            if quiet {
                break;
            }
        }
        let wait = Duration::from_millis(5);
        let message = tokio::time::timeout(wait, line.socket.next()).await;
        let message = match message {
            Ok(Some(Err(e))) => return self.again(line, e).await,
            Ok(None) => return self.again(line, "closed").await,
            Ok(Some(Ok(m))) => Some(m),
            Err(_) => None,
        };
        if let Some(WsMessage::Binary(bytes)) = message {
            let space = pb::ServerFrame::decode(bytes.as_ref()).unwrap().space;
            let to = if space == 0 && self.space != 0 {
                &mut *line.home
            } else {
                &mut *self.engine
            };
            to.receive(&bytes, clock()).unwrap();
        }
        for engine in [&mut line.home, &mut self.engine] {
            if engine.next_wakeup().is_some_and(|at| at <= clock()) {
                engine.tick(clock());
            }
        }
        self.line = Some(line);
    }

    /// Connects again as an app does, its connection having ended.
    async fn again(&mut self, line: Line, why: impl std::fmt::Display) {
        eprintln!("{} connects to {} again: {why}", self.name, line.domain);
        self.connect_to(line.addr, &line.domain).await;
    }

    fn say(&mut self, channel: u64, body: &str) {
        self.engine.send_text(channel, body, clock());
    }

    /// Says `body` in the thread that the message saying `root` starts.
    fn say_in(&mut self, channel: u64, root: &str, body: &str) {
        let of = &self.told[root];
        let thread = ThreadRef {
            id: of.id,
            hash: of.hash,
        };
        self.engine
            .send_placed(channel, Some(thread), "", body, vec![], clock());
    }

    fn content(&mut self, channel: u64, kind: pb::content::Kind) {
        let content = pb::Content { kind: Some(kind) };
        self.engine.send_content(channel, content, None, clock());
    }

    /// Edits the message that says `old`.
    fn edit(&mut self, channel: u64, old: &str, new: &str) {
        let of = &self.told[old];
        let edit = pb::Edit {
            target: of.id,
            target_ref: of.reference.to_vec(),
            body: new.into(),
            ..Default::default()
        };
        self.content(channel, pb::content::Kind::Edit(edit));
    }

    fn react(&mut self, channel: u64, to: &str, emoji: &str) {
        let of = &self.told[to];
        let reaction = pb::Reaction {
            target: of.id,
            target_ref: of.reference.to_vec(),
            emoji: emoji.into(),
            ..Default::default()
        };
        self.content(channel, pb::content::Kind::Reaction(reaction));
    }

    fn reply(&mut self, channel: u64, to: &str, body: &str) {
        let of = &self.told[to];
        let text = pb::Text {
            body: body.into(),
            reply_to: of.id.to_be_bytes().to_vec(),
            reply_ref: of.reference.to_vec(),
            ..Default::default()
        };
        self.content(channel, pb::content::Kind::Text(text));
    }

    fn delete(&mut self, channel: u64, text: &str) {
        let of = &self.told[text];
        let named = [(of.id, of.reference)];
        self.engine
            .delete_message(channel, &named, None, Signing::Never, clock());
    }

    fn shows(&self, body: &str) -> usize {
        self.shown.values().filter(|b| *b == body).count()
    }
}

async fn run<const N: usize>(
    what: &str,
    mut apps: [&mut App; N],
    done: impl AsyncFn(&[&mut App; N]) -> bool,
) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while !done(&apps).await {
        if tokio::time::Instant::now() >= deadline {
            for app in &apps {
                eprintln!(
                    "{}: shows {:?}, unsent {:?}",
                    app.name, app.shown, app.unsent
                );
            }
            panic!("not in time: {what}");
        }
        for app in &mut apps {
            app.turn().await;
        }
    }
}

/// Everybody says a word and everybody shows it, once.
async fn all_talk<const N: usize>(when: &str, channel: u64, mut apps: [&mut App; N]) {
    let mut words = Vec::new();
    for app in &mut apps {
        let word = format!("{} {when}", app.name);
        app.say(channel, &word);
        words.push(word);
    }
    run(&format!("all heard {when}"), apps, async |apps| {
        let hears = |app: &&mut App| words.iter().all(|w| app.shows(w) == 1);
        apps.iter().all(hears)
    })
    .await;
}

/// Five people in a conversation on a, all homed at b, which keeps a copy.
/// The servers reach each other only while the test lets them.
struct Setting {
    servers: Vec<TestServer>,
    cut: watch::Sender<bool>,
    /// The conversation's space at each server.
    spaces: [u64; 2],
    /// Which of them is the hub.
    hub: usize,
    channel: u64,
    alice: App,
    bob: App,
    carol: App,
    dave: App,
    /// Away from the start.
    erin: App,
}

async fn count(server: &TestServer, space: u64, what: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(what.to_owned()))
        .bind(space as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

const COMMITS: &str = "SELECT count(*) FROM group_commits WHERE space = $1";
const TEXTS: &str = "SELECT count(*) FROM messages WHERE space = $1 AND NOT control";
const HEAD: &str = "SELECT coalesce(max(sequence), -1) FROM governance_log WHERE space = $1";
const NEWEST: &str = "SELECT coalesce(max(id), 0) FROM messages WHERE space = $1";

impl Setting {
    async fn new() -> Self {
        Self::of(pb::SpaceKind::Group).await
    }

    async fn of(kind: pb::SpaceKind) -> Self {
        let links = [(B, A), (A, B)];
        let (servers, cut) = servers_linking_with(&DOMAINS, &links, |i, started, c| {
            c.bots = true;
            c.group_mode = moose_core::encryption::GroupMode::Shared;
            // A server keeps a community for those of its network only.
            c.network_every = Duration::from_millis(500);
            c.network = (kind == pb::SpaceKind::Community).then(|| match i {
                0 => NetworkConfig::Keep([Host::parse(B).unwrap()].into()),
                _ => NetworkConfig::Join(Invite {
                    id: started[0].app.server.public(),
                    keeper: Host::parse(A).unwrap(),
                }),
            });
        })
        .await;
        let a = &servers[0];
        let names = ["alice", "bob", "carol", "dave", "erin"];
        let people: Vec<Person> = names.iter().map(|_| Person::new()).collect();
        let document = people[0].document_at(&address("alice"), 1);
        let (mut client, _) = Client::login_with(a, &people[0], document).await;
        make_home_account(a, &people[0], "alice").await;
        let code = |name: &str| format!("for-{name}").into_bytes();
        let invitees = names.iter().zip(&people).skip(1);
        // A server's own is its space 0.
        let community = kind == pb::SpaceKind::Community;
        let space = if community {
            0
        } else {
            client.create_space(kind).await.unwrap()
        };
        let start = if community {
            Intent::Found {
                claim_token: a.claim_token.clone().unwrap(),
                name: "Friends".into(),
                invite_code: code("all"),
            }
        } else {
            Intent::Start {
                kind: pb::SpaceKind::Group,
                name: "chat".into(),
                timer: 0,
                invitees: invitees.map(|(n, p)| (p.id(), code(n))).collect(),
            }
        };
        let invites = if community { 1 } else { 4 };
        let mut apps: Vec<App> = Vec::new();
        for (name, person) in names.into_iter().zip(people) {
            let intent = if apps.is_empty() {
                start.clone()
            } else {
                Intent::Join {
                    invite_code: code(if community { "all" } else { name }),
                }
            };
            // Her app may have to make one of the invites again.
            if let [alice] = &mut apps[..] {
                run("the invites to stand", [alice], async |apps| {
                    let c = apps[0].engine.community();
                    c.is_some_and(|c| c.invites.len() == invites)
                })
                .await;
            }
            let mut app = App::new(name, person, space, intent);
            app.connect(a, A).await;
            apps.push(app);
            let deadline = tokio::time::Instant::now() + PATIENCE;
            while apps.last().unwrap().engine.text_channels().is_empty() {
                assert!(tokio::time::Instant::now() < deadline, "{name} not in");
                for app in &mut apps {
                    app.turn().await;
                }
            }
        }
        let [mut alice, mut bob, mut carol, mut dave, mut erin] =
            <[App; 5]>::try_from(apps).ok().unwrap();
        let channel = alice.engine.text_channels()[0].0;
        let all = [&mut alice, &mut bob, &mut carol, &mut dave, &mut erin];
        all_talk("before", channel, all).await;
        erin.leave();
        if community {
            // While servers keep copies, no invite may be for anyone.
            let person = &alice.person;
            let hash = {
                let c = alice.engine.community().unwrap();
                c.invites.keys().next().unwrap().to_vec()
            };
            let revoke = Change::RevokeInvite(pb::RevokeInvite { code_hash: hash });
            let copies = Change::ReplicaSet(pb::ReplicaSet {
                add: vec![B.into()],
                homes: pb::ReplicaHomes::Off as i32,
                ..Default::default()
            });
            let second = Change::CreateChannel(pb::CreateChannel {
                name: "second".into(),
                kind: pb::ChannelKind::Text as i32,
                ..Default::default()
            });
            for change in [revoke, copies, second] {
                client.space = space;
                let entry = client.entry(&person.identity, change).await;
                client.submit(entry).await.unwrap();
            }
            let all = [&mut alice, &mut bob, &mut carol, &mut dave];
            run("the second channel", all, async |apps| {
                apps.iter().all(|a| a.engine.text_channels().len() == 2)
            })
            .await;
            let second = alice.engine.text_channels();
            let second = second.iter().find(|c| c.0 != channel).unwrap().0;
            let all = [&mut alice, &mut bob, &mut carol, &mut dave];
            all_talk("there before", second, all).await;
        }
        let b = &servers[1];
        let mut bob_at_b = at_home(b, &bob.person, &address("bob")).await;
        let root = alice.engine.root_hash().unwrap();
        if community {
            let kept =
                "SELECT EXISTS (SELECT 1 FROM spaces WHERE replica AND copied_at IS NOT NULL)";
            until("the community's copy to be complete", || async {
                sqlx::query_scalar::<_, bool>(kept)
                    .fetch_one(&b.pool)
                    .await
                    .unwrap()
            })
            .await;
        }
        let copy = until_kept(&mut bob_at_b, A, space, &root).await;
        let mut s = Self {
            servers,
            cut,
            spaces: [space, copy],
            hub: 0,
            channel,
            alice,
            bob,
            carol,
            dave,
            erin,
        };
        s.level().await;
        s
    }

    fn at_hub(&self) -> (&TestServer, u64) {
        (&self.servers[self.hub], self.spaces[self.hub])
    }

    fn at_copy(&self) -> (&TestServer, u64) {
        (&self.servers[1 - self.hub], self.spaces[1 - self.hub])
    }

    /// Waits until the copy holds all the hub does.
    async fn level(&mut self) {
        let ((hub, space), (other, copy)) = (self.at_hub(), self.at_copy());
        until("the copy to hold all of it", || async {
            for what in [COMMITS, TEXTS, HEAD, NEWEST] {
                if count(hub, space, what).await != count(other, copy, what).await {
                    return false;
                }
            }
            true
        })
        .await;
    }

    /// Alice removes `member`, the copy hearing so first if `heard`.
    async fn remove(&mut self, member: PublicKey, heard: bool) {
        let (hub, space) = self.at_hub();
        let person = &self.alice.person;
        let document = person.document_at(&address("alice"), 1);
        let (mut client, _) = Client::login_with(hub, person, document).await;
        if space != 0 {
            client.open_space(space).await.unwrap();
        }
        let kick = Change::Kick(pb::Kick {
            member: member.to_vec(),
            ..Default::default()
        });
        let entry = client.entry(&person.identity, kick).await;
        client.submit(entry).await.unwrap();
        if heard {
            self.level().await;
            self.cut.send_replace(true);
        }
    }

    /// Dave is removed (once he is, Carol), and the change of the group's keys
    /// that follows is made with Alice's and Bob's apps at the hub alone.
    /// The copy hears of the removal only if `heard`.
    async fn part(&mut self, heard: bool) {
        let first = self.hub == 0;
        self.dave.leave();
        self.carol.leave();
        let gone = if first { &self.dave } else { &self.carol };
        let gone = gone.person.id();
        self.level().await;
        if !heard {
            self.cut.send_replace(true);
        }
        let commits = count(self.at_copy().0, self.at_copy().1, COMMITS).await;
        self.remove(gone, heard).await;
        let (hub, space) = (&self.servers[self.hub], self.spaces[self.hub]);
        let both = [&mut self.alice, &mut self.bob];
        run("the group to go on at the hub", both, async |_| {
            count(hub, space, COMMITS).await > commits
        })
        .await;
        assert_eq!(
            count(self.at_copy().0, self.at_copy().1, COMMITS).await,
            commits
        );
    }

    async fn out_of_reach(&self) {
        let (other, copy) = self.at_copy();
        until("the hub to be out of reach", || async {
            sqlx::query_scalar::<_, bool>(
                "SELECT coalesce(hub_unreachable_since < now() - interval '1 second', false)
                 FROM spaces WHERE id = $1",
            )
            .bind(copy as i64)
            .fetch_one(&other.pool)
            .await
            .unwrap()
        })
        .await;
    }

    /// Fails over to the copy with a client that knows only what the copy
    /// holds.
    async fn fail_over(&mut self) {
        self.out_of_reach().await;
        let (other, copy) = self.at_copy();
        // Of a community's members only its owner may.
        let by = if self.spaces[0] == 0 {
            &self.alice
        } else {
            &self.bob
        };
        let person = &by.person;
        let document = person.document_at(&address(by.name), 1);
        let (mut client, _) = Client::login_with(other, person, document).await;
        client.open_space(copy).await.unwrap();
        let log = client.entries().await.unwrap();
        let state = Community::replay(&log).unwrap();
        let at = now();
        let hub = Host::parse(DOMAINS[self.hub]).unwrap();
        let since = at - FAILOVER_AFTER_SECONDS;
        let report = sign_reachability(&person.identity, &state, &hub, since, at);
        let moved = Change::HubMove(pb::HubMove {
            space: copy,
            to_domain: DOMAINS[1 - self.hub].into(),
            reason: pb::MoveReason::Failover as i32,
            base_sequence: state.head_sequence,
            reachability: vec![report],
        });
        let entry = client.entry(&person.identity, moved).await;
        client.submit(entry).await.unwrap();
        self.hub = 1 - self.hub;
    }

    /// The hub that failed is back, and hears that the conversation went on.
    async fn comes_back(&mut self) {
        let ((hub, space), (old, before)) = (self.at_hub(), self.at_copy());
        // As if the failover took its 15 minutes: the old hub refuses one
        // whose signer wrote there meanwhile.
        for sql in [
            "UPDATE messages SET server_time = server_time - 3600",
            "UPDATE governance_log SET appended_at = appended_at - interval '1 hour'",
            "UPDATE deleted_sends SET server_time = server_time - 3600",
        ] {
            sqlx::query(sql).execute(&old.pool).await.unwrap();
        }
        self.cut.send_replace(false);
        sqlx::query("UPDATE failover_notices SET next_at = now()")
            .execute(&hub.pool)
            .await
            .unwrap();
        let end =
            "SELECT entry FROM governance_log WHERE space = $1 ORDER BY sequence DESC LIMIT 1";
        until("the old hub to hear of it", || async {
            let mut ends: Vec<Vec<u8>> = Vec::new();
            for (server, space) in [(hub, space), (old, before)] {
                let end = sqlx::query_scalar(end).bind(space as i64);
                ends.push(end.fetch_one(&server.pool).await.unwrap());
            }
            // One whose log had gone on keeps it, and says which side won.
            let gave_way =
                "SELECT EXISTS (SELECT 1 FROM spaces WHERE id = $1 AND superseded IS NOT NULL)
                    OR EXISTS (SELECT 1 FROM founding_superseded WHERE space = $1)";
            let gave_way: bool = sqlx::query_scalar(gave_way)
                .bind(before as i64)
                .fetch_one(&old.pool)
                .await
                .unwrap();
            ends[0] == ends[1] || gave_way
        })
        .await;
    }
}

/// `app` reads at the old hub that the conversation went on, and follows.
async fn follow(app: &mut App, servers: &[TestServer], hub: usize) {
    if app.line.is_none() {
        app.connect(&servers[1 - hub], DOMAINS[1 - hub]).await;
    }
    led(app, servers, hub).await;
}

/// `app` is told where the conversation went on, and goes there.
async fn led(app: &mut App, servers: &[TestServer], hub: usize) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while app.led.is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{} not led on",
            app.name
        );
        app.turn().await;
    }
    let (domain, space, there) = app.led.take().unwrap();
    assert_eq!(domain, DOMAINS[hub]);
    if !there {
        app.engine.move_to(&domain, space).unwrap();
    }
    app.space = space;
    app.connect(&servers[hub], &domain).await;
}

/// `apps` show the same, `expected` among it, each once.
async fn all_show<const N: usize>(expected: &[&str], apps: [&mut App; N]) {
    run("all to show the same", apps, async |apps| {
        apps.iter()
            .all(|a| expected.iter().all(|e| a.shows(e) == 1) && a.shown == apps[0].shown)
    })
    .await;
}

fn is_member(app: &App, who: &App) -> bool {
    let c = app.engine.community().unwrap();
    c.is_member(&who.person.id())
}

/// The hub's copy lacks the last change of the group's keys, and `texts` sent
/// since. Carol, who was away, makes that change at the new hub; the two whose
/// apps made it at the old one hold other keys for the same step.
async fn goes_on_as_one(texts: bool) {
    let mut s = Box::pin(Setting::new()).await;
    s.part(true).await;
    let channel = s.channel;
    let copied = count(s.at_copy().0, s.at_copy().1, NEWEST).await as u64;
    if texts {
        s.alice.say(channel, "lost");
        s.bob.say(channel, "lost too");
        let both = [&mut s.alice, &mut s.bob];
        all_show(&["lost", "lost too"], both).await;
    }
    s.fail_over().await;
    s.comes_back().await;
    let (servers, copy) = (&s.servers, s.spaces[1]);
    let commits = count(&servers[1], copy, COMMITS).await;
    follow(&mut s.carol, servers, 1).await;
    s.carol.say(channel, "first here");
    all_show(&["first here"], [&mut s.carol]).await;
    assert_eq!(count(&servers[1], copy, COMMITS).await, commits + 1);
    s.alice.rang.clear();
    follow(&mut s.alice, servers, 1).await;
    follow(&mut s.bob, servers, 1).await;
    let all = [&mut s.alice, &mut s.bob, &mut s.carol];
    all_talk("after", channel, all).await;
    let all = [&mut s.alice, &mut s.bob, &mut s.carol];
    let expected: &[&str] = if texts {
        &["alice before", "first here", "lost", "lost too"]
    } else {
        &["alice before", "first here"]
    };
    all_show(expected, all).await;
    for app in [&s.alice, &s.bob, &s.carol] {
        assert!(!is_member(app, &s.dave));
        assert_eq!(app.unsent, [""; 0], "{}", app.name);
        let told = app.copied[&channel];
        // The newest text copied, control messages after it left out.
        assert!(
            told >= app.told["alice before"].id && told <= copied,
            "{told} {copied}"
        );
    }
    // What was read before doesn't come as new.
    assert!(!s.alice.rang.iter().any(|t| t.ends_with(" before")));
}

#[tokio::test]
async fn a_group_that_went_on_at_the_failed_hub_comes_together_again() {
    goes_on_as_one(false).await;
}

#[tokio::test]
async fn texts_the_copy_lacked_are_sent_again_and_read_by_all() {
    goes_on_as_one(true).await;
}

/// What was done at the failed hub to messages the copy has, and lacks, and
/// what waits to be sent there, each lands on its own message or nowhere:
/// Bob's reaction to a text that the copy lacks lands where `again`, its
/// writer's app having sent it again before his comes.
async fn changes_land(again: bool) {
    let mut s = Box::pin(Setting::new()).await;
    let channel = s.channel;
    s.alice.say(channel, "deleted early");
    let both = [&mut s.alice, &mut s.bob, &mut s.carol];
    all_show(&["deleted early"], both).await;
    s.alice.delete(channel, "deleted early");
    run("it to go", [&mut s.alice, &mut s.bob], async |apps| {
        apps.iter().all(|a| a.shows("deleted early") == 0)
    })
    .await;
    s.part(true).await;
    for text in ["wrong", "regretted", "answered"] {
        s.alice.say(channel, text);
    }
    let both = [&mut s.alice, &mut s.bob];
    all_show(&["wrong", "regretted", "answered"], both).await;
    s.alice.edit(channel, "wrong", "right");
    s.alice.delete(channel, "regretted");
    s.alice.delete(channel, "alice before");
    s.bob.edit(channel, "bob before", "bob edited");
    s.bob.react(channel, "carol before", "A");
    s.bob.react(channel, "answered", "B");
    s.bob.reply(channel, "answered", "the answer");
    run("them to land", [&mut s.alice, &mut s.bob], async |apps| {
        apps.iter().all(|a| {
            let gone = ["wrong", "regretted", "alice before", "bob before"];
            gone.iter().all(|t| a.shows(t) == 0)
                && a.shows("right") == 1
                && a.shows("bob edited") == 1
                && a.shows("the answer") == 1
                && a.reactions.len() == 2
        })
    })
    .await;
    // Written while the hub is away.
    s.bob.leave();
    s.bob.reply(channel, "dave before", "to dave");
    s.bob.react(channel, "right", "C");
    s.bob.edit(channel, "bob edited", "bob edited twice");
    s.fail_over().await;
    s.comes_back().await;
    let servers = &s.servers;
    follow(&mut s.carol, servers, 1).await;
    // Take the numbers the lost ones had.
    for text in ["one", "two", "three", "four"] {
        s.carol.say(channel, text);
    }
    all_show(&["one", "two", "three", "four"], [&mut s.carol]).await;
    let reactions = |s: &String| s.contains("Reactions");
    if again {
        follow(&mut s.alice, servers, 1).await;
        all_show(&["right"], [&mut s.alice, &mut s.carol]).await;
        follow(&mut s.bob, servers, 1).await;
    } else {
        follow(&mut s.bob, servers, 1).await;
        let told = async |apps: &[&mut App; 2]| apps[0].lost.iter().any(reactions);
        run("bob to be told", [&mut s.bob, &mut s.carol], told).await;
        follow(&mut s.alice, servers, 1).await;
    }
    let all = [&mut s.alice, &mut s.bob, &mut s.carol];
    all_talk("after", channel, all).await;
    let all = [&mut s.alice, &mut s.bob, &mut s.carol];
    let expected = [
        "right",
        "answered",
        "the answer",
        "to dave",
        "bob edited twice",
        "carol before",
        "dave before",
        "one",
        "two",
        "three",
        "four",
    ];
    all_show(&expected, all).await;
    for app in [&s.alice, &s.bob, &s.carol] {
        for gone in [
            "regretted",
            "alice before",
            "deleted early",
            "wrong",
            "bob before",
        ] {
            assert_eq!(app.shows(gone), 0, "{} shows {gone}", app.name);
        }
        // Of those that had gone out before, another of his devices may have
        // changed them since.
        let right = (app.told["right"].id, "C".to_owned());
        let expected = Vec::from_iter(again.then_some(right));
        assert_eq!(app.reactions, expected, "{}", app.name);
        let to = |text: &str| app.told[text].reply_to;
        assert_eq!(to("to dave"), Some(app.told["dave before"].id));
        // What it answers has another number, known where it is there again.
        let answered = again.then(|| app.told["answered"].id);
        assert_eq!(to("the answer"), answered, "{}", app.name);
    }
    assert_eq!(s.bob.lost.iter().filter(|s| reactions(s)).count(), 1);
    assert!(s.alice.lost.is_empty() && s.carol.lost.is_empty());
}

#[tokio::test]
async fn changes_to_messages_land_on_their_own_and_nothing_deleted_comes_back() {
    changes_land(false).await;
}

#[tokio::test]
async fn a_reaction_that_waited_lands_on_its_message_sent_again() {
    changes_land(true).await;
}

/// The app that fails over holds a removal the copy never heard of, and so
/// does another; one that was away doesn't.
#[tokio::test]
async fn an_app_that_knows_more_than_the_copy_fails_over_to_it() {
    let mut s = Box::pin(Setting::new()).await;
    s.part(false).await;
    let channel = s.channel;
    s.alice.say(channel, "lost");
    all_show(&["lost"], [&mut s.alice, &mut s.bob]).await;
    s.out_of_reach().await;
    let (servers, copy) = (&s.servers, s.spaces[1]);
    // Alice's app reads the copy meanwhile.
    for app in [&mut s.alice, &mut s.bob] {
        app.engine.read_at(B, copy).unwrap();
        app.connect(&servers[1], B).await;
    }
    let since = clock() - FAILOVER_AFTER_SECONDS * 1000;
    let asked = tokio::time::Instant::now() + PATIENCE;
    while !s.bob.engine.fail_over(since, clock()) {
        assert!(tokio::time::Instant::now() < asked, "it can't ask");
        s.bob.turn().await;
        s.alice.turn().await;
    }
    led(&mut s.bob, servers, 1).await;
    led(&mut s.alice, servers, 1).await;
    s.hub = 1;
    let both = [&mut s.alice, &mut s.bob];
    all_talk("after", channel, both).await;
    s.comes_back().await;
    let servers = &s.servers;
    follow(&mut s.carol, servers, 1).await;
    let all = [&mut s.alice, &mut s.bob, &mut s.carol];
    all_talk("at last", channel, all).await;
    let all = [&mut s.alice, &mut s.bob, &mut s.carol];
    all_show(&["alice before", "lost", "alice after"], all).await;
    for app in [&s.alice, &s.bob, &s.carol] {
        assert!(!is_member(app, &s.dave), "{} has Dave back", app.name);
        assert_eq!(app.unsent, [""; 0], "{}", app.name);
    }
}

/// The hub fails, its copy takes over; then that fails and the first takes
/// over again. One who was away all the time comes last.
#[tokio::test]
async fn two_failovers_end_in_one_group_also_for_who_was_away() {
    let mut s = Box::pin(Setting::new()).await;
    let channel = s.channel;
    s.part(true).await;
    s.alice.say(channel, "lost once");
    all_show(&["lost once"], [&mut s.alice, &mut s.bob]).await;
    // Erin's app writes there too, and is closed before it hears more.
    s.erin.connect(&s.servers[0], A).await;
    all_show(&["lost once"], [&mut s.erin]).await;
    for text in ["erin lost", "erin wrong", "erin regretted"] {
        s.erin.say(channel, text);
    }
    let all = [&mut s.alice, &mut s.bob, &mut s.erin];
    all_show(&["erin lost", "erin wrong", "erin regretted"], all).await;
    s.erin.edit(channel, "erin wrong", "erin right");
    s.erin.edit(channel, "erin before", "erin edited");
    s.erin.delete(channel, "erin regretted");
    s.erin.reply(channel, "alice before", "erin answers");
    let written = ["erin right", "erin edited", "erin answers"];
    let all = [&mut s.alice, &mut s.bob, &mut s.erin];
    all_show(&written, all).await;
    s.alice.delete(channel, "alice before");
    let all = [&mut s.alice, &mut s.bob, &mut s.erin];
    run("it to go", all, async |apps| {
        apps.iter()
            .all(|a| a.shows("alice before") == 0 && a.shows("erin regretted") == 0)
    })
    .await;
    s.erin.leave();
    let state = s.erin.engine.snapshot();
    s.fail_over().await;
    s.comes_back().await;
    let servers = &s.servers;
    follow(&mut s.carol, servers, 1).await;
    follow(&mut s.alice, servers, 1).await;
    follow(&mut s.bob, servers, 1).await;
    let all = [&mut s.alice, &mut s.bob, &mut s.carol];
    all_talk("between", channel, all).await;
    // Erin's home keeps a copy of it as it is now.
    let mut erin_at_a = at_home(&s.servers[0], &s.erin.person, &address("erin")).await;
    let root = s.alice.engine.root_hash().unwrap();
    s.spaces[0] = until_kept(&mut erin_at_a, B, s.spaces[1], &root).await;
    s.part(true).await;
    s.bob.say(channel, "lost later");
    all_show(&["lost later", "lost once"], [&mut s.alice, &mut s.bob]).await;
    // The next failover is a week later.
    for server in &s.servers {
        sqlx::query("UPDATE governance_log SET appended_at = appended_at - interval '8 days'")
            .execute(&server.pool)
            .await
            .unwrap();
    }
    s.fail_over().await;
    s.comes_back().await;
    let servers = &s.servers;
    follow(&mut s.alice, servers, 0).await;
    follow(&mut s.bob, servers, 0).await;
    // Hers is led from one to the next.
    *s.erin.engine = Engine::restore(&state, A).unwrap();
    s.erin.connect(&servers[0], A).await;
    led(&mut s.erin, servers, 1).await;
    led(&mut s.erin, servers, 0).await;
    let all = [&mut s.alice, &mut s.bob, &mut s.erin];
    all_talk("after", channel, all).await;
    let all = [&mut s.alice, &mut s.bob, &mut s.erin];
    let expected = [
        "lost once",
        "alice between",
        "lost later",
        "erin lost",
        "erin right",
        "erin before",
        "erin answers",
    ];
    all_show(&expected, all).await;
    // She may have changed it on another device since.
    assert_eq!(s.erin.lost, ["erin edited"]);
    for app in [&s.alice, &s.bob, &s.erin] {
        for gone in [
            "erin edited",
            "erin wrong",
            "erin regretted",
            "alice before",
        ] {
            assert_eq!(app.shows(gone), 0, "{} shows {gone}", app.name);
        }
        assert!(!is_member(app, &s.dave) && !is_member(app, &s.carol));
        assert_eq!(app.unsent, [""; 0], "{}", app.name);
    }
}

/// Two channels whose readers share one group, and a thread in each.
#[tokio::test]
async fn a_community_with_threads_comes_together_in_every_channel() {
    let mut s = Box::pin(Setting::of(pb::SpaceKind::Community)).await;
    let channel = s.channel;
    let second = s.alice.engine.text_channels();
    let second = second.iter().find(|c| c.0 != channel).unwrap().0;
    s.part(true).await;
    s.alice.say(channel, "lost");
    s.bob.say(second, "lost there");
    let both = [&mut s.alice, &mut s.bob];
    all_show(&["lost", "lost there"], both).await;
    s.alice.say_in(channel, "bob before", "lost in a thread");
    s.bob.say_in(second, "lost there", "below a lost one");
    let both = [&mut s.alice, &mut s.bob];
    all_show(&["lost in a thread", "below a lost one"], both).await;
    s.fail_over().await;
    s.comes_back().await;
    let servers = &s.servers;
    follow(&mut s.carol, servers, 1).await;
    for text in ["one", "two", "three", "four", "five"] {
        s.carol.say(second, text);
    }
    all_show(&["one", "five"], [&mut s.carol]).await;
    follow(&mut s.alice, servers, 1).await;
    follow(&mut s.bob, servers, 1).await;
    for (in_channel, when) in [(channel, "after"), (second, "there after")] {
        let all = [&mut s.alice, &mut s.bob, &mut s.carol];
        all_talk(when, in_channel, all).await;
    }
    for app in [&mut s.alice, &mut s.bob, &mut s.carol] {
        let root = app.told["bob before"].id;
        app.engine.load_thread(channel, root, 0);
    }
    let all = [&mut s.alice, &mut s.bob, &mut s.carol];
    all_show(&["lost", "lost there", "lost in a thread"], all).await;
    for app in [&s.alice, &s.bob, &s.carol] {
        // The message it answered has another number and hash now.
        assert_eq!(app.shows("below a lost one"), 0);
        let told = app.told["lost in a thread"].thread.map(|t| t.id);
        assert_eq!(told, Some(app.told["bob before"].id));
        let gone: &[&str] = match app.name {
            "bob" => &["below a lost one"],
            _ => &[],
        };
        assert_eq!(app.unsent, gone, "{}", app.name);
    }
}

/// The copy hears of a text and of its deletion at once, so it holds neither
/// the text nor that it was sent; and its sender never heard that it was.
#[tokio::test]
async fn a_text_deleted_before_its_sender_heard_that_it_was_sent_stays_gone() {
    let mut s = Box::pin(Setting::of(pb::SpaceKind::Community)).await;
    let channel = s.channel;
    s.cut.send_replace(true);
    let (hub, space) = (&s.servers[s.hub], s.spaces[s.hub]);
    let before = count(hub, space, TEXTS).await;
    s.carol.say(channel, "unheard");
    let deadline = tokio::time::Instant::now() + PATIENCE;
    let mut sent = false;
    while count(hub, space, TEXTS).await == before {
        assert!(tokio::time::Instant::now() < deadline, "not stored");
        let line = s.carol.line.as_mut().unwrap();
        for frame in s.carol.engine.take().0 {
            let asked = pb::ClientFrame::decode(frame.as_slice()).unwrap().request;
            sent |= matches!(asked, Some(pb::client_frame::Request::SendMessage(_)));
            let frame = WsMessage::Binary(frame.into());
            line.socket.send(frame).await.unwrap();
        }
        // Her text may wait for the answer to what she asked before it.
        let next = tokio::time::timeout(Duration::from_millis(5), line.socket.next());
        if !sent && let Ok(Some(Ok(WsMessage::Binary(bytes)))) = next.await {
            s.carol.engine.receive(&bytes, clock()).unwrap();
        }
    }
    s.carol.leave();
    all_show(&["unheard"], [&mut s.alice, &mut s.bob]).await;
    let id = s.alice.told["unheard"].id;
    let deletion = Change::DeleteMessage(pb::DeleteMessage {
        channel,
        message_id: id.to_be_bytes().to_vec(),
    });
    assert!(s.alice.engine.change(deletion, clock()));
    run("it to go", [&mut s.alice, &mut s.bob], async |apps| {
        apps.iter().all(|a| a.shows("unheard") == 0)
    })
    .await;
    s.cut.send_replace(false);
    s.level().await;
    s.cut.send_replace(true);
    s.fail_over().await;
    s.comes_back().await;
    let servers = &s.servers;
    follow(&mut s.alice, servers, 1).await;
    follow(&mut s.carol, servers, 1).await;
    let all = [&mut s.alice, &mut s.carol];
    all_talk("after", channel, all).await;
    for app in [&s.alice, &s.carol] {
        assert_eq!(app.shows("unheard"), 0, "{} shows it", app.name);
    }
    assert_eq!(s.carol.unsent, ["unheard"]);
}

/// Until a server has all of a conversation once, it takes none over: what it
/// doesn't show yet isn't lost.
#[tokio::test]
async fn a_copy_still_being_filled_takes_no_conversation_over() {
    let s = Box::pin(Setting::new()).await;
    s.cut.send_replace(true);
    s.out_of_reach().await;
    let (server, copy) = (&s.servers[1], s.spaces[1]);
    let bob = &s.bob.person;
    for complete in [false, true] {
        let set = "UPDATE spaces SET copied_at = CASE WHEN $2 THEN now() END WHERE id = $1";
        let set = sqlx::query(set).bind(copy as i64).bind(complete);
        set.execute(&server.pool).await.unwrap();
        let document = bob.document_at(&address("bob"), 1);
        let (mut client, _) = Client::login_with(server, bob, document).await;
        let mut taken = false;
        if client.open_space(copy).await.is_ok() {
            let log = client.entries().await.unwrap();
            let state = Community::replay(&log).unwrap();
            let (at, hub) = (now(), Host::parse(A).unwrap());
            let since = at - FAILOVER_AFTER_SECONDS;
            let report = sign_reachability(&bob.identity, &state, &hub, since, at);
            let moved = Change::HubMove(pb::HubMove {
                space: copy,
                to_domain: B.into(),
                reason: pb::MoveReason::Failover as i32,
                base_sequence: state.head_sequence,
                reachability: vec![report],
            });
            let entry = client.entry(&bob.identity, moved).await;
            taken = client.submit(entry).await.is_ok();
        }
        assert_eq!(taken, complete);
    }
}

/// A server that took a community over keeps it under a number of its own.
/// All that makes it a community goes on there: webhooks post, texts and
/// deletions go without their sender's name, and only voice channels hold
/// calls.
#[tokio::test]
async fn a_community_taken_over_keeps_webhooks_sealed_sending_and_voice_channels() {
    use base64::Engine as _;
    use sha2::Digest as _;
    let mut s = Box::pin(Setting::of(pb::SpaceKind::Community)).await;
    let channel = s.channel;
    for app in [&mut s.alice, &mut s.bob, &mut s.carol] {
        app.engine.set_sealed_sending(true);
    }
    let token = b"the webhook's token";
    let webhook = Change::CreateWebhook(pb::CreateWebhook {
        channel,
        name: "CI".into(),
        token_hash: sha2::Sha256::digest(token).to_vec(),
        ..Default::default()
    });
    let voice = Change::CreateChannel(pb::CreateChannel {
        name: "lounge".into(),
        kind: pb::ChannelKind::Voice as i32,
        ..Default::default()
    });
    for change in [webhook, voice] {
        assert!(s.alice.engine.change(change, clock()));
    }
    let all = [&mut s.alice, &mut s.bob, &mut s.carol, &mut s.dave];
    run("the webhook and the voice channel", all, async |apps| {
        apps.iter().all(|a| {
            let c = a.engine.community().unwrap();
            // Beside the two it was founded with and the second one.
            c.webhooks.len() == 1 && c.channels.len() == 4
        })
    })
    .await;
    let c = s.alice.engine.community().unwrap();
    let webhook = *c.webhooks.keys().next().unwrap();
    let voice = moose_core::community::ChannelKind::Voice;
    let voice = c.channels.iter().rfind(|(_, c)| c.kind == voice);
    let voice = *voice.unwrap().0;
    s.level().await;
    s.cut.send_replace(true);
    s.fail_over().await;
    s.comes_back().await;
    let servers = &s.servers;
    follow(&mut s.alice, servers, 1).await;
    follow(&mut s.bob, servers, 1).await;
    follow(&mut s.carol, servers, 1).await;
    let (hub, space) = s.at_hub();
    assert_ne!(space, 0);
    let before = count(hub, space, NEWEST).await;

    // A post is passed on by one app, and shown as the webhook's by all.
    let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token);
    let url = format!("http://{}/v1/hooks/{webhook}/{key}", hub.addr);
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        // Until an app has asked for posts here, there is nobody to pass on.
        let post = reqwest::Client::new().post(&url);
        let post = post.header("content-type", "application/json");
        let answer = post.body(r#"{"content":"build failed"}"#).send().await;
        let status = answer.unwrap().status();
        if status.is_success() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{status}");
        for app in [&mut s.alice, &mut s.bob, &mut s.carol] {
            app.turn().await;
        }
    }
    let all = [&mut s.alice, &mut s.bob, &mut s.carol];
    all_show(&["build failed"], all).await;
    for app in [&s.alice, &s.bob, &s.carol] {
        assert_eq!(app.told["build failed"].webhook, Some(webhook));
    }

    // Who wrote what, and who deleted it, is not for the server to know.
    for app in [&mut s.alice, &mut s.bob, &mut s.carol] {
        let body = format!("{} was here", app.name);
        app.say(channel, &body);
    }
    let texts = ["alice was here", "bob was here", "carol was here"];
    all_show(&texts, [&mut s.alice, &mut s.bob, &mut s.carol]).await;
    s.bob.delete(channel, "bob was here");
    let all = [&mut s.alice, &mut s.bob, &mut s.carol];
    run("the deletion", all, async |apps| {
        apps.iter().all(|a| a.shows("bob was here") == 0)
    })
    .await;
    let (hub, space) = s.at_hub();
    let named = format!(
        "SELECT count(*) FROM messages
         WHERE space = $1 AND id > {before} AND NOT control AND sender_device <> ''"
    );
    // The post's relayer is named: they answer for it.
    let named = count(hub, space, &named).await;
    let since =
        format!("SELECT count(*) FROM messages WHERE space = $1 AND id > {before} AND NOT control");
    let since = count(hub, space, &since).await;
    eprintln!("since the failover {since} rows, {named} of them with their sender");
    assert!(named <= 1);
    assert!(since > named);

    // A call is held in the voice channel and in no other.
    for (at, here) in [(channel, false), (voice, true)] {
        s.bob.engine.join_call(at, B, clock());
        let (_, events) = s.bob.engine.take();
        let refused = events.iter().any(
            |e| matches!(e, Event::Failed { message, .. } if message == "There's no call here."),
        );
        assert_eq!(refused, !here);
    }
}

/// Two tabs of one device came back after both closed as it joined. Each asks
/// for the keys of what was said before, and the app that takes that on closes
/// before it answers.
#[tokio::test(flavor = "multi_thread")]
async fn both_tabs_of_a_device_get_the_keys_though_who_was_to_answer_closed() {
    let (servers, _cut) = servers_linking(&DOMAINS, &[(B, A), (A, B)]).await;
    let a = &servers[0];
    let people: Vec<Person> = (0..2).map(|_| Person::new()).collect();
    let document = people[0].document_at(&address("alice"), 1);
    let (mut client, _) = Client::login_with(a, &people[0], document).await;
    make_home_account(a, &people[0], "alice").await;
    let space = client.create_space(pb::SpaceKind::Group).await.unwrap();
    let start = Intent::Start {
        kind: pb::SpaceKind::Group,
        name: "chat".into(),
        timer: 0,
        invitees: vec![(people[1].id(), b"for-bob".to_vec())],
    };
    let mut people = people.into_iter();
    let mut alice = App::new("alice", people.next().unwrap(), space, start);
    alice.connect(a, A).await;
    run("the group", [&mut alice], async |apps| {
        !apps[0].engine.text_channels().is_empty()
    })
    .await;
    let channel = alice.engine.text_channels()[0].0;
    alice.say(channel, "first");
    run("first", [&mut alice], async |apps| {
        apps[0].shows("first") == 1
    })
    .await;

    let person = people.next().unwrap();
    let seeds = (person.identity.to_seed(), person.device.to_seed());
    let recovery = person.recovery.to_display();
    let invite_code = b"for-bob".to_vec();
    let mut bob = App::new("bob", person, space, Intent::Join { invite_code });
    bob.connect(a, A).await;
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while bob.engine.text_channels().is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "bob isn't in");
        bob.turn().await;
        alice.turn().await;
    }
    let state = bob.engine.snapshot();
    drop(bob);
    let mut tabs: Vec<App> = (0..2)
        .map(|_| {
            let person = Person {
                identity: SigningKey::from_seed(&seeds.0),
                device: SigningKey::from_seed(&seeds.1),
                recovery: RecoveryKey::parse(&recovery).unwrap(),
            };
            let mut tab = App::new("bob", person, space, Intent::SignIn);
            *tab.engine = Engine::restore(&state, A).unwrap();
            tab
        })
        .collect();
    let hers = alice.engine.snapshot();
    alice.leave();
    *alice.engine = Engine::restore(&hers, A).unwrap();
    for tab in &mut tabs {
        tab.connect(a, A).await;
    }
    alice.connect(a, A).await;
    let [one, two] = &mut tabs[..] else { panic!() };
    let mut claims = 0;
    while claims < 2 {
        assert!(tokio::time::Instant::now() < deadline, "{claims} claims");
        one.turn().await;
        two.turn().await;
        let (frames, _) = alice.engine.take();
        let line = alice.line.as_mut().unwrap();
        for frame in frames {
            let asked = pb::ClientFrame::decode(frame.as_slice()).unwrap().request;
            let claim = pb::client_frame::Request::ClaimKeyringRequest;
            claims += usize::from(asked.is_some_and(|asked| {
                std::mem::discriminant(&asked) == std::mem::discriminant(&claim(Default::default()))
            }));
            let frame = WsMessage::Binary(frame.into());
            line.socket.send(frame).await.unwrap();
        }
        if claims < 2 {
            alice.turn().await;
        }
    }
    // The server takes them in.
    tokio::time::sleep(Duration::from_millis(300)).await;
    alice.leave();
    *alice.engine = Engine::restore(&hers, A).unwrap();
    alice.connect(a, A).await;
    run("both show it", [&mut alice, one, two], async |apps| {
        apps[1..].iter().all(|tab| tab.shows("first") == 1)
    })
    .await;
    one.say(channel, "of one");
    two.say(channel, "of the other");
    all_show(&["of one", "of the other"], [&mut alice, one, two]).await;
}

/// Bob removes Carol and Dave just before the server fails, and may remove
/// nobody at the one that took over. Alice, who may, is told of both: she
/// removes Carol, who is out for everybody, and keeps Dave, which is never
/// asked again and changes nothing.
#[tokio::test]
async fn a_removal_a_failover_undid_is_made_again_or_left_by_who_is_told_of_it() {
    use moose_core::permissions::Permissions;
    let mut s = Box::pin(Setting::of(pb::SpaceKind::Community)).await;
    let (bob, carol, dave) = (s.bob.person.id(), s.carol.person.id(), s.dave.person.id());
    let role = Change::CreateRole(pb::CreateRole {
        name: "helpers".into(),
        permissions: Permissions::KICK_MEMBERS.0,
        ..Default::default()
    });
    assert!(s.alice.engine.change(role, clock()));
    let helpers = |app: &App| {
        let mut roles = app.engine.community().unwrap().roles.iter();
        // Its name is sealed in the log.
        let kicks = Permissions::KICK_MEMBERS;
        roles
            .find(|(_, r)| r.permissions == kicks)
            .map(|(id, _)| *id)
    };
    let made = async |apps: &[&mut App; 2]| apps.iter().all(|a| helpers(a).is_some());
    run("the role", [&mut s.alice, &mut s.bob], made).await;
    let roles = |roles: Vec<u64>| {
        Change::SetMemberRoles(pb::SetMemberRoles {
            member: bob.to_vec(),
            roles,
        })
    };
    let given = roles(vec![helpers(&s.alice).unwrap()]);
    assert!(s.alice.engine.change(given, clock()));
    run("bob to have it", [&mut s.alice, &mut s.bob], async |apps| {
        let has = |a: &&mut App| !a.engine.community().unwrap().members[&bob].roles.is_empty();
        apps.iter().all(has)
    })
    .await;
    s.carol.leave();
    s.dave.leave();
    s.level().await;
    s.cut.send_replace(true);
    for member in [carol, dave] {
        let kick = Change::Kick(pb::Kick {
            member: member.to_vec(),
            ..Default::default()
        });
        assert!(s.bob.engine.change(kick, clock()));
        run("them to go", [&mut s.alice, &mut s.bob], async |apps| {
            let c = |a: &&mut App| a.engine.community().unwrap().is_member(&member);
            !apps.iter().any(c)
        })
        .await;
    }
    s.alice.leave();
    s.bob.leave();
    s.fail_over().await;
    // Before anybody there hears of the removals.
    let (hub, space) = s.at_hub();
    let document = s.alice.person.document_at(&address("alice"), 1);
    let (mut client, _) = Client::login_with(hub, &s.alice.person, document).await;
    client.open_space(space).await.unwrap();
    let taken = client.entry(&s.alice.person.identity, roles(vec![])).await;
    client.submit(taken).await.unwrap();
    s.comes_back().await;
    let servers = &s.servers;
    for app in [&mut s.alice, &mut s.bob, &mut s.erin] {
        follow(app, servers, 1).await;
    }
    let all = [&mut s.alice, &mut s.bob, &mut s.erin];
    run("alice to be told", all, async |apps| {
        apps[0].engine.left_open().len() == 2
    })
    .await;
    let open = s.alice.engine.left_open();
    let of = |who: PublicKey| {
        let about = |l: &&moose_client::LeftOpen| {
            let takes = l.takes.as_ref().unwrap();
            takes.what == moose_client::Taking::Member && takes.member.as_ref().unwrap().0 == who
        };
        let found = open.iter().find(about).unwrap();
        assert_eq!(found.by, bob);
        found.id.clone()
    };
    let (remove, keep) = (of(carol), of(dave));
    for app in [&s.alice, &s.bob, &s.erin] {
        let c = app.engine.community().unwrap();
        assert!(c.is_member(&carol) && c.is_member(&dave), "{}", app.name);
    }
    // Who may not remove anybody is asked nothing.
    assert!(s.bob.engine.left_open().is_empty() && s.erin.engine.left_open().is_empty());
    let (hub, space) = s.at_hub();
    let before = count(hub, space, HEAD).await;

    s.alice.engine.let_be(&keep);
    let left = |app: &App| Vec::from_iter(app.engine.left_open().into_iter().map(|l| l.id));
    assert_eq!(left(&s.alice), std::slice::from_ref(&remove));
    assert!(s.alice.engine.take_again(&remove, clock()));
    let all = [&mut s.alice, &mut s.bob, &mut s.erin];
    run("carol to be out for all", all, async |apps| {
        apps.iter().all(|a| {
            let c = a.engine.community().unwrap();
            !c.is_member(&carol) && c.is_member(&dave)
        })
    })
    .await;
    assert!(left(&s.alice).is_empty());

    // Nor is she asked once her app starts again, and nobody else went.
    let saved = s.alice.engine.snapshot();
    s.alice.leave();
    *s.alice.engine = Engine::restore(&saved, B).unwrap();
    s.alice.connect(&s.servers[1], B).await;
    let channel = s.channel;
    let all = [&mut s.alice, &mut s.bob, &mut s.erin];
    all_talk("after", channel, all).await;
    assert!(left(&s.alice).is_empty());
    let (hub, space) = s.at_hub();
    assert_eq!(count(hub, space, HEAD).await, before + 1);
    let c = s.erin.engine.community().unwrap();
    assert!(!c.is_member(&carol) && c.is_member(&dave));
}
