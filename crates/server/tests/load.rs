//! The message latency target: 95% of messages reach every online member
//! device within 300 ms, with 1,000 devices connected to one server.
//!
//! Not part of the ordinary suite, since it takes minutes. Run it in
//! release, on the host it should judge:
//!
//! ```sh
//! cargo test -p moose-server --release --test load -- --ignored --nocapture
//! ```
//!
//! The server runs in this process, so the clients' work shares its CPU:
//! the figure is an upper bound for the server alone on the same host.
//! MOOSE_LOAD_DEVICES (default 1000), MOOSE_LOAD_SENDERS (10),
//! MOOSE_LOAD_RATE (messages a second, all senders together; 10) and
//! MOOSE_LOAD_SECONDS (60) change the load. 10 messages a second is a
//! busy channel in a 1,000-member community; 100 a second also passes on
//! the reference host. Set MOOSE_TEST_DATABASE_URL
//! as tests/gateway.rs says.

mod common;

use common::*;
use moose_core::tokens::{Blinded, Class};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn setting(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |v| v.parse().expect("a whole number"))
}

/// The size of a short chat message once sealed.
const ENVELOPE_BYTES: usize = 256;
/// Devices added to the group per commit, as members join over time.
const ADDED_PER_COMMIT: usize = 100;

/// Each sender's index and message number, and when it was sent, in the
/// envelope's first bytes (the server never reads it).
fn envelope(sender: u32, number: u32, sent_micros: u64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(ENVELOPE_BYTES);
    bytes.extend_from_slice(&sender.to_be_bytes());
    bytes.extend_from_slice(&number.to_be_bytes());
    bytes.extend_from_slice(&sent_micros.to_be_bytes());
    bytes.resize(ENVELOPE_BYTES, 0x5a);
    bytes
}

fn read_envelope(bytes: &[u8]) -> (u32, u32, u64) {
    let sender = u32::from_be_bytes(bytes[0..4].try_into().unwrap());
    let number = u32::from_be_bytes(bytes[4..8].try_into().unwrap());
    let sent = u64::from_be_bytes(bytes[8..16].try_into().unwrap());
    (sender, number, sent)
}

/// A client address of its own for each device, as people connect from
/// their own networks (sign-ins are limited per address).
fn address(index: usize) -> String {
    format!("10.{}.{}.1", index / 250, index % 250)
}

