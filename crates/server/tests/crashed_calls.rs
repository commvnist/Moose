//! A LiveKit that dies and comes back, against a real one that keeps its
//! rooms in Valkey as a deployed one does: who it no longer carries leaves
//! the call shown, and whoever it carries never does.
//!
//! Set MOOSE_TEST_LIVEKIT to a `livekit-server` binary (1.13) and
//! MOOSE_TEST_VALKEY_URL to a Valkey, whose database 9 the test empties
//! and fills. One test, and one run at a time on a Valkey (`alone`), since
//! LiveKits that share one answer for each other's rooms: what they tell
//! each other passes between its databases.

mod common;

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use common::*;
use moose_server::calls::sign;
use moose_server::config::LiveKitConfig;
use moose_server::crashed_calls::ROUNDS;
use serde_json::{Value, json};

const KEY: &str = "moose";
const SECRET: &str = "a-test-secret-of-at-least-32-chars";

struct LiveKit {
    config: std::path::PathBuf,
    port: u16,
    child: Child,
}

fn valkey() -> String {
    std::env::var("MOOSE_TEST_VALKEY_URL")
        .expect("set MOOSE_TEST_VALKEY_URL to a Valkey the test may use")
}

/// Waits until no other run uses the Valkey, and keeps it for this one
/// until the test ends; one that died gives it up within 10 seconds.
async fn alone() {
    let client = redis::Client::open(valkey()).unwrap();
    let mut held = client.get_multiplexed_async_connection().await.unwrap();
    let mut claim = redis::cmd("SET");
    claim
        .arg("moose-crashed-calls")
        .arg("held")
        .arg("NX")
        .arg("EX")
        .arg(10);
    let started = std::time::Instant::now();
    while claim
        .query_async::<Option<String>>(&mut held)
        .await
        .unwrap()
        .is_none()
    {
        assert!(
            started.elapsed() < Duration::from_secs(600),
            "another run kept the Valkey for 10 minutes"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let _: () = redis::cmd("EXPIRE")
                .arg("moose-crashed-calls")
                .arg(10)
                .query_async(&mut held)
                .await
                .unwrap();
        }
    });
}

