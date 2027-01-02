//! Waking devices by the tags they left (`notify/tags.rs`), and by what they
//! missed while connected; against a real server on real PostgreSQL
//! (MOOSE_TEST_DATABASE_URL) and a stand-in push service that decrypts what it
//! receives. Which tags a device leaves and a text names is the app's to work
//! out (`moose_client::wake`): here they are made up.

mod common;

use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes128Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::kept::*;
use common::tags::{EVERYONE, PERSON, TEXTS, heard, leave, left, names};
use common::*;
use hkdf::Hkdf;
use moose_core::encryption::GroupMode;
use moose_core::wake::{Left, Needs, PERIOD_SECONDS, Tag};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use serde_json::{Value, json};
use sha2::Sha256;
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
/// subscription to a fresh stand-in push service; its browser.
async fn subscribed(home: &TestServer, name: &str, device: &PublicKey) -> Browser {
    let session = session_of_device(home, name, device).await;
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
        .bearer_auth(&session)
        .json(&json!({ "endpoint": endpoint, "p256dh": B64.encode(browser.public()), "auth": B64.encode(browser.auth) }))
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, 204);
    browser
}

// -- Gateway helpers -------------------------------------------------------------

/// Sends a text and names `tags` for it.
async fn send(client: &mut Client, channel: u64, epoch: u64, shows: Needs, tags: &[Tag]) {
    let text = pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1, 2, 3],
        delete_tag: moose_core::deletion::tag(&[1; 32]).to_vec(),
        ..Default::default()
    };
    let reply = client.request(Request::SendMessage(text)).await.unwrap();
    let Reply::MessageAccepted(taken) = reply else {
        panic!("{reply:?}");
    };
    let wake = pb::WakeTags {
        at: taken.server_time,
        ..names(tags, shows, channel)
    };
    client.request(Request::WakeTags(wake)).await.unwrap();
}

async fn change(client: &mut Client, author: &Person, change: Change) -> u64 {
    let entry = client.entry(author.signer(), change).await;
    client.submit(entry).await.unwrap().sequence
}

/// A community on one server, which is everyone's home: Bea owns it, and
/// Erin and Carol joined; `general` has a group; Erin's device has a
/// push subscription and left tags for mentions, and of every text if `all`,
/// then went offline.
struct Community {
    server: TestServer,
    bea: Person,
    erin: Person,
    carol: Person,
    at_bea: Client,
    at_carol: Client,
    erin_browser: Browser,
    left: Vec<Left>,
    general: u64,
    epoch: u64,
}

async fn community(all: bool) -> Community {
    community_with(all, |_| {}).await
}

async fn community_with(all: bool, more: impl FnOnce(&mut Config)) -> Community {
    let (server, bea, mut at_bea) = founded_with(|c| {
        c.push_any_endpoint = true;
        c.group_mode = GroupMode::PerChannel;
        more(c);
    })
    .await;
    change(&mut at_bea, &bea, invite(b"welcome")).await;
    let (erin, carol) = (Person::new(), Person::new());
    let (mut at_erin, _) = Client::login(&server, &erin).await;
    let joined = join(&erin, b"welcome");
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
    let erin_browser = subscribed(&server, "erin", &erin.device.public()).await;
    let left = heard(all);
    assert!(leave(&mut at_erin, &[], &left).await.unwrap().kept);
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
        carol,
        at_bea,
        at_carol,
        erin_browser,
        left,
        general,
        epoch,
    }
}

/// The same, where silence ends a connection after `idle`, once all is set
/// up: on a busy machine that alone takes longer.
async fn community_idling(idle: Duration) -> Community {
    let mut c = community_with(false, within(1)).await;
    c.server = c.server.restart_with(|c| c.idle_timeout = idle).await;
    c.at_bea = Client::login(&c.server, &c.bea).await.0;
    c
}

// -- Tests -----------------------------------------------------------------------

