//! Relaying: a member's device reaches a conversation hosted elsewhere
//! through its home, which keeps a replica of it, and the hub takes from
//! a home only what the member's device signed for it, once, recently,
//! and only for the home's own members; against real servers on real
//! PostgreSQL (MOOSE_TEST_DATABASE_URL).

mod common;

use std::time::{Duration, Instant};

use common::kept::*;
use common::*;
use moose_core::address::Host;
use moose_server::doors::Give;
use moose_server::peer;

const A: &str = "a.example";
const B: &str = "b.example";
const C: &str = "c.example";

/// `frame` signed by `device` for the hub `hub`'s conversation `space`.
fn hub_request(
    device: &SigningKey,
    hub: &str,
    space: u64,
    frame: pb::ClientFrame,
    time: u64,
) -> Signed {
    let request = pb::HubRequest {
        hub: hub.into(),
        space,
        frame: Some(frame),
        time,
        nonce: moose_server::random_bytes::<16>().to_vec(),
        device_key: device.public().to_vec(),
    };
    device.sign(Purpose::HubRequest, request.encode_to_vec())
}

/// Sends `request`, signed for conversation `hub_space` on a.example, as a
/// `ToHub` frame on the replica `client.space` at the client's home; its id.
async fn send_to_hub(
    client: &mut Client,
    person: &Person,
    hub_space: u64,
    request: Request,
) -> u64 {
    let id = client.next_id;
    client.next_id += 1;
    let inner = pb::ClientFrame {
        request_id: id,
        space: hub_space,
        request: Some(request),
    };
    let signed = hub_request(&person.device, A, hub_space, inner, now());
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
    id
}

/// As [`send_to_hub`]; the hub's reply. Frames the hub's stream passes on
/// meanwhile are kept as the client's events.
async fn through_home(
    client: &mut Client,
    person: &Person,
    hub_space: u64,
    request: Request,
) -> Result<Reply, pb::Error> {
    let id = send_to_hub(client, person, hub_space, request).await;
    loop {
        match client.frame().await {
            Frame::FromHub(bytes) => {
                let inner = pb::ServerFrame::decode(bytes.as_slice()).unwrap();
                assert_eq!(inner.space, hub_space, "a frame of another conversation");
                match inner.frame.unwrap() {
                    Frame::Response(r) if r.request_id == id => {
                        return match r.result.unwrap() {
                            Reply::Error(e) => Err(e),
                            other => Ok(other),
                        };
                    }
                    Frame::Event(e) => client.events.push(e),
                    other => panic!("unexpected frame from the hub {other:?}"),
                }
            }
            // The home's own refusal.
            Frame::Response(r) if r.request_id == id => {
                return match r.result.unwrap() {
                    Reply::Error(e) => Err(e),
                    other => panic!("the home answered for the hub: {other:?}"),
                };
            }
            other => panic!("unexpected frame {other:?}"),
        }
    }
}

/// The next event the hub's stream passes on.
async fn relayed_event(client: &mut Client) -> pb::event::Event {
    if !client.events.is_empty() {
        return client.events.remove(0).event.unwrap();
    }
    match client.frame().await {
        Frame::FromHub(bytes) => match pb::ServerFrame::decode(bytes.as_slice())
            .unwrap()
            .frame
            .unwrap()
        {
            Frame::Event(e) => e.event.unwrap(),
            other => panic!("expected an event, got {other:?}"),
        },
        other => panic!("expected a relayed frame, got {other:?}"),
    }
}

fn entries_of(reply: Reply) -> Vec<Signed> {
    match reply {
        Reply::Entries(e) => e.entries,
        other => panic!("unexpected reply {other:?}"),
    }
}

const DOOR: &str = "00112233445566778899aabbccddeeff";

/// What a home asks of a conversation's hub for its own accounts carries its
/// door, but not once the only one it asks for is banned there.
#[tokio::test]
async fn a_hub_gets_the_door_of_a_home_that_asks_for_someone_not_banned_there() {
    let to_a = Recorder::start().await;
    let mut all = servers_each(&[A, B], |i, _, c| {
        if i == 1 {
            c.door = moose_server::doors::Door::parse(DOOR);
            to_a.between(c, A);
        }
    })
    .await;
    let (mut b, a) = (all.pop().unwrap(), all.pop().unwrap());
    let chat = conversation(&a, pb::SpaceKind::Direct).await;
    let mut at_b_bob = at_home(&b, &chat.bob, "bob@b.example").await;
    let copy = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    let listen = format!("/v1/peer/spaces/{}/listen", chat.space);
    for door in [Some(DOOR.to_string()), None] {
        if door.is_none() {
            banned_from(&b, &chat.bob).await;
        }
        to_a.forget();
        b = b.restart_with(|_| {}).await;
        // The copy's lease was the stopped server's.
        sqlx::query("UPDATE spaces SET progress_at = NULL WHERE replica")
            .execute(&b.pool)
            .await
            .unwrap();
        let document = chat.bob.document_at("bob@b.example", 1);
        let (mut at_b_bob, _) = Client::login_with(&b, &chat.bob, document).await;
        at_b_bob.space = copy;
        let open = Request::OpenSpace(pb::OpenSpace {});
        send_to_hub(&mut at_b_bob, &chat.bob, chat.space, open).await;
        // For him, and for the copy it follows.
        for path in [listen.as_str(), "/v1/peer/heads"] {
            until(path, || async { to_a.doors(path).last() == Some(&door) }).await;
        }
    }
}