impl LiveKit {
    fn run(config: &std::path::Path) -> Child {
        let binary = std::env::var("MOOSE_TEST_LIVEKIT")
            .expect("set MOOSE_TEST_LIVEKIT to a livekit-server 1.13 binary");
        Command::new(binary)
            .args(["--config", config.to_str().unwrap(), "--bind", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start livekit-server")
    }

    async fn start(port: u16) -> Self {
        let valkey = valkey();
        let client = redis::Client::open(format!("{}/9", valkey.trim_end_matches('/'))).unwrap();
        let mut database = client.get_multiplexed_async_connection().await.unwrap();
        let _: () = redis::cmd("FLUSHDB")
            .query_async(&mut database)
            .await
            .unwrap();
        let valkey = valkey.trim_start_matches("redis://").trim_end_matches('/');
        let config = std::env::temp_dir().join(format!("moose-crashed-{port}.yaml"));
        std::fs::write(
            &config,
            format!(
                "port: {port}\nrtc:\n  tcp_port: {}\n  udp_port: {}\n  use_external_ip: false\n\
                 keys:\n  {KEY}: {SECRET}\nredis:\n  address: {valkey}\n  db: 9\n",
                free_port(),
                free_port()
            ),
        )
        .unwrap();
        let mut livekit = LiveKit {
            child: Self::run(&config),
            config,
            port,
        };
        livekit.up().await;
        livekit
    }

    async fn up(&mut self) {
        for _ in 0..100 {
            if let Some(status) = self.child.try_wait().unwrap() {
                panic!("LiveKit stopped: {status}");
            }
            if tokio::net::TcpStream::connect(("127.0.0.1", self.port))
                .await
                .is_ok()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("LiveKit didn't start");
    }

    /// Dies without a word to anyone, and starts again.
    async fn crash(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
        self.child = Self::run(&self.config);
        self.up().await;
    }

    /// How many LiveKit lists in `room`.
    async fn lists(&self, room: &str) -> usize {
        let token = sign(
            SECRET,
            &json!({ "iss": KEY, "exp": now() + 60, "video": { "roomAdmin": true, "room": room } }),
        );
        let answer: Value = reqwest::Client::new()
            .post(format!(
                "http://127.0.0.1:{}/twirp/livekit.RoomService/ListParticipants",
                self.port
            ))
            .bearer_auth(token)
            .json(&json!({ "room": room }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        answer["participants"].as_array().map_or(0, Vec::len)
    }
}

impl Drop for LiveKit {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.config);
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn submit(client: &mut Client, person: &Person, change: Change) -> u64 {
    let entry = client.entry(&person.identity, change).await;
    client.submit(entry).await.unwrap().sequence
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Joins the call as an app does first: LiveKit carries the person from
/// then on, sending nothing.
async fn joins(client: &mut Client, channel: u64) -> (Socket, String) {
    let joined = client
        .request(Request::JoinVoice(pb::JoinVoice {
            channel,
            via: String::new(),
            sealed: true,
        }))
        .await;
    let Ok(Reply::VoiceToken(token)) = joined else {
        panic!("no token: {joined:?}");
    };
    let url = format!(
        "{}/rtc?access_token={}&protocol=16",
        token.livekit_url, token.token
    );
    let (socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    (socket, token.room)
}

/// The person's app closes its connection, and the server has seen it.
async fn closes(server: &TestServer, person: &Person, client: Client) {
    drop(client);
    let device = person.device.public();
    for _ in 0..100 {
        if !server.app.events.is_connected(0, &device) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("still connected");
}

/// Rounds of asking, then what the sweep makes of them.
async fn rounds(server: &TestServer, n: u32) {
    for round in 1..=n {
        if let Err(e) = server.app.calls.crashed.round(&server.app).await {
            panic!("round {round} of {n} failed: {e}");
        }
    }
    if let Err(e) = server.app.calls.sweep(&server.app).await {
        panic!("the sweep after {n} rounds failed: {e}");
    }
}

/// The devices shown in calls.
async fn shown(server: &TestServer) -> i64 {
    sqlx::query_scalar(
        "SELECT coalesce(sum(jsonb_array_length(participants::jsonb)), 0)::bigint FROM call_rooms",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn only_who_a_crashed_livekit_no_longer_carries_leaves_the_call() {
    alone().await;
    let port = free_port();
    let (server, owner, mut owner_client) = founded_with(|config| {
        config.livekit = Some(LiveKitConfig {
            public_url: format!("ws://127.0.0.1:{port}"),
            api_url: format!("http://127.0.0.1:{port}"),
            api_key: KEY.into(),
            api_secret: SECRET.into(),
        });
    })
    .await;
    let mut livekit = LiveKit::start(port).await;
    let lounge = submit(
        &mut owner_client,
        &owner,
        Change::CreateChannel(pb::CreateChannel {
            kind: pb::ChannelKind::Voice.into(),
            name: "Lounge".into(),
            ..Default::default()
        }),
    )
    .await;
    submit(&mut owner_client, &owner, invite(b"bob-code")).await;
    let bob = Person::new();
    let (mut bob_client, _) = Client::login(&server, &bob).await;
    submit(&mut bob_client, &bob, join(&bob, b"bob-code")).await;

    // Both are carried, silent, and their apps lose their connections here.
    let (_owner_media, room) = joins(&mut owner_client, lounge).await;
    let (_bob_media, _) = joins(&mut bob_client, lounge).await;
    closes(&server, &owner, owner_client).await;
    closes(&server, &bob, bob_client).await;
    rounds(&server, 0).await;
    rounds(&server, ROUNDS + 2).await;
    assert_eq!(shown(&server).await, 2, "who LiveKit carries stays");
    assert_eq!(livekit.lists(&room).await, 2);

    livekit.crash().await;
    rounds(&server, ROUNDS - 1).await;
    assert_eq!(shown(&server).await, 2, "a few rounds settle nothing");
    let (owner_client, _) = Client::login(&server, &owner).await;
    rounds(&server, 2).await;
    assert_eq!(shown(&server).await, 1, "whose app is connected stays");

    // Bob's app comes back, which alone changes nothing; then Bob joins.
    let (mut bob_client, _) = Client::login(&server, &bob).await;
    rounds(&server, 1).await;
    assert_eq!(shown(&server).await, 1);
    let (bob_media, _) = joins(&mut bob_client, lounge).await;
    closes(&server, &bob, bob_client).await;
    closes(&server, &owner, owner_client).await;
    rounds(&server, ROUNDS + 1).await;
    assert_eq!(shown(&server).await, 1, "Bob's new stay, not the owner's");
    assert_ne!(livekit.lists(&room).await, 0, "Bob's call goes on");

    livekit.crash().await;
    drop(bob_media);
    rounds(&server, ROUNDS + 1).await;
    assert_eq!(shown(&server).await, 0);
    for _ in 0..60 {
        if livekit.lists(&room).await == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("the dead room stays");
}
