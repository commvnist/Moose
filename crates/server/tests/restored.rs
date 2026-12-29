//! What a server put back to a backup takes until its record is whole again
//! (src/collecting.rs).
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says, and
//! MOOSE_TEST_VALKEY_URL as tests/fanout.rs does.

mod common;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::*;
use moose_core::community::{Community, entry_hash, sign_vouch};
use moose_core::permissions::Permissions;
use moose_server::collecting::{LONGEST, NOBODY_CAME, OTHERS_FOLLOW};
use moose_server::community::Failure;

/// A conversation whose server went back in time.
struct Restored {
    server: TestServer,
    owner: Person,
    /// In it since before the backup, unless the owner is alone.
    member: Person,
    /// Where the backup's record ends.
    at: u64,
    /// The change the server lost, which the owner's app has.
    lost: Signed,
    /// What the owner's app has, the lost change included.
    known: Community,
    joiner: Person,
}

/// The server had the founding, an invite and a member when it was backed
/// up, and took one more change since. `declared`: its owner says that it
/// went back.
async fn restored(declared: bool) -> Restored {
    restored_with(declared, false).await
}

async fn restored_with(declared: bool, alone: bool) -> Restored {
    let (server, owner, mut client) = founded().await;
    let first = client.entry(&owner.identity, invite(b"welcome")).await;
    client.submit(first).await.unwrap();
    let member = Person::new();
    if !alone {
        let document = member.document(1, vec![]);
        let (mut theirs, ready) = Client::login_with(&server, &member, document).await;
        ready.unwrap();
        let joins = theirs
            .entry(&member.identity, join(&member, b"welcome"))
            .await;
        theirs.submit(joins).await.unwrap();
    }
    let at = client.head().await.sequence;
    let lost = client.entry(&owner.identity, invite(b"later")).await;
    client.submit(lost.clone()).await.unwrap();
    let known = Community::replay(&client.entries().await.unwrap()).unwrap();
    drop(client);
    sqlx::query("DELETE FROM governance_log WHERE sequence > $1")
        .bind(at as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    let mut db = server.pool.acquire().await.unwrap();
    for sql in [
        match declared {
            true => "SET moose.went_back = 'yes'",
            false => "SET moose.went_back = ''",
        },
        include_str!("../../../deploy/after-restore.sql"),
        "RESET moose.went_back",
    ] {
        sqlx::raw_sql(sql).execute(&mut *db).await.unwrap();
    }
    drop(db);
    Restored {
        server: server.restart_with(|_| {}).await,
        owner,
        member,
        at,
        lost,
        known,
        joiner: Person::new(),
    }
}

impl Restored {
    /// What becomes of a join signed and sent `later` seconds from now.
    async fn join(&self, later: u64) -> Result<u64, (ErrorCode, String)> {
        self.join_made(later, 0).await
    }

    /// The same, signed `ago` seconds before it is sent.
    async fn join_made(&self, later: u64, ago: u64) -> Result<u64, (ErrorCode, String)> {
        let log = &self.server.app.community;
        let head = log.head().await.unwrap();
        let (at, who) = (now() + later, &self.joiner);
        let previous = Some(head.hash.try_into().unwrap());
        let join = join(who, b"welcome");
        let entry = sign_entry(&who.identity, head.sequence + 1, previous, at - ago, join);
        let (id, device) = (who.id(), who.device.public());
        let taken = log.submit(&id, &device, &entry, "", None, None, None, at);
        match taken.await {
            Ok(taken) => Ok(taken.sequence),
            Err(Failure::Refused(e)) => Err((e.code, e.message)),
            Err(e) => panic!("{e:?}"),
        }
    }

    async fn is_held(&self, later: u64) -> bool {
        match self.join(later).await {
            Ok(_) => false,
            Err((_, says)) if says.contains("put back to a backup") => true,
            Err(e) => panic!("{e:?}"),
        }
    }

    /// The owner's app connects, whose record ends at `known`.
    async fn owner_knows(&self, known: Option<u64>) -> Client {
        app_knows(&self.server, &self.owner, known).await
    }

    /// Has the restore noted as `at`, by a clock that was wrong.
    async fn noted_at(self, at: u64) -> Self {
        sqlx::query(
            "UPDATE server_settings SET value = convert_to(jsonb_set(
                 convert_from(value, 'UTF8')::jsonb, '{at}', to_jsonb($1::bigint))::text, 'UTF8')
             WHERE name = 'restored'",
        )
        .bind(at as i64)
        .execute(&self.server.pool)
        .await
        .unwrap();
        let earlier = "UPDATE governance_log SET appended_at = to_timestamp($1::bigint - 3600)";
        sqlx::query(earlier)
            .bind(at as i64)
            .execute(&self.server.pool)
            .await
            .unwrap();
        self.restart().await
    }

    /// A change of `who`'s on top of the backup's record, signed `made`.
    async fn made(&self, who: &Person, change: Change, made: u64) -> Signed {
        let head = self.server.app.community.head().await.unwrap();
        let previous = Some(head.hash.try_into().unwrap());
        sign_entry(&who.identity, head.sequence + 1, previous, made, change)
    }

    async fn restart(self) -> Self {
        let server = self.server.restart_with(|_| {}).await;
        Self { server, ..self }
    }
}