#[tokio::test]
async fn a_device_is_woken_by_a_tag_it_left_and_by_no_other() {
    let mut c = community(false).await;
    c.says(Needs::Text, &[TEXTS]).await;
    c.erin_browser.none().await;
    // Shown for less than the tag asks for.
    c.says(Needs::Text, &[PERSON]).await;
    c.erin_browser.none().await;
    c.mention_erin().await;
    let push = c.erin_browser.next().await;
    assert_eq!(push["k"], "mention");
    assert_eq!(push["t"], B64.encode(PERSON));
}

/// Who may mention everyone may wake them, a member any other, and nobody else
/// anyone; whoever wakes isn't woken on their other devices.
#[tokio::test]
async fn removed_member_wakes_nobody() {
    let mut c = community(true).await;
    let asked = async |client: &mut Client, shows, tag| {
        let wake = names(&[tag], shows, c.general);
        let asked = client.request(Request::WakeTags(wake)).await;
        asked.map(|_| ()).map_err(|e| code(&e))
    };
    let refused = Err(ErrorCode::NotPermitted);
    let everyone = asked(&mut c.at_carol, Needs::Everyone, EVERYONE).await;
    assert_eq!(everyone, refused);
    let mut at_erin = c.erin_back().await;
    asked(&mut at_erin, Needs::Text, TEXTS).await.unwrap();
    drop(at_erin);
    let kick = Change::Kick(pb::Kick {
        member: c.carol.id().to_vec(),
        ..Default::default()
    });
    change(&mut c.at_bea, &c.bea, kick).await;
    for (shows, tag) in [(Needs::Text, TEXTS), (Needs::Mention, PERSON)] {
        assert!(asked(&mut c.at_carol, shows, tag).await.is_err());
    }
    c.erin_browser.none().await;
    asked(&mut c.at_bea, Needs::Text, TEXTS).await.unwrap();
    assert_eq!(c.erin_browser.next().await["k"], "all");
}

/// What a device left stands from one connection to the next, and is changed
/// only by who knows all of it. What is left of a sign-in that ended goes.
#[tokio::test]
async fn what_a_device_left_stands_until_it_or_its_sign_in_goes() {
    let c = community(false).await;
    let mut at_erin = c.erin_back().await;
    assert!(leave(&mut at_erin, &c.left, &c.left).await.unwrap().kept);
    let told = leave(&mut at_erin, &[], &heard(true)).await.unwrap();
    assert_eq!((told.kept, told.stands.len()), (false, c.left.len()));
    let next = [left([9; 16], Needs::Text, false)];
    assert!(leave(&mut at_erin, &c.left, &next).await.unwrap().kept);
    assert_eq!(c.rows().await, 1);
    let sweep = async |now| moose_server::tags::sweep(&c.server.pool, now).await;
    sweep(now()).await.unwrap();
    assert_eq!(c.rows().await, 1);
    sweep(now() + 2 * PERIOD_SECONDS).await.unwrap();
    assert_eq!(c.rows().await, 0);
    assert!(leave(&mut at_erin, &[], &next).await.unwrap().kept);
    sqlx::query("DELETE FROM account_sessions")
        .execute(&c.server.pool)
        .await
        .unwrap();
    sweep(now()).await.unwrap();
    assert_eq!(c.rows().await, 0);
}

/// Whether it is woken is judged as the wake goes.
#[tokio::test]
async fn a_vanished_device_is_not_woken_by_a_tag_it_took_back_since() {
    let mut c = community_with(true, within(3)).await;
    let _unread = c.erin_back().await;
    c.says(Needs::Text, &[TEXTS]).await;
    sqlx::query("DELETE FROM wake_tags WHERE tag = $1::text::uuid")
        .bind("01".repeat(16))
        .execute(&c.server.pool)
        .await
        .unwrap();
    for _ in 0..3 {
        c.erin_browser.none().await;
    }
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
    let mut c = community(false).await;
    set_quiet(&c.server, true).await;
    c.mention_erin().await;
    c.erin_browser.none().await;
    set_quiet(&c.server, false).await;
    c.mention_erin().await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
}

// -- Devices that vanish while connected ------------------------------------------

