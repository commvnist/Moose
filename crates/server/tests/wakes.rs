//! Waking devices for messages (design 0011): a device's `SetWake`, the
//! wakes a stored message makes from its mentions and the device's level,
//! and their way to the device's home, which pushes; against real servers
//! on real PostgreSQL (MOOSE_TEST_DATABASE_URL) and a stand-in push
//! service that decrypts what it receives.

mod common;

use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes128Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::kept::*;
use common::*;
use hkdf::Hkdf;
use moose_core::encryption::GroupMode;
use moose_server::community::{MayMention, Mentioner};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

// -- A stand-in push service and a browser's keys -------------------------------

async fn push_service() -> (String, mpsc::UnboundedReceiver<Vec<u8>>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let app = axum::Router::new().fallback(move |body: axum::body::Bytes| {
        let tx = tx.clone();
        async move {
            let _ = tx.send(body.to_vec());
            axum::http::StatusCode::CREATED
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/push"), rx)
}

struct Browser {
    secret: p256::SecretKey,
    auth: [u8; 16],
    pushes: mpsc::UnboundedReceiver<Vec<u8>>,
}

impl Browser {
    fn public(&self) -> Vec<u8> {
        self.secret
            .public_key()
            .to_encoded_point(false)
            .as_bytes()
            .to_vec()
    }

    /// The next push's plaintext, as JSON, within 10 seconds.
    async fn next(&mut self) -> Value {
        let body = tokio::time::timeout(Duration::from_secs(10), self.pushes.recv())
            .await
            .expect("a push within 10 seconds")
            .unwrap();
        let (salt, rest) = body.split_at(16);
        let (sender, sealed) = rest[5..].split_at(65);
        let sender = p256::PublicKey::from_sec1_bytes(sender).unwrap();
        let shared =
            p256::ecdh::diffie_hellman(self.secret.to_nonzero_scalar(), sender.as_affine());
        let mut info = b"WebPush: info\0".to_vec();
        info.extend_from_slice(&self.public());
        info.extend_from_slice(sender.to_encoded_point(false).as_bytes());
        let mut ikm = [0u8; 32];
        Hkdf::<Sha256>::new(Some(&self.auth), shared.raw_secret_bytes())
            .expand(&info, &mut ikm)
            .unwrap();
        let prk = Hkdf::<Sha256>::new(Some(salt), &ikm);
        let (mut cek, mut nonce) = ([0u8; 16], [0u8; 12]);
        prk.expand(b"Content-Encoding: aes128gcm\0", &mut cek)
            .unwrap();
        prk.expand(b"Content-Encoding: nonce\0", &mut nonce)
            .unwrap();
        let mut plain = Aes128Gcm::new(&cek.into())
            .decrypt(Nonce::from_slice(&nonce), sealed)
            .unwrap();
        plain.pop();
        serde_json::from_slice(String::from_utf8(plain).unwrap().trim_end().as_bytes()).unwrap()
    }

    /// No push within 2 seconds.
    async fn none(&mut self) {
        if let Ok(Some(_)) = tokio::time::timeout(Duration::from_secs(2), self.pushes.recv()).await
        {
            panic!("an unexpected push");
        }
    }
}

/// Gives `name`, a home account at `home`, a session with a push
/// subscription to a fresh stand-in push service; its browser and a new
/// wake token.
async fn subscribed(home: &TestServer, name: &str) -> (Browser, Vec<u8>) {
    let session: [u8; 32] = moose_server::random_bytes();
    sqlx::query(
        "INSERT INTO account_sessions (token_hash, name, expires_at) VALUES ($1, $2, now() + interval '1 day')",
    )
    .bind(Sha256::digest(session).as_slice())
    .bind(name)
    .execute(&home.pool)
    .await
    .unwrap();
    let (endpoint, pushes) = push_service().await;
    let browser = Browser {
        secret: p256::SecretKey::random(&mut rand_core::OsRng),
        auth: moose_server::random_bytes(),
        pushes,
    };
    let http = reqwest::Client::new();
    let base = format!("http://{}", home.addr);
    let status = http
        .put(format!("{base}/v1/push/subscription"))
        .bearer_auth(B64.encode(session))
        .json(&json!({ "endpoint": endpoint, "p256dh": B64.encode(browser.public()), "auth": B64.encode(browser.auth) }))
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, 204);
    let made: Value = http
        .post(format!("{base}/v1/push/tokens"))
        .bearer_auth(B64.encode(session))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    (
        browser,
        B64.decode(made["token"].as_str().unwrap()).unwrap(),
    )
}

// -- Gateway helpers -------------------------------------------------------------

async fn set_wake(
    client: &mut Client,
    token: &[u8],
    level: pb::WakeLevel,
) -> Result<(), pb::Error> {
    client
        .request(Request::SetWake(pb::SetWake {
            token: token.to_vec(),
            level: level as i32,
            channels: Vec::new(),
            threads: Vec::new(),
        }))
        .await
        .map(|_| ())
}

async fn change(client: &mut Client, author: &Person, change: Change) -> u64 {
    let entry = client.entry(&author.identity, change).await;
    client.submit(entry).await.unwrap().sequence
}

async fn send(client: &mut Client, channel: u64, epoch: u64, wake: Option<pb::Wake>) {
    let reply = client
        .request(Request::SendMessage(pb::SendMessage {
            channel,
            epoch,
            envelope: vec![1, 2, 3],
            wake,
            delete_tag: moose_core::deletion::tag(&[1; 32]).to_vec(),
            ..Default::default()
        }))
        .await
        .unwrap();
    assert!(matches!(reply, Reply::MessageAccepted(_)), "{reply:?}");
}

fn mention(who: &Person) -> Option<pb::Wake> {
    Some(pb::Wake {
        identities: vec![who.id().to_vec()],
        ..Default::default()
    })
}

/// A community on one server, which is everyone's home: Bea owns it, and
/// Erin and Carol joined; `general` has a group; Erin's device has a
/// push subscription and asked for wakes at `level`, then went offline.
struct Community {
    server: TestServer,
    bea: Person,
    erin: Person,
    at_bea: Client,
    at_carol: Client,
    erin_browser: Browser,
    erin_token: Vec<u8>,
    general: u64,
    epoch: u64,
}

async fn community(level: pb::WakeLevel) -> Community {
    community_with(level, |_| {}).await
}

async fn community_with(level: pb::WakeLevel, more: impl FnOnce(&mut Config)) -> Community {
    let (server, bea, mut at_bea) = founded_with(|c| {
        c.push_any_endpoint = true;
        c.group_mode = GroupMode::PerChannel;
        more(c);
    })
    .await;
    change(&mut at_bea, &bea, invite(b"welcome")).await;
    let (erin, carol) = (Person::new(), Person::new());
    // Erin's home is this server, as her address says.
    let erin_document = erin.document_at(&format!("erin@{DOMAIN}"), 1);
    let (mut at_erin, _) = Client::login_with(&server, &erin, erin_document.clone()).await;
    let joined = Change::Join(pb::Join {
        invite_code: b"welcome".to_vec(),
        identity_document: Some(erin_document),
        ..Default::default()
    });
    change(&mut at_erin, &erin, joined).await;
    let (mut at_carol, _) = Client::login(&server, &carol).await;
    change(&mut at_carol, &carol, join(&carol, b"welcome")).await;
    let general = change(
        &mut at_bea,
        &bea,
        Change::CreateChannel(pb::CreateChannel {
            name: "general".into(),
            ..Default::default()
        }),
    )
    .await;
    let epoch = start_group(&mut at_bea, &bea, general).await;
    make_home_account(&server, &erin, "erin").await;
    let (erin_browser, erin_token) = subscribed(&server, "erin").await;
    set_wake(&mut at_erin, &erin_token, level).await.unwrap();
    drop(at_erin);
    // The connection is gone once the server says Erin is offline.
    until("Erin's connection closing", || {
        let app = server.app.clone();
        let device = erin.device.public();
        async move { !app.events.is_connected(0, &device) }
    })
    .await;
    Community {
        server,
        bea,
        erin,
        at_bea,
        at_carol,
        erin_browser,
        erin_token,
        general,
        epoch,
    }
}

/// The same, where silence ends a connection after `idle`, once all is set
/// up: on a busy machine that alone takes longer.
async fn community_idling(idle: Duration) -> Community {
    let mut c = community_with(pb::WakeLevel::Mentions, within(1)).await;
    c.server = c.server.restart_with(|c| c.idle_timeout = idle).await;
    c.at_bea = Client::login(&c.server, &c.bea).await.0;
    c
}

// -- Tests -----------------------------------------------------------------------

#[tokio::test]
async fn a_mention_wakes_an_offline_device_and_a_plain_message_does_not() {
    let mut c = community(pb::WakeLevel::Mentions).await;
    send(&mut c.at_bea, c.general, c.epoch, None).await;
    c.erin_browser.none().await;
    send(&mut c.at_bea, c.general, c.epoch, mention(&c.erin)).await;
    let push = c.erin_browser.next().await;
    assert_eq!(push["k"], "mention");
    assert_eq!(
        push["t"],
        B64.encode(&c.erin_token[..8]),
        "the token's id names this server"
    );
    // A mention of someone else wakes no one.
    send(&mut c.at_carol, c.general, c.epoch, mention(&c.bea)).await;
    c.erin_browser.none().await;
}

#[tokio::test]
async fn at_level_all_every_message_wakes_but_one_that_shows_nothing() {
    let mut c = community(pb::WakeLevel::All).await;
    let quiet = pb::SendMessage {
        channel: c.general,
        epoch: c.epoch,
        envelope: vec![1, 2, 3],
        quiet: true,
        ..Default::default()
    };
    c.at_bea.request(Request::SendMessage(quiet)).await.unwrap();
    c.erin_browser.none().await;
    send(&mut c.at_bea, c.general, c.epoch, None).await;
    assert_eq!(c.erin_browser.next().await["k"], "all");
}

async fn set_quiet(server: &TestServer, quiet: bool) {
    let until = if quiet { "'infinity'" } else { "NULL" };
    let set = format!("UPDATE home_accounts SET quiet_until = {until} WHERE name = 'erin'");
    let set = sqlx::query(sqlx::AssertSqlSafe(set));
    set.execute(&server.pool).await.unwrap();
}

/// One held back doesn't count as a wake: the first message once the quiet
/// time is over wakes the device at once.
#[tokio::test]
async fn the_first_message_after_a_quiet_time_wakes_at_once() {
    let mut c = community(pb::WakeLevel::Mentions).await;
    set_quiet(&c.server, true).await;
    send(&mut c.at_bea, c.general, c.epoch, mention(&c.erin)).await;
    c.erin_browser.none().await;
    set_quiet(&c.server, false).await;
    send(&mut c.at_bea, c.general, c.epoch, mention(&c.erin)).await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
}

/// Another server isn't told that its wake was held back, and asks for none
/// for 30 seconds after: the home wakes the device then, once.
#[tokio::test]
async fn a_device_whose_wake_from_elsewhere_was_held_back_is_woken_once_it_may_be_again() {
    let mut c = community(pb::WakeLevel::Mentions).await;
    let http = reqwest::Client::new();
    let wake = async || {
        let url = format!("http://{}/v1/push/wake", c.server.addr);
        let token = B64.encode(&c.erin_token);
        let body = json!({ "wakes": [{ "token": token, "kind": "mention" }] });
        let answer = http.post(url).json(&body).send().await.unwrap();
        assert_eq!(answer.json::<Value>().await.unwrap(), json!({ "gone": [] }));
    };
    set_quiet(&c.server, true).await;
    wake().await;
    wake().await;
    set_quiet(&c.server, false).await;
    c.erin_browser.none().await;
    tokio::time::sleep(Duration::from_secs(23)).await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    c.erin_browser.none().await;
}

/// A message sent with no sender wakes those it names only as far as its
/// token pays for, and those who asked for every message.
#[tokio::test]
async fn a_message_with_no_sender_wakes_whom_its_token_pays_for() {
    let all = Some(pb::Wake {
        everyone: true,
        ..Default::default()
    });
    for (level, may, named, wakes) in [
        (pb::WakeLevel::Mentions, MayMention::NoOne, None, None),
        (pb::WakeLevel::All, MayMention::NoOne, None, Some("all")),
        (
            pb::WakeLevel::Mentions,
            MayMention::Named,
            None,
            Some("mention"),
        ),
        (
            pb::WakeLevel::Mentions,
            MayMention::Named,
            all.clone(),
            None,
        ),
        (
            pb::WakeLevel::Mentions,
            MayMention::Everyone,
            all,
            Some("mention"),
        ),
    ] {
        let mut c = community(level).await;
        let sent = pb::SendMessage {
            channel: c.general,
            epoch: c.epoch,
            envelope: vec![1, 2, 3],
            wake: named.or_else(|| mention(&c.erin)),
            ..Default::default()
        };
        // As `/v1/sealed` does once it stored one.
        let app = &c.server.app;
        moose_server::push::after_message(app, &app.community, Mentioner::Sealed(may), &sent, 0)
            .await;
        match wakes {
            None => c.erin_browser.none().await,
            Some(kind) => assert_eq!(c.erin_browser.next().await["k"], kind),
        }
    }
}

/// What someone sends from one device wakes none of their others.
#[tokio::test]
async fn a_message_wakes_no_device_of_its_sender_s() {
    let mut c = community(pb::WakeLevel::All).await;
    let sent = pb::SendMessage {
        channel: c.general,
        epoch: c.epoch,
        envelope: vec![1, 2, 3],
        ..Default::default()
    };
    // As the gateway does once it stored one from another device of Erin's.
    let from = c.erin.identity.public();
    let app = &c.server.app;
    moose_server::push::after_message(app, &app.community, Mentioner::Known(&from), &sent, 0).await;
    c.erin_browser.none().await;
    send(&mut c.at_bea, c.general, c.epoch, None).await;
    assert_eq!(c.erin_browser.next().await["k"], "all");
}

#[tokio::test]
async fn everyone_and_roles_wake_only_from_senders_entitled_to_them() {
    let mut c = community(pb::WakeLevel::Mentions).await;
    let everyone = || {
        Some(pb::Wake {
            everyone: true,
            ..Default::default()
        })
    };
    // Carol lacks Mention @everyone.
    send(&mut c.at_carol, c.general, c.epoch, everyone()).await;
    c.erin_browser.none().await;
    // A role that isn't mentionable, held by Erin: not from Carol.
    let quiet = change(
        &mut c.at_bea,
        &c.bea,
        Change::CreateRole(pb::CreateRole {
            name: "quiet".into(),
            ..Default::default()
        }),
    )
    .await;
    let loud = change(
        &mut c.at_bea,
        &c.bea,
        Change::CreateRole(pb::CreateRole {
            name: "loud".into(),
            mentionable: true,
            ..Default::default()
        }),
    )
    .await;
    change(
        &mut c.at_bea,
        &c.bea,
        Change::SetMemberRoles(pb::SetMemberRoles {
            member: c.erin.id().to_vec(),
            roles: vec![quiet, loud],
        }),
    )
    .await;
    // The role changes moved the channel's readers' head, not its readers:
    // the group stays current.
    let role = |r: u64| {
        Some(pb::Wake {
            roles: vec![r],
            ..Default::default()
        })
    };
    send(&mut c.at_carol, c.general, c.epoch, role(quiet)).await;
    c.erin_browser.none().await;
    send(&mut c.at_carol, c.general, c.epoch, role(loud)).await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    // The owner may mention anyone; the next wake waits out the 30
    // seconds, so a fresh community shows it.
    let mut c = community(pb::WakeLevel::Mentions).await;
    send(&mut c.at_bea, c.general, c.epoch, everyone()).await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
}

#[tokio::test]
async fn a_connected_device_is_not_woken_and_a_gone_token_is_forgotten() {
    let mut c = community(pb::WakeLevel::Mentions).await;
    // Erin back online: no wake.
    let (mut at_erin, _) = Client::login_with(
        &c.server,
        &c.erin,
        c.erin.document_at(&format!("erin@{DOMAIN}"), 1),
    )
    .await;
    send(&mut c.at_bea, c.general, c.epoch, mention(&c.erin)).await;
    c.erin_browser.none().await;
    drop(at_erin.socket.close(None).await);
    until("Erin's connection closing", || {
        let app = c.server.app.clone();
        let device = c.erin.device.public();
        async move { !app.events.is_connected(0, &device) }
    })
    .await;
    // Her session ends: the home calls the token gone, and the row goes.
    sqlx::query("DELETE FROM account_sessions WHERE name = 'erin'")
        .execute(&c.server.pool)
        .await
        .unwrap();
    send(&mut c.at_bea, c.general, c.epoch, mention(&c.erin)).await;
    let pool = c.server.pool.clone();
    until("the gone token's row being deleted", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM push_wakes")
                .fetch_one(&pool)
                .await
                .unwrap()
                == 0
        }
    })
    .await;
}