/// Bob's app reads through his home a conversation that only Carol, a
/// stranger there, asked it to copy: it counts for him from then on.
#[tokio::test]
async fn a_hub_gets_the_door_once_someone_at_home_reads_through_it() {
    let to_a = Recorder::start().await;
    let all = servers_each(&[A, B], |i, _, c| {
        if i == 1 {
            c.door = moose_server::doors::Door::parse(DOOR);
            to_a.between(c, A);
        }
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let carol = Person::new();
    let theirs = "carol@c.example";
    join_by_invite(a, &mut chat.at_a_alice, &chat.alice, &carol, theirs).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let (mut at_b, _) = Client::login_with(b, &carol, carol.document_at(theirs, 1)).await;
    at_b_bob.space = until_kept(&mut at_b, A, chat.space, &chat.root).await;
    let open = Request::OpenSpace(pb::OpenSpace::default());
    through_home(&mut at_b_bob, &chat.bob, chat.space, open)
        .await
        .unwrap();
    let listen = format!("/v1/peer/spaces/{}/listen", chat.space);
    assert_eq!(to_a.doors(&listen), [Some(DOOR.into())]);
    assert!(to_a.doors("/").contains(&None), "it was told before");
}

/// Every kind of request that a server sends another, to one that isn't told
/// its door: only someone banned there deals with it.
#[tokio::test]
async fn no_kind_of_request_gives_the_door_to_a_server_that_isnt_told() {
    let to_a = Recorder::start().await;
    let all = servers_each(&[A, B], |i, _, c| {
        c.group_mode = moose_core::encryption::GroupMode::PerChannel;
        c.answer_within = Duration::from_secs(1);
        if i == 1 {
            c.door = moose_server::doors::Door::parse(DOOR);
            to_a.between(c, A);
        }
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let carol = Person::new();
    let theirs = "carol@c.example";
    join_by_invite(a, &mut chat.at_a_alice, &chat.alice, &carol, theirs).await;
    stored_file(a, chat.space).await;
    // Bob has a conversation at home, which he would move to A.
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let mine = at_b_bob.create_space(pb::SpaceKind::Group).await.unwrap();
    at_b_bob.open_space(mine).await.unwrap();
    let found = Change::Found(pb::Found {
        name: "Mine".into(),
        owner_document: Some(chat.bob.document_at("bob@b.example", 1)),
        kind: pb::SpaceKind::Group.into(),
        ..Default::default()
    });
    let found = sign_entry(&chat.bob.identity, 0, None, now(), found);
    at_b_bob.submit(found).await.unwrap();
    banned_from(b, &chat.bob).await;
    // Carol, a stranger there, asks for a copy of the one on A.
    let (mut at_b, _) = Client::login_with(b, &carol, carol.document_at(theirs, 1)).await;
    let copy = until_kept(&mut at_b, A, chat.space, &chat.root).await;
    let document = chat.bob.document_at("bob@b.example", 1);
    let (mut at_b_bob, _) = Client::login_with(b, &chat.bob, document).await;
    at_b_bob.space = copy;
    let open = Request::OpenSpace(pb::OpenSpace::default());
    through_home(&mut at_b_bob, &chat.bob, chat.space, open)
        .await
        .unwrap();
    let read = Request::GetEntries(pb::GetEntries::default());
    through_home(&mut at_b_bob, &chat.bob, chat.space, read)
        .await
        .unwrap();
    let document = chat.bob.document_at("bob@b.example", 1);
    let (mut at_b_bob, _) = Client::login_with(b, &chat.bob, document).await;
    at_b_bob.open_space(mine).await.unwrap();
    let away = Change::HubMove(pb::HubMove {
        space: 9,
        to_domain: A.into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence: 0,
        reachability: vec![],
    });
    let entry = at_b_bob.entry(&chat.bob.identity, away).await;
    at_b_bob.submit(entry).await.unwrap_err();
    // And this one, which lands on B.
    let (mut at_a, _) =
        Client::login_with(a, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    at_a.open_space(chat.space).await.unwrap();
    until("the hub is asked for its head", || async {
        !to_a.doors("/v1/peer/heads").is_empty()
    })
    .await;
    move_there(&mut at_a, &chat.bob, B, copy).await;

    // What this server answers to others is what it asks them for.
    let routes = include_str!("../src/lib.rs").split('"');
    let kinds: std::collections::BTreeSet<&str> =
        routes.filter(|r| r.starts_with("/v1/peer/")).collect();
    assert!(kinds.len() > 10, "{kinds:?}");
    let elsewhere = [
        // Asked of a network peer alone, which is told (networks.rs).
        "/v1/peer/replicas",
        // a_failover_gives_the_door_to_no_home_only_someone_banned_has.
        "/v1/peer/failover",
        "/v1/peer/reach",
        // Of a library, which no conversation has; pulled as the rest is.
        "/v1/peer/spaces/{space}/releases/{message}",
    ];
    for kind in kinds {
        let mut parts = kind.split("{space}");
        let (before, after) = (parts.next().unwrap(), parts.next().unwrap_or_default());
        let after = after.split('{').next().unwrap();
        let asked = || {
            let paths = to_a.paths();
            let mut paths = paths.iter().filter_map(|path| path.strip_prefix(before));
            paths.any(|rest| {
                let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
                if after.ends_with('/') {
                    rest.starts_with(after)
                } else {
                    rest == after
                }
            })
        };
        if !elsewhere.contains(&kind) {
            until(kind, || async { asked() }).await;
        }
    }
    let told = to_a.doors("/");
    assert!(told.iter().all(Option::is_none), "the door went out");
}

/// Bob, at home on b.example, reads and changes the conversation on
/// a.example through b.example alone, and hears of others' changes.
#[tokio::test]
async fn a_device_reaches_its_conversation_through_its_home() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    at_b_bob.space = id;
    // As a copy is that is complete, but that the server doesn't serve yet.
    b.app.spaces.forget(id).await;

    let opened = through_home(
        &mut at_b_bob,
        &chat.bob,
        chat.space,
        Request::OpenSpace(pb::OpenSpace::default()),
    )
    .await
    .unwrap();
    let Reply::Ready(ready) = opened else {
        panic!("unexpected reply {opened:?}")
    };
    assert!(ready.member);
    // Counted as connected at the hub while the relay lasts.
    let online = chat
        .at_a_alice
        .request(Request::GetPresence(pb::GetPresence {}))
        .await
        .unwrap();
    let Reply::Online(online) = online else {
        panic!("unexpected reply {online:?}")
    };
    assert!(online.identities.contains(&chat.bob.id().to_vec()));
    let log = chat.at_a_alice.entries().await.unwrap();
    assert_eq!(ready.head.unwrap().sequence + 1, log.len() as u64);
    let read = through_home(
        &mut at_b_bob,
        &chat.bob,
        chat.space,
        Request::GetEntries(pb::GetEntries {
            after: 0,
            from_start: true,
            limit: 500,
            reads_take_over: true,
        }),
    )
    .await
    .unwrap();
    assert_eq!(entries_of(read), log);

    // Alice's change, at the hub, reaches Bob through his home.
    let entry = chat
        .at_a_alice
        .entry(&chat.alice.identity, invite(b"later"))
        .await;
    let sequence = chat.at_a_alice.submit(entry).await.unwrap().sequence;
    let heard = loop {
        if let pb::event::Event::EntryAppended(added) = relayed_event(&mut at_b_bob).await {
            break added;
        }
    };
    assert_eq!(
        Some(&heard),
        chat.at_a_alice
            .entries()
            .await
            .unwrap()
            .get(sequence as usize)
    );

    // Bob's change, through his home, is ordered by the hub, and its
    // reply comes before the event it caused, as on his own connection.
    // A home that passed the stream's frames on while the request is in
    // flight fails this in only some runs (about 2 of 3): only when the
    // event reaches it before the hub's reply does.
    let head = chat.at_a_alice.head().await;
    let nickname = sign_entry(
        &chat.bob.identity,
        head.sequence + 1,
        Some(head.hash.as_slice().try_into().unwrap()),
        now(),
        Change::SetNickname(pb::SetNickname {
            sealed_nickname: Default::default(),
            member: chat.bob.id().to_vec(),
            nickname: "Bobby".into(),
        }),
    );
    let accepted = through_home(
        &mut at_b_bob,
        &chat.bob,
        chat.space,
        Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(nickname.clone()),
            ..Default::default()
        }),
    )
    .await
    .unwrap();
    assert!(matches!(accepted, Reply::EntryAccepted(_)), "{accepted:?}");
    let entry_events = |client: &Client| {
        client
            .events
            .iter()
            .filter(|e| matches!(e.event, Some(pb::event::Event::EntryAppended(_))))
            .count()
    };
    assert_eq!(
        entry_events(&at_b_bob),
        0,
        "an event before its cause's reply"
    );
    let heard = loop {
        if let pb::event::Event::EntryAppended(added) = relayed_event(&mut at_b_bob).await {
            break added;
        }
    };
    assert_eq!(heard, nickname);

    let head = chat.at_a_alice.head().await;
    let leave = sign_entry(
        &chat.bob.identity,
        head.sequence + 1,
        Some(head.hash.try_into().unwrap()),
        now(),
        Change::Leave(pb::Leave {}),
    );
    let accepted = through_home(
        &mut at_b_bob,
        &chat.bob,
        chat.space,
        Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(leave.clone()),
            ..Default::default()
        }),
    )
    .await
    .unwrap();
    assert!(matches!(accepted, Reply::EntryAccepted(_)), "{accepted:?}");
    assert_eq!(
        chat.at_a_alice.entries().await.unwrap().last(),
        Some(&leave)
    );
}

