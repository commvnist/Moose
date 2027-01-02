//! A server that its owner moves to another address: what it says once it is
//! closed, what the one at the new address answers, and its name in a database
//! that moved.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use common::*;
use moose_core::community::{address, entry_hash};
use sqlx::ConnectOptions as _;

const NEW: &str = "chat.new.example";

fn to(address: &str, server: &TestServer) -> Change {
    Change::NewAddress(pb::NewAddress {
        address: address.into(),
        server_key: match address.is_empty() {
            true => vec![],
            false => server.app.server.public().to_vec(),
        },
    })
}

async fn where_to(server: &TestServer) -> Option<pb::Moved> {
    moose_server::moved::where_to_in(&server.app.config, server.pool.clone())
        .await
        .unwrap()
}

async fn named(server: &TestServer, owner: &Person, client: &mut Client, address: &str) {
    let entry = client.approved(owner, to(address, server)).await;
    client.submit(entry).await.unwrap();
}

#[tokio::test]
async fn closed_server_says_only_where() {
    let (server, owner, mut client) = founded().await;
    assert_eq!(where_to(&server).await, None);
    // Without the second signature it is no word of the owner's.
    let plain = client.entry(owner.signer(), to(NEW, &server)).await;
    client.submit(plain).await.unwrap_err();
    assert_eq!(where_to(&server).await, None);

    named(&server, &owner, &mut client, NEW).await;
    let moved = where_to(&server).await.unwrap();
    let known = Community::replay(&client.entries().await.unwrap()).unwrap();
    assert_eq!(known.moved_to(&moved).unwrap().address, NEW);

    let page = media_dir();
    std::fs::create_dir_all(&page).unwrap();
    std::fs::write(page.join("index.html"), "the page").unwrap();
    let said = moved.encode_to_vec();
    let routes = moose_server::moved::closed(said.clone(), &page, false);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let closed = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let http = reqwest::Client::new();
    for path in [
        "/v1/moved",
        "/v1/server",
        "/v1/auth/login/begin",
        "/.well-known/moose/server",
    ] {
        for request in [
            http.get(format!("{base}{path}")),
            http.post(format!("{base}{path}")).body("x"),
        ] {
            let answer = request.send().await.unwrap();
            // Nothing an app could take for a word about the account.
            let code = if path == "/v1/moved" { 200 } else { 503 };
            assert_eq!(answer.status().as_u16(), code, "{path}");
            assert_eq!(answer.headers()["cache-control"], "no-store");
            assert_eq!(answer.bytes().await.unwrap(), said, "{path}");
        }
    }
    let page = http.get(format!("{base}/")).send().await.unwrap();
    assert_eq!(page.text().await.unwrap(), "the page");
    let well = http.get(format!("{base}/healthz")).send().await.unwrap();
    assert!(well.status().is_success());
    closed.abort();

    // Taken back, and as the new one says it of itself.
    named(&server, &owner, &mut client, "").await;
    assert_eq!(where_to(&server).await, None);
    named(&server, &owner, &mut client, DOMAIN).await;
    assert_eq!(where_to(&server).await, None);
}

#[tokio::test]
async fn a_server_says_which_entries_it_holds() {
    let (server, owner, mut client) = founded().await;
    named(&server, &owner, &mut client, DOMAIN).await;
    let moved = {
        let entries = client.entries().await.unwrap();
        pb::Moved {
            entry: entries.last().cloned(),
            ..pb::Moved::default()
        }
    };
    let root = {
        let entries = client.entries().await.unwrap();
        entry_hash(&entries[0]).to_vec()
    };
    let head = client.head().await;
    let http = reqwest::Client::new();
    let ask = async |body: Vec<u8>| {
        let url = format!("http://{}/v1/holds", server.addr);
        http.post(url).body(body).send().await.unwrap()
    };
    let right = pb::HoldsAsked {
        nonce: vec![7; 32],
        root_hash: root,
        sequence: head.sequence,
        hash: head.hash.clone(),
    };
    let there = async |asked: &pb::HoldsAsked| {
        let answer = ask(asked.encode_to_vec()).await;
        assert_eq!(answer.headers()["access-control-allow-origin"], "*");
        let signed = Signed::decode(answer.bytes().await.unwrap()).unwrap();
        address::is_there(&moved, asked, &signed)
    };
    assert!(there(&right).await);
    for wrong in [
        pb::HoldsAsked {
            hash: vec![1; 32],
            ..right.clone()
        },
        pb::HoldsAsked {
            sequence: head.sequence + 1,
            ..right.clone()
        },
        pb::HoldsAsked {
            sequence: u64::MAX,
            ..right.clone()
        },
        pb::HoldsAsked {
            root_hash: vec![1; 32],
            ..right.clone()
        },
    ] {
        assert!(!there(&wrong).await, "{wrong:?}");
    }
    let short = pb::HoldsAsked {
        nonce: vec![7; 3],
        ..right
    };
    assert_eq!(ask(short.encode_to_vec()).await.status().as_u16(), 400);
    let long = ask(vec![0; moose_server::moved::MOST_ASKED + 1]).await;
    assert!(long.status().is_client_error());
}

/// Restored under another name, it goes by that and by no other.
#[tokio::test]
async fn a_database_that_moved_goes_by_its_new_name() {
    let (server, _owner, _client) = founded().await;
    let host = |name: &str| moose_core::address::Host::parse(name).unwrap();
    let pool = server.pool.clone();
    moose_server::db::keep_domain(&pool, &host(DOMAIN))
        .await
        .unwrap();
    server.stop().await;
    let options = pool.connect_options();
    let name = options.get_database().unwrap();
    moose_server::db::restored::ready(&empty_database().await, name, Some(1), Some(&host(NEW)))
        .await
        .unwrap();
    moose_server::db::keep_domain(&pool, &host(NEW))
        .await
        .unwrap();
    let refused = moose_server::db::keep_domain(&pool, &host(DOMAIN)).await;
    assert!(refused.is_err());
}