#[tokio::test]
async fn set_wake_is_for_members_with_whole_tokens_and_none_removes_it() {
    let (server, _bea, _at_bea) = founded_with(|c| c.push_any_endpoint = true).await;
    let outsider = Person::new();
    let (mut at_outsider, _) = Client::login(&server, &outsider).await;
    let err = set_wake(&mut at_outsider, &[1; 40], pb::WakeLevel::All)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let mut c = community(pb::WakeLevel::Mentions).await;
    let (mut at_erin, _) = Client::login_with(
        &c.server,
        &c.erin,
        c.erin.document_at(&format!("erin@{DOMAIN}"), 1),
    )
    .await;
    let err = set_wake(&mut at_erin, &[1; 39], pb::WakeLevel::All)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    set_wake(&mut at_erin, &c.erin_token, pb::WakeLevel::None)
        .await
        .unwrap();
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM push_wakes")
        .fetch_one(&c.server.pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    let _ = &mut c.at_carol;
}

/// Bob, at home on b.example, reaches the conversation on a.example
/// through his home; his wake goes there the same way, and a message
/// while he is away wakes him through b.example.
#[tokio::test]
async fn a_relayed_conversation_wakes_its_member_through_the_hub_and_home() {
    let all = servers_with(&[A, B], |c| {
        c.push_any_endpoint = true;
        c.group_mode = GroupMode::PerChannel;
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let replica = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    at_b_bob.space = replica;
    let (mut browser, token) = subscribed(b, "bob").await;
    through_home(
        &mut at_b_bob,
        &chat.bob,
        chat.space,
        Request::OpenSpace(pb::OpenSpace::default()),
    )
    .await
    .unwrap();
    let set = through_home(
        &mut at_b_bob,
        &chat.bob,
        chat.space,
        Request::SetWake(pb::SetWake {
            token,
            level: pb::WakeLevel::Mentions as i32,
            channels: Vec::new(),
            threads: Vec::new(),
        }),
    )
    .await
    .unwrap();
    assert!(matches!(set, Reply::Ok(_)), "{set:?}");
    let home: String = sqlx::query_scalar("SELECT home FROM push_wakes")
        .fetch_one(&a.pool)
        .await
        .unwrap();
    assert_eq!(home, B, "the home the log names");
    drop(at_b_bob);
    until("Bob's relay closing", || {
        let app = a.app.clone();
        let (space, device) = (chat.space, chat.bob.device.public());
        async move { !app.events.is_connected(space, &device) }
    })
    .await;
    // His tablet, connected to a.example itself.
    let tablet = Person {
        identity: SigningKey::from_seed(&chat.bob.identity.to_seed()),
        device: SigningKey::generate(),
        recovery: RecoveryKey::generate(),
    };
    let certificate =
        |device: &SigningKey| issue_device_certificate(&tablet.identity, device.public(), "One", 1);
    let document = sign_document(
        &tablet.identity,
        &DocumentContent {
            recovery: chat.bob.recovery.public(),
            address: Address::parse("bob@b.example").unwrap(),
            display_name: "Bob".into(),
            devices: vec![certificate(&chat.bob.device), certificate(&tablet.device)],
            revoked: vec![],
            version: 2,
        },
    );
    let (mut at_a_tablet, _) = Client::login_with(a, &tablet, document.clone()).await;
    at_a_tablet.open_space(chat.space).await.unwrap();
    let listed = Change::UpdateIdentity(pb::UpdateIdentity {
        document: Some(document),
    });
    change(&mut at_a_tablet, &chat.bob, listed).await;
    let epoch = start_group(&mut chat.at_a_alice, &chat.alice, chat.channel).await;
    // The sender isn't stored, and yet what he sends wakes none of his own
    // devices, while what others send wakes each once.
    send(&mut at_a_tablet, chat.channel, epoch, None).await;
    browser.none().await;
    send(&mut chat.at_a_alice, chat.channel, epoch, None).await;
    assert_eq!(browser.next().await["k"], "message");
    browser.none().await;
}

const A: &str = "a.example";
const B: &str = "b.example";

/// `request`, signed by `person`'s device for conversation `hub_space` on
/// a.example, sent as a `ToHub` on the replica `client.space`; the hub's
/// reply.
async fn through_home(
    client: &mut Client,
    person: &Person,
    hub_space: u64,
    request: Request,
) -> Result<Reply, pb::Error> {
    let id = client.next_id;
    client.next_id += 1;
    let inner = pb::ClientFrame {
        request_id: id,
        space: hub_space,
        request: Some(request),
    };
    let signed = person.device.sign(
        Purpose::HubRequest,
        pb::HubRequest {
            hub: A.into(),
            space: hub_space,
            frame: Some(inner),
            time: now(),
            nonce: moose_server::random_bytes::<16>().to_vec(),
            device_key: person.device.public().to_vec(),
        }
        .encode_to_vec(),
    );
    let frame = pb::ClientFrame {
        request_id: id,
        space: client.space,
        request: Some(Request::ToHub(pb::ToHub {
            request: Some(signed),
            ..Default::default()
        })),
    };
    client
        .socket
        .send(WsMessage::Binary(frame.encode_to_vec().into()))
        .await
        .unwrap();
    loop {
        match client.frame().await {
            Frame::FromHub(bytes) => {
                let inner = pb::ServerFrame::decode(bytes.as_slice()).unwrap();
                if let Frame::Response(r) = inner.frame.unwrap()
                    && r.request_id == id
                {
                    return match r.result.unwrap() {
                        Reply::Error(e) => Err(e),
                        other => Ok(other),
                    };
                }
            }
            Frame::Response(r) if r.request_id == id => {
                return match r.result.unwrap() {
                    Reply::Error(e) => Err(e),
                    other => panic!("the home answered for the hub: {other:?}"),
                };
            }
            _ => {}
        }
    }
}

/// A member's own home may answer a wake with anything, so little of it is
/// read: this one would answer 256 MiB.
#[tokio::test]
async fn an_endless_answer_from_a_member_s_home_is_read_no_further_than_an_answer_goes() {
    struct Ended(mpsc::UnboundedSender<usize>, usize);
    impl Drop for Ended {
        fn drop(&mut self) {
            let _ = self.0.send(self.1);
        }
    }
    let (ended, mut read) = mpsc::unbounded_channel();
    let answering = axum::Router::new().fallback(move || {
        let ended = Ended(ended.clone(), 0);
        async move {
            axum::body::Body::from_stream(futures_util::stream::unfold(ended, |mut e| async {
                (e.1 < 256).then(|| {
                    e.1 += 1;
                    let spaces = axum::body::Bytes::from(vec![b' '; 1 << 20]);
                    (Ok::<_, std::io::Error>(spaces), e)
                })
            }))
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, answering).await.unwrap() });
    let (server, bea, mut at_bea) = founded_with(|c| {
        c.group_mode = GroupMode::PerChannel;
        let home = moose_core::address::Host::parse("home.example").unwrap();
        c.peer_origins.insert(home, origin.parse().unwrap());
    })
    .await;
    change(&mut at_bea, &bea, invite(b"welcome")).await;
    let erin = Person::new();
    let document = erin.document_at("erin@home.example", 1);
    let (mut at_erin, _) = Client::login_with(&server, &erin, document.clone()).await;
    let joined = Change::Join(pb::Join {
        invite_code: b"welcome".to_vec(),
        identity_document: Some(document),
        ..Default::default()
    });
    change(&mut at_erin, &erin, joined).await;
    let general = pb::CreateChannel {
        name: "general".into(),
        ..Default::default()
    };
    let general = change(&mut at_bea, &bea, Change::CreateChannel(general)).await;
    let epoch = start_group(&mut at_bea, &bea, general).await;
    set_wake(&mut at_erin, &[5; 40], pb::WakeLevel::All)
        .await
        .unwrap();
    drop(at_erin);
    until("Erin's connection closing", || {
        let (app, device) = (server.app.clone(), erin.device.public());
        async move { !app.events.is_connected(0, &device) }
    })
    .await;
    send(&mut at_bea, general, epoch, None).await;
    let sent = tokio::time::timeout(Duration::from_secs(10), read.recv())
        .await
        .expect("the answer ends within 10 seconds")
        .unwrap();
    // What the connection's own buffers take is sent, too.
    assert!(sent < 64, "the server took {sent} MiB of an answer");
}

// -- Devices that vanish while connected ------------------------------------------

impl Community {
    /// Erin's device, connected again.
    async fn erin_back(&self) -> Client {
        let document = self.erin.document_at(&format!("erin@{DOMAIN}"), 1);
        let (client, _) = Client::login_with(&self.server, &self.erin, document).await;
        client
    }

    /// The same in an app that says something after a message.
    async fn erin_speaking(&self) -> Client {
        let document = self.erin.document_at(&format!("erin@{DOMAIN}"), 1);
        let (mut client, challenge) = Client::open(&self.server).await;
        client.says_got = true;
        let ready = client.sign_in(&self.erin, document, challenge).await;
        ready.unwrap();
        client
    }

    async fn mention_erin(&mut self) {
        let wake = mention(&self.erin);
        send(&mut self.at_bea, self.general, self.epoch, wake).await;
    }
}

/// The same for a moment: an app that got what arrived, and says nothing.
async fn read_a_moment(client: &mut Client) {
    let reading = async { while let Some(Ok(_)) = client.socket.next().await {} };
    let _ = tokio::time::timeout(Duration::from_millis(700), reading).await;
}

/// What a browser does by itself, its page asleep or not: it reads, and
/// answers pings.
fn read_on(mut client: Client) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move { while let Some(Ok(_)) = client.socket.next().await {} })
}

fn within(seconds: u64) -> impl Fn(&mut Config) + Clone {
    move |c| c.answer_within = Duration::from_secs(seconds)
}

/// A device whose connection stays open though nobody reads it any more, as
/// that of a phone switched off, is woken once for what it missed.
#[tokio::test]
async fn a_device_that_vanished_while_connected_is_woken_once() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(1)).await;
    let _unread = c.erin_back().await;
    send(&mut c.at_bea, c.general, c.epoch, None).await;
    c.erin_browser.none().await;
    c.mention_erin().await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    c.erin_browser.none().await;
}

