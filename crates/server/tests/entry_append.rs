//! What submitters, observers, and PostgreSQL see when an append loses its commit response.

mod common;

use std::time::Duration;

use common::unanswered::{Lost, Unanswered, founded_on, told};
use common::*;

struct Append {
    database: PgPool,
    unanswered: Unanswered,
    server: TestServer,
    owner: Person,
    submitter: Client,
    observer: Client,
    member: PublicKey,
    removal: Signed,
    sequence: u64,
}

impl Append {
    async fn ready(lost: Lost) -> Self {
        let database = fresh_database().await;
        let unanswered = Unanswered::before_append(&database, lost).await;
        let (server, owner, mut submitter) = founded_on(unanswered.pool.clone()).await;
        let person = Person::new();
        let member = person.id();
        let invitation = member.to_vec();
        let entry = submitter.entry(&owner.identity, invite(&invitation)).await;
        submitter.submit(entry).await.unwrap();
        let (mut joining, _) = Client::login(&server, &person).await;
        let entry = joining
            .entry(&person.identity, join(&person, &invitation))
            .await;
        joining.submit(entry).await.unwrap();
        joining
            .request(Request::SetStatus(pb::SetStatus {
                hidden: Some(true),
                ..Default::default()
            }))
            .await
            .unwrap();
        let (observer, _) = Client::login(&server, &owner).await;
        let sequence = submitter.head().await.sequence + 1;
        let removal = submitter
            .entry(
                &owner.identity,
                Change::Kick(pb::Kick {
                    member: member.to_vec(),
                    ..Default::default()
                }),
            )
            .await;
        Self {
            database,
            unanswered,
            server,
            owner,
            submitter,
            observer,
            member,
            removal,
            sequence,
        }
    }
}

async fn stored(database: &PgPool, sequence: u64, member: PublicKey) -> (Option<Vec<u8>>, bool) {
    sqlx::query_as(
        "SELECT (SELECT hash FROM governance_log WHERE space = 0 AND sequence = $1),
                EXISTS (SELECT 1 FROM member_statuses WHERE space = 0 AND member = $2)",
    )
    .bind(sequence as i64)
    .bind(member.to_vec())
    .fetch_one(database)
    .await
    .unwrap()
}

fn appended(event: pb::event::Event) -> Option<Signed> {
    match event {
        pb::event::Event::EntryAppended(entry) => Some(entry),
        _ => None,
    }
}

async fn no_append(observer: &mut Client) {
    assert!(
        tokio::time::timeout(Duration::from_millis(200), observer.event_where(appended))
            .await
            .is_err(),
        "an entry was published without a new durable append"
    );
}

#[tokio::test]
async fn append_reconciles_lost_commit_acknowledgement() {
    let Append {
        database,
        unanswered,
        server: _server,
        owner,
        mut submitter,
        mut observer,
        member,
        removal,
        sequence,
    } = Append::ready(Lost::HeldCommit).await;
    assert_eq!(stored(&database, sequence, member).await, (None, true));
    unanswered.lose_next();
    let send = tokio::time::timeout(Duration::from_secs(10), submitter.submit(removal.clone()));
    let while_unresolved = async {
        unanswered.intercepted().await;
        assert_eq!(stored(&database, sequence, member).await, (None, true));
        no_append(&mut observer).await;
    };
    let (reply, ()) = tokio::join!(send, while_unresolved);
    let error = reply
        .expect("the server answers while the commit is held")
        .unwrap_err();
    assert_eq!(code(&error), ErrorCode::Internal);
    unanswered.release();

    assert_eq!(
        told(&mut observer, appended, "the committed removal").await,
        removal
    );
    let accepted = submitter.submit(removal.clone()).await.unwrap();
    assert_eq!(accepted.sequence, sequence);
    assert_eq!(accepted.hash, entry_hash(&removal).to_vec());
    assert_eq!(
        stored(&database, sequence, member).await,
        (Some(accepted.hash), false)
    );
    let following = submitter.entry(&owner.identity, invite(b"following")).await;
    submitter.submit(following.clone()).await.unwrap();
    assert_eq!(
        told(&mut observer, appended, "the next entry").await,
        following
    );
    no_append(&mut observer).await;
}

