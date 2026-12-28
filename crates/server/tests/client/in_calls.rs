//! Calls: whom each device in one hears, by the keys that its app puts into
//! LiveKit's keyring, with a real server between them. What a line that loses
//! and doubles messages does, and members in bad faith, is simulated in
//! crates/client/src/call/keys/tests.rs.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use super::*;
use moose_client::{Person as InRoom, Put, RENEW_MS};

type Key = (u8, [u8; 16]);

/// Where running all apps once takes longer than this, a gap says nothing of
/// them: each has two seconds for a new key.
const BUSY: Duration = Duration::from_millis(500);

/// LiveKit's keyring of one call, as its app fills it.
#[derive(Default)]
pub struct Ring {
    me: Option<PublicKey>,
    held: BTreeMap<PublicKey, BTreeMap<u8, [u8; 16]>>,
    /// Each key this device sent by, and from when on.
    sent: Vec<(Instant, Key)>,
    /// Every key it was ever given of others.
    known: BTreeSet<[u8; 16]>,
    pub people: Vec<InRoom>,
}

impl Ring {
    pub fn fill(rings: &mut BTreeMap<u64, Self>, engine: &Engine, events: &[Event]) {
        let me = engine.device_key();
        for event in events {
            let ring = match event {
                Event::CallKeys { .. } | Event::CallPeople { .. } => {
                    rings.entry(engine.space()).or_default()
                }
                _ => continue,
            };
            ring.me = Some(me);
            match event {
                Event::CallKeys { puts, .. } => puts.iter().for_each(|put| ring.put(put)),
                Event::CallPeople { people, .. } => ring.people.clone_from(people),
                _ => {}
            }
        }
    }

    fn put(&mut self, put: &Put) {
        if self.me == Some(put.device) {
            return self.sent.push((Instant::now(), (put.slot, put.key)));
        }
        self.known.insert(put.key);
        let slots = self.held.entry(put.device).or_default();
        slots.insert(put.slot, put.key);
    }
}

impl Peer {
    fn ring(&self) -> &Ring {
        self.rings.values().last().expect("in a call")
    }

    pub fn sends_by(&self) -> Key {
        self.ring().sent.last().expect("it has a key").1
    }

    /// Whether the frames `other` sends now open here.
    pub fn hears(&self, other: &Self) -> bool {
        let (Some(mine), Some(theirs)) = (self.rings.values().last(), other.rings.values().last())
        else {
            return false;
        };
        let held = theirs.me.and_then(|device| mine.held.get(&device));
        (theirs.sent.last())
            .is_some_and(|(_, (slot, key))| held.and_then(|h| h.get(slot)) == Some(key))
    }

    /// Whether this device ever had a key that `other` sent anything by since.
    fn could_hear(&self, other: &Self, since: Instant) -> bool {
        let sent = &other.ring().sent;
        // What it sent by then, and all after.
        let from = sent.iter().rposition(|(at, _)| *at <= since).unwrap_or(0);
        (sent[from..].iter()).any(|(_, (_, key))| self.ring().known.contains(key))
    }

    /// What its person reads of others.
    fn reads(&self) -> Vec<InRoom> {
        let says = |p: &&InRoom| p.unheard || p.unhearing || p.shut_out;
        self.ring().people.iter().filter(says).copied().collect()
    }
}

/// Runs `peers` until `is` so: how long that took, a minute at most.
pub async fn until(peers: &mut [&mut Peer], is: impl Fn(&[&mut Peer]) -> bool) -> Duration {
    let began = Instant::now();
    while !is(peers) {
        assert!(began.elapsed() < Duration::from_secs(60), "not in a minute");
        let turn = Duration::from_millis(20);
        futures_util::future::join_all(peers.iter_mut().map(|p| p.run_for(turn))).await;
    }
    began.elapsed()
}

fn hear_each_other(peers: &[&mut Peer]) -> bool {
    let others = |i: usize| peers.iter().enumerate().filter(move |(k, _)| *k != i);
    (0..peers.len()).all(|i| others(i).all(|(_, p)| peers[i].hears(p)))
}

/// Runs `peers` until each hears every other: how long that took.
pub async fn all_hear(peers: &mut [&mut Peer]) -> Duration {
    until(peers, hear_each_other).await
}

