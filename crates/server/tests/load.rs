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
            group: 0,
            channel: general,
            epoch: group.epoch(),
            commit: commit.commit,
            welcome: commit.welcome.unwrap_or_default(),
            head_sequence: readers.head.sequence,
            call: false,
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