/// How a hub answered a relayed request: the status and, for a refusal,
/// its code.
async fn post_relayed(
    from: &TestServer,
    space: u64,
    endpoint: &str,
    request: Signed,
    document: Signed,
) -> (u16, String) {
    let body = pb::PeerRelay {
        request: Some(request),
        identity_document: Some(document),
    }
    .encode_to_vec();
    let to = Host::parse(A).unwrap();
    let path = format!("/v1/peer/spaces/{space}/{endpoint}");
    let signature = peer::sign(&from.app, &to, "POST", &path, &body, now());
    let (status, body) = from
        .app
        .peers
        .post(
            &to,
            &path,
            (&signature, Give::Nothing),
            body,
            Duration::from_secs(10),
            1 << 20,
        )
        .await
        .unwrap();
    let code = match status.as_u16() {
        200 => String::new(),
        _ => serde_json::from_slice::<serde_json::Value>(&body).unwrap()["code"]
            .as_str()
            .unwrap()
            .to_string(),
    };
    (status.as_u16(), code)
}

/// The hub's web server answers for it, as while it restarts.
#[tokio::test]
async fn a_hub_that_fails_a_relayed_request_isnt_named_in_the_log() {
    let log = Log::of_all_threads();
    let behind = std::sync::Arc::new(std::sync::OnceLock::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let hub = behind.clone();
    let front = axum::Router::new().fallback(async move |request: axum::extract::Request| {
        use axum::response::IntoResponse as _;
        let (parts, body) = request.into_parts();
        if parts.uri.path().ends_with("/submit") {
            return axum::http::StatusCode::BAD_GATEWAY.into_response();
        }
        let hub: std::net::SocketAddr = *hub.get().unwrap();
        let mut headers = parts.headers;
        headers.remove(axum::http::header::HOST);
        let answer = reqwest::Client::new()
            .request(parts.method, format!("http://{hub}{}", parts.uri))
            .headers(headers)
            .body(axum::body::to_bytes(body, 1 << 24).await.unwrap())
            .send()
            .await
            .unwrap();
        let status = answer.status();
        let chunks = futures_util::stream::unfold(answer, async |mut answer| {
            let chunk = answer.chunk().await.transpose()?;
            Some((chunk, answer))
        });
        (status, axum::body::Body::from_stream(chunks)).into_response()
    });
    tokio::spawn(async move { axum::serve(listener, front).await.unwrap() });
    let all = servers_each(&[A, B], |i, _, c| {
        if i == 1 {
            c.peer_origins
                .insert(Host::parse(A).unwrap(), origin.parse().unwrap());
        }
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    behind.set(a.addr).unwrap();
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    at_b_bob.space = id;
    let open = Request::OpenSpace(pb::OpenSpace::default());
    through_home(&mut at_b_bob, &chat.bob, chat.space, open)
        .await
        .unwrap();
    let asked = Request::GetPresence(pb::GetPresence {});
    send_to_hub(&mut at_b_bob, &chat.bob, chat.space, asked).await;
    let line = log.line("a relayed request's answer didn't come").await;
    assert!(
        line.contains("it answered 502") && !line.contains(A),
        "{line}"
    );
}

/// The hub refuses a relayed request its member's device didn't sign for
/// it, one taken before, one too old, one relayed by a server that isn't
/// the member's home, and one from a device removed from the member's
/// identity, each changing nothing; and takes the same request once
/// properly signed and relayed.
#[tokio::test]
async fn a_hub_takes_from_a_home_only_its_members_fresh_signed_requests() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let space = chat.space;
    let log = chat.at_a_alice.entries().await.unwrap();
    let head = chat.at_a_alice.head().await;
    let leave = sign_entry(
        &chat.bob.identity,
        head.sequence + 1,
        Some(head.hash.as_slice().try_into().unwrap()),
        now(),
        Change::Leave(pb::Leave {}),
    );
    let frame = |space: u64| pb::ClientFrame {
        request_id: 1,
        space,
        request: Some(Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(leave.clone()),
            ..Default::default()
        })),
    };
    let bob_document = chat.bob.document_at("bob@b.example", 1);
    let alice_document = chat.alice.document_at("alice@a.example", 1);
    let bob = &chat.bob.device;
    let signed = |hub: &str, signed_space: u64, time: u64| {
        hub_request(bob, hub, signed_space, frame(signed_space), time)
    };

    let mut forged = signed(A, space, now());
    forged.signature[0] ^= 1;
    let other_device = SigningKey::generate();
    let other_space = space + 1;
    let alice_leaves = hub_request(
        &chat.alice.device,
        A,
        space,
        pb::ClientFrame {
            request_id: 1,
            space,
            request: Some(Request::SubmitEntry(pb::SubmitEntry {
                entry: Some(sign_entry(
                    &chat.alice.identity,
                    head.sequence + 1,
                    Some(head.hash.as_slice().try_into().unwrap()),
                    now(),
                    Change::Leave(pb::Leave {}),
                )),
                ..Default::default()
            })),
        },
        now(),
    );
    let refused: Vec<(&str, &TestServer, Signed, Signed, &str)> = vec![
        ("forged", b, forged, bob_document.clone(), "RELAY_UNSIGNED"),
        (
            "for another hub",
            b,
            signed(C, space, now()),
            bob_document.clone(),
            "RELAY_UNSIGNED",
        ),
        (
            "for another conversation",
            b,
            signed(A, other_space, now()),
            bob_document.clone(),
            "RELAY_UNSIGNED",
        ),
        (
            "ten minutes old",
            b,
            signed(A, space, now() - 600),
            bob_document.clone(),
            "CLOCK",
        ),
        (
            "dated ten minutes from now",
            b,
            signed(A, space, now() + 600),
            bob_document.clone(),
            "CLOCK",
        ),
        (
            "relayed by a server that isn't Bob's home",
            c,
            signed(A, space, now()),
            bob_document.clone(),
            "PEER_NOT_NAMED",
        ),
        (
            "relayed by b.example for Alice, at home at a.example",
            b,
            alice_leaves,
            alice_document,
            "PEER_NOT_NAMED",
        ),
        (
            "from a device Bob's identity doesn't list",
            b,
            hub_request(&other_device, A, space, frame(space), now()),
            bob_document.clone(),
            "DEVICE_REVOKED",
        ),
    ];
    for (what, from, request, document, expected) in refused {
        let (status, code) = post_relayed(from, space, "submit", request, document).await;
        assert_eq!(
            (status != 200, code.as_str()),
            (true, expected),
            "a request {what}"
        );
    }
    assert_eq!(chat.at_a_alice.entries().await.unwrap(), log);

    // Properly signed and relayed, a request is taken, once.
    let head_request = pb::ClientFrame {
        request_id: 1,
        space,
        request: Some(Request::GetHead(pb::GetHead::default())),
    };
    let request = hub_request(bob, A, space, head_request, now());
    let taken = post_relayed(b, space, "submit", request.clone(), bob_document.clone()).await;
    assert_eq!(taken, (200, String::new()));
    let (_, code) = post_relayed(b, space, "submit", request, bob_document.clone()).await;
    assert_eq!(code, "RELAY_UNSIGNED", "a request taken twice");
    let (status, _) = post_relayed(b, space, "submit", signed(A, space, now()), bob_document).await;
    assert_eq!(status, 200);
    assert_eq!(
        chat.at_a_alice.entries().await.unwrap().last(),
        Some(&leave)
    );
}

