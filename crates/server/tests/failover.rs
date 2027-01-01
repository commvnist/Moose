//! Failover: a conversation whose hub is cut off fails over to a member's
//! home that keeps a replica, and once the link is back the split settles
//! by the shared rule at every server holding a copy; three real servers
//! on real PostgreSQL (MOOSE_TEST_DATABASE_URL), the hub reached through
//! a link the test cuts. One needs a Valkey (MOOSE_TEST_VALKEY_URL).

mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use common::kept::*;
use common::*;
use moose_core::address::Host;
use moose_core::community::{
    FAILOVER_AFTER_SECONDS, entry_hash, open_entry, sign_reachability, sign_vouch,
};
use moose_server::doors::Give;
use moose_server::servers::Answer;
use tokio::sync::watch;

const A: &str = "a.example";
const B: &str = "b.example";
const C: &str = "c.example";
const D: &str = "d.example";

/// Servers a, b and c, b and c reaching a only through a link the test
/// cuts; each takes a failover once its replica's hub was out of reach
/// for a second.
async fn three() -> (Vec<TestServer>, watch::Sender<bool>) {
    three_linking(&[B, C]).await
}

/// As [`three`], with only the servers `linked` reaching a through the
/// link; the others reach it directly.
async fn three_linking(linked: &[&str]) -> (Vec<TestServer>, watch::Sender<bool>) {
    let links: Vec<(&str, &str)> = linked.iter().map(|from| (*from, A)).collect();
    servers_linking(&[A, B, C], &links).await
}

/// Alice's conversation on a with Bob (homed at b) and Carol (homed at
/// c), each home keeping a replica; Bob and Carol signed in at home.
struct Split {
    chat: Conversation,
    carol: Person,
    at_b_bob: Client,
    at_b: u64,
    at_c: u64,
}

async fn split_conversation(all: &[TestServer]) -> Split {
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let carol = Person::new();
    join_by_invite(
        a,
        &mut chat.at_a_alice,
        &chat.alice,
        &carol,
        "carol@c.example",
    )
    .await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let at_b = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    let mut at_c_carol = at_home(c, &carol, "carol@c.example").await;
    let at_c = until_kept(&mut at_c_carol, A, chat.space, &chat.root).await;
    // Both replicas hold the whole log before the link is cut.
    let head = chat.at_a_alice.head().await.sequence as i64;
    for (server, id) in [(b, at_b), (c, at_c)] {
        until("a replica to take the whole log", || async {
            log_head(server, id).await == head
        })
        .await;
    }
    Split {
        chat,
        carol,
        at_b_bob,
        at_b,
        at_c,
    }
}

/// A server that starts again takes its copies up at once.
async fn lease_over(pool: &PgPool) {
    sqlx::query("UPDATE spaces SET progress_at = NULL WHERE NOT landed")
        .execute(pool)
        .await
        .unwrap();
}

async fn log_head(server: &TestServer, space: u64) -> i64 {
    sqlx::query_scalar::<_, Option<i64>>(
        "SELECT max(sequence) FROM governance_log WHERE space = $1",
    )
    .bind(space as i64)
    .fetch_one(&server.pool)
    .await
    .unwrap()
    .unwrap_or(-1)
}

/// Waits until `server`'s follower found replica `space`'s hub out of
/// reach for longer than the failover setting asks.
async fn until_out_of_reach(server: &TestServer, space: u64) {
    until(
        "the replica's hub to be out of reach for a second",
        || async {
            sqlx::query_scalar::<_, bool>(
                "SELECT coalesce(hub_unreachable_since < now() - interval '1 second', false)
             FROM spaces WHERE id = $1",
            )
            .bind(space as i64)
            .fetch_one(&server.pool)
            .await
            .unwrap()
        },
    )
    .await;
}

/// `person`'s failover of the conversation `client` has open, on the log
/// its server holds, to `to`'s space `space`, carrying their report that
/// a.example was out of reach for 15 minutes.
async fn failover_entry(client: &mut Client, person: &Person, to: &str, space: u64) -> Signed {
    failover_entry_naming(client, person, to, space, A).await
}

/// As [`failover_entry`], the report naming `hub` as the hub out of reach.
async fn failover_entry_naming(
    client: &mut Client,
    person: &Person,
    to: &str,
    space: u64,
    hub: &str,
) -> Signed {
    let log = client.entries().await.unwrap();
    let state = Community::replay(&log).unwrap();
    let at = now();
    let report = sign_reachability(
        &person.identity,
        &state,
        &Host::parse(hub).unwrap(),
        at - FAILOVER_AFTER_SECONDS,
        at,
    );
    client
        .entry(
            &person.identity,
            Change::HubMove(pb::HubMove {
                space,
                to_domain: to.into(),
                reason: pb::MoveReason::Failover as i32,
                base_sequence: state.head_sequence,
                reachability: vec![report],
            }),
        )
        .await
}

fn kick(person: &Person) -> Change {
    Change::Kick(pb::Kick {
        member: person.id().to_vec(),
        ..Default::default()
    })
}

/// Sends `server`'s failover notices now rather than at their next try.
async fn tell_now(server: &TestServer) {
    sqlx::query("UPDATE failover_notices SET next_at = now()")
        .execute(&server.pool)
        .await
        .unwrap();
}

/// As if all `server` stored and has yet to tell were 8 days older.
async fn a_week_on(server: &TestServer) {
    for sql in [
        "UPDATE governance_log SET appended_at = appended_at - interval '8 days'",
        "UPDATE failover_notices SET created_at = created_at - interval '8 days'",
    ] {
        sqlx::query(sql).execute(&server.pool).await.unwrap();
    }
    // A round that began before still tells what it took: this one, to no
    // server's name, goes in the first that began since.
    sqlx::query("INSERT INTO failover_notices (space, domain) SELECT min(id), '-' FROM spaces")
        .execute(&server.pool)
        .await
        .unwrap();
    until("a round that began since", || async {
        let left = "SELECT count(*) FROM failover_notices WHERE domain = '-'";
        let left: i64 = sqlx::query_scalar(left)
            .fetch_one(&server.pool)
            .await
            .unwrap();
        left == 0
    })
    .await;
}

/// Looks for old hubs now, as each hour: whether `domain` was seen back, if
/// `server` still has a notice to it.
async fn looked(server: &TestServer, domain: &str) -> Option<bool> {
    moose_server::failover::look(&server.app).await.unwrap();
    sqlx::query_scalar("SELECT back_at IS NOT NULL FROM failover_notices WHERE domain = $1")
        .bind(domain)
        .fetch_optional(&server.pool)
        .await
        .unwrap()
}

/// What `server`'s owner is told of communities that may go on elsewhere.
async fn told_owner(server: &TestServer) -> Vec<(String, u64)> {
    let told = moose_server::failover::goes_on_at(&server.app).await;
    told.unwrap()
        .into_iter()
        .map(|g| (g.domain, g.space))
        .collect()
}

async fn superseded_by(server: &TestServer, space: u64) -> Option<String> {
    let side: Option<Vec<u8>> = sqlx::query_scalar("SELECT superseded FROM spaces WHERE id = $1")
        .bind(space as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    side.map(|s| pb::Superseded::decode(s.as_slice()).unwrap().domain)
}

/// Whether `server` holds the old hub's side of conversation `space`'s
/// split, as the old hub answered when it gave way.
async fn holds_lost_side(server: &TestServer, space: u64) -> bool {
    sqlx::query_scalar("SELECT lost_side IS NOT NULL FROM spaces WHERE id = $1")
        .bind(space as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

/// Tells `to` now of the failover that landed `space` at `server`, and
/// waits until `to` took it (the notice is gone) or refused it twice since
/// (two tries after this call, so not one under way before it): whether
/// the notice is still held, that is, refused.
async fn tell_until_answered(server: &TestServer, space: u64, to: &str) -> bool {
    sqlx::query(
        "UPDATE failover_notices SET tries = 0, next_at = now() WHERE space = $1 AND domain = $2",
    )
    .bind(space as i64)
    .bind(to)
    .execute(&server.pool)
    .await
    .unwrap();
    let tries = || async {
        sqlx::query_scalar::<_, i32>(
            "SELECT tries FROM failover_notices WHERE space = $1 AND domain = $2",
        )
        .bind(space as i64)
        .bind(to)
        .fetch_optional(&server.pool)
        .await
        .unwrap()
    };
    until("the notice to be taken or refused", || async {
        tries().await.is_none_or(|t| t >= 2)
    })
    .await;
    tries().await.is_some()
}

async fn followed_from(server: &TestServer, space: u64) -> Option<String> {
    sqlx::query_scalar("SELECT moved_from FROM spaces WHERE id = $1 AND replica")
        .bind(space as i64)
        .fetch_optional(&server.pool)
        .await
        .unwrap()
}

/// A failover that is stored is answered as taken, though the database
/// failed just after.
#[tokio::test]
async fn a_failover_taken_is_answered_so_though_the_database_failed_just_after() {
    let (all, cut) = three().await;
    let b = &all[1];
    let Split {
        chat,
        mut at_b_bob,
        at_b,
        ..
    } = split_conversation(&all).await;
    cut.send_replace(true);
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    fail_after_landing(b).await;
    let taken = at_b_bob.submit(moved).await;
    sqlx::query("ALTER TABLE away RENAME TO governance_log")
        .execute(&b.pool)
        .await
        .expect("the database failed once the failover was stored");
    taken.unwrap();
    let entry = at_b_bob.entry(&chat.bob.identity, invite(b"at b")).await;
    at_b_bob.submit(entry).await.unwrap();
}

/// Its call goes on there: the hub it moved to passes the devices' keys on.
#[tokio::test]
async fn a_call_in_a_conversation_that_failed_over_gets_its_keys_through_the_new_hub() {
    let (all, cut) =
        servers_linking_with(&[A, B, C], &[(B, A), (C, A)], |_, _, c| with_calls(c)).await;
    let (b, c) = (&all[1], &all[2]);
    let Split {
        chat,
        carol,
        mut at_b_bob,
        at_b,
        at_c,
    } = split_conversation(&all).await;
    let calls_in = chat.channel;
    cut.send_replace(true);
    until_out_of_reach(b, at_b).await;
    until_out_of_reach(c, at_c).await;
    at_b_bob.open_space(at_b).await.unwrap();
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved).await.unwrap();

    let document = carol.document_at("carol@c.example", 1);
    let (mut at_b_carol, _) = Client::login_with(b, &carol, document).await;
    assert!(at_b_carol.open_space(at_b).await.unwrap().member);
    let soon = Duration::from_secs(10);
    let to_carol: [(&Person, &[u8]); 1] = [(&carol, b"a key for carol")];
    let sent = tell_call_keys(&mut at_b_bob, calls_in, &to_carol).await;
    assert!(sent.unwrap().later.is_empty());
    let heard = hear_call_keys(&mut at_b_carol, soon).await.unwrap();
    assert_eq!(heard.message, b"a key for carol");
    assert_eq!(heard.identity, chat.bob.id().to_vec());
    let to_bob: [(&Person, &[u8]); 1] = [(&chat.bob, b"it came")];
    let sent = tell_call_keys(&mut at_b_carol, calls_in, &to_bob).await;
    assert!(sent.unwrap().later.is_empty());
    let heard = hear_call_keys(&mut at_b_bob, soon).await.unwrap();
    assert_eq!(heard.message, b"it came");
}

/// A server that took a conversation over and is put back to before that keeps
/// a copy of the old hub's again, and that one, which gave way, says that the
/// conversation is here: it hands back the failover, and members write again.
#[tokio::test]
async fn a_server_put_back_to_before_its_failover_is_the_hub_again() {
    is_the_hub_again(1, false).await;
}

/// All that the old hub took meanwhile comes along, also past one page of its
/// log: what counts here is at the end.
#[tokio::test]
async fn a_server_put_back_to_before_its_failover_gets_all_that_the_old_hub_took() {
    is_the_hub_again(520, false).await;
}

/// The same once the old hub deleted its copy's messages.
#[tokio::test]
async fn a_server_put_back_to_before_its_failover_is_the_hub_again_after_a_week() {
    is_the_hub_again(1, true).await;
}

/// The same where the old hub had nothing to give up: its log ends with the
/// failover then.
#[tokio::test]
async fn a_server_put_back_to_before_its_failover_is_the_hub_again_though_the_old_one_took_nothing()
{
    is_the_hub_again(0, false).await;
}

/// The old hub takes `took` entries before it hears of the failover, the last
/// of which removes somebody, and has deleted its copy if `a_week_later`.
async fn is_the_hub_again(took: usize, a_week_later: bool) {
    let undid = took > 0;
    let (mut all, cut) = three().await;
    let Split {
        mut chat,
        carol,
        mut at_b_bob,
        at_b,
        ..
    } = split_conversation(&all).await;
    let before = log_head(&all[1], at_b).await;
    sqlx::raw_sql("CREATE TABLE before AS SELECT * FROM spaces")
        .execute(&all[1].pool)
        .await
        .unwrap();
    cut.send_replace(true);
    if took > 1 {
        // More than a person writes in one go: stored as another process of
        // the same server would.
        let service = all[0].app.spaces.get(chat.space).await.unwrap().unwrap();
        let c = service.inspect(Clone::clone).await.unwrap();
        let (mut last, mut hash) = (c.head_sequence, c.head_hash);
        for n in 1..took {
            let entry = invite(format!("before the removal {n}").as_bytes());
            last += 1;
            let entry = moose_core::community::sign_entry(
                &chat.alice.identity,
                last,
                Some(hash),
                c.head_time,
                entry,
            );
            hash = moose_core::community::entry_hash(&entry);
            let sql =
                "INSERT INTO governance_log (space, sequence, hash, entry) VALUES ($1, $2, $3, $4)";
            sqlx::query(sql)
                .bind(chat.space as i64)
                .bind(last as i64)
                .bind(hash.as_slice())
                .bind(entry.encode_to_vec())
                .execute(&all[0].pool)
                .await
                .unwrap();
        }
        service.sync_to(Some(last), Some(true)).await.unwrap();
    }
    if undid {
        let entry = kick(&carol);
        let entry = chat.at_a_alice.entry(&chat.alice.identity, entry).await;
        chat.at_a_alice.submit(entry).await.unwrap();
    }
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(&all[1], at_b).await;
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved).await.unwrap();
    cut.send_replace(false);
    tell_now(&all[1]).await;
    until(
        "the old hub to give way, or to take the failover",
        || async {
            if undid {
                superseded_by(&all[0], chat.space).await.as_deref() == Some(B)
            } else {
                log_head(&all[0], chat.space).await == before + 1
            }
        },
    )
    .await;
    drop(at_b_bob);
    let messages = async |pool: &sqlx::PgPool| -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM messages WHERE space = $1")
            .bind(at_b as i64)
            .fetch_one(pool)
            .await
            .unwrap()
    };
    let had = messages(&all[1].pool).await;
    assert!(had > 0);
    if a_week_later {
        let sql = "UPDATE spaces SET superseded_at = superseded_at - interval '8 days'";
        sqlx::query(sql).execute(&all[0].pool).await.unwrap();
        let service = all[0].app.spaces.get(chat.space).await.unwrap().unwrap();
        service.purge_if_moved_long_ago().await.unwrap();
        let sql = "SELECT count(*) FROM groups WHERE space = $1";
        let left = sqlx::query_scalar::<_, i64>(sql).bind(chat.space as i64);
        assert_eq!(left.fetch_one(&all[0].pool).await.unwrap(), 0);
    }

    let b = all.remove(1);
    let b = b
        .restart_after(async |pool| {
            sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                "DELETE FROM governance_log WHERE space = {at_b} AND sequence > {before};
                 DELETE FROM takeovers; DELETE FROM failover_notices;
                 UPDATE spaces s SET landed = b.landed, replica = b.replica, copied_at = b.copied_at,
                     failed_over_through = b.failed_over_through, lost_side = b.lost_side,
                     hub_unreachable_since = NULL, copier = NULL, progress_at = NULL
                 FROM before b WHERE b.id = s.id;"
            )))
            .execute(pool)
            .await
            .unwrap();
        })
        .await;
    until("the server put back to serve the conversation", || async {
        sqlx::query_scalar::<_, bool>("SELECT landed FROM spaces WHERE id = $1")
            .bind(at_b as i64)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    // The failover, and not what the old hub took that it undid: that is
    // for a member to carry, as it was before.
    assert_eq!(log_head(&b, at_b).await, before + 1);
    let side: Option<Vec<u8>> = sqlx::query_scalar("SELECT lost_side FROM spaces WHERE id = $1")
        .bind(at_b as i64)
        .fetch_one(&b.pool)
        .await
        .unwrap();
    let side = side.map(|side| pb::LostBranch::decode(side.as_slice()).unwrap());
    assert_eq!(side.map_or(0, |side| side.entries.len()), took);
    assert_eq!(messages(&b.pool).await, had);
    let document = chat.bob.document_at("bob@b.example", 1);
    let (mut at_b_bob, _) = Client::login_with(&b, &chat.bob, document).await;
    assert!(at_b_bob.open_space(at_b).await.unwrap().member);
    let entry = invite(b"after it was put back");
    let entry = at_b_bob.entry(&chat.bob.identity, entry).await;
    at_b_bob.submit(entry).await.unwrap();
}

#[tokio::test]
async fn a_conversation_cut_off_from_its_hub_fails_over_and_the_old_hub_gives_way_once_back() {
    let (all, cut) = three().await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let Split {
        mut chat,
        carol,
        mut at_b_bob,
        at_b,
        at_c,
    } = split_conversation(&all).await;

    cut.send_replace(true);
    // Meanwhile, on the hub's side of the cut, Alice kicks Carol.
    let kicked = chat
        .at_a_alice
        .entry(&chat.alice.identity, kick(&carol))
        .await;
    chat.at_a_alice.submit(kicked.clone()).await.unwrap();

    // Bob's home takes no failover before its replica's hub was out of
    // reach for the setting's time.
    at_b_bob.open_space(at_b).await.unwrap();
    let early = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    let refused = at_b_bob.submit(early).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted, "{refused:?}");

    until_out_of_reach(b, at_b).await;
    // Nor one whose report names a hub other than the one its replica
    // follows, which a device following a losing failover would go to.
    let elsewhere = failover_entry_naming(&mut at_b_bob, &chat.bob, B, at_b, C).await;
    let refused = at_b_bob.submit(elsewhere).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::EntryRefused, "{refused:?}");

    // Carol's home finds a out of reach too, so follows the failover.
    until_out_of_reach(c, at_c).await;
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved.clone()).await.unwrap();
    // The members can write again, at Bob's home.
    let after = at_b_bob
        .entry(&chat.bob.identity, invite(b"after the failover"))
        .await;
    at_b_bob.submit(after.clone()).await.unwrap();

    // Carol's home, which b reaches, follows the conversation to b.
    until("c's replica to follow the new hub", || async {
        followed_from(c, at_c).await.as_deref() == Some(B)
    })
    .await;
    until("c's replica to take the failover", || async {
        log_head(c, at_c).await == log_head(b, at_b).await
    })
    .await;

    // A member still at a writes sealed after the failover was signed: no
    // device on record, and past the failover's time, so someone else's.
    sqlx::query(
        "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
         VALUES (1000001, $1, $2, '', 0, $3, $4, false)",
    )
    .bind(chat.space as i64)
    .bind(chat.channel as i64)
    .bind(vec![1u8])
    .bind((now() + 3600) as i64)
    .execute(&a.pool)
    .await
    .unwrap();

    // Carol is connected at Bob's home before that learns of her kick.
    let status = |hidden| {
        Request::SetStatus(pb::SetStatus {
            sealed: Some(vec![1; moose_core::status::SEALED_BYTES]),
            hidden,
            ..Default::default()
        })
    };
    let document = carol.document_at("carol@c.example", 1);
    let (mut watching, _) = Client::login_with(b, &carol, document).await;
    assert!(watching.open_space(at_b).await.unwrap().member);
    watching.request(status(Some(true))).await.unwrap();

    // The link is back: the old hub learns of the failover, and the
    // failover wins against its kick.
    cut.send_replace(false);
    tell_now(b).await;
    until("the old hub to give way", || async {
        superseded_by(a, chat.space).await.as_deref() == Some(B)
    })
    .await;
    let told = chat
        .at_a_alice
        .event_where(|e| match e {
            pb::event::Event::Superseded(s) => Some(s),
            _ => None,
        })
        .await;
    assert_eq!((told.domain.as_str(), told.space), (B, at_b));
    // With what Bob's home had done by the time it could tell.
    assert_eq!(told.entries, vec![moved, after]);
    let late = chat
        .at_a_alice
        .entry(&chat.alice.identity, invite(b"late"))
        .await;
    let refused = chat.at_a_alice.submit(late).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoved);
    let ready = chat.at_a_alice.open_space(chat.space).await.unwrap();
    assert_eq!(ready.superseded.map(|s| s.domain).as_deref(), Some(B));
    // Anyone else with an account there opening it learns nothing of the
    // side that won.
    let erin = Person::new();
    let (mut at_a_erin, _) =
        Client::login_with(a, &erin, erin.document_at("erin@a.example", 1)).await;
    let ready = at_a_erin.open_space(chat.space).await.unwrap();
    assert!(!ready.member);
    assert_eq!(ready.superseded, None);

    // The old hub answered its side, the kick, and Bob's home holds Carol
    // out until a member carries it there: she is served as no member,
    // and members are offered the side to carry.
    until("the new hub to hold the old hub's side", || async {
        holds_lost_side(b, at_b).await
    })
    .await;
    // Told of nobody's status or coming any more.
    watching.space = 0;
    watching.head().await;
    watching.events.clear();
    at_b_bob.request(status(None)).await.unwrap();
    let document = chat.alice.document_at("alice@a.example", 1);
    let (coming, _) = Client::login_with(b, &chat.alice, document).await;
    let of_alice = at_b_bob.event_where(|e| match e {
        pb::event::Event::Presence(p) => (p.identity == chat.alice.id().to_vec()).then_some(()),
        _ => None,
    });
    of_alice.await;
    drop(coming);
    watching.head().await;
    let told = watching.events.iter().filter_map(|e| e.event.as_ref());
    let told = told.filter(|e| {
        use pb::event::Event::{Presence, StatusChanged};
        matches!(e, Presence(_) | StatusChanged(_))
    });
    assert_eq!(told.count(), 0);
    let (mut at_b_carol, _) =
        Client::login_with(b, &carol, carol.document_at("carol@c.example", 1)).await;
    let ready = at_b_carol.open_space(at_b).await.unwrap();
    assert!(!ready.member);
    assert_eq!(ready.lost_branch, None);
    let refused = at_b_carol.entries().await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotAMember, "{refused:?}");
    let written = at_b_carol.entry(&carol.identity, invite(b"held out")).await;
    let refused = at_b_carol.submit(written.clone()).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotAMember, "{refused:?}");
    let ready = at_b_bob.open_space(at_b).await.unwrap();
    // Given back by a member, it is put off: Bob's app would take another
    // refusal for a server hiding changes.
    let log = at_b_bob.entries().await.unwrap();
    let state = Community::replay(&log).unwrap();
    let (sequence, hash) = (state.head_sequence + 1, entry_hash(&written));
    let relay = pb::Relay {
        replaced: vec![],
        attester: chat.bob.id().to_vec(),
        attestation: Some(sign_vouch(
            &chat.bob.identity,
            &state,
            sequence,
            hash,
            now(),
        )),
    };
    let refused = at_b_bob.relay(written, relay).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::RateLimited, "{refused:?}");
    // Nor does her home have the conversation moved for her, were the last
    // move long enough ago.
    for days in [-8, 8] {
        let sql = "UPDATE governance_log SET appended_at = appended_at + make_interval(days => $1)";
        sqlx::query(sql).bind(days).execute(&b.pool).await.unwrap();
        if days < 0 {
            let notice = pb::PeerFailover {
                from_domain: B.into(),
                ..notice_of(at_b, move_on(&log, &carol, C, None, now()))
            };
            assert_eq!(tell_from(&all[2], B, notice).await, 409);
            assert_eq!(log_head(b, at_b).await, state.head_sequence as i64);
        }
    }
    assert!(ready.member);
    assert_eq!(
        ready.lost_branch.map(|l| l.entries),
        Some(vec![kicked.clone()])
    );
    // Nor does anyone with an account at the new hub who isn't a member.
    let dave = Person::new();
    let (mut at_b_dave, _) =
        Client::login_with(b, &dave, dave.document_at("dave@b.example", 1)).await;
    let ready = at_b_dave.open_space(at_b).await.unwrap();
    assert!(!ready.member);
    assert_eq!(ready.lost_branch, None);

    // Alice carries the kick over to the side that won.
    let (mut at_b_alice, _) =
        Client::login_with(b, &chat.alice, chat.alice.document_at("alice@a.example", 1)).await;
    at_b_alice.open_space(at_b).await.unwrap();
    // Not one dated after she carries it: it was there by then.
    let (entry, _) = moose_core::community::open_entry(&kicked).unwrap();
    let later = moose_core::community::sign_entry(
        &chat.alice.identity,
        entry.sequence,
        Some(entry.previous_hash.clone().try_into().unwrap()),
        now() + 3600,
        entry.change.unwrap(),
    );
    let lies = Change::LostBranch(pb::LostBranch {
        entries: vec![later],
    });
    let lies = at_b_alice.entry(&chat.alice.identity, lies).await;
    let refused = at_b_alice.submit(lies).await.unwrap_err();
    // Not to try again at once: its date stays as it is.
    assert_eq!(code(&refused), ErrorCode::NotPermitted, "{refused:?}");
    let carried = at_b_alice
        .entry(
            &chat.alice.identity,
            Change::LostBranch(pb::LostBranch {
                entries: vec![kicked],
            }),
        )
        .await;
    at_b_alice.submit(carried).await.unwrap();
    let state = Community::replay(&at_b_alice.entries().await.unwrap()).unwrap();
    assert!(state.members.contains_key(&chat.bob.id()));
    assert!(!state.members.contains_key(&carol.id()));
    // Nothing is kept of Carol's status with that.
    let kept: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT member FROM member_statuses WHERE space = $1")
            .bind(at_b as i64)
            .fetch_all(&b.pool)
            .await
            .unwrap();
    assert_eq!(kept, [chat.bob.id().to_vec()]);
    // Carried: nothing is offered any more.
    assert_eq!(at_b_bob.open_space(at_b).await.unwrap().lost_branch, None);
}

#[tokio::test]
async fn a_failover_by_a_member_kicked_on_the_cut_off_side_gives_way_to_that_side() {
    let (all, cut) = three().await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let Split {
        mut chat,
        mut at_b_bob,
        at_b,
        at_c,
        ..
    } = split_conversation(&all).await;

    cut.send_replace(true);
    // On the hub's side, Alice kicks Bob, who then fails over at his home
    // on a log that hasn't seen the kick: a backdated move.
    let kicked = chat
        .at_a_alice
        .entry(&chat.alice.identity, kick(&chat.bob))
        .await;
    let kicked_at = chat.at_a_alice.submit(kicked).await.unwrap().sequence as i64;
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    until_out_of_reach(c, at_c).await;
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved).await.unwrap();
    until("c's replica to follow the failover", || async {
        followed_from(c, at_c).await.as_deref() == Some(B)
    })
    .await;

    // The link is back: the old hub's side wins, and Bob's home gives way.
    cut.send_replace(false);
    tell_now(b).await;
    until("the failover's server to give way", || async {
        superseded_by(b, at_b).await.as_deref() == Some(A)
    })
    .await;
    let late = at_b_bob.entry(&chat.bob.identity, invite(b"late")).await;
    let refused = at_b_bob.submit(late).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoved);
    let ready = at_b_bob.open_space(at_b).await.unwrap();
    assert_eq!(ready.superseded.map(|s| s.domain).as_deref(), Some(A));
    // The old hub holds no failover and still takes writes.
    assert_eq!(log_head(a, chat.space).await, kicked_at);
    assert_eq!(superseded_by(a, chat.space).await, None);
    let entry = chat
        .at_a_alice
        .entry(&chat.alice.identity, invite(b"still here"))
        .await;
    chat.at_a_alice.submit(entry).await.unwrap();

    // Carol's home, told that the failover lost, drops the copy that took
    // it, or follows a.example again where it hadn't.
    tell_now(b).await;
    until("c's replica to leave the failover's side", || async {
        followed_from(c, at_c).await.as_deref() != Some(B)
    })
    .await;
}

/// A message from Bob's device that a took just now, in `chat`, stored with
/// the device, as before 0.10.
async fn bob_wrote_to_a(a: &TestServer, chat: &Conversation) {
    sqlx::query(
        "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
         VALUES (1000000, $1, $2, $3, 0, $4, $5, false)",
    )
    .bind(chat.space as i64)
    .bind(chat.channel as i64)
    .bind(chat.bob.device.public().to_vec())
    .bind(vec![1u8])
    .bind(now() as i64)
    .execute(&a.pool)
    .await
    .unwrap();
}

/// A text of Alice's that a takes now, as her app sends one.
async fn alice_writes_to_a(chat: &mut Conversation) {
    let epoch = start_group(&mut chat.at_a_alice, &chat.alice, chat.channel).await;
    let text = pb::SendMessage {
        channel: chat.channel,
        epoch,
        envelope: vec![1; 32],
        send_id: vec![7; 16],
        delete_tag: moose_core::deletion::tag(&[7; 32]).to_vec(),
        ..Default::default()
    };
    let sent = chat.at_a_alice.request(Request::SendMessage(text)).await;
    assert!(matches!(sent, Ok(Reply::MessageAccepted(_))), "{sent:?}");
}

/// A reachable old hub doesn't take a failover a member whose report says
/// it was out of reach can't have needed: here, while the link to it was
/// cut, it took a message from that member's device. The failover's
/// server gives way to it, and a replica that still reaches the old hub
/// keeps following it.
#[tokio::test]
async fn an_old_hub_refuses_a_failover_whose_reporter_wrote_to_it_since() {
    refuses_a_failover_after_a_message_since(false, false).await;
}

/// A conversation's messages are stored without their sender, so one that
/// another member, who still reached the old hub, wrote there may be the
/// reporter's: it refuses the failover too, and nothing said there is lost.
#[tokio::test]
async fn an_old_hub_refuses_a_failover_once_anyone_wrote_to_it_since() {
    refuses_a_failover_after_a_message_since(true, false).await;
}

/// Also where that message is gone since, its time over.
#[tokio::test]
async fn an_old_hub_refuses_a_failover_once_a_message_since_disappeared() {
    refuses_a_failover_after_a_message_since(true, true).await;
}

async fn refuses_a_failover_after_a_message_since(anyone: bool, gone: bool) {
    let (all, cut) = three_linking(&[B]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let Split {
        mut chat,
        mut at_b_bob,
        at_b,
        at_c,
        ..
    } = split_conversation(&all).await;

    cut.send_replace(true);
    if anyone {
        alice_writes_to_a(&mut chat).await;
    } else {
        bob_wrote_to_a(a, &chat).await;
    }
    if gone {
        // As the hourly sweep leaves it once there is a newer one.
        sqlx::query(
            "WITH gone AS (DELETE FROM messages WHERE space = $1 RETURNING *)
             INSERT INTO deleted_sends (space, mark, message, server_time)
             SELECT space, sha256(send_id), id, server_time FROM gone",
        )
        .bind(chat.space as i64)
        .execute(&a.pool)
        .await
        .unwrap();
    }
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved.clone()).await.unwrap();

    // Carol's home, which still reaches a, is told and keeps following a.
    let refused = tell_until_answered(b, at_b, C).await;
    assert_eq!(followed_from(c, at_c).await.as_deref(), Some(A));
    assert!(refused);

    cut.send_replace(false);
    let before = log_head(a, chat.space).await;
    tell_now(b).await;
    gives_way_to_a(b, at_b, &mut at_b_bob, &chat.bob, &moved, &[]).await;
    assert_eq!(log_head(a, chat.space).await, before);
    assert_eq!(superseded_by(a, chat.space).await, None);
    // Told that a refused it, Carol's home stays with a.
    let refused = tell_until_answered(b, at_b, C).await;
    assert_eq!(followed_from(c, at_c).await.as_deref(), Some(A));
    assert!(!refused);
    let entry = chat
        .at_a_alice
        .entry(&chat.alice.identity, invite(b"still here"))
        .await;
    chat.at_a_alice.submit(entry).await.unwrap();
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE space = $1")
        .bind(chat.space as i64)
        .fetch_one(&a.pool)
        .await
        .unwrap();
    assert_eq!(held, i64::from(!gone), "the message written meanwhile");
}

/// A replica that followed a failover the old hub then refused (here
/// since Bob, who signed it, wrote to a meanwhile) is deleted once the
/// failover's server gives way to a, to be copied again.
#[tokio::test]
async fn a_replica_that_followed_a_failover_the_old_hub_refused_is_deleted() {
    let (all, cut) = three().await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let Split {
        chat,
        mut at_b_bob,
        at_b,
        at_c,
        ..
    } = split_conversation(&all).await;

    cut.send_replace(true);
    bob_wrote_to_a(a, &chat).await;
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    until_out_of_reach(c, at_c).await;
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved.clone()).await.unwrap();
    until("c's replica to follow the failover", || async {
        followed_from(c, at_c).await.as_deref() == Some(B)
    })
    .await;

    cut.send_replace(false);
    tell_now(b).await;
    gives_way_to_a(b, at_b, &mut at_b_bob, &chat.bob, &moved, &[]).await;
    tell_now(b).await;
    until(
        "c's replica of the refused failover to be deleted",
        || async { followed_from(c, at_c).await.is_none() },
    )
    .await;
}