#[tokio::test]
async fn a_vanished_device_that_asked_for_every_message_is_woken_for_any() {
    let mut c = community_with(pb::WakeLevel::All, within(1)).await;
    let _unread = c.erin_back().await;
    send(&mut c.at_bea, c.general, c.epoch, None).await;
    assert_eq!(c.erin_browser.next().await["k"], "all");
    c.erin_browser.none().await;
}

/// It answers, and its app speaks after the message: even once its
/// connection ends as idle, or breaks off, it isn't woken.
#[tokio::test]
async fn a_device_that_took_the_message_is_not_woken() {
    let mut c = community_idling(Duration::from_secs(4)).await;
    let mut at_erin = c.erin_speaking().await;
    c.mention_erin().await;
    // Reads the event and the ping behind it, and answers.
    for _ in 0..2 {
        at_erin.head().await;
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    drop(c.at_bea);
    drop(c.at_carol);
    let reading = read_on(at_erin);
    tokio::time::timeout(Duration::from_secs(8), reading)
        .await
        .expect("a silent connection is closed as idle")
        .unwrap();
    c.erin_browser.none().await;
}

/// The second message comes too soon after the first for a ping of its own.
#[tokio::test]
async fn a_device_whose_app_spoke_after_two_messages_is_not_woken_as_its_connection_breaks_off() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(2)).await;
    let mut at_erin = c.erin_speaking().await;
    for _ in 0..2 {
        c.mention_erin().await;
        read_a_moment(&mut at_erin).await;
    }
    at_erin.head().await;
    drop(at_erin);
    c.erin_browser.none().await;
    c.erin_browser.none().await;
}