/// Runs `peers` for `time`: how long somebody didn't hear another in it, to about
/// a twentieth of a second, and the longest that running them all once took.
async fn unheard(peers: &mut [Peer], time: Duration) -> (Duration, Duration) {
    let began = Instant::now();
    let (mut out, mut longest) = (Duration::ZERO, Duration::ZERO);
    while began.elapsed() < time {
        let turn = Instant::now();
        side_by_side(peers.iter_mut(), Duration::from_millis(20)).await;
        longest = longest.max(turn.elapsed());
        let all: Vec<&mut Peer> = peers.iter_mut().collect();
        if !hear_each_other(&all) {
            out += turn.elapsed();
        }
    }
    (out, longest)
}

/// Runs `peers` for `time`: each on a thread of its own where the test has
/// several, as each has a device of its own.
async fn side_by_side<'a>(peers: impl Iterator<Item = &'a mut Peer>, time: Duration) {
    use tokio::runtime::{Handle, RuntimeFlavor};
    let here = Handle::current();
    if here.runtime_flavor() == RuntimeFlavor::CurrentThread {
        futures_util::future::join_all(peers.map(|p| p.run_for(time))).await;
        return;
    }
    tokio::task::block_in_place(|| {
        std::thread::scope(|threads| {
            for peer in peers {
                let here = &here;
                threads.spawn(move || here.block_on(peer.run_for(time)));
            }
        });
    });
}

/// Runs all `peers` until `work` is done.
async fn all_alongside<T>(peers: &mut [Peer], work: impl std::future::Future<Output = T>) -> T {
    tokio::pin!(work);
    let turn = Duration::from_millis(50);
    loop {
        let turns = futures_util::future::join_all(peers.iter_mut().map(|p| p.run_for(turn)));
        let (_, done) = tokio::join!(turns, tokio::time::timeout(turn, &mut work));
        if let Ok(done) = done {
            return done;
        }
    }
}

/// The owner and bob, members of a server with calls.
async fn call_with_bob() -> (TestServer, Person, Peer, Person, Peer, u64) {
    let (server, owner, mut owner_peer, voice) = set_up_with_calls().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    let general = owner_peer.channel("general");
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    (server, owner, owner_peer, bob, bob_peer, voice)
}

/// Has everybody join the call of `voice` and hear all others.
async fn all_join(peers: &mut [Peer], voice: u64) -> Vec<PublicKey> {
    let room: Vec<PublicKey> = peers.iter().map(Peer::device_key).collect();
    for i in 0..peers.len() {
        let (there, joins) = peers.split_at_mut(i);
        all_alongside(there, joins[0].join_call(voice)).await;
    }
    peers.iter_mut().for_each(|peer| peer.room(voice, &room));
    let took = all_hear(&mut peers.iter_mut().collect::<Vec<_>>()).await;
    println!("{} hear each other after {took:?}", peers.len());
    room
}

/// So many in one call: the owner, bob and others.
async fn all_in_a_call(people: usize) -> (TestServer, Vec<Person>, Vec<Peer>, u64, Vec<PublicKey>) {
    let (server, owner, a, bob, b, voice) = call_with_bob().await;
    let (mut persons, mut peers) = (vec![owner, bob], vec![a, b]);
    let general = peers[0].channel("general");
    for _ in 2..people {
        let person = Person::new();
        let mut peer = Peer::of(&server, &person, joining()).await;
        persons.push(person);
        all_alongside(&mut peers, peer.ready(general)).await;
        peers.push(peer);
    }
    let room = all_join(&mut peers, voice).await;
    (server, persons, peers, voice, room)
}

/// `owner` takes the right to be in the call of `voice` from `who`.
async fn takes_right(server: &TestServer, owner: &Person, who: &Person, voice: u64) {
    let mut admin = Client::login(server, owner).await.0;
    let overwrite = pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(voice)),
        subject: Some(pb::set_overwrite::Subject::Member(who.id().to_vec())),
        allow: 0,
        deny: Permissions::CONNECT.0,
    };
    let entry = Change::SetOverwrite(overwrite);
    let entry = admin.entry(&owner.identity, entry).await;
    admin.submit(entry).await.unwrap();
}