/// `person`'s app connects and asks for what comes after `known`.
async fn app_knows(server: &TestServer, person: &Person, known: Option<u64>) -> Client {
    let (mut client, ready) = Client::login(server, person).await;
    assert!(ready.member);
    let asked = pb::GetEntries {
        after: known.unwrap_or(0),
        from_start: known.is_none(),
        limit: 500,
        reads_take_over: true,
    };
    client.request(Request::GetEntries(asked)).await.unwrap();
    client
}

#[tokio::test]
async fn nobody_joins_a_server_put_back_to_a_backup_before_its_lost_changes_are_back() {
    let r = restored(true).await;
    let (code, says) = r.join(0).await.unwrap_err();
    assert_eq!(code, ErrorCode::RateLimited, "{says}");
    assert_eq!(
        says,
        "This server was put back to a backup and is still collecting what changed since. Try again in a few minutes."
    );
    // The app sends it again each second. Before it is too old, it is told
    // for the person to read.
    let (code, _) = r.join_made(0, 280).await.unwrap_err();
    assert_eq!(code, ErrorCode::EntryRefused);

    // The page of an invite says the same, of one that is lost as well.
    let ask = async |code: &[u8]| {
        reqwest::Client::new()
            .post(format!("http://{}/v1/invite", r.server.addr))
            .json(&serde_json::json!({ "invite_code": B64.encode(code) }))
            .send()
            .await
            .unwrap()
    };
    for code in [b"welcome".as_slice(), b"later"] {
        let answer = ask(code).await;
        assert_eq!(answer.status(), 429);
        assert!(answer.headers().contains_key("retry-after"));
        let answer: serde_json::Value = answer.json().await.unwrap();
        assert_eq!(answer["code"], "RATE_LIMITED");
        assert_eq!(answer["message"], says);
    }

    // The owner's app knows more, and gives it back; its own new changes
    // wait meanwhile, as everyone's.
    let mut app = r.owner_knows(Some(r.at + 1)).await;
    let own = app.entry(&r.owner.identity, invite(b"new")).await;
    let refused = app.submit(own).await.unwrap_err();
    assert_eq!(common::code(&refused), ErrorCode::RateLimited);
    assert!(
        r.is_held(OTHERS_FOLLOW + 1).await,
        "a change is still missing"
    );
    let hash = r.known.head_hash;
    let vouch = sign_vouch(&r.owner.identity, &r.known, r.at + 1, hash, now());
    let relay = pb::Relay {
        replaced: vec![],
        attester: r.owner.id().to_vec(),
        attestation: Some(vouch),
    };
    app.relay(r.lost.clone(), relay).await.unwrap();
    assert!(r.is_held(0).await, "others may know more");
    assert_eq!(r.join(OTHERS_FOLLOW + 1).await.unwrap(), r.at + 2);
    assert_eq!(ask(b"later").await.status(), 200);
    // Over for good, also for a server started again.
    let mut r = r.restart().await;
    r.joiner = Person::new();
    assert_eq!(r.join(OTHERS_FOLLOW + 2).await.unwrap(), r.at + 3);
}