/// The same with the app closed before it said anything.
#[tokio::test]
async fn a_device_that_got_two_messages_and_closed_its_connection_is_not_woken() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(2)).await;
    let mut at_erin = c.erin_speaking().await;
    for _ in 0..2 {
        c.mention_erin().await;
        read_a_moment(&mut at_erin).await;
    }
    at_erin.socket.close(None).await.unwrap();
    c.erin_browser.none().await;
    c.erin_browser.none().await;
}

/// An app closed just after a message may have had no time to speak, but not
/// if it was silent after an earlier one: it slept, and a proxy that stops
/// closed its connection in good order.
#[tokio::test]
async fn a_device_whose_app_slept_is_woken_as_its_connection_is_closed_in_good_order() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(2)).await;
    let mut at_erin = c.erin_speaking().await;
    c.mention_erin().await;
    for _ in 0..5 {
        read_a_moment(&mut at_erin).await;
    }
    c.mention_erin().await;
    read_a_moment(&mut at_erin).await;
    at_erin.socket.close(None).await.unwrap();
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    c.erin_browser.none().await;
}

/// Of an older app nobody knows whether it was read: as in 0.10, it isn't
/// woken for what its browser got.
#[tokio::test]
async fn a_device_whose_older_app_got_the_messages_is_not_woken_as_its_connection_breaks_off() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(2)).await;
    let mut at_erin = c.erin_back().await;
    for _ in 0..2 {
        c.mention_erin().await;
        read_a_moment(&mut at_erin).await;
    }
    drop(at_erin);
    c.erin_browser.none().await;
    c.erin_browser.none().await;
}