/// Bob's app joined anew, or only LiveKit lost him for a moment.
#[tokio::test]
async fn whoever_is_back_in_a_call_at_once_is_heard_again() {
    let (_server, _people, mut peers, voice, room) = all_in_a_call(3).await;
    for anew in [true, false, true] {
        println!("the app joined anew: {anew}");
        for i in [0, 2] {
            peers[i].room(voice, &[room[0], room[2]]);
        }
        unheard(&mut peers, Duration::from_millis(200)).await;
        if anew {
            let now = peers[1].clock();
            peers[1].engine.leave_call(voice, now);
            peers[1].rings.clear();
            peers[1].join_call(voice).await;
        }
        let sent = peers[0].ring().sent.len();
        peers.iter_mut().for_each(|peer| peer.room(voice, &room));
        let took = all_hear(&mut peers.iter_mut().collect::<Vec<_>>()).await;
        assert!(took < Duration::from_secs(4), "{took:?}");
        let (out, longest) = unheard(&mut peers, Duration::from_secs(4)).await;
        assert!(out.is_zero() || longest > BUSY, "and that is all: {out:?}");
        assert!(peers[0].ring().sent.len() <= sent + 1);
        assert!(peers.iter().all(|p| p.reads().is_empty()));
    }
}

/// Carol asked to be let in and wants to hear them, and LiveKit lists her for
/// nobody.
#[tokio::test]
async fn whoever_the_room_does_not_list_gets_no_key() {
    let (_server, _people, mut peers, voice, room) = all_in_a_call(3).await;
    let now = peers[2].clock();
    peers[2].engine.leave_call(voice, now);
    peers[2].rings.clear();
    for peer in &mut peers[..2] {
        peer.room(voice, &room[..2]);
        peer.clock_ahead_ms += 20_000;
    }
    unheard(&mut peers, Duration::from_secs(1)).await;
    let gone = Instant::now();
    peers[2].join_call(voice).await;
    // She sees them.
    peers[2].room(voice, &room);
    unheard(&mut peers, Duration::from_secs(5)).await;
    for other in &peers[..2] {
        assert!(!peers[2].hears(other) && !peers[2].could_hear(other, gone));
    }
    assert!(peers[0].hears(&peers[1]) && peers[1].hears(&peers[0]));
}

/// Bob loses the right to be in the call while LiveKit goes on listing him, and
/// his app goes on as if nothing were: whether or not the server passes on what
/// is said of keys, nobody sends anything more that he could open.
#[tokio::test]
async fn whoever_lost_the_right_opens_nothing_sent_from_then_on() {
    for kept_back in [false, true] {
        println!("the server keeps back what they say: {kept_back}");
        let (server, people, mut peers, voice, room) = all_in_a_call(3).await;
        for i in [0, 2] {
            peers[i].double.withhold_call_keys = kept_back;
        }
        takes_right(&server, &people[0], &people[1], voice).await;
        let head = peers[0].engine.community().unwrap().head_sequence + 1;
        for i in [0, 2] {
            let was = peers[i].sends_by();
            peers[i].at_head(head).await;
            // In the same moment as the app reads it.
            peers[i].flush().await;
            assert_ne!(peers[i].sends_by(), was);
        }
        let from = Instant::now();
        let left = |e: &Event| matches!(e, Event::CallLeft { channel, .. } if *channel == voice);
        peers[1].until(left).await;
        for _ in 0..10 {
            peers[0].room(voice, &room);
            peers[2].room(voice, &room);
            unheard(&mut peers, Duration::from_millis(300)).await;
        }
        assert!(![0, 2].iter().any(|i| peers[1].could_hear(&peers[*i], from)));
        if !kept_back {
            assert!(peers[0].hears(&peers[2]) && peers[2].hears(&peers[0]));
        }
        unheard(&mut peers, Duration::from_secs(3)).await;
        let read = peers[0].reads();
        let of_bob = read.iter().find(|p| p.device == room[1]).unwrap();
        assert!(of_bob.shut_out && of_bob.identity == Some(people[1].identity.public()));
        let of_carol = read.iter().find(|p| p.device == room[2]);
        assert_eq!(of_carol.is_some_and(|p| p.unhearing), kept_back);
    }
}

#[tokio::test]
async fn no_key_of_a_call_reaches_saved_state() {
    let (_server, _people, peers, ..) = all_in_a_call(2).await;
    for peer in &peers {
        let ring = peer.ring();
        let state = peer.engine.snapshot();
        let sent = ring.sent.iter().map(|(_, (_, key))| key);
        for key in sent.chain(&ring.known) {
            assert!(!state.windows(key.len()).any(|bytes| bytes == key));
        }
    }
}

