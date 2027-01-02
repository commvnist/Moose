//! Calls against a real LiveKit server: tokens it accepts, who is in a
//! call and who hears of it, webhooks it signs, and devices taken out of a
//! call when the log takes away their right.
//!
//! Set MOOSE_TEST_LIVEKIT to a `livekit-server` binary (1.13); each test
//! starts its own on free local ports. A test participant connects only
//! LiveKit's signalling WebSocket, which is enough for LiveKit to list it.

mod common;

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use common::*;
use moose_core::permissions::Permissions;
use moose_server::calls;
use moose_server::config::LiveKitConfig;
use serde_json::{Value, json};
use sha2::Digest;

const KEY: &str = "moose";
const SECRET: &str = "a-test-secret-of-at-least-32-chars";

/// A local port no other test of this run takes, free now for TCP and
/// UDP. Ports the system hands out for the asking could be handed to two
/// tests at once, whose LiveKits would then share rooms.
fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    // Below the range the system hands out (32768 and up on Linux).
    let base = 20_000 + (std::process::id() % 1_200) as u16 * 10;
    loop {
        let port = base.wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed));
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
            && std::net::UdpSocket::bind(("127.0.0.1", port)).is_ok()
        {
            return port;
        }
    }
}

/// A LiveKit server, stopped when dropped.
struct LiveKit {
    port: u16,
    child: Child,
    log: std::path::PathBuf,
}