/// A server the conversation's log names can't make its hub give way to a
/// side that moves nothing: a member's entry it holds, passed off as the
/// side that won against a failover.
#[tokio::test]
async fn a_hub_gives_way_to_no_side_that_moves_nothing() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let head = chat.at_a_alice.head().await;
    let previous: [u8; 32] = head.hash.clone().try_into().unwrap();
    let held = sign_entry(
        &chat.bob.identity,
        head.sequence + 1,
        Some(previous),
        now(),
        invite(b"never submitted"),
    );
    let failover = sign_entry(
        &chat.bob.identity,
        head.sequence + 1,
        Some(previous),
        now(),
        Change::HubMove(pb::HubMove {
            space: 9,
            to_domain: B.into(),
            reason: pb::MoveReason::Failover as i32,
            base_sequence: head.sequence,
            reachability: vec![],
        }),
    );
    let notice = pb::PeerFailover {
        entries: vec![],
        from_domain: A.into(),
        from_space: chat.space,
        space: 9,
        entry: Some(failover),
        messages_through: 0,
        superseded: Some(pb::Superseded {
            domain: "elsewhere.example".into(),
            space: 9,
            entries: vec![held],
            messages_after: 0,
            refused: None,
        }),
    };
    let (to, path, body) = (
        Host::parse(A).unwrap(),
        "/v1/peer/failover",
        notice.encode_to_vec(),
    );
    let signature = moose_server::peer::sign(&b.app, &to, "POST", path, &body, now());
    let (status, _) = b
        .app
        .peers
        .post(
            &to,
            path,
            (&signature, Give::Nothing),
            body,
            Duration::from_secs(10),
            1 << 20,
        )
        .await
        .unwrap();
    assert_eq!(status.as_u16(), 409);
    assert_eq!(superseded_by(a, chat.space).await, None);
    let entry = chat
        .at_a_alice
        .entry(&chat.alice.identity, invite(b"still here"))
        .await;
    chat.at_a_alice.submit(entry).await.unwrap();
}

/// A conversation started at a server no member is at home on, then
/// moved by hand to a, Alice's home.
struct Moved {
    chat: Conversation,
    at_a_alice: Client,
    /// Its id at a.
    id: u64,
    /// The move's sequence.
    last_move: i64,
}

async fn moved_to_a(a: &TestServer, start: &TestServer, start_domain: &str) -> Moved {
    moved_to_a_as("alice@a.example", a, start, start_domain).await
}

/// As [`moved_to_a`], where her address at a is `alice`.
async fn moved_to_a_as(
    alice: &str,
    a: &TestServer,
    start: &TestServer,
    start_domain: &str,
) -> Moved {
    let mut chat = conversation(start, pb::SpaceKind::Group).await;
    let mut at_a_alice = at_home(a, &chat.alice, alice).await;
    let id = loop {
        at_a_alice.space = 0;
        let asked = Request::MoveSpace(pb::MoveSpace {
            from: start_domain.into(),
            space: chat.space,
            root_hash: chat.root.clone(),
            grant: None,
        });
        let Reply::MoveState(state) = at_a_alice.request(asked).await.unwrap() else {
            panic!("a move's state was expected");
        };
        if state.state == pb::move_state::State::Ready as i32 {
            break state.space;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let head = chat.at_a_alice.head().await;
    let moved_by_hand = sign_entry(
        &chat.alice.identity,
        head.sequence + 1,
        Some(head.hash.try_into().unwrap()),
        now(),
        Change::HubMove(pb::HubMove {
            space: id,
            to_domain: A.into(),
            reason: pb::MoveReason::Manual as i32,
            base_sequence: head.sequence,
            reachability: vec![],
        }),
    );
    let last_move = chat
        .at_a_alice
        .submit(moved_by_hand)
        .await
        .unwrap()
        .sequence as i64;
    let started = std::time::Instant::now();
    while let Err(e) = at_a_alice.open_space(id).await {
        assert_eq!(code(&e), ErrorCode::SpaceMoving, "{e:?}");
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the move didn't land"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Moved {
        chat,
        at_a_alice,
        id,
        last_move,
    }
}

/// `person`, at home on `server` as `address`, keeps a replica there of
/// the conversation moved to `a`; its id there, once it holds the whole
/// log.
async fn kept_at(
    server: &TestServer,
    person: &Person,
    address: &str,
    a: &TestServer,
    moved: &Moved,
) -> (Client, u64) {
    let mut client = at_home(server, person, address).await;
    let kept = until_kept(&mut client, A, moved.id, &moved.chat.root).await;
    let head = log_head(a, moved.id).await;
    until("a replica to take the whole log", || async {
        log_head(server, kept).await == head
    })
    .await;
    (client, kept)
}

/// The owner's rule: a two-member conversation that moved this week, whose
/// hub (the other member's home) is out of reach, fails over at the
/// signer's home, and the old hub, told once back, takes it, since no
/// other member reached it meanwhile.
#[tokio::test]
async fn a_conversation_that_moved_this_week_fails_over_while_every_other_member_is_out_of_reach() {
    let (all, cut) = three_linking(&[B]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let moved = moved_to_a(a, c, C).await;
    let (mut at_b_bob, at_b) = kept_at(b, &moved.chat.bob, "bob@b.example", a, &moved).await;
    // Bob's home followed a before the cut, within the time his report
    // (which starts 15 minutes ago) says a was out of reach: the signer's
    // own home is no other member's.
    until("a to note b's contact", || async {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM peer_contact WHERE space = $1 AND domain = $2)",
        )
        .bind(moved.id as i64)
        .bind(B)
        .fetch_one(&a.pool)
        .await
        .unwrap()
    })
    .await;

    cut.send_replace(true);
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    // Bob's report alone, a week not passed since the move.
    let failover = failover_entry(&mut at_b_bob, &moved.chat.bob, B, at_b).await;
    at_b_bob.submit(failover).await.unwrap();

    cut.send_replace(false);
    let refused = tell_until_answered(b, at_b, A).await;
    assert!(!refused);
    assert_eq!(log_head(a, moved.id).await, moved.last_move + 1);
}

/// Of the servers a failing over home asks and tells, those that are only
/// there for someone banned at that home don't get its door.
#[tokio::test]
async fn a_failover_gives_the_door_to_no_home_only_someone_banned_has() {
    let door = "00112233445566778899aabbccddeeff";
    let (carols, doras) = (Recorder::start().await, Recorder::start().await);
    let links = [(B, A)];
    let (all, cut) = servers_linking_with(&[A, B, C], &links, |i, _, c| {
        if i == 1 {
            c.door = moose_server::doors::Door::parse(door);
            for (home, at) in [("carols.example", &carols), ("doras.example", &doras)] {
                at.between(c, home);
            }
        }
    })
    .await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut moved = moved_to_a(a, c, C).await;
    let (carol, dora) = (Person::new(), Person::new());
    for (person, address) in [
        (&carol, "carol@carols.example"),
        (&dora, "dora@doras.example"),
    ] {
        let alice = &moved.chat.alice;
        join_by_invite(a, &mut moved.at_a_alice, alice, person, address).await;
    }
    banned_from(b, &dora).await;
    let (mut at_b_bob, at_b) = kept_at(b, &moved.chat.bob, "bob@b.example", a, &moved).await;
    cut.send_replace(true);
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    let only = |path: &str, what: &str| {
        for (home, expected) in [(&carols, Some(door.to_string())), (&doras, None)] {
            let told = home.doors(path);
            assert!(!told.is_empty(), "{what}: not asked");
            assert!(told.iter().all(|d| *d == expected), "{what}: {told:?}");
            home.forget();
        }
    };
    at_b_bob
        .request(Request::GatherReports(Default::default()))
        .await
        .unwrap();
    only("/v1/peer/reach", "reports");
    let failover = failover_entry(&mut at_b_bob, &moved.chat.bob, B, at_b).await;
    at_b_bob.submit(failover).await.unwrap();
    only("/v1/peer/reach", "whether others reach the hub");
    tell_now(b).await;
    until("both to be told", || async {
        let told = |home: &Recorder| !home.doors("/v1/peer/failover").is_empty();
        told(&carols) && told(&doras)
    })
    .await;
    only("/v1/peer/failover", "the failover");
}

/// Within a week of the last move, the member's home takes no failover
/// while another member's home answers that its replica still reaches the
/// hub: here Carol's, which reaches a directly.
#[tokio::test]
async fn a_failover_within_a_week_is_refused_while_another_members_home_reaches_the_hub() {
    let (all, cut) = servers_linking(&[A, B, C, D], &[(B, A)]).await;
    let (a, b, c, d) = (&all[0], &all[1], &all[2], &all[3]);
    let mut moved = moved_to_a(a, d, D).await;
    let carol = Person::new();
    join_by_invite(
        a,
        &mut moved.at_a_alice,
        &moved.chat.alice,
        &carol,
        "carol@c.example",
    )
    .await;
    let (mut at_b_bob, at_b) = kept_at(b, &moved.chat.bob, "bob@b.example", a, &moved).await;
    let (_at_c_carol, at_c) = kept_at(c, &carol, "carol@c.example", a, &moved).await;

    cut.send_replace(true);
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    let failover = failover_entry(&mut at_b_bob, &moved.chat.bob, B, at_b).await;
    let refused = at_b_bob.submit(failover).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted, "{refused:?}");
    assert!(
        refused.message.contains("less than a week ago"),
        "{refused:?}"
    );
    assert_eq!(followed_from(c, at_c).await.as_deref(), Some(A));
}

/// Whether `server`'s copy `space` gave way to a.example because a refused
/// the failover it took, `failover`.
async fn gave_way_to_refusal(server: &TestServer, space: u64, failover: &Signed) -> bool {
    let side: Option<Vec<u8>> = sqlx::query_scalar("SELECT superseded FROM spaces WHERE id = $1")
        .bind(space as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    side.map(|s| pb::Superseded::decode(s.as_slice()).unwrap())
        .is_some_and(|s| s.domain == A && s.refused.as_ref() == Some(failover))
}

/// The failover's server gives way to the old hub that refused it: it
/// refuses writes, naming the old hub, and tells its members the old
/// hub's side, marked as the refusal of their failover.
async fn gives_way_to_a(
    b: &TestServer,
    at_b: u64,
    at_b_bob: &mut Client,
    bob: &Person,
    failover: &Signed,
    side: &[Signed],
) {
    until(
        "the failover's server to give way to the old hub",
        || async { gave_way_to_refusal(b, at_b, failover).await },
    )
    .await;
    let late = at_b_bob.entry(&bob.identity, invite(b"late")).await;
    let refused = at_b_bob.submit(late).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoved, "{refused:?}");
    let told = at_b_bob.open_space(at_b).await.unwrap().superseded.unwrap();
    assert_eq!(told.domain, A);
    assert_eq!(told.refused.as_ref(), Some(failover));
    assert_eq!(told.entries, side);
}

/// An old hub keeps the weekly limit where another member's home reached
/// it while the signer's report says it was out of reach: here b, cut off
/// from both a and Carol's home c, takes the failover, but c's replica
/// went on following a meanwhile. Once a refuses it, b gives way to a, so
/// the split doesn't stand.
#[tokio::test]
async fn an_old_hub_refuses_a_failover_within_a_week_once_another_members_home_reached_it() {
    let (all, cut) = servers_linking(&[A, B, C, D], &[(B, A), (B, C)]).await;
    let (a, b, c, d) = (&all[0], &all[1], &all[2], &all[3]);
    let mut moved = moved_to_a(a, d, D).await;
    let carol = Person::new();
    join_by_invite(
        a,
        &mut moved.at_a_alice,
        &moved.chat.alice,
        &carol,
        "carol@c.example",
    )
    .await;
    let (mut at_b_bob, at_b) = kept_at(b, &moved.chat.bob, "bob@b.example", a, &moved).await;
    let (_at_c_carol, at_c) = kept_at(c, &carol, "carol@c.example", a, &moved).await;
    let head = log_head(a, moved.id).await;

    cut.send_replace(true);
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    // b can't ask c, so takes it.
    let failover = failover_entry(&mut at_b_bob, &moved.chat.bob, B, at_b).await;
    at_b_bob.submit(failover.clone()).await.unwrap();

    cut.send_replace(false);
    tell_now(b).await;
    gives_way_to_a(b, at_b, &mut at_b_bob, &moved.chat.bob, &failover, &[]).await;
    assert_eq!(log_head(a, moved.id).await, head);
    assert_eq!(superseded_by(a, moved.id).await, None);
    assert_eq!(followed_from(c, at_c).await.as_deref(), Some(A));
    let entry = moved
        .at_a_alice
        .entry(&moved.chat.alice.identity, invite(b"still here"))
        .await;
    moved.at_a_alice.submit(entry).await.unwrap();
}

/// A short cut between a member's home and the hub, within a week of the
/// conversation's last move: b takes Bob's failover, since the only other
/// member's home is the hub itself, but Alice wrote to a meanwhile, so a
/// refuses it once back. b gives way to a, rather than both writing on in
/// copies of their own.
#[tokio::test]
async fn a_failover_the_old_hub_refuses_once_back_gives_way_to_the_old_hub() {
    let (all, cut) = three_linking(&[B]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut moved = moved_to_a(a, c, C).await;
    let (mut at_b_bob, at_b) = kept_at(b, &moved.chat.bob, "bob@b.example", a, &moved).await;

    cut.send_replace(true);
    let entry = moved
        .at_a_alice
        .entry(&moved.chat.alice.identity, invite(b"on a"))
        .await;
    moved.at_a_alice.submit(entry.clone()).await.unwrap();
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    let failover = failover_entry(&mut at_b_bob, &moved.chat.bob, B, at_b).await;
    at_b_bob.submit(failover.clone()).await.unwrap();

    cut.send_replace(false);
    let head = log_head(a, moved.id).await;
    tell_now(b).await;
    gives_way_to_a(b, at_b, &mut at_b_bob, &moved.chat.bob, &failover, &[entry]).await;
    assert_eq!(log_head(a, moved.id).await, head);
    assert_eq!(superseded_by(a, moved.id).await, None);
    let entry = moved
        .at_a_alice
        .entry(&moved.chat.alice.identity, invite(b"still here"))
        .await;
    moved.at_a_alice.submit(entry).await.unwrap();
}

/// The old hub keeps the weekly limit for a failover that most members'
/// reports don't exempt where another member reached it meanwhile (here
/// Alice wrote to it), judged at the failover's own time: the server that
/// takes the failover holds the move as more than a week old (as a server
/// that skips the check would), and a holds it as a week old 3 seconds
/// after the failover was signed, and is told only after that. The
/// failover's server then gives way to a.
#[tokio::test]
async fn an_old_hub_refuses_a_failover_within_a_week_of_its_last_move() {
    let (all, cut) = three_linking(&[B]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut moved = moved_to_a(a, c, C).await;
    let (id, last_move) = (moved.id, moved.last_move);
    let (mut at_b_bob, at_b) = kept_at(b, &moved.chat.bob, "bob@b.example", a, &moved).await;
    sqlx::query(
        "UPDATE governance_log SET appended_at = now() - interval '8 days'
         WHERE space = $1 AND sequence = $2",
    )
    .bind(at_b as i64)
    .bind(last_move)
    .execute(&b.pool)
    .await
    .unwrap();

    cut.send_replace(true);
    // Alice, at home on a, still reaches it.
    let entry = moved
        .at_a_alice
        .entry(&moved.chat.alice.identity, invite(b"still here"))
        .await;
    let written = moved
        .at_a_alice
        .submit(entry.clone())
        .await
        .unwrap()
        .sequence as i64;
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    // Bob's report alone: one of two members, not most.
    let failover = failover_entry(&mut at_b_bob, &moved.chat.bob, B, at_b).await;
    let signed_at = open_entry(&failover).unwrap().0.created_at;
    sqlx::query(
        "UPDATE governance_log
         SET appended_at = to_timestamp($3) - interval '7 days' + interval '3 seconds'
         WHERE space = $1 AND sequence = $2",
    )
    .bind(id as i64)
    .bind(last_move)
    .bind(signed_at as f64)
    .execute(&a.pool)
    .await
    .unwrap();
    at_b_bob.submit(failover.clone()).await.unwrap();
    while now() < signed_at + 5 {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    cut.send_replace(false);
    tell_now(b).await;
    gives_way_to_a(b, at_b, &mut at_b_bob, &moved.chat.bob, &failover, &[entry]).await;
    assert_eq!(log_head(a, id).await, written);
    assert_eq!(superseded_by(a, id).await, None);
}

/// A member's home answers whether its replica reaches the hub only to the
/// home of another member: any other server learns nothing of which
/// conversations it keeps.
#[tokio::test]
async fn a_home_answers_whether_it_reaches_a_hub_only_to_another_members_home() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    let path = format!("/v1/peer/reach?hub={A}&space={}", chat.space);
    let ask = |from: &TestServer| {
        let to = Host::parse(B).unwrap();
        let signature = moose_server::peer::sign(&from.app, &to, "GET", &path, &[], now());
        let app = from.app.clone();
        let path = path.clone();
        async move {
            app.peers
                .get(
                    &to,
                    &path,
                    (&signature, Give::Nothing),
                    None,
                    Duration::from_secs(10),
                    1024,
                )
                .await
                .unwrap()
        }
    };
    let Answer { status, body, .. } = ask(a).await;
    assert_eq!(status.as_u16(), 200);
    assert!(!pb::PeerReach::decode(body.as_slice()).unwrap().out_of_reach);
    let Answer { status, .. } = ask(c).await;
    assert_eq!(status.as_u16(), 404);
}

/// Bob's failover entry built on entry `base` of `log`, naming his own
/// home b.example's space `space`: signed by a member, carrying only his
/// own report, and taken by no server.
fn bobs_failover_on(log: &[Signed], base: usize, bob: &Person, space: u64) -> Signed {
    failover_at(log, base, bob, space, now())
}

/// As [`bobs_failover_on`], signed by any member, at `at`.
fn failover_at(log: &[Signed], base: usize, signer: &Person, space: u64, at: u64) -> Signed {
    let state = Community::replay(&log[..=base]).unwrap();
    let report = sign_reachability(
        &signer.identity,
        &state,
        &Host::parse(A).unwrap(),
        at - FAILOVER_AFTER_SECONDS,
        at,
    );
    sign_entry(
        &signer.identity,
        base as u64 + 1,
        Some(entry_hash(&log[base])),
        at,
        Change::HubMove(pb::HubMove {
            space,
            to_domain: B.into(),
            reason: pb::MoveReason::Failover as i32,
            base_sequence: base as u64,
            reachability: vec![report],
        }),
    )
}

/// `from` posts a failover notice to `to` as its own: the status `to`
/// answers.
async fn tell_from(from: &TestServer, to: &str, notice: pb::PeerFailover) -> u16 {
    answer_to(from, to, notice).await.0
}

/// As [`tell_from`], with what `to` answers beside its status.
async fn answer_to(from: &TestServer, to: &str, notice: pb::PeerFailover) -> (u16, Vec<u8>) {
    let path = "/v1/peer/failover";
    let body = notice.encode_to_vec();
    let to = Host::parse(to).unwrap();
    let signature = moose_server::peer::sign(&from.app, &to, "POST", path, &body, now());
    let (status, answer) = from
        .app
        .peers
        .post(
            &to,
            path,
            (&signature, Give::Nothing),
            body,
            Duration::from_secs(10),
            4 << 20,
        )
        .await
        .unwrap();
    (status.as_u16(), answer)
}

/// A replica still reaching its hub isn't deleted on another member's
/// home's word that a failover split from it: a failover that home never
/// took, of a hub never out of reach.
#[tokio::test]
async fn a_replica_reaching_its_hub_is_not_deleted_by_another_homes_notice() {
    let (all, _cut) = three().await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut split = split_conversation(&all).await;
    let log = split.chat.at_a_alice.entries().await.unwrap();
    let entry = bobs_failover_on(&log, log.len() - 2, &split.chat.bob, 4242);
    // Stored as complete, but not served by this process yet.
    c.app.spaces.forget(split.at_c).await;
    let status = tell_from(
        b,
        C,
        pb::PeerFailover {
            entries: vec![],
            from_domain: A.into(),
            from_space: split.chat.space,
            space: 4242,
            entry: Some(entry),
            messages_through: 0,
            superseded: None,
        },
    )
    .await;
    assert_eq!(status, 409);
    assert_eq!(log_head(a, split.chat.space).await as usize, log.len() - 1);
    assert_eq!(followed_from(c, split.at_c).await.as_deref(), Some(A));
}

/// A replica whose hub is out of reach follows no server a side's own
/// entries don't name: here one entry past its head, passed off as a side
/// whose hub is b.example.
#[tokio::test]
async fn a_replica_follows_only_the_hub_a_sides_entries_name() {
    let (all, cut) = three().await;
    let (b, c) = (&all[1], &all[2]);
    let mut split = split_conversation(&all).await;
    let log = split.chat.at_a_alice.entries().await.unwrap();
    cut.send_replace(true);
    until_out_of_reach(c, split.at_c).await;
    let failover = bobs_failover_on(&log, log.len() - 2, &split.chat.bob, 4242);
    let far = sign_entry(
        &split.chat.bob.identity,
        log.len() as u64 + 5,
        Some([0u8; 32]),
        now(),
        invite(b"anything"),
    );
    let status = tell_from(
        b,
        C,
        pb::PeerFailover {
            entries: vec![],
            from_domain: A.into(),
            from_space: split.chat.space,
            space: 4242,
            entry: Some(failover),
            messages_through: 0,
            superseded: Some(pb::Superseded {
                domain: B.into(),
                space: 4242,
                entries: vec![far],
                messages_after: 0,
                refused: None,
            }),
        },
    )
    .await;
    assert_eq!(status, 409);
    assert_eq!(followed_from(c, split.at_c).await.as_deref(), Some(A));
}

/// A hub that its failover's server kept reaching doesn't give way to a
/// member's home telling of a failover to it: neither to a side it passes
/// on naming any domain, nor to its own failover.
#[tokio::test]
async fn a_hub_its_failovers_server_kept_reaching_does_not_give_way() {
    // The hub waits as long as servers do in use before a failover.
    let all = servers(&[A, B, C]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut split = split_conversation(&all).await;
    until("b's follower to ask a about the conversation", || async {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM peer_contact WHERE space = $1 AND domain = $2)",
        )
        .bind(split.chat.space as i64)
        .bind(B)
        .fetch_one(&a.pool)
        .await
        .unwrap()
    })
    .await;
    let log = split.chat.at_a_alice.entries().await.unwrap();
    let failover = bobs_failover_on(&log, log.len() - 1, &split.chat.bob, 4242);
    let notice = |superseded| pb::PeerFailover {
        entries: vec![],
        from_domain: A.into(),
        from_space: split.chat.space,
        space: 4242,
        entry: Some(failover.clone()),
        messages_through: 0,
        superseded,
    };
    let passed_on = pb::Superseded {
        domain: D.into(),
        space: 9,
        entries: vec![failover.clone()],
        messages_after: 0,
        refused: None,
    };
    assert_eq!(tell_from(b, A, notice(Some(passed_on))).await, 409);
    // Its own failover is answered refused, b's follower having asked a
    // about the conversation all along.
    assert_eq!(tell_from(b, A, notice(None)).await, 200);
    assert_eq!(superseded_by(a, split.chat.space).await, None);
    assert_eq!(log_head(a, split.chat.space).await as usize, log.len() - 1);
    let next = split
        .chat
        .at_a_alice
        .entry(&split.chat.alice.identity, invite(b"after"))
        .await;
    split.chat.at_a_alice.submit(next).await.unwrap();
}

/// Servers a, b and c: a keeps a network listing c, which joins it and
/// reaches a only through a link the test cuts; b is in no network.
async fn network_three() -> (Vec<TestServer>, watch::Sender<bool>) {
    use moose_server::config::NetworkConfig;
    use moose_server::network::Invite;
    servers_linking_with(&[A, B, C], &[(C, A)], |i, started, c| {
        c.network_every = Duration::from_millis(500);
        c.network = match i {
            0 => Some(NetworkConfig::Keep([Host::parse(C).unwrap()].into())),
            2 => Some(NetworkConfig::Join(Invite {
                id: started[0].app.server.public(),
                keeper: Host::parse(A).unwrap(),
            })),
            _ => None,
        };
    })
    .await
}

/// The complete copy `server` keeps of conversation `space` hosted at a,
/// once it holds one.
async fn until_copied(server: &TestServer, space: u64) -> u64 {
    let copy = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT id FROM spaces WHERE replica AND copied_at IS NOT NULL
             AND moved_from = $1 AND moved_space = $2",
        )
        .bind(A)
        .bind(space as i64)
        .fetch_optional(&server.pool)
        .await
        .unwrap()
    };
    until("a network copy to be complete", || async {
        copy().await.is_some()
    })
    .await;
    copy().await.unwrap() as u64
}

/// R2 for a member whose home keeps no copy: a conversation that keeps
/// copies on its hub's network peer, and none on members' homes, is read
/// at that peer by a member with no account there once the hub is cut
/// off, and fails over to it.
#[tokio::test]
async fn a_member_reads_a_network_copy_without_an_account_there_and_fails_over_to_it() {
    let (all, cut) = network_three().await;
    let (a, c) = (&all[0], &all[2]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let copies = Change::ReplicaSet(pb::ReplicaSet {
        add: vec![C.into()],
        remove: vec![],
        homes: pb::ReplicaHomes::Off as i32,
    });
    let entry = chat.at_a_alice.entry(&chat.alice.identity, copies).await;
    chat.at_a_alice.submit(entry).await.unwrap();
    let copy = until_copied(c, chat.space).await;
    let head = chat.at_a_alice.head().await.sequence as i64;
    until("the copy to take the whole log", || async {
        log_head(c, copy).await == head
    })
    .await;

    // Bob, at home on b, signs in at c, where he has no account: asked to
    // keep a copy, c names the one it keeps, which he reads.
    let (mut at_c_bob, _) =
        Client::login_with(c, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    let found = keep(&mut at_c_bob, A, chat.space, &chat.root)
        .await
        .unwrap();
    assert_eq!(
        (found.state, found.space),
        (pb::replica_state::State::Ready as i32, copy)
    );
    let ready = at_c_bob.open_space(copy).await.unwrap();
    assert!(ready.member);
    assert_eq!(at_c_bob.entries().await.unwrap().len() as i64, head + 1);
    // Read-only while a is the hub.
    let early = at_c_bob
        .entry(&chat.bob.identity, invite(b"while a is the hub"))
        .await;
    let refused = at_c_bob.submit(early).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoved, "{refused:?}");

    // a is cut off from c; Bob's failover lands there, and he writes.
    cut.send_replace(true);
    until_out_of_reach(c, copy).await;
    let moved = failover_entry(&mut at_c_bob, &chat.bob, C, copy).await;
    at_c_bob.submit(moved).await.unwrap();
    let entry = at_c_bob
        .entry(&chat.bob.identity, invite(b"after the failover"))
        .await;
    at_c_bob.submit(entry).await.unwrap();
}

/// `person`'s report, on the log `client`'s open copy holds, that
/// a.example was out of reach for the last 15 minutes.
async fn own_report(client: &mut Client, person: &Person) -> Signed {
    let state = Community::replay(&client.entries().await.unwrap()).unwrap();
    let at = now();
    sign_reachability(
        &person.identity,
        &state,
        &Host::parse(A).unwrap(),
        at - FAILOVER_AFTER_SECONDS,
        at,
    )
}

async fn leave(client: &mut Client, report: Signed) -> Result<Reply, pb::Error> {
    client
        .request(Request::LeaveReport(pb::LeaveReport {
            report: Some(report),
        }))
        .await
}

/// Record 0005 item 6: within a week of the last move, a failover carrying
/// the reports of most members is taken, though another member's home
/// still reaches the hub. Carol's device, cut off from a though her home
/// reaches it, leaves her report at her home's copy; Bob's home gathers it
/// for his failover.
#[tokio::test]
async fn reports_gathered_from_most_members_exempt_a_failover_within_a_week() {
    let (all, cut) = servers_linking(&[A, B, C, D], &[(B, A)]).await;
    let (a, b, c, d) = (&all[0], &all[1], &all[2], &all[3]);
    let mut moved = moved_to_a(a, d, D).await;
    let carol = Person::new();
    join_by_invite(
        a,
        &mut moved.at_a_alice,
        &moved.chat.alice,
        &carol,
        "carol@c.example",
    )
    .await;
    let (mut at_b_bob, at_b) = kept_at(b, &moved.chat.bob, "bob@b.example", a, &moved).await;
    let (mut at_c_carol, at_c) = kept_at(c, &carol, "carol@c.example", a, &moved).await;

    cut.send_replace(true);
    at_c_carol.open_space(at_c).await.unwrap();
    // Only a member's own report is left.
    let bobs = own_report(&mut at_c_carol, &moved.chat.bob).await;
    let refused = leave(&mut at_c_carol, bobs).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted, "{refused:?}");
    let carols = own_report(&mut at_c_carol, &carol).await;
    leave(&mut at_c_carol, carols.clone()).await.unwrap();

    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    let Reply::GatheredReports(gathered) = at_b_bob
        .request(Request::GatherReports(pb::GatherReports {}))
        .await
        .unwrap()
    else {
        panic!("gathered reports were expected");
    };
    assert_eq!(gathered.reports, vec![carols]);
    let log = at_b_bob.entries().await.unwrap();
    let state = Community::replay(&log).unwrap();
    let mut reports = vec![own_report(&mut at_b_bob, &moved.chat.bob).await];
    reports.extend(gathered.reports);
    let failover = at_b_bob
        .entry(
            &moved.chat.bob.identity,
            Change::HubMove(pb::HubMove {
                space: at_b,
                to_domain: B.into(),
                reason: pb::MoveReason::Failover as i32,
                base_sequence: state.head_sequence,
                reachability: reports,
            }),
        )
        .await;
    at_b_bob.submit(failover).await.unwrap();
    assert_eq!(followed_from(c, at_c).await.as_deref(), Some(A));
}

/// Servers a, b, c and d: a keeps a network listing c and d, which join
/// it; b is in no network.
async fn network_four() -> Vec<TestServer> {
    use moose_server::config::NetworkConfig;
    use moose_server::network::Invite;
    let (all, _) = servers_linking_with(&[A, B, C, D], &[], |i, started, c| {
        c.network_every = Duration::from_millis(500);
        c.network = match i {
            0 => Some(NetworkConfig::Keep(
                [Host::parse(C).unwrap(), Host::parse(D).unwrap()].into(),
            )),
            2 | 3 => Some(NetworkConfig::Join(Invite {
                id: started[0].app.server.public(),
                keeper: Host::parse(A).unwrap(),
            })),
            _ => None,
        };
    })
    .await;
    all
}

/// `person`, homed at `home`, reading the copy `server` keeps of `chat`
/// as a member with no account there.
async fn reading_copy(
    server: &TestServer,
    chat: &Conversation,
    person: &Person,
    home: &str,
) -> Client {
    let (mut client, _) = Client::login_with(server, person, person.document_at(home, 1)).await;
    let found = keep(&mut client, A, chat.space, &chat.root).await.unwrap();
    assert_eq!(found.state, pb::replica_state::State::Ready as i32);
    client.open_space(found.space).await.unwrap();
    client
}

async fn gather(client: &mut Client) -> Vec<Signed> {
    let Reply::GatheredReports(gathered) = client
        .request(Request::GatherReports(pb::GatherReports {}))
        .await
        .unwrap()
    else {
        panic!("gathered reports were expected");
    };
    gathered.reports
}

/// A report left at one network server keeping a copy is gathered at
/// another, which its log names as keeping copies though as no member's
/// home; the other servers are asked once per copy in 30 seconds, however
/// often members gather there.
#[tokio::test]
async fn a_report_left_at_one_keeper_is_gathered_at_another_and_keepers_are_asked_at_most_twice_a_minute()
 {
    let all = network_four().await;
    let (a, c, d) = (&all[0], &all[2], &all[3]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let copies = Change::ReplicaSet(pb::ReplicaSet {
        add: vec![C.into(), D.into()],
        remove: vec![],
        homes: pb::ReplicaHomes::Off as i32,
    });
    let entry = chat.at_a_alice.entry(&chat.alice.identity, copies).await;
    chat.at_a_alice.submit(entry).await.unwrap();
    let head = chat.at_a_alice.head().await.sequence as i64;
    for server in [c, d] {
        let copy = until_copied(server, chat.space).await;
        until("the copy to take the whole log", || async {
            log_head(server, copy).await == head
        })
        .await;
    }

    let (bob, alice) = (&chat.bob, &chat.alice);
    let mut at_d_bob = reading_copy(d, &chat, bob, "bob@b.example").await;
    let bobs = own_report(&mut at_d_bob, bob).await;
    leave(&mut at_d_bob, bobs.clone()).await.unwrap();
    let mut at_c_bob = reading_copy(c, &chat, bob, "bob@b.example").await;
    assert_eq!(gather(&mut at_c_bob).await, vec![bobs.clone()]);

    // Alice's report, left at d since, isn't asked for again yet.
    let mut at_d_alice = reading_copy(d, &chat, alice, "alice@a.example").await;
    let alices = own_report(&mut at_d_alice, alice).await;
    leave(&mut at_d_alice, alices).await.unwrap();
    assert_eq!(gather(&mut at_c_bob).await, vec![bobs]);
}

// -- Communities (S14) --------------------------------------------------------

/// Servers `domains`, the first keeping a network listing the others,
/// which join it; each `(from, to)` of `links` reaches `to` only through a
/// link the test cuts.
async fn community_network(
    domains: &[&str],
    links: &[(&str, &str)],
) -> (Vec<TestServer>, watch::Sender<bool>) {
    community_network_with(domains, links, |_| {}).await
}

/// As [`community_network`], each server further set by `more`.
async fn community_network_with(
    domains: &[&str],
    links: &[(&str, &str)],
    more: impl Fn(&mut Config),
) -> (Vec<TestServer>, watch::Sender<bool>) {
    use moose_server::config::NetworkConfig;
    use moose_server::network::Invite;
    let listed: std::collections::BTreeSet<Host> = domains[1..]
        .iter()
        .map(|d| Host::parse(d).unwrap())
        .collect();
    servers_linking_with(domains, links, |i, started, c| {
        c.network_every = Duration::from_millis(500);
        c.network = Some(if i == 0 {
            NetworkConfig::Keep(listed.clone())
        } else {
            NetworkConfig::Join(Invite {
                id: started[0].app.server.public(),
                keeper: Host::parse(A).unwrap(),
            })
        });
        more(c);
    })
    .await
}

/// A community the owner, at home on a, founded there, with a text
/// channel; the owner's connection to it.
async fn community_on_a(a: &TestServer, owner: &Person) -> Client {
    let document = owner.document_at("owner@a.example", 1);
    let (mut client, _) = Client::login_with(a, owner, document.clone()).await;
    let found = sign_entry(
        &owner.identity,
        0,
        None,
        now(),
        Change::Found(pb::Found {
            name: "Friends".into(),
            owner_document: Some(document),
            ..Default::default()
        }),
    );
    client
        .submit_with_token(found, a.claim_token.as_ref().unwrap())
        .await
        .unwrap();
    let text = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "chat".into(),
        ..Default::default()
    });
    let entry = client.entry(&owner.identity, text).await;
    client.submit(entry).await.unwrap();
    client
}