/// Its browser answers for an app that sleeps: that keeps no connection
/// open, and the device is woken as that ends.
#[tokio::test]
async fn a_device_whose_app_sleeps_is_woken_once_its_connection_ends_as_idle() {
    let mut c = community_idling(Duration::from_secs(5)).await;
    let reading = read_on(c.erin_speaking().await);
    c.mention_erin().await;
    c.erin_browser.none().await;
    c.mention_erin().await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    assert!(reading.is_finished(), "woken before its connection ended");
    c.erin_browser.none().await;
}

/// An app that isn't known to speak after a message may have been read just
/// before it slept: its device isn't woken then, as in 0.10.
#[tokio::test]
async fn a_device_whose_older_app_sleeps_is_not_woken_at_the_idle_end() {
    let mut c = community_idling(Duration::from_secs(3)).await;
    let reading = read_on(c.erin_back().await);
    c.mention_erin().await;
    reading.await.unwrap();
    c.erin_browser.none().await;
    c.erin_browser.none().await;
}

/// Signing in again shows nothing while its app says nothing on the new
/// connection.
#[tokio::test]
async fn a_device_that_came_back_and_vanished_again_unheard_is_woken() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(2)).await;
    let _unread = c.erin_back().await;
    c.mention_erin().await;
    let _again = c.erin_back().await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    c.erin_browser.none().await;
}