#[tokio::test]
async fn an_app_that_knows_less_than_the_backup_proves_nothing() {
    let r = restored(true).await;
    drop(r.owner_knows(Some(0)).await);
    // Nor once it caught up here, or a new device that has no record.
    drop(r.owner_knows(Some(r.at)).await);
    let r = r.restart().await;
    drop(r.owner_knows(Some(r.at)).await);
    assert!(r.is_held(LONGEST + 60).await);
    let (code, says) = r.join(LONGEST + 60).await.unwrap_err();
    assert_eq!(code, ErrorCode::EntryRefused);
    assert!(
        says.contains("once another member has opened the app"),
        "{says}"
    );
    assert!(r.is_held(NOBODY_CAME - 60).await);
    // Nobody who knew it comes back: it isn't shut for good.
    assert!(!r.is_held(NOBODY_CAME + 60).await);
}

#[tokio::test]
async fn an_app_that_knows_as_much_as_the_backup_ends_the_wait_unless_another_knows_more() {
    let r = restored(true).await;
    drop(r.owner_knows(Some(r.at)).await);
    assert!(r.is_held(OTHERS_FOLLOW - 10).await);
    // Remembered by a server started again meanwhile.
    let r = r.restart().await;
    assert!(r.is_held(0).await);
    assert!(!r.is_held(OTHERS_FOLLOW + 1).await);
}

#[tokio::test]
async fn nobody_holds_the_others_up_for_ever_by_naming_changes_nobody_has() {
    let r = restored(true).await;
    drop(r.owner_knows(Some(u64::MAX)).await);
    assert!(r.is_held(LONGEST - 60).await);
    let r = r.restart().await;
    drop(r.owner_knows(Some(u64::MAX)).await);
    assert!(!r.is_held(LONGEST + 1).await);
}

#[tokio::test]
async fn a_server_that_lost_nothing_or_went_back_long_ago_takes_changes_at_once() {
    let r = restored(false).await;
    assert_eq!(r.join(0).await.unwrap(), r.at + 1);

    let r = restored(true).await;
    let r = r.noted_at(now() - NOBODY_CAME - 60).await;
    assert_eq!(r.join(0).await.unwrap(), r.at + 1);

    // A community set up after the restore lacks nothing.
    let r = restored(true).await;
    sqlx::query("UPDATE governance_log SET appended_at = now() + interval '5 seconds'")
        .execute(&r.server.pool)
        .await
        .unwrap();
    let r = r.restart().await;
    assert_eq!(r.join(0).await.unwrap(), r.at + 1);
}

#[tokio::test]
async fn what_one_process_heard_counts_for_the_others() {
    let url = std::env::var("MOOSE_TEST_VALKEY_URL").expect("set MOOSE_TEST_VALKEY_URL");
    let mut r = restored(true).await;
    let pool = r.server.pool.clone();
    r.server = r
        .server
        .restart_with(|config| config.valkey_url = Some(url.clone()))
        .await;
    let other = TestServer::start_configured(pool, |config| config.valkey_url = Some(url)).await;
    assert!(r.is_held(LONGEST + 1).await);
    // An app that knew less at one, and caught up there, proves nothing at
    // the other either.
    drop(app_knows(&r.server, &r.member, Some(0)).await);
    drop(app_knows(&other, &r.member, Some(r.at)).await);
    assert!(r.is_held(LONGEST + 1).await, "it only caught up");
    drop(app_knows(&other, &r.owner, Some(r.at + 1)).await);
    assert!(r.is_held(LONGEST - 60).await, "a change is still missing");
    assert_eq!(r.join(LONGEST + 1).await.unwrap(), r.at + 1);
    // That the wait is over counts for the other as well.
    r.server = other;
    r.joiner = Person::new();
    r.server.app.community.sync().await.unwrap();
    assert_eq!(r.join(LONGEST + 2).await.unwrap(), r.at + 2);
}