impl Drop for LiveKit {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // A failing test keeps LiveKit's config and log for reading.
        if !std::thread::panicking()
            && let Some(dir) = self.log.parent()
        {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl LiveKit {
    fn config(port: u16) -> LiveKitConfig {
        LiveKitConfig {
            public_url: format!("ws://127.0.0.1:{port}"),
            api_url: format!("http://127.0.0.1:{port}"),
            api_key: KEY.into(),
            api_secret: SECRET.into(),
        }
    }

    /// Starts LiveKit on `port`, posting webhooks to `server`, logging at
    /// the level the deployment uses.
    async fn start(port: u16, server: SocketAddr) -> Self {
        let binary = std::env::var("MOOSE_TEST_LIVEKIT").expect(
            "set MOOSE_TEST_LIVEKIT to a livekit-server 1.13 binary (from the livekit/livekit-server image)",
        );
        let deployed = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/livekit.yaml"),
        )
        .unwrap();
        let level = deployed
            .lines()
            .find_map(|l| l.trim().strip_prefix("level:"))
            .expect("deploy/livekit.yaml sets a log level")
            .trim()
            .to_string();
        let dir = std::env::temp_dir().join(format!("moose-livekit-{port}"));
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("livekit.yaml");
        std::fs::write(
            &config,
            format!(
                "port: {port}\nrtc:\n  tcp_port: {}\n  udp_port: {}\n  use_external_ip: false\n\
                 keys:\n  {KEY}: {SECRET}\nwebhook:\n  api_key: {KEY}\n  urls: [http://{server}/v1/livekit/webhook]\n\
                 logging:\n  level: {level}\n",
                free_port(),
                free_port()
            ),
        )
        .unwrap();
        let log = dir.join("livekit.log");
        let child = Command::new(binary)
            .args(["--config", config.to_str().unwrap(), "--bind", "127.0.0.1"])
            .stdout(std::fs::File::create(&log).unwrap())
            .stderr(Stdio::from(
                std::fs::File::create(dir.join("livekit.err")).unwrap(),
            ))
            .spawn()
            .expect("start livekit-server");
        let mut livekit = LiveKit { port, child, log };
        for _ in 0..100 {
            if let Some(status) = livekit.child.try_wait().unwrap() {
                panic!("LiveKit on port {port} stopped: {status}");
            }
            if tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_ok()
            {
                return livekit;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("LiveKit didn't start on port {port}");
    }

    async fn api(&self, method: &str, room: &str, body: Value) -> Value {
        let token = calls::sign(
            SECRET,
            &json!({ "iss": KEY, "exp": now() + 60, "video": { "roomAdmin": true, "room": room } }),
        );
        reqwest::Client::new()
            .post(format!(
                "http://127.0.0.1:{}/twirp/livekit.RoomService/{method}",
                self.port
            ))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    /// Each participant's identity in `room`, with what it may publish.
    async fn participants(&self, room: &str) -> Vec<(String, Vec<String>)> {
        let listed = self
            .api("ListParticipants", room, json!({ "room": room }))
            .await;
        listed["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                let sources = p["permission"]["can_publish_sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|s| s.as_str().unwrap().to_string())
                    .collect();
                (p["identity"].as_str().unwrap().to_string(), sources)
            })
            .collect()
    }

    /// Waits until `room`'s participants satisfy `done`.
    async fn wait_for(&self, room: &str, done: impl Fn(&[(String, Vec<String>)]) -> bool) {
        for _ in 0..100 {
            if done(&self.participants(room).await) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!(
            "room {room} never got there: {:?}",
            self.participants(room).await
        );
    }
}

/// A founded server with LiveKit, its owner signed in.
async fn with_livekit() -> (TestServer, Person, Client, LiveKit) {
    let port = free_port();
    let (server, owner, client) =
        founded_with(|config| config.livekit = Some(LiveKit::config(port))).await;
    let livekit = LiveKit::start(port, server.addr).await;
    (server, owner, client, livekit)
}

async fn create_voice(client: &mut Client, owner: &Person, name: &str) -> u64 {
    create_channel(client, owner, pb::ChannelKind::Voice, name).await
}

async fn create_channel(
    client: &mut Client,
    owner: &Person,
    kind: pb::ChannelKind,
    name: &str,
) -> u64 {
    let entry = client
        .entry(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                kind: kind.into(),
                name: name.into(),
                ..Default::default()
            }),
        )
        .await;
    client.submit(entry).await.unwrap().sequence
}

async fn change(client: &mut Client, owner: &Person, change: Change) {
    let entry = client.entry(&owner.identity, change).await;
    client.submit(entry).await.unwrap();
}

/// Bob, a member signed in.
async fn bob_joins(
    server: &TestServer,
    owner: &Person,
    owner_client: &mut Client,
) -> (Person, Client) {
    change(owner_client, owner, invite(b"bob-code")).await;
    let bob = Person::new();
    let (mut bob_client, _) = Client::login(server, &bob).await;
    let entry = bob_client
        .entry(&bob.identity, join(&bob, b"bob-code"))
        .await;
    bob_client.submit(entry).await.unwrap();
    (bob, bob_client)
}

fn deny(channel: u64, bits: Permissions) -> Change {
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(pb::set_overwrite::Subject::Role(
            moose_core::community::EVERYONE,
        )),
        allow: 0,
        deny: bits.0,
    })
}

async fn join_voice(client: &mut Client, channel: u64) -> Result<pb::VoiceToken, pb::Error> {
    client
        .request(Request::JoinVoice(pb::JoinVoice { channel }))
        .await
        .map(|r| match r {
            Reply::VoiceToken(t) => t,
            other => panic!("unexpected reply {other:?}"),
        })
}

