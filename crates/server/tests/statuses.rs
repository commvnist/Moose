//! Members' statuses, sealed and unread by the server, and who appears
//! offline: nothing any member is told may show that they are there;
//! against a real PostgreSQL (MOOSE_TEST_DATABASE_URL).

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::kept::{at_home, until, until_kept};
use common::*;
use moose_core::address::Host;
use moose_core::status::SEALED_BYTES;
use pb::event::Event;

const A: &str = "a.example";
const B: &str = "b.example";

/// A sealed status, as the server sees one.
fn sealed(byte: u8) -> Vec<u8> {
    vec![byte; SEALED_BYTES]
}

async fn set(
    client: &mut Client,
    sealed: Option<Vec<u8>>,
    replaces: &[u8],
    hidden: Option<bool>,
) -> Result<pb::StatusKept, pb::Error> {
    let request = Request::SetStatus(pb::SetStatus {
        sealed,
        replaces: replaces.to_vec(),
        hidden,
    });
    client.request(request).await.map(|r| match r {
        Reply::StatusKept(kept) => kept,
        other => panic!("unexpected reply {other:?}"),
    })
}

async fn hide(client: &mut Client, hidden: bool) {
    set(client, None, &[], Some(hidden)).await.unwrap();
}

async fn get(client: &mut Client, ask: pb::GetStatuses) -> Result<pb::Statuses, pb::Error> {
    client
        .request(Request::GetStatuses(ask))
        .await
        .map(|r| match r {
            Reply::Statuses(statuses) => statuses,
            other => panic!("unexpected reply {other:?}"),
        })
}

/// What `client` is given of every member: whose, and what.
async fn all_of(client: &mut Client) -> Vec<(Vec<u8>, Vec<u8>)> {
    let statuses = get(client, pb::GetStatuses::default()).await.unwrap();
    let rows = statuses.rows.into_iter();
    rows.map(|row| (row.member, row.sealed)).collect()
}

async fn online(client: &mut Client) -> Vec<Vec<u8>> {
    match client
        .request(Request::GetPresence(pb::GetPresence {}))
        .await
        .unwrap()
    {
        Reply::Online(online) => online.identities,
        other => panic!("unexpected reply {other:?}"),
    }
}

/// Everything `client` was told of `person` since it was last asked, after
/// `wait`, but the log's entries.
async fn told_of(client: &mut Client, person: &Person, wait: Duration) -> Vec<Event> {
    tokio::time::sleep(wait).await;
    client.head().await;
    let events = std::mem::take(&mut client.events).into_iter();
    let id = person.id().to_vec();
    events
        .filter_map(|e| e.event)
        .filter(|e| match e {
            Event::Presence(p) => p.identity == id,
            Event::StatusChanged(s) => s.row.as_ref().unwrap().member == id,
            _ => false,
        })
        .collect()
}

const SOON: Duration = Duration::from_millis(500);

fn presence(person: &Person, online: bool) -> Event {
    Event::Presence(pb::Presence {
        identity: person.id().to_vec(),
        online,
    })
}

/// A member who joined `server`'s community on this connection.
async fn member(server: &TestServer, owner: &Person, at_owner: &mut Client) -> (Person, Client) {
    let person = Person::new();
    let code = person.id().to_vec();
    let entry = at_owner.entry(&owner.identity, invite(&code)).await;
    at_owner.submit(entry).await.unwrap();
    let (mut client, _) = Client::login(server, &person).await;
    let entry = client.entry(&person.identity, join(&person, &code)).await;
    client.submit(entry).await.unwrap();
    (person, client)
}

async fn rows(server: &TestServer) -> Vec<(i64, Vec<u8>, bool, Option<Vec<u8>>)> {
    sqlx::query_as("SELECT space, member, hidden, sealed FROM member_statuses ORDER BY 1, 2")
        .fetch_all(&server.pool)
        .await
        .unwrap()
}

/// Waits until nobody of `person`'s is connected to `server`.
async fn until_gone(server: &TestServer, person: &Person) {
    until("the connection's end", || async {
        let here = server.app.presence.lock().unwrap();
        !here.contains_key(&person.id())
    })
    .await;
}

// -- Appearing offline -----------------------------------------------------

/// A conversation of `owner` with `person`, who both are at home here.
async fn talks_with(
    owner: &Person,
    at_owner: &mut Client,
    person: &Person,
    at_person: &mut Client,
) -> u64 {
    let space = at_owner.create_space(pb::SpaceKind::Direct).await.unwrap();
    at_owner.open_space(space).await.unwrap();
    let found = found_conversation(owner, pb::SpaceKind::Direct);
    at_owner.submit(found).await.unwrap();
    let entry = at_owner
        .entry(&owner.identity, invite_for(b"alice", person))
        .await;
    at_owner.submit(entry).await.unwrap();
    at_owner.space = 0;
    at_person.open_space(space).await.unwrap();
    let entry = at_person
        .entry(&person.identity, join(person, b"alice"))
        .await;
    at_person.submit(entry).await.unwrap();
    space
}