/// When this server says that it was restored.
async fn noted(r: &Restored) -> u64 {
    let mark = moose_server::db::setting(&r.server.pool, "restored").await;
    let mark: serde_json::Value = serde_json::from_slice(&mark.unwrap().unwrap()).unwrap();
    mark["at"].as_u64().unwrap()
}

fn calls_themselves(who: &Person, name: &str) -> Change {
    Change::SetNickname(pb::SetNickname {
        member: who.id().to_vec(),
        nickname: name.into(),
        ..Default::default()
    })
}

impl Restored {
    fn vouched(&self, by: &Person, entry: &Signed) -> pb::Relay {
        let (next, hash) = (self.at + 1, entry_hash(entry));
        pb::Relay {
            replaced: vec![],
            attester: by.id().to_vec(),
            attestation: Some(sign_vouch(&by.identity, &self.known, next, hash, now())),
        }
    }

    /// Whether `entry`, which `by` gives back `later` seconds from now, is
    /// taken. Where it isn't, the app has to be told to try again.
    async fn takes_back(&self, by: &Person, entry: &Signed, relay: pb::Relay, later: u64) -> bool {
        let (id, device, at) = (by.id(), by.device.public(), now() + later);
        let log = &self.server.app.community;
        let taken = log.submit(&id, &device, entry, "", Some(&relay), None, None, at);
        match taken.await {
            Ok(_) => true,
            Err(Failure::Refused(e)) if e.code == ErrorCode::RateLimited => {
                assert!(e.message.contains("put back to a backup"), "{e:?}");
                false
            }
            Err(e) => panic!("{e:?}"),
        }
    }
}

#[tokio::test]
async fn a_new_change_sent_as_given_back_leaves_the_lost_one_its_place() {
    let r = restored(true).await;
    drop(app_knows(&r.server, &r.member, Some(r.at)).await);
    let me = &r.member;
    // Dated as the restore, which no date tells from a lost one.
    let new = r
        .made(me, calls_themselves(me, "new"), noted(&r).await)
        .await;
    assert!(!r.takes_back(me, &new, pb::Relay::default(), 0).await);
    assert!(!r.takes_back(me, &new, r.vouched(me, &new), 0).await);
    // An attester nobody checks, as the entry is their own.
    let mut forged = r.vouched(me, &new);
    forged.attester = r.owner.id().to_vec();
    assert!(!r.takes_back(me, &new, forged, 0).await);
    // Sent for them by an account that is in no record.
    let new = r.made(me, calls_themselves(me, "new"), now()).await;
    assert!(!r.takes_back(&r.joiner, &new, r.vouched(me, &new), 0).await);
    // By an identity they made just now, and vouch for.
    let joins = r.made(&r.joiner, join(&r.joiner, b"welcome"), now()).await;
    assert!(!r.takes_back(me, &joins, r.vouched(me, &joins), 0).await);
    // Whom the owner vouches for goes in.
    let lost = r.vouched(&r.owner, &r.lost);
    assert!(r.takes_back(&r.owner, &r.lost, lost, 0).await);
}

/// A move says where everyone goes from then on, so sending one as given back
/// doesn't get it past the wait: what was lost may be that its author was
/// removed.
#[tokio::test]
async fn a_move_sent_as_given_back_waits_as_a_new_one_does() {
    let r = restored(true).await;
    let away = Change::HubMove(pb::HubMove {
        space: 9,
        to_domain: "b.example".into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence: r.at,
        ..Default::default()
    });
    // Also dated long ago: never as a refusal, which an app takes for this
    // server hiding changes.
    for made in [now(), now() - 3600] {
        let moves = r.made(&r.owner, away.clone(), made).await;
        let relay = r.vouched(&r.member, &moves);
        assert!(!r.takes_back(&r.owner, &moves, relay, 0).await);
    }
}