/// A home that opens a conversation's stream again and again for one
/// device holds one stream at the hub: each newer one ends the older,
/// and the device is counted as connected once.
#[tokio::test]
async fn a_newer_stream_for_a_device_and_conversation_ends_the_older() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let space = chat.space;
    let document = chat.bob.document_at("bob@b.example", 1);
    let to = Host::parse(A).unwrap();
    let path = format!("/v1/peer/spaces/{space}/listen");
    let mut streams = Vec::new();
    for _ in 0..10 {
        let open = pb::ClientFrame {
            request_id: 1,
            space,
            request: Some(Request::OpenSpace(pb::OpenSpace::default())),
        };
        let body = pb::PeerRelay {
            request: Some(hub_request(&chat.bob.device, A, space, open, now())),
            identity_document: Some(document.clone()),
        }
        .encode_to_vec();
        let signature = peer::sign(&b.app, &to, "POST", &path, &body, now());
        let response = b
            .app
            .peers
            .post_streaming(
                &to,
                &path,
                (&signature, Give::Nothing),
                body,
                Duration::from_secs(10),
                Duration::from_secs(60),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        // Held open, as a home holds the stream it relays.
        streams.push(response);
    }
    let bob = chat.bob.id();
    let connections = || {
        a.app
            .presence
            .lock()
            .unwrap()
            .get(&bob)
            .map(|h| h.connections())
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while connections() != Some(1) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "Bob counted as {:?} connections at the hub after 10 s",
            connections()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The oldest is the one ended.
    let oldest = &mut streams[0];
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        while let Ok(Some(_)) = oldest.chunk().await {}
    })
    .await;
    assert!(ended.is_ok(), "the oldest stream still open after 5 s");
    // The newest stays open: past its Ready, nothing for a second.
    let newest = streams.last_mut().unwrap();
    loop {
        match tokio::time::timeout(Duration::from_secs(1), newest.chunk()).await {
            Err(_) => break,
            Ok(Ok(Some(_))) => {}
            Ok(_) => panic!("the newest stream ended"),
        }
    }
    assert_eq!(connections(), Some(1));
    // It ends once its key packages are dropped, its member having joined
    // again from another device: the device opens it anew and publishes.
    let events = &a.app.events;
    events.devices_rejoined(space + 1, bob, vec![chat.bob.device.public()]);
    events.devices_rejoined(space, chat.alice.id(), vec![chat.bob.device.public()]);
    let quiet = tokio::time::timeout(Duration::from_secs(1), newest.chunk()).await;
    assert!(quiet.is_err(), "ended by another space's or person's");
    events.devices_rejoined(space, bob, vec![chat.bob.device.public()]);
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        while let Ok(Some(_)) = newest.chunk().await {}
    })
    .await;
    assert!(ended.is_ok(), "the stream still open after 5 s");
}