/// Connects LiveKit's signalling with `token`, as an app joining the call
/// would first; LiveKit lists the participant from then on.
async fn connect(
    token: &pb::VoiceToken,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    let url = format!(
        "{}/rtc?access_token={}&protocol=16",
        token.livekit_url, token.token
    );
    let (socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    socket
}

fn device_name(person: &Person) -> String {
    URL_SAFE_NO_PAD.encode(person.device.public().as_bytes())
}

async fn voice(client: &mut Client) -> pb::Voice {
    match client
        .request(Request::GetVoice(pb::GetVoice {}))
        .await
        .unwrap()
    {
        Reply::Voice(v) => v,
        other => panic!("unexpected reply {other:?}"),
    }
}

#[tokio::test]
async fn a_call_token_admits_its_holder_publishing_only_what_the_channel_allows() {
    let (server, owner, mut owner_client, livekit) = with_livekit().await;
    let lounge = create_voice(&mut owner_client, &owner, "Lounge").await;
    let (bob, mut bob_client) = bob_joins(&server, &owner, &mut owner_client).await;
    change(&mut owner_client, &owner, deny(lounge, Permissions::VIDEO)).await;

    let token = join_voice(&mut bob_client, lounge).await.unwrap();
    assert_eq!(token.room, format!("0.{lounge}"));
    let _socket = connect(&token).await;
    let room = token.room.clone();
    livekit
        .wait_for(&room, |p| {
            p == [(
                device_name(&bob),
                vec![
                    "MICROPHONE".to_string(),
                    "SCREEN_SHARE".into(),
                    "SCREEN_SHARE_AUDIO".into(),
                ],
            )]
        })
        .await;

    // The server reads the room and tells who is in it.
    server.app.calls.sweep(&server.app).await.unwrap();
    let rooms = voice(&mut bob_client).await.rooms;
    assert_eq!(rooms.len(), 1);
    assert_eq!(rooms[0].channel, lounge);
    assert_eq!(
        rooms[0].participants,
        [pb::VoiceParticipant {
            identity: bob.id().to_vec(),
            device: bob.device.public().to_vec(),
        }]
    );
}

#[tokio::test]
async fn a_call_is_refused_without_connect_outside_voice_channels_and_without_livekit() {
    let (server, owner, mut owner_client, _livekit) = with_livekit().await;
    let lounge = create_voice(&mut owner_client, &owner, "Lounge").await;
    let (_bob, mut bob_client) = bob_joins(&server, &owner, &mut owner_client).await;
    // #general, the text channel the founding made, has no call.
    let general = {
        let entry = owner_client
            .entry(
                &owner.identity,
                Change::CreateChannel(pb::CreateChannel {
                    name: "general".into(),
                    ..Default::default()
                }),
            )
            .await;
        owner_client.submit(entry).await.unwrap().sequence
    };
    let e = join_voice(&mut bob_client, general).await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::NotFound);
    change(
        &mut owner_client,
        &owner,
        deny(lounge, Permissions::CONNECT),
    )
    .await;
    let e = join_voice(&mut bob_client, lounge).await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::NotPermitted);
    // Someone who isn't a member gets nothing either.
    let stranger = Person::new();
    let (mut stranger_client, _) = Client::login(&server, &stranger).await;
    let e = join_voice(&mut stranger_client, lounge).await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::NotAMember);

    let (_plain, plain_owner, mut plain_client) = founded().await;
    let voice_channel = create_voice(&mut plain_client, &plain_owner, "Lounge").await;
    let e = join_voice(&mut plain_client, voice_channel)
        .await
        .unwrap_err();
    assert_eq!(code(&e), ErrorCode::Unavailable);
}

async fn post_webhook(server: &TestServer, body: &str, token: Option<String>) -> u16 {
    let mut request = reqwest::Client::new()
        .post(format!("http://{}/v1/livekit/webhook", server.addr))
        .header("content-type", "application/webhook+json")
        .body(body.to_string());
    if let Some(token) = token {
        request = request.header("authorization", token);
    }
    request.send().await.unwrap().status().as_u16()
}

#[tokio::test]
async fn only_a_webhook_livekit_signed_over_its_body_is_read() {
    let (server, owner, mut owner_client, _livekit) = with_livekit().await;
    let lounge = create_voice(&mut owner_client, &owner, "Lounge").await;
    let body =
        json!({ "event": "room_started", "room": { "name": format!("0.{lounge}") } }).to_string();
    let digest = STANDARD.encode(sha2::Sha256::digest(body.as_bytes()));
    let signed = |secret: &str, key: &str, sha: &str| {
        calls::sign(
            secret,
            &json!({ "iss": key, "exp": now() + 300, "sha256": sha }),
        )
    };
    assert_eq!(post_webhook(&server, &body, None).await, 401);
    assert_eq!(
        post_webhook(
            &server,
            &body,
            Some(signed("another-secret-of-at-least-32-chars", KEY, &digest))
        )
        .await,
        401
    );
    assert_eq!(
        post_webhook(&server, &body, Some(signed(SECRET, "other", &digest))).await,
        401
    );
    let other_body = STANDARD.encode(sha2::Sha256::digest(b"another body"));
    assert_eq!(
        post_webhook(&server, &body, Some(signed(SECRET, KEY, &other_body))).await,
        401
    );
    assert_eq!(
        post_webhook(&server, &body, Some(signed(SECRET, KEY, &digest))).await,
        200
    );
    // LiveKit sends the bare token; a Bearer prefix is taken too.
    let bearer = format!("Bearer {}", signed(SECRET, KEY, &digest));
    assert_eq!(post_webhook(&server, &body, Some(bearer)).await, 200);
}