/// The restore's time is noted while the old server still takes changes, or
/// by a clock that was behind: what was lost may be younger.
#[tokio::test]
async fn a_lost_change_made_after_the_noted_restore_comes_back() {
    for after in [60, 15 * 60] {
        let r = restored(true).await.noted_at(now() - after).await;
        drop(r.owner_knows(Some(r.at + 1)).await);
        assert!(noted(&r).await + after <= now());
        let lost = r.vouched(&r.owner, &r.lost);
        assert!(r.takes_back(&r.owner, &r.lost, lost, 0).await, "{after}");

        // Another's, given back by another member.
        let r = restored(true).await.noted_at(now() - after).await;
        let theirs = calls_themselves(&r.member, "Ada");
        let theirs = r.made(&r.member, theirs, now()).await;
        let vouched = r.vouched(&r.owner, &theirs);
        assert!(r.takes_back(&r.owner, &theirs, vouched, 0).await, "{after}");

        // Or by themselves alone, once others had their minute.
        let r = restored(true).await.noted_at(now() - after).await;
        drop(app_knows(&r.server, &r.member, Some(r.at + 1)).await);
        let theirs = calls_themselves(&r.member, "Ada");
        let theirs = r.made(&r.member, theirs, now()).await;
        let alone = || r.vouched(&r.member, &theirs);
        assert!(!r.takes_back(&r.member, &theirs, alone(), 0).await);
        assert!(!r.takes_back(&r.member, &theirs, alone(), 30).await);
        assert!(
            r.takes_back(&r.member, &theirs, alone(), 65).await,
            "{after}"
        );
    }
}

#[tokio::test]
async fn the_minute_of_who_gives_back_alone_counts_from_what_any_process_heard() {
    let url = std::env::var("MOOSE_TEST_VALKEY_URL").expect("set MOOSE_TEST_VALKEY_URL");
    let mut r = restored(true).await;
    let pool = r.server.pool.clone();
    r.server = r
        .server
        .restart_with(|config| config.valkey_url = Some(url.clone()))
        .await;
    let other = TestServer::start_configured(pool, |config| config.valkey_url = Some(url)).await;
    let me = &r.member;
    let mine = r.made(me, calls_themselves(me, "Ada"), now()).await;
    // Nobody who knew the record came to either.
    assert!(!r.takes_back(me, &mine, r.vouched(me, &mine), 65).await);
    drop(app_knows(&other, me, Some(r.at + 1)).await);
    assert!(!r.takes_back(me, &mine, r.vouched(me, &mine), 30).await);
    assert!(r.takes_back(me, &mine, r.vouched(me, &mine), 65).await);
}

#[tokio::test]
async fn a_wait_whose_clock_was_ahead_is_over_once_it_is_right() {
    let r = restored(true).await;
    let r = r.noted_at(now() + 3 * NOBODY_CAME).await;
    assert_eq!(r.join(0).await.unwrap(), r.at + 1);
}

#[tokio::test]
async fn an_owner_alone_waits_for_nobody_else() {
    let r = restored_with(true, true).await;
    // A new device, which has no record.
    drop(r.owner_knows(None).await);
    assert!(r.is_held(LONGEST - 60).await);
    assert!(!r.is_held(LONGEST + 60).await);
}