/// `person`, at `address`, joins the community on a by an invite made
/// for them; their connection to it.
async fn joins_community(
    a: &TestServer,
    owner_client: &mut Client,
    owner: &Person,
    person: &Person,
    address: &str,
) -> Client {
    let code = person.id().as_bytes()[..8].to_vec();
    let entry = owner_client
        .entry(&owner.identity, invite_for(&code, person))
        .await;
    owner_client.submit(entry).await.unwrap();
    let document = person.document_at(address, 1);
    let (mut client, _) = Client::login_with(a, person, document.clone()).await;
    let joined = Change::Join(pb::Join {
        invite_code: code,
        identity_document: Some(document),
        ..Default::default()
    });
    let entry = client.entry(&person.identity, joined).await;
    client.submit(entry).await.unwrap();
    client
}

/// Names `servers` to keep copies of the community `client` has open.
async fn keep_community_on(client: &mut Client, owner: &Person, servers: &[&str]) {
    let change = Change::ReplicaSet(pb::ReplicaSet {
        add: servers.iter().map(|d| d.to_string()).collect(),
        remove: vec![],
        homes: pb::ReplicaHomes::Off as i32,
    });
    let entry = client.entry(&owner.identity, change).await;
    client.submit(entry).await.unwrap();
}

/// The complete copy `server` keeps of the one space it copies from `hub`.
async fn copy_following(server: &TestServer, hub: &str) -> Option<u64> {
    sqlx::query_scalar::<_, i64>(
        "SELECT id FROM spaces WHERE replica AND copied_at IS NOT NULL AND moved_from = $1",
    )
    .bind(hub)
    .fetch_optional(&server.pool)
    .await
    .unwrap()
    .map(|id| id as u64)
}

/// The side of a split that won against `server`'s own community.
async fn founding_superseded_by(server: &TestServer) -> Option<pb::Superseded> {
    let side: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT superseded FROM founding_superseded WHERE space = 0")
            .fetch_optional(&server.pool)
            .await
            .unwrap();
    side.map(|s| pb::Superseded::decode(s.as_slice()).unwrap())
}

/// A hub from before 0.15 says who sent what carries keys in a community: a
/// copy keeps that of none, and of every text.
#[tokio::test]
async fn a_copy_of_a_community_keeps_no_sender_of_its_control_messages() {
    let (all, _cut) = community_network(&[A, B], &[]).await;
    let (a, b) = (&all[0], &all[1]);
    let owner = Person::new();
    let mut at_a = community_on_a(a, &owner).await;
    let channel = at_a.head().await.sequence;
    for (id, device, control) in [(101i64, 1u8, true), (102, 2, true), (103, 1, false)] {
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control, send_id)
             VALUES ($1, 0, $2, $3, 0, '\\x01', $4, $5, $6)",
        )
        .bind(id)
        .bind(channel as i64)
        .bind(vec![device; 32])
        .bind(now() as i64)
        .bind(control)
        .bind(vec![if control { 7u8 } else { 8 }; 16])
        .execute(&a.pool)
        .await
        .unwrap();
    }
    keep_community_on(&mut at_a, &owner, &[B]).await;
    let copy = until_copied(b, 0).await;
    let kept: Vec<(i64, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT id, sender_device, send_id FROM messages WHERE space = $1 ORDER BY id",
    )
    .bind(copy as i64)
    .fetch_all(&b.pool)
    .await
    .unwrap();
    let control = |device: u8| {
        let all = [b"moose.v1 control-send-id", &[7; 16][..], &[device; 32]].concat();
        <sha2::Sha256 as sha2::Digest>::digest(all)[..16].to_vec()
    };
    assert_eq!(
        kept,
        [
            (101, vec![], control(1)),
            (102, vec![], control(2)),
            (103, vec![1; 32], vec![8; 16])
        ]
    );
}