/// Conversation `space` once more under each of `numbers`.
async fn copied(pool: &sqlx::PgPool, space: u64, numbers: std::ops::RangeInclusive<i64>) {
    for sql in [
        "INSERT INTO spaces (id, creator, kind)
         SELECT n, creator, kind FROM spaces, generate_series($2::bigint, $3) n WHERE id = $1",
        "INSERT INTO governance_log (space, sequence, hash, entry)
         SELECT n, sequence, hash, entry FROM governance_log, generate_series($2::bigint, $3) n WHERE space = $1",
    ] {
        let sql = sqlx::query(sql).bind(space as i64);
        let sql = sql.bind(numbers.start()).bind(numbers.end());
        sql.execute(pool).await.unwrap();
    }
}

/// Many people in many conversations each who come at the same moment, as
/// after a restart: all of them together end nobody's connection.
#[tokio::test]
async fn many_people_in_many_conversations_come_at_once_and_every_connection_stays() {
    const EACH: i64 = 200;
    let (server, owner, mut at_owner) = founded().await;
    make_home_account(&server, &owner, "owner").await;
    let mut people = Vec::new();
    for n in 0..12 {
        let (person, mut client) = member(&server, &owner, &mut at_owner).await;
        make_home_account(&server, &person, &format!("person{n}")).await;
        let space = talks_with(&person, &mut client, &owner, &mut at_owner).await;
        at_owner.space = 0;
        people.push((person, space));
    }
    drop(at_owner);
    let server = server
        .restart_after(async |pool| {
            for (n, (_, space)) in (0..).zip(&people) {
                copied(pool, *space, n * EACH + 1..=(n + 1) * EACH).await;
            }
        })
        .await;
    let (mut at_owner, _) = Client::login(&server, &owner).await;
    at_owner.events.clear();
    let come = people
        .iter()
        .map(|(person, _)| Client::login(&server, person));
    let mut here = futures_util::future::join_all(come).await;
    tokio::time::sleep(SOON).await;
    for (client, _) in &mut here {
        client.head().await;
    }
    at_owner.head().await;
    let told = at_owner.events.iter().filter_map(|e| match &e.event {
        Some(Event::Presence(p)) if p.online => Some(p.identity.clone()),
        _ => None,
    });
    let told: std::collections::BTreeSet<_> = told.collect();
    assert!(people.iter().all(|(p, _)| told.contains(&p.id().to_vec())));
}

/// Someone who comes, goes and comes again in 1,500 conversations: nobody's
/// connection ends for all that is told of it, nor their own, and nobody
/// goes on seeing them there once they went.
#[tokio::test]
async fn someone_in_very_many_conversations_comes_and_goes_and_every_connection_stays() {
    let (server, owner, mut at_owner) = founded().await;
    let (alice, mut at_alice) = member(&server, &owner, &mut at_owner).await;
    make_home_account(&server, &owner, "owner").await;
    let space = talks_with(&owner, &mut at_owner, &alice, &mut at_alice).await;
    drop((at_alice, at_owner));
    let server = server
        .restart_after(async |pool| copied(pool, space, 1..=1500).await)
        .await;
    // The owner looks at one of the last to be told.
    let (mut at_owner, _) = Client::login(&server, &owner).await;
    at_owner.open_space(1499).await.unwrap();
    at_owner.space = 0;
    let (mut at_alice, _) = Client::login(&server, &alice).await;
    let (here, away) = (presence(&alice, true), presence(&alice, false));
    let told = told_of(&mut at_owner, &alice, SOON).await;
    assert_eq!(told, [here.clone(), here]);
    at_alice.head().await;
    drop(at_alice);
    until_gone(&server, &alice).await;
    let told = told_of(&mut at_owner, &alice, SOON).await;
    assert_eq!(told, [away.clone(), away]);

    at_owner.frame_spaces.clear();
    for _ in 0..5 {
        drop(Client::login(&server, &alice).await);
    }
    until_gone(&server, &alice).await;
    tokio::time::sleep(SOON).await;
    at_owner.head().await;
    let mut last = std::collections::BTreeMap::new();
    for (event, space) in at_owner.events.iter().zip(&at_owner.frame_spaces) {
        if let Some(Event::Presence(told)) = &event.event {
            last.insert(*space, told.online);
        }
    }
    assert_eq!(
        last.into_iter().collect::<Vec<_>>(),
        [(0, false), (1499, false)]
    );
}