#[tokio::test]
async fn only_members_who_may_view_a_channel_hear_who_is_in_its_call() {
    let (server, owner, mut owner_client, livekit) = with_livekit().await;
    let staff = create_voice(&mut owner_client, &owner, "Staff").await;
    let (_bob, mut bob_client) = bob_joins(&server, &owner, &mut owner_client).await;
    change(
        &mut owner_client,
        &owner,
        deny(staff, Permissions::VIEW_CHANNEL),
    )
    .await;

    let token = join_voice(&mut owner_client, staff).await.unwrap();
    let _socket = connect(&token).await;
    livekit.wait_for(&token.room, |p| p.len() == 1).await;
    // Once the server reads the room it tells the channel's viewers: the
    // owner hears, Bob doesn't.
    server.app.calls.sweep(&server.app).await.unwrap();
    let heard = owner_client
        .event_where(|e| match e {
            pb::event::Event::VoiceChanged(v) if !v.participants.is_empty() => Some(v),
            _ => None,
        })
        .await;
    assert_eq!(heard.channel, staff);
    assert_eq!(heard.participants[0].identity, owner.id().to_vec());
    assert_eq!(voice(&mut owner_client).await.rooms.len(), 1);
    assert!(voice(&mut bob_client).await.rooms.is_empty());
    // Bob's connection got nothing about it meanwhile: everything it was
    // sent up to now, read until it falls quiet.
    while let Ok(event) = tokio::time::timeout(Duration::from_millis(500), bob_client.event()).await
    {
        assert!(
            !matches!(event, pb::event::Event::VoiceChanged(_)),
            "Bob heard of a call he can't view: {event:?}"
        );
    }
}

#[tokio::test]
async fn a_member_who_loses_the_right_leaves_the_call_and_a_rejoin_is_removed_by_the_next_sweep() {
    let log = Log::of_all_threads();
    let (server, owner, mut owner_client, livekit) = with_livekit().await;
    let lounge = create_voice(&mut owner_client, &owner, "Lounge").await;
    let (bob, mut bob_client) = bob_joins(&server, &owner, &mut owner_client).await;
    let token = join_voice(&mut bob_client, lounge).await.unwrap();
    let room = token.room.clone();
    let _socket = connect(&token).await;
    livekit
        .wait_for(&room, |p| {
            p.len() == 1 && p[0].1.contains(&"MICROPHONE".into())
        })
        .await;

    // Speak taken away: Bob stays, publishing no microphone.
    change(&mut owner_client, &owner, deny(lounge, Permissions::SPEAK)).await;
    livekit
        .wait_for(&room, |p| {
            p.len() == 1 && !p[0].1.contains(&"MICROPHONE".into())
        })
        .await;

    // Kicked: Bob is taken out of the room.
    change(
        &mut owner_client,
        &owner,
        Change::Kick(pb::Kick {
            member: bob.id().to_vec(),
            ..Default::default()
        }),
    )
    .await;
    livekit.wait_for(&room, |p| p.is_empty()).await;

    // His token is still unexpired; a rejoin with it, whose webhook never
    // comes (none does until media flows), is taken out by the next sweep.
    let _again = connect(&token).await;
    livekit.wait_for(&room, |p| p.len() == 1).await;
    server.app.calls.sweep(&server.app).await.unwrap();
    livekit.wait_for(&room, |p| p.is_empty()).await;
    assert!(voice(&mut owner_client).await.rooms.is_empty());
    let line = log.line("removing a participant").await;
    for told in [&device_name(&bob), &room] {
        assert!(!line.contains(told), "{line}");
    }
}