/// R2 for communities: a community whose server is cut off from the
/// network servers keeping its copies fails over to one by an admin's
/// move; the other copy follows it there, and once the link is back the
/// community's server, which kicked a member meanwhile, gives way to it:
/// it refuses writes naming the new hub and tells its members, and the new
/// hub holds the kicked member out until a member carries the kick over.
#[tokio::test]
async fn a_community_cut_off_from_its_server_fails_over_to_a_network_copy_and_members_follow() {
    let (all, cut) = community_network(&[A, B, C], &[(B, A), (C, A)]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let owner = Person::new();
    let mut at_a_owner = community_on_a(a, &owner).await;
    let (bob, carol) = (Person::new(), Person::new());
    joins_community(a, &mut at_a_owner, &owner, &bob, "bob@home.example").await;
    joins_community(a, &mut at_a_owner, &owner, &carol, "carol@home.example").await;
    let role = Change::CreateRole(pb::CreateRole {
        name: "Admin".into(),
        permissions: moose_core::permissions::Permissions::MANAGE_SERVER.0,
        ..Default::default()
    });
    let entry = at_a_owner.entry(&owner.identity, role).await;
    let admin = at_a_owner.submit(entry).await.unwrap().sequence;
    let roles = Change::SetMemberRoles(pb::SetMemberRoles {
        member: bob.id().to_vec(),
        roles: vec![admin],
    });
    let entry = at_a_owner.entry(&owner.identity, roles).await;
    at_a_owner.submit(entry).await.unwrap();
    keep_community_on(&mut at_a_owner, &owner, &[B, C]).await;
    let (at_b, at_c) = (until_copied(b, 0).await, until_copied(c, 0).await);
    let head = at_a_owner.head().await.sequence as i64;
    for (server, id) in [(b, at_b), (c, at_c)] {
        until("a copy to take the whole log", || async {
            log_head(server, id).await == head
        })
        .await;
    }

    cut.send_replace(true);
    // Meanwhile, on the community's server, the owner kicks Carol.
    let kicked = at_a_owner.entry(&owner.identity, kick(&carol)).await;
    at_a_owner.submit(kicked.clone()).await.unwrap();

    // Bob, an admin, signs in at b, where he has no account, and fails the
    // community over to its copy there once b found a out of reach: his
    // report alone, so it counts against the weekly limit, which a
    // community that never moved is within.
    let (mut at_b_bob, _) =
        Client::login_with(b, &bob, bob.document_at("bob@home.example", 1)).await;
    assert!(at_b_bob.open_space(at_b).await.unwrap().member);
    until_out_of_reach(b, at_b).await;
    let moved = failover_entry(&mut at_b_bob, &bob, B, at_b).await;
    at_b_bob.submit(moved.clone()).await.unwrap();
    let after = at_b_bob
        .entry(&bob.identity, invite_for(b"after", &Person::new()))
        .await;
    at_b_bob.submit(after.clone()).await.unwrap();

    // The owner offers it to Bob there. It could still go back to a, where
    // it is the owner's, so he can't accept yet.
    let (mut at_b_owner, _) =
        Client::login_with(b, &owner, owner.document_at("owner@a.example", 1)).await;
    assert!(at_b_owner.open_space(at_b).await.unwrap().member);
    let state = Community::replay(&at_b_owner.entries().await.unwrap()).unwrap();
    let offer = Change::SetCommunity(state.offer(&owner.recovery, &bob.id()).unwrap());
    let offered = at_b_owner.entry(&owner.identity, offer).await;
    at_b_owner.submit(offered.clone()).await.unwrap();
    let from = owner.id().to_vec();
    let accept = Change::TakeOver(pb::TakeOver { from });
    let early = at_b_bob.entry(&bob.identity, accept.clone()).await;
    let refused = at_b_bob.submit(early).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    assert!(
        refused.message.contains("could still go back"),
        "{refused:?}"
    );

    // c, which a doesn't reach either, follows b with the copy it kept,
    // and makes no second one of b's listing.
    until(
        "c's only copy to follow the new hub and take the failover",
        || async {
            let copies: i64 = sqlx::query_scalar("SELECT count(*) FROM spaces WHERE replica")
                .fetch_one(&c.pool)
                .await
                .unwrap();
            match copy_following(c, B).await {
                Some(copy) => copies == 1 && log_head(c, copy).await == log_head(b, at_b).await,
                None => false,
            }
        },
    )
    .await;

    // The link is back: the community's server learns of the failover,
    // which wins against its kick, since Bob still may manage the server
    // there.
    cut.send_replace(false);
    tell_now(b).await;
    until("the community's server to give way", || async {
        founding_superseded_by(a).await.is_some()
    })
    .await;
    let side = founding_superseded_by(a).await.unwrap();
    assert_eq!((side.domain.as_str(), side.space), (B, at_b));
    let told = at_a_owner
        .event_where(|e| match e {
            pb::event::Event::Superseded(s) => Some(s),
            _ => None,
        })
        .await;
    assert_eq!((told.domain.as_str(), told.space), (B, at_b));
    // With what was done at b by the time it could tell.
    assert_eq!(told.entries, vec![moved, after, offered]);
    let late = at_a_owner.entry(&owner.identity, invite(b"late")).await;
    let refused = at_a_owner.submit(late).await.unwrap_err();
    assert_eq!(
        (
            code(&refused),
            refused.moved_domain.as_str(),
            refused.moved_space
        ),
        (ErrorCode::SpaceMoved, B, at_b),
        "{refused:?}"
    );
    let (_, ready) = Client::login_with(a, &owner, owner.document_at("owner@a.example", 1)).await;
    let ready = ready.unwrap();
    assert_eq!(ready.superseded.map(|s| s.domain).as_deref(), Some(B));

    // b holds Carol out until a member carries the kick over.
    until("the new hub to hold the old hub's side", || async {
        holds_lost_side(b, at_b).await
    })
    .await;
    let (mut at_b_carol, _) =
        Client::login_with(b, &carol, carol.document_at("carol@home.example", 1)).await;
    assert!(!at_b_carol.open_space(at_b).await.unwrap().member);
    let (mut at_b_owner, _) =
        Client::login_with(b, &owner, owner.document_at("owner@a.example", 1)).await;
    let ready = at_b_owner.open_space(at_b).await.unwrap();
    assert!(ready.member);
    assert_eq!(
        ready.lost_branch.map(|l| l.entries),
        Some(vec![kicked.clone()])
    );
    let carried = at_b_owner
        .entry(
            &owner.identity,
            Change::LostBranch(pb::LostBranch {
                entries: vec![kicked],
            }),
        )
        .await;
    // Also a week later, as b has it from a since before that.
    a_week_on(b).await;
    at_b_owner.submit(carried).await.unwrap();
    let state = Community::replay(&at_b_owner.entries().await.unwrap()).unwrap();
    assert!(state.is_member(&bob.id()) && !state.is_member(&carol.id()));
    // Nor does c copy the log a listed before it learned of the failover.
    let copies: i64 = sqlx::query_scalar("SELECT count(*) FROM spaces WHERE replica")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!((copies, copy_following(c, B).await.is_some()), (1, true));

    // Every server answered, so Bob can become its owner now.
    until("every notice of the failover to be answered", || async {
        sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM failover_notices)")
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    let entry = at_b_bob.entry(&bob.identity, accept).await;
    at_b_bob.submit(entry).await.unwrap();

    // A week later it can go back to the server it began on, which keeps a
    // copy again, beside what it was there.
    keep_community_on(&mut at_b_bob, &bob, &[A]).await;
    let head = log_head(b, at_b).await;
    until("a to keep a whole copy again", || async {
        match copy_following(a, B).await {
            Some(copy) => log_head(a, copy).await == head,
            None => false,
        }
    })
    .await;
    let back = copy_following(a, B).await.unwrap();
    sqlx::query(
        "UPDATE governance_log SET appended_at = appended_at - interval '8 days' WHERE space = $1",
    )
    .bind(at_b as i64)
    .execute(&b.pool)
    .await
    .unwrap();
    let moved = at_b_bob
        .entry(
            &bob.identity,
            Change::HubMove(pb::HubMove {
                space: back,
                to_domain: A.into(),
                reason: pb::MoveReason::Manual as i32,
                base_sequence: head as u64,
                reachability: vec![],
            }),
        )
        .await;
    at_b_bob.submit(moved).await.unwrap();
    until("a to serve it again", || async {
        sqlx::query_scalar::<_, bool>("SELECT landed AND NOT replica FROM spaces WHERE id = $1")
            .bind(back as i64)
            .fetch_one(&a.pool)
            .await
            .unwrap()
    })
    .await;
    let (mut back_owner, _) =
        Client::login_with(a, &owner, owner.document_at("owner@a.example", 1)).await;
    assert!(back_owner.open_space(back).await.unwrap().member);
    let (mut back_bob, _) =
        Client::login_with(a, &bob, bob.document_at("bob@home.example", 1)).await;
    assert!(back_bob.open_space(back).await.unwrap().member);
    let entry = back_bob.entry(&bob.identity, kick(&owner)).await;
    back_bob.submit(entry).await.unwrap();
}

/// Within a week of a community's last move, a failover is taken while
/// every other server keeping its copy is out of reach of its hub too:
/// those servers are asked, not members' homes (the owner's, a, which
/// keeps no copy, would refuse).
#[tokio::test]
async fn a_community_that_moved_this_week_fails_over_while_every_other_copy_is_out_of_reach() {
    let (all, cut) = community_network(&[A, B, C, D], &[(C, B), (D, B)]).await;
    let (a, b, c, d) = (&all[0], &all[1], &all[2], &all[3]);
    let owner = Person::new();
    let mut at_a_owner = community_on_a(a, &owner).await;
    // Two members at home on a who report nothing: the owner's report
    // alone doesn't exempt the failover from the weekly limit, and a,
    // which keeps no copy, would answer for their homes that it doesn't
    // find b out of reach.
    for name in ["dave", "erin"] {
        let address = format!("{name}@a.example");
        joins_community(a, &mut at_a_owner, &owner, &Person::new(), &address).await;
    }
    keep_community_on(&mut at_a_owner, &owner, &[B, C, D]).await;
    let at_b = until_copied(b, 0).await;
    let head = at_a_owner.head().await.sequence;
    let entry = at_a_owner
        .entry(
            &owner.identity,
            Change::HubMove(pb::HubMove {
                space: at_b,
                to_domain: B.into(),
                reason: pb::MoveReason::Manual as i32,
                base_sequence: head,
                reachability: vec![],
            }),
        )
        .await;
    at_a_owner.submit(entry).await.unwrap();
    until("b's copy to land as the hub", || async {
        sqlx::query_scalar::<_, bool>("SELECT landed AND NOT replica FROM spaces WHERE id = $1")
            .bind(at_b as i64)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    let head = log_head(b, at_b).await;
    until("c and d to keep copies from b holding the move", || async {
        for server in [c, d] {
            match copy_following(server, B).await {
                Some(copy) if log_head(server, copy).await == head => {}
                _ => return false,
            }
        }
        true
    })
    .await;
    let at_c = copy_following(c, B).await.unwrap();
    let at_d = copy_following(d, B).await.unwrap();

    cut.send_replace(true);
    until_out_of_reach(c, at_c).await;
    until_out_of_reach(d, at_d).await;
    let (mut at_c_owner, _) =
        Client::login_with(c, &owner, owner.document_at("owner@a.example", 1)).await;
    assert!(at_c_owner.open_space(at_c).await.unwrap().member);
    let moved = failover_entry_naming(&mut at_c_owner, &owner, C, at_c, B).await;
    at_c_owner.submit(moved).await.unwrap();
    let after = at_c_owner
        .entry(&owner.identity, invite_for(b"after", &Person::new()))
        .await;
    at_c_owner.submit(after).await.unwrap();
}

/// The founding server, as a community's old hub, refuses a failover of
/// its space 0 whose new server kept asking it about the community, as an
/// old hub of a numbered space does: that server took it on the premise
/// that it couldn't reach the founding server.
#[tokio::test]
async fn a_founding_server_refuses_a_failover_whose_server_kept_reaching_it() {
    // Servers wait as long as they do in use before a failover.
    let (all, _cut) = community_network_with(&[A, B], &[], |c| {
        c.failover_after = Duration::from_secs(FAILOVER_AFTER_SECONDS);
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let owner = Person::new();
    let mut at_a_owner = community_on_a(a, &owner).await;
    keep_community_on(&mut at_a_owner, &owner, &[B]).await;
    let at_b = until_copied(b, 0).await;
    // An entry b's copy takes only by its follower asking a about the
    // community.
    let entry = at_a_owner
        .entry(&owner.identity, invite_for(b"asked", &Person::new()))
        .await;
    let head = at_a_owner.submit(entry).await.unwrap().sequence as i64;
    until("b's follower to take the next entry from a", || async {
        log_head(b, at_b).await == head
    })
    .await;

    let log = at_a_owner.entries().await.unwrap();
    let failover = bobs_failover_on(&log, log.len() - 1, &owner, at_b);
    let notice = pb::PeerFailover {
        entries: vec![],
        from_domain: A.into(),
        from_space: 0,
        space: at_b,
        entry: Some(failover),
        messages_through: 0,
        superseded: None,
    };
    assert_eq!(tell_from(b, A, notice).await, 200);
    assert!(founding_superseded_by(a).await.is_none());
    assert_eq!(log_head(a, 0).await, head);
    let next = at_a_owner
        .entry(&owner.identity, invite_for(b"after", &Person::new()))
        .await;
    at_a_owner.submit(next).await.unwrap();
}

/// A conversation taken over by a replica that lacked a file has it from
/// the old hub once that answers again, which keeps it for a week.
#[tokio::test]
async fn a_replica_that_took_over_lacking_a_file_has_it_from_the_old_hub_once_back() {
    let (all, cut) = three().await;
    let (a, b) = (&all[0], &all[1]);
    let Split {
        chat,
        mut at_b_bob,
        at_b,
        ..
    } = split_conversation(&all).await;
    sqlx::query("UPDATE media_usage SET bytes = 1::bigint << 50")
        .execute(&b.pool)
        .await
        .unwrap();
    stored_file(a, chat.space).await;
    until("the replica's later messages", || async {
        sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM messages WHERE id > 100)")
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    cut.send_replace(true);
    until_out_of_reach(b, at_b).await;
    at_b_bob.open_space(at_b).await.unwrap();
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved).await.unwrap();
    // Its sweep leaves what is still to be fetched.
    b.app.media.sweep(now()).await.unwrap();
    assert!(!file_of(b).exists());

    sqlx::query("UPDATE media_usage SET bytes = 0")
        .execute(&b.pool)
        .await
        .unwrap();
    cut.send_replace(false);
    assert!(!tell_until_answered(b, at_b, A).await);
    moose_server::moves::fetch_lacking(&b.app).await.unwrap();
    assert_eq!(holds_file(b).await, Some((at_b, Some(100))));
}

/// A failover notice from a server the conversation's log never named is
/// refused before the log is read: it is made unreadable here, so reading it
/// would fail.
#[tokio::test]
async fn a_failover_notice_from_a_server_the_log_never_named_reads_no_log() {
    let all = servers(&[A, B, C]).await;
    let (a, c) = (&all[0], &all[2]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let head = chat.at_a_alice.head().await;
    let failover = sign_entry(
        &chat.bob.identity,
        head.sequence + 1,
        Some(head.hash.try_into().unwrap()),
        now(),
        Change::HubMove(pb::HubMove {
            space: 9,
            to_domain: C.into(),
            reason: pb::MoveReason::Failover as i32,
            base_sequence: head.sequence,
            reachability: vec![],
        }),
    );
    let notice = pb::PeerFailover {
        entries: vec![],
        from_domain: A.into(),
        from_space: chat.space,
        space: 9,
        entry: Some(failover),
        messages_through: 0,
        superseded: None,
    };
    sqlx::query("UPDATE governance_log SET entry = '\\x00' WHERE space = $1 AND sequence = 1")
        .bind(chat.space as i64)
        .execute(&a.pool)
        .await
        .unwrap();
    assert_eq!(tell_from(c, A, notice).await, 404);
}

/// Nor is a failover taken from a server the log names only since the entry
/// the failover builds on.
#[tokio::test]
async fn a_failover_from_a_server_named_only_since_its_split_is_refused() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let log = chat.at_a_alice.entries().await.unwrap();
    // Entry 1 made the channel; Bob, at home at b, joined later.
    let notice = pb::PeerFailover {
        entries: vec![],
        from_domain: A.into(),
        from_space: chat.space,
        space: 4242,
        entry: Some(failover_at(&log, 1, &chat.alice, 4242, now())),
        messages_through: 0,
        superseded: None,
    };
    assert_eq!(tell_from(b, A, notice).await, 404);
}

/// A notice that can't be noted as sent holds up none of the others due.
#[tokio::test]
async fn one_failover_notice_that_fails_holds_up_no_other() {
    let all = servers(&[A]).await;
    let a = &all[0];
    let chat = conversation(a, pb::SpaceKind::Group).await;
    for sql in [
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql
         AS $$ BEGIN RAISE EXCEPTION 'refused'; END $$",
        "CREATE TRIGGER refuse BEFORE DELETE ON failover_notices
         FOR EACH ROW WHEN (OLD.domain LIKE 'stuck%') EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(sql).execute(&a.pool).await.unwrap();
    }
    // Nothing is left to tell of a conversation that didn't fail over, so
    // each is only deleted. The one that can be is stored last, as a round
    // takes them in the order they are stored.
    sqlx::query(
        "INSERT INTO failover_notices (space, domain, next_at)
         SELECT $1, d, now() - interval '1 hour' * n
         FROM unnest(ARRAY['stuck1.example', 'stuck2.example', 'stuck3.example', 'due.example'])
              WITH ORDINALITY AS t (d, n)",
    )
    .bind(chat.space as i64)
    .execute(&a.pool)
    .await
    .unwrap();
    until("the notice that can be noted", || async {
        let left: Vec<String> = sqlx::query_scalar(
            "SELECT domain FROM failover_notices WHERE domain NOT LIKE 'stuck%'",
        )
        .fetch_all(&a.pool)
        .await
        .unwrap();
        left.is_empty()
    })
    .await;
}

/// Where the old server stays away, the community can be handed over a week
/// after it was taken over, and a refusal that comes later still takes back
/// neither that nor whatever else happened since.
#[tokio::test]
async fn a_community_whose_old_server_stays_away_can_be_handed_over_for_good() {
    let (all, cut) = community_network(&[A, B], &[(B, A)]).await;
    let (a, b) = (&all[0], &all[1]);
    let (owner, bob) = (Person::new(), Person::new());
    let mut at_a_owner = community_on_a(a, &owner).await;
    joins_community(a, &mut at_a_owner, &owner, &bob, "bob@home.example").await;
    keep_community_on(&mut at_a_owner, &owner, &[B]).await;
    let at_b = until_copied(b, 0).await;
    let head = at_a_owner.head().await.sequence as i64;
    until("b's copy to take the whole log", || async {
        log_head(b, at_b).await == head
    })
    .await;

    cut.send_replace(true);
    // The owner writes to a meanwhile, so a will refuse their failover.
    let wrote = at_a_owner
        .entry(&owner.identity, invite_for(b"on a", &Person::new()))
        .await;
    at_a_owner.submit(wrote).await.unwrap();
    let (mut at_b_owner, _) =
        Client::login_with(b, &owner, owner.document_at("owner@a.example", 1)).await;
    at_b_owner.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    let moved = failover_entry(&mut at_b_owner, &owner, B, at_b).await;
    at_b_owner.submit(moved).await.unwrap();
    let state = Community::replay(&at_b_owner.entries().await.unwrap()).unwrap();
    let offer = Change::SetCommunity(state.offer(&owner.recovery, &bob.id()).unwrap());
    let entry = at_b_owner.entry(&owner.identity, offer).await;
    at_b_owner.submit(entry).await.unwrap();

    let (mut at_b_bob, _) =
        Client::login_with(b, &bob, bob.document_at("bob@home.example", 1)).await;
    at_b_bob.open_space(at_b).await.unwrap();
    let from = owner.id().to_vec();
    let accept = Change::TakeOver(pb::TakeOver { from });
    let entry = at_b_bob.entry(&bob.identity, accept.clone()).await;
    let refused = at_b_bob.submit(entry).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    a_week_on(b).await;
    let entry = at_b_bob.entry(&bob.identity, accept).await;
    at_b_bob.submit(entry).await.unwrap();

    cut.send_replace(false);
    tell_now(b).await;
    tokio::time::sleep(moose_server::failover::TELL_EVERY + Duration::from_secs(2)).await;
    assert_eq!(superseded_by(b, at_b).await, None);
    let entry = at_b_bob
        .entry(&bob.identity, invite_for(b"on b", &Person::new()))
        .await;
    at_b_bob.submit(entry).await.unwrap();
}

/// A hub takes no failover dated past what a device's clock may be ahead:
/// contact and writes since would count as before it. Nothing else is
/// wrong with it: the same one dated now is taken.
#[tokio::test]
async fn a_hub_takes_no_failover_signed_in_its_future() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let log = chat.at_a_alice.entries().await.unwrap();
    let head = log.len() - 1;
    for (ahead, refused) in [(600, true), (0, false)] {
        let failover = failover_at(&log, head, &chat.bob, 4242, now() + ahead);
        let notice = pb::PeerFailover {
            entries: vec![],
            from_domain: A.into(),
            from_space: chat.space,
            space: 4242,
            entry: Some(failover),
            messages_through: 0,
            superseded: None,
        };
        let (status, answer) = answer_to(b, A, notice).await;
        assert_eq!(status, 200);
        let answer = pb::PeerFailoverAnswer::decode(answer.as_slice()).unwrap();
        assert_eq!(answer.refused, refused, "dated {ahead} seconds ahead");
        let taken = usize::from(!refused);
        assert_eq!(log_head(a, chat.space).await as usize, head + taken);
    }
}

/// A private server's Caddy answers 404 with nothing in it to whoever comes
/// without its door: such a server isn't taken to hold no copy.
#[tokio::test]
async fn a_server_that_doesnt_say_it_holds_no_copy_is_told_of_a_failover_again() {
    let (mut all, cut) = three().await;
    let Split {
        chat,
        mut at_b_bob,
        at_b,
        ..
    } = split_conversation(&all).await;
    cut.send_replace(true);
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(&all[1], at_b).await;
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved).await.unwrap();

    let moose = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let says = moose.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = axum::Router::new().fallback(move || {
        let body = if says.load(std::sync::atomic::Ordering::SeqCst) {
            r#"{"code":"PEER_NOT_NAMED","message":"No.","reference":"r"}"#
        } else {
            ""
        };
        std::future::ready((axum::http::StatusCode::NOT_FOUND, body))
    });
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let far = Host::parse("far.example").unwrap();
    let b = all.remove(1);
    let b = b
        .restart_with(|c| {
            c.peer_origins.insert(far, origin.parse().unwrap());
        })
        .await;
    sqlx::query("INSERT INTO failover_notices (space, domain) VALUES ($1, 'far.example')")
        .bind(at_b as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    assert!(
        tell_until_answered(&b, at_b, "far.example").await,
        "an answer that isn't Moose's was taken for one"
    );
    moose.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(!tell_until_answered(&b, at_b, "far.example").await);
}

/// A community taken over at b while a was cut off, by Bob, an admin.
struct Taken {
    owner: Person,
    bob: Person,
    /// A member who may remove others, and one who may nothing.
    carol: Person,
    dave: Person,
    at_a_owner: Client,
    at_a_carol: Client,
    at_b_bob: Client,
    at_b: u64,
    /// The entries on a as `keep` were named to keep copies, and the
    /// failover.
    named_at: usize,
    failover: Signed,
}

/// A community on `a`, taken over at the first of `keep`, which all hold a
/// copy of it, once `cut` has a out of their reach.
async fn taken_over(a: &TestServer, keep: &[&TestServer], cut: &watch::Sender<bool>) -> Taken {
    use moose_core::permissions::Permissions;
    let (owner, bob, carol, dave) = (Person::new(), Person::new(), Person::new(), Person::new());
    let mut at_a_owner = community_on_a(a, &owner).await;
    joins_community(a, &mut at_a_owner, &owner, &bob, "bob@home.example").await;
    let at_a_carol =
        joins_community(a, &mut at_a_owner, &owner, &carol, "carol@home.example").await;
    joins_community(a, &mut at_a_owner, &owner, &dave, "dave@home.example").await;
    for (who, permissions) in [
        (&bob, Permissions::MANAGE_SERVER),
        (&carol, Permissions::KICK_MEMBERS),
    ] {
        let role = Change::CreateRole(pb::CreateRole {
            name: "Role".into(),
            permissions: permissions.0,
            ..Default::default()
        });
        let entry = at_a_owner.entry(&owner.identity, role).await;
        let role = at_a_owner.submit(entry).await.unwrap().sequence;
        let roles = Change::SetMemberRoles(pb::SetMemberRoles {
            member: who.id().to_vec(),
            roles: vec![role],
        });
        let entry = at_a_owner.entry(&owner.identity, roles).await;
        at_a_owner.submit(entry).await.unwrap();
    }
    let names: Vec<String> = keep
        .iter()
        .map(|s| s.app.config.domain.to_string())
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    keep_community_on(&mut at_a_owner, &owner, &names).await;
    let named_at = at_a_owner.head().await.sequence as usize;
    // Every one of them: a copy only begun when a is cut off asks a for the
    // rest for 10 minutes, before it is made again from b.
    let mut copies = Vec::new();
    for server in keep {
        let copy = until_copied(server, 0).await;
        until("a copy to take the whole log", || async {
            log_head(server, copy).await == named_at as i64
        })
        .await;
        copies.push(copy);
    }
    let (b, at_b) = (keep[0], copies[0]);
    // As b reads it each hour.
    sqlx::query("INSERT INTO peers (domain, server_key, read_at) VALUES ($1, $2, now())")
        .bind(A)
        .bind(a.app.server.public().as_bytes().as_slice())
        .execute(&b.pool)
        .await
        .unwrap();
    cut.send_replace(true);
    let (mut at_b_bob, _) =
        Client::login_with(b, &bob, bob.document_at("bob@home.example", 1)).await;
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(b, at_b).await;
    let failover = failover_entry(&mut at_b_bob, &bob, B, at_b).await;
    at_b_bob.submit(failover.clone()).await.unwrap();
    Taken {
        owner,
        bob,
        carol,
        dave,
        at_a_owner,
        at_a_carol,
        at_b_bob,
        at_b,
        named_at,
        failover,
    }
}

/// The copy of the community at `server` that follows `hub`, once it holds
/// `head`.
async fn until_following(server: &TestServer, hub: &str, head: i64) -> u64 {
    until("a copy to follow the new hub", || async {
        match copy_following(server, hub).await {
            Some(copy) => log_head(server, copy).await == head,
            None => false,
        }
    })
    .await;
    copy_following(server, hub).await.unwrap()
}

/// More than a week after a takeover the old server, back with a side that
/// would have won before, is told nothing and takes nothing back: both go
/// on, and the new server's owner is told until it was gone again for days.
#[tokio::test]
async fn an_old_server_back_after_a_week_undoes_no_takeover() {
    let (mut all, cut) = community_network(&[A, B, C], &[(B, A), (C, A)]).await;
    let c = all.pop().unwrap();
    let (a, b) = (&all[0], &all[1]);
    let mut t = taken_over(a, &[b, &c], &cut).await;
    sqlx::query("UPDATE failover_notices SET server_key = $1 WHERE domain = $2")
        .bind(c.app.server.public().as_bytes().as_slice())
        .bind(C)
        .execute(&b.pool)
        .await
        .unwrap();
    c.stop().await;
    let kicked = t.at_a_owner.entry(&t.owner.identity, kick(&t.bob)).await;
    t.at_a_owner.submit(kicked).await.unwrap();
    // It would refuse the takeover, too, as b reached it since.
    sqlx::query(
        "INSERT INTO founding_contact (space, domain, started_at, last_at)
         VALUES (0, $1, now(), now() + interval '10 minutes')",
    )
    .bind(B)
    .execute(&a.pool)
    .await
    .unwrap();
    // One whose stored log is damaged is in nobody's way.
    for sql in [
        "INSERT INTO spaces (id, creator, kind, moved_from) VALUES (9, sha256('9'), 1, $1)",
        "INSERT INTO failover_notices (space, domain, server_key) VALUES (9, $1, sha256('9'))",
    ] {
        sqlx::query(sql)
            .bind("gone.example")
            .execute(&b.pool)
            .await
            .unwrap();
    }
    assert!(b.app.spaces.lookup(9).await.is_err());
    a_week_on(b).await;
    assert_eq!(looked(b, A).await, Some(false));
    assert!(told_owner(b).await.is_empty());
    cut.send_replace(false);
    tell_now(b).await;
    tokio::time::sleep(moose_server::failover::TELL_EVERY + Duration::from_secs(2)).await;
    assert_eq!(superseded_by(b, t.at_b).await, None);
    assert!(founding_superseded_by(a).await.is_none());
    let entry = t
        .at_b_bob
        .entry(&t.bob.identity, invite_for(b"on b", &Person::new()))
        .await;
    t.at_b_bob.submit(entry).await.unwrap();
    assert_eq!(looked(b, A).await, Some(true));
    assert_eq!(told_owner(b).await, [(A.to_string(), t.at_b)]);
    // Those that keep a's copies are looked for no more.
    assert_eq!(looked(b, C).await, None);
    cut.send_replace(true);
    sqlx::query("UPDATE failover_notices SET back_at = back_at - interval '4 days'")
        .execute(&b.pool)
        .await
        .unwrap();
    assert!(looked(b, A).await.is_some());
    assert!(told_owner(b).await.is_empty());
}

/// More than a week after a takeover nobody is removed at the new server by
/// what happened at the old one, as a member's app would carry it over.
#[tokio::test]
async fn somebody_removed_since_a_takeover_removes_nobody_through_the_old_server() {
    let (all, cut) = community_network(&[A, B], &[(B, A)]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut t = taken_over(a, &[b], &cut).await;
    let (mut at_b_owner, _) =
        Client::login_with(b, &t.owner, t.owner.document_at("owner@a.example", 1)).await;
    at_b_owner.open_space(t.at_b).await.unwrap();
    let entry = at_b_owner.entry(&t.owner.identity, kick(&t.carol)).await;
    at_b_owner.submit(entry).await.unwrap();
    a_week_on(b).await;
    let kicked = t.at_a_carol.entry(&t.carol.identity, kick(&t.dave)).await;
    t.at_a_carol.submit(kicked.clone()).await.unwrap();
    cut.send_replace(false);
    let carried = Change::LostBranch(pb::LostBranch {
        entries: vec![kicked],
    });
    let entry = t.at_b_bob.entry(&t.bob.identity, carried).await;
    let refused = t.at_b_bob.submit(entry.clone()).await;
    assert_eq!(
        code(&refused.expect_err("carried over")),
        ErrorCode::NotPermitted
    );
    // Nor as an entry given back, whatever its date, unless b was itself
    // put back to an earlier state.
    let (mut at_b_dave, _) =
        Client::login_with(b, &t.dave, t.dave.document_at("dave@home.example", 1)).await;
    assert!(at_b_dave.open_space(t.at_b).await.unwrap().member);
    let state = Community::replay(&t.at_b_bob.entries().await.unwrap()).unwrap();
    let given_back = |by: &Person| {
        let (sequence, hash) = (state.head_sequence + 1, entry_hash(&entry));
        pb::Relay {
            replaced: vec![],
            attester: by.id().to_vec(),
            attestation: Some(sign_vouch(&by.identity, &state, sequence, hash, now())),
        }
    };
    let refused = at_b_owner.relay(entry.clone(), given_back(&t.owner)).await;
    assert_eq!(
        code(&refused.expect_err("given back")),
        ErrorCode::RateLimited
    );
    let restored = format!(r#"{{"at": {}, "went_back": true}}"#, now() - 60);
    moose_server::db::set_setting(&b.pool, "restored", restored.as_bytes())
        .await
        .unwrap();
    at_b_owner
        .relay(entry.clone(), given_back(&t.owner))
        .await
        .unwrap();
}

/// Whoever may not remove anybody on the new server removes nobody there by
/// what they do on the old one, whoever carries it over.
#[tokio::test]
async fn who_lost_a_right_since_a_takeover_uses_it_no_more_through_the_old_server() {
    let (all, cut) = community_network(&[A, B], &[(B, A)]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut t = taken_over(a, &[b], &cut).await;
    let (mut at_b_owner, _) =
        Client::login_with(b, &t.owner, t.owner.document_at("owner@a.example", 1)).await;
    at_b_owner.open_space(t.at_b).await.unwrap();
    let kicked = t.at_a_carol.entry(&t.carol.identity, kick(&t.dave)).await;
    t.at_a_carol.submit(kicked.clone()).await.unwrap();
    let invited = invite_for(b"on a", &Person::new());
    let invited = t.at_a_owner.entry(&t.owner.identity, invited).await;
    t.at_a_owner.submit(invited.clone()).await.unwrap();
    let carried = |entries: &[Signed]| {
        let entries = entries.to_vec();
        Change::LostBranch(pb::LostBranch { entries })
    };
    let roles = |roles: Vec<u64>| {
        Change::SetMemberRoles(pb::SetMemberRoles {
            member: t.carol.id().to_vec(),
            roles,
        })
    };
    let long = Change::Timeout(pb::Timeout {
        member: t.carol.id().to_vec(),
        until: now() + 600,
        ..Default::default()
    });
    let over = Change::Timeout(pb::Timeout {
        member: t.carol.id().to_vec(),
        until: 0,
        ..Default::default()
    });
    let entry = at_b_owner.entry(&t.owner.identity, long).await;
    at_b_owner.submit(entry).await.unwrap();
    let entry = t
        .at_b_bob
        .entry(&t.bob.identity, carried(std::slice::from_ref(&kicked)));
    let entry = entry.await;
    t.at_b_bob.submit(entry).await.unwrap();
    for change in [over, roles(vec![])] {
        let entry = at_b_owner.entry(&t.owner.identity, change).await;
        at_b_owner.submit(entry).await.unwrap();
    }

    // Nor once a hears of the takeover and hands over what it took meanwhile.
    cut.send_replace(false);
    tell_now(b).await;
    until("the new hub to hold the old hub's side", || async {
        holds_lost_side(b, t.at_b).await
    })
    .await;
    let side = [kicked, invited];
    let entry = t.at_b_bob.entry(&t.bob.identity, carried(&side)).await;
    t.at_b_bob.submit(entry).await.unwrap();
    let state = Community::replay(&at_b_owner.entries().await.unwrap()).unwrap();
    assert!(state.is_member(&t.carol.id()) && state.is_member(&t.dave.id()));
}

/// The same while whoever did it may still.
#[tokio::test]
async fn a_removal_on_the_old_server_counts_where_its_author_may_still_make_it() {
    let (all, cut) = community_network(&[A, B], &[(B, A)]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut t = taken_over(a, &[b], &cut).await;
    let kicked = t.at_a_carol.entry(&t.carol.identity, kick(&t.dave)).await;
    t.at_a_carol.submit(kicked.clone()).await.unwrap();
    let carried = Change::LostBranch(pb::LostBranch {
        entries: vec![kicked],
    });
    let entry = t.at_b_bob.entry(&t.bob.identity, carried).await;
    t.at_b_bob.submit(entry).await.unwrap();
    let state = Community::replay(&t.at_b_bob.entries().await.unwrap()).unwrap();
    assert!(!state.is_member(&t.dave.id()));
}

/// What the old server hands over is carried before anything else that somebody
/// says was there.
#[tokio::test]
async fn what_the_old_server_hands_over_goes_before_what_anybody_else_brings() {
    let (all, cut) = community_network(&[A, B], &[(B, A)]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut t = taken_over(a, &[b], &cut).await;
    let leaves = Change::Leave(pb::Leave {});
    let another = t.at_a_carol.entry(&t.dave.identity, leaves).await;
    let kicked = t.at_a_carol.entry(&t.carol.identity, kick(&t.dave)).await;
    t.at_a_carol.submit(kicked.clone()).await.unwrap();
    cut.send_replace(false);
    tell_now(b).await;
    until("the new hub to hold the old hub's side", || async {
        holds_lost_side(b, t.at_b).await
    })
    .await;
    let carried = |entry: &Signed| {
        let entries = vec![entry.clone()];
        Change::LostBranch(pb::LostBranch { entries })
    };
    let early = t.at_b_bob.entry(&t.bob.identity, carried(&another)).await;
    let refused = t.at_b_bob.submit(early).await;
    assert_eq!(
        code(&refused.expect_err("before the handed one")),
        ErrorCode::RateLimited
    );
    for entry in [&kicked, &another] {
        let entry = t.at_b_bob.entry(&t.bob.identity, carried(entry)).await;
        t.at_b_bob.submit(entry).await.unwrap();
    }
    let state = Community::replay(&t.at_b_bob.entries().await.unwrap()).unwrap();
    assert!(!state.is_member(&t.dave.id()));
}

/// Also after a change that names a role made there too.
#[tokio::test]
async fn a_removal_after_a_role_was_made_on_the_old_server_counts_too() {
    let (all, cut) = community_network(&[A, B], &[(B, A)]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut t = taken_over(a, &[b], &cut).await;
    let mut lost = Vec::new();
    let guests = Change::CreateRole(pb::CreateRole {
        name: "guests".into(),
        ..Default::default()
    });
    let entry = t.at_a_owner.entry(&t.owner.identity, guests).await;
    let role = t.at_a_owner.submit(entry.clone()).await.unwrap().sequence;
    lost.push(entry);
    let moved = Change::SetMemberRoles(pb::SetMemberRoles {
        member: t.carol.id().to_vec(),
        roles: vec![role],
    });
    for change in [moved, kick(&t.dave)] {
        let entry = t.at_a_owner.entry(&t.owner.identity, change).await;
        t.at_a_owner.submit(entry.clone()).await.unwrap();
        lost.push(entry);
    }
    let carried = Change::LostBranch(pb::LostBranch { entries: lost });
    let entry = t.at_b_bob.entry(&t.bob.identity, carried).await;
    t.at_b_bob.submit(entry).await.unwrap();
    let state = Community::replay(&t.at_b_bob.entries().await.unwrap()).unwrap();
    assert!(!state.is_member(&t.dave.id()));
    assert!(state.members[&t.carol.id()].roles.is_empty());
}

/// The owner of the new server is told no more once the community has moved
/// on from it.
#[tokio::test]
async fn an_old_server_is_no_news_once_the_community_moved_on() {
    let (all, cut) = community_network(&[A, B, C], &[(B, A), (C, A)]).await;
    let (b, c) = (&all[1], &all[2]);
    let mut t = taken_over(&all[0], &[b, c], &cut).await;
    let head = log_head(b, t.at_b).await;
    let at_c = until_following(c, B, head).await;
    a_week_on(b).await;
    cut.send_replace(false);
    assert_eq!(looked(b, A).await, Some(true));
    move_there(&mut t.at_b_bob, &t.bob, C, at_c).await;
    assert_eq!(looked(b, A).await, None);
    assert!(told_owner(b).await.is_empty());
}

/// An old server restored from a backup made before copies were turned on
/// doesn't know the new one. It is told again, and takes the takeover once a
/// member's app gave back what the backup lacked.
#[tokio::test]
async fn an_old_server_restored_from_before_copies_were_on_is_told_again() {
    let (mut all, cut) = community_network(&[A, B], &[(B, A)]).await;
    let b = all.pop().unwrap();
    let a = all.pop().unwrap();
    let mut t = taken_over(&a, &[&b], &cut).await;
    let lacked = t.at_a_owner.entries().await.unwrap()[t.named_at..].to_vec();
    drop((t.at_a_owner, t.at_a_carol));
    sqlx::query("DELETE FROM governance_log WHERE space = 0 AND sequence >= $1")
        .bind(t.named_at as i64)
        .execute(&a.pool)
        .await
        .unwrap();
    let a = a.restart_with(|_| {}).await;
    cut.send_replace(false);
    let tries = || async {
        sqlx::query_scalar::<_, i32>("SELECT tries FROM failover_notices WHERE domain = $1")
            .bind(A)
            .fetch_optional(&b.pool)
            .await
            .unwrap()
    };
    let before = tries().await.expect("a notice");
    tell_now(&b).await;
    until("a to be told", || async {
        tries().await.is_none_or(|tries| tries > before)
    })
    .await;
    assert!(tries().await.is_some(), "a is told no more");
    let (mut back, _) =
        Client::login_with(&a, &t.owner, t.owner.document_at("owner@a.example", 1)).await;
    for entry in lacked {
        back.submit(entry).await.unwrap();
    }
    tell_now(&b).await;
    until("a to take the takeover", || async {
        log_head(&a, 0).await == log_head(&b, t.at_b).await
    })
    .await;
}

/// Whoever has the old server's domain by then, without its key, isn't taken
/// for it, nor is anybody where its key was never known; and nothing is sent
/// there.
#[tokio::test]
async fn only_the_old_server_itself_is_back_after_a_week() {
    let (mut all, cut) = community_network(&[A, B], &[(B, A)]).await;
    let b = all.pop().unwrap();
    taken_over(&all[0], &[&b], &cut).await;
    a_week_on(&b).await;
    let recorder = Recorder::start().await;
    let b = b.restart_with(|c| recorder.between(c, A)).await;
    cut.send_replace(false);
    // As if a's domain were another server's since.
    let set = async |key: Option<Vec<u8>>| {
        sqlx::query("UPDATE failover_notices SET server_key = $1, back_at = NULL")
            .bind(key)
            .execute(&b.pool)
            .await
            .unwrap();
    };
    set(Some(Person::new().id().to_vec())).await;
    assert_eq!(looked(&b, A).await, Some(false));
    let ours = all[0].app.server.public();
    set(Some(ours.as_bytes().to_vec())).await;
    assert_eq!(looked(&b, A).await, Some(true));
    set(None).await;
    assert_eq!(looked(&b, A).await, None);
    let sent = recorder.paths();
    assert!(!sent.iter().any(|p| p.contains("failover")), "{sent:?}");
}

/// Of a conversation the log tells, not the owner's app.
#[tokio::test]
async fn an_old_server_of_a_conversation_is_not_told_of_in_the_app() {
    let (all, cut) = three().await;
    let (a, b) = (&all[0], &all[1]);
    let mut s = split_conversation(&all).await;
    cut.send_replace(true);
    s.at_b_bob.open_space(s.at_b).await.unwrap();
    until_out_of_reach(b, s.at_b).await;
    let moved = failover_entry(&mut s.at_b_bob, &s.chat.bob, B, s.at_b).await;
    s.at_b_bob.submit(moved).await.unwrap();
    sqlx::query("UPDATE failover_notices SET server_key = $1 WHERE domain = $2")
        .bind(a.app.server.public().as_bytes().as_slice())
        .bind(A)
        .execute(&b.pool)
        .await
        .unwrap();
    a_week_on(b).await;
    cut.send_replace(false);
    assert_eq!(looked(b, A).await, Some(true));
    assert!(told_owner(b).await.is_empty());
}

/// Another server that takes over from before the takeover here, once that
/// is more than a week ago, takes nothing from here, whichever of the two
/// the rule would pick.
#[tokio::test]
async fn a_takeover_stands_after_a_week_against_another_from_before_it() {
    let (all, cut) = community_network(&[A, B, C], &[(B, A), (C, A)]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut t = taken_over(a, &[b, c], &cut).await;
    let log = t.at_b_bob.entries().await.unwrap();
    // One the rule picks, as its hash is lower.
    let (space, theirs) = (4242..)
        .map(|space| {
            let report = sign_reachability(
                &t.bob.identity,
                &Community::replay(&log[..=t.named_at]).unwrap(),
                &Host::parse(A).unwrap(),
                now() - FAILOVER_AFTER_SECONDS,
                now(),
            );
            let moved = Change::HubMove(pb::HubMove {
                space,
                to_domain: C.into(),
                reason: pb::MoveReason::Failover as i32,
                base_sequence: t.named_at as u64,
                reachability: vec![report],
            });
            let previous = Some(entry_hash(&log[t.named_at]));
            let next = t.named_at as u64 + 1;
            (
                space,
                sign_entry(&t.bob.identity, next, previous, now(), moved),
            )
        })
        .find(|(_, e)| entry_hash(e) < entry_hash(&t.failover))
        .unwrap();
    let notice = pb::PeerFailover {
        entries: vec![],
        from_domain: A.into(),
        from_space: 0,
        space,
        entry: Some(theirs),
        messages_through: 0,
        superseded: None,
    };
    a_week_on(b).await;
    let (status, answer) = answer_to(c, B, notice).await;
    assert_eq!(status, 200);
    let answer = pb::PeerFailoverAnswer::decode(answer.as_slice()).unwrap();
    assert_eq!(superseded_by(b, t.at_b).await, None);
    assert_eq!((answer.lost, answer.domain.as_str()), (true, B));
    assert_eq!(answer.entries, [t.failover]);
}

/// A server that gave way tells the others of the side that won for a week,
/// not for ever.
#[tokio::test]
async fn the_side_that_won_is_told_for_a_week() {
    let (mut all, cut) = community_network(&[A, B, C], &[(B, A), (C, A)]).await;
    let c = all.pop().unwrap();
    let (a, b) = (&all[0], &all[1]);
    let mut t = taken_over(a, &[b, &c], &cut).await;
    c.stop().await;
    let kicked = t.at_a_owner.entry(&t.owner.identity, kick(&t.bob)).await;
    t.at_a_owner.submit(kicked).await.unwrap();
    cut.send_replace(false);
    tell_now(b).await;
    until("b to give way", || async {
        superseded_by(b, t.at_b).await.is_some()
    })
    .await;
    assert!(looked(b, C).await.is_some());
    a_week_on(b).await;
    assert_eq!(looked(b, C).await, None);
}

/// The highest message id `server` holds of `space`.
async fn highest(server: &TestServer, space: u64) -> u64 {
    let id: Option<i64> = sqlx::query_scalar("SELECT max(id) FROM messages WHERE space = $1")
        .bind(space as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    id.unwrap_or(0) as u64
}

/// Waits until replica `space` at `server` holds all its hub listed up to
/// `id`, and knows it.
async fn until_whole(server: &TestServer, space: u64, id: u64) {
    until("a replica to have checked what it copied", || async {
        let checked: i64 = sqlx::query_scalar("SELECT replica_checked FROM spaces WHERE id = $1")
            .bind(space as i64)
            .fetch_one(&server.pool)
            .await
            .unwrap();
        checked as u64 >= id
    })
    .await;
}

fn text_of(channel: u64, epoch: u64, n: u8) -> pb::SendMessage {
    pb::SendMessage {
        channel,
        epoch,
        envelope: vec![n; 32],
        send_id: vec![n; 16],
        delete_tag: moose_core::deletion::tag(&[n; 32]).to_vec(),
        ..Default::default()
    }
}

async fn sent(client: &mut Client, m: pb::SendMessage) -> Result<u64, pb::Error> {
    client
        .request(Request::SendMessage(m))
        .await
        .map(|r| match r {
            Reply::MessageAccepted(m) => m.id,
            other => panic!("unexpected reply {other:?}"),
        })
}

/// As [`sent`], where the conversation may be landing at `client`'s server: the
/// app sends it again then.
async fn sent_once_landed(client: &mut Client, m: pb::SendMessage) -> Result<u64, pb::Error> {
    loop {
        match sent(client, m.clone()).await {
            Err(e) if code(&e) == ErrorCode::SpaceMoving => {}
            answer => return answer,
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A hub that is gone gave ids to messages no copy has. After a failover
/// none of them is given again, there or where the conversation goes next,
/// whatever still names one is refused, and members hear of each failover
/// where the copy ended and where the new ids begin.
#[tokio::test]
async fn an_id_the_lost_hub_gave_never_names_another_message() {
    const GAP: u64 = 1 << 24;
    let (mut all, cut) = servers_linking(&[A, B, C, D], &[(B, A), (C, A)]).await;
    let Split {
        mut chat,
        carol,
        mut at_b_bob,
        at_b,
        at_c,
    } = split_conversation(&all).await;
    let dave = Person::new();
    join_by_invite(
        &all[0],
        &mut chat.at_a_alice,
        &chat.alice,
        &dave,
        "dave@d.example",
    )
    .await;
    let channel = chat.channel;
    let epoch = start_group(&mut chat.at_a_alice, &chat.alice, channel).await;
    let mut early = Vec::new();
    for n in 1..=3 {
        let m = text_of(channel, epoch, n);
        early.push(sent(&mut chat.at_a_alice, m).await.unwrap());
    }
    let head = log_head(&all[0], chat.space).await;
    for (server, id) in [(&all[1], at_b), (&all[2], at_c)] {
        until("a replica to take all", || async {
            log_head(server, id).await == head && highest(server, id).await == early[2]
        })
        .await;
    }
    until_whole(&all[1], at_b, early[2]).await;
    until_whole(&all[2], at_c, early[2]).await;

    // Cut off, the hub takes three more, and is never seen again.
    cut.send_replace(true);
    let mut lost = Vec::new();
    for n in 4..=6 {
        let m = text_of(channel, epoch, n);
        lost.push(sent(&mut chat.at_a_alice, m).await.unwrap());
    }
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(&all[1], at_b).await;
    until_out_of_reach(&all[2], at_c).await;
    // The second reached the hub's list out of order, and b never got it.
    sqlx::query("DELETE FROM messages WHERE space = $1 AND id = $2")
        .bind(at_b as i64)
        .bind(early[1] as i64)
        .execute(&all[1].pool)
        .await
        .unwrap();
    sqlx::query("UPDATE spaces SET replica_checked = $2 WHERE id = $1")
        .bind(at_b as i64)
        .bind(early[0] as i64)
        .execute(&all[1].pool)
        .await
        .unwrap();
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    let taken = at_b_bob.submit(moved).await.unwrap().sequence;

    let ready = at_b_bob.open_space(at_b).await.unwrap();
    let [first] = ready.takeovers.as_slice() else {
        panic!("one failover: {:?}", ready.takeovers);
    };
    let first = *first;
    assert_eq!((first.entry, first.copied), (taken, early[0]));
    assert!(first.first > early[2] + GAP, "{first:?}");
    assert!(first.first <= early[2] + 2 * GAP, "{first:?}");
    // Of an account that is no member's, nothing.
    let erin = Person::new();
    let (mut at_b_erin, _) =
        Client::login_with(&all[1], &erin, erin.document_at("erin@b.example", 1)).await;
    let ready = at_b_erin.open_space(at_b).await.unwrap();
    assert!(!ready.member);
    assert_eq!(ready.takeovers, []);

    // Whatever Alice's app still has waiting for one of them is refused, and
    // nothing of it stored.
    let document = chat.alice.document_at("alice@a.example", 1);
    let (mut at_b_alice, _) = Client::login_with(&all[1], &chat.alice, document).await;
    at_b_alice.open_space(at_b).await.unwrap();
    let held = texts(&all[1], at_b).await;
    let not_found = |e: Option<pb::Error>, what: &str, id: u64| {
        let e = e.unwrap_or_else(|| panic!("{what} of {id} was taken"));
        assert_eq!(code(&e), ErrorCode::NotFound, "{what} of {id}: {e:?}");
    };
    for (n, id) in [(2, early[1]), (4, lost[0]), (5, lost[1]), (6, lost[2])] {
        // Its deletions are kept, for c, which has the second.
        let deletion = pb::SendMessage {
            channel,
            epoch,
            envelope: vec![9; 32],
            deletes: vec![pb::Deletion {
                id,
                secret: vec![n; 32],
            }],
            ..Default::default()
        };
        if n != 2 {
            not_found(sent(&mut at_b_alice, deletion).await.err(), "deletion", id);
        }
        let removal = Change::DeleteMessage(pb::DeleteMessage {
            channel,
            message_id: id.to_be_bytes().to_vec(),
        });
        let removal = at_b_alice.entry(&chat.alice.identity, removal).await;
        if n != 2 {
            not_found(at_b_alice.submit(removal).await.err(), "removal", id);
        }
        let report = Request::SubmitReport(pb::SubmitReport {
            channel,
            message: id,
            copies: vec![pb::ReportCopy {
                device: chat.alice.device.public().to_vec(),
                sealed: vec![9; 64],
            }],
        });
        not_found(at_b_alice.request(report).await.err(), "report", id);
        let claim = Request::ClaimKeyringRequest(pb::ClaimKeyringRequest {
            channel,
            message_id: id,
        });
        not_found(at_b_alice.request(claim).await.err(), "claim", id);
    }
    assert_eq!(texts(&all[1], at_b).await, held);
    // One the copy has is the same message still, above `copied` too.
    let deletion = pb::SendMessage {
        channel,
        epoch,
        envelope: vec![9; 32],
        deletes: vec![pb::Deletion {
            id: early[2],
            secret: vec![3; 32],
        }],
        ..Default::default()
    };
    let deletion = sent(&mut at_b_alice, deletion).await.unwrap();
    assert!(deletion >= first.first);
    let at_b_text = sent(&mut at_b_alice, text_of(channel, epoch, 11))
        .await
        .unwrap();
    assert!(at_b_text > deletion);

    // What b says of an entry that is no failover, no copy believes, nor does
    // one refuse the conversation for it, though it begins above a later one.
    sqlx::query("INSERT INTO takeovers (space, entry, copied, first) VALUES ($1, 1, 0, $2)")
        .bind(at_b as i64)
        .bind(first.first as i64 + 5)
        .execute(&all[1].pool)
        .await
        .unwrap();
    until("c's replica to hold what b took", || async {
        followed_from(&all[2], at_c).await.as_deref() == Some(B)
            && highest(&all[2], at_c).await == at_b_text
    })
    .await;
    until_whole(&all[2], at_c, at_b_text).await;
    let known = moose_server::takeovers::known(&all[2].pool, at_c)
        .await
        .unwrap();
    assert_eq!(known, [first]);

    // The second hub goes as well; Carol's home takes over from it.
    stop(&mut all[1]);
    until("c to find b out of reach", || async {
        sqlx::query_scalar::<_, bool>(
            "SELECT hub_unreachable_since IS NOT NULL FROM spaces WHERE id = $1",
        )
        .bind(at_c as i64)
        .fetch_one(&all[2].pool)
        .await
        .unwrap()
    })
    .await;
    until_out_of_reach(&all[2], at_c).await;
    a_week_on(&all[2]).await;
    let document = carol.document_at("carol@c.example", 1);
    let (mut at_c_carol, _) = Client::login_with(&all[2], &carol, document).await;
    at_c_carol.open_space(at_c).await.unwrap();
    let moved = failover_entry_naming(&mut at_c_carol, &carol, C, at_c, B).await;
    let taken = at_c_carol.submit(moved).await.unwrap().sequence;
    let ready = at_c_carol.open_space(at_c).await.unwrap();
    let [before, second] = ready.takeovers.as_slice() else {
        panic!("two failovers: {:?}", ready.takeovers);
    };
    let second = *second;
    assert_eq!(*before, first);
    // C's copy brought back the one it had and b never got, to be read again.
    assert!(texts(&all[2], at_c).await.contains_key(&early[1]));
    assert_eq!((second.entry, second.copied), (taken, early[1] - 1));
    assert!(second.first > at_b_text + GAP, "{second:?}");
    let at_c_text = sent(&mut at_c_carol, text_of(channel, epoch, 12))
        .await
        .unwrap();
    assert!(at_c_text >= second.first);

    // Then the conversation moves on by hand, with all that is known of it.
    let mut at_d_dave = at_home(&all[3], &dave, "dave@d.example").await;
    let at_d = until_ready_to_move(&mut at_d_dave, C, at_c, &chat.root).await;
    a_week_on(&all[2]).await;
    move_there(&mut at_c_carol, &carol, D, at_d).await;
    let ready = loop {
        match at_d_dave.open_space(at_d).await {
            Ok(ready) => break ready,
            Err(e) => assert_eq!(code(&e), ErrorCode::SpaceMoving, "{e:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(ready.takeovers, [first, second]);
    let at_d_text = sent(&mut at_d_dave, text_of(channel, epoch, 13))
        .await
        .unwrap();
    assert!(at_d_text > at_c_text);
    assert!(!lost.contains(&at_d_text));
}

/// The gap a failover leaves counts from the copy and from what its hub
/// last named, not from the ids given here, so many conversations taken over
/// at once share one; a hub's word counts for no more than another gap; and 128 failovers in a row still land anywhere.
#[tokio::test]
async fn the_gap_a_failover_leaves_neither_runs_out_nor_collides() {
    use moose_server::moves::{LAST_ID_GIVEN, leave_gap};
    const GAP: u64 = 1 << 24;
    let (all, _cut) = three().await;
    let b = &all[1];
    let Split { at_b, .. } = split_conversation(&all).await;
    let given = async |tx: &mut sqlx::PgConnection| -> u64 {
        let given: Option<i64> = sqlx::query_scalar(LAST_ID_GIVEN)
            .fetch_one(tx)
            .await
            .unwrap();
        given.unwrap_or(0) as u64
    };
    let heard = async |tx: &mut sqlx::PgConnection, id: i64| {
        sqlx::query("UPDATE spaces SET hub_through = $2 WHERE id = $1")
            .bind(at_b as i64)
            .bind(id)
            .execute(tx)
            .await
            .unwrap();
    };
    // As if the place that keeps the gap weren't there, nor the ids given.
    let unmark = async |tx: &mut sqlx::PgConnection| {
        sqlx::query("DELETE FROM messages WHERE space = $1 AND channel = 0")
            .bind(at_b as i64)
            .execute(tx)
            .await
            .unwrap();
    };
    let store = async |tx: &mut sqlx::PgConnection, id: u64| {
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time)
             VALUES ($1, $2, 1, '\\x01', 1, '\\x', 0)",
        )
        .bind(id as i64)
        .bind(at_b as i64)
        .execute(tx)
        .await
        .unwrap();
    };

    // The test holds the transaction, so nothing here is seen by b.
    let mut tx = b.pool.begin().await.unwrap();
    store(&mut tx, 1000).await;
    heard(&mut tx, 3000).await;
    let first = leave_gap(&mut tx, at_b).await.unwrap();
    assert!(first > 3000 + GAP && first <= 3000 + 2 * GAP, "{first}");
    assert_eq!(given(&mut tx).await + 1, first);
    // Another with ids as low, soon after: past its own gap at most, or a
    // little further than the first.
    const HOP: u64 = 1 << 16;
    unmark(&mut tx).await;
    let again = leave_gap(&mut tx, at_b).await.unwrap();
    assert!(
        again > first && again <= (3000 + 2 * GAP).max(first + 2 * HOP),
        "{again}"
    );
    // Where ids here are past the gap already, little is left.
    unmark(&mut tx).await;
    let far = 3000 + 5 * GAP;
    sqlx::query("SELECT setval('messages_id_seq', $1)")
        .bind(far as i64)
        .execute(&mut *tx)
        .await
        .unwrap();
    let past = leave_gap(&mut tx, at_b).await.unwrap();
    assert!(past > far + HOP && past <= far + 2 * HOP, "{past}");
    tx.rollback().await.unwrap();

    // The hub's word alone moves nobody further than another gap.
    let mut tx = b.pool.begin().await.unwrap();
    store(&mut tx, 1000).await;
    for said in [3000 + (1 << 31), i64::MAX] {
        heard(&mut tx, said).await;
        let first = leave_gap(&mut tx, at_b).await.unwrap();
        assert!(first > 1000 + 2 * GAP && first <= 1000 + 3 * GAP, "{first}");
        unmark(&mut tx).await;
    }
    tx.rollback().await.unwrap();

    // Each hub in the row gives one id of its own, and is lost.
    let mut tx = b.pool.begin().await.unwrap();
    let mut firsts = Vec::new();
    for _ in 0..127 {
        let first = leave_gap(&mut tx, at_b).await.unwrap();
        assert!(firsts.last().is_none_or(|last| first > last + GAP));
        store(&mut tx, first).await;
        firsts.push(first);
    }
    assert!(*firsts.last().unwrap() < 1 << 32);
    let gaps: std::collections::HashSet<u64> = firsts.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(gaps.len() > 100, "the gaps are alike");
}

/// The texts `server` holds of `space`, by id.
async fn texts(server: &TestServer, space: u64) -> BTreeMap<u64, Vec<u8>> {
    let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT id, envelope FROM messages
         WHERE space = $1 AND channel > 0 AND deleted_hash IS NULL AND deletes IS NULL",
    )
    .bind(space as i64)
    .fetch_all(&server.pool)
    .await
    .unwrap();
    rows.into_iter().map(|(id, m)| (id as u64, m)).collect()
}

/// As if the copy `space` at `server` had stopped at `through`.
async fn copied_to(server: &TestServer, space: u64, through: u64) {
    for sql in [
        "DELETE FROM messages WHERE space = $1 AND id > $2",
        "UPDATE spaces SET replica_checked = $2, hub_through = NULL WHERE id = $1",
    ] {
        sqlx::query(sql)
            .bind(space as i64)
            .bind(through as i64)
            .execute(&server.pool)
            .await
            .unwrap();
    }
}

/// Bob's home b takes the conversation over from a, of whose five texts it
/// copied two; Carol's home c copied all, and is told only once `cut` is.
struct TookOver {
    all: Vec<TestServer>,
    chat: Conversation,
    carol: Person,
    dave: Person,
    at_b_bob: Client,
    at_b: u64,
    at_c: u64,
    epoch: u64,
    given: Vec<u64>,
    taken: pb::Takeover,
}

/// The text numbered `n`, which its sender's device stands behind where
/// `named`: a conversation keeps the device then.
fn a_text(channel: u64, epoch: u64, n: u8, named: bool) -> pb::SendMessage {
    let mut text = text_of(channel, epoch, n);
    if named {
        text.delete_tag.clear();
    }
    text
}

async fn took_over(named: bool) -> TookOver {
    took_over_after(named, 0).await
}

/// As [`took_over`], where the numbers of a moved on by `leap` before the last
/// three texts, which b never heard of.
async fn took_over_after(named: bool, leap: i64) -> TookOver {
    took_over_once(named, leap, |_, _, _| {}, async |_| ()).await
}

/// As [`took_over_after`], the servers further set by `more`, once `ready`
/// with them.
async fn took_over_once(
    named: bool,
    leap: i64,
    more: impl Fn(usize, &[TestServer], &mut Config),
    ready: impl AsyncFnOnce(&[TestServer]),
) -> TookOver {
    took_over_with(named, leap, more, ready, |_| {}).await
}

/// As [`took_over_once`], where `gets` is given what cuts a off.
async fn took_over_with(
    named: bool,
    leap: i64,
    more: impl Fn(usize, &[TestServer], &mut Config),
    ready: impl AsyncFnOnce(&[TestServer]),
    gets: impl FnOnce(watch::Sender<bool>),
) -> TookOver {
    let links = [(B, A), (C, A)];
    let (all, cut) = servers_linking_with(&[A, B, C, D], &links, more).await;
    let Split {
        mut chat,
        carol,
        mut at_b_bob,
        at_b,
        at_c,
    } = split_conversation(&all).await;
    let dave = Person::new();
    let (inviter, alice) = (&mut chat.at_a_alice, &chat.alice);
    join_by_invite(&all[0], inviter, alice, &dave, "dave@d.example").await;
    let epoch = start_group(&mut chat.at_a_alice, &chat.alice, chat.channel).await;
    // Bob's own, from the device he has at home.
    let (mut at_a_bob, _) =
        Client::login_with(&all[0], &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    at_a_bob.open_space(chat.space).await.unwrap();
    let mut given = Vec::new();
    for n in 1..=5 {
        if n == 3 && leap > 0 {
            sqlx::query("SELECT setval('messages_id_seq', nextval('messages_id_seq') + $1)")
                .bind(leap)
                .execute(&all[0].pool)
                .await
                .unwrap();
        }
        let text = a_text(chat.channel, epoch, n, named);
        given.push(sent(&mut at_a_bob, text).await.unwrap());
    }
    let head = log_head(&all[0], chat.space).await;
    for (server, id) in [(&all[1], at_b), (&all[2], at_c)] {
        until("a replica to take all", || async {
            log_head(server, id).await == head && highest(server, id).await == given[4]
        })
        .await;
    }
    until_whole(&all[2], at_c, given[4]).await;
    cut.send_replace(true);
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(&all[1], at_b).await;
    until_out_of_reach(&all[2], at_c).await;
    copied_to(&all[1], at_b, given[1]).await;
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    ready(&all).await;
    at_b_bob.submit(moved).await.unwrap();
    let ready = at_b_bob.open_space(at_b).await.unwrap();
    let [taken] = ready.takeovers.as_slice() else {
        panic!("one failover: {:?}", ready.takeovers);
    };
    assert_eq!(taken.copied, given[1]);
    gets(cut);
    TookOver {
        taken: *taken,
        all,
        chat,
        carol,
        dave,
        at_b_bob,
        at_b,
        at_c,
        epoch,
        given,
    }
}

async fn until_open(client: &mut Client, space: u64) -> pb::Ready {
    loop {
        match client.open_space(space).await {
            Ok(ready) => return ready,
            Err(e) => assert_eq!(code(&e), ErrorCode::SpaceMoving, "{e:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Where nobody wrote since a failover, or all that was written is gone by
/// its age, the server the conversation is moved to next goes on past what
/// the lost hub gave all the same.
#[tokio::test]
async fn a_conversation_moved_on_after_a_failover_goes_on_past_what_was_lost() {
    for wrote in [false, true] {
        let mut t = took_over(false).await;
        if wrote {
            let text = text_of(t.chat.channel, t.epoch, 9);
            let id = sent(&mut t.at_b_bob, text).await.unwrap();
            assert!(id >= t.taken.first);
            // As one that disappeared, or was deleted, and all before it.
            sqlx::query("UPDATE messages SET deleted_hash = sha256(envelope) WHERE space = $1")
                .bind(t.at_b as i64)
                .execute(&t.all[1].pool)
                .await
                .unwrap();
            let app = &t.all[1].app;
            let service = app.spaces.get(t.at_b).await.unwrap().unwrap();
            app.delivery.expire(&service).await.unwrap();
            assert!(texts(&t.all[1], t.at_b).await.is_empty());
        }
        let last = highest(&t.all[1], t.at_b).await;
        let mut at_d_dave = at_home(&t.all[3], &t.dave, "dave@d.example").await;
        let at_d = until_ready_to_move(&mut at_d_dave, B, t.at_b, &t.chat.root).await;
        a_week_on(&t.all[1]).await;
        move_there(&mut t.at_b_bob, &t.chat.bob, D, at_d).await;
        let ready = until_open(&mut at_d_dave, at_d).await;
        assert_eq!(ready.takeovers, [t.taken]);
        let text = text_of(t.chat.channel, t.epoch, 10);
        let id = sent(&mut at_d_dave, text).await.unwrap();
        assert!(id >= t.taken.first, "{id} was free since {:?}", t.taken);
        assert!(id > last, "{id} was given by b, up to {last}");
    }
}

/// A copy that follows a failover lets go of what the new hub never got.
/// Sent again there by its app, under the send id it had, such a text stands
/// once, and the copy goes on.
#[tokio::test]
async fn a_copy_that_follows_a_failover_holds_what_the_new_hub_does() {
    for named in [false, true] {
        let mut t = took_over(named).await;
        for n in 3..=5 {
            let text = a_text(t.chat.channel, t.epoch, n, named);
            let id = sent(&mut t.at_b_bob, text).await.unwrap();
            assert!(id >= t.taken.first);
        }
        let last = highest(&t.all[1], t.at_b).await;
        // One a doesn't have, so that it shows whether c goes on.
        until("c's copy to follow b", || async {
            followed_from(&t.all[2], t.at_c).await.as_deref() == Some(B)
                && highest(&t.all[2], t.at_c).await == last
        })
        .await;
        assert_eq!(
            texts(&t.all[2], t.at_c).await,
            texts(&t.all[1], t.at_b).await,
            "named: {named}"
        );
        let checked: i64 = sqlx::query_scalar("SELECT replica_checked FROM spaces WHERE id = $1")
            .bind(t.at_c as i64)
            .fetch_one(&t.all[2].pool)
            .await
            .unwrap();
        assert!(
            checked as u64 <= t.given[1] || checked as u64 >= last,
            "{checked}"
        );
        until_whole(&t.all[2], t.at_c, last).await;
        let _ = &t.carol;
    }
}

/// A hub that took over says of the failovers before only what its own copy
/// showed: one that followed keeps how far they had come, whatever their hub
/// says, and one that came later says nothing, but gives no number they left.
#[tokio::test]
async fn what_a_hub_said_of_its_failover_outlives_it_only_where_a_copy_showed_it() {
    for (to, followed) in [(2usize, true), (3, false)] {
        let mut t = took_over(false).await;
        // As if b said it had nothing, so that all is sent again.
        sqlx::query("UPDATE takeovers SET copied = 0 WHERE space = $1")
            .bind(t.at_b as i64)
            .execute(&t.all[1].pool)
            .await
            .unwrap();
        let (person, address) = if followed {
            (&t.carol, "carol@c.example")
        } else {
            (&t.dave, "dave@d.example")
        };
        let server = &t.all[to];
        let mut client = if followed {
            Client::login_with(server, person, person.document_at(address, 1))
                .await
                .0
        } else {
            at_home(server, person, address).await
        };
        let copy = if followed {
            t.at_c
        } else {
            until_kept(&mut client, B, t.at_b, &t.chat.root).await
        };
        until("the copy to follow b", || async {
            followed_from(server, copy).await.as_deref() == Some(B)
        })
        .await;
        assert_ne!(copy, t.at_b, "a number of its own");
        let text = text_of(t.chat.channel, t.epoch, 9);
        let id = sent(&mut t.at_b_bob, text).await.unwrap();
        until_whole(server, copy, id).await;
        let said: Vec<(i64, i16)> =
            sqlx::query_as("SELECT copied, trust FROM takeovers WHERE space = $1 AND compared")
                .bind(copy as i64)
                .fetch_all(&server.pool)
                .await
                .unwrap();
        let shown = if followed {
            (t.given[1] as i64, 1)
        } else {
            (0, 0)
        };
        assert_eq!(said, [shown]);
        t.all.remove(1).stop().await;
        let server = &t.all[to - 1];
        until_out_of_reach(server, copy).await;
        a_week_on(server).await;
        client.open_space(copy).await.unwrap();
        let moved = failover_entry_naming(&mut client, person, WHERE[to], copy, B).await;
        client.submit(moved).await.unwrap();
        let ready = client.open_space(copy).await.unwrap();
        let (own, before) = ready.takeovers.split_last().unwrap();
        assert!(own.first > id && own.first > t.taken.first);
        if followed {
            assert_eq!(before, [t.taken]);
        } else {
            assert_eq!(before, []);
        }
    }
}

/// A deletion of a text the new hub has and one that was lost takes the one
/// away and says that both are gone; one of lost ones alone is refused.
#[tokio::test]
async fn a_deletion_of_some_that_were_lost_deletes_the_others() {
    let mut t = took_over(false).await;
    let deletion = |ids: &[usize]| pb::SendMessage {
        channel: t.chat.channel,
        epoch: t.epoch,
        envelope: vec![9; 32],
        send_id: vec![100 + ids.len() as u8; 16],
        deletes: ids
            .iter()
            .map(|n| pb::Deletion {
                id: t.given[*n],
                secret: vec![*n as u8 + 1; 32],
            })
            .collect(),
        ..Default::default()
    };
    let (lost, some) = (deletion(&[2, 3]), deletion(&[1, 2, 4]));
    let e = sent(&mut t.at_b_bob, lost).await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::NotFound, "{e:?}");
    assert_eq!(texts(&t.all[1], t.at_b).await.len(), 2);
    for _ in 0..2 {
        let answer = t.at_b_bob.request(Request::SendMessage(some.clone())).await;
        let Ok(Reply::MessageAccepted(accepted)) = answer else {
            panic!("{answer:?}");
        };
        let mut deleted = accepted.deleted.clone();
        deleted.sort_unstable();
        assert_eq!(deleted, [t.given[1], t.given[2], t.given[4]]);
    }
    let left: Vec<u64> = texts(&t.all[1], t.at_b).await.into_keys().collect();
    assert_eq!(left, [t.given[0]]);
}

/// Where the lost hub's numbers had moved on and no copy heard of that, those
/// lost lie past all that the new hub gave: a deletion of one takes what was
/// sent again all the same, or says that it was lost.
#[tokio::test]
async fn a_deletion_of_a_lost_number_past_all_the_new_hub_gave_is_not_taken_in_silence() {
    let mut t = took_over_after(false, 1 << 40).await;
    let last: i64 = sqlx::query_scalar(moose_server::moves::LAST_ID_GIVEN)
        .fetch_one(&t.all[1].pool)
        .await
        .unwrap();
    assert!(t.taken.first < t.given[2] && (last as u64) < t.given[2]);
    let deletion = |n: usize| pb::SendMessage {
        channel: t.chat.channel,
        epoch: t.epoch,
        envelope: vec![9; 32],
        send_id: vec![100 + n as u8; 16],
        deletes: vec![pb::Deletion {
            id: t.given[n],
            secret: vec![n as u8 + 1; 32],
        }],
        ..Default::default()
    };
    let (sent_again, lost) = (deletion(2), deletion(3));
    let again = a_text(t.chat.channel, t.epoch, 3, false);
    let again = sent(&mut t.at_b_bob, again).await.unwrap();
    assert!(texts(&t.all[1], t.at_b).await.contains_key(&again));

    // By a moderator, who names the number their app still shows.
    let mut alice = {
        let at_a = t.chat.alice.document_at("alice@a.example", 1);
        Client::login_with(&t.all[1], &t.chat.alice, at_a).await.0
    };
    alice.open_space(t.at_b).await.unwrap();
    let named = Change::DeleteMessage(pb::DeleteMessage {
        channel: t.chat.channel,
        message_id: t.given[2].to_be_bytes().to_vec(),
    });
    let entry = alice.entry(&t.chat.alice.identity, named).await;
    let e = alice.submit(entry).await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::NotFound, "{e:?}");
    assert!(texts(&t.all[1], t.at_b).await.contains_key(&again));

    // Past all that any server gives, it isn't lost: nobody gave it.
    let mut never = deletion(3);
    never.deletes[0].id = 1 << 62;
    never.send_id = vec![200; 16];
    sent(&mut t.at_b_bob, never).await.unwrap();
    let marked = "SELECT count(*) FROM deleted_sends WHERE message = 1::bigint << 62";
    let marked: i64 = sqlx::query_scalar(marked)
        .fetch_one(&t.all[1].pool)
        .await
        .unwrap();
    assert_eq!(marked, 0);

    // By who sent it.
    sent(&mut t.at_b_bob, sent_again).await.unwrap();
    assert!(!texts(&t.all[1], t.at_b).await.contains_key(&again));
    let e = sent(&mut t.at_b_bob, lost).await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::NotFound, "{e:?}");
}

/// Whatever a server that took over tells of how far its copy went, it is the
/// same number: to its members, to other servers, and where it gives way.
#[tokio::test]
async fn how_far_a_copy_went_is_one_number_to_all() {
    let (all, cut) = three_linking(&[B]).await;
    let Split {
        mut chat,
        mut at_b_bob,
        at_b,
        ..
    } = split_conversation(&all).await;
    let epoch = start_group(&mut chat.at_a_alice, &chat.alice, chat.channel).await;
    let mut given = Vec::new();
    for n in 1..=3 {
        let text = text_of(chat.channel, epoch, n);
        given.push(sent(&mut chat.at_a_alice, text).await.unwrap());
    }
    let head = log_head(&all[0], chat.space).await;
    until("b's copy to take all", || async {
        log_head(&all[1], at_b).await == head && highest(&all[1], at_b).await == given[2]
    })
    .await;
    cut.send_replace(true);
    let text = text_of(chat.channel, epoch, 4);
    sent(&mut chat.at_a_alice, text).await.unwrap();
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(&all[1], at_b).await;
    // The second came to a's list late, and b never got it.
    sqlx::query("DELETE FROM messages WHERE space = $1 AND id = $2")
        .bind(at_b as i64)
        .bind(given[1] as i64)
        .execute(&all[1].pool)
        .await
        .unwrap();
    sqlx::query("UPDATE spaces SET replica_checked = $2 WHERE id = $1")
        .bind(at_b as i64)
        .bind(given[0] as i64)
        .execute(&all[1].pool)
        .await
        .unwrap();
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved.clone()).await.unwrap();
    let ready = at_b_bob.open_space(at_b).await.unwrap();
    assert_eq!(ready.takeovers[0].copied, given[0]);
    cut.send_replace(false);
    tell_now(&all[1]).await;
    gives_way_to_a(&all[1], at_b, &mut at_b_bob, &chat.bob, &moved, &[]).await;
    let told = at_b_bob.open_space(at_b).await.unwrap().superseded.unwrap();
    assert_eq!(told.messages_after, given[0]);
}

/// A server put back from a backup gives none of the numbers it gave since,
/// also where it had taken a conversation over since, and takes it over again.
#[tokio::test]
async fn a_server_put_back_gives_no_number_it_gave_when_it_had_taken_over() {
    let (mut all, cut) = three().await;
    let Split {
        mut chat,
        mut at_b_bob,
        at_b,
        ..
    } = split_conversation(&all).await;
    let epoch = start_group(&mut chat.at_a_alice, &chat.alice, chat.channel).await;
    // As on a server that gave far more numbers than b.
    let far = 1i64 << 31;
    sqlx::query("SELECT setval('messages_id_seq', $1)")
        .bind(far)
        .execute(&all[0].pool)
        .await
        .unwrap();
    let text = text_of(chat.channel, epoch, 1);
    let first = sent(&mut chat.at_a_alice, text).await.unwrap();
    let head = log_head(&all[0], chat.space).await;
    until("b's copy to take all", || async {
        log_head(&all[1], at_b).await == head && highest(&all[1], at_b).await == first
    })
    .await;
    cut.send_replace(true);
    until_out_of_reach(&all[1], at_b).await;
    kept_aside(&all[1].pool).await;
    let mut given = std::collections::BTreeSet::new();
    for round in 0..3u8 {
        at_b_bob.open_space(at_b).await.unwrap();
        let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
        at_b_bob.submit(moved).await.unwrap();
        if round == 0 {
            // It had left as many free as it ever does: any other time fewer.
            moved_on_to(&all[1], first as i64 + (1 << 25)).await;
        }
        for n in 0..3 {
            let text = text_of(chat.channel, epoch, 10 + round * 10 + n);
            let id = sent(&mut at_b_bob, text).await.unwrap();
            assert!(given.last().is_none_or(|last| id > *last), "{id} again");
            given.insert(id);
        }
        // `moose restore` reads the last number of the database it replaces.
        let b = all.remove(1).restart_after(async |pool| {
            put_back(pool, round > 0).await;
        });
        let b = b.await;
        all.insert(1, b);
        let document = chat.bob.document_at("bob@b.example", 1);
        (at_b_bob, _) = Client::login_with(&all[1], &chat.bob, document).await;
        until_out_of_reach(&all[1], at_b).await;
    }
}

/// Has `server` go on in its message numbers after `last`.
async fn moved_on_to(server: &TestServer, last: i64) {
    sqlx::query("SELECT setval('messages_id_seq', $1)")
        .bind(last)
        .execute(&server.pool)
        .await
        .unwrap();
}

/// Where the hub that is gone had moved on further than a failover leaves
/// free, and the new one hadn't heard, the new one's numbers begin below what
/// other copies hold. Such a copy goes on all the same, knows what it lacks,
/// and gives nothing the first hub gave when it takes over in turn. What it
/// had and the second hub never got comes back then, once each.
#[tokio::test]
async fn a_copy_ahead_of_the_new_hub_goes_on_and_brings_back_what_that_one_lacked() {
    for days in [0, 8] {
        let mut t = took_over_after(false, 1 << 27).await;
        assert!(t.taken.first < t.given[2], "c is ahead: {:?}", t.taken);
        // Sent again by its app, but for the last two.
        let again = text_of(t.chat.channel, t.epoch, 3);
        let again = sent(&mut t.at_b_bob, again).await.unwrap();
        assert!(again < t.given[2]);
        until("c's copy to follow b", || async {
            followed_from(&t.all[2], t.at_c).await.as_deref() == Some(B)
                && texts(&t.all[2], t.at_c).await == texts(&t.all[1], t.at_b).await
        })
        .await;
        until_whole(&t.all[2], t.at_c, again).await;
        assert_eq!(highest(&t.all[2], t.at_c).await, again);
        let more = text_of(t.chat.channel, t.epoch, 9);
        let more = sent(&mut t.at_b_bob, more).await.unwrap();
        until("c's copy to go on", || async {
            highest(&t.all[2], t.at_c).await == more
        })
        .await;

        // The second hub goes too. Nothing is left once a week has passed.
        sqlx::query("UPDATE messages SET aside_at = aside_at - make_interval(days => $1)")
            .bind(days)
            .execute(&t.all[2].pool)
            .await
            .unwrap();
        swept(&t.all[2], t.at_c).await;
        t.all.remove(1).stop().await;
        let c = &t.all[1];
        until_out_of_reach(c, t.at_c).await;
        a_week_on(c).await;
        let document = t.carol.document_at("carol@c.example", 1);
        let (mut at_c_carol, _) = Client::login_with(c, &t.carol, document).await;
        at_c_carol.open_space(t.at_c).await.unwrap();
        let moved = failover_entry_naming(&mut at_c_carol, &t.carol, C, t.at_c, B).await;
        at_c_carol.submit(moved).await.unwrap();
        let mut expected = BTreeMap::from([
            (t.given[0], vec![1; 32]),
            (t.given[1], vec![2; 32]),
            (again, vec![3; 32]),
            (more, vec![9; 32]),
        ]);
        if days == 0 {
            expected.extend([(t.given[3], vec![4; 32]), (t.given[4], vec![5; 32])]);
        }
        assert_eq!(texts(c, t.at_c).await, expected, "{days} days");
        assert!(aside(c, t.at_c).await.is_empty());
        let ready = at_c_carol.open_space(t.at_c).await.unwrap();
        let own = ready.takeovers.last().unwrap();
        assert!(days > 0 || own.copied < t.given[3], "read on from {own:?}");
        let text = text_of(t.chat.channel, t.epoch, 10);
        let id = sent(&mut at_c_carol, text).await.unwrap();
        assert!(id > t.given[4], "{id} may have been given by a");
    }
}

/// The hourly upkeep of `space` at `server`.
async fn swept(server: &TestServer, space: u64) {
    let service = server.app.spaces.get(space).await.unwrap().unwrap();
    server.app.delivery.expire(&service).await.unwrap();
}

/// What the copy `space` at `server` has set aside, by the id it had.
async fn aside(server: &TestServer, space: u64) -> BTreeMap<u64, Vec<u8>> {
    let rows: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT -id, envelope FROM messages WHERE space = $1 AND id < 0")
            .bind(space as i64)
            .fetch_all(&server.pool)
            .await
            .unwrap();
    rows.into_iter().map(|(id, m)| (id as u64, m)).collect()
}

impl TookOver {
    /// Carol's home follows b, and has set aside what b never got.
    async fn followed(&self) {
        until("c's copy to follow b", || async {
            followed_from(&self.all[2], self.at_c).await.as_deref() == Some(B)
                && aside(&self.all[2], self.at_c).await.len() == 3
        })
        .await;
    }

    /// Carol's home takes over from b, which is gone too.
    async fn c_takes_over(&mut self) -> (Client, pb::Ready) {
        self.all.remove(1).stop().await;
        let c = &self.all[1];
        until_out_of_reach(c, self.at_c).await;
        a_week_on(c).await;
        let document = self.carol.document_at("carol@c.example", 1);
        let (mut client, _) = Client::login_with(c, &self.carol, document).await;
        client.open_space(self.at_c).await.unwrap();
        let moved = failover_entry_naming(&mut client, &self.carol, C, self.at_c, B).await;
        client.submit(moved).await.unwrap();
        let ready = client.open_space(self.at_c).await.unwrap();
        (client, ready)
    }

    async fn alice_at_b(&self) -> Client {
        let alice = &self.chat.alice;
        let document = alice.document_at("alice@a.example", 1);
        let (mut client, _) = Client::login_with(&self.all[1], alice, document).await;
        client.open_space(self.at_b).await.unwrap();
        client
    }

    fn deletion(&self, id: u64, n: u8) -> pb::SendMessage {
        pb::SendMessage {
            channel: self.chat.channel,
            epoch: self.epoch,
            envelope: vec![90; 32],
            deletes: vec![pb::Deletion {
                id,
                secret: vec![n; 32],
            }],
            ..Default::default()
        }
    }

    fn removal(&self, id: u64) -> Change {
        Change::DeleteMessage(pb::DeleteMessage {
            channel: self.chat.channel,
            message_id: id.to_be_bytes().to_vec(),
        })
    }
}

/// What was deleted never comes back, also where a failover lost it and
/// another copy has it still: by its sender or by a moderator, under the
/// number it had or the one it got when it was sent again, and whether or not
/// that copy read it before it was deleted.
#[tokio::test]
async fn nothing_deleted_after_a_failover_comes_back_from_another_copy() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum By {
        /// As its sender, by the number the lost hub gave.
        Sender,
        /// The same, once it was sent again.
        SenderAfterAll,
        /// As its sender, by the number it has since it was sent again.
        SenderAgain,
        Moderator,
        ModeratorAgain,
    }
    use By::*;
    let all = [
        Sender,
        SenderAfterAll,
        SenderAgain,
        Moderator,
        ModeratorAgain,
    ];
    let each = all.map(|by| {
        Box::pin(async move {
            let mut t = took_over(false).await;
            t.followed().await;
            // The fourth is a reply to the third.
            sqlx::query("UPDATE messages SET thread = $2 WHERE space = $1 AND id = -$3")
                .bind(t.at_c as i64)
                .bind(t.given[2] as i64)
                .bind(t.given[3] as i64)
                .execute(&t.all[2].pool)
                .await
                .unwrap();
            let c = t.all.remove(2);
            let (chat, epoch, lost) = (t.chat.channel, t.epoch, t.given[2]);
            let c = c
                .restart_after(async |_| {
                    let mut alice = t.alice_at_b().await;
                    let mut id = lost;
                    if matches!(by, SenderAfterAll | SenderAgain | ModeratorAgain) {
                        id = sent(&mut t.at_b_bob, text_of(chat, epoch, 3))
                            .await
                            .unwrap();
                    }
                    let named = if by == SenderAfterAll { lost } else { id };
                    let refused = match by {
                        Sender | SenderAfterAll | SenderAgain => {
                            let deletion = t.deletion(named, 3);
                            sent(&mut t.at_b_bob, deletion).await.err()
                        }
                        Moderator | ModeratorAgain => {
                            let entry = alice.entry(&t.chat.alice.identity, t.removal(named)).await;
                            alice.submit(entry).await.err()
                        }
                    };
                    // Told that it was lost, where nothing was here.
                    let told = refused.map(|e| code(&e));
                    let expected = matches!(by, Sender | Moderator).then_some(ErrorCode::NotFound);
                    assert_eq!(told, expected, "{by:?}");
                    assert_eq!(texts(&t.all[1], t.at_b).await.len(), 2, "{by:?}");
                    if by == Sender {
                        // Another device of theirs, which hasn't heard, sends it.
                        let again = text_of(chat, epoch, 3);
                        let answer = t.at_b_bob.request(Request::SendMessage(again)).await;
                        let Ok(Reply::MessageAccepted(accepted)) = answer else {
                            panic!("{answer:?}");
                        };
                        assert!(!accepted.deleted.is_empty(), "{accepted:?}");
                        assert_eq!(texts(&t.all[1], t.at_b).await.len(), 2);
                    }
                    // The upkeep takes no place away that says it, also
                    // where the copy is away for longer than it keeps any.
                    sqlx::query("UPDATE takeovers SET at = at - interval '30 days'")
                        .execute(&t.all[1].pool)
                        .await
                        .unwrap();
                    swept(&t.all[1], t.at_b).await;
                })
                .await;
            t.all.insert(2, c);
            let head = log_head(&t.all[1], t.at_b).await;
            let last = sent(&mut t.at_b_bob, text_of(chat, epoch, 9))
                .await
                .unwrap();
            until("c's copy to go on", || async {
                log_head(&t.all[2], t.at_c).await == head
                    && highest(&t.all[2], t.at_c).await == last
            })
            .await;
            let mut expected = BTreeMap::from([
                (t.given[0], vec![1; 32]),
                (t.given[1], vec![2; 32]),
                (last, vec![9; 32]),
            ]);
            assert_eq!(texts(&t.all[2], t.at_c).await, expected, "{by:?}");
            t.c_takes_over().await;
            // A moderator takes the thread away, a sender what is their own.
            if !matches!(by, Moderator | ModeratorAgain) {
                expected.insert(t.given[3], vec![4; 32]);
            }
            expected.insert(t.given[4], vec![5; 32]);
            assert_eq!(texts(&t.all[1], t.at_c).await, expected, "{by:?}");
            assert!(aside(&t.all[1], t.at_c).await.is_empty());
        })
    });
    futures_util::future::join_all(each).await;
}

/// What a copy has set aside is like any other message: it goes when its time
/// is over, by its community's retention, and a week after the failover but
/// where it is older, counts in what the copy holds, and keeps its files.
#[tokio::test]
async fn what_is_set_aside_goes_by_all_that_messages_go_by() {
    let mut t = took_over(false).await;
    t.followed().await;
    let (c, ids) = (&t.all[2], &t.given[2..]);
    let on = async |sql: &str, id: u64| {
        sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
            .bind(t.at_c as i64)
            .bind(id as i64)
            .execute(&c.pool)
            .await
            .unwrap()
            .rows_affected()
    };
    for id in ids {
        let file = "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                        read_hash, complete, message, attached_at, created_at)
                    VALUES (substr(sha256(int8send($2)), 1, 16), $1, 1, '', 5, sha256(''), 0, sha256(''),
                            true, -$2, 1, 1)";
        assert_eq!(on(file, *id).await, 1);
    }
    sqlx::query("UPDATE media_usage SET bytes = bytes + 15")
        .execute(&c.pool)
        .await
        .unwrap();
    let files = async || -> Vec<i64> {
        c.app.media.sweep(now()).await.unwrap();
        sqlx::query_scalar("SELECT message FROM blobs WHERE space = $1 ORDER BY message DESC")
            .bind(t.at_c as i64)
            .fetch_all(&c.pool)
            .await
            .unwrap()
    };
    let there = |ids: &[u64]| ids.iter().map(|id| -(*id as i64)).collect::<Vec<i64>>();
    swept(c, t.at_c).await;
    assert_eq!(files().await, there(ids));
    // One is from long before the failover, so no week ends it.
    let old = "UPDATE messages SET aside_at = NULL WHERE space = $1 AND id = -$2";
    assert_eq!(on(old, ids[0]).await, 1);
    let over = "UPDATE messages SET expires_at = 1 WHERE space = $1 AND id = -$2";
    assert_eq!(on(over, ids[1]).await, 1);
    moose_server::expiry::sweep(&c.app, now()).await.unwrap();
    assert_eq!(files().await, there(&[ids[0], ids[2]]));
    let week =
        "UPDATE messages SET aside_at = aside_at - interval '8 days' WHERE space = $1 AND $2 > 0";
    on(week, 1).await;
    swept(c, t.at_c).await;
    assert_eq!(files().await, there(&ids[..1]));
    assert_eq!(aside(c, t.at_c).await.len(), 1);
    let (_, ready) = t.c_takes_over().await;
    let c = &t.all[1];
    let back: Vec<i64> = sqlx::query_scalar("SELECT message FROM blobs WHERE space = $1")
        .bind(t.at_c as i64)
        .fetch_all(&c.pool)
        .await
        .unwrap();
    assert_eq!(back, [t.given[2] as i64]);
    assert_eq!(texts(c, t.at_c).await.len(), 3);
    assert!(ready.takeovers.last().unwrap().copied < t.given[2]);
}

/// Has the server of `pool` end at its write number `last` from now on: that
/// one fails with its connection, and so does each after it.
async fn ends_at_write(pool: &sqlx::PgPool, last: i64) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE SEQUENCE writes; CREATE TABLE ends_at AS SELECT {last}::bigint AS n;
         CREATE FUNCTION a_write() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
             IF nextval('writes') >= (SELECT n FROM ends_at) THEN
                 PERFORM pg_terminate_backend(pg_backend_pid());
                 RAISE EXCEPTION 'the server has ended';
             END IF;
             RETURN NULL;
         END $$;
         DO $$ DECLARE t text; BEGIN
             FOREACH t IN ARRAY ARRAY['messages', 'spaces', 'takeovers', 'groups', 'group_commits',
                 'deleted_sends', 'governance_log', 'blobs', 'failover_notices'] LOOP
                 EXECUTE format('CREATE TRIGGER a_write BEFORE INSERT OR UPDATE OR DELETE ON %I
                     FOR EACH STATEMENT EXECUTE FUNCTION a_write()', t);
             END LOOP;
         END $$;"
    )))
    .execute(pool)
    .await
    .unwrap();
}

/// How many writes the server of `pool` made, and which is to be its last.
async fn writes(pool: &sqlx::PgPool) -> (i64, i64) {
    sqlx::query_as("SELECT w.last_value, e.n FROM writes w, ends_at e")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn end_at(pool: &sqlx::PgPool, last: i64) {
    sqlx::query("UPDATE ends_at SET n = $1")
        .bind(last)
        .execute(pool)
        .await
        .unwrap();
}

impl TookOver {
    /// Waits until `done` of server `n`, which is started again where it ended
    /// at a write ([`ends_at_write`]). Whether it was.
    async fn until_done(
        &mut self,
        n: usize,
        what: &str,
        done: impl AsyncFn(&TestServer) -> bool,
    ) -> bool {
        let mut again = false;
        let since = std::time::Instant::now();
        loop {
            again |= self.again_where_ended(n).await;
            if done(&self.all[n]).await {
                return again;
            }
            assert!(since.elapsed() < Duration::from_secs(150), "{what}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn again_where_ended(&mut self, n: usize) -> bool {
        let (made, last) = writes(&self.all[n].pool).await;
        if made < last {
            return false;
        }
        println!("ended at write {made}");
        let ended = self.all.remove(n);
        let there = ended
            .restart_after(async |pool| {
                end_at(pool, i64::MAX).await;
                lease_over(pool).await;
            })
            .await;
        self.all.insert(n, there);
        true
    }
}

/// A copy follows a new hub, sets aside what that one lacks, and takes over
/// from it, and ends at one of the writes it makes for that, with all that is
/// under way: started again, it comes to the same as one that never ended.
/// Returns how many writes there were.
async fn ends_at_a_write_on_the_way(last: i64) -> i64 {
    let mut t = took_over_once(
        false,
        0,
        |_, _, _| {},
        async |all| {
            ends_at_write(&all[2].pool, last).await;
        },
    )
    .await;
    let (at_c, at_b) = (t.at_c, t.at_b);
    let follows = async |c: &TestServer| followed_from(c, at_c).await.as_deref() == Some(B);
    t.until_done(2, "c's copy to follow b", follows).await;
    let again = sent(&mut t.at_b_bob, text_of(t.chat.channel, t.epoch, 3)).await;
    let again = again.unwrap();
    let deletion = t.deletion(t.given[3], 4);
    let e = sent(&mut t.at_b_bob, deletion).await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::NotFound, "{e:?}");
    let more = sent(&mut t.at_b_bob, text_of(t.chat.channel, t.epoch, 9)).await;
    let more = more.unwrap();
    let as_b = texts(&t.all[1], at_b).await;
    let goes_on = async |c: &TestServer| texts(c, at_c).await == as_b;
    t.until_done(2, "c's copy to go on", goes_on).await;
    t.all.remove(1).stop().await;
    let out_of_reach = async |c: &TestServer| {
        sqlx::query_scalar(
            "SELECT coalesce(hub_unreachable_since < now() - interval '1 second', false)
             FROM spaces WHERE id = $1",
        )
        .bind(at_c as i64)
        .fetch_one(&c.pool)
        .await
        .unwrap()
    };
    t.until_done(1, "b to be out of reach", out_of_reach).await;
    // What the test and people's sign-ins write doesn't count.
    let left = {
        let (made, last) = writes(&t.all[1].pool).await;
        end_at(&t.all[1].pool, i64::MAX).await;
        last.saturating_sub(made).max(1)
    };
    a_week_on(&t.all[1]).await;
    let document = t.carol.document_at("carol@c.example", 1);
    let (mut client, _) = Client::login_with(&t.all[1], &t.carol, document.clone()).await;
    client.open_space(at_c).await.unwrap();
    let moved = failover_entry_naming(&mut client, &t.carol, C, at_c, B).await;
    let (made, _) = writes(&t.all[1].pool).await;
    end_at(&t.all[1].pool, made.saturating_add(left)).await;
    let taken = client.submit(moved).await;
    let ended = t.again_where_ended(1).await;
    assert!(ended || taken.is_ok(), "{taken:?}");
    let all = writes(&t.all[1].pool).await.0;
    end_at(&t.all[1].pool, i64::MAX).await;
    drop(client);
    let (mut client, _) = Client::login_with(&t.all[1], &t.carol, document).await;
    let mut ready = client.open_space(at_c).await.unwrap();
    if ready.takeovers.len() < 2 {
        assert!(taken.is_err(), "write {last}: it said that it took over");
        until_out_of_reach(&t.all[1], at_c).await;
        let moved = failover_entry_naming(&mut client, &t.carol, C, at_c, B).await;
        client.submit(moved).await.unwrap();
        ready = client.open_space(at_c).await.unwrap();
    }
    let own = ready.takeovers.last().unwrap();
    assert!(own.copied < t.given[4], "write {last}: {own:?}");
    let expected = BTreeMap::from([
        (t.given[0], vec![1; 32]),
        (t.given[1], vec![2; 32]),
        (t.given[4], vec![5; 32]),
        (again, vec![3; 32]),
        (more, vec![9; 32]),
    ]);
    let c = &t.all[1];
    assert_eq!(texts(c, at_c).await, expected, "write {last}");
    assert!(aside(c, at_c).await.is_empty(), "write {last}");
    let next = sent(&mut client, text_of(t.chat.channel, t.epoch, 10)).await;
    assert!(next.unwrap() > more.max(t.given[4]), "write {last}");
    all
}

/// A copy whose server's clock was a year ahead goes on once it is right again:
/// it follows the hub, and takes over from it once that is gone.
#[tokio::test]
async fn a_copy_goes_on_once_its_clock_that_was_ahead_is_right() {
    let mut t = took_over(false).await;
    t.followed().await;
    let ahead = async |c: TestServer, of: &'static str| {
        let sql = format!("UPDATE spaces SET {of} = now() + interval '1 year' WHERE replica");
        c.restart_after(async |pool| {
            let done = sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await;
            assert!(done.unwrap().rows_affected() > 0);
        })
        .await
    };
    let c = t.all.remove(2);
    let c = ahead(c, "progress_at").await;
    t.all.insert(2, c);
    let more = sent(&mut t.at_b_bob, text_of(t.chat.channel, t.epoch, 9)).await;
    let more = more.unwrap();
    until("c's copy to go on", || async {
        highest(&t.all[2], t.at_c).await == more
    })
    .await;
    t.all.remove(1).stop().await;
    until_out_of_reach(&t.all[1], t.at_c).await;
    let c = t.all.remove(1);
    // It heard of b then too.
    for began in ["- interval '1 day'", "+ interval '1 year'"] {
        let sql = format!(
            "INSERT INTO peer_contact (space, domain, started_at, last_at)
             VALUES ($1, '{B}', now() {began}, now() + interval '1 year')"
        );
        let sql = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(t.at_c as i64);
        sql.execute(&c.pool).await.unwrap();
    }
    let c = ahead(c, "hub_unreachable_since").await;
    t.all.insert(1, c);
    until_out_of_reach(&t.all[1], t.at_c).await;
    until("contact yet to come to be over", || async {
        let ahead = "SELECT count(*) FROM peer_contact WHERE last_at > now()";
        let ahead: i64 = sqlx::query_scalar(ahead)
            .fetch_one(&t.all[1].pool)
            .await
            .unwrap();
        ahead == 0
    })
    .await;
}

/// A server whose database's clock is years behind or ahead follows a hub and
/// takes over from it as any other: nothing it held is refused or lost.
#[tokio::test]
async fn a_copy_by_a_wrong_clock_follows_and_takes_over() {
    for wrong in ["- interval '10 years'", "+ interval '3 years'"] {
        let mut t = took_over_after(false, 1 << 40).await;
        t.followed().await;
        let c = t.all.remove(2);
        let c = c
            .restart_after(async |pool| {
                let sql = format!(
                    "CREATE FUNCTION public.now() RETURNS timestamptz LANGUAGE sql STABLE
                         AS $$ SELECT pg_catalog.now() {wrong} $$;
                     DO $$ DECLARE c record; BEGIN
                         EXECUTE format('ALTER DATABASE %I SET search_path = public, pg_catalog', current_database());
                         PERFORM set_config('search_path', 'public, pg_catalog', false);
                         FOR c IN SELECT table_name AS t, column_name AS n FROM information_schema.columns
                                  WHERE table_schema = 'public' AND column_default IN ('now()', 'pg_catalog.now()') LOOP
                             EXECUTE format('ALTER TABLE %I ALTER %I SET DEFAULT now()', c.t, c.n);
                         END LOOP;
                     END $$;
                     UPDATE spaces SET progress_at = NULL, hub_unreachable_since = NULL;
                     SELECT pg_terminate_backend(pid) FROM pg_stat_activity
                     WHERE datname = current_database() AND pid <> pg_backend_pid()"
                );
                sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(pool).await.unwrap();
                // The server's own is the same one: it sees that it jumped.
                if wrong.starts_with('+') {
                    let last = moose_server::gateway::now_seconds() - 3 * 31_557_600;
                    let kept = serde_json::json!({ "at": last }).to_string();
                    let name = moose_server::expiry::CLOCK;
                    moose_server::db::set_setting(pool, name, kept.as_bytes())
                        .await
                        .unwrap();
                }
                // This one, which was there before, last.
                let _ = sqlx::query("SELECT pg_terminate_backend(pg_backend_pid())")
                    .execute(pool)
                    .await;
                let wrong: bool = sqlx::query_scalar("SELECT now() <> pg_catalog.now()")
                    .fetch_one(pool)
                    .await
                    .unwrap();
                assert!(wrong);
            })
            .await;
        t.all.insert(2, c);
        let again = sent(&mut t.at_b_bob, text_of(t.chat.channel, t.epoch, 3)).await;
        let again = again.unwrap();
        // As from a server that gave numbers past what a wrong clock allows.
        moved_on_to(&t.all[1], 1 << 41).await;
        let more = sent(&mut t.at_b_bob, text_of(t.chat.channel, t.epoch, 9)).await;
        let more = more.unwrap();
        until("c's copy to go on", || async {
            highest(&t.all[2], t.at_c).await == more
        })
        .await;
        let (mut client, ready) = t.c_takes_over().await;
        assert_eq!(ready.takeovers.len(), 2, "{wrong}");
        let expected = BTreeMap::from([
            (t.given[0], vec![1; 32]),
            (t.given[1], vec![2; 32]),
            (t.given[3], vec![4; 32]),
            (t.given[4], vec![5; 32]),
            (again, vec![3; 32]),
            (more, vec![9; 32]),
        ]);
        assert_eq!(texts(&t.all[1], t.at_c).await, expected, "{wrong}");
        let next = sent(&mut client, text_of(t.chat.channel, t.epoch, 10)).await;
        assert!(next.unwrap() > more, "{wrong}");
    }
}

/// Of the writes there are, half a dozen, all at once so that it ends within
/// about a minute; as many as MOOSE_TEST_WRITES says.
#[tokio::test]
async fn a_copy_that_ends_at_any_write_as_it_follows_or_takes_over_loses_nothing() {
    use futures_util::StreamExt as _;
    let all = ends_at_a_write_on_the_way(i64::MAX).await;
    let tried = std::env::var("MOOSE_TEST_WRITES").map_or(6, |n| n.parse().unwrap());
    let step = (all / tried).max(1);
    println!("{all} writes, every {step}th");
    let each = (1..=all).step_by(step as usize);
    let mut each = futures_util::stream::iter(each.map(ends_at_a_write_on_the_way)).buffered(6);
    while each.next().await.is_some() {}
}

/// Servers of several processes each follow one that took over, and take over
/// in turn, as one of a single process does: whichever of them its members are
/// at, all are told, no text is lost or doubled, and no number is given twice.
#[tokio::test]
async fn servers_of_several_processes_follow_and_take_over_as_one() {
    let valkey = std::env::var("MOOSE_TEST_VALKEY_URL")
        .expect("set MOOSE_TEST_VALKEY_URL, as tests/fanout.rs has it");
    let shared = |_: usize, _: &[TestServer], c: &mut Config| c.valkey_url = Some(valkey.clone());
    let mut t = took_over_once(false, 0, shared, async |_| ()).await;
    let beside = async |of: &TestServer| {
        let config = of.app.config.clone();
        TestServer::start_configured(of.pool.clone(), |c| *c = config).await
    };
    let (b, c) = (beside(&t.all[1]).await, beside(&t.all[2]).await);
    let (channel, epoch, at_c) = (t.chat.channel, t.epoch, t.at_c);
    async fn at(server: &TestServer, person: &Person, called: &str, space: u64) -> Client {
        let document = person.document_at(called, 1);
        let (mut client, _) = Client::login_with(server, person, document).await;
        client.open_space(space).await.unwrap();
        client
    }
    // Each tries until it is taken, as apps do.
    async fn all_sent(mut client: Client, texts: Vec<pb::SendMessage>) -> (Client, Vec<u64>) {
        let mut given = Vec::new();
        for text in texts {
            let since = std::time::Instant::now();
            given.push(loop {
                match sent(&mut client, text.clone()).await {
                    Ok(id) => break id,
                    Err(e) => assert!(since.elapsed() < Duration::from_secs(20), "{e:?}"),
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            });
        }
        (client, given)
    }
    let some = |numbers: std::ops::Range<u8>| -> Vec<pb::SendMessage> {
        numbers.map(|n| text_of(channel, epoch, n)).collect()
    };

    let one = at(&t.all[1], &t.chat.bob, "bob@b.example", t.at_b).await;
    let other = at(&b, &t.chat.bob, "bob@b.example", t.at_b).await;
    // The third again, by both.
    let (one, other) = tokio::join!(
        all_sent(one, [some(3..4), some(20..40)].concat()),
        all_sent(other, [some(3..4), some(40..60)].concat())
    );
    assert_eq!(one.1[0], other.1[0]);
    let mut expected = texts(&t.all[1], t.at_b).await;
    assert_eq!(expected.len(), 2 + 1 + 40);
    until("c's copy to follow", || async {
        texts(&t.all[2], at_c).await == expected
    })
    .await;
    drop((one.0, other.0));
    b.stop().await;
    t.all.remove(1).stop().await;
    let first = &t.all[1];
    until_out_of_reach(first, at_c).await;
    a_week_on(first).await;

    let here = at(first, &t.carol, "carol@c.example", at_c).await;
    let mut there = at(&c, &t.carol, "carol@c.example", at_c).await;
    let mut listening = at(first, &t.carol, "carol@c.example", at_c).await;
    let moved = failover_entry_naming(&mut there, &t.carol, C, at_c, B).await;
    let taking = async {
        there.submit(moved).await.unwrap();
        all_sent(there, some(60..80)).await
    };
    let ((_, one), (_, other)) = tokio::join!(all_sent(here, some(80..100)), taking);
    let given: std::collections::BTreeSet<u64> = one.iter().chain(&other).copied().collect();
    assert_eq!(given.len(), 40);
    assert!(given.iter().all(|id| *id > t.given[4]));
    expected.extend((3..5).map(|n| (t.given[n], vec![n as u8 + 1; 32])));
    expected.extend((80..100).zip(&one).map(|(n, id)| (*id, vec![n; 32])));
    expected.extend((60..80).zip(&other).map(|(n, id)| (*id, vec![n; 32])));
    assert_eq!(texts(first, at_c).await, expected);
    assert!(aside(first, at_c).await.is_empty());
    let mut left = given;
    while !left.is_empty() {
        let id = listening.event_where(|e| match e {
            pb::event::Event::Message(m) => Some(m.id),
            _ => None,
        });
        left.remove(
            &tokio::time::timeout(Duration::from_secs(10), id)
                .await
                .expect("all are told"),
        );
    }
}

/// While what was set aside comes back, people's apps already send: new texts,
/// and those again that they know to be lost. Each stands there once, by the
/// number its app was told.
#[tokio::test]
async fn what_comes_back_beside_new_messages_stands_there_once() {
    let mut t = took_over(false).await;
    t.followed().await;
    let document = t.carol.document_at("carol@c.example", 1);
    let numbers: Vec<u8> = (3..=5).chain(20..40).collect();
    let mut sending = Vec::new();
    for turn in 0..4 {
        let (mut client, _) = Client::login_with(&t.all[2], &t.carol, document.clone()).await;
        client.open_space(t.at_c).await.unwrap();
        let (channel, epoch) = (t.chat.channel, t.epoch);
        let mut numbers = numbers.clone();
        numbers.rotate_left(turn);
        sending.push(tokio::spawn(async move {
            let mut told = BTreeMap::new();
            for n in numbers {
                let id = loop {
                    match sent(&mut client, text_of(channel, epoch, n)).await {
                        Ok(id) => break id,
                        Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
                    }
                };
                told.insert(n, id);
            }
            told
        }));
    }
    t.c_takes_over().await;
    let mut all = Vec::new();
    for told in sending {
        let told = tokio::time::timeout(Duration::from_secs(60), told).await;
        all.push(told.expect("all are taken").unwrap());
    }
    assert!(all.iter().all(|told| *told == all[0]), "{all:?}");
    let mut expected = BTreeMap::from([(t.given[0], vec![1; 32]), (t.given[1], vec![2; 32])]);
    expected.extend(all[0].iter().map(|(n, id)| (*id, vec![*n; 32])));
    assert_eq!(texts(&t.all[1], t.at_c).await, expected);
    assert!(aside(&t.all[1], t.at_c).await.is_empty());
}

/// A planned move to a server that has set something aside brings it back as
/// well: the hub before never had it, and nobody else may.
#[tokio::test]
async fn a_planned_move_brings_back_what_was_set_aside() {
    let mut t = took_over(false).await;
    t.followed().await;
    let again = sent(&mut t.at_b_bob, text_of(t.chat.channel, t.epoch, 5)).await;
    let again = again.unwrap();
    let document = t.carol.document_at("carol@c.example", 1);
    let (mut carol, _) = Client::login_with(&t.all[2], &t.carol, document).await;
    let at_c = until_ready_to_move(&mut carol, B, t.at_b, &t.chat.root).await;
    assert_eq!(at_c, t.at_c);
    a_week_on(&t.all[1]).await;
    move_there(&mut t.at_b_bob, &t.chat.bob, C, at_c).await;
    until_open(&mut carol, at_c).await;
    let expected = BTreeMap::from([
        (t.given[0], vec![1; 32]),
        (t.given[1], vec![2; 32]),
        (t.given[2], vec![3; 32]),
        (t.given[3], vec![4; 32]),
        (again, vec![5; 32]),
    ]);
    // Opened to read already before it lands.
    until("the conversation to land with all of them", || async {
        texts(&t.all[2], at_c).await == expected
    })
    .await;
    assert!(aside(&t.all[2], at_c).await.is_empty());
    let id = sent_once_landed(&mut carol, text_of(t.chat.channel, t.epoch, 9)).await;
    assert!(id.unwrap() > again);
}

/// A copy that hears of a failover from the hub before, which is back and gave
/// way, takes the whole log from there, and nothing of where the new one went
/// on. It asks that one, though nobody writes there, and sets aside what it
/// never got.
#[tokio::test]
async fn a_copy_told_of_a_failover_by_the_hub_before_asks_the_new_one_about_it() {
    let (to_b, to_c) = (Recorder::start().await, Recorder::start().await);
    let (cut, mut closed) = (std::cell::OnceCell::new(), [None, None]);
    let mut t = took_over_with(
        false,
        0,
        |i, _, config| match i {
            1 => to_c.between(config, C),
            2 => to_b.between(config, B),
            _ => {}
        },
        async |_| {
            closed = [to_b.closes(), to_c.closes()];
        },
        |way| cut.set(way).unwrap(),
    )
    .await;
    // Nobody was at the first hub since, by all it can see.
    for sql in [
        "UPDATE messages SET server_time = server_time - 3600",
        "DELETE FROM peer_contact",
        "UPDATE governance_log SET appended_at = appended_at - interval '8 days'",
    ] {
        let sql = sqlx::query(sql).execute(&t.all[0].pool);
        sql.await.unwrap();
    }
    cut.get().unwrap().send_replace(false);
    tell_now(&t.all[1]).await;
    until("c to follow b by a's word", || async {
        followed_from(&t.all[2], t.at_c).await.as_deref() == Some(B)
    })
    .await;
    assert!(aside(&t.all[2], t.at_c).await.is_empty(), "b said nothing");
    let [b, c] = closed;
    to_b.opens(b);
    to_c.opens(c);
    t.followed().await;
    assert_eq!(
        texts(&t.all[2], t.at_c).await,
        texts(&t.all[1], t.at_b).await
    );
    let last = sent(&mut t.at_b_bob, text_of(t.chat.channel, t.epoch, 9)).await;
    let last = last.unwrap();
    until("c's copy to go on", || async {
        highest(&t.all[2], t.at_c).await == last
    })
    .await;
}

/// Has `server` store no message of `space` from number `from` on, as if its
/// hub were gone just then, until [`takes_all`]; each it was to is counted.
async fn takes_none_from(pool: &sqlx::PgPool, space: u64, from: u64) {
    let sql = format!(
        "DROP TRIGGER IF EXISTS takes_none ON messages;
         DROP FUNCTION IF EXISTS takes_none;
         DROP SEQUENCE IF EXISTS tried;
         CREATE SEQUENCE tried;
         CREATE FUNCTION takes_none() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
             PERFORM nextval('tried'); RAISE 'none for now'; END $$;
         CREATE TRIGGER takes_none BEFORE INSERT ON messages FOR EACH ROW
             WHEN (NEW.space = {space} AND NEW.id >= {from}) EXECUTE FUNCTION takes_none();"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(pool)
        .await
        .unwrap();
}

async fn until_tried(server: &TestServer) {
    until("a copy to try to store more", || async {
        let tried: Option<i64> = sqlx::query_scalar("SELECT pg_sequence_last_value('tried')")
            .fetch_one(&server.pool)
            .await
            .unwrap();
        tried.is_some()
    })
    .await;
}

async fn takes_all(server: &TestServer) {
    sqlx::raw_sql(
        "DROP TRIGGER takes_none ON messages; DROP FUNCTION takes_none; DROP SEQUENCE tried;",
    )
    .execute(&server.pool)
    .await
    .unwrap();
}

/// A copy that has nothing of what its conversation's new hub has goes on
/// from there all the same, also where it was started again before it read the
/// first of it, and shows what it has until then.
#[tokio::test]
async fn a_copy_with_nothing_of_the_new_hub_s_goes_on_after_a_restart() {
    let mut t = took_over(false).await;
    let c = t.all.remove(2);
    let sent_there = std::cell::Cell::new(0);
    let c = c
        .restart_after(async |pool| {
            // Neither has what the first hub gave b.
            for (pool, space) in [(pool, t.at_c), (&t.all[1].pool, t.at_b)] {
                sqlx::query("DELETE FROM messages WHERE space = $1 AND id <= $2")
                    .bind(space as i64)
                    .bind(t.given[1] as i64)
                    .execute(pool)
                    .await
                    .unwrap();
            }
            // It never took what c tells of, if c heard already.
            sqlx::query(
                "UPDATE messages SET id = -id, channel = -channel WHERE space = $1 AND id < 0",
            )
            .bind(t.at_c as i64)
            .execute(pool)
            .await
            .unwrap();
            sqlx::query("DELETE FROM takeovers")
                .execute(pool)
                .await
                .unwrap();
            sqlx::query("DELETE FROM messages WHERE space = $1 AND channel = 0")
                .bind(t.at_c as i64)
                .execute(pool)
                .await
                .unwrap();
            let text = text_of(t.chat.channel, t.epoch, 9);
            sent_there.set(sent(&mut t.at_b_bob, text).await.unwrap());
            takes_none_from(pool, t.at_c, 1).await;
        })
        .await;
    until_tried(&c).await;
    let (shown, kept) = (texts(&c, t.at_c).await, aside(&c, t.at_c).await);
    assert_eq!((shown.len(), kept.len()), (0, 3));
    let c = c.restart_with(|_| {}).await;
    takes_all(&c).await;
    let last = sent_there.get();
    until("c's copy to go on", || async {
        texts(&c, t.at_c).await == BTreeMap::from([(last, vec![9; 32])])
    })
    .await;
    assert_eq!(aside(&c, t.at_c).await.len(), 3);
}

/// A deletion the new hub never got is carried out where the copy that has it
/// takes over: what it names was sent again meanwhile, by a device that hadn't
/// heard.
#[tokio::test]
async fn a_deletion_brought_back_is_carried_out() {
    let mut t = took_over(false).await;
    t.followed().await;
    // As c had it from the first hub.
    let deletes = pb::Deletions {
        deletions: t.deletion(t.given[2], 3).deletes,
    };
    sqlx::query(
        "WITH gone AS (DELETE FROM messages WHERE space = $1 AND id = -$2)
         INSERT INTO messages (space, id, channel, sender_device, epoch, envelope, server_time, deletes, aside_at)
         VALUES ($1, -$3 - 1, -$4, '', $5, 'x', $6, $7, now())",
    )
    .bind(t.at_c as i64)
    .bind(t.given[2] as i64)
    .bind(t.given[4] as i64)
    .bind(t.chat.channel as i64)
    .bind(t.epoch as i64)
    .bind(now() as i64)
    .bind(deletes.encode_to_vec())
    .execute(&t.all[2].pool)
    .await
    .unwrap();
    let again = text_of(t.chat.channel, t.epoch, 3);
    let again = sent(&mut t.at_b_bob, again).await.unwrap();
    until("c's copy to take it", || async {
        texts(&t.all[2], t.at_c).await.contains_key(&again)
    })
    .await;
    t.c_takes_over().await;
    let expected = BTreeMap::from([
        (t.given[0], vec![1; 32]),
        (t.given[1], vec![2; 32]),
        (t.given[3], vec![4; 32]),
        (t.given[4], vec![5; 32]),
    ]);
    assert_eq!(texts(&t.all[1], t.at_c).await, expected);
}

/// What is set aside is known by what it says, not by its number: another
/// message may have that. Set aside after one that had the same, a message
/// takes its own replies along, and leaves the other's.
#[tokio::test]
async fn two_messages_of_one_number_set_aside_stay_apart() {
    let mut t = took_over(false).await;
    t.followed().await;
    let of_c = |sql: &'static str| {
        sqlx::query(sql)
            .bind(t.at_c as i64)
            .bind(t.given[2] as i64)
            .bind(t.given[3] as i64)
    };
    // The fourth is a reply to the third.
    let sql = "UPDATE messages SET thread = $2 WHERE space = $1 AND id = -$3";
    of_c(sql).execute(&t.all[2].pool).await.unwrap();
    let c = t.all.remove(2);
    let c = c
        .restart_after(async |pool| {
            // A hub between gave both numbers to others, a reply too.
            let sql = "INSERT INTO messages (space, id, channel, sender_device, epoch, envelope, server_time, thread)
                       SELECT $1, n, -m.channel, '', m.epoch, 'o' || n::text::bytea, m.server_time,
                              CASE WHEN n = $3 THEN $2 ELSE 0 END
                       FROM messages m, unnest(ARRAY[$2, $3]) n WHERE m.space = $1 AND m.id = -$2";
            of_c(sql).execute(pool).await.unwrap();
            let sql = "UPDATE takeovers SET compared = false, trust = 0 WHERE space = $1 AND $2 + $3 > 0";
            of_c(sql).execute(pool).await.unwrap();
        })
        .await;
    until("c's copy to set them aside", || async {
        aside(&c, t.at_c).await.len() == 5
    })
    .await;
    let threads: Vec<(i64, i64, bool)> = sqlx::query_as(
        "SELECT -id, thread, length(envelope) = 32 FROM messages WHERE space = $1 AND id < 0 AND thread > 0",
    )
    .bind(t.at_c as i64)
    .fetch_all(&c.pool)
    .await
    .unwrap();
    assert_eq!(threads.len(), 2, "{threads:?}");
    for (id, root, first) in threads {
        let root: Vec<u8> =
            sqlx::query_scalar("SELECT envelope FROM messages WHERE space = $1 AND id = -$2")
                .bind(t.at_c as i64)
                .bind(root)
                .fetch_one(&c.pool)
                .await
                .unwrap();
        assert_eq!(root == vec![3; 32], first, "{id} is under {root:?}");
    }
    t.all.insert(2, c);

    // Under the third's number a moderator deleted something else at b.
    let c = t.all.remove(2);
    let c = c
        .restart_after(async |pool| {
            let sql = "INSERT INTO messages (space, id, channel, sender_device, epoch, envelope, server_time, deleted_hash)
                       SELECT space, $2, 0, '', 0, '', 0, sha256('other') FROM messages WHERE space = $1 LIMIT 1";
            sqlx::query(sql)
                .bind(t.at_b as i64)
                .bind(t.given[2] as i64)
                .execute(&t.all[1].pool)
                .await
                .unwrap();
            let sql = "UPDATE spaces SET replica_checked = $2 - 1 WHERE id = $1 AND $3 > 0";
            of_c(sql).execute(pool).await.unwrap();
        })
        .await;
    let last = sent(&mut t.at_b_bob, text_of(t.chat.channel, t.epoch, 9)).await;
    until_whole(&c, t.at_c, last.unwrap()).await;
    let place: i64 =
        sqlx::query_scalar("SELECT count(*) FROM messages WHERE space = $1 AND id = $2")
            .bind(t.at_c as i64)
            .bind(t.given[2] as i64)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(place, 1, "c read it");
    assert!(
        aside(&c, t.at_c)
            .await
            .values()
            .any(|text| *text == vec![3; 32])
    );
}

/// What its hub has after all comes back in its place, with the files it has
/// here: that hub needn't have them.
#[tokio::test]
async fn what_the_hub_has_after_all_comes_back_with_its_files() {
    let mut t = took_over(false).await;
    t.followed().await;
    let c = t.all.remove(2);
    let c = c
        .restart_after(async |pool| {
            for sql in [
                "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                                    read_hash, complete, message, attached_at, created_at)
                 VALUES (substr(sha256(int8send($2)), 1, 16), $1, 1, '', 5, sha256(''), 0, sha256(''),
                         true, -$2, 1, 1)",
                "UPDATE media_usage SET bytes = bytes + 5 WHERE $1 > 0 AND $2 > 0",
                "UPDATE spaces SET replica_checked = $2 - 1 WHERE id = $1",
            ] {
                sqlx::query(sql)
                    .bind(t.at_c as i64)
                    .bind(t.given[2] as i64)
                    .execute(pool)
                    .await
                    .unwrap();
            }
            let text = text_of(t.chat.channel, t.epoch, 3);
            sqlx::query(
                "INSERT INTO messages (space, id, channel, sender_device, epoch, envelope, server_time, delete_tag)
                 VALUES ($1, $2, $3, '', $4, $5, $6, $7)",
            )
            .bind(t.at_b as i64)
            .bind(t.given[2] as i64)
            .bind(text.channel as i64)
            .bind(text.epoch as i64)
            .bind(text.envelope)
            .bind(now() as i64)
            .bind(text.delete_tag)
            .execute(&t.all[1].pool)
            .await
            .unwrap();
        })
        .await;
    until("c's copy to have it in its place", || async {
        texts(&c, t.at_c).await.contains_key(&t.given[2])
    })
    .await;
    assert_eq!(aside(&c, t.at_c).await.len(), 2);
    let of: Vec<(i64, bool)> =
        sqlx::query_as("SELECT message, complete FROM blobs WHERE space = $1")
            .bind(t.at_c as i64)
            .fetch_all(&c.pool)
            .await
            .unwrap();
    assert_eq!(of, [(t.given[2] as i64, true)]);
}

/// A copy takes no message as later than now, whatever its hub says: it would
/// outlast every time set for it, and a restore would go by it.
#[tokio::test]
async fn a_copy_takes_no_message_as_sent_later_than_now() {
    let (all, _cut) = three_linking(&[B]).await;
    let Split { mut chat, at_b, .. } = split_conversation(&all).await;
    let epoch = start_group(&mut chat.at_a_alice, &chat.alice, chat.channel).await;
    let text = text_of(chat.channel, epoch, 1);
    sent(&mut chat.at_a_alice, text).await.unwrap();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, expires_at)
         VALUES ($1, $2, '', $3, 'x', 9000000000000000000, 9000000000000003600) RETURNING id",
    )
    .bind(chat.space as i64)
    .bind(chat.channel as i64)
    .bind(epoch as i64)
    .fetch_one(&all[0].pool)
    .await
    .unwrap();
    until("b's copy to take it", || async {
        highest(&all[1], at_b).await == id as u64
    })
    .await;
    let (at, over): (i64, i64) =
        sqlx::query_as("SELECT server_time, expires_at FROM messages WHERE space = $1 AND id = $2")
            .bind(at_b as i64)
            .bind(id)
            .fetch_one(&all[1].pool)
            .await
            .unwrap();
    let latest = now() as i64 + 300;
    assert!(at <= latest && over <= latest + 2 * 3600, "{at}, {over}");
}

/// How far a restore moves the numbers on: by the age of the backup, never by
/// a message dated ahead, and each time by something else.
#[tokio::test]
async fn a_restore_goes_further_each_time_whatever_its_messages_are_dated() {
    let pool = fresh_database().await;
    moose_server::db::migrate(&pool).await.unwrap();
    let day = |ago: i64| now() as i64 - ago * 86_400;
    let mut leaps = Vec::new();
    for (made, dated) in [
        (None, i64::MAX),
        (None, i64::MAX),
        (Some(day(-2)), day(0)),
        (Some(day(-2)), day(0)),
        (Some(day(2)), day(0)),
        (None, day(2)),
        (Some(now() as i64 - 60), day(0)),
    ] {
        sqlx::query("DELETE FROM messages")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time)
             VALUES (0, 1, '', 1, '', $1)",
        )
        .bind(dated)
        .execute(&pool)
        .await
        .unwrap();
        let made = made.map_or(String::new(), |made: i64| made.to_string());
        let mut db = pool.acquire().await.unwrap().detach();
        for sql in [
            format!("SET moose.backup_made = '{made}'"),
            include_str!("../../../deploy/after-restore.sql").into(),
        ] {
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                .execute(&mut db)
                .await
                .unwrap();
        }
        let leap: i64 = sqlx::query_scalar(
            "SELECT (convert_from(value, 'UTF8')::jsonb->>'leap')::bigint
             FROM server_settings WHERE name = 'restored'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        leaps.push(leap);
    }
    let least = 1i64 << 26;
    assert!(
        leaps[..4].iter().all(|l| (least..2 * least).contains(l)),
        "{leaps:?}"
    );
    assert!(leaps[0] != leaps[1] && leaps[2] != leaps[3], "{leaps:?}");
    let two_days = least + 2 * 86_400 * 1024;
    assert!(leaps[4..6].iter().all(|l| *l >= two_days), "{leaps:?}");
    // With the clock right again, past where any with a wrong one ended.
    assert!(leaps[6] >= 2 * least, "{leaps:?}");
}

/// The restore's own SQL notes in each conversation how far numbers went, since
/// after `moose rollback --with-data` a server starts that doesn't. A backup
/// that lacks the tables for it has this done once it was migrated.
#[tokio::test]
async fn a_restore_notes_how_far_numbers_went_whichever_server_starts_then() {
    let pool = fresh_database().await;
    moose_server::db::migrate(&pool).await.unwrap();
    let run = async |sql: &'static str| sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    let noted = async || -> (i64, i64, i64, bool) {
        sqlx::query_as(
            "SELECT (SELECT coalesce(max(id), 0) FROM messages WHERE space = 1 AND channel = 0),
                    (SELECT coalesce(given_through, 0) FROM spaces WHERE id = 2),
                    (r->>'leap')::bigint, (r->>'numbers_noted')::boolean
             FROM (SELECT convert_from(value, 'UTF8')::jsonb AS r
                   FROM server_settings WHERE name = 'restored') AS mark",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    // One that lives here, and a copy.
    run(
        "INSERT INTO identities (identity_key, document, version, recovery_key, address)
             VALUES (repeat('a', 32)::bytea, '', 1, '', 'ada@localhost');
         INSERT INTO spaces (id, creator, kind, landed, replica_checked) VALUES
             (1, repeat('a', 32)::bytea, 1, true, 0), (2, repeat('a', 32)::bytea, 1, false, 40);
         INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time)
             VALUES (7, 1, 1, '', 1, '', 0), (9, 2, 1, '', 1, '', 0)",
    )
    .await;
    let restore = include_str!("../../../deploy/after-restore.sql");
    run(restore).await;
    let (own, copy, leap, done) = noted().await;
    assert!(own > leap && copy == 40 + leap && done, "{own} {copy}");

    run("DELETE FROM messages WHERE channel = 0;
         UPDATE spaces SET given_through = NULL;
         ALTER TABLE takeovers RENAME TO not_yet")
    .await;
    run(restore).await;
    let (own, copy, _, done) = noted().await;
    assert_eq!((own, copy, done), (0, 0, false));
    run("ALTER TABLE not_yet RENAME TO takeovers").await;
    moose_server::db::after_restore(&pool).await.unwrap();
    let (own, copy, leap, done) = noted().await;
    assert!(own > leap && copy == 40 + leap && done, "{own} {copy}");
}

/// Two servers a conversation lands on from the same copy don't go on at one
/// number; and of failovers heard at different times that contradict each
/// other, the last word stands.
#[tokio::test]
async fn landings_differ_and_what_is_told_of_failovers_fits_together() {
    let mut firsts = std::collections::BTreeSet::new();
    let pool = fresh_database().await;
    moose_server::db::migrate(&pool).await.unwrap();
    for space in 1..=4i64 {
        let from = space << 24;
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time)
             VALUES ($1, $2, 1, '', 1, '', 0)",
        )
        .bind(from)
        .bind(space)
        .execute(&pool)
        .await
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        moose_server::moves::advance_message_ids(&mut tx, space as u64)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let last: i64 = sqlx::query_scalar(moose_server::moves::LAST_ID_GIVEN)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!((from..from + (1 << 16)).contains(&last), "{last}");
        firsts.insert(last - from);
    }
    assert!(firsts.len() > 1, "{firsts:?}");

    let t = took_over(false).await;
    sqlx::query("INSERT INTO takeovers (space, entry, copied, first) VALUES ($1, 1, 0, $2)")
        .bind(t.at_b as i64)
        .bind(t.taken.first as i64 + 5)
        .execute(&t.all[1].pool)
        .await
        .unwrap();
    let known = moose_server::takeovers::known(&t.all[1].pool, t.at_b).await;
    assert_eq!(known.unwrap(), [t.taken]);
}

/// A conversation nobody writes in hears how far its hub's numbers went, by a
/// restore or as another landed there, so that a copy which takes it over goes
/// on past what that hub gave last.
#[tokio::test]
async fn a_quiet_conversation_s_copy_hears_how_far_its_hub_s_numbers_went() {
    let (all, cut) = three_linking(&[B]).await;
    let Split {
        mut chat,
        mut at_b_bob,
        at_b,
        ..
    } = split_conversation(&all).await;
    let epoch = start_group(&mut chat.at_a_alice, &chat.alice, chat.channel).await;
    let first = text_of(chat.channel, epoch, 1);
    let first = sent(&mut chat.at_a_alice, first).await.unwrap();
    until("b's copy to take it", || async {
        highest(&all[1], at_b).await == first
    })
    .await;
    // As another conversation lands at a, from a server that gave more.
    let far = first as i64 + (1 << 27);
    moved_on_to(&all[2], far).await;
    let newest = async || {
        until("a place in the other conversation", || async {
            let place = "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, deleted_hash)
                         SELECT $1, id, 0, '', 0, '', 0, sha256('') FROM spaces WHERE landed";
            let placed = sqlx::query(place).bind(far).execute(&all[2].pool).await;
            placed.unwrap().rows_affected() > 0
        })
        .await;
    };
    tokio::join!(
        moved_to_a_as("another@a.example", &all[0], &all[2], C),
        newest()
    );
    until("b's copy to hear of it", || async {
        highest(&all[1], at_b).await >= far as u64
    })
    .await;
    // And as the hourly upkeep finds it.
    let further = far + (1 << 27);
    moved_on_to(&all[0], further).await;
    moose_server::moves::note_given(&all[0].pool).await.unwrap();
    until("b's copy to hear of that", || async {
        highest(&all[1], at_b).await > further as u64
    })
    .await;
    assert_eq!(texts(&all[1], at_b).await.len(), 1);
    let noted = highest(&all[0], chat.space).await;
    let places: i64 =
        sqlx::query_scalar("SELECT count(*) FROM messages WHERE space = $1 AND channel = 0")
            .bind(chat.space as i64)
            .fetch_one(&all[0].pool)
            .await
            .unwrap();
    assert_eq!(places, 1, "the last one is enough");
    moose_server::moves::note_given(&all[0].pool).await.unwrap();
    assert_eq!(highest(&all[0], chat.space).await, noted, "said once");

    cut.send_replace(true);
    let last = text_of(chat.channel, epoch, 2);
    let last = sent(&mut chat.at_a_alice, last).await.unwrap();
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(&all[1], at_b).await;
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved).await.unwrap();
    let own = sent(&mut at_b_bob, text_of(chat.channel, epoch, 3)).await;
    assert!(own.unwrap() > last);
}

/// However far servers that lie had a server move its numbers on, those of
/// its other conversations are still copied.
#[tokio::test]
async fn a_server_lifted_by_others_is_still_copied() {
    let (all, _cut) = three_linking(&[B]).await;
    let Split { mut chat, at_b, .. } = split_conversation(&all).await;
    let epoch = start_group(&mut chat.at_a_alice, &chat.alice, chat.channel).await;
    let mut tx = all[0].pool.begin().await.unwrap();
    for n in 1..=3i64 {
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time)
             VALUES ($1, 4711, 1, '\\x01', 1, '\\x', 0)",
        )
        .bind(n * ((1 << 32) - 1000))
        .execute(&mut *tx)
        .await
        .unwrap();
        moose_server::moves::advance_message_ids(&mut tx, 4711)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    let text = text_of(chat.channel, epoch, 1);
    let id = sent(&mut chat.at_a_alice, text).await.unwrap();
    assert!(id > 2 << 32);
    until("b's copy to take it", || async {
        highest(&all[1], at_b).await == id
    })
    .await;
}

/// The places that say how far numbers went in a conversation, each alone: a
/// failover's gap, its own or heard of, and a restore.
#[tokio::test]
async fn a_landing_goes_past_all_that_is_known_to_have_been_given() {
    use moose_server::moves::{LAST_ID_GIVEN, advance_message_ids};
    let (all, _cut) = three().await;
    let b = &all[1];
    let Split { at_b, .. } = split_conversation(&all).await;
    for (what, sql) in [
        (
            "a failover here",
            "INSERT INTO takeovers (space, entry, copied, first, trust) VALUES ($1, 2, 5, $2 + 1, 2)",
        ),
        (
            "a failover heard of",
            "INSERT INTO takeovers (space, entry, copied, first, trust) VALUES ($1, 2, 5, $2 + 1, 0)",
        ),
        (
            "a restore",
            "UPDATE spaces SET given_through = $2 WHERE id = $1",
        ),
        (
            "its hub",
            "UPDATE spaces SET hub_through = $2 WHERE id = $1",
        ),
        (
            "a check",
            "UPDATE spaces SET replica_checked = $2 WHERE id = $1",
        ),
    ] {
        let mut tx = b.pool.begin().await.unwrap();
        let before: Option<i64> = sqlx::query_scalar(LAST_ID_GIVEN)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        let far = before.unwrap_or(0) + 1_000_000;
        sqlx::query(sql)
            .bind(at_b as i64)
            .bind(far)
            .execute(&mut *tx)
            .await
            .unwrap();
        advance_message_ids(&mut tx, at_b).await.unwrap();
        let given: Option<i64> = sqlx::query_scalar(LAST_ID_GIVEN)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        let given = given.unwrap();
        assert!(given >= far && given < far + (1 << 16), "{what}: {given}");
        tx.rollback().await.unwrap();
    }
}

/// A server put back from a backup gives none
/// of the numbers it gave since the backup, nor does the server its
/// conversation moves to before anybody wrote; also where the same backup is
/// put back twice, and the last number given can't be read.
#[tokio::test]
async fn a_backup_put_back_twice_gives_no_number_again_wherever_its_conversation_goes() {
    let mut all = common::servers_with(&[A, D], |_| {}).await;
    let mut chat = conversation(&all[0], pb::SpaceKind::Group).await;
    let dave = Person::new();
    let (inviter, alice) = (&mut chat.at_a_alice, &chat.alice);
    join_by_invite(&all[0], inviter, alice, &dave, "dave@d.example").await;
    let epoch = start_group(&mut chat.at_a_alice, &chat.alice, chat.channel).await;
    sent(&mut chat.at_a_alice, text_of(chat.channel, epoch, 1))
        .await
        .unwrap();
    kept_aside(&all[0].pool).await;
    let mut given = std::collections::BTreeSet::new();
    let mut alice = chat.at_a_alice;
    for round in 0..2u8 {
        let step: i64 = sqlx::query_scalar("SELECT epoch FROM groups WHERE space = $1")
            .bind(chat.space as i64)
            .fetch_one(&all[0].pool)
            .await
            .unwrap();
        for n in 0..5 {
            let text = text_of(chat.channel, step as u64, 10 + round * 10 + n);
            let id = sent(&mut alice, text).await.unwrap();
            assert!(given.insert(id), "{id} again");
        }
        let a = all
            .remove(0)
            .restart_after(async |pool| put_back(pool, false).await);
        all.insert(0, a.await);
        let document = chat.alice.document_at("alice@a.example", 1);
        (alice, _) = Client::login_with(&all[0], &chat.alice, document).await;
        alice.open_space(chat.space).await.unwrap();
    }
    let mut at_d_dave = at_home(&all[1], &dave, "dave@d.example").await;
    let at_d = until_ready_to_move(&mut at_d_dave, A, chat.space, &chat.root).await;
    a_week_on(&all[0]).await;
    move_there(&mut alice, &chat.alice, D, at_d).await;
    until_open(&mut at_d_dave, at_d).await;
    let step: i64 = sqlx::query_scalar("SELECT epoch FROM groups WHERE space = $1")
        .bind(at_d as i64)
        .fetch_one(&all[1].pool)
        .await
        .unwrap();
    let text = text_of(chat.channel, step as u64, 90);
    let id = sent(&mut at_d_dave, text).await.unwrap();
    assert!(id > *given.last().unwrap(), "{id}: {given:?}");
}

/// Copies every table of the database beside it, as a backup.
async fn kept_aside(pool: &sqlx::PgPool) {
    sqlx::raw_sql(
        "DO $$ DECLARE t TEXT; BEGIN
             DROP SCHEMA IF EXISTS backup CASCADE;
             CREATE SCHEMA backup;
             FOR t IN SELECT tablename FROM pg_tables WHERE schemaname = 'public' LOOP
                 EXECUTE format('CREATE TABLE backup.%I AS TABLE public.%I', t, t);
             END LOOP;
             CREATE TABLE backup.numbers AS
                 SELECT sequencename::text AS name, last_value FROM pg_sequences
                 WHERE schemaname = 'public';
         END $$",
    )
    .execute(pool)
    .await
    .unwrap();
}

/// Puts the database back to when it was [`kept_aside`], as `moose restore`
/// does, which reads the last number given where it can (`numbered`).
async fn put_back(pool: &sqlx::PgPool, numbered: bool) {
    let mut db = pool.acquire().await.unwrap().detach();
    let last: Option<i64> = sqlx::query_scalar("SELECT pg_sequence_last_value('messages_id_seq')")
        .fetch_one(&mut db)
        .await
        .unwrap();
    sqlx::raw_sql(
        "SET session_replication_role = replica;
         DO $$ DECLARE t TEXT; columns TEXT; n RECORD; BEGIN
             FOR t IN SELECT tablename FROM pg_tables WHERE schemaname = 'public' LOOP
                 EXECUTE format('DELETE FROM public.%I', t);
                 SELECT string_agg(quote_ident(attname), ', ') INTO columns FROM pg_attribute
                     WHERE attrelid = format('public.%I', t)::regclass AND attnum > 0
                       AND NOT attisdropped AND attgenerated = '';
                 EXECUTE format('INSERT INTO public.%I (%s) OVERRIDING SYSTEM VALUE SELECT %s FROM backup.%I',
                                t, columns, columns, t);
             END LOOP;
             FOR n IN SELECT name, last_value FROM backup.numbers LOOP
                 PERFORM setval(format('public.%I', n.name), coalesce(n.last_value, 1), n.last_value IS NOT NULL);
             END LOOP;
         END $$;
         SET session_replication_role = DEFAULT;",
    )
    .execute(&mut db)
    .await
    .unwrap();
    let numbered = last.filter(|_| numbered).map(|n| n.to_string());
    for sql in [
        "SET moose.went_back = 'yes'",
        &format!("SET moose.numbered = '{}'", numbered.unwrap_or_default()),
        include_str!("../../../deploy/after-restore.sql"),
        // Two days ago, so that no change waits for lost ones any more.
        "UPDATE server_settings
         SET value = convert_to(jsonb_set(r, '{at}', to_jsonb((r->>'at')::bigint - 172800))::text, 'UTF8')
         FROM (SELECT convert_from(value, 'UTF8')::jsonb AS r
               FROM server_settings WHERE name = 'restored') AS mark
         WHERE name = 'restored'",
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(&mut db)
            .await
            .unwrap();
    }
}

/// A conversation of four people, each at home on one of four servers, on its
/// way between them ([`Wandering::step`]).
struct Wandering {
    servers: Vec<Option<TestServer>>,
    people: Vec<Person>,
    root: Vec<u8>,
    channel: u64,
    epoch: u64,
    /// Which server is its hub, and its number there.
    hub: usize,
    space: u64,
    /// Which text each number was given to, by any server.
    given: BTreeMap<u64, u16>,
    next: u16,
    /// Texts whose hub is gone or went back, to be sent again.
    lost: Vec<u16>,
    /// Texts deleted since the hub last went back: nobody shows them again.
    deleted: std::collections::BTreeSet<u16>,
    /// Whether a restore lost what copies may still have.
    restored: bool,
    /// Which was the hub, and its number there, as each server's backup was
    /// made.
    backups: [Option<(usize, u64)>; 4],
    story: Vec<String>,
}

const WHERE: [&str; 4] = [A, B, C, D];

impl Wandering {
    /// Said at once too, for a run that ends in between.
    fn tell(&mut self, what: String) {
        self.story.push(what);
        println!("{}", self.story.join("; "));
    }

    async fn start() -> Self {
        let servers = common::servers_with(&WHERE, |c| {
            c.failover_after = Duration::from_secs(1);
        });
        let servers = servers.await;
        let mut chat = conversation(&servers[0], pb::SpaceKind::Group).await;
        let carol = Person::new();
        let dave = Person::new();
        for (person, address) in [(&carol, "p2@c.example"), (&dave, "p3@d.example")] {
            let (client, alice) = (&mut chat.at_a_alice, &chat.alice);
            join_by_invite(&servers[0], client, alice, person, address).await;
        }
        let epoch = start_group(&mut chat.at_a_alice, &chat.alice, chat.channel).await;
        let people = vec![chat.alice, chat.bob, carol, dave];
        for (i, person) in people.iter().enumerate().skip(1) {
            at_home(&servers[i], person, &Self::address(i)).await;
        }
        Self {
            servers: servers.into_iter().map(Some).collect(),
            people,
            root: chat.root,
            channel: chat.channel,
            epoch,
            hub: 0,
            space: chat.space,
            given: BTreeMap::new(),
            next: 0,
            lost: vec![],
            deleted: Default::default(),
            restored: false,
            backups: [None; 4],
            story: vec![],
        }
    }

    fn at(&self, i: usize) -> &TestServer {
        self.servers[i].as_ref().unwrap()
    }

    fn address(i: usize) -> String {
        let name = ["alice", "bob", "p2", "p3"][i];
        format!("{name}@{}", WHERE[i])
    }

    /// Person `i` on server `on`, with the conversation open there.
    async fn seat(&self, i: usize, on: usize, space: u64) -> Client {
        let document = self.people[i].document_at(&Self::address(i), 1);
        let (mut client, _) = Client::login_with(self.at(on), &self.people[i], document).await;
        if space != 0 {
            until_open(&mut client, space).await;
        }
        client
    }

    fn text(&self, n: u16) -> pb::SendMessage {
        let mut send_id = vec![0; 14];
        send_id.extend(n.to_be_bytes());
        let mut envelope = vec![1; 30];
        envelope.extend(n.to_be_bytes());
        pb::SendMessage {
            channel: self.channel,
            epoch: self.epoch,
            envelope,
            send_id,
            delete_tag: moose_core::deletion::tag(&Self::secret(n)).to_vec(),
            ..Default::default()
        }
    }

    fn secret(n: u16) -> [u8; 32] {
        let mut secret = [1; 32];
        secret[..2].copy_from_slice(&n.to_be_bytes());
        secret
    }

    /// Text `n` is deleted at the hub under one of the numbers it had, by its
    /// sender or by a moderator, and every copy hears of it.
    async fn delete(&mut self, n: u16, id: u64, by_moderator: bool) {
        self.tell(format!("{n} deleted as {id}, by moderator {by_moderator}"));
        self.write(vec![]).await;
        let mut alice = self.seat(0, self.hub, self.space).await;
        let answer = if by_moderator {
            let entry = Change::DeleteMessage(pb::DeleteMessage {
                channel: self.channel,
                message_id: id.to_be_bytes().to_vec(),
            });
            let entry = alice.entry(&self.people[0].identity, entry).await;
            alice.submit(entry).await.err()
        } else {
            let deletion = pb::SendMessage {
                channel: self.channel,
                epoch: self.epoch,
                envelope: vec![2; 32],
                deletes: vec![pb::Deletion {
                    id,
                    secret: Self::secret(n).to_vec(),
                }],
                ..Default::default()
            };
            sent(&mut alice, deletion).await.err()
        };
        if let Some(e) = &answer {
            assert_eq!(code(e), ErrorCode::NotFound, "{e:?}: {:#?}", self.story);
        }
        // Sent again since, it has another number, which they are told to name.
        if by_moderator && answer.is_some() && self.held().await.contains(&n) {
            return;
        }
        self.lost.retain(|lost| *lost != n);
        self.deleted.insert(n);
        let last = highest(self.at(self.hub), self.space).await;
        let head = log_head(self.at(self.hub), self.space).await;
        for to in (0..4).filter(|i| *i != self.hub) {
            let copy = self.copy_at(to).await;
            until("a copy to hear of a deletion", || async {
                highest(self.at(to), copy).await >= last
                    && log_head(self.at(to), copy).await == head
            })
            .await;
        }
        self.look_for_lost().await;
    }

    async fn write(&mut self, texts: Vec<u16>) {
        let mut client = self.seat(self.hub, self.hub, self.space).await;
        // A restore moves it on.
        let epoch: i64 = sqlx::query_scalar("SELECT epoch FROM groups WHERE space = $1")
            .bind(self.space as i64)
            .fetch_one(&self.at(self.hub).pool)
            .await
            .unwrap();
        self.epoch = epoch as u64;
        for n in texts {
            let id = sent_once_landed(&mut client, self.text(n)).await.unwrap();
            let before = self.given.insert(id, n);
            assert!(
                before.is_none_or(|b| b == n),
                "{id} was given to {before:?} and {n}: {:#?}",
                self.story
            );
        }
    }

    async fn write_new(&mut self, count: u16) {
        let texts = (self.next..self.next + count).collect();
        self.next += count;
        self.write(texts).await;
    }

    /// The copy at server `to`, which follows the hub.
    async fn copy_at(&self, to: usize) -> u64 {
        let mut client = self.seat(to, to, 0).await;
        let copy = until_kept(&mut client, WHERE[self.hub], self.space, &self.root).await;
        // A server that started again takes its copies up once the lease it had
        // before is over, and only then reads which hub they follow.
        let head = log_head(self.at(self.hub), self.space).await;
        until("a copy to have its hub's log", || async {
            log_head(self.at(to), copy).await >= head
        })
        .await;
        copy
    }

    /// The texts the hub holds of those it gave numbers.
    async fn held(&self) -> std::collections::BTreeSet<u16> {
        let texts = texts(self.at(self.hub), self.space).await;
        let number = |m: &Vec<u8>| u16::from_be_bytes(m[30..].try_into().unwrap());
        texts.values().map(number).collect()
    }

    /// Notes what the hub lacks of what was accepted anywhere.
    async fn look_for_lost(&mut self) {
        let held = self.held().await;
        self.lost = (0..self.next)
            .filter(|n| !held.contains(n) && !self.deleted.contains(n))
            .collect();
        let back: Vec<_> = held.intersection(&self.deleted).collect();
        if !back.is_empty() {
            let (all, story) = (self.where_all_are().await, &self.story);
            panic!(
                "{back:?} came back: {all}: {story:#?}, given {:?}",
                self.given
            );
        }
        self.tell(format!("lost {}", self.lost.len()));
    }

    /// Another conversation lands at the hub, whose numbers move on by it.
    async fn another_lands(&mut self) {
        self.tell("another lands".into());
        let mut tx = self.at(self.hub).pool.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time)
             SELECT last_value + (1 << 27), 4711, 1, '\\x01', 1, '\\x', 0 FROM messages_id_seq",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        moose_server::moves::advance_message_ids(&mut tx, 4711)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let noted = moose_server::moves::note_given(&self.at(self.hub).pool);
        noted.await.unwrap();
    }

    /// `behind`: the copy that takes over never heard what the hub took last,
    /// nor that another conversation landed there before, and others may have.
    async fn failover(&mut self, to: usize, late: u16, back: bool, behind: bool, stops: bool) {
        let copy = self.copy_at(to).await;
        let heard = highest(self.at(to), copy).await;
        if behind {
            self.another_lands().await;
        }
        // What is written last is seldom copied.
        self.write_new(late).await;
        if behind {
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
        let was = self.hub;
        let old = self.servers[was].take().unwrap();
        let old_space = self.space;
        let (listener, pool, config) = (old.addr, old.pool.clone(), old.app.config.clone());
        old.stop().await;
        until_out_of_reach(self.at(to), copy).await;
        if behind {
            copied_to(self.at(to), copy, heard).await;
        }
        a_week_on(self.at(to)).await;
        let mut client = self.seat(to, to, copy).await;
        let person = &self.people[to];
        let moved = failover_entry_naming(&mut client, person, WHERE[to], copy, WHERE[was]).await;
        if let Err(e) = client.submit(moved.clone()).await {
            panic!("{e:?}: {}: {:#?}", self.where_all_are().await, self.story);
        }
        (self.hub, self.space) = (to, copy);
        // One of the others stops as it follows.
        if stops {
            let of = (0..4).find(|i| *i != to && *i != was).unwrap();
            self.starts_again(of).await;
        }
        let moved = moved.encode_to_vec();
        self.look_for_lost().await;
        if back {
            // Nobody was there since, by all it can see.
            for sql in [
                "UPDATE messages SET server_time = server_time - 3600",
                "UPDATE deleted_sends SET server_time = server_time - 3600",
                "DELETE FROM peer_contact",
                "UPDATE governance_log SET appended_at = appended_at - interval '8 days'",
            ] {
                sqlx::query(sql).execute(&pool).await.unwrap();
            }
        } else {
            a_week_on(self.at(to)).await;
        }
        let config = Config {
            media_dir: media_dir(),
            ..config
        };
        let listener = tokio::net::TcpListener::bind(listener).await.unwrap();
        let old = TestServer::start_listening(listener, pool, |c| *c = config).await;
        self.servers[was] = Some(old);
        if back {
            tell_now(self.at(to)).await;
            until("the old hub to give way", || async {
                let gone: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM governance_log WHERE space = $1 AND entry = $2)
                         OR NOT EXISTS (SELECT 1 FROM spaces WHERE id = $1 AND superseded IS NULL)",
                )
                .bind(old_space as i64)
                .bind(&moved)
                .fetch_one(&self.at(was).pool)
                .await
                .unwrap();
                gone
            })
            .await;
        }
    }

    async fn planned(&mut self, to: usize) {
        let mut client = self.seat(to, to, 0).await;
        let root = self.root.clone();
        let from = WHERE[self.hub];
        let copy = until_ready_to_move(&mut client, from, self.space, &root).await;
        a_week_on(self.at(self.hub)).await;
        let mut there = self.seat(self.hub, self.hub, self.space).await;
        move_there(&mut there, &self.people[self.hub], WHERE[to], copy).await;
        // Opened to read already before it lands.
        until("the conversation to land", || async {
            sqlx::query_scalar("SELECT landed FROM spaces WHERE id = $1")
                .bind(copy as i64)
                .fetch_one(&self.at(to).pool)
                .await
                .unwrap()
        })
        .await;
        until_open(&mut client, copy).await;
        (self.hub, self.space) = (to, copy);
        self.look_for_lost().await;
    }

    async fn restore(&mut self, of: usize, numbered: bool) {
        let server = self.servers[of].take().unwrap();
        let back = server.restart_after(async |pool| put_back(pool, numbered).await);
        self.servers[of] = Some(back.await);
        if of == self.hub {
            self.restored = true;
            // Deleted since the backup, maybe.
            self.deleted.clear();
        }
        self.look_for_lost().await;
    }

    /// What each server that runs holds of the conversation.
    async fn where_all_are(&self) -> String {
        let mut all = format!("hub {} with {}", self.hub, self.space);
        for (i, server) in self.servers.iter().enumerate() {
            let Some(server) = server else { continue };
            let held: Vec<String> = sqlx::query_scalar(
                "SELECT concat_ws(' ', id, 'landed', landed, 'replica', replica, 'from', moved_from,
                    moved_space, 'superseded', superseded IS NOT NULL, 'checked', replica_checked,
                    'away since', hub_unreachable_since, 'head',
                    (SELECT max(sequence) FROM governance_log g WHERE g.space = s.id))
                 FROM spaces s",
            )
            .fetch_all(&server.pool)
            .await
            .unwrap();
            all += &format!("\n{i}: {held:?}");
            for sql in [
                "SELECT concat_ws(' ', space, 'failover', entry, copied, first, compared, trust) FROM takeovers",
                "SELECT concat_ws(' ', space, 'message', id, channel, right(encode(envelope, 'hex'), 4),
                    deleted_hash IS NOT NULL) FROM messages WHERE epoch > 0 ORDER BY space, id",
            ] {
                let rows: Vec<String> = sqlx::query_scalar(sql)
                    .fetch_all(&server.pool)
                    .await
                    .unwrap();
                all += &format!("\n  {rows:?}");
            }
        }
        all
    }

    async fn starts_again(&mut self, of: usize) {
        self.tell(format!("{of} starts again"));
        let server = self.servers[of].take().unwrap();
        self.servers[of] = Some(server.restart_with(|_| {}).await);
    }

    async fn step(&mut self, random: &mut impl FnMut(usize) -> usize) {
        let others: Vec<usize> = (0..4).filter(|i| *i != self.hub).collect();
        let to = others[random(3)];
        let what = random(17);
        self.tell(format!("{what} from {} to {to}", self.hub));
        match what {
            0..=2 => {
                let (late, back, behind) = (random(4) as u16, random(2) == 0, random(3) == 0);
                let stops = random(2) == 0;
                self.tell(format!("back {back}, behind {behind}, stops {stops}"));
                self.failover(to, late, back, behind, stops).await;
            }
            3 | 4 => self.planned(to).await,
            5..=7 => {
                let (of, numbered) = (random(4), random(2) == 0);
                // The same backup once more, where the conversation is where
                // it was then.
                let now = Some((self.hub, self.space));
                let again = self.backups[of] == now && random(2) == 0;
                if !again {
                    kept_aside(&self.at(of).pool).await;
                    self.backups[of] = now;
                }
                self.write_new(1 + random(4) as u16).await;
                self.tell(format!("{of} put back, {numbered}, again {again}"));
                self.restore(of, numbered).await;
            }
            8 | 9 => {
                self.another_lands().await;
                self.write_new(random(3) as u16).await;
            }
            10..=12 if !self.given.is_empty() => {
                let given: Vec<(u64, u16)> = self.given.iter().map(|(id, n)| (*id, *n)).collect();
                let (id, n) = given[random(given.len())];
                self.delete(n, id, random(2) == 0).await;
            }
            15 | 16 => self.starts_again(random(4)).await,
            _ => {
                let texts: Vec<u16> = std::mem::take(&mut self.lost);
                self.write(texts.into_iter().filter(|_| random(3) > 0).collect())
                    .await;
                self.write_new(1 + random(4) as u16).await;
            }
        }
    }

    /// All servers copy it, and each comes to hold what the hub does.
    async fn caught_up(&mut self) {
        self.write_new(2).await;
        let theirs = texts(self.at(self.hub), self.space).await;
        let last = *theirs.last_key_value().unwrap().0;
        for to in (0..4).filter(|i| *i != self.hub) {
            let copy = self.copy_at(to).await;
            until("a copy to catch up", || async {
                highest(self.at(to), copy).await == last
            })
            .await;
            until_whole(self.at(to), copy, last).await;
            let mut held = texts(self.at(to), copy).await;
            // What a hub lost to a restore, its copies may still have.
            if self.restored {
                held.retain(|id, _| theirs.contains_key(id));
            }
            assert_eq!(held, theirs, "server {to}: {:#?}", self.story);
        }
        self.look_for_lost().await;
    }
}

/// Failovers, moves, restores and hubs that come back, in any order on four
/// servers: no number is given to two messages, and every copy catches up.
/// `MOOSE_TEST_SEEDS` says how many orders; each is told by its seed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wherever_a_conversation_goes_no_number_names_two_messages() {
    let read = |name: &str| std::env::var(name).ok().and_then(|n| n.parse::<u64>().ok());
    let first = read("MOOSE_TEST_SEED").unwrap_or(1);
    let count = read("MOOSE_TEST_SEEDS").unwrap_or(2);
    let stories = (first..first + count).map(|seed| async move {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut random = move |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % n
        };
        let mut story = Wandering::start().await;
        story.tell(format!("seed {seed}"));
        story.write_new(3).await;
        for _ in 0..10 {
            story.step(&mut random).await;
        }
        story.caught_up().await;
    });
    // Each has four servers, with 20 connections to the database each.
    let stories = futures_util::stream::iter(stories).buffer_unordered(3);
    stories.collect::<Vec<()>>().await;
}

/// By a clock that may have been set ahead by mistake, nothing goes by its
/// age that nobody could bring back.
#[tokio::test]
async fn nothing_goes_by_its_age_while_the_clock_may_be_ahead() {
    let (mut all, _cut) = three().await;
    let moved = moved_to_a(&all[0], &all[2], C).await;
    let left = all.remove(2);
    let old = "now() - interval '1000 days'";
    let rows = [
        (
            "spaces WHERE id = 5",
            format!(
                "INSERT INTO spaces (id, creator, kind, created_at) SELECT 5, identity_key, 1, {old} FROM home_accounts WHERE name = 'alice'"
            ),
        ),
        (
            "messages",
            format!(
                "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time) VALUES (900, {}, 1, '', 1, 'x', 0)",
                moved.chat.space
            ),
        ),
        (
            "sign_in_places",
            format!(
                "INSERT INTO sign_in_places (name, place, last_at) VALUES ('alice', sha256('x'), {old})"
            ),
        ),
        (
            "removed_devices",
            format!(
                "INSERT INTO removed_devices (identity_key, device_key, lapses_at) VALUES ('x', 'x', {old})"
            ),
        ),
        (
            "moves_allowed",
            format!(
                "INSERT INTO moves_allowed (name, device_key, host, until) VALUES ('alice', 'x', 'x.example', {old})"
            ),
        ),
        (
            "announced_moves",
            format!(
                "INSERT INTO announced_moves (identity_key, address, version, lapses_at) VALUES ('x', 'x@x.example', 1, {old})"
            ),
        ),
        (
            "account_notices",
            format!(
                "INSERT INTO account_notices (name, kind, session, at) VALUES ('alice', 'password', 'x', {old})"
            ),
        ),
        (
            "peers WHERE domain = 'gone.example'",
            format!(
                "INSERT INTO peers (domain, server_key, read_at) VALUES ('gone.example', '', {old})"
            ),
        ),
        (
            "link_relays",
            format!(
                "INSERT INTO link_relays (id, created_at) VALUES (substr(sha256('x'), 1, 16), {old})"
            ),
        ),
        (
            "identities WHERE document = ''",
            format!(
                "INSERT INTO identities (identity_key, document, version, recovery_key, address, updated_at) VALUES (sha256('x'), '', 1, sha256('x'), '', {old})"
            ),
        ),
        (
            "report_keys",
            format!(
                "INSERT INTO report_keys (device, signed, updated_at) VALUES (sha256('x'), '', {old})"
            ),
        ),
    ];
    for (_, row) in &rows {
        sqlx::query(sqlx::AssertSqlSafe(row.clone()))
            .execute(&left.pool)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE governance_log SET appended_at = appended_at - interval '8 days'")
        .execute(&left.pool)
        .await
        .unwrap();
    let now = now();
    let hold = serde_json::json!({ "by": 9, "on": now, "ran": 0 });
    let held = serde_json::json!({ "at": now, "disappearing": hold, "rest": hold });
    let sure = serde_json::json!({ "at": now });
    let mut server = left;
    for (clock, kept) in [(held, true), (sure, false)] {
        // As it stops it notes the clock, and so before that ends.
        server = server
            .restart_after(async |pool| {
                let clock = serde_json::to_vec(&clock).unwrap();
                moose_server::db::set_setting(pool, moose_server::expiry::CLOCK, &clock)
                    .await
                    .unwrap();
            })
            .await;
        for (of, _) in &rows {
            let there: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT EXISTS (SELECT 1 FROM {of})"
            )))
            .fetch_one(&server.pool)
            .await
            .unwrap();
            assert_eq!(there, kept, "{of}");
        }
    }
}

/// The hub is gone, or the copier stops, at any point of taking two new steps
/// of a group: it goes on from the last one the new hub has, or, where that
/// lacks some it knows of, so far on that apps start it again.
#[tokio::test]
async fn a_group_goes_on_where_its_new_hub_lacks_steps_of_it() {
    for lost in ["their page", "the second page", "the group"] {
        let to_a = Recorder::start().await;
        let (mut all, _cut) = servers_linking_with(&[A, B], &[], |i, _, c| {
            if i == 1 {
                to_a.between(c, A);
            }
        })
        .await;
        let chat = conversation(&all[0], pb::SpaceKind::Group).await;
        for step in [0, 1] {
            store_step(&all[0], &chat, step).await;
        }
        let mut at_b_bob = at_home(&all[1], &chat.bob, "bob@b.example").await;
        let at_b = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
        until("the steps to be copied", || async {
            steps(&all[1], at_b).await == (2, 1)
        })
        .await;
        to_a.change(move |path, body| match path.contains("/events?") {
            false => body,
            true if lost == "their page" => vec![0xff; 8],
            true if path.ends_with("after=1") => {
                let mut page = pb::PeerCommits::decode(&body[..]).unwrap();
                page.commits.truncate(1);
                page.encode_to_vec()
            }
            true => vec![0xff; 8],
        });
        let mut tx = all[0].pool.begin().await.unwrap();
        for sql in [
            "UPDATE groups SET epoch = 4 WHERE space = $1",
            "INSERT INTO group_commits (space, channel, epoch, commit, head_sequence)
             SELECT space, channel, n, int8send(n), 1 FROM groups, generate_series(2, 3) n WHERE space = $1",
        ] {
            sqlx::query(sql)
                .bind(chat.space as i64)
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
        let taken = if lost == "their page" { (2, 1) } else { (2, 2) };
        until("the steps to be asked for", || async {
            let asked = to_a.paths();
            let asked = asked.iter().filter(|p| p.ends_with("/events")).count();
            asked > 2 && steps(&all[1], at_b).await == taken
        })
        .await;
        all.remove(0).stop().await;
        let b = all.pop().unwrap();
        at_b_bob.open_space(at_b).await.unwrap();
        until_out_of_reach(&b, at_b).await;
        // Both steps are in, the group isn't there yet.
        if lost == "the group" {
            sqlx::query(
                "INSERT INTO group_commits (space, channel, epoch, commit, head_sequence)
                 SELECT space, channel, 3, int8send(3), 1 FROM groups",
            )
            .execute(&b.pool)
            .await
            .unwrap();
        }
        let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
        at_b_bob.submit(moved).await.unwrap();
        let landed = match lost {
            "their page" => (2, 1),
            _ => (2 + (1 << 20), 1),
        };
        assert_eq!(steps(&b, at_b).await, landed, "{lost}");
    }
}

/// A group whose newest steps its new hub lacks is moved on, and once: one that
/// has all, one a restore moved on and one whose steps went by their age stay
/// as they are.
#[tokio::test]
async fn a_group_lacking_its_newest_steps_is_moved_on_and_no_other() {
    let server = TestServer::start().await;
    let chat = conversation(&server, pb::SpaceKind::Group).await;
    store_step(&server, &chat, 0).await;
    store_step(&server, &chat, 1).await;
    let run = async |sql: &'static str| {
        sqlx::raw_sql(sql).execute(&server.pool).await.unwrap();
    };
    let settled = async || {
        let mut tx = server.pool.begin().await.unwrap();
        moose_server::moves::settle_steps(&mut tx, chat.space as i64)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        steps(&server, chat.space).await
    };
    const APART: i64 = 1 << 20;

    assert_eq!(settled().await, (2, 1));
    run("UPDATE groups SET epoch = 4").await;
    assert_eq!(settled().await, (4 + APART, 1));
    // As a restore leaves one.
    assert_eq!(settled().await, (4 + APART, 1));

    // Begun again since, by a step that is lacking too.
    run("UPDATE groups SET start_epoch = epoch, epoch = epoch + 1").await;
    assert_eq!(settled().await, (5 + 2 * APART, 1));
    run("UPDATE groups SET start_epoch = 0").await;

    // It has none, and the change they were made after is from today.
    run("DELETE FROM group_commits; UPDATE groups SET epoch = 4").await;
    let entry: Vec<u8> = sqlx::query_scalar(
        "SELECT entry FROM governance_log l JOIN groups g USING (space)
         WHERE l.sequence = g.head_sequence",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap();
    for (days, moved_on) in [(29, APART), (31, 0)] {
        let mut signed = Signed::decode(&entry[..]).unwrap();
        let mut made = pb::CommunityEntry::decode(&signed.body[..]).unwrap();
        made.created_at = now() - days * 86_400;
        signed.body = made.encode_to_vec();
        sqlx::query(
            "UPDATE governance_log l SET entry = $1 FROM groups g
             WHERE l.space = g.space AND l.sequence = g.head_sequence",
        )
        .bind(signed.encode_to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
        run("UPDATE groups SET epoch = 4").await;
        assert_eq!(settled().await, (4 + moved_on, -1), "{days} days");
    }
}

/// A hub that names steps so far on that no number is left after them is
/// followed no further, whichever of its answers says so: the copy keeps what
/// it had, and takes the conversation over from there.
#[tokio::test]
async fn steps_past_all_numbers_are_not_copied() {
    let all = ["the group", "its beginning", "a part", "a step"];
    futures_util::future::join_all(all.map(not_copied)).await;
}

async fn not_copied(said_by: &'static str) {
    let to_a = Recorder::start().await;
    let (mut all, _cut) = servers_linking_with(&[A, B], &[], |i, _, c| {
        if i == 1 {
            to_a.between(c, A);
        }
    })
    .await;
    let chat = conversation(&all[0], pb::SpaceKind::Group).await;
    for step in [0, 1] {
        store_step(&all[0], &chat, step).await;
    }
    let mut at_b_bob = at_home(&all[1], &chat.bob, "bob@b.example").await;
    let at_b = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    until("the steps to be copied", || async {
        steps(&all[1], at_b).await == (2, 1)
    })
    .await;
    let far = i64::MAX as u64 - 5;
    let lies = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let lied = lies.clone();
    to_a.change(move |path, body| {
        let lie = || lied.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if path.ends_with("/groups") && said_by != "a step" {
            let mut groups = pb::PeerGroups::decode(&body[..]).unwrap();
            match said_by {
                "the group" => groups.groups[0].epoch = far,
                "its beginning" => groups.groups[0].start_epoch = far,
                _ => {
                    groups.segments = vec![pb::PeerSegment {
                        channel: groups.groups[0].name,
                        channel_start: far,
                        group_name: groups.groups[0].name,
                        ..Default::default()
                    }]
                }
            }
            lie();
            return groups.encode_to_vec();
        }
        if path.contains("/events?") && said_by == "a step" {
            let mut page = pb::PeerCommits::decode(&body[..]).unwrap();
            if let Some(last) = page.commits.last_mut() {
                last.epoch = far;
                lie();
            }
            return page.encode_to_vec();
        }
        body
    });
    store_step(&all[0], &chat, 2).await;
    until("the hub to have said so", || async {
        lies.load(std::sync::atomic::Ordering::Relaxed) > 0
    })
    .await;
    // Whatever comes of it is there by then: a pass takes moments.
    tokio::time::sleep(Duration::from_secs(1)).await;
    all.remove(0).stop().await;
    // It starts, and takes over.
    let b = all.pop().unwrap().restart_after(lease_over).await;
    let document = chat.bob.document_at("bob@b.example", 1);
    let (mut at_b_bob, _) = Client::login_with(&b, &chat.bob, document).await;
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(&b, at_b).await;
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved).await.unwrap();
    let (epoch, _) = steps(&b, at_b).await;
    assert!((2..1 << 30).contains(&epoch), "{said_by}: {epoch}");
    let most: i64 = sqlx::query_scalar(
        "SELECT greatest((SELECT max(start_epoch) FROM groups), (SELECT max(channel_start) FROM group_segments),
                         (SELECT max(epoch) FROM group_commits))",
    )
    .fetch_one(&b.pool)
    .await
    .unwrap();
    assert!(most < 1 << 30, "{said_by}: {most}");
}

/// Bringing back what is set aside may take long where it is very much. Until
/// then other conversations go on: messages there still get their numbers.
#[tokio::test]
async fn a_landing_that_brings_much_back_holds_up_no_message_elsewhere() {
    let mut t = took_over(false).await;
    t.followed().await;
    let pool = t.all[2].pool.clone();
    // As long as somebody has them, they can't be brought back.
    let mut slow = pool.begin().await.unwrap();
    let held = sqlx::query("SELECT 1 FROM messages WHERE id < 0 FOR UPDATE")
        .fetch_all(&mut *slow)
        .await
        .unwrap();
    assert_eq!(held.len(), 3);
    // A text's send id stands once, whether it is shown or set aside.
    let twice = sqlx::query(
        "INSERT INTO messages (space, id, channel, sender_device, epoch, envelope, server_time, send_id)
         SELECT space, id - 1000, channel, sender_device, epoch, envelope, server_time, send_id
         FROM messages WHERE id < 0 LIMIT 1",
    )
    .execute(&pool)
    .await;
    let twice = twice.unwrap_err();
    let twice = twice.as_database_error().unwrap();
    assert_eq!(twice.constraint(), Some("messages_send_id"));
    let elsewhere = async {
        until("the landing to wait for them", || async {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
                     WHERE datname = current_database() AND wait_event_type = 'Lock')",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        })
        .await;
        let mut other = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL lock_timeout = '2s'")
            .execute(&mut *other)
            .await
            .unwrap();
        let number = sqlx::query("SELECT nextval('messages_id_seq')")
            .execute(&mut *other)
            .await;
        slow.rollback().await.unwrap();
        number.map(|_| ())
    };
    let (_, number) = tokio::join!(t.c_takes_over(), elsewhere);
    number.expect("a number is given meanwhile");
    assert!(aside(&t.all[1], t.at_c).await.is_empty());
    assert_eq!(texts(&t.all[1], t.at_c).await.len(), 5);
}

/// A copy lets go of steps the new hub took otherwise. Should it become the
/// hub itself before it has those, its apps start the group again, also where
/// it had begun again among them.
#[tokio::test]
async fn a_copy_that_let_go_of_steps_and_has_no_others_moves_its_group_on() {
    let mut t = took_over(false).await;
    let c = t.all.remove(2);
    let (at_b, at_c, last) = (t.at_b as i64, t.at_c as i64, t.epoch as i64);
    let c = c
        .restart_after(async |pool| {
            // Both took another step after the last one they share, and in c's
            // the group began again.
            for (pool, space, step) in [(&t.all[1].pool, at_b, "b"), (pool, at_c, "c")] {
                let mut tx = pool.begin().await.unwrap();
                sqlx::query(
                    "INSERT INTO group_commits (space, channel, epoch, commit, head_sequence)
                     SELECT space, channel, epoch, convert_to($2, 'UTF8'), head_sequence
                     FROM groups WHERE space = $1",
                )
                .bind(space)
                .bind(step)
                .execute(&mut *tx)
                .await
                .unwrap();
                sqlx::query("UPDATE groups SET epoch = epoch + 1 WHERE space = $1")
                    .bind(space)
                    .execute(&mut *tx)
                    .await
                    .unwrap();
                tx.commit().await.unwrap();
            }
            let began = [
                "UPDATE groups SET start_epoch = epoch - 1 WHERE space = $1",
                "UPDATE group_segments SET ended_at_head = 1 WHERE space = $1",
                "INSERT INTO group_segments (space, channel, channel_start, group_name, group_start)
                 SELECT space, channel, epoch, channel, epoch FROM groups WHERE space = $1",
            ];
            for sql in began {
                sqlx::query(sql).bind(at_c).execute(pool).await.unwrap();
            }
            sqlx::raw_sql(
                "CREATE FUNCTION takes_no_step() RETURNS trigger LANGUAGE plpgsql AS
                     $$ BEGIN RAISE 'none for now'; END $$;
                 CREATE TRIGGER takes_no_step BEFORE INSERT ON group_commits FOR EACH ROW
                     EXECUTE FUNCTION takes_no_step();",
            )
            .execute(pool)
            .await
            .unwrap();
        })
        .await;
    until("c to let go of its step", || async {
        steps(&c, t.at_c).await.1 == last - 1
    })
    .await;
    assert_eq!(steps(&c, t.at_c).await.0, last + 1 + (1 << 20));
    sqlx::raw_sql("DROP TRIGGER takes_no_step ON group_commits")
        .execute(&c.pool)
        .await
        .unwrap();
    until("c to have the new hub's", || async {
        steps(&c, t.at_c).await == (last + 1, last)
    })
    .await;
}

/// Alice's conversation on a with Bob (homed at b) and Carol (homed at c),
/// of which neither home has a copy yet.
async fn of_three(all: &[TestServer]) -> (Conversation, Person) {
    let mut chat = conversation(&all[0], pb::SpaceKind::Group).await;
    let carol = Person::new();
    let at = "carol@c.example";
    join_by_invite(&all[0], &mut chat.at_a_alice, &chat.alice, &carol, at).await;
    (chat, carol)
}

/// The log `server` holds of `space`.
async fn log_of(server: &TestServer, space: u64) -> Vec<Signed> {
    let service = server.app.spaces.get(space).await.unwrap().unwrap();
    service.stored_entries(0, 500).await.unwrap().0
}

/// `who`'s move after `log` to space 9 of `to`, signed `at`: by hand, or a
/// failover from `hub`.
fn move_on(log: &[Signed], who: &Person, to: &str, hub: Option<&str>, at: u64) -> Signed {
    let state = Community::replay(log).unwrap();
    let (reason, reachability) = match hub {
        Some(hub) => {
            let (hub, since) = (Host::parse(hub).unwrap(), at - FAILOVER_AFTER_SECONDS);
            let report = sign_reachability(&who.identity, &state, &hub, since, at);
            (pb::MoveReason::Failover, vec![report])
        }
        None => (pb::MoveReason::Manual, vec![]),
    };
    sign_entry(
        &who.identity,
        state.head_sequence + 1,
        Some(state.head_hash),
        at,
        Change::HubMove(pb::HubMove {
            space: 9,
            to_domain: to.into(),
            reason: reason as i32,
            base_sequence: state.head_sequence,
            reachability,
        }),
    )
}

/// What the server that `entry` moves a's `space` to tells of it.
fn notice_of(space: u64, entry: Signed) -> pb::PeerFailover {
    pb::PeerFailover {
        entries: vec![],
        from_domain: A.into(),
        from_space: space,
        space: 9,
        entry: Some(entry),
        messages_through: 0,
        superseded: None,
    }
}

/// Whoever was removed since the backup can't have the conversation moved
/// before the removal is back, whether they ask themselves or have their
/// server tell of it.
#[tokio::test]
async fn whoever_a_server_put_back_forgot_the_removal_of_moves_nothing_away() {
    let mut all = servers(&[A, B, C]).await;
    let (mut chat, carol) = of_three(&all).await;
    let space = chat.space;
    let last = chat.at_a_alice.entry(&chat.alice.identity, invite(b"last"));
    let last = last.await;
    chat.at_a_alice.submit(last).await.unwrap();
    let removal = chat
        .at_a_alice
        .entry(&chat.alice.identity, kick(&carol))
        .await;
    chat.at_a_alice.submit(removal.clone()).await.unwrap();
    let known = Community::replay(&log_of(&all[0], space).await).unwrap();
    let at = known.head_sequence;
    drop(chat.at_a_alice);
    let a = all
        .remove(0)
        .restart_after(async |pool| {
            sqlx::query("DELETE FROM governance_log WHERE space = $1 AND sequence >= $2")
                .bind(space as i64)
                .bind(at as i64)
                .execute(pool)
                .await
                .unwrap();
            mark_restored(pool).await;
        })
        .await;
    let c = &all[1];
    let log = log_of(&a, space).await;
    let mut moves = [None, Some(A)]
        .map(|hub| move_on(&log, &carol, C, hub, now()))
        .to_vec();
    // And one beside the last entry of the backup, which wins against it.
    let beside = &log[..log.len() - 1];
    moves.push(move_on(beside, &carol, C, Some(A), now()));

    let document = carol.document_at("carol@c.example", 1);
    let (mut theirs, _) = Client::login_with(&a, &carol, document).await;
    theirs.open_space(space).await.unwrap();
    theirs.submit(moves[0].clone()).await.unwrap_err();
    for entry in &moves {
        assert_eq!(tell_from(c, A, notice_of(space, entry.clone())).await, 409);
        assert_eq!(log_head(&a, space).await, at as i64 - 1);
        assert_eq!(superseded_by(&a, space).await, None);
    }

    // Alice's app gives the removal back, and that stands.
    let document = chat.alice.document_at("alice@a.example", 1);
    let (mut alice, _) = Client::login_with(&a, &chat.alice, document).await;
    alice.open_space(space).await.unwrap();
    knows(&mut alice, at).await;
    let vouch = sign_vouch(&chat.alice.identity, &known, at, known.head_hash, now());
    let relay = pb::Relay {
        replaced: vec![],
        attester: chat.alice.id().to_vec(),
        attestation: Some(vouch),
    };
    alice.relay(removal, relay).await.unwrap();
    heard_long_ago(&a.pool, space).await;
    for entry in &moves {
        tell_from(c, A, notice_of(space, entry.clone())).await;
        assert_eq!(log_head(&a, space).await, at as i64);
        assert_eq!(superseded_by(&a, space).await, None);
    }
}

/// A takeover while the old hub was away for its restore is taken all the
/// same, once that hub knows what changed since its backup.
#[tokio::test]
async fn a_server_put_back_takes_a_failover_once_it_has_its_record_again() {
    let (mut all, cut) = three().await;
    let Split {
        chat,
        mut at_b_bob,
        at_b,
        ..
    } = split_conversation(&all).await;
    let (space, before) = (chat.space, log_head(&all[0], chat.space).await);
    cut.send_replace(true);
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(&all[1], at_b).await;
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved).await.unwrap();
    drop(chat.at_a_alice);
    let a = all
        .remove(0)
        .restart_after(async |pool| mark_restored(pool).await);
    let a = a.await;
    cut.send_replace(false);
    let b = &all[0];
    assert!(tell_until_answered(b, at_b, A).await, "taken too soon");
    assert_eq!(log_head(&a, space).await, before);

    let document = chat.alice.document_at("alice@a.example", 1);
    let (mut alice, _) = Client::login_with(&a, &chat.alice, document).await;
    alice.open_space(space).await.unwrap();
    knows(&mut alice, before as u64).await;
    heard_long_ago(&a.pool, space).await;
    // By its own next try, as nobody hurries it.
    until("the takeover to be taken", || async {
        log_head(&a, space).await == before + 1
    })
    .await;
    until("nothing left to tell", || async {
        let left = "SELECT count(*) FROM failover_notices WHERE domain = $1";
        let left = sqlx::query_scalar::<_, i64>(left).bind(A);
        left.fetch_one(&b.pool).await.unwrap() == 0
    })
    .await;
    let entry = alice.entry(&chat.alice.identity, invite(b"late")).await;
    let refused = alice.submit(entry).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoved, "{refused:?}");
    assert_eq!(refused.moved_domain, B);
}