/// A home relays a conversation only for its members: another of its
/// accounts is told it keeps no copy, as for one it doesn't keep, and
/// nothing reaches the hub.
#[tokio::test]
async fn a_home_relays_a_conversation_only_for_its_members() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let replica = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    let carol = Person::new();
    let mut at_b_carol = at_home(b, &carol, "carol@b.example").await;
    at_b_carol.space = replica;
    let refused = through_home(
        &mut at_b_carol,
        &carol,
        chat.space,
        Request::OpenSpace(pb::OpenSpace::default()),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, pb::ErrorCode::NotFound as i32, "{refused:?}");
}

/// Sends one part of request `id` as a `ToHub` frame on `client.space`.
async fn send_part(client: &mut Client, id: u64, part: &[u8], more: bool) {
    let frame = pb::ClientFrame {
        request_id: id,
        space: client.space,
        request: Some(Request::ToHub(pb::ToHub {
            request: None,
            part: part.to_vec(),
            more,
        })),
    };
    client
        .socket
        .send(WsMessage::Binary(frame.encode_to_vec().into()))
        .await
        .unwrap();
}

/// The code the home itself refuses request `id` with, within 5 seconds.
async fn refused_here(client: &mut Client, id: u64) -> Option<i32> {
    let answer = async {
        loop {
            match client.frame().await {
                Frame::Response(r) if r.request_id == id => match r.result.unwrap() {
                    Reply::Error(e) => return e.code,
                    other => panic!("unexpected reply {other:?}"),
                },
                // What the hub's stream passes on meanwhile.
                Frame::FromHub(_) => {}
                other => panic!("unexpected frame {other:?}"),
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), answer)
        .await
        .ok()
}

/// Waits up to 5 seconds until `server` has `free` places to assemble in.
async fn until_free(server: &TestServer, free: usize) {
    let all = async {
        while server.app.replies.free_assembly_places() != free {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let in_time = tokio::time::timeout(Duration::from_secs(5), all).await;
    let now = server.app.replies.free_assembly_places();
    assert!(in_time.is_ok(), "{now} places free, not {free}");
}

#[tokio::test]
async fn a_request_relayed_in_parts_is_taken_in_on_an_open_relay_and_within_its_time() {
    const PART: usize = 4096;
    let all = servers_each(&[A, B], |_, _, c| {
        // An upload in parts not finished within about a second lapses.
        c.large_reply_timeout = Duration::from_secs(1);
        c.slowest_link_bytes_per_second = u64::MAX;
        c.commit_part_bytes = PART;
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    bob.space = until_kept(&mut bob, A, chat.space, &chat.root).await;
    let part = [7; PART];

    // No relay is open yet: nothing is taken in.
    send_part(&mut bob, 900, &part, true).await;
    assert_eq!(
        refused_here(&mut bob, 900).await,
        Some(pb::ErrorCode::NotFound as i32)
    );
    until_free(b, 4).await;

    let open = Request::OpenSpace(pb::OpenSpace::default());
    through_home(&mut bob, &chat.bob, chat.space, open)
        .await
        .unwrap();
    // One that stops gives its place back, and what still comes of it is
    // refused.
    send_part(&mut bob, 901, &part, true).await;
    until_free(b, 3).await;
    until_free(b, 4).await;
    for more in [true, false] {
        send_part(&mut bob, 901, &part, more).await;
        assert_eq!(
            refused_here(&mut bob, 901).await,
            Some(pb::ErrorCode::RateLimited as i32)
        );
    }
    until_free(b, 4).await;
    // Every part but the last is full size.
    send_part(&mut bob, 902, &part[1..], true).await;
    assert_eq!(
        refused_here(&mut bob, 902).await,
        Some(pb::ErrorCode::Malformed as i32)
    );
    until_free(b, 4).await;

    // A whole one reaches the hub, which answers it.
    let inner = pb::ClientFrame {
        request_id: 903,
        space: chat.space,
        request: Some(Request::SubmitCommit(pb::SubmitCommit {
            tree: vec![7; 3 * PART],
            ..Default::default()
        })),
    };
    let signed = hub_request(&chat.bob.device, A, chat.space, inner, now()).encode_to_vec();
    let count = signed.chunks(PART).count();
    assert!(count > 2);
    for (n, part) in signed.chunks(PART).enumerate() {
        send_part(&mut bob, 903, part, n + 1 < count).await;
    }
    loop {
        match bob.frame().await {
            Frame::FromHub(bytes) => {
                let inner = pb::ServerFrame::decode(bytes.as_slice()).unwrap();
                if let Some(Frame::Response(r)) = inner.frame {
                    assert_eq!(r.request_id, 903);
                    break;
                }
            }
            other => panic!("the hub didn't answer: {other:?}"),
        }
    }
    until_free(b, 4).await;
}

/// The head of a relayed request to conversation 1 whose body is `length`
/// bytes, carrying `peer_header` and `x-forwarded-for: forwarded` if given.
fn relay_head(length: usize, peer_header: Option<&str>, forwarded: Option<&str>) -> String {
    let header = peer_header.map_or(String::new(), |h| format!("{}: {h}\r\n", peer::HEADER));
    let forwarded = forwarded.map_or(String::new(), |ip| format!("x-forwarded-for: {ip}\r\n"));
    format!(
        "POST /v1/peer/spaces/1/submit HTTP/1.1\r\nhost: a.example\r\ncontent-length: {length}\r\n{header}{forwarded}\r\n"
    )
}

/// Starts a relayed request to `server`'s conversation 1 whose body is
/// `length` bytes, carrying `peer_header` if given, and sends 2 bytes of
/// the body: the connection, left open.
async fn unfinished_relay(
    server: &TestServer,
    length: usize,
    peer_header: Option<&str>,
) -> tokio::net::TcpStream {
    unfinished_relay_from(server, length, peer_header, None).await
}

/// As [`unfinished_relay`], from the network `forwarded` names to a
/// server behind a proxy.
async fn unfinished_relay_from(
    server: &TestServer,
    length: usize,
    peer_header: Option<&str>,
    forwarded: Option<&str>,
) -> tokio::net::TcpStream {
    use tokio::io::AsyncWriteExt;
    let mut stream = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    let head = relay_head(length, peer_header, forwarded) + "xx";
    stream.write_all(head.as_bytes()).await.unwrap();
    stream
}

/// The status answered on `stream`, within `within`.
async fn status(stream: &mut tokio::net::TcpStream, within: Duration) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let mut head = [0; 12];
    let read = tokio::time::timeout(within, stream.read_exact(&mut head)).await;
    read.ok()?.ok()?;
    Some(String::from_utf8_lossy(&head[9..]).into_owned())
}

/// Large relayed bodies that never finish take none of the places members'
/// own connections assemble commits in: unsigned ones are refused before
/// their body is read, and one a real server signed ends in time.
#[tokio::test]
async fn unfinished_relayed_bodies_hold_no_members_place_and_end_in_time() {
    // The time a body may take is then the fixed part alone.
    let all = servers_each(&[A, B], |_, _, c| {
        c.slowest_link_bytes_per_second = 1 << 30;
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let length = 2_000_000;
    let mut unsigned = unfinished_relay(a, length, None).await;
    let soon = Duration::from_secs(5);
    assert_eq!(status(&mut unsigned, soon).await.as_deref(), Some("400"));
    let signed = peer::sign(
        &b.app,
        &Host::parse(A).unwrap(),
        "POST",
        "/v1/peer/spaces/1/submit",
        &vec![0u8; length],
        now(),
    );
    let mut held = unfinished_relay(a, length, Some(&signed)).await;
    assert_eq!(status(&mut held, Duration::from_secs(1)).await, None);
    assert_eq!(a.app.replies.free_assembly_places(), 4);
    let in_time = Duration::from_secs(14);
    assert_eq!(status(&mut held, in_time).await.as_deref(), Some("400"));
}

/// Large relayed bodies name their server, and nothing shows that they are
/// from it until all of one is read. Those from networks that relayed no
/// member here before give way to one from where a member's home is.
#[tokio::test]
async fn strangers_large_bodies_give_way_to_one_from_a_member_s_home() {
    use tokio::io::AsyncWriteExt;
    let all = servers_each(&[A, B], |_, _, c| {
        c.behind_proxy = true;
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    at_b_bob.space = id;
    let open = Request::OpenSpace(pb::OpenSpace::default());
    through_home(&mut at_b_bob, &chat.bob, chat.space, open)
        .await
        .unwrap();

    // Fifteen networks, each with less of one than the home sends.
    let length = 10_000_000;
    let forged = format!("{B} {} {}", now(), "A".repeat(88));
    let mut strangers = Vec::new();
    for n in 1..=15 {
        let from = format!("203.0.113.{n}");
        let mut one = unfinished_relay_from(a, length, Some(&forged), Some(&from)).await;
        one.write_all(&vec![0; 4_000_000]).await.unwrap();
        strangers.push(one);
    }
    let body = vec![0u8; 30_000_000];
    let signed = peer::sign(
        &b.app,
        &Host::parse(A).unwrap(),
        "POST",
        "/v1/peer/spaces/1/submit",
        &body,
        now(),
    );
    let mut home = tokio::net::TcpStream::connect(a.addr).await.unwrap();
    let head = relay_head(body.len(), Some(&signed), None);
    home.write_all(head.as_bytes()).await.unwrap();
    home.write_all(&body).await.unwrap();
    // All of it was read, and it is no relayed request.
    let soon = Duration::from_secs(5);
    assert_eq!(status(&mut home, soon).await.as_deref(), Some("400"));
    let mut ended = 0;
    for one in &mut strangers {
        let answer = status(one, Duration::from_millis(100)).await;
        ended += usize::from(answer.as_deref() == Some("429"));
    }
    assert!((4..15).contains(&ended), "{ended} gave way");
}

/// What a member may write to a conversation's log is theirs at its hub,
/// whichever way their changes come: spent there, it is spent through
/// their home too.
#[tokio::test]
async fn a_member_who_spent_what_they_may_write_gets_no_more_through_their_home() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    at_b_bob.space = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    let found = a.app.spaces.lookup(chat.space).await.unwrap();
    let moose_server::spaces::Lookup::Served(hub) = found else {
        panic!("the conversation is hosted here")
    };
    let nickname = |n: usize| {
        Change::SetNickname(pb::SetNickname {
            member: chat.bob.id().to_vec(),
            nickname: format!("n{n}"),
            ..Default::default()
        })
    };
    let (id, device, time) = (chat.bob.id(), chat.bob.device.public(), now());
    for n in 0..300 {
        let head = hub.head().await.unwrap();
        let previous = Some(head.hash.try_into().unwrap());
        let entry = sign_entry(
            &chat.bob.identity,
            head.sequence + 1,
            previous,
            time,
            nickname(n),
        );
        let _ = hub
            .submit(&id, &device, &entry, "", None, None, None, time)
            .await;
    }
    let entry = chat
        .at_a_alice
        .entry(&chat.bob.identity, nickname(999))
        .await;
    let open = Request::OpenSpace(pb::OpenSpace::default());
    through_home(&mut at_b_bob, &chat.bob, chat.space, open)
        .await
        .unwrap();
    let submit = Request::SubmitEntry(pb::SubmitEntry {
        entry: Some(entry),
        ..Default::default()
    });
    let refused = through_home(&mut at_b_bob, &chat.bob, chat.space, submit)
        .await
        .expect_err("300 entries and one more were taken");
    assert_eq!(code(&refused), ErrorCode::RateLimited);
}

/// Relayed requests that wait for others' large replies are few from one
/// network, so they never fill what the hub may have under way.
#[tokio::test]
async fn few_relayed_requests_of_one_network_wait_for_large_replies() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    at_b_bob.space = id;
    let open = Request::OpenSpace(pb::OpenSpace::default());
    through_home(&mut at_b_bob, &chat.bob, chat.space, open)
        .await
        .unwrap();
    let commits = Request::GetCommits(pb::GetCommits {
        channel: chat.channel,
        ..Default::default()
    });
    let site = moose_server::community::site("127.0.0.1".parse().unwrap());
    let mut waiting = Vec::new();
    while let Some(one) = a.app.relay.place_to_wait(site.clone()) {
        waiting.push(one);
    }
    let mut ask =
        async || through_home(&mut at_b_bob, &chat.bob, chat.space, commits.clone()).await;
    let e = ask().await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::RateLimited);
    drop(waiting);
    ask().await.unwrap();
}

/// A home's network and each of its devices may send so many relayed
/// requests at once, and so many more each second.
#[tokio::test]
async fn relayed_requests_are_limited_per_network_and_per_device() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    at_b_bob.space = id;
    let open = Request::OpenSpace(pb::OpenSpace::default());
    through_home(&mut at_b_bob, &chat.bob, chat.space, open)
        .await
        .unwrap();
    let commits = Request::GetCommits(pb::GetCommits {
        channel: chat.channel,
        ..Default::default()
    });
    let mut ask =
        async || through_home(&mut at_b_bob, &chat.bob, chat.space, commits.clone()).await;
    // Taken at a moment far off, so nothing comes back while they are
    // counted, nor before the next request.
    let later = Instant::now() + Duration::from_secs(3600);
    let second_on = later + Duration::from_secs(1);

    let device = chat.bob.device.public();
    let takes = |at| {
        let one = || a.app.relay.may_ask(&device, at);
        std::iter::from_fn(|| one().ok()).count()
    };
    assert_eq!((takes(later), takes(second_on)), (60, 20));
    let e = ask().await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::RateLimited);

    let network = moose_server::community::prefix("127.0.0.1".parse().unwrap());
    let takes = |at| {
        let one = || a.app.relay.may_send_from(network.clone(), at);
        std::iter::from_fn(|| one().ok()).count()
    };
    assert_eq!((takes(later), takes(second_on)), (1000, 500));
    let e = ask().await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::RateLimited);
}

/// A home's requests to join calls that wait for LiveKit are few.
#[tokio::test]
async fn few_requests_of_one_home_wait_to_join_a_call() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    at_b_bob.space = id;
    let open = Request::OpenSpace(pb::OpenSpace::default());
    through_home(&mut at_b_bob, &chat.bob, chat.space, open)
        .await
        .unwrap();
    let mut waiting = Vec::new();
    while let Some(one) = a.app.relay.place_to_join(Host::parse(B).unwrap()) {
        waiting.push(one);
    }
    let join = Request::JoinVoice(pb::JoinVoice::default());
    let mut ask = async || {
        let asked = through_home(&mut at_b_bob, &chat.bob, chat.space, join.clone());
        code(&asked.await.unwrap_err())
    };
    assert_eq!(ask().await, ErrorCode::RateLimited);
    drop(waiting);
    assert_ne!(ask().await, ErrorCode::RateLimited);
}

/// A device removed from its member's identity gets no more of the
/// conversation through the stream it has open; the member's other device
/// keeps its own.
#[tokio::test]
async fn a_removed_devices_stream_ends_and_its_members_other_ones_go_on() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let space = chat.space;
    let laptop = SigningKey::generate();
    let first = chat.bob.document_at("bob@b.example", 1);
    let both = moose_core::identity::next_document(&chat.bob.identity, &first, |c| {
        let certificate =
            issue_device_certificate(&chat.bob.identity, laptop.public(), "Laptop", 2);
        moose_core::identity::add_device(c, &certificate);
    })
    .unwrap();
    let to = Host::parse(A).unwrap();
    let path = format!("/v1/peer/spaces/{space}/listen");
    let open = async |device: &SigningKey| {
        let open = pb::ClientFrame {
            request_id: 1,
            space,
            request: Some(Request::OpenSpace(pb::OpenSpace::default())),
        };
        let body = pb::PeerRelay {
            request: Some(hub_request(device, A, space, open, now())),
            identity_document: Some(both.clone()),
        }
        .encode_to_vec();
        let signature = peer::sign(&b.app, &to, "POST", &path, &body, now());
        let limit = Duration::from_secs(10);
        let posted = b.app.peers.post_streaming(
            &to,
            &path,
            (&signature, Give::Nothing),
            body,
            limit,
            Duration::from_secs(60),
        );
        let response = posted.await.unwrap();
        assert_eq!(response.status(), 200);
        response
    };
    let mut removed = open(&chat.bob.device).await;
    let mut kept = open(&laptop).await;
    // Bob removes the first one from the laptop, signed in at the hub.
    let without = moose_core::identity::next_document(&chat.bob.identity, &both, |c| {
        moose_core::identity::revoke_device(c, &chat.bob.device.public());
    })
    .unwrap();
    let bob = Person {
        identity: SigningKey::generate(),
        device: laptop,
        recovery: RecoveryKey::generate(),
    };
    let (_at_a_bob, ready) = Client::login_with(a, &bob, without).await;
    ready.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        while let Ok(Some(_)) = removed.chunk().await {}
    })
    .await;
    assert!(
        ended.is_ok(),
        "the removed device's stream still open after 10 s"
    );
    // Past its Ready, the other's says nothing for a second.
    loop {
        match tokio::time::timeout(Duration::from_secs(1), kept.chunk()).await {
            Err(_) => break,
            Ok(Ok(Some(_))) => {}
            Ok(_) => panic!("the other device's stream ended"),
        }
    }
}