/// The value at `share` (0 to 1) of sorted `values`.
fn quantile(values: &[u64], share: f64) -> u64 {
    let at = ((values.len() as f64 * share).ceil() as usize).clamp(1, values.len());
    values[at - 1]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a load test: run it by hand, in release, before a release that changes how messages are stored or sent out"]
async fn ninety_five_percent_of_messages_reach_every_online_device_within_300_ms() {
    let devices = setting("MOOSE_LOAD_DEVICES", 1000) as usize;
    let senders = setting("MOOSE_LOAD_SENDERS", 10) as usize;
    let rate = setting("MOOSE_LOAD_RATE", 10);
    let seconds = setting("MOOSE_LOAD_SECONDS", 60);
    assert!(senders <= devices && rate > 0);

    // Setup: a community with one channel, and `devices` members who each
    // signed in once, joined and left key packages.
    let (server, owner, mut owner_client) = founded_with(|config| {
        config.behind_proxy = true;
        // Setup takes longer than the 120 s a quiet connection is given.
        config.idle_timeout = Duration::from_secs(3600);
    })
    .await;
    let entry = owner_client
        .entry(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "general".into(),
                ..Default::default()
            }),
        )
        .await;
    let general = owner_client.submit(entry).await.unwrap().sequence;
    let entry = owner_client.entry(&owner.identity, invite(b"load")).await;
    owner_client.submit(entry).await.unwrap();
    drop(owner_client);

    let started = Instant::now();
    let mut people = Vec::with_capacity(devices);
    let mut packages = BTreeMap::new();
    for index in 0..devices {
        let person = Person::new();
        let (mut client, ready) = Client::login_from(
            &server,
            &person,
            person.document(1, vec![]),
            Some(&address(index)),
        )
        .await;
        ready.unwrap();
        let entry = client.entry(&person.identity, join(&person, b"load")).await;
        client.submit(entry).await.unwrap();
        let package = device(&person).key_package().unwrap();
        client
            .request(Request::PublishKeyPackages(pb::PublishKeyPackages {
                packages: vec![package.clone()],
                ..Default::default()
            }))
            .await
            .unwrap();
        packages.insert(person.device.public(), package);
        people.push(person);
    }
    eprintln!("{devices} members joined in {:.1?}", started.elapsed());

    // The owner adds them to the channel's group in commits of 100.
    let started = Instant::now();
    let (mut owner_client, _) = Client::login(&server, &owner).await;
    let head = owner_client.head().await;
    let entries = owner_client.entries().await.unwrap();
    let readers = readers_at(&entries, general, head.sequence);
    assert_eq!(readers.devices.len(), devices + 1);
    let owner_device = device(&owner);
    let mut group = owner_device.create_group(general, 0, readers.head).unwrap();
    let keys: Vec<PublicKey> = packages.keys().copied().collect();
    for batch in keys.chunks(ADDED_PER_COMMIT) {
        let commit = owner_device
            .reconcile(
                &mut group,
                &readers,
                &|d| batch.contains(d).then(|| packages[d].clone()),
                false,
            )
            .unwrap()
            .expect("a commit adding the batch");
        let request = Request::SubmitCommit(pb::SubmitCommit {
            unreadable_at: None,
            group: 0,
            channel: general,
            epoch: group.epoch(),
            commit: commit.commit,
            welcome: commit.welcome.unwrap_or_default(),
            head_sequence: readers.head.sequence,
            tree: commit.tree.unwrap_or_default(),
        });
        match owner_client.request(request).await.unwrap() {
            Reply::CommitAccepted(_) => {}
            other => panic!("unexpected reply {other:?}"),
        }
        group.merge_own_commit(&owner_device).unwrap();
    }
    let epoch = group.epoch();
    drop(owner_client);
    eprintln!(
        "group of {} devices made in {:.1?}",
        devices + 1,
        started.elapsed()
    );

    // Every member comes online; each connection records when each
    // message reached it.
    let clock = Instant::now();
    let arrivals: Arc<Mutex<Vec<(u32, u32, u64)>>> = Arc::default();
    let refusals: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut sinks = Vec::new();
    let mut readers_running = Vec::new();
    let started = Instant::now();
    for (index, person) in people.iter().enumerate() {
        let (client, ready) = Client::login_from(
            &server,
            person,
            person.document(1, vec![]),
            Some(&address(index)),
        )
        .await;
        ready.unwrap();
        let (sink, mut stream) = client.socket.split();
        if index < senders {
            sinks.push(sink);
        } else {
            // Kept open: dropping the sink would close the connection.
            std::mem::forget(sink);
        }
        let (arrivals, refusals) = (arrivals.clone(), refusals.clone());
        let me = index as u32;
        readers_running.push(tokio::spawn(async move {
            while let Some(Ok(message)) = stream.next().await {
                let WsMessage::Binary(bytes) = message else {
                    continue;
                };
                let at = clock.elapsed().as_micros() as u64;
                match pb::ServerFrame::decode(bytes.as_ref()).unwrap().frame {
                    Some(Frame::Event(e)) => {
                        if let Some(pb::event::Event::Message(m)) = e.event {
                            let (sender, number, sent) = read_envelope(&m.envelope);
                            if sender != me {
                                arrivals.lock().unwrap().push((sender, number, at - sent));
                            }
                        }
                    }
                    Some(Frame::Response(r)) => {
                        if let Some(Reply::Error(e)) = r.result {
                            refusals.lock().unwrap().push(e.message);
                        }
                    }
                    _ => {}
                }
            }
        }));
    }
    eprintln!("{devices} devices online in {:.1?}", started.elapsed());

    // The senders take turns, `rate` messages a second in all.
    let total = rate * seconds;
    let gap = Duration::from_secs(1) / rate as u32;
    let mut next = tokio::time::Instant::now();
    for number in 0..total {
        tokio::time::sleep_until(next).await;
        // Timed from when it was due, so a sender woken late by an
        // overloaded host counts against the result.
        let sent = (next.into_std() - clock).as_micros() as u64;
        next += gap;
        let sender = (number as usize) % senders;
        let frame = pb::ClientFrame {
            request_id: number + 1,
            space: 0,
            request: Some(Request::SendMessage(pb::SendMessage {
                payment: None,
                attach_secrets: vec![],
                pins: false,
                thread: 0,
                channel: general,
                epoch,
                envelope: envelope(sender as u32, number as u32, sent),
                control: false,
                send_id: vec![],
                attachments: vec![],
                wake: None,
                ..Default::default()
            })),
        };
        sinks[sender]
            .send(WsMessage::Binary(frame.encode_to_vec().into()))
            .await
            .unwrap();
    }
    // Late arrivals count, as slow ones.
    let expected = total as usize * (devices - 1);
    let deadline = Instant::now() + Duration::from_secs(30);
    while arrivals.lock().unwrap().len() < expected && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let refusals = refusals.lock().unwrap().clone();
    assert!(refusals.is_empty(), "sends refused: {refusals:?}");
    let arrivals = arrivals.lock().unwrap().clone();
    let mut latencies: Vec<u64> = arrivals.iter().map(|a| a.2).collect();
    latencies.sort_unstable();
    // A message has reached every online device when its last copy lands.
    let mut slowest: BTreeMap<u32, (usize, u64)> = BTreeMap::new();
    for (_, number, latency) in &arrivals {
        let entry = slowest.entry(*number).or_default();
        entry.0 += 1;
        entry.1 = entry.1.max(*latency);
    }
    let mut everywhere: Vec<u64> = slowest
        .values()
        .map(|(copies, latency)| {
            if *copies == devices - 1 {
                *latency
            } else {
                u64::MAX
            }
        })
        .collect();
    everywhere.resize(total as usize, u64::MAX);
    everywhere.sort_unstable();
    let ms = |micros: u64| micros as f64 / 1000.0;
    assert_eq!(
        latencies.len(),
        expected,
        "every online device gets every message ({total} messages to {devices} devices)"
    );
    eprintln!(
        "{total} messages to {devices} devices: {} of {expected} deliveries; per delivery p50 {:.1} ms, p95 {:.1} ms, p99 {:.1} ms, max {:.1} ms",
        latencies.len(),
        ms(quantile(&latencies, 0.50)),
        ms(quantile(&latencies, 0.95)),
        ms(quantile(&latencies, 0.99)),
        ms(*latencies.last().unwrap()),
    );
    let p95 = quantile(&everywhere, 0.95);
    eprintln!(
        "until every device has it: p50 {:.1} ms, p95 {:.1} ms",
        ms(quantile(&everywhere, 0.50)),
        ms(p95)
    );
    assert!(
        p95 <= 300_000,
        "95% of messages reach every device in {:.1} ms, over 300 ms",
        ms(p95)
    );
    for task in readers_running {
        task.abort();
    }
}