/// Whoever hides goes offline for the others as anyone who leaves does, and
/// nothing after shows that they are there: not what another device of
/// theirs does, of a version that knows no statuses, nor a restart.
#[tokio::test]
async fn someone_who_appears_offline_is_offline_to_everyone() {
    let (server, owner, mut at_owner) = founded().await;
    let (alice, at_alice) = member(&server, &owner, &mut at_owner).await;
    let (dave, mut at_dave) = member(&server, &owner, &mut at_owner).await;
    let (away, here) = ([presence(&alice, false)], [presence(&alice, true)]);

    told_of(&mut at_owner, &alice, SOON).await;
    drop(at_alice);
    until_gone(&server, &alice).await;
    let left = told_of(&mut at_owner, &alice, SOON).await;
    let (mut at_alice, _) = Client::login(&server, &alice).await;
    assert_eq!(told_of(&mut at_owner, &alice, SOON).await, here);
    told_of(&mut at_dave, &alice, SOON).await;

    hide(&mut at_alice, true).await;
    let hid = told_of(&mut at_owner, &alice, SOON).await;
    assert_eq!((&hid[..], &left[..]), (&away[..], &away[..]));
    assert_eq!(told_of(&mut at_dave, &alice, SOON).await, away);
    assert!(!online(&mut at_owner).await.contains(&alice.id().to_vec()));
    assert!(online(&mut at_owner).await.contains(&dave.id().to_vec()));

    // Once more, a second device, and all of them going.
    hide(&mut at_alice, true).await;
    let (older, ready) = Client::login_saying(&server, &alice, pb::Hidden::NotKnown).await;
    assert!(ready.statuses && ready.hidden);
    drop((at_alice, older));
    until_gone(&server, &alice).await;
    assert_eq!(told_of(&mut at_owner, &alice, SOON).await, []);

    drop((at_owner, at_dave));
    let server = server.restart().await;
    let (mut at_owner, _) = Client::login(&server, &owner).await;
    let (_older, ready) = Client::login_saying(&server, &alice, pb::Hidden::NotKnown).await;
    assert!(ready.hidden);
    let (mut at_alice, _) = Client::login_saying(&server, &alice, pb::Hidden::Yes).await;
    assert_eq!(told_of(&mut at_owner, &alice, SOON).await, []);
    assert!(!online(&mut at_owner).await.contains(&alice.id().to_vec()));

    // Whoever comes back says what they are first: nobody sees them there
    // with what they said before.
    let kept = set(&mut at_alice, Some(sealed(1)), &[], Some(false)).await;
    assert!(kept.unwrap().taken);
    let told = told_of(&mut at_owner, &alice, SOON).await;
    assert!(matches!(told[0], Event::StatusChanged(_)), "{told:?}");
    assert_eq!(told[1..], here);
    assert!(online(&mut at_owner).await.contains(&alice.id().to_vec()));
}

/// An app that has yet to read what its person chose says so: where this
/// server knows nothing either, nobody is told for 10 seconds.
#[tokio::test]
async fn nobody_is_told_of_someone_who_may_appear_offline_until_that_is_known() {
    let (server, owner, mut at_owner) = founded().await;
    let (alice, at_alice) = member(&server, &owner, &mut at_owner).await;
    drop(at_alice);
    until_gone(&server, &alice).await;
    let forget = async || {
        sqlx::query("DELETE FROM member_statuses")
            .execute(&server.pool)
            .await
            .unwrap();
    };
    forget().await;
    drop(at_owner);
    // Nothing of it in memory either.
    let server = server.restart().await;
    let (mut at_owner, _) = Client::login(&server, &owner).await;
    let id = alice.id().to_vec();

    let since = Instant::now();
    let (at_alice, ready) = Client::login_saying(&server, &alice, pb::Hidden::NotKnown).await;
    assert!(!ready.hidden);
    let told = told_of(&mut at_owner, &alice, Duration::from_secs(8)).await;
    assert_eq!(told, []);
    assert!(!online(&mut at_owner).await.contains(&id));
    at_owner
        .event_where(|e| (e == presence(&alice, true)).then_some(()))
        .await;
    assert!(since.elapsed() < Duration::from_secs(13));
    assert!(online(&mut at_owner).await.contains(&id));
    // It counts as known from then on.
    drop(at_alice);
    until_gone(&server, &alice).await;
    told_of(&mut at_owner, &alice, SOON).await;
    let (at_alice, _) = Client::login_saying(&server, &alice, pb::Hidden::NotKnown).await;
    let told = told_of(&mut at_owner, &alice, SOON).await;
    assert_eq!(told, [presence(&alice, true)]);
    drop(at_alice);
    until_gone(&server, &alice).await;
}

/// As after a failover or from a backup: the server lost who hides, and the
/// app says it, or closes before it could.
#[tokio::test]
async fn an_app_that_says_its_person_appears_offline_is_believed_where_nothing_is_stored() {
    let (server, owner, mut at_owner) = founded().await;
    let (alice, at_alice) = member(&server, &owner, &mut at_owner).await;
    let (bob, at_bob) = member(&server, &owner, &mut at_owner).await;
    let (carol, mut at_carol) = member(&server, &owner, &mut at_owner).await;
    // Of Carol the server holds that she is there for all to see.
    hide(&mut at_carol, false).await;
    drop((at_alice, at_bob, at_carol, at_owner));
    for person in [&alice, &bob, &carol] {
        until_gone(&server, person).await;
    }
    let server = server.restart().await;
    let (mut at_owner, _) = Client::login(&server, &owner).await;

    // One that has yet to read goes again before it could say.
    let (at_bob, _) = Client::login_saying(&server, &bob, pb::Hidden::NotKnown).await;
    drop(at_bob);
    let (_at_alice, ready) = Client::login_saying(&server, &alice, pb::Hidden::Yes).await;
    assert!(ready.hidden);
    let stored = rows(&server).await;
    assert!(stored.contains(&(0, alice.id().to_vec(), true, None)));
    // One that says other than what is stored: what is stored stays, but
    // nobody is told before the app says it again, or takes it back.
    let (mut at_carol, ready) = Client::login_saying(&server, &carol, pb::Hidden::Yes).await;
    assert!(!ready.hidden);
    tokio::time::sleep(Duration::from_secs(11)).await;
    for person in [&alice, &bob, &carol] {
        assert_eq!(told_of(&mut at_owner, person, Duration::ZERO).await, []);
        assert!(!online(&mut at_owner).await.contains(&person.id().to_vec()));
    }
    hide(&mut at_carol, false).await;
    let told = told_of(&mut at_owner, &carol, SOON).await;
    assert_eq!(told, [presence(&carol, true)]);
}