#[tokio::test]
async fn a_suspended_account_is_taken_out_of_its_calls_at_once() {
    let (server, owner, mut owner_client, livekit) = with_livekit().await;
    let lounge = create_voice(&mut owner_client, &owner, "Lounge").await;
    let (bob, mut bob_client) = bob_joins(&server, &owner, &mut owner_client).await;
    let token = join_voice(&mut bob_client, lounge).await.unwrap();
    let _socket = connect(&token).await;
    livekit.wait_for(&token.room, |p| p.len() == 1).await;
    make_home_account(&server, &bob, "bob").await;
    let suspended = moose_server::operator::suspend(&server.pool, "bob").await;
    suspended.unwrap();
    livekit.wait_for(&token.room, |p| p.is_empty()).await;
}

#[tokio::test]
async fn livekit_at_the_deployed_log_level_logs_no_participant_address() {
    // At warn level LiveKit logs a failed write to a dropped connection
    // with both addresses and the participant: only now and then, so the
    // level itself is checked as well as a run that provokes such writes.
    let deployed = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/livekit.yaml"),
    )
    .unwrap();
    assert!(
        deployed.lines().any(|l| l.trim() == "level: error"),
        "deploy/livekit.yaml must log errors only"
    );
    let (server, owner, mut owner_client, livekit) = with_livekit().await;
    let lounge = create_voice(&mut owner_client, &owner, "Lounge").await;
    let token = join_voice(&mut owner_client, lounge).await.unwrap();
    let socket = connect(&token).await;
    livekit.wait_for(&token.room, |p| p.len() == 1).await;
    // The connection drops without a goodbye, and LiveKit then writes to
    // it: at warn level it logs the failed write with both addresses.
    drop(socket);
    livekit
        .api(
            "RemoveParticipant",
            &token.room,
            json!({ "room": token.room, "identity": device_name(&owner) }),
        )
        .await;
    livekit.wait_for(&token.room, |p| p.is_empty()).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    server.app.calls.sweep(&server.app).await.unwrap();
    let dir = livekit.log.parent().unwrap().to_path_buf();
    let logged = std::fs::read_to_string(&livekit.log).unwrap()
        + &std::fs::read_to_string(dir.join("livekit.err")).unwrap();
    assert!(
        !logged.contains("127.0.0.1:"),
        "LiveKit logged an address:\n{logged}"
    );
    assert!(
        !logged.contains(&device_name(&owner)),
        "LiveKit logged a participant:\n{logged}"
    );
}

/// Posts the webhook LiveKit would send for `event` in `room`, signed as
/// LiveKit signs.
async fn livekit_webhook(server: &TestServer, event: &str, room: &str, identity: &str) -> u16 {
    let body = json!({
        "event": event,
        "room": { "name": room },
        "participant": { "identity": identity },
    })
    .to_string();
    let digest = STANDARD.encode(sha2::Sha256::digest(body.as_bytes()));
    let signed = calls::sign(
        SECRET,
        &json!({ "iss": KEY, "exp": now() + 300, "sha256": digest }),
    );
    post_webhook(server, &body, Some(signed)).await
}

#[tokio::test]
async fn a_kicked_members_rejoin_is_removed_on_livekits_webhook() {
    let (server, owner, mut owner_client, livekit) = with_livekit().await;
    let lounge = create_voice(&mut owner_client, &owner, "Lounge").await;
    let (bob, mut bob_client) = bob_joins(&server, &owner, &mut owner_client).await;
    let token = join_voice(&mut bob_client, lounge).await.unwrap();
    let _socket = connect(&token).await;
    livekit.wait_for(&token.room, |p| p.len() == 1).await;
    change(
        &mut owner_client,
        &owner,
        Change::Kick(pb::Kick {
            member: bob.id().to_vec(),
            ..Default::default()
        }),
    )
    .await;
    livekit.wait_for(&token.room, |p| p.is_empty()).await;
    // A rejoin with the unexpired token, then the participant_joined
    // LiveKit sends once media flows (signalling alone sends none).
    let _again = connect(&token).await;
    livekit.wait_for(&token.room, |p| p.len() == 1).await;
    assert_eq!(
        livekit_webhook(
            &server,
            "participant_joined",
            &token.room,
            &device_name(&bob)
        )
        .await,
        200
    );
    livekit.wait_for(&token.room, |p| p.is_empty()).await;
}