/// A suspension at the hub reaches a member whose home is another server:
/// the stream their home relays ends, and nothing more is taken from them.
#[tokio::test]
async fn a_member_suspended_at_the_hub_is_shut_out_through_their_home_too() {
    use moose_server::operator;
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let space = chat.space;
    let document = chat.bob.document_at("bob@b.example", 1);
    // Bob's first home was the hub.
    make_home_account(a, &chat.bob, "bob").await;
    let signed = |request| {
        let frame = pb::ClientFrame {
            request_id: 1,
            space,
            request: Some(request),
        };
        hub_request(&chat.bob.device, A, space, frame, now())
    };
    let read = || Request::GetEntries(pb::GetEntries::default());
    let submit = async || {
        let answer = post_relayed(b, space, "submit", signed(read()), document.clone());
        answer.await.0
    };
    assert_eq!(submit().await, 200);
    let to = Host::parse(A).unwrap();
    let path = format!("/v1/peer/spaces/{space}/listen");
    let body = pb::PeerRelay {
        request: Some(signed(Request::OpenSpace(pb::OpenSpace::default()))),
        identity_document: Some(document.clone()),
    }
    .encode_to_vec();
    let signature = peer::sign(&b.app, &to, "POST", &path, &body, now());
    let (limit, lasts) = (Duration::from_secs(10), Duration::from_secs(60));
    let mut stream = b
        .app
        .peers
        .post_streaming(&to, &path, (&signature, Give::Nothing), body, limit, lasts)
        .await
        .unwrap();
    assert_eq!(stream.status(), 200);

    operator::suspend(&a.pool, "bob").await.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        while let Ok(Some(_)) = stream.chunk().await {}
    });
    assert!(ended.await.is_ok(), "the stream still open after 10 s");
    assert_eq!(submit().await, 403);
    operator::resume(&a.pool, "bob").await.unwrap();
    assert_eq!(submit().await, 200);
}