/// Hidden everywhere means in places they come to later too.
#[tokio::test]
async fn someone_who_appears_offline_joins_a_conversation_unseen() {
    let (server, owner, mut at_owner) = founded().await;
    let (alice, mut at_alice) = member(&server, &owner, &mut at_owner).await;
    hide(&mut at_alice, true).await;
    make_home_account(&server, &owner, "owner").await;
    let space = at_owner.create_space(pb::SpaceKind::Direct).await.unwrap();
    at_owner.open_space(space).await.unwrap();
    let found = found_conversation(&owner, pb::SpaceKind::Direct);
    at_owner.submit(found).await.unwrap();
    let entry = at_owner
        .entry(&owner.identity, invite_for(b"alice", &alice))
        .await;
    at_owner.submit(entry).await.unwrap();
    told_of(&mut at_owner, &alice, SOON).await;

    at_alice.open_space(space).await.unwrap();
    let entry = at_alice
        .entry(&alice.identity, join(&alice, b"alice"))
        .await;
    at_alice.submit(entry).await.unwrap();
    assert_eq!(told_of(&mut at_owner, &alice, SOON).await, []);
    assert!(!online(&mut at_owner).await.contains(&alice.id().to_vec()));
    assert!(at_alice.open_space(space).await.unwrap().hidden);
    let stored = rows(&server).await;
    assert!(stored.contains(&(space as i64, alice.id().to_vec(), true, None)));

    // Shown in the conversation alone, they are still offline in the
    // community, whose members learn nothing of it.
    let mut in_community = Client::login(&server, &owner).await.0;
    hide(&mut at_alice, false).await;
    let told = told_of(&mut at_owner, &alice, SOON).await;
    assert_eq!(told, [presence(&alice, true)]);
    assert!(
        !online(&mut in_community)
            .await
            .contains(&alice.id().to_vec())
    );
}

// -- What is kept ----------------------------------------------------------

#[tokio::test]
async fn a_status_reaches_members_at_once_and_those_who_come_later() {
    let (server, owner, mut at_owner) = founded().await;
    let (alice, mut at_alice) = member(&server, &owner, &mut at_owner).await;
    let id = alice.id().to_vec();
    told_of(&mut at_owner, &alice, SOON).await;

    let first = set(&mut at_alice, Some(sealed(1)), &[], None)
        .await
        .unwrap();
    assert!(first.taken && first.tag.len() == 8);
    let changed = |tag: &[u8], sealed: Vec<u8>| {
        Event::StatusChanged(pb::StatusChanged {
            row: Some(pb::StatusRow {
                member: id.clone(),
                tag: tag.to_vec(),
                sealed,
            }),
        })
    };
    let told = told_of(&mut at_owner, &alice, SOON).await;
    assert_eq!(told, [changed(&first.tag, sealed(1))]);
    drop(at_alice);

    // Another device, that knew of none, is told what is there.
    let (mut at_alice, _) = Client::login(&server, &alice).await;
    let late = set(&mut at_alice, Some(sealed(2)), &[], None)
        .await
        .unwrap();
    let there = pb::StatusKept {
        taken: false,
        tag: first.tag.clone(),
        sealed: sealed(1),
    };
    assert_eq!(late, there);
    let second = set(&mut at_alice, Some(sealed(2)), &first.tag, None).await;
    let second = second.unwrap();
    assert!(second.taken && second.tag != first.tag);
    assert_eq!(
        all_of(&mut at_owner).await,
        [(id.clone(), sealed(2))],
        "the newest alone"
    );
    // Whoever holds it is only told that it is still so.
    let have = |tags: &[&[u8]]| pb::GetStatuses {
        have: tags.iter().map(|t| t.to_vec()).collect(),
        ..Default::default()
    };
    let same = get(&mut at_owner, have(&[&[9; 8], &second.tag])).await;
    let same = same.unwrap();
    assert_eq!((same.rows, same.kept), (vec![], vec![0b10]));

    told_of(&mut at_owner, &alice, SOON).await;
    let ended = set(&mut at_alice, Some(vec![]), &second.tag, None).await;
    assert!(ended.unwrap().taken);
    let told = told_of(&mut at_owner, &alice, SOON).await;
    assert_eq!(told, [changed(&[], vec![])]);
    assert_eq!(all_of(&mut at_owner).await, []);

    // One size alone, and something to do.
    for (sealed, hidden) in [
        (Some(vec![1; SEALED_BYTES - 1]), Some(true)),
        (Some(vec![1; SEALED_BYTES + 1]), None),
        (None, None),
    ] {
        let refused = set(&mut at_alice, sealed, &[], hidden).await.unwrap_err();
        assert_eq!(code(&refused), ErrorCode::Malformed);
    }
    let mut at_stranger = Client::login(&server, &Person::new()).await.0;
    let refused = set(&mut at_stranger, Some(sealed(3)), &[], None).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::NotAMember);
    let refused = get(&mut at_stranger, pb::GetStatuses::default()).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::NotAMember);
    let many = vec![[0u8; 8].as_slice(); 501];
    let refused = get(&mut at_owner, have(&many)).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Malformed);
}

