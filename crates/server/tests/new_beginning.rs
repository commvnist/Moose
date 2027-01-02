//! A server whose log went on from an older state: what members hand in of
//! what it lost, and whom it takes a new beginning from.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use common::*;
use moose_core::community::{beginning, entry_hash};

/// `count` entries by `author` that follow `after`, in a log the server never
/// had.
fn another(author: &Person, after: &pb::Head, count: u64) -> Vec<Signed> {
    let mut previous: [u8; 32] = after.hash.clone().try_into().unwrap();
    let made = (1..=count).map(|n| {
        let change = invite(&n.to_be_bytes());
        let entry = sign_entry(
            author.signer(),
            after.sequence + n,
            Some(previous),
            now(),
            change,
        );
        previous = entry_hash(&entry);
        entry
    });
    made.collect()
}

async fn gives(client: &mut Client, entries: &[Signed]) -> Result<(), ErrorCode> {
    let entries = entries.to_vec();
    let answer = client.request(Request::GiveLost(pb::GiveLost { entries }));
    answer.await.map(drop).map_err(|e| code(&e))
}

async fn lost(client: &mut Client, skip: u32) -> Result<Vec<Signed>, ErrorCode> {
    match client.request(Request::GetLost(pb::GetLost { skip })).await {
        Ok(Reply::Entries(page)) => Ok(page.entries),
        Ok(other) => panic!("unexpected reply {other:?}"),
        Err(e) => Err(code(&e)),
    }
}

/// A server with its owner and Bob, a member, both signed in.
async fn with_bob() -> (TestServer, Person, Client, Person, Client) {
    let (server, owner, mut client) = founded().await;
    let bob = Person::new();
    let first = client.entry(owner.signer(), invite(b"bob")).await;
    client.submit(first).await.unwrap();
    let (mut his, ready) = Client::login_with(&server, &bob, bob.document(1, vec![])).await;
    assert!(!ready.unwrap().lost_given);
    let joins = his.entry(bob.signer(), join(&bob, b"bob")).await;
    his.submit(joins).await.unwrap();
    (server, owner, client, bob, his)
}

#[tokio::test]
async fn members_hand_in_what_the_server_lost_and_read_it() {
    let (server, owner, mut client, _bob, mut his) = with_bob().await;
    let head = client.head().await;
    let all = another(&owner, &head, 2_001);

    // It follows nothing that the server knows.
    assert_eq!(gives(&mut his, &all[1..3]).await, Err(ErrorCode::Malformed));
    assert_eq!(gives(&mut his, &all[..501]).await, Err(ErrorCode::TooLarge));
    assert_eq!(lost(&mut client, 0).await, Ok(vec![]));

    gives(&mut his, &all[..2]).await.unwrap();
    let told = |e| matches!(e, pb::event::Event::LostGiven(_)).then_some(());
    client.event_where(told).await;
    assert_eq!(lost(&mut client, 0).await.unwrap(), all[..2]);
    assert_eq!(lost(&mut client, 1).await.unwrap(), all[1..2]);
    let (_, ready) = Client::login(&server, &owner).await;
    assert!(ready.lost_given);
    // Once is enough, and what follows that is known from then on.
    gives(&mut his, &all[..2]).await.unwrap();
    gives(&mut his, &all[2..500]).await.unwrap();
    assert_eq!(lost(&mut client, 0).await.unwrap(), all[..500]);

    // What the log has isn't lost.
    let own = client.entries().await.unwrap();
    gives(&mut his, &own[1..]).await.unwrap();
    assert_eq!(lost(&mut client, 0).await.unwrap().len(), 500);

    // One member fills it with no more than this, and others still can.
    for part in all[500..2_000].chunks(500) {
        gives(&mut his, part).await.unwrap();
    }
    let more = gives(&mut his, &all[2_000..]).await;
    assert_eq!(more, Err(ErrorCode::TooLarge));
    gives(&mut client, &all[2_000..]).await.unwrap();

    // Nobody who isn't a member.
    let eve = Person::new();
    let (mut hers, ready) = Client::login_with(&server, &eve, eve.document(1, vec![])).await;
    ready.unwrap();
    assert_eq!(lost(&mut hers, 0).await, Err(ErrorCode::NotAMember));
    assert_eq!(
        gives(&mut hers, &all[..1]).await,
        Err(ErrorCode::NotAMember)
    );
}

#[tokio::test]
async fn the_server_takes_a_new_beginning_from_the_owner_alone_and_so_often() {
    let (server, owner, mut client, bob, mut his) = with_bob().await;
    let head = client.head().await;
    let known = another(&owner, &head, 1);
    let since = client.entry(owner.signer(), invite(b"since")).await;
    client.submit(since).await.unwrap();
    let says = || {
        let said = beginning::beginnings(head.sequence, &known).remove(0);
        Change::NewBeginning(said)
    };
    let his_word = his.entry(bob.signer(), says()).await;
    let refused = his.submit(his_word).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    // Signed by the owner, and handed in once more after it was taken: it
    // changes nothing.
    let word = client.entry(owner.signer(), says()).await;
    client.submit(word.clone()).await.unwrap();
    let head = client.head().await;
    client.submit(word.clone()).await.unwrap();
    his.submit(word).await.unwrap_err();
    assert_eq!(client.head().await.hash, head.hash);
    for n in 1..beginning::IN_A_DAY {
        // One connection takes only so many requests at once.
        if n % 10 == 0 {
            client = Client::login(&server, &owner).await.0;
        }
        let word = client.entry(owner.signer(), says()).await;
        client.submit(word).await.unwrap();
    }
    let word = client.entry(owner.signer(), says()).await;
    let refused = client.submit(word).await.unwrap_err();
    assert!(refused.message.contains("too often today"), "{refused:?}");
}