/// Who removes somebody is told what works at once, and it does.
#[tokio::test]
async fn somebody_whose_kick_waits_can_be_kept_out_at_once() {
    let r = restored(true).await;
    make_home_account(&r.server, &r.member, "member").await;
    let (mut theirs, _) = Client::login(&r.server, &r.member).await;
    let kick = |ago: u64| {
        let member = r.member.id().to_vec();
        let kick = pb::Kick {
            member,
            ..Default::default()
        };
        r.made(&r.owner, Change::Kick(kick), now() - ago)
    };
    let mut owner = r.owner_knows(Some(r.at + 1)).await;
    let refused = owner.submit(kick(280).await).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::EntryRefused);
    assert!(
        refused.message.contains("sudo moose accounts suspend"),
        "{refused:?}"
    );
    moose_server::operator::suspend(&r.server.pool, "member")
        .await
        .unwrap();
    let closed = async {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::Message;
        while let Some(Ok(m)) = theirs.socket.next().await {
            if matches!(m, Message::Close(_)) {
                break;
            }
        }
    };
    let within = std::time::Duration::from_secs(10);
    tokio::time::timeout(within, closed).await.expect("closed");
    let document = r.member.document(1, vec![]);
    let refused = Client::login_with(&r.server, &r.member, document).await.1;
    let refused = refused.unwrap_err();
    assert!(refused.message.contains("suspended"), "{refused:?}");
}

/// The app deletes an account only once it left, so it must hear at once
/// that it can't.
#[tokio::test]
async fn whoever_leaves_hears_at_once_that_it_has_to_wait() {
    let r = restored(true).await;
    let mut theirs = app_knows(&r.server, &r.member, Some(r.at)).await;
    let leave = r
        .made(&r.member, Change::Leave(pb::Leave::default()), now())
        .await;
    let refused = theirs.submit(leave).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::EntryRefused, "{refused:?}");
    assert!(refused.message.contains("in a few minutes"), "{refused:?}");
}

/// The backup knows the owner by the key they had then. Since then somebody
/// joined, the owner changed their keys and removed a member; `lost` is that,
/// in order.
struct NewKeys {
    server: TestServer,
    owner: Person,
    /// The owner's keys since.
    now: Person,
    member: Person,
    joined: Person,
    known: Community,
    lost: Vec<Signed>,
    replaced: pb::RotateIdentity,
}

async fn new_keys_since() -> NewKeys {
    let r = restored(true).await;
    let (server, owner, member, joined) = (r.server, r.owner, r.member, Person::new());
    let mut log = r.known.clone();
    let now_keys = Person::new();
    let certificate = moose_core::identity::issue_device_certificate(
        &now_keys.identity,
        now_keys.device.public(),
        "Laptop",
        now(),
    );
    let (statement, document) = moose_core::identity::rotate_identity(
        &owner.recovery,
        &owner.document(1, vec![]),
        &now_keys.identity,
        &certificate,
        now(),
    )
    .unwrap();
    let replaced = pb::RotateIdentity {
        statement: Some(statement),
        new_document: Some(document),
    };
    let mut lost = vec![r.lost];
    for (by, change) in [
        (&joined, join(&joined, b"later")),
        (&now_keys, Change::RotateIdentity(replaced.clone())),
        (
            &now_keys,
            Change::Kick(pb::Kick {
                member: member.id().to_vec(),
                ..Default::default()
            }),
        ),
    ] {
        let entry = sign_entry(
            &by.identity,
            log.head_sequence + 1,
            Some(log.head_hash),
            now(),
            change,
        );
        log.apply(&entry).unwrap();
        lost.push(entry);
    }
    NewKeys {
        server,
        owner,
        now: now_keys,
        member,
        joined,
        known: log,
        lost,
        replaced,
    }
}

