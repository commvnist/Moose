//! One server for a database: the lock `moosed` takes as it starts to serve, and
//! the key that the database was made with.

mod common;

use std::time::Duration;

use common::*;
use moose_server::db::{Only, SERVING};
use sqlx::{Connection, PgConnection};

const SOON: Duration = Duration::from_millis(50);

#[tokio::test]
async fn a_second_server_on_a_database_is_refused_until_the_first_has_stopped() {
    let url = empty_database().await;
    let first = Only::take(&url, SOON).await.unwrap();
    let refused = Only::take(&url, SOON).await.err().unwrap().to_string();
    assert!(
        refused.starts_with("another moosed serves this database"),
        "{refused}"
    );
    // One that starts while the other stops waits for it.
    let stops = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        drop(first);
    };
    let (next, ()) = tokio::join!(Only::take(&url, Duration::from_secs(30)), stops);
    next.unwrap();
}

#[tokio::test]
async fn a_lost_connection_takes_the_lock_again_or_ends_the_server() {
    let url = empty_database().await;
    let only = Only::take(&url, SOON).await.unwrap();
    let held = tokio::spawn(only.lost(Duration::from_millis(500)));
    let mut other = PgConnection::connect(&url).await.unwrap();
    let holder = "SELECT pid FROM pg_locks WHERE locktype = 'advisory' AND granted
         AND database = (SELECT oid FROM pg_database WHERE datname = current_database())";
    let end = "SELECT pg_terminate_backend($1)";
    let first: i32 = sqlx::query_scalar(holder)
        .fetch_one(&mut other)
        .await
        .unwrap();
    sqlx::query(end)
        .bind(first)
        .execute(&mut other)
        .await
        .unwrap();
    let again = async {
        loop {
            let pid: Option<i32> = sqlx::query_scalar(holder)
                .fetch_optional(&mut other)
                .await
                .unwrap();
            match pid {
                Some(pid) if pid != first => break pid,
                _ => tokio::time::sleep(SOON).await,
            }
        }
    };
    let second = tokio::time::timeout(Duration::from_secs(20), again)
        .await
        .expect("the lock is taken again");
    assert!(!held.is_finished());

    // Another gets it before the server does.
    sqlx::query(end)
        .bind(second)
        .execute(&mut other)
        .await
        .unwrap();
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(SERVING)
        .execute(&mut other)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(20), held)
        .await
        .expect("the server notices that another serves")
        .unwrap();
}

#[tokio::test]
async fn a_database_is_served_only_with_the_key_it_was_made_with() {
    let server = TestServer::start().await;
    let (pool, config) = (server.pool.clone(), server.app.config.clone());
    drop(server.restart().await);
    let other = moose_server::config::Config {
        marks_key: moose_server::marks::MarksKey::parse(&"cd".repeat(32)).unwrap(),
        ..config
    };
    let refused = moose_server::start_with_pool(other, pool)
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(
        refused.starts_with("MOOSE_MARKS_KEY isn't the key"),
        "{refused}"
    );
}