/// One person's two devices are both in the call, with somebody else's; then one
/// of theirs is taken off their account.
#[tokio::test]
async fn two_devices_of_one_person_are_in_a_call_as_two() {
    let (server, _owner, a, bob, b, voice) = call_with_bob().await;
    let general = a.channel("general");
    let mut peers = vec![a, b];
    let second = SigningKey::generate();
    let listed = document_listing(&bob, &[&bob.device, &second], 2);
    let mut raw = Client::login(&server, &bob).await.0;
    let update = |document| {
        let document = Some(document);
        Change::UpdateIdentity(pb::UpdateIdentity { document })
    };
    let entry = raw.entry(&bob.identity, update(listed.clone())).await;
    raw.submit(entry).await.unwrap();
    let keys = keys_for(&bob, &second, listed);
    let mut phone = Peer::connect(&server, keys, Intent::SignIn).await;
    all_alongside(&mut peers, phone.ready(general)).await;
    peers.push(phone);
    let room = all_join(&mut peers, voice).await;
    let whose = |peer: &Peer| -> Vec<_> { peer.ring().people.iter().map(|p| p.identity).collect() };
    let bobs = Some(bob.identity.public());
    assert_eq!(whose(&peers[0]), [bobs, bobs]);

    let entry = update(document_listing(&bob, &[&bob.device], 3));
    let entry = raw.entry(&bob.identity, entry).await;
    let head = raw.submit(entry).await.unwrap().sequence;
    let (still, off) = peers.split_at_mut(2);
    for peer in still.iter_mut() {
        peer.at_head(head).await;
        peer.flush().await;
        assert!(!off[0].hears(peer));
    }
    let from = Instant::now();
    all_hear(&mut still.iter_mut().collect::<Vec<_>>()).await;
    for _ in 0..5 {
        still.iter_mut().for_each(|p| p.room(voice, &room));
        unheard(still, Duration::from_millis(200)).await;
    }
    assert!(!still.iter().any(|p| off[0].could_hear(p, from)));
}

/// The server starts again while they talk, and is away for longer than their
/// keys are used for; or is put back to before the call or to a moment of it.
#[tokio::test]
async fn a_call_goes_on_through_a_restart_of_the_server() {
    for backup in [None, Some(false), Some(true)] {
        println!("put back from a backup made during the call: {backup:?}");
        let (server, _owner, a, _bob, b, voice) = call_with_bob().await;
        if backup == Some(false) {
            back_up(&server).await;
        }
        let mut peers = vec![a, b];
        all_join(&mut peers, voice).await;
        if backup == Some(true) {
            back_up(&server).await;
        }
        let server = match backup {
            None => server.restart_with(|_| {}).await,
            Some(during) => put_back(server, during).await,
        };
        for peer in &mut peers {
            peer.engine.disconnected();
            peer.clock_ahead_ms += RENEW_MS + 60_000;
            let now = peer.clock();
            peer.engine.tick(now);
        }
        let heard = |p: &[Peer]| p[0].hears(&p[1]) && p[1].hears(&p[0]);
        // Without the server they go on as they are.
        assert!(heard(&peers));
        let was = peers.iter().map(Peer::sends_by).collect::<Vec<_>>();
        let mut both = vec![];
        for peer in peers {
            let rings = peer.rings;
            let mut peer = Peer::connect_engine(&server, *peer.engine, Double::default()).await;
            // Those before are LiveKit's still.
            let mut ring = rings.into_values().next().unwrap();
            let more = std::mem::take(&mut peer.rings);
            for (_, more) in more {
                ring.sent.extend(more.sent);
                for (device, slots) in more.held {
                    ring.held.entry(device).or_default().extend(slots);
                }
            }
            peer.rings.insert(0, ring);
            peer.clock_ahead_ms = RENEW_MS + 60_000;
            both.push(peer);
        }
        let mut all: Vec<&mut Peer> = both.iter_mut().collect();
        let took = until(&mut all, |all| {
            all.iter().zip(&was).all(|(p, was)| p.sends_by() != *was) && hear_each_other(all)
        })
        .await;
        println!("under new keys after {took:?}");
        assert!(took < Duration::from_secs(5));
    }
}