impl Community {
    /// Erin's device, connected again.
    async fn erin_back(&self) -> Client {
        Client::login(&self.server, &self.erin).await.0
    }

    /// The same in an app that says something after a message.
    async fn erin_speaking(&self) -> Client {
        let (mut client, challenge) = Client::open(&self.server).await;
        client.says_got = true;
        let ready = client.sign_in(&self.erin, challenge).await;
        ready.unwrap();
        client
    }

    /// Bea writes, and names `tags` for it.
    async fn says(&mut self, shows: Needs, tags: &[Tag]) {
        send(&mut self.at_bea, self.general, self.epoch, shows, tags).await;
    }

    async fn mention_erin(&mut self) {
        self.says(Needs::Mention, &[TEXTS, PERSON]).await;
    }

    async fn rows(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM wake_tags")
            .fetch_one(&self.server.pool)
            .await
            .unwrap()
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
    let mut c = community_with(false, within(1)).await;
    let _unread = c.erin_back().await;
    c.says(Needs::Text, &[TEXTS]).await;
    c.erin_browser.none().await;
    c.mention_erin().await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    c.erin_browser.none().await;
}

#[tokio::test]
async fn a_vanished_device_that_asked_for_every_message_is_woken_for_any() {
    let mut c = community_with(true, within(1)).await;
    let _unread = c.erin_back().await;
    c.says(Needs::Text, &[TEXTS]).await;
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
    let mut c = community_with(false, within(2)).await;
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
    let mut c = community_with(false, within(2)).await;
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
    let mut c = community_with(false, within(2)).await;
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
    let mut c = community_with(false, within(2)).await;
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
    let mut c = community_with(false, within(2)).await;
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
    let mut c = community_with(false, within(2)).await;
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
    let mut c = community_with(false, within(2)).await;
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
    let mut c = community_with(false, within(2)).await;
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
    let mut c = community_with(false, within(2)).await;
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
    let mut c = community_with(false, within(3)).await;
    let unread = c.erin_back().await;
    c.mention_erin().await;
    drop(unread);
    c.erin_browser.none().await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    c.erin_browser.none().await;
}

#[tokio::test]
async fn a_vanished_device_of_someone_removed_since_is_not_woken() {
    let mut c = community_with(false, within(3)).await;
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
    let mut c = community_with(false, within(1)).await;
    c.mention_erin().await;
    c.erin_browser.next().await;
    let _unread = c.erin_back().await;
    c.mention_erin().await;
    c.erin_browser.none().await;
    tokio::time::sleep(Duration::from_secs(22)).await;
    assert_eq!(c.erin_browser.next().await["k"], "mention");
    c.erin_browser.none().await;
}

/// Whoever sends an item again tells its recipient's open apps, and rings no
/// phone: anyone could keep one ringing so.
#[tokio::test]
async fn an_item_sent_again_rings_no_phone() {
    use moose_core::inbox::{Kind, SEALED_BYTES, sign_item};
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.push_any_endpoint = true;
    })
    .await;
    let bob = Person::new();
    Client::login(&server, &bob).await;
    make_home_account(&server, &bob, "bob").await;
    let http = reqwest::Client::new();
    let alice = Person::new();
    account_for(&server.pool, &alice).await;
    let post = async || {
        let kind = Kind::FriendRequest;
        let sealed = vec![7; SEALED_BYTES];
        let item = sign_item(alice.signer(), [1; 16], bob.id(), now(), kind, sealed);
        let id = B64.encode(bob.id().as_bytes());
        let url = format!("http://{}/v1/inbox/{id}", server.addr);
        let posted = http
            .post(url)
            .json(&json!({ "item": B64.encode(item.encode_to_vec()) }));
        assert_eq!(posted.send().await.unwrap().status(), 204);
    };
    let mut rings = subscribed(&server, "bob", &SigningKey::generate().public()).await;
    post().await;
    rings.next().await;
    // A new one: one phone rings only every 30 seconds.
    let mut stays = subscribed(&server, "bob", &SigningKey::generate().public()).await;
    for _ in 0..3 {
        post().await;
    }
    stays.none().await;
}