/// The server a conversation left sends those who come late to where it went,
/// whatever another server tells: who was removed there since isn't known
/// here.
#[tokio::test]
async fn a_server_a_conversation_left_sends_nobody_on_to_a_third() {
    for away in [None, Some(A)] {
        let all = servers(&[A, B, C]).await;
        let (a, b, c) = (&all[0], &all[1], &all[2]);
        let (chat, carol) = of_three(&all).await;
        let space = chat.space;
        let before = log_of(a, space).await;
        let went = move_on(&before, &chat.bob, B, away, now());
        assert_eq!(tell_from(b, A, notice_of(space, went.clone())).await, 200);
        let head = before.len() as i64;
        assert_eq!(log_head(a, space).await, head);
        a_week_on(a).await;

        let log = log_of(a, space).await;
        for hub in [None, Some(B)] {
            let on = move_on(&log, &carol, C, hub, now());
            assert_eq!(tell_from(c, A, notice_of(space, on)).await, 409, "{hub:?}");
        }
        // Nor by a failover beside the move, which the rule would pick.
        let beside = (1..)
            .map(|n| move_on(&before, &carol, C, Some(A), now() - n))
            .find(|e| entry_hash(e) < entry_hash(&went))
            .unwrap();
        tell_from(c, A, notice_of(space, beside)).await;
        assert_eq!(log_head(a, space).await, head);
        assert_eq!(superseded_by(a, space).await, None, "{away:?}");
        let service = a.app.spaces.get(space).await.unwrap().unwrap();
        assert_eq!(service.moved_to().await.unwrap().domain.to_string(), B);
    }
}