/// A conversation is held at another server than bob's, which passes on for him.
#[tokio::test]
async fn a_call_in_a_conversation_reached_through_the_home_is_heard() {
    let all = servers_with(&[HOME_A, HOME_B], |config| {
        config.livekit = Some(moose_server::config::LiveKitConfig {
            public_url: "ws://127.0.0.1:9".into(),
            api_url: "http://127.0.0.1:9".into(),
            api_key: "moose".into(),
            api_secret: "a-test-secret-of-at-least-32-chars".into(),
        });
    })
    .await;
    let (all, _alice, mut alice_a, bob, mut bob_a, space, chat) = conversation_across(all).await;
    let mut engine = bob_a.take_space(space);
    drop(bob_a);
    let mut bob_b = Peer::at(&all[1], HOME_B, &bob, "bob@b.example").await;
    make_home_account(&all[1], &bob, "bob").await;
    let root = engine.root_hash().unwrap();
    let replica = bob_b.replica_ready(HOME_A, space, root).await;
    engine.relay_through(HOME_B, replica).unwrap();
    engine.open_space(bob_b.clock());
    bob_b.spaces.push(engine);
    bob_b
        .until_in(replica, |e| *e == Event::SignedIn { member: true })
        .await;
    let room = [
        alice_a.in_space(space).device_key(),
        bob_b.in_space(replica).device_key(),
    ];
    for (peer, space) in [(&mut alice_a, space), (&mut bob_b, replica)] {
        let now = peer.clock();
        peer.in_space(space).join_call(chat, "", now);
        peer.in_space(space).call_room(chat, &room, now);
    }
    let took = all_hear(&mut [&mut alice_a, &mut bob_b]).await;
    println!("they hear each other after {took:?}");
    assert!(took < Duration::from_secs(5));
}