impl NewKeys {
    /// `by` hands in the lost change `at`, its vouch with `replaced`.
    async fn hands_in(
        &self,
        by: &Person,
        at: usize,
        replaced: &[pb::RotateIdentity],
        late: u64,
    ) -> Result<u64, String> {
        let entry = &self.lost[at];
        let sequence = moose_core::community::open_entry(entry).unwrap().0.sequence;
        let vouch = sign_vouch(
            &by.identity,
            &self.known,
            sequence,
            entry_hash(entry),
            now(),
        );
        let relay = pb::Relay {
            attester: by.id().to_vec(),
            attestation: Some(vouch),
            replaced: replaced.to_vec(),
        };
        let (id, device, log) = (by.id(), by.device.public(), &self.server.app.community);
        match log
            .submit(
                &id,
                &device,
                entry,
                "",
                Some(&relay),
                None,
                None,
                now() + late,
            )
            .await
        {
            Ok(taken) => Ok(taken.sequence),
            Err(Failure::Refused(e)) => Err(e.message),
            Err(e) => panic!("{e:?}"),
        }
    }
}

/// The owner's new device alone has what followed the backup.
#[tokio::test]
async fn whoever_changed_their_keys_since_the_backup_gives_back_what_followed() {
    let r = new_keys_since().await;
    let proof = std::slice::from_ref(&r.replaced);
    // An invite, which its author's word stands behind, from anybody's hand.
    r.hands_in(&r.now, 0, &[], 0).await.unwrap();
    // A join needs a member's: neither the new key alone nor who joined is
    // one, nor somebody who names the owner's change for their own.
    for (who, replaced) in [(&r.now, &[][..]), (&r.joined, &[]), (&r.joined, proof)] {
        let refused = r.hands_in(who, 1, replaced, 0).await.unwrap_err();
        assert!(refused.contains("still collecting"), "{refused}");
        // Nor once nobody is waited for any more.
        let late = NOBODY_CAME + 60;
        let refused = r.hands_in(who, 1, replaced, late).await.unwrap_err();
        assert!(refused.contains("vouched"), "{refused}");
    }
    // Nor does somebody with the owner's old key make such a change.
    let thief = Person::new();
    let stolen = moose_core::identity::RecoveryKey::from_seed(r.owner.identity.to_seed());
    let made_up = pb::RotateIdentity {
        statement: Some(moose_core::identity::sign_rotation(
            &stolen,
            r.owner.id(),
            thief.id(),
            now(),
        )),
        new_document: Some(thief.document(3, vec![])),
    };
    assert!(r.hands_in(&thief, 1, &[made_up], 0).await.is_err());
    for at in 1..4 {
        r.hands_in(&r.now, at, proof, 0).await.unwrap();
    }
    let c = r.server.app.community.inspect(Clone::clone).await.unwrap();
    assert_eq!(c.head_hash, r.known.head_hash);
    assert!(!c.is_member(&r.member.id()));
}

/// The one removed is the only one here who still has it.
#[tokio::test]
async fn a_removal_comes_back_also_by_the_app_of_whom_it_removed() {
    let r = restored(true).await;
    let kick = Change::Kick(pb::Kick {
        member: r.member.id().to_vec(),
        ..Default::default()
    });
    let kick = r.made(&r.owner, kick, now()).await;
    let relay = r.vouched(&r.member, &kick);
    assert!(r.takes_back(&r.member, &kick, relay, 0).await);
    let log = &r.server.app.community;
    assert!(!log.is_member(&r.member.id()).await);
}

/// Nobody gets in by an invite that ended, by dating their join back.
#[tokio::test]
async fn nobody_hands_in_their_own_join_dated_back() {
    let r = restored(true).await;
    let joins = r.made(&r.joiner, join(&r.joiner, b"welcome"), now()).await;
    let relay = r.vouched(&r.joiner, &joins);
    let (id, device) = (r.joiner.id(), r.joiner.device.public());
    let log = &r.server.app.community;
    let later = now() + OTHERS_FOLLOW + 400;
    drop(r.owner_knows(Some(r.at)).await);
    let taken = log.submit(&id, &device, &joins, "", Some(&relay), None, None, later);
    let refused = match taken.await {
        Err(Failure::Refused(e)) => e.code,
        other => panic!("{other:?}"),
    };
    assert_eq!(refused, ErrorCode::NotPermitted);
    assert!(!log.is_member(&r.joiner.id()).await);
}