/// Its browser had the message, and its app said nothing before the
/// connection broke off.
#[tokio::test]
async fn a_device_whose_connection_broke_off_with_its_app_silent_is_woken() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(2)).await;
    let mut at_erin = c.erin_speaking().await;
    c.mention_erin().await;
    read_a_moment(&mut at_erin).await;
    drop(at_erin);
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    c.erin_browser.none().await;
}

/// A proxy in front of the server closes a dead connection in good order as
/// it stops.
#[tokio::test]
async fn a_vanished_device_whose_connection_is_closed_for_it_is_woken() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(2)).await;
    let mut unread = c.erin_back().await;
    c.mention_erin().await;
    let away = tokio_tungstenite::tungstenite::protocol::CloseFrame {
        code: 1001.into(),
        reason: "".into(),
    };
    let closed = WsMessage::Close(Some(away));
    unread.socket.send(closed).await.unwrap();
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    c.erin_browser.none().await;
}

/// The same where it had answered for an earlier message.
#[tokio::test]
async fn a_device_that_vanished_after_an_answer_and_is_closed_for_it_is_woken() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(2)).await;
    let mut at_erin = c.erin_speaking().await;
    c.mention_erin().await;
    for _ in 0..3 {
        read_a_moment(&mut at_erin).await;
    }
    at_erin.head().await;
    c.mention_erin().await;
    // The ping behind it goes, and nobody reads it.
    tokio::time::sleep(Duration::from_millis(500)).await;
    at_erin.socket.send(WsMessage::Close(None)).await.unwrap();
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    c.erin_browser.none().await;
}

#[tokio::test]
async fn a_device_that_came_back_or_closed_its_connection_is_not_woken() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(2)).await;
    let _unread = c.erin_back().await;
    c.mention_erin().await;
    let mut back = c.erin_back().await;
    back.head().await;
    c.erin_browser.none().await;
    c.erin_browser.none().await;
    // She gets it, and closes the app.
    drop(_unread);
    c.mention_erin().await;
    read_a_moment(&mut back).await;
    back.socket.close(None).await.unwrap();
    c.erin_browser.none().await;
    c.erin_browser.none().await;
}

/// A connection that breaks off is given time to come back, and then the
/// device is woken.
#[tokio::test]
async fn a_device_whose_connection_broke_off_unanswered_is_woken() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(3)).await;
    let unread = c.erin_back().await;
    c.mention_erin().await;
    drop(unread);
    c.erin_browser.none().await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    c.erin_browser.none().await;
}

/// Whether it is woken is judged as the wake goes.
#[tokio::test]
async fn a_vanished_device_is_not_woken_for_what_it_muted_or_may_not_read_since() {
    let mut c = community_with(pb::WakeLevel::All, within(3)).await;
    let _unread = c.erin_back().await;
    send(&mut c.at_bea, c.general, c.epoch, None).await;
    let level = async |level: i16| {
        sqlx::query("UPDATE push_wakes SET level = $1")
            .bind(level)
            .execute(&c.server.pool)
            .await
            .unwrap();
    };
    level(pb::WakeLevel::Mentions as i16).await;
    c.erin_browser.none().await;
    c.erin_browser.none().await;
    c.erin_browser.none().await;
    level(pb::WakeLevel::All as i16).await;
    c.mention_erin().await;
    let gone = Change::DeleteChannel(pb::DeleteChannel { channel: c.general });
    change(&mut c.at_bea, &c.bea, gone).await;
    c.erin_browser.none().await;
    c.erin_browser.none().await;
    c.erin_browser.none().await;
}

/// The channel is there still, for others.
#[tokio::test]
async fn a_vanished_device_is_not_woken_in_a_channel_its_member_may_not_view_since() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(3)).await;
    let _unread = c.erin_back().await;
    c.mention_erin().await;
    let denied = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(c.general)),
        subject: Some(pb::set_overwrite::Subject::Member(c.erin.id().to_vec())),
        allow: 0,
        deny: moose_core::permissions::Permissions::VIEW_CHANNEL.0,
    });
    change(&mut c.at_bea, &c.bea, denied).await;
    for _ in 0..3 {
        c.erin_browser.none().await;
    }
}

#[tokio::test]
async fn a_vanished_device_of_someone_removed_since_is_not_woken() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(3)).await;
    let _unread = c.erin_back().await;
    c.mention_erin().await;
    let kick = Change::Kick(pb::Kick {
        member: c.erin.id().to_vec(),
        ..Default::default()
    });
    change(&mut c.at_bea, &c.bea, kick).await;
    for _ in 0..3 {
        c.erin_browser.none().await;
    }
}

/// Woken just before it was opened, it is woken again for what it missed
/// since, once that is allowed.
#[tokio::test]
async fn a_device_that_vanished_soon_after_a_wake_is_woken_when_it_may_be() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(1)).await;
    c.mention_erin().await;
    c.erin_browser.next().await;
    let _unread = c.erin_back().await;
    c.mention_erin().await;
    c.erin_browser.none().await;
    tokio::time::sleep(Duration::from_secs(22)).await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    c.erin_browser.none().await;
}

/// Bob, whose home is b.example, has a conversation of a.example's open
/// through it, and asked to be woken.
struct Relayed {
    chat: Conversation,
    epoch: u64,
    at_b_bob: Client,
    browser: Browser,
}

async fn relayed(a: &TestServer, b: &TestServer) -> Relayed {
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let replica = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    at_b_bob.space = replica;
    let (browser, token) = subscribed(b, "bob").await;
    let set = Request::SetWake(pb::SetWake {
        token,
        level: pb::WakeLevel::Mentions as i32,
        channels: Vec::new(),
        threads: Vec::new(),
    });
    for request in [Request::OpenSpace(pb::OpenSpace::default()), set] {
        through_home(&mut at_b_bob, &chat.bob, chat.space, request)
            .await
            .unwrap();
    }
    let epoch = start_group(&mut chat.at_a_alice, &chat.alice, chat.channel).await;
    Relayed {
        chat,
        epoch,
        at_b_bob,
        browser,
    }
}

/// Reads for two seconds, and says something now and then.
async fn reads_and_speaks(client: &mut Client) {
    for id in 9000..9004 {
        let half = Duration::from_millis(500);
        while tokio::time::timeout(half, client.frame()).await.is_ok() {}
        let asks = pb::ClientFrame {
            request_id: id,
            space: client.space,
            request: Some(Request::GetHead(pb::GetHead::default())),
        };
        let asks = WsMessage::Binary(asks.encode_to_vec().into());
        client.socket.send(asks).await.unwrap();
    }
}