#[tokio::test]
async fn append_commit_rollback_leaves_no_visible_effects() {
    let Append {
        database,
        unanswered,
        server: _server,
        mut submitter,
        mut observer,
        member,
        removal,
        sequence,
        ..
    } = Append::ready(Lost::HeldRollback).await;
    unanswered.lose_next();
    let while_rolling_back = async {
        unanswered.intercepted().await;
        assert_eq!(stored(&database, sequence, member).await, (None, true));
        no_append(&mut observer).await;
        unanswered.release();
    };
    let (reply, ()) = tokio::join!(submitter.submit(removal.clone()), while_rolling_back);
    assert_eq!(code(&reply.unwrap_err()), ErrorCode::Internal);
    assert_eq!(observer.head().await.sequence, sequence - 1);
    assert_eq!(stored(&database, sequence, member).await, (None, true));
    no_append(&mut observer).await;

    let accepted = submitter.submit(removal.clone()).await.unwrap();
    assert_eq!(accepted.sequence, sequence);
    assert_eq!(
        told(&mut observer, appended, "the retried removal").await,
        removal
    );
    assert_eq!(
        stored(&database, sequence, member).await,
        (Some(accepted.hash), false)
    );
    no_append(&mut observer).await;
}

#[tokio::test]
async fn append_reports_conflict_after_reconciling_a_competing_hash() {
    let Append {
        database,
        unanswered,
        server: _server,
        owner,
        mut submitter,
        mut observer,
        member,
        removal,
        sequence,
    } = Append::ready(Lost::HeldRollback).await;
    let rival = TestServer::start_on(database.clone()).await;
    let (mut competing, _) = Client::login(&rival, &owner).await;
    let winning = competing.entry(&owner.identity, invite(b"competing")).await;
    unanswered.lose_next();
    let while_rolling_back = async {
        unanswered.intercepted().await;
        let accepted = competing.submit(winning.clone()).await.unwrap();
        assert_eq!(accepted.sequence, sequence);
        unanswered.release();
    };
    let (reply, ()) = tokio::join!(submitter.submit(removal), while_rolling_back);
    assert_eq!(code(&reply.unwrap_err()), ErrorCode::StaleHead);
    assert_eq!(
        told(&mut observer, appended, "the competing entry").await,
        winning
    );
    assert_eq!(observer.head().await.hash, entry_hash(&winning).to_vec());
    assert_eq!(
        stored(&database, sequence, member).await,
        (Some(entry_hash(&winning).to_vec()), true)
    );
    no_append(&mut observer).await;
}

#[tokio::test]
async fn append_whose_answer_was_lost_is_accepted() {
    let Append {
        database,
        unanswered,
        server: _server,
        mut submitter,
        mut observer,
        member,
        removal,
        sequence,
        ..
    } = Append::ready(Lost::Answer(Duration::ZERO)).await;
    unanswered.lose_next();
    let accepted = submitter.submit(removal.clone()).await.unwrap();
    assert_eq!(accepted.sequence, sequence);
    assert_eq!(
        stored(&database, sequence, member).await,
        (Some(accepted.hash), false)
    );
    assert_eq!(told(&mut observer, appended, "the removal").await, removal);
    no_append(&mut observer).await;
}

#[tokio::test]
async fn append_reads_the_log_again_after_a_commit_it_never_heard_of() {
    let Append {
        database,
        unanswered,
        server: _server,
        owner,
        mut submitter,
        member,
        removal,
        sequence,
        ..
    } = Append::ready(Lost::HeldCommit).await;
    unanswered.lose_next();
    let (reply, ()) = tokio::join!(submitter.submit(removal.clone()), unanswered.intercepted());
    assert_eq!(code(&reply.unwrap_err()), ErrorCode::Internal);
    unanswered.release();
    while stored(&database, sequence, member).await.0.is_none() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // At once, so before the server looks again for what became of the commit:
    // an entry that builds on the one it holds no answer about.
    let following = sign_entry(
        &owner.identity,
        sequence + 1,
        Some(entry_hash(&removal)),
        now(),
        invite(b"following"),
    );
    let accepted = submitter.submit(following).await.unwrap();
    assert_eq!(accepted.sequence, sequence + 1);
}