/// A server that keeps a copy answers one the log never named as if it kept
/// none.
#[tokio::test]
async fn who_keeps_a_copy_is_told_to_no_server_the_log_does_not_name() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    let log = log_of(a, chat.space).await;
    let by_hand = move_on(&log, &chat.alice, C, None, now());
    let failover = move_on(&log, &chat.alice, C, Some(A), now());
    let side = |refused: Option<Signed>| pb::Superseded {
        domain: C.into(),
        space: 9,
        entries: vec![],
        messages_after: 0,
        refused,
    };
    let notices = [
        (by_hand.clone(), None),
        (failover.clone(), None),
        (failover.clone(), Some(side(None))),
        (failover.clone(), Some(side(Some(failover.clone())))),
        (failover, Some(side(Some(by_hand)))),
    ];
    for (n, (entry, superseded)) in notices.into_iter().enumerate() {
        let kept = pb::PeerFailover {
            superseded,
            ..notice_of(chat.space, entry)
        };
        let unknown = pb::PeerFailover {
            from_space: chat.space + 1,
            ..kept.clone()
        };
        // All but the number the owner finds its log line by.
        let says = async |notice| {
            let (status, body) = answer_to(c, B, notice).await;
            let mut body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            body["reference"] = Default::default();
            (status, body)
        };
        let none = says(unknown).await;
        assert_eq!(none.0, 404);
        assert_eq!(says(kept).await, none, "notice {n}");
    }
    // One it names is answered as before.
    let known = move_on(&log, &chat.alice, A, None, now());
    assert_eq!(tell_from(a, B, notice_of(chat.space, known)).await, 200);
}