async fn two_servers() -> Vec<TestServer> {
    servers_with(&[A, B], |c| {
        c.push_any_endpoint = true;
        c.group_mode = GroupMode::PerChannel;
        c.answer_within = Duration::from_secs(2);
    })
    .await
}

/// Bob's device at a.example itself, in an app that says something after a
/// message.
async fn bob_directly(a: &TestServer, bob: &Person) -> Client {
    let (mut client, challenge) = Client::open(a).await;
    client.says_got = true;
    let document = bob.document_at("bob@b.example", 1);
    let ready = client.sign_in(bob, document, challenge).await;
    ready.unwrap();
    client
}

async fn until_gone(a: &TestServer, space: u64, person: &Person) {
    until("the device's connection closing", || {
        let (app, device) = (a.app.clone(), person.device.public());
        async move { !app.events.is_connected(space, &device) }
    })
    .await;
}

/// As in 0.10: while its home keeps the conversation open for it, a device
/// isn't woken, and once it doesn't, the next message wakes it.
#[tokio::test]
async fn a_relayed_device_is_woken_only_once_its_home_ended_the_relay() {
    let all = two_servers().await;
    let mut r = relayed(&all[0], &all[1]).await;
    let (alice, channel) = (&mut r.chat.at_a_alice, r.chat.channel);
    send(alice, channel, r.epoch, None).await;
    reads_and_speaks(&mut r.at_b_bob).await;
    // This one stays unread.
    send(alice, channel, r.epoch, None).await;
    r.browser.none().await;
    r.browser.none().await;
    drop(r.at_b_bob);
    until_gone(&all[0], r.chat.space, &r.chat.bob).await;
    r.browser.none().await;
    r.browser.none().await;
    send(alice, channel, r.epoch, None).await;
    assert_eq!(r.browser.next().await["k"], "message");
    r.browser.none().await;
}

/// Its other connection to the conversation's server, on which its app says
/// nothing of a message it read through its home, isn't judged by it.
#[tokio::test]
async fn a_relayed_device_with_a_connection_of_its_own_is_not_woken_for_what_it_read() {
    let all = two_servers().await;
    let mut r = relayed(&all[0], &all[1]).await;
    let (alice, channel) = (&mut r.chat.at_a_alice, r.chat.channel);
    let direct = bob_directly(&all[0], &r.chat.bob).await;
    send(alice, channel, r.epoch, None).await;
    reads_and_speaks(&mut r.at_b_bob).await;
    drop(direct);
    r.browser.none().await;
    r.browser.none().await;
    // One that has the conversation open too, and is dead.
    let mut direct = bob_directly(&all[0], &r.chat.bob).await;
    direct.open_space(r.chat.space).await.unwrap();
    send(alice, channel, r.epoch, None).await;
    reads_and_speaks(&mut r.at_b_bob).await;
    r.browser.none().await;
    r.browser.none().await;
}

/// It missed a message on a connection of its own, and then opened the
/// conversation through its home.
#[tokio::test]
async fn a_device_that_came_back_through_its_home_is_not_woken() {
    let all = two_servers().await;
    let mut r = relayed(&all[0], &all[1]).await;
    let (space, replica) = (r.chat.space, r.at_b_bob.space);
    drop(r.at_b_bob);
    until_gone(&all[0], space, &r.chat.bob).await;
    let mut direct = bob_directly(&all[0], &r.chat.bob).await;
    direct.open_space(space).await.unwrap();
    send(&mut r.chat.at_a_alice, r.chat.channel, r.epoch, None).await;
    drop(direct);
    let document = r.chat.bob.document_at("bob@b.example", 1);
    let (mut back, _) = Client::login_with(&all[1], &r.chat.bob, document).await;
    back.space = replica;
    let open = Request::OpenSpace(pb::OpenSpace::default());
    through_home(&mut back, &r.chat.bob, space, open)
        .await
        .unwrap();
    r.browser.none().await;
    r.browser.none().await;
    r.browser.none().await;
}

/// Whoever sends an item again tells its recipient's open apps, and rings no
/// phone: anyone could keep one ringing so.
#[tokio::test]
async fn an_item_sent_again_rings_no_phone() {
    use moose_core::inbox::{Kind, sign_item};
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.push_any_endpoint = true;
    })
    .await;
    let bob = Person::new();
    Client::login(&server, &bob).await;
    make_home_account(&server, &bob, "bob").await;
    let http = reqwest::Client::new();
    let alice = Person::new();
    let post = async || {
        let kind = Kind::FriendRequest { dms_at_home: false };
        let document = alice.document(1, vec![]);
        let item = sign_item(&alice.identity, document, [1; 16], bob.id(), now(), kind);
        let url = format!("http://{}/v1/inbox/bob", server.addr);
        let posted = http
            .post(url)
            .json(&json!({ "item": B64.encode(item.encode_to_vec()) }));
        assert_eq!(posted.send().await.unwrap().status(), 204);
    };
    let (mut rings, _) = subscribed(&server, "bob").await;
    post().await;
    rings.next().await;
    // A new one: one phone rings only every 30 seconds.
    let (mut stays, _) = subscribed(&server, "bob").await;
    for _ in 0..3 {
        post().await;
    }
    stays.none().await;
}

// -- Channels and threads a device chose ------------------------------------------

fn at(channel: u64, level: pb::WakeLevel) -> pb::ChannelWake {
    pb::ChannelWake {
        channel,
        level: level as i32,
    }
}

fn following(channel: u64, thread: u64, follow: bool) -> pb::ThreadWake {
    pb::ThreadWake {
        channel,
        thread,
        follow,
    }
}

fn choice(
    token: &[u8],
    level: pb::WakeLevel,
    channels: Vec<pb::ChannelWake>,
    threads: Vec<pb::ThreadWake>,
) -> Request {
    Request::SetWake(pb::SetWake {
        token: token.to_vec(),
        level: level as i32,
        channels,
        threads,
    })
}

/// Sends a message of `thread` in general (0: in the channel itself), and
/// gives its number.
async fn post(c: &mut Community, thread: u64, wake: Option<pb::Wake>) -> u64 {
    let sent = pb::SendMessage {
        channel: c.general,
        epoch: c.epoch,
        envelope: vec![1, 2, 3],
        thread,
        wake,
        delete_tag: moose_core::deletion::tag(&[1; 32]).to_vec(),
        ..Default::default()
    };
    let reply = c.at_bea.request(Request::SendMessage(sent)).await.unwrap();
    let Reply::MessageAccepted(accepted) = reply else {
        panic!("not accepted: {reply:?}");
    };
    accepted.id
}