/// A hub notes that a member's home reached it however it did, so that home
/// can't say later that it couldn't; but not when it asks for groups or
/// files, as a server that took a failover rightly does.
#[tokio::test]
async fn a_hub_notes_a_homes_contact_on_each_request_a_failed_over_copy_never_makes() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let space = chat.space;
    let noted = async || -> bool {
        let noted = sqlx::query("DELETE FROM peer_contact WHERE space = $1 AND domain = $2")
            .bind(space as i64)
            .bind(B)
            .execute(&a.pool)
            .await
            .unwrap();
        noted.rows_affected() > 0
    };
    for (rest, expected) in [
        ("log", true),
        ("events?group=1", true),
        ("messages", true),
        ("message-ids", true),
        ("groups", false),
        ("blobs/00", false),
    ] {
        let path = format!("/v1/peer/spaces/{space}/{rest}");
        let within = Duration::from_secs(10);
        let _ = peer::pull_bytes(
            &b.app,
            &Host::parse(A).unwrap(),
            &path,
            Give::Nothing,
            None,
            within,
            1 << 20,
        )
        .await;
        assert_eq!(noted().await, expected, "{rest}");
    }
    let head = pb::ClientFrame {
        request_id: 1,
        space,
        request: Some(Request::GetHead(pb::GetHead::default())),
    };
    let request = hub_request(&chat.bob.device, A, space, head, now());
    let document = chat.bob.document_at("bob@b.example", 1);
    let (status, _) = post_relayed(b, space, "submit", request, document).await;
    assert_eq!(status, 200);
    assert!(noted().await, "a relayed request");
}