#[tokio::test]
async fn statuses_are_given_by_the_page_and_set_only_so_often() {
    let (server, owner, mut at_owner) = founded().await;
    let (alice, mut at_alice) = member(&server, &owner, &mut at_owner).await;
    let (bob, mut at_bob) = member(&server, &owner, &mut at_owner).await;
    let mut ids = [alice.id().to_vec(), bob.id().to_vec()];
    ids.sort();
    for client in [&mut at_alice, &mut at_bob] {
        set(client, Some(sealed(1)), &[], None).await.unwrap();
    }
    let ranged = |after: &[u8], through: &[u8]| pb::GetStatuses {
        after: after.to_vec(),
        through: through.to_vec(),
        have: vec![],
    };
    for (after, through, expected) in [
        (&[][..], &ids[0][..], &ids[..1]),
        (&ids[0], &[], &ids[1..]),
        (&ids[0], &ids[1], &ids[1..]),
        (&ids[1], &[], &[]),
    ] {
        let given = get(&mut at_owner, ranged(after, through)).await.unwrap();
        let members: Vec<Vec<u8>> = given.rows.into_iter().map(|r| r.member).collect();
        assert_eq!(members, expected);
        assert_eq!(given.through, Vec::<u8>::new());
    }
    // One was set already.
    for _ in 1..10 {
        set(&mut at_alice, None, &[], Some(false)).await.unwrap();
    }
    let refused = set(&mut at_alice, None, &[], Some(false)).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::RateLimited);
    set(&mut at_bob, None, &[], Some(false)).await.unwrap();
}

/// Someone out gets nothing more, and nothing of theirs is kept.
#[tokio::test]
async fn whoever_is_removed_gets_no_status_and_leaves_none() {
    let (server, owner, mut at_owner) = founded().await;
    let (alice, mut at_alice) = member(&server, &owner, &mut at_owner).await;
    let (bob, mut at_bob) = member(&server, &owner, &mut at_owner).await;
    let first = set(&mut at_bob, Some(sealed(1)), &[], None).await.unwrap();
    set(&mut at_alice, Some(sealed(2)), &[], Some(true))
        .await
        .unwrap();
    let kick = Change::Kick(pb::Kick {
        member: alice.id().to_vec(),
        ..Default::default()
    });
    let entry = at_owner.entry(&owner.identity, kick).await;
    at_owner.submit(entry).await.unwrap();
    let of_alice = async || {
        let rows = rows(&server).await;
        rows.into_iter()
            .filter(|r| r.1 == alice.id().to_vec())
            .count()
    };
    assert_eq!(of_alice().await, 0);

    let (mut at_alice, _) = Client::login(&server, &alice).await;
    at_alice.events.clear();
    set(&mut at_bob, Some(sealed(3)), &first.tag, None)
        .await
        .unwrap();
    assert_eq!(told_of(&mut at_alice, &bob, SOON).await, []);
    let refused = get(&mut at_alice, pb::GetStatuses::default()).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::NotAMember);
    let refused = set(&mut at_alice, Some(sealed(4)), &[], Some(true)).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::NotAMember);
    assert_eq!(of_alice().await, 0);
}