/// The processor time the server's threads took so far, in seconds.
fn server_cpu() -> f64 {
    let mut ticks = 0u64;
    for task in std::fs::read_dir("/proc/self/task").unwrap() {
        // One that has just ended is gone.
        let Ok(stat) = std::fs::read_to_string(task.unwrap().path().join("stat")) else {
            continue;
        };
        let (name, rest) = stat.rsplit_once(") ").unwrap();
        if name.ends_with("(the-server") {
            let of = |i: usize| rest.split(' ').nth(i).unwrap().parse::<u64>().unwrap();
            ticks += of(11) + of(12);
        }
    }
    ticks as f64 / 100.0
}

/// What messages wait while every member's app fetches new tokens, as after a
/// member was suspended: within five minutes, each at a moment of its own.
/// The server has two processors to itself (`taskset`), the database and the
/// members others. MOOSE_LOAD_MEMBERS (default 5000), MOOSE_LOAD_CHANNELS (10)
/// and MOOSE_LOAD_WINDOW (300 seconds) change the load.
#[test]
#[ignore = "a load test: run it by hand, in release, when sealed sending or what renews its tokens changes"]
fn new_tokens_for_every_member_at_once_hold_no_message_up() {
    let build = || tokio::runtime::Builder::new_multi_thread();
    let server_runs = build()
        .worker_threads(2)
        .thread_name("the-server")
        // One that ends takes the count of its work with it.
        .thread_keep_alive(Duration::from_secs(3600))
        .on_thread_start(|| {
            let thread = std::fs::read_link("/proc/thread-self").unwrap();
            let id = thread.file_name().unwrap();
            let pinned = std::process::Command::new("taskset")
                .args(["-cp", "0,1"])
                .arg(id)
                .output();
            assert!(pinned.unwrap().status.success());
        })
        .enable_all()
        .build()
        .unwrap();
    let members_run = build().worker_threads(3).enable_all().build().unwrap();
    let (server, owner, owner_client) = server_runs.block_on(async {
        founded_with(|config| {
            config.behind_proxy = true;
            config.idle_timeout = Duration::from_secs(3600);
        })
        .await
    });
    members_run.block_on(members_fetch_tokens(server, owner, owner_client));
}