#[tokio::test]
async fn a_private_servers_calls_are_joined_through_its_door() {
    let port = free_port();
    let door = "00112233445566778899aabbccddeeff";
    let before = "ffeeddccbbaa99887766554433221100";
    let (server, owner, mut client) = founded_with(|c| {
        c.door = moose_server::doors::Door::parse(door);
        c.door_before = moose_server::doors::Door::parse(before);
        c.private = true;
        let public_url = format!("wss://{DOMAIN}");
        c.livekit = Some(moose_server::config::LiveKitConfig {
            public_url,
            ..LiveKit::config(port)
        });
    })
    .await;
    let _livekit = LiveKit::start(port, server.addr).await;
    let lounge = create_voice(&mut client, &owner, "Lounge").await;
    let token = join_voice(&mut client, lounge).await.unwrap();
    assert_eq!(token.livekit_url, format!("wss://{DOMAIN}/{door}"));

    // Someone banned shares a conversation with the owner: a call there
    // gives them the door they came through, and no newer one.
    let bob = Person::new();
    make_home_account(&server, &owner, "owner").await;
    let space = client.create_space(pb::SpaceKind::Group).await.unwrap();
    let ban = Change::Ban(pb::Ban {
        member: bob.id().to_vec(),
        ..Default::default()
    });
    change(&mut client, &owner, ban).await;
    client.open_space(space).await.unwrap();
    client
        .submit(found_conversation(&owner, pb::SpaceKind::Group))
        .await
        .unwrap();
    change(&mut client, &owner, invite_for(b"bob", &bob)).await;
    let chat = create_channel(&mut client, &owner, pb::ChannelKind::Text, "chat").await;
    let (mut at, _) = Client::login(&server, &bob).await;
    at.open_space(space).await.unwrap();
    let entry = at.entry(&bob.identity, join(&bob, b"bob")).await;
    at.submit(entry).await.unwrap();
    let through = async |way: Option<&str>| {
        let (mut at, challenge) = match way {
            Some(way) => Client::open_through(&server, way).await,
            None => Client::open(&server).await,
        };
        let document = bob.document(1, vec![]);
        at.sign_in(&bob, document, challenge).await.unwrap();
        assert_eq!(at.open_space(space).await.unwrap().door, "");
        join_voice(&mut at, chat).await
    };
    let token = through(Some(before)).await.unwrap();
    assert_eq!(token.livekit_url, format!("wss://{DOMAIN}/{before}"));
    for ended in [None, Some("0123456789abcdef0123456789abcdef")] {
        let refused = through(ended).await.unwrap_err();
        assert_eq!(code(&refused), ErrorCode::NotPermitted);
        assert!(!refused.message.contains(door), "the door is in it");
    }
}

#[tokio::test]
async fn an_entry_rechecks_a_room_livekit_has_but_the_server_never_stored() {
    let port = free_port();
    let (server, owner, mut owner_client) =
        founded_with(|config| config.livekit = Some(LiveKit::config(port))).await;
    // Webhooks lost: LiveKit posts them where nothing listens.
    let livekit = LiveKit::start(port, "127.0.0.1:9".parse().unwrap()).await;
    let lounge = create_voice(&mut owner_client, &owner, "Lounge").await;
    let (_bob, mut bob_client) = bob_joins(&server, &owner, &mut owner_client).await;
    let token = join_voice(&mut bob_client, lounge).await.unwrap();
    // JoinVoice's own reading finds the room not there yet.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let _socket = connect(&token).await;
    livekit
        .wait_for(&token.room, |p| {
            p.len() == 1 && p[0].1.contains(&"MICROPHONE".into())
        })
        .await;
    assert!(
        voice(&mut owner_client).await.rooms.is_empty(),
        "nothing stored yet"
    );
    change(&mut owner_client, &owner, deny(lounge, Permissions::SPEAK)).await;
    livekit
        .wait_for(&token.room, |p| {
            p.len() == 1 && !p[0].1.contains(&"MICROPHONE".into())
        })
        .await;
}