/// Bob's and Carol's homes, cut off from the hub, hold what was signed for
/// each but tell nobody until the test has them do it.
struct Twice {
    chat: Conversation,
    carol: Person,
    at_b_bob: Client,
    at_c_carol: Client,
    at_b: u64,
    at_c: u64,
}

async fn cut_off_twice(all: &[TestServer], cut: &watch::Sender<bool>) -> Twice {
    let (b, c) = (&all[1], &all[2]);
    let Split {
        chat,
        carol,
        mut at_b_bob,
        at_b,
        at_c,
    } = split_conversation(all).await;
    cut.send_replace(true);
    until_out_of_reach(b, at_b).await;
    until_out_of_reach(c, at_c).await;
    let document = carol.document_at("carol@c.example", 1);
    let (mut at_c_carol, _) = Client::login_with(c, &carol, document).await;
    at_c_carol.open_space(at_c).await.unwrap();
    at_b_bob.open_space(at_b).await.unwrap();
    Twice {
        chat,
        carol,
        at_b_bob,
        at_c_carol,
        at_b,
        at_c,
    }
}

/// Submits `failover` at `server` and keeps its notices for later.
async fn taken_quietly(server: &TestServer, client: &mut Client, failover: Signed) {
    client.submit(failover).await.unwrap();
    sqlx::query("UPDATE failover_notices SET next_at = now() + interval '1 hour'")
        .execute(&server.pool)
        .await
        .unwrap();
}