/// What a version that keeps no statuses leaves of someone it removed, or
/// of a conversation it deleted, counts for nobody and goes.
#[tokio::test]
async fn what_is_left_of_former_members_and_conversations_goes() {
    let (server, owner, mut at_owner) = founded().await;
    let (alice, mut at_alice) = member(&server, &owner, &mut at_owner).await;
    let left = Person::new();
    hide(&mut at_alice, true).await;
    store(&server, 0, &left).await;
    store(&server, 77, &alice).await;
    let server = server.restart_with(|_| {}).await;
    let kept = [(0, alice.id().to_vec(), true, None)];
    assert_eq!(rows(&server).await, kept);

    // Nor where they are back before that.
    let code = b"back".to_vec();
    let (mut at_owner, _) = Client::login(&server, &owner).await;
    let entry = at_owner.entry(&owner.identity, invite(&code)).await;
    at_owner.submit(entry).await.unwrap();
    store(&server, 0, &left).await;
    let (mut at_left, _) = Client::login(&server, &left).await;
    let entry = at_left.entry(&left.identity, join(&left, &code)).await;
    at_left.submit(entry).await.unwrap();
    assert_eq!(rows(&server).await, kept);
    assert!(online(&mut at_owner).await.contains(&left.id().to_vec()));

    // Nor where they were removed and are back, all of it before this ran.
    hide(&mut at_left, true).await;
    sqlx::query("UPDATE member_statuses SET joined = joined - 1 WHERE member = $1")
        .bind(left.id().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    let server = server.restart_with(|_| {}).await;
    assert_eq!(rows(&server).await, kept);
}

/// Two communities' operators who lay their databases side by side find
/// nothing in these rows that is equal, but the size.
#[tokio::test]
async fn nothing_kept_of_a_status_ties_its_member_to_another_community() {
    let mut kept = Vec::new();
    for _ in 0..2 {
        let (server, owner, mut at_owner) = founded().await;
        let (_, mut at_alice) = member(&server, &owner, &mut at_owner).await;
        let mut tag = Vec::new();
        for byte in 1..4 {
            let set = set(&mut at_alice, Some(sealed(byte)), &tag, Some(false)).await;
            tag = set.unwrap().tag;
        }
        kept.push(tag);
        // No time and no count, whatever is added later.
        let columns: Vec<String> = sqlx::query_scalar(
            "SELECT column_name::text FROM information_schema.columns
             WHERE table_name = 'member_statuses' ORDER BY ordinal_position",
        )
        .fetch_all(&server.pool)
        .await
        .unwrap();
        assert_eq!(
            columns,
            ["space", "member", "joined", "hidden", "sealed", "tag"]
        );
    }
    assert_ne!(kept[0], kept[1]);
}

/// The key a person changes to is hidden where the old one was, and says
/// nothing yet: what was said is a removed device's.
#[tokio::test]
async fn a_member_who_changes_their_key_stays_hidden() {
    let (server, owner, mut at_owner) = founded().await;
    let (alice, mut at_alice) = member(&server, &owner, &mut at_owner).await;
    set(&mut at_alice, Some(sealed(1)), &[], Some(true))
        .await
        .unwrap();
    let new = Person {
        recovery: RecoveryKey::parse(&alice.recovery.to_display()).unwrap(),
        ..Person::new()
    };
    let (from, to) = (alice.id(), new.id());
    let statement = moose_core::identity::sign_rotation(&alice.recovery, from, to, now());
    let rotation = Change::RotateIdentity(pb::RotateIdentity {
        statement: Some(statement),
        new_document: Some(new.document(1, vec![])),
    });
    let (mut at_new, _) = Client::login(&server, &new).await;
    let entry = at_new.entry(&new.identity, rotation).await;
    at_new.submit(entry).await.unwrap();
    assert_eq!(told_of(&mut at_owner, &new, SOON).await, []);
    assert!(!online(&mut at_owner).await.contains(&new.id().to_vec()));
    let stored = rows(&server).await;
    assert_eq!(stored, [(0, new.id().to_vec(), true, None)]);
}

// -- Other servers ---------------------------------------------------------

/// A conversation between Alice, at home on A, and Bob, at home on B.
struct Chat {
    space: u64,
    root: Vec<u8>,
    alice: Person,
    bob: Person,
    at_a_alice: Client,
    at_a_bob: Client,
}

async fn chat(a: &TestServer) -> Chat {
    let kept = kept::conversation(a, pb::SpaceKind::Group).await;
    let document = kept.bob.document_at("bob@b.example", 1);
    let (mut at_a_bob, _) = Client::login_with(a, &kept.bob, document).await;
    at_a_bob.open_space(kept.space).await.unwrap();
    Chat {
        space: kept.space,
        root: kept.root,
        alice: kept.alice,
        bob: kept.bob,
        at_a_alice: kept.at_a_alice,
        at_a_bob,
    }
}

/// Moves `chat` from A to `b`, where Bob is signed in: its id there.
async fn moved(chat: &mut Chat, b: &TestServer, at_b_bob: &mut Client) -> u64 {
    let started = Instant::now();
    let to = loop {
        at_b_bob.space = 0;
        let ask = Request::MoveSpace(pb::MoveSpace {
            from: A.into(),
            space: chat.space,
            root_hash: chat.root.clone(),
            grant: None,
        });
        let Reply::MoveState(state) = at_b_bob.request(ask).await.unwrap() else {
            panic!("not how far the copy got");
        };
        if state.state == pb::move_state::State::Ready as i32 {
            break state.space;
        }
        assert!(started.elapsed() < Duration::from_secs(30), "{state:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let base_sequence = chat.at_a_bob.head().await.sequence;
    let entry = chat
        .at_a_bob
        .entry(
            &chat.bob.identity,
            Change::HubMove(pb::HubMove {
                space: to,
                to_domain: B.into(),
                reason: pb::MoveReason::Manual as i32,
                base_sequence,
                reachability: vec![],
            }),
        )
        .await;
    chat.at_a_bob.submit(entry).await.unwrap();
    until("the move's landing", || async {
        sqlx::query_scalar::<_, bool>("SELECT landed FROM spaces WHERE id = $1")
            .bind(to as i64)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    until("its being served", || async {
        b.app.spaces.loaded(to).await.is_some()
    })
    .await;
    to
}

#[tokio::test]
async fn a_conversation_moves_with_its_statuses_and_who_appears_offline() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = chat(a).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    set(&mut chat.at_a_alice, Some(sealed(1)), &[], Some(true))
        .await
        .unwrap();
    let to = moved(&mut chat, b, &mut at_b_bob).await;
    at_b_bob.open_space(to).await.unwrap();
    let id = chat.alice.id().to_vec();
    assert_eq!(all_of(&mut at_b_bob).await, [(id.clone(), sealed(1))]);
    // An app of hers that knows nothing of it.
    let (mut at_b_alice, challenge) = Client::open(b).await;
    let document = chat.alice.document_at("alice@a.example", 1);
    at_b_alice
        .sign_in_saying(&chat.alice, document, challenge, pb::Hidden::NotKnown)
        .await
        .unwrap();
    assert!(at_b_alice.open_space(to).await.unwrap().hidden);
    let told = told_of(&mut at_b_bob, &chat.alice, SOON).await;
    assert_eq!(told, []);
    assert!(!online(&mut at_b_bob).await.contains(&id));
}

/// Stores that `person` appears offline in `space`, as its server would.
async fn store(server: &TestServer, space: i64, person: &Person) {
    sqlx::query(
        "INSERT INTO member_statuses (space, member, joined, hidden) VALUES ($1, $2, 0, true)",
    )
    .bind(space)
    .bind(person.id().to_vec())
    .execute(&server.pool)
    .await
    .unwrap();
}

/// A and B, B reaching A through one that answers for A when it is asked
/// for statuses: `answers` says what, by how often it was asked before, and
/// `None` leaves it to A. How often it was asked so far.
async fn answering_for_a(
    answers: impl Fn(usize) -> Option<(u16, Vec<u8>)> + Clone + Send + Sync + 'static,
) -> (Vec<TestServer>, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let front = format!("http://{}", listener.local_addr().unwrap());
    let all = servers_each(&[A, B], |i, _, c| {
        if i == 1 {
            let a = Host::parse(A).unwrap();
            c.peer_origins.insert(a, front.parse().unwrap());
        }
    })
    .await;
    let (behind, noted) = (all[0].addr, asked.clone());
    let before = axum::Router::new().fallback(move |request: axum::extract::Request| {
        let (noted, answers) = (noted.clone(), answers.clone());
        async move {
            let (parts, _) = request.into_parts();
            let path = parts.uri.path_and_query().unwrap().as_str();
            if path.contains("/statuses")
                && let Some((status, body)) = answers(noted.fetch_add(1, Ordering::SeqCst))
            {
                let status = axum::http::StatusCode::from_u16(status).unwrap();
                return (status, axum::http::HeaderMap::new(), body.into());
            }
            let mut headers = parts.headers;
            headers.remove(axum::http::header::HOST);
            let answer = reqwest::Client::new()
                .request(parts.method, format!("http://{behind}{path}"))
                .headers(headers)
                .send()
                .await
                .unwrap();
            let (status, mut headers) = (answer.status(), answer.headers().clone());
            headers.remove(axum::http::header::TRANSFER_ENCODING);
            (status, headers, answer.bytes().await.unwrap())
        }
    });
    tokio::spawn(async move { axum::serve(listener, before).await.unwrap() });
    (all, asked)
}

fn refused(code: &str) -> Vec<u8> {
    let body = serde_json::json!({ "code": code, "message": "", "reference": "" });
    body.to_string().into()
}

/// A server of a version that keeps no statuses has no such path.
#[tokio::test]
async fn a_conversation_moves_here_from_a_server_that_keeps_no_statuses() {
    let (all, asked) = answering_for_a(|_| Some((404, refused("NOT_FOUND")))).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = chat(a).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let to = moved(&mut chat, b, &mut at_b_bob).await;
    assert!(asked.load(Ordering::SeqCst) > 0);
    assert!(at_b_bob.open_space(to).await.unwrap().member);
    assert_eq!(all_of(&mut at_b_bob).await, []);
}

/// A hub that fails when asked for statuses is asked again: the
/// conversation doesn't open without who appears offline.
#[tokio::test]
async fn a_conversation_waits_for_its_statuses_when_its_old_server_fails() {
    // For longer than a move takes otherwise.
    let first = Arc::new(std::sync::OnceLock::new());
    let failing = move |_| {
        let since = first.get_or_init(std::time::Instant::now).elapsed();
        (since < Duration::from_secs(4)).then(|| (500, refused("INTERNAL")))
    };
    let (all, asked) = answering_for_a(failing).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = chat(a).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    set(&mut chat.at_a_alice, Some(sealed(1)), &[], Some(true))
        .await
        .unwrap();
    let to = moved(&mut chat, b, &mut at_b_bob).await;
    assert!(asked.load(Ordering::SeqCst) > 1);
    let row = (to as i64, chat.alice.id().to_vec(), true, Some(sealed(1)));
    assert!(rows(b).await.contains(&row));
}

/// Nor does a copy count what its hub refused to say as taken in: also a
/// conversation set aside there for now.
#[tokio::test]
async fn a_copy_asks_again_for_statuses_its_hub_failed_to_give() {
    let fails = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let failing = fails.clone();
    let failing = move |_| {
        let fails = failing.load(Ordering::SeqCst);
        fails.then(|| (503, refused("SPACE_SET_ASIDE")))
    };
    let (all, asked) = answering_for_a(failing).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = chat(a).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let copy = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    fails.store(true, Ordering::SeqCst);
    let before = asked.load(Ordering::SeqCst);
    set(&mut chat.at_a_alice, Some(sealed(1)), &[], Some(true))
        .await
        .unwrap();
    until("the copy's asking", || async {
        asked.load(Ordering::SeqCst) > before
    })
    .await;
    fails.store(false, Ordering::SeqCst);
    let row = (copy as i64, chat.alice.id().to_vec(), true, Some(sealed(1)));
    until("the copy's taking it", || async {
        rows(b).await.contains(&row)
    })
    .await;
}

/// A page with more rows than one has is no answer: the copy keeps what it
/// held.
#[tokio::test]
async fn a_copy_takes_no_more_statuses_at_once_than_a_hub_gives() {
    let page = |_| {
        let page = pb::PeerStatuses {
            statuses: vec![Default::default(); 501],
            more: false,
        };
        Some((200, page.encode_to_vec()))
    };
    let (all, asked) = answering_for_a(page).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = chat(a).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let copy = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    let row = (copy as i64, chat.alice.id().to_vec(), true, None);
    store(b, row.0, &chat.alice).await;
    let before = asked.load(Ordering::SeqCst);
    // Without news at its hub, a copy that was followed before the row above
    // was there has nothing to ask for.
    set(&mut chat.at_a_alice, Some(sealed(1)), &[], None)
        .await
        .unwrap();
    until("the copy's asking", || async {
        asked.load(Ordering::SeqCst) > before
    })
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(rows(b).await, [row]);
}

/// A copy has them as its hub does, and shows nobody online: that is its
/// hub's to tell.
#[tokio::test]
async fn a_copy_takes_its_hubs_statuses() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = chat(a).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let copy = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    set(&mut chat.at_a_alice, Some(sealed(1)), &[], Some(true))
        .await
        .unwrap();
    let row = (copy as i64, chat.alice.id().to_vec(), true, Some(sealed(1)));
    until("the copy's taking it", || async {
        rows(b).await.contains(&row)
    })
    .await;
    at_b_bob.open_space(copy).await.unwrap();
    let expected = [(chat.alice.id().to_vec(), sealed(1))];
    assert_eq!(all_of(&mut at_b_bob).await, expected);
    assert_eq!(online(&mut at_b_bob).await, Vec::<Vec<u8>>::new());
    // Set at the hub alone.
    let refused = set(&mut at_b_bob, Some(sealed(2)), &[], None).await;
    assert!(refused.is_err());

    // A server the log doesn't name is given none.
    let c = &servers_each(&["c.example"], |_, _, c| {
        c.peer_origins = b.app.config.peer_origins.clone();
    })
    .await[0];
    let path = format!("/v1/peer/spaces/{}/statuses", chat.space);
    let pulled = moose_server::peer::pull::<pb::PeerStatuses>(
        &c.app,
        &Host::parse(A).unwrap(),
        &path,
        Duration::from_secs(5),
        1 << 20,
    )
    .await;
    assert!(pulled.is_err());
}

/// A copy follows someone who left, came back and hides again as before,
/// though nothing else of what is kept of them differs: it tells their
/// memberships apart too.
#[tokio::test]
async fn a_copy_takes_the_status_of_a_later_membership() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = chat(a).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let dave = Person::new();
    let hides = async |chat: &mut Chat, code: &[u8]| {
        let entry = chat
            .at_a_alice
            .entry(&chat.alice.identity, invite_for(code, &dave));
        let entry = entry.await;
        chat.at_a_alice.submit(entry).await.unwrap();
        let (mut at_dave, _) = Client::login(a, &dave).await;
        at_dave.open_space(chat.space).await.unwrap();
        let entry = at_dave.entry(&dave.identity, join(&dave, code)).await;
        at_dave.submit(entry).await.unwrap();
        hide(&mut at_dave, true).await;
        at_dave
    };
    async fn joined(server: &TestServer, dave: &Person) -> Option<i64> {
        sqlx::query_scalar("SELECT joined FROM member_statuses WHERE member = $1 AND hidden")
            .bind(dave.id().to_vec())
            .fetch_optional(&server.pool)
            .await
            .unwrap()
    }
    let mut at_dave = hides(&mut chat, b"dave").await;
    until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    until("the copy's taking it", || async {
        joined(b, &dave).await.is_some()
    })
    .await;
    let first = joined(a, &dave).await;
    assert_eq!(joined(b, &dave).await, first);
    let leave = at_dave.entry(&dave.identity, Change::Leave(pb::Leave {}));
    let leave = leave.await;
    at_dave.submit(leave).await.unwrap();
    hides(&mut chat, b"dave again").await;
    let second = joined(a, &dave).await;
    assert!(second > first);
    // It asks for them again at most every 30 seconds.
    tokio::time::sleep(Duration::from_secs(20)).await;
    until("the copy's taking the later one", || async {
        joined(b, &dave).await == second
    })
    .await;
}

// -- The account's own devices ----------------------------------------------

/// Whether any device is in use is told to the account's devices, and to
/// nobody else; one that never says counts as in use while connected.
#[tokio::test]
async fn an_accounts_devices_hear_whether_any_of_them_is_in_use() {
    let (server, owner, mut at_owner) = founded().await;
    let (alice, joined) = member(&server, &owner, &mut at_owner).await;
    drop(joined);
    make_home_account(&server, &alice, "alice").await;
    let idle = async |client: &mut Client, idle: bool| {
        let said = client.request(Request::SetIdle(pb::SetIdle { idle })).await;
        assert!(matches!(said, Ok(Reply::Ok(_))), "{said:?}");
    };
    async fn activity(client: &mut Client) -> bool {
        client
            .event_where(|e| match e {
                Event::AccountActivity(a) => Some(a.active),
                _ => None,
            })
            .await
    }
    let (mut laptop, _) = Client::login(&server, &alice).await;
    let (mut phone, _) = Client::login(&server, &alice).await;
    idle(&mut laptop, false).await;
    assert!(activity(&mut laptop).await);
    idle(&mut phone, true).await;
    while !activity(&mut phone).await {}
    laptop.events.clear();
    idle(&mut laptop, true).await;
    while activity(&mut phone).await {}
    // One from before 0.10 says nothing.
    let (_older, _) = Client::login_saying(&server, &alice, pb::Hidden::NotKnown).await;
    while !activity(&mut phone).await {}

    // Neither a member nor someone at home elsewhere hears of it.
    idle(&mut at_owner, true).await;
    at_owner.head().await;
    let heard = at_owner.events.iter();
    let heard = heard.filter(|e| matches!(e.event, Some(Event::AccountActivity(_))));
    assert_eq!(heard.count(), 0);
}