async fn submitted(client: &mut Client, who: &Person, change: Change) -> u64 {
    let entry = client.entry(&who.identity, change).await;
    client.submit(entry).await.unwrap().sequence
}

/// Who can't see a channel opens it to nobody by dating that back either,
/// with a vouch that holds for nothing.
#[tokio::test]
async fn nobody_opens_a_channel_they_cannot_see_by_dating_it_back() {
    let (server, owner, mut client) = founded().await;
    let member = Person::new();
    let everyone = |allow, deny, channel| {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(channel)),
            subject: Some(pb::set_overwrite::Subject::Role(
                moose_core::community::EVERYONE,
            )),
            allow,
            deny,
        })
    };
    let view = Permissions::VIEW_CHANNEL.0;
    let made = Change::CreateRole(pb::CreateRole {
        name: "Keepers".into(),
        permissions: (Permissions::MANAGE_ROLES | Permissions::MANAGE_CHANNELS).0 | view,
        ..Default::default()
    });
    let role = submitted(&mut client, &owner, made).await;
    let hidden = Change::CreateChannel(pb::CreateChannel {
        name: "hidden".into(),
        ..Default::default()
    });
    let hidden = submitted(&mut client, &owner, hidden).await;
    let closed = everyone(0, view, hidden);
    submitted(&mut client, &owner, closed).await;
    let welcome = invite(b"welcome");
    submitted(&mut client, &owner, welcome).await;
    let document = member.document(1, vec![]);
    let mut theirs = Client::login_with(&server, &member, document).await.0;
    let joins = join(&member, b"welcome");
    submitted(&mut theirs, &member, joins).await;
    let given = Change::SetMemberRoles(pb::SetMemberRoles {
        member: member.id().to_vec(),
        roles: vec![role],
    });
    submitted(&mut client, &owner, given).await;

    let opens = everyone(view, 0, hidden);
    let entry = theirs.entry(&member.identity, opens).await;
    let known = Community::replay(&client.entries().await.unwrap()).unwrap();
    let (next, hash) = (known.head_sequence + 1, entry_hash(&entry));
    let relay = |by: &Person, hash| pb::Relay {
        replaced: vec![],
        attester: owner.id().to_vec(),
        attestation: Some(sign_vouch(&by.identity, &known, next, hash, now())),
    };
    let (id, device, log) = (member.id(), member.device.public(), &server.app.community);
    let later = now() + 400;
    for (what, relay) in [
        ("signed by themselves for the owner", relay(&member, hash)),
        ("the owner's, for something else", relay(&owner, [7; 32])),
        ("none", pb::Relay::default()),
    ] {
        let taken = log.submit(&id, &device, &entry, "", Some(&relay), None, None, later);
        let taken = taken.await;
        assert!(
            matches!(taken, Err(Failure::Refused(_))),
            "{what}: {taken:?}"
        );
    }
    assert_eq!(log.head().await.unwrap().sequence, known.head_sequence);
    // Whom the owner, who sees it, vouches for may, a minute after the last
    // refusal.
    let (vouched, later) = (relay(&owner, hash), later + 70);
    let taken = log.submit(&id, &device, &entry, "", Some(&vouched), None, None, later);
    assert_eq!(taken.await.unwrap().sequence, next);
}

/// The server suspended the owner's account under the key it knows.
#[tokio::test]
async fn a_new_key_vouches_for_nothing_where_the_account_is_suspended() {
    let r = new_keys_since().await;
    r.hands_in(&r.now, 0, &[], 0).await.unwrap();
    sqlx::query(
        "INSERT INTO home_accounts (name, identity_key, user_handle, suspended_at)
         VALUES ('owner', $1, 'owner', now())",
    )
    .bind(r.owner.id().to_vec())
    .execute(&r.server.pool)
    .await
    .unwrap();
    let proof = std::slice::from_ref(&r.replaced);
    assert!(r.hands_in(&r.now, 1, proof, 0).await.is_err());
}