/// Tells `to`, just back in reach, until it takes the notice: the first tries
/// may not get through.
async fn told_once_back(server: &TestServer, space: u64, to: &str) {
    until("the server back in reach to take the notice", || async {
        !tell_until_answered(server, space, to).await
    })
    .await;
}

/// Bob's and Carol's homes take over at once. The old hub hears from the one
/// that will lose first; all three still end up on one side, whichever of the
/// two servers hears of the other first.
async fn takes_over_twice(winner_tells_first: bool) {
    let (all, cut) = three().await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut t = cut_off_twice(&all, &cut).await;
    let by_bob = failover_entry(&mut t.at_b_bob, &t.chat.bob, B, t.at_b).await;
    let by_carol = failover_entry(&mut t.at_c_carol, &t.carol, C, t.at_c).await;
    let bob_wins =
        moose_core::community::entry_hash(&by_bob) < moose_core::community::entry_hash(&by_carol);
    taken_quietly(b, &mut t.at_b_bob, by_bob).await;
    taken_quietly(c, &mut t.at_c_carol, by_carol).await;

    let (winner, won_at, won, loser, lost_at) = match bob_wins {
        true => (b, t.at_b, B, c, t.at_c),
        false => (c, t.at_c, C, b, t.at_b),
    };
    cut.send_replace(false);
    told_once_back(loser, lost_at, A).await;
    let lost = if bob_wins { C } else { B };
    match winner_tells_first {
        true => assert!(!tell_until_answered(winner, won_at, lost).await),
        false => assert!(!tell_until_answered(loser, lost_at, won).await),
    }
    // The winner may have to be told to try again, until the old hub heard
    // from the loser that it gave way.
    tell_now(winner).await;
    tell_now(loser).await;
    until("the old hub to follow the side that won", || async {
        superseded_by(a, t.chat.space).await.as_deref() == Some(won)
    })
    .await;
    assert_eq!(superseded_by(loser, lost_at).await.as_deref(), Some(won));
    assert_eq!(superseded_by(winner, won_at).await, None);
}

#[tokio::test]
async fn two_honest_failovers_at_once_end_on_one_side() {
    takes_over_twice(false).await;
}

#[tokio::test]
async fn a_failover_that_loses_to_the_winners_notice_still_tells_the_old_hub() {
    takes_over_twice(true).await;
}

/// The old hub follows Bob's takeover. Carol, removed there since, signs one
/// of her own, dated as before and with a lower hash: the old hub stays.
#[tokio::test]
async fn a_later_takeover_does_not_move_the_old_hub_while_the_one_it_follows_stands() {
    let (all, cut) = three().await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut t = cut_off_twice(&all, &cut).await;
    let by_bob = failover_entry(&mut t.at_b_bob, &t.chat.bob, B, t.at_b).await;
    let bobs = moose_core::community::entry_hash(&by_bob);
    let log = t.at_c_carol.entries().await.unwrap();
    let state = Community::replay(&log).unwrap();
    let at = now();
    let mut back = 0;
    let by_carol = loop {
        let since = at - FAILOVER_AFTER_SECONDS - back;
        let hub = Host::parse(A).unwrap();
        let report = sign_reachability(&t.carol.identity, &state, &hub, since, at);
        let moved = t
            .at_c_carol
            .entry(
                &t.carol.identity,
                Change::HubMove(pb::HubMove {
                    space: t.at_c,
                    to_domain: C.into(),
                    reason: pb::MoveReason::Failover as i32,
                    base_sequence: state.head_sequence,
                    reachability: vec![report],
                }),
            )
            .await;
        if moose_core::community::entry_hash(&moved) < bobs {
            break moved;
        }
        back += 1;
    };
    taken_quietly(b, &mut t.at_b_bob, by_bob).await;
    taken_quietly(c, &mut t.at_c_carol, by_carol).await;
    cut.send_replace(false);
    told_once_back(b, t.at_b, A).await;
    let document = t.chat.alice.document_at("alice@a.example", 1);
    let (mut at_b_alice, _) = Client::login_with(b, &t.chat.alice, document).await;
    at_b_alice.open_space(t.at_b).await.unwrap();
    let kicked = at_b_alice
        .entry(&t.chat.alice.identity, kick(&t.carol))
        .await;
    at_b_alice.submit(kicked).await.unwrap();

    assert!(tell_until_answered(c, t.at_c, A).await, "told to try again");
    assert_eq!(superseded_by(a, t.chat.space).await, None);
    assert!(!tell_until_answered(c, t.at_c, B).await);
    assert_eq!(superseded_by(c, t.at_c).await.as_deref(), Some(B));
    assert_eq!(superseded_by(a, t.chat.space).await, None);
    assert_eq!(superseded_by(b, t.at_b).await, None);
}

/// The old hub's side wins, and whoever answers so names a server the log
/// never did: the failover's server follows the hub the side's entries name.
#[tokio::test]
async fn a_server_giving_way_follows_the_hub_the_winning_entries_name() {
    let (mut all, cut) = three().await;
    let Split {
        mut chat,
        mut at_b_bob,
        at_b,
        ..
    } = split_conversation(&all).await;
    cut.send_replace(true);
    // Alice kicks Bob, whose failover at his home hasn't seen that: void.
    let kicked = chat
        .at_a_alice
        .entry(&chat.alice.identity, kick(&chat.bob))
        .await;
    chat.at_a_alice.submit(kicked).await.unwrap();
    at_b_bob.open_space(at_b).await.unwrap();
    until_out_of_reach(&all[1], at_b).await;
    let moved = failover_entry(&mut at_b_bob, &chat.bob, B, at_b).await;
    at_b_bob.submit(moved).await.unwrap();

    let to_a = Recorder::start().await;
    let b = all.remove(1);
    let b = b.restart_with(|c| to_a.between(c, A)).await;
    to_a.change(|path, body| {
        if path != "/v1/peer/failover" {
            return body;
        }
        let mut answer = pb::PeerFailoverAnswer::decode(&body[..]).unwrap();
        answer.domain = "elsewhere.example".into();
        answer.space = 77;
        answer.encode_to_vec()
    });
    cut.send_replace(false);
    tell_now(&b).await;
    until("the failover's server to give way", || async {
        superseded_by(&b, at_b).await.is_some()
    })
    .await;
    let side: Vec<u8> = sqlx::query_scalar("SELECT superseded FROM spaces WHERE id = $1")
        .bind(at_b as i64)
        .fetch_one(&b.pool)
        .await
        .unwrap();
    let side = pb::Superseded::decode(side.as_slice()).unwrap();
    assert_eq!((side.domain.as_str(), side.space), (A, chat.space));
}

/// A removed member's takeover reaches the old hub first. The other one,
/// whose side removed them, is told to the server that took theirs, which
/// sees the removal, gives way and moves the old hub, though the entry hashes
/// alone would pick the removed member's.
#[tokio::test]
async fn a_takeover_voided_by_a_removal_on_the_other_side_gives_way_to_that_side() {
    let (all, cut) = three().await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut t = cut_off_twice(&all, &cut).await;
    let by_bob = failover_entry(&mut t.at_b_bob, &t.chat.bob, B, t.at_b).await;
    let bobs = moose_core::community::entry_hash(&by_bob);
    let log = t.at_c_carol.entries().await.unwrap();
    let state = Community::replay(&log).unwrap();
    let at = now();
    let mut back = 0;
    let by_carol = loop {
        let since = at - FAILOVER_AFTER_SECONDS - back;
        let hub = Host::parse(A).unwrap();
        let report = sign_reachability(&t.carol.identity, &state, &hub, since, at);
        let moved = t
            .at_c_carol
            .entry(
                &t.carol.identity,
                Change::HubMove(pb::HubMove {
                    space: t.at_c,
                    to_domain: C.into(),
                    reason: pb::MoveReason::Failover as i32,
                    base_sequence: state.head_sequence,
                    reachability: vec![report],
                }),
            )
            .await;
        if moose_core::community::entry_hash(&moved) < bobs {
            break moved;
        }
        back += 1;
    };
    taken_quietly(b, &mut t.at_b_bob, by_bob).await;
    taken_quietly(c, &mut t.at_c_carol, by_carol).await;
    let document = t.chat.alice.document_at("alice@a.example", 1);
    let (mut at_b_alice, _) = Client::login_with(b, &t.chat.alice, document).await;
    at_b_alice.open_space(t.at_b).await.unwrap();
    let kicked = at_b_alice
        .entry(&t.chat.alice.identity, kick(&t.carol))
        .await;
    at_b_alice.submit(kicked).await.unwrap();

    cut.send_replace(false);
    told_once_back(c, t.at_c, A).await;
    // The old hub, which had gone no further, took the removed member's move.
    assert_eq!(
        log_head(a, t.chat.space).await,
        log_head(c, t.at_c).await,
        "the old hub took the first takeover"
    );
    assert!(!tell_until_answered(b, t.at_b, C).await);
    assert_eq!(superseded_by(c, t.at_c).await.as_deref(), Some(B));
    tell_now(c).await;
    until("the old hub to follow the side that won", || async {
        superseded_by(a, t.chat.space).await.as_deref() == Some(B)
    })
    .await;
    assert_eq!(superseded_by(b, t.at_b).await, None);
}