/// A stand-in for LiveKit's room service that answers the first
/// ListParticipants (an empty room) only after a second one (Bob in it)
/// has been answered, or after 1.5 seconds: two readings overlapping, the
/// older finishing last.
async fn overlapping_room_service(
    bob: &Person,
) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use axum::routing::post;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let asked = Arc::new(AtomicUsize::new(0));
    let second_answered = Arc::new(tokio::sync::Notify::new());
    let participant = json!({
        "identity": device_name(bob),
        "name": URL_SAFE_NO_PAD.encode(bob.id().as_bytes()),
        "permission": { "can_publish_sources": ["MICROPHONE", "CAMERA", "SCREEN_SHARE", "SCREEN_SHARE_AUDIO"] },
    });
    let counter = asked.clone();
    let app = axum::Router::new().route(
        "/twirp/livekit.RoomService/{method}",
        post(
            move |axum::extract::Path(method): axum::extract::Path<String>| {
                let counter = counter.clone();
                let second_answered = second_answered.clone();
                let participant = participant.clone();
                async move {
                    match method.as_str() {
                        "ListRooms" => axum::Json(json!({ "rooms": [] })),
                        "ListParticipants" => {
                            if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                                let _ = tokio::time::timeout(
                                    Duration::from_millis(1_500),
                                    second_answered.notified(),
                                )
                                .await;
                                tokio::time::sleep(Duration::from_millis(200)).await;
                                axum::Json(json!({ "participants": [] }))
                            } else {
                                second_answered.notify_one();
                                axum::Json(json!({ "participants": [participant] }))
                            }
                        }
                        _ => axum::Json(json!({})),
                    }
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (port, asked)
}

#[tokio::test]
async fn an_older_reading_of_a_room_never_replaces_a_newer_one() {
    let bob = Person::new();
    let (port, asked) = overlapping_room_service(&bob).await;
    let (server, owner, mut owner_client) =
        founded_with(|config| config.livekit = Some(LiveKit::config(port))).await;
    let lounge = create_voice(&mut owner_client, &owner, "Lounge").await;
    change(&mut owner_client, &owner, invite(b"bob-code")).await;
    let (mut bob_client, _) = Client::login(&server, &bob).await;
    let entry = bob_client
        .entry(&bob.identity, join(&bob, b"bob-code"))
        .await;
    bob_client.submit(entry).await.unwrap();
    // Readings the server made of its own accord (entries, JoinVoice)
    // are over: the stand-in counts from here.
    tokio::time::sleep(Duration::from_millis(500)).await;
    asked.store(0, std::sync::atomic::Ordering::SeqCst);
    let community = &server.app.community;
    let first = server
        .app
        .calls
        .refresh_room(&server.app, community, lounge);
    let second = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        server
            .app
            .calls
            .refresh_room(&server.app, community, lounge)
            .await
    };
    let (a, b) = tokio::join!(first, second);
    a.unwrap();
    b.unwrap();
    let rooms = voice(&mut owner_client).await.rooms;
    assert_eq!(rooms.len(), 1, "the newer reading, with Bob, is kept");
    assert_eq!(rooms[0].participants[0].identity, bob.id().to_vec());
}

#[tokio::test]
async fn a_room_service_that_answers_a_bare_404_is_a_failure_not_an_empty_room() {
    let port = free_port();
    let (server, _owner, _client) = founded_with(|config| {
        let mut wrong = LiveKit::config(port);
        wrong.api_url = format!("http://127.0.0.1:{port}/nowhere");
        config.livekit = Some(wrong);
    })
    .await;
    let _livekit = LiveKit::start(port, server.addr).await;
    let swept = server.app.calls.sweep(&server.app).await;
    assert!(
        swept.is_err(),
        "a wrong address read as no calls: {swept:?}"
    );
}

#[tokio::test]
async fn forgetting_another_spaces_call_tells_this_community_nothing() {
    let (server, owner, mut owner_client, livekit) = with_livekit().await;
    let lounge = create_voice(&mut owner_client, &owner, "Lounge").await;
    let token = join_voice(&mut owner_client, lounge).await.unwrap();
    let _socket = connect(&token).await;
    livekit.wait_for(&token.room, |p| p.len() == 1).await;
    server.app.calls.sweep(&server.app).await.unwrap();
    // A stored call of a space that doesn't load (gone a moment ago), on
    // the same channel number as this community's live call.
    sqlx::query(
        "INSERT INTO call_rooms (room, space, channel, participants) VALUES ($1, 999, $2, $3)",
    )
    .bind(format!("999.{lounge}"))
    .bind(lounge as i64)
    .bind(json!([{ "identity": "x", "device": "y" }]))
    .execute(&server.pool)
    .await
    .unwrap();
    while tokio::time::timeout(Duration::from_millis(300), owner_client.event())
        .await
        .is_ok()
    {}
    server.app.calls.sweep(&server.app).await.unwrap();
    while let Ok(event) =
        tokio::time::timeout(Duration::from_millis(500), owner_client.event()).await
    {
        if let pb::event::Event::VoiceChanged(v) = event {
            assert!(
                !v.participants.is_empty(),
                "this community was told its live call ended: {v:?}"
            );
        }
    }
    assert_eq!(
        voice(&mut owner_client).await.rooms[0].participants.len(),
        1
    );
}

#[tokio::test]
async fn a_conversations_call_has_a_room_of_its_own_here() {
    let (server, owner, mut client, livekit) = with_livekit().await;
    make_home_account(&server, &owner, "owner").await;
    let space = client.create_space(pb::SpaceKind::Group).await.unwrap();
    client.open_space(space).await.unwrap();
    client
        .submit(found_conversation(&owner, pb::SpaceKind::Group))
        .await
        .unwrap();
    let chat = create_channel(&mut client, &owner, pb::ChannelKind::Text, "chat").await;
    let token = join_voice(&mut client, chat).await.unwrap();
    assert_eq!(token.room, format!("{space}.{chat}"));
    let _socket = connect(&token).await;
    livekit.wait_for(&token.room, |p| p.len() == 1).await;
    server.app.calls.sweep(&server.app).await.unwrap();
    let rooms = voice(&mut client).await.rooms;
    assert_eq!(rooms.len(), 1);
    assert_eq!(rooms[0].channel, chat);
    assert_eq!(rooms[0].participants[0].identity, owner.id().to_vec());
}

/// A call that can't be forgotten holds up no other the sweep forgets.
#[tokio::test]
async fn one_call_the_sweep_fails_on_holds_up_no_other() {
    let (server, _owner, _client, _livekit) = with_livekit().await;
    for channel in [101i64, 102] {
        sqlx::query(
            "INSERT INTO call_rooms (room, space, channel, participants, updated_at)
             VALUES ('0.' || $1, 0, $1, jsonb_build_array(jsonb_build_object('identity', 'x', 'device', 'y')), now() - interval '1 hour')",
        )
        .bind(channel)
        .execute(&server.pool)
        .await
        .unwrap();
    }
    for sql in [
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql
         AS $$ BEGIN RAISE EXCEPTION 'refused'; END $$",
        "CREATE TRIGGER refuse BEFORE UPDATE OR DELETE ON call_rooms
         FOR EACH ROW WHEN (OLD.channel = 101) EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(sql).execute(&server.pool).await.unwrap();
    }
    let swept = server.app.calls.sweep(&server.app).await;
    assert!(swept.is_err(), "the failure is reported");
    let left: Vec<i64> = sqlx::query_scalar("SELECT channel FROM call_rooms")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert_eq!(left, vec![101]);
}