async fn members_fetch_tokens(server: TestServer, owner: Person, mut owner_client: Client) {
    let members = setting("MOOSE_LOAD_MEMBERS", 5000) as usize;
    let channels = setting("MOOSE_LOAD_CHANNELS", 10) as usize;
    let window = setting("MOOSE_LOAD_WINDOW", 300);
    let mut ids = vec![];
    for n in 0..channels {
        let change = Change::CreateChannel(pb::CreateChannel {
            name: format!("room-{n}"),
            ..Default::default()
        });
        let entry = owner_client.entry(&owner.identity, change).await;
        ids.push(owner_client.submit(entry).await.unwrap().sequence);
    }
    let general = ids[0];
    let entry = owner_client.entry(&owner.identity, invite(b"load")).await;
    owner_client.submit(entry).await.unwrap();
    // What an app asks for (crates/client/src/outbox/sealed.rs), at most eight kinds
    // a request, and those for mentions in one of their own.
    let mut kinds = vec![(0, Class::Upload, 8)];
    for &channel in &ids {
        kinds.extend([(channel, Class::Send, 2), (channel, Class::Control, 1)]);
        kinds.push((channel, Class::SendFiles, 1));
    }
    // Members may not mention everyone, so nobody asks for that.
    let mentions = [(0, Class::Mention, 2)];
    let fetches: Vec<Vec<u8>> = kinds
        .chunks(8)
        .chain(mentions.chunks(8))
        .enumerate()
        .map(|(i, kinds)| {
            let batches = kinds.iter().map(|&(channel, class, n)| pb::TokenBatch {
                class: class.to_u32(),
                channel,
                blinded: Blinded::new(n).blinded.clone(),
            });
            let request = Request::GetSendTokens(pb::GetSendTokens {
                batches: batches.collect(),
            });
            let frame = pb::ClientFrame {
                request_id: 1_000 + i as u64,
                space: 0,
                request: Some(request),
            };
            frame.encode_to_vec()
        })
        .collect();
    let fetches = Arc::new(fetches);

    let started = Instant::now();
    let clock = Instant::now();
    let arrivals: Arc<Mutex<Vec<(u32, u64)>>> = Arc::default();
    let answers: Arc<Mutex<Vec<(u64, usize)>>> = Arc::default();
    let refusals: Arc<Mutex<Vec<String>>> = Arc::default();
    let (go, goes) = tokio::sync::watch::channel(false);
    for index in 0..members {
        let person = Person::new();
        let document = person.document(1, vec![]);
        let at = address(index);
        let (mut client, ready) = Client::login_from(&server, &person, document, Some(&at)).await;
        ready.unwrap();
        let entry = client.entry(&person.identity, join(&person, b"load")).await;
        client.submit(entry).await.unwrap();
        let (mut sink, mut stream) = client.socket.split();
        let (arrivals, answers, refusals) = (arrivals.clone(), answers.clone(), refusals.clone());
        let (fetches, mut goes, asked_too) = (fetches.clone(), goes.clone(), answers.clone());
        tokio::spawn(async move {
            if goes.wait_for(|go| *go).await.is_err() {
                return;
            }
            // Spread evenly over the window, in no order.
            let share = (index * 7919 % members) as f64 / members as f64;
            tokio::time::sleep(Duration::from_secs_f64(share * window as f64)).await;
            for fetch in fetches.iter() {
                let asked = clock.elapsed().as_micros() as u64;
                asked_too.lock().unwrap().push((asked, index));
                sink.send(WsMessage::Binary(fetch.clone().into()))
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            std::future::pending::<()>().await;
        });
        tokio::spawn(async move {
            while let Some(Ok(message)) = stream.next().await {
                let WsMessage::Binary(bytes) = message else {
                    continue;
                };
                let at = clock.elapsed().as_micros() as u64;
                match pb::ServerFrame::decode(bytes.as_ref()).unwrap().frame {
                    Some(Frame::Event(e)) => {
                        if let Some(pb::event::Event::Message(m)) = e.event {
                            let (_, number, sent) = read_envelope(&m.envelope);
                            arrivals.lock().unwrap().push((number, at - sent));
                        }
                    }
                    Some(Frame::Response(r)) => match r.result {
                        Some(Reply::Error(e)) => refusals.lock().unwrap().push(e.message),
                        Some(Reply::SendTokens(t)) => {
                            let empty = t.batches.iter().any(|b| b.evaluated.is_empty());
                            if empty {
                                refusals.lock().unwrap().push("tokens left out".into());
                            }
                            answers.lock().unwrap().push((at, usize::MAX));
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
        });
    }
    eprintln!("{members} members on in {:.1?}", started.elapsed());
    // The owner read nothing meanwhile, and the server lets such a one go.
    owner_client = Client::login(&server, &owner).await.0;
    // Only its owner is in the group: the server sends to who may read.
    let me = device(&owner);
    let entries = owner_client.entries().await.unwrap();
    let founding = readers_at(&entries, general, 0).head;
    let mut group = me.create_group(general, 0, founding).unwrap();
    let head = owner_client.head().await;
    let readers = readers_at(&entries, general, head.sequence);
    let commit = me
        .reconcile(&mut group, &readers, &|_| None, false)
        .unwrap();
    let commit = commit.expect("the group's first change");
    let request = Request::SubmitCommit(pb::SubmitCommit {
        channel: general,
        epoch: 0,
        commit: commit.commit,
        head_sequence: readers.head.sequence,
        ..Default::default()
    });
    owner_client.request(request).await.unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;

    let per_member = fetches.len();
    let mut number = 0;
    for (what, seconds, fetching) in [("before", 60, false), ("while fetching", window, true)] {
        let cpu = server_cpu();
        let phase = Instant::now();
        let first = number;
        go.send(fetching).unwrap();
        let mut next = tokio::time::Instant::now();
        while phase.elapsed() < Duration::from_secs(seconds) {
            tokio::time::sleep_until(next).await;
            let sent = (next.into_std() - clock).as_micros() as u64;
            next += Duration::from_millis(500);
            let send = Request::SendMessage(pb::SendMessage {
                channel: general,
                epoch: 1,
                envelope: envelope(0, number, sent),
                // More come than the owner may send as texts in an hour. A
                // key message is stored and sent out as a text is.
                control: true,
                ..Default::default()
            });
            let frame = pb::ClientFrame {
                request_id: 100_000 + u64::from(number),
                space: 0,
                request: Some(send),
            };
            let frame = WsMessage::Binary(frame.encode_to_vec().into());
            owner_client.socket.send(frame).await.unwrap();
            number += 1;
        }
        let took = phase.elapsed().as_secs_f64();
        let cpu = server_cpu() - cpu;
        tokio::time::sleep(Duration::from_secs(5)).await;
        let mut waited: Vec<u64> = arrivals
            .lock()
            .unwrap()
            .iter()
            .filter(|a| a.0 >= first)
            .map(|a| a.1)
            .collect();
        waited.sort_unstable();
        assert_eq!(waited.len(), (number - first) as usize * members);
        let ms = |share: f64| quantile(&waited, share) as f64 / 1000.0;
        eprintln!(
            "{what}: {} messages to {members}: half within {:.1} ms, 95% {:.1}, 99% {:.1}, all {:.1}; the server took {:.0}% of one processor",
            number - first,
            ms(0.5),
            ms(0.95),
            ms(0.99),
            ms(1.0),
            cpu / took * 100.0,
        );
    }
    let refusals = refusals.lock().unwrap();
    assert!(
        refusals.is_empty(),
        "{} refused: {:?}",
        refusals.len(),
        refusals.first()
    );
    let all = answers.lock().unwrap();
    let answered = all.iter().filter(|a| a.1 == usize::MAX).count();
    eprintln!("{answered} of {} fetches answered", members * per_member);
    assert_eq!(answered, members * per_member);
}