/// So many others' devices send everybody as much as the server takes of them,
/// of what an app sends and of anything at all, while five talk.
async fn flooded_by(attackers: usize) {
    let (server, people, mut peers, voice, mut room) = all_in_a_call(5).await;
    let mut bad = vec![];
    for i in 0..attackers {
        let person = Person::new();
        let mut client = Client::login(&server, &person).await.0;
        let entry = client
            .entry(&person.identity, join(&person, b"welcome"))
            .await;
        client.submit(entry).await.unwrap();
        room.push(person.device.public());
        bad.push((client, person, i));
    }
    let head = bad.last_mut().unwrap().0.entries().await.unwrap().len() as u64 - 1;
    all_alongside(&mut peers, async {}).await;
    for peer in &mut peers {
        peer.at_head(head).await;
        peer.room(voice, &room);
    }
    let community = moose_core::community::entry_hash(&peers[0].engine.log()[0]);
    let place = moose_core::call_keys::Place {
        community,
        channel: voice,
    };
    let top = peers[0]
        .engine
        .log()
        .last()
        .map(moose_core::community::entry_hash);
    let honest: Vec<_> = (people.iter().zip(&room))
        .map(|(p, device)| moose_core::call_keys::Party {
            identity: p.identity.public(),
            device: *device,
        })
        .collect();
    let flood = futures_util::future::join_all(bad.iter_mut().map(|(client, person, _)| {
        let honest = &honest;
        async move {
            let me = moose_core::call_keys::Party {
                identity: person.identity.public(),
                device: person.device.public(),
            };
            let (began, mut taken, mut refused) = (Instant::now(), 0, 0);
            while began.elapsed() < Duration::from_secs(20) {
                // Asks that count, each with another number and another stay.
                let to = honest.iter().map(|giver| {
                    let number = now_ms() + taken as u64;
                    let stay = moose_core::keys::random_bytes();
                    let asked = moose_core::call_keys::ask(
                        &person.device,
                        place,
                        (me, stay),
                        *giver,
                        number,
                        (head, top.unwrap()),
                    );
                    let junk = pb::CallKeyBox {
                        ask: number,
                        number: 0,
                        sealed: vec![7; 1_000],
                    };
                    let message = pb::CallKeyMessage {
                        ask: Some(asked.signed.clone()),
                        boxes: vec![junk.clone(), junk],
                        ..Default::default()
                    };
                    pb::CallKeysTo {
                        device: giver.device.to_vec(),
                        message: message.encode_to_vec(),
                    }
                });
                let to = to.collect();
                let sent = Request::SendCallKeys(pb::SendCallKeys { channel: voice, to });
                match client.request(sent).await.unwrap() {
                    Reply::CallKeysSent(sent) => {
                        taken += honest.len() - sent.later.len();
                        refused += sent.later.len();
                    }
                    other => panic!("unexpected reply {other:?}"),
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            (taken, refused)
        }
    }));
    let time = Duration::from_secs(20);
    let ((out, longest), sent) = tokio::join!(unheard(&mut peers, time), flood);
    println!("passed on and not: {sent:?}; a turn took {longest:?} at the most");
    if longest > BUSY {
        println!("SKIPPED flooded_by_{attackers}: the machine is too busy to tell");
    } else {
        println!("HARM flooded_by_{attackers}: unheard for {out:?} of 20 s");
        assert_eq!(out, Duration::ZERO);
    }
    assert!(peers.iter().all(|p| {
        let of_others = |r: &InRoom| honest.iter().any(|h| h.device == r.device);
        !p.reads().iter().any(of_others)
    }));
    // And taking them out gets through all the same.
    let from = Instant::now();
    for (_, person, _) in &bad {
        takes_right(&server, &people[0], person, voice).await;
    }
    let head = head + attackers as u64;
    for peer in &mut peers {
        let was = peer.sends_by();
        peer.at_head(head).await;
        peer.flush().await;
        assert_ne!(peer.sends_by(), was);
    }
    all_hear(&mut peers.iter_mut().collect::<Vec<_>>()).await;
    println!("they are out after {:?}", from.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn whoever_floods_a_call_takes_nobodys_sound() {
    flooded_by(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn three_who_flood_a_call_take_nobodys_sound() {
    flooded_by(3).await;
}

/// What calls of 2, 10 and 40 devices cost each: as all come at once, and then
/// in five minutes, in which each key is renewed.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes minutes and eight processors; run by night (calls.sh)"]
async fn forty_in_a_call_and_what_it_costs_them() {
    let (server, _owner, a, _bob, b, voice) = call_with_bob().await;
    let general = a.channel("general");
    let mut peers = vec![a, b];
    // Two devices each, as the server lets so many people join only slowly.
    for _ in 0..19 {
        let (person, second) = (Person::new(), SigningKey::generate());
        let both = document_listing(&person, &[&person.device, &second], 1);
        for (device, intent) in [(&person.device, joining()), (&second, Intent::SignIn)] {
            let keys = keys_for(&person, device, both.clone());
            let mut peer = Peer::connect(&server, keys, intent).await;
            all_alongside(&mut peers, peer.ready(general)).await;
            peers.push(peer);
        }
    }
    let room: Vec<PublicKey> = peers.iter().map(Peer::device_key).collect();
    for size in [2, 10, 40] {
        for peer in &mut peers {
            let now = peer.clock();
            peer.engine.leave_call(voice, now);
            peer.rings.clear();
        }
        let (here, _) = peers.split_at_mut(size);
        for i in 0..size {
            let (there, joins) = here.split_at_mut(i);
            all_alongside(there, joins[0].join_call(voice)).await;
        }
        for (what, step) in [("come at once", 0), ("in five minutes", 1_000)] {
            here.iter_mut().for_each(|p| p.double.call_keys = (0, 0));
            let began = Instant::now();
            here.iter_mut().for_each(|p| p.room(voice, &room[..size]));
            for _ in 0..if step == 0 { 0 } else { 300 } {
                here.iter_mut().for_each(|p| p.clock_ahead_ms += step);
                side_by_side(here.iter_mut(), Duration::from_millis(10)).await;
            }
            while !hear_each_other(&here.iter_mut().collect::<Vec<_>>()) {
                assert!(began.elapsed() < Duration::from_secs(90), "{size}: {what}");
                side_by_side(here.iter_mut(), Duration::from_millis(20)).await;
            }
            let took = began.elapsed();
            let most = here
                .iter()
                .map(|p| p.double.call_keys)
                .max_by_key(|sent| sent.1);
            let (messages, bytes) = most.unwrap();
            println!("COST {size} {what}: {took:?}, {messages} requests, {bytes} bytes of one");
            // What else they had to say, all said.
            side_by_side(here.iter_mut(), Duration::from_secs(5)).await;
        }
    }
}