impl Community {
    /// Erin's device connects, chooses, and closes again.
    async fn erin_chooses(
        &self,
        level: pb::WakeLevel,
        channels: Vec<pb::ChannelWake>,
        threads: Vec<pb::ThreadWake>,
    ) {
        let mut at_erin = self.erin_back().await;
        at_erin
            .request(choice(&self.erin_token, level, channels, threads))
            .await
            .unwrap();
        at_erin.socket.close(None).await.unwrap();
        until("Erin's connection closing", || {
            let app = self.server.app.clone();
            let device = self.erin.device.public();
            async move { !app.events.is_connected(0, &device) }
        })
        .await;
    }

    async fn rows(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM push_wakes")
            .fetch_one(&self.server.pool)
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn a_channel_at_none_wakes_nobody_and_one_at_all_wakes_for_everything() {
    let mut c = community(pb::WakeLevel::All).await;
    let general = c.general;
    c.erin_chooses(
        pb::WakeLevel::All,
        vec![at(general, pb::WakeLevel::None)],
        vec![],
    )
    .await;
    let wake = mention(&c.erin);
    post(&mut c, 0, None).await;
    post(&mut c, 0, wake).await;
    c.erin_browser.none().await;
    c.erin_chooses(
        pb::WakeLevel::Mentions,
        vec![at(general, pb::WakeLevel::All)],
        vec![],
    )
    .await;
    post(&mut c, 0, None).await;
    assert_eq!(c.erin_browser.next().await["k"], "all");
}

#[tokio::test]
async fn a_community_at_none_still_wakes_for_a_channel_at_mentions() {
    let mut c = community(pb::WakeLevel::Mentions).await;
    let general = c.general;
    c.erin_chooses(
        pb::WakeLevel::None,
        vec![at(general, pb::WakeLevel::Mentions)],
        vec![],
    )
    .await;
    assert_eq!(c.rows().await, 1);
    let wake = mention(&c.erin);
    post(&mut c, 0, None).await;
    c.erin_browser.none().await;
    post(&mut c, 0, wake).await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    // With no channel left that notifies, nothing is kept.
    c.erin_chooses(
        pb::WakeLevel::None,
        vec![at(general, pb::WakeLevel::None)],
        vec![],
    )
    .await;
    assert_eq!(c.rows().await, 0);
}

#[tokio::test]
async fn a_followed_thread_wakes_and_one_turned_off_doesnt() {
    let mut c = community(pb::WakeLevel::Mentions).await;
    let general = c.general;
    let followed = post(&mut c, 0, None).await;
    let other = post(&mut c, 0, None).await;
    c.erin_chooses(
        pb::WakeLevel::Mentions,
        vec![],
        vec![following(general, followed, true)],
    )
    .await;
    post(&mut c, other, None).await;
    // A headline changes what a list shows and notifies of nothing.
    let headline = pb::SendMessage {
        channel: general,
        epoch: c.epoch,
        envelope: vec![1, 2, 3],
        thread: followed,
        quiet: true,
        headline: true,
        ..Default::default()
    };
    c.at_bea
        .request(Request::SendMessage(headline))
        .await
        .unwrap();
    c.erin_browser.none().await;
    post(&mut c, followed, None).await;
    assert_eq!(c.erin_browser.next().await["k"], "message");

    // Turned off, not even "all" wakes for it. Its root is sent at
    // "mentions", so that the device has had no wake yet.
    let mut c = community(pb::WakeLevel::Mentions).await;
    let general = c.general;
    let off = post(&mut c, 0, None).await;
    c.erin_chooses(
        pb::WakeLevel::All,
        vec![],
        vec![following(general, off, false)],
    )
    .await;
    post(&mut c, off, None).await;
    c.erin_browser.none().await;
    post(&mut c, 0, None).await;
    assert_eq!(c.erin_browser.next().await["k"], "all");
}

#[tokio::test]
async fn a_mention_wakes_in_a_thread_turned_off() {
    let mut c = community(pb::WakeLevel::Mentions).await;
    let general = c.general;
    let root = post(&mut c, 0, None).await;
    c.erin_chooses(
        pb::WakeLevel::All,
        vec![],
        vec![following(general, root, false)],
    )
    .await;
    let wake = mention(&c.erin);
    post(&mut c, root, None).await;
    c.erin_browser.none().await;
    post(&mut c, root, wake).await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
}

#[tokio::test]
async fn a_device_that_missed_it_while_connected_is_woken_by_the_same_rules() {
    let mut c = community_with(pb::WakeLevel::Mentions, within(1)).await;
    let general = c.general;
    let followed = post(&mut c, 0, None).await;
    let other = post(&mut c, 0, None).await;
    c.erin_chooses(
        pb::WakeLevel::Mentions,
        vec![],
        vec![following(general, followed, true)],
    )
    .await;
    let _unread = c.erin_back().await;
    post(&mut c, other, None).await;
    c.erin_browser.none().await;
    post(&mut c, followed, None).await;
    assert_eq!(c.erin_browser.next().await["k"], "message");

    let mut c = community_with(pb::WakeLevel::All, within(1)).await;
    let general = c.general;
    c.erin_chooses(
        pb::WakeLevel::All,
        vec![at(general, pb::WakeLevel::None)],
        vec![],
    )
    .await;
    let _unread = c.erin_back().await;
    let wake = mention(&c.erin);
    post(&mut c, 0, wake).await;
    c.erin_browser.none().await;
}

#[tokio::test]
async fn two_hundred_and_one_places_are_malformed() {
    let c = community(pb::WakeLevel::Mentions).await;
    let mut at_erin = c.erin_back().await;
    let channels = |n| {
        (0..n)
            .map(|i| at(i, pb::WakeLevel::All))
            .collect::<Vec<_>>()
    };
    let threads = |n| (0..n).map(|i| following(1, i, true)).collect::<Vec<_>>();
    for (some, more) in [(channels(201), vec![]), (vec![], threads(201))] {
        let chosen = choice(&c.erin_token, pb::WakeLevel::Mentions, some, more);
        let err = at_erin.request(chosen).await.unwrap_err();
        assert_eq!(code(&err), ErrorCode::Malformed);
    }
    let chosen = choice(
        &c.erin_token,
        pb::WakeLevel::Mentions,
        channels(200),
        threads(200),
    );
    at_erin.request(chosen).await.unwrap();
}
