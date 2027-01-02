//! Conversations hosted beside the community: spaces, end to end against
//! a real PostgreSQL (MOOSE_TEST_DATABASE_URL, as for the gateway tests).

mod common;

use common::files::{own_pass, pass_of, read, stored as file_in};
use common::kept::stop;
use common::*;

/// A founded server whose owner, Alice, is a home account with a group
/// conversation she founded, and Bob, invited to it, signed in.
async fn group_with_bob() -> (TestServer, Person, Client, Person, Client, u64) {
    let (server, alice, mut a) = founded().await;
    make_home_account(&server, &alice, "alice").await;
    let space = a.create_space(pb::SpaceKind::Group).await.unwrap();
    let ready = a.open_space(space).await.unwrap();
    assert!(ready.needs_founding && !ready.member);
    a.submit(found_conversation(&alice, pb::SpaceKind::Group))
        .await
        .unwrap();
    let bob = Person::new();
    let entry = a.entry(alice.signer(), invite_for(b"for-bob", &bob)).await;
    a.submit(entry).await.unwrap();
    let (mut b, ready) = Client::login(&server, &bob).await;
    assert!(!ready.member, "Bob is no member of the community");
    let ready = b.open_space(space).await.unwrap();
    assert!(!ready.member && !ready.needs_founding);
    let entry = b.entry(bob.signer(), join(&bob, b"for-bob")).await;
    b.submit(entry).await.unwrap();
    (server, alice, a, bob, b, space)
}

#[tokio::test]
async fn only_who_has_an_account_starts_conversations() {
    let (server, owner, mut client) = founded().await;
    sqlx::query("DELETE FROM home_accounts")
        .execute(&server.pool)
        .await
        .unwrap();
    let refused = client
        .create_space(pb::SpaceKind::Direct)
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    make_home_account(&server, &owner, "owner").await;
    let space = client.create_space(pb::SpaceKind::Direct).await.unwrap();
    assert_ne!(space, 0);
    // The community is no conversation to make.
    let refused = client
        .create_space(pb::SpaceKind::Community)
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Malformed);
}

#[tokio::test]
async fn a_conversation_is_founded_only_by_its_maker_as_the_kind_it_was_made_for() {
    let (server, alice, mut a) = founded().await;
    make_home_account(&server, &alice, "alice").await;
    let space = a.create_space(pb::SpaceKind::Direct).await.unwrap();
    let mallory = Person::new();
    let (mut m, _) = Client::login(&server, &mallory).await;
    m.open_space(space).await.unwrap();
    let refused = m
        .submit(found_conversation(&mallory, pb::SpaceKind::Direct))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    a.open_space(space).await.unwrap();
    let refused = a
        .submit(found_conversation(&alice, pb::SpaceKind::Group))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    let refused = a.submit(found(&alice)).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    a.submit(found_conversation(&alice, pb::SpaceKind::Direct))
        .await
        .unwrap();
    assert!(a.open_space(space).await.unwrap().member);
}

#[tokio::test]
async fn a_space_is_reached_only_once_opened_and_keeps_its_log_and_events_apart() {
    let (server, _alice, mut a, bob, mut b, space) = group_with_bob().await;
    // Bob's requests reach the space, not the community, whose log he
    // can't read.
    assert_eq!(b.entries().await.unwrap().len(), 3);
    b.space = 0;
    assert_eq!(code(&b.entries().await.unwrap_err()), ErrorCode::NotAMember);
    // The community's head and the conversation's differ.
    a.space = 0;
    let community = a.head().await;
    a.space = space;
    let conversation = a.head().await;
    assert_ne!(community.root_hash, conversation.root_hash);
    // A connection that hasn't opened the space can't use it.
    let carol = Person::new();
    let (mut c, _) = Client::login(&server, &carol).await;
    c.space = space;
    assert_eq!(
        code(
            &c.request(Request::GetHead(pb::GetHead::default()))
                .await
                .unwrap_err()
        ),
        ErrorCode::NotFound
    );
    // Nor does it hear the space's events: Alice's second connection,
    // which opened only the community, hears nothing of Bob leaving.
    let (mut a2, _) = Client::login(&server, &_alice).await;
    b.space = space;
    let leave = b.entry(bob.signer(), Change::Leave(pb::Leave {})).await;
    b.submit(leave).await.unwrap();
    a.event_where(|e| matches!(e, pb::event::Event::EntryAppended(_)).then_some(()))
        .await;
    assert!(a.frame_spaces.contains(&space));
    a2.space = 0;
    a2.head().await;
    assert!(
        a2.frame_spaces.iter().all(|s| *s == 0),
        "{:?}",
        a2.frame_spaces
    );
}

#[tokio::test]
async fn the_owner_may_leave_a_conversation_and_the_sweep_deletes_it_once_empty() {
    let (server, alice, mut a, bob, mut b, space) = group_with_bob().await;
    let leave = a.entry(alice.signer(), Change::Leave(pb::Leave {})).await;
    a.submit(leave).await.unwrap();
    // Bob, now its owner, keeps reading it: Found, invite, join, leave.
    assert_eq!(b.entries().await.unwrap().len(), 4);
    server.app.spaces.sweep(true).await.unwrap();
    assert!(
        server
            .app
            .spaces
            .get(space)
            .await
            .expect("spaces readable")
            .is_some()
    );
    let leave = b.entry(bob.signer(), Change::Leave(pb::Leave {})).await;
    b.submit(leave).await.unwrap();
    server.app.spaces.sweep(true).await.unwrap();
    assert!(
        server
            .app
            .spaces
            .get(space)
            .await
            .expect("spaces readable")
            .is_none()
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_log WHERE space = $1")
        .bind(space as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
    assert_eq!(
        code(&b.open_space(space).await.unwrap_err()),
        ErrorCode::NotFound
    );
    // The community is untouched.
    a.space = 0;
    assert_eq!(a.entries().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_space_never_founded_is_swept_after_a_day() {
    let (server, alice, mut a) = founded().await;
    make_home_account(&server, &alice, "alice").await;
    let fresh = a.create_space(pb::SpaceKind::Direct).await.unwrap();
    let old = a.create_space(pb::SpaceKind::Direct).await.unwrap();
    sqlx::query("UPDATE spaces SET created_at = now() - interval '25 hours' WHERE id = $1")
        .bind(old as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    server.app.spaces.sweep(true).await.unwrap();
    assert!(
        server
            .app
            .spaces
            .get(fresh)
            .await
            .expect("spaces readable")
            .is_some()
    );
    assert!(
        server
            .app
            .spaces
            .get(old)
            .await
            .expect("spaces readable")
            .is_none()
    );
}

/// Nobody is told that a conversation is gone because the database can't be
/// asked for it now, nor because the server doesn't serve it yet.
#[tokio::test]
async fn a_space_that_cant_be_read_now_isnt_said_to_be_missing() {
    let (server, _alice, _a, _bob, mut b, space) = group_with_bob().await;
    let space = copied(&server.pool, space).await;
    let rename = async |sql: &'static str| {
        sqlx::query(sql).execute(&server.pool).await.unwrap();
    };
    rename("ALTER TABLE spaces RENAME TO spaces_away").await;
    let refused = b.open_space(space).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Internal);
    rename("ALTER TABLE spaces_away RENAME TO spaces").await;
    assert!(b.open_space(space).await.unwrap().member);
}

/// One stored as the database went away: its maker never heard of it, and
/// nothing here loaded it.
#[tokio::test]
async fn a_space_stored_unheard_of_is_swept_after_a_day_too() {
    let (server, alice, _a) = founded().await;
    make_home_account(&server, &alice, "alice").await;
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, created_at)
         VALUES (7, $1, 1, now() - interval '25 hours')",
    )
    .bind(alice.id().as_bytes().as_slice())
    .execute(&server.pool)
    .await
    .unwrap();
    server.app.spaces.sweep(true).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM spaces")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn spaces_survive_a_restart() {
    let (server, _alice, _a, bob, _b, space) = group_with_bob().await;
    let server = server.restart().await;
    let (mut b, _) = Client::login(&server, &bob).await;
    assert!(b.open_space(space).await.unwrap().member);
    assert_eq!(b.entries().await.unwrap().len(), 3);
}

#[tokio::test]
async fn a_person_keeps_at_most_500_conversations_on_a_server() {
    let (server, alice, mut a) = founded().await;
    make_home_account(&server, &alice, "alice").await;
    // Stand-ins for 499 made earlier.
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind) SELECT g, $1, 1 FROM generate_series(1, 499) g",
    )
    .bind(alice.id().as_bytes().as_slice())
    .execute(&server.pool)
    .await
    .unwrap();
    a.create_space(pb::SpaceKind::Direct).await.unwrap();
    let refused = a.create_space(pb::SpaceKind::Direct).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::RateLimited);
    // Someone else still may.
    let bob = Person::new();
    let (mut b, _) = Client::login(&server, &bob).await;
    make_home_account(&server, &bob, "bob").await;
    b.create_space(pb::SpaceKind::Direct).await.unwrap();
}

#[tokio::test]
async fn founding_a_conversation_leaves_the_setup_link_working() {
    let server = TestServer::start_on(fresh_database().await).await;
    let owner = Person::new();
    let (mut c, ready) = Client::login(&server, &owner).await;
    assert!(ready.needs_founding);
    make_home_account(&server, &owner, "owner").await;
    let space = c.create_space(pb::SpaceKind::Direct).await.unwrap();
    c.open_space(space).await.unwrap();
    c.submit(found_conversation(&owner, pb::SpaceKind::Direct))
        .await
        .unwrap();
    c.space = 0;
    let token = server.claim_token.clone().unwrap();
    c.submit_with_token(found(&owner), &token).await.unwrap();
}

#[tokio::test]
async fn a_spaces_history_holds_only_its_own_messages() {
    let (server, alice, mut a) = founded().await;
    make_home_account(&server, &alice, "alice").await;
    let space = a.create_space(pb::SpaceKind::Group).await.unwrap();
    a.open_space(space).await.unwrap();
    a.submit(found_conversation(&alice, pb::SpaceKind::Group))
        .await
        .unwrap();
    let create = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "chat".into(),
        ..Default::default()
    });
    let entry = a.entry(alice.signer(), create).await;
    let channel = a.submit(entry).await.unwrap().sequence;
    // The same channel number holds a message in the community too.
    for (in_space, envelope) in [
        (0i64, b"community".as_slice()),
        (space as i64, b"conversation"),
    ] {
        sqlx::query(
            "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time)
             VALUES ($1, $2, $3, 1, $4, 1)",
        )
        .bind(in_space)
        .bind(channel as i64)
        .bind(alice.device.public().as_bytes().as_slice())
        .bind(envelope)
        .execute(&server.pool)
        .await
        .unwrap();
    }
    let reply = a
        .request(Request::GetHistory(pb::GetHistory {
            ids: vec![],
            pins: false,
            thread: 0,
            channel,
            before: 0,
            limit: 0,
            ..Default::default()
        }))
        .await
        .unwrap();
    let Reply::Messages(m) = reply else {
        panic!("unexpected reply {reply:?}")
    };
    let envelopes: Vec<&[u8]> = m.messages.iter().map(|m| m.envelope.as_slice()).collect();
    assert_eq!(envelopes, vec![b"conversation".as_slice()]);
}

#[tokio::test]
async fn a_community_ban_leaves_the_banned_persons_conversations_going() {
    let (_server, alice, mut a, bob, mut b, space) = group_with_bob().await;
    a.space = 0;
    let ban = Change::Ban(pb::Ban {
        suspend: false,
        reason_hash: Default::default(),
        member: bob.id().to_vec(),
        reason: "spam".into(),
    });
    let entry = a.entry(alice.signer(), ban).await;
    a.submit(entry).await.unwrap();
    b.space = 0;
    let refused = b
        .request(Request::GetHead(pb::GetHead::default()))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Banned);
    b.space = space;
    assert_eq!(b.entries().await.unwrap().len(), 3);
}

#[tokio::test]
async fn opening_spaces_counts_against_the_connections_allowance() {
    let (_server, _alice, mut a) = founded().await;
    // On a held clock the allowance, 60 frames at once, isn't refilled,
    // however slow the machine. Held, it would still run ahead whenever
    // all wait for the database, but for a blocking task under way.
    let (_held, released) = std::sync::mpsc::channel::<()>();
    tokio::task::spawn_blocking(move || released.recv_timeout(std::time::Duration::from_secs(60)));
    tokio::time::pause();
    let mut limited = 0;
    for _ in 0..100 {
        match a.open_space(12345).await {
            Err(e) if code(&e) == ErrorCode::RateLimited => limited += 1,
            Err(e) => assert_eq!(code(&e), ErrorCode::NotFound),
            Ok(_) => panic!("no such space"),
        }
    }
    assert!(limited >= 40, "100 frames at once, {limited} limited");
}

#[tokio::test]
async fn a_conversation_members_new_steps_reach_the_conversation() {
    let (_server, _alice, mut a, mut bob, mut b, space) = group_with_bob().await;
    // Events from before are no answer to it.
    a.events.clear();
    bob.step();
    b.give_steps(bob.account()).await.unwrap();
    // Bob is no community member: the event comes in the conversation.
    loop {
        if let Frame::Event(e) = a.frame().await
            && let Some(pb::event::Event::AccountSteps(told)) = e.event
        {
            assert_eq!(told.account, bob.id().to_vec());
            assert_eq!(a.frame_spaces.last(), Some(&space));
            break;
        }
    }
}

/// The others hear it at once, and the log lists the device no more as soon as
/// one of the account's own says so.
#[tokio::test]
async fn a_device_taken_off_is_out_of_the_account_s_conversations() {
    let (server, _alice, mut a, mut bob, mut b, space) = group_with_bob().await;
    let known = bob.state.steps().len();
    let phone = bob.another_device();
    let adds = Change::Account(bob.state.to_proto(known));
    let entry = b.entry(bob.signer(), adds).await;
    b.submit(entry).await.unwrap();
    let (mut lost, _) = Client::login(&server, &phone).await;
    assert!(lost.open_space(space).await.unwrap().member);
    let off = phone.device.public();
    let (who, service) = (bob.id(), server.app.spaces.get(space).await);
    let service = service.unwrap().unwrap();
    let lists = async || service.inspect(|c| c.lists_device(&who, &off)).await;
    assert_eq!(lists().await, Some(true));

    let known = bob.state.steps().len();
    bob.renew(&[off]);
    b.give_steps(bob.account()).await.unwrap();
    assert!(lost.closes().await, "its connection");
    // That it was let in may come before.
    loop {
        if let Frame::Event(e) = a.frame().await
            && let Some(pb::event::Event::AccountSteps(told)) = e.event
            && told.steps == bob.state.signed_after(known)
        {
            assert_eq!(told.account, who.to_vec());
            assert_eq!(a.frame_spaces.last(), Some(&space));
            break;
        }
    }
    let takes_off = Change::Account(bob.state.to_proto(known));
    let entry = b.entry(bob.signer(), takes_off).await;
    b.submit(entry).await.unwrap();
    assert_eq!(lists().await, Some(false));
    let (_, again) = Client::login_giving(&server, &phone, vec![]).await;
    assert_eq!(code(&again.unwrap_err()), ErrorCode::DeviceRevoked);
}

#[tokio::test]
async fn the_community_hears_nothing_of_who_signs_in_for_conversations() {
    let (server, _alice, mut a, bob, b, space) = group_with_bob().await;
    drop(b);
    let (_b, ready) = Client::login(&server, &bob).await;
    assert!(!ready.member);
    let stranger = Person::new();
    let (_s, _) = Client::login(&server, &stranger).await;
    a.events.clear();
    // Bob's presence may come in the conversation; none comes in the
    // community, of Bob or the stranger.
    let quiet = tokio::time::Instant::now() + std::time::Duration::from_secs(1);
    while let Ok(frame) = tokio::time::timeout_at(quiet, a.frame()).await {
        if let Frame::Event(e) = frame
            && let Some(pb::event::Event::Presence(p)) = e.event
        {
            let about = [bob.id().to_vec(), stranger.id().to_vec()];
            assert!(
                a.frame_spaces.last() == Some(&space) || !about.contains(&p.identity),
                "presence of a non-member in the community"
            );
        }
    }
}

#[tokio::test]
async fn the_sweep_waits_for_a_write_under_way_and_later_writes_find_the_space_gone() {
    let (server, alice, mut a, bob, mut b, space) = group_with_bob().await;
    for (client, person) in [(&mut a, &alice), (&mut b, &bob)] {
        let leave = client
            .entry(person.signer(), Change::Leave(pb::Leave {}))
            .await;
        client.submit(leave).await.unwrap();
    }
    let service = server.app.spaces.get(space).await.unwrap().unwrap();
    // A write that passed its access check before the last member left.
    let gate = service.write_gate().await.unwrap();
    let app = server.app.clone();
    let sweep = tokio::spawn(async move { app.spaces.sweep(true).await.unwrap() });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM spaces WHERE id = $1")
        .bind(space as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(kept, 1, "deleted while a write was under way");
    drop(gate);
    sweep.await.unwrap();
    assert!(
        server
            .app
            .spaces
            .get(space)
            .await
            .expect("spaces readable")
            .is_none()
    );
    assert!(service.write_gate().await.is_err());
}

/// All of a group's members may hold Manage Server, to name it: a changed
/// app can't use it to have the server expire the group's messages, by an
/// entry it submits as its own or by one it vouches for.
#[tokio::test]
async fn a_member_who_may_name_a_group_sets_no_retention_for_it() {
    use moose_core::permissions::Permissions;
    let (_server, alice, mut a, bob, mut b, _space) = group_with_bob().await;
    let grant = Change::EditRole(pb::EditRole {
        role: moose_core::community::EVERYONE,
        permissions: Some(Permissions::EVERYONE_DEFAULT.0 | Permissions::MANAGE_SERVER.0),
        ..Default::default()
    });
    let entry = a.approved(&alice, grant).await;
    a.submit(entry).await.unwrap();
    let retention = || {
        Change::SetCommunity(pb::SetCommunity {
            retention_days: Some(1),
            ..Default::default()
        })
    };
    let own = b.entry(bob.signer(), retention()).await;
    assert_eq!(
        code(&b.submit(own).await.unwrap_err()),
        ErrorCode::EntryRefused
    );
    let state = Community::replay(&b.entries().await.unwrap()).unwrap();
    let vouched = b.entry(alice.signer(), retention()).await;
    let relay = pb::Relay {
        attester: bob.id().to_vec(),
        attestation: Some(moose_core::community::sign_vouch(
            bob.signer(),
            &state,
            state.head_sequence + 1,
            entry_hash(&vouched),
            now(),
        )),
    };
    assert_eq!(
        code(&b.relay(vouched, relay).await.unwrap_err()),
        ErrorCode::EntryRefused
    );
    let rename = Change::SetCommunity(pb::SetCommunity {
        name: Some("Hike".into()),
        ..Default::default()
    });
    let entry = b.entry(bob.signer(), rename).await;
    b.submit(entry).await.unwrap();
}

/// A copy of the conversation `space` in the database, which the server hasn't
/// loaded.
async fn copied(pool: &PgPool, space: u64) -> u64 {
    let copy = space ^ 1;
    for sql in [
        "INSERT INTO spaces (id, creator, kind) SELECT $2, creator, kind FROM spaces WHERE id = $1",
        "INSERT INTO governance_log (space, sequence, hash, entry)
         SELECT $2, sequence, hash, entry FROM governance_log WHERE space = $1",
    ] {
        sqlx::query(sql)
            .bind(space as i64)
            .bind(copy as i64)
            .execute(pool)
            .await
            .unwrap();
    }
    copy
}

/// A conversation whose log is being read holds up no other: its log is held
/// back here, as a very long one is by its length.
#[tokio::test]
async fn a_conversation_being_loaded_holds_up_no_other() {
    let (server, .., space) = group_with_bob().await;
    let unloaded = copied(&server.pool, space).await;
    let mut held_back = server.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE governance_log IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held_back)
        .await
        .unwrap();
    let app = server.app.clone();
    let loading = tokio::spawn(async move { app.spaces.get(unloaded).await.is_ok() });
    let within = std::time::Duration::from_secs(10);
    let waits = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
         WHERE datname = current_database() AND wait_event_type = 'Lock'
           AND query LIKE '%FROM governance_log%')";
    tokio::time::timeout(within, async {
        while !sqlx::query_scalar::<_, bool>(waits)
            .fetch_one(&server.pool)
            .await
            .unwrap()
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the conversation starts loading");
    let other = tokio::time::timeout(within, server.app.spaces.get(space)).await;
    assert!(
        other.is_ok(),
        "another conversation waited for the one being loaded"
    );
    held_back.rollback().await.unwrap();
    assert!(loading.await.unwrap());
}

/// A conversation that can't be deleted holds up no other the sweep deletes.
#[tokio::test]
async fn one_conversation_the_sweep_fails_on_holds_up_no_other() {
    let (server, alice, mut a) = founded().await;
    make_home_account(&server, &alice, "alice").await;
    let mut unfounded = Vec::new();
    for _ in 0..5 {
        unfounded.push(a.create_space(pb::SpaceKind::Group).await.unwrap() as i64);
    }
    let last = unfounded.pop().unwrap();
    sqlx::query("UPDATE spaces SET created_at = now() - interval '2 days'")
        .execute(&server.pool)
        .await
        .unwrap();
    // The others are refused: the sweep takes them in no set order.
    sqlx::query("ALTER TABLE spaces ADD COLUMN kept BOOLEAN")
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE spaces SET kept = id = ANY($1)")
        .bind(&unfounded)
        .execute(&server.pool)
        .await
        .unwrap();
    for sql in [
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql
         AS $$ BEGIN RAISE EXCEPTION 'refused'; END $$",
        "CREATE TRIGGER refuse BEFORE DELETE ON spaces
         FOR EACH ROW WHEN (OLD.kept) EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(sql).execute(&server.pool).await.unwrap();
    }
    server.app.spaces.sweep(true).await.unwrap();
    let mut left: Vec<i64> = sqlx::query_scalar("SELECT id FROM spaces")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    left.sort();
    unfounded.sort();
    assert_eq!(left, unfounded, "{last} is deleted");
}

/// Alice's text channel in the conversation she has open, with slow mode of
/// `slowmode_seconds`.
async fn text_channel(a: &mut Client, alice: &Person, slowmode_seconds: u32) -> u64 {
    let create = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "chat".into(),
        slowmode_seconds,
        ..Default::default()
    });
    let entry = a.entry(alice.signer(), create).await;
    a.submit(entry).await.unwrap().sequence
}

/// As [`text_channel`], with its group started; and the group's epoch.
async fn channel_in(a: &mut Client, alice: &Person, slowmode_seconds: u32) -> (u64, u64) {
    let channel = text_channel(a, alice, slowmode_seconds).await;
    (channel, start_group(a, alice, channel).await)
}

async fn sent(client: &mut Client, m: pb::SendMessage) -> Result<pb::MessageAccepted, pb::Error> {
    match client.request(Request::SendMessage(m)).await? {
        Reply::MessageAccepted(accepted) => Ok(accepted),
        other => panic!("unexpected reply {other:?}"),
    }
}

/// The device a message is stored with.
async fn stored_device(server: &TestServer, id: u64) -> Option<Vec<u8>> {
    sqlx::query_scalar("SELECT sender_device FROM messages WHERE id = $1")
        .bind(id as i64)
        .fetch_optional(&server.pool)
        .await
        .unwrap()
}

fn deletion(id: u64, secret: [u8; 32]) -> Vec<pb::Deletion> {
    vec![pb::Deletion {
        id,
        secret: secret.to_vec(),
    }]
}

#[tokio::test]
async fn a_conversation_s_messages_are_kept_and_passed_on_without_their_sender() {
    let (server, alice, mut a, bob, mut b, _) = group_with_bob().await;
    let (channel, epoch) = channel_in(&mut a, &alice, 0).await;
    let of = |n: u8| pb::SendMessage {
        channel,
        epoch,
        envelope: vec![n; 32],
        send_id: vec![n; 16],
        ..Default::default()
    };
    let text = pb::SendMessage {
        delete_tag: moose_core::deletion::tag(&[1; 32]).to_vec(),
        ..of(1)
    };
    let keys = pb::SendMessage {
        control: true,
        ..of(2)
    };
    // As an app from before 0.7 sends one: nothing else shows it to be his.
    let untagged = of(3);
    let his = bob.device.public().to_vec();
    let mut ids = Vec::new();
    for (m, device) in [(&text, vec![]), (&keys, vec![]), (&untagged, his.clone())] {
        let id = sent(&mut b, m.clone()).await.unwrap().id;
        assert_eq!(stored_device(&server, id).await, Some(device.clone()));
        let told = a
            .event_where(|e| match e {
                pb::event::Event::Message(m) if m.id == id => Some(m),
                _ => None,
            })
            .await;
        assert_eq!(told.sender_device, device);
        ids.push((id, device));
    }
    let history = Request::GetHistory(pb::GetHistory {
        channel,
        ..Default::default()
    });
    let Reply::Messages(read) = a.request(history).await.unwrap() else {
        panic!("no history")
    };
    let mut read: Vec<_> = read
        .messages
        .into_iter()
        .map(|m| (m.id, m.sender_device))
        .collect();
    read.sort();
    assert_eq!(read, ids);

    // Each comes again, its answer lost: the one stored answers, also where
    // it was stored with its sender, as before 0.10.
    for (m, (id, _)) in [&text, &keys, &untagged].into_iter().zip(&ids) {
        assert_eq!(sent(&mut b, m.clone()).await.unwrap().id, *id);
    }
    sqlx::query("UPDATE messages SET sender_device = $1, send_id = $2 WHERE id = $3")
        .bind(&his)
        .bind(&text.send_id)
        .bind(ids[0].0 as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    assert_eq!(sent(&mut b, text.clone()).await.unwrap().id, ids[0].0);
    sqlx::query("UPDATE messages SET sender_device = '' WHERE id = $1")
        .bind(ids[0].0 as i64)
        .execute(&server.pool)
        .await
        .unwrap();

    // Bob deletes his own and Alice can't; nor does a deletion say whose.
    for (n, id) in [(1, ids[0].0), (3, ids[2].0)] {
        let hers = pb::SendMessage {
            deletes: deletion(id, [9; 32]),
            ..of(10 + n)
        };
        let refused = sent(&mut a, hers).await.unwrap_err();
        assert_eq!(code(&refused), ErrorCode::NotPermitted);
        let own = pb::SendMessage {
            deletes: deletion(id, [n; 32]),
            ..of(20 + n)
        };
        let accepted = sent(&mut b, own.clone()).await.unwrap();
        assert_eq!(accepted.deleted, [id]);
        assert_eq!(stored_device(&server, id).await, None);
        assert_eq!(stored_device(&server, accepted.id).await, Some(vec![]));
        assert_eq!(sent(&mut b, own).await.unwrap(), accepted);
    }
    // The text, sent once more, is told of as deleted, not stored again.
    assert_eq!(sent(&mut b, text).await.unwrap().deleted, [ids[0].0]);
}

#[tokio::test]
async fn slow_mode_holds_a_conversation_s_member_back() {
    let (server, alice, mut a, _, mut b, _) = group_with_bob().await;
    let (channel, epoch) = channel_in(&mut a, &alice, 3600).await;
    let text = |n: u8| pb::SendMessage {
        channel,
        epoch,
        envelope: vec![n; 32],
        send_id: vec![n; 16],
        delete_tag: moose_core::deletion::tag(&[n; 32]).to_vec(),
        ..Default::default()
    };
    let first = sent(&mut b, text(1)).await.unwrap();
    assert_eq!(stored_device(&server, first.id).await, Some(vec![]));
    let refused = sent(&mut b, text(2)).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::RateLimited);
}

#[tokio::test]
async fn a_conversation_s_files_are_kept_without_who_uploaded_them() {
    let (server, alice, mut a, bob, mut b, _) = group_with_bob().await;
    let (channel, epoch) = channel_in(&mut a, &alice, 0).await;
    let create = pb::CreateUpload {
        channel,
        size: 4,
        read_hash: vec![1; 32],
        ..Default::default()
    };
    let Reply::UploadReady(ready) = b.request(Request::CreateUpload(create)).await.unwrap() else {
        panic!("no upload")
    };
    let name: String = ready.blob.iter().map(|b| format!("{b:02x}")).collect();
    let put = reqwest::Client::new()
        .put(format!("http://{}/v1/media/{name}", server.addr))
        .bearer_auth(&ready.token)
        .body(vec![1u8; 4])
        .send()
        .await
        .unwrap();
    assert_eq!(put.status(), 204);
    let uploader = async || -> Vec<u8> {
        sqlx::query_scalar("SELECT uploader FROM blobs")
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    let with_file = pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1; 32],
        send_id: vec![1; 16],
        delete_tag: moose_core::deletion::tag(&[1; 32]).to_vec(),
        attachments: vec![ready.blob.clone()],
        ..Default::default()
    };
    // Until it is sent only Bob can send it, and nothing says it is his.
    let unsent = uploader().await;
    assert_eq!(unsent.len(), 40);
    assert!(!unsent.windows(32).any(|w| w == bob.id().as_bytes()));
    let hers = pb::SendMessage {
        send_id: vec![2; 16],
        ..with_file.clone()
    };
    let refused = sent(&mut a, hers).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotFound);
    sent(&mut b, with_file).await.unwrap();
    assert_eq!(uploader().await, Vec::<u8>::new());
}

/// What an upload stores names nobody, and still takes no file for an
/// account suspended meanwhile.
#[tokio::test]
async fn an_upload_to_a_conversation_ends_with_its_account_s_suspension() {
    use moose_server::operator;
    let (server, alice, mut a, bob, mut b, _) = group_with_bob().await;
    make_home_account(&server, &bob, "bob").await;
    let (channel, _) = channel_in(&mut a, &alice, 0).await;
    let create = pb::CreateUpload {
        channel,
        size: 4,
        read_hash: vec![1; 32],
        ..Default::default()
    };
    let Reply::UploadReady(ready) = b.request(Request::CreateUpload(create)).await.unwrap() else {
        panic!("no upload")
    };
    let name: String = ready.blob.iter().map(|b| format!("{b:02x}")).collect();
    let put = async || {
        let sent = reqwest::Client::new()
            .put(format!("http://{}/v1/media/{name}", server.addr))
            .bearer_auth(&ready.token)
            .body(vec![1u8; 4])
            .send();
        sent.await.unwrap().status()
    };
    operator::suspend(&server.pool, "bob").await.unwrap();
    assert_eq!(put().await, 403);
    operator::resume(&server.pool, "bob").await.unwrap();
    assert_eq!(put().await, 204);
}

// -- Who opens the files ----------------------------------------------------

/// How many rows the server has of who asked for tokens, what was read and
/// which limits were used.
async fn noted(server: &TestServer) -> i64 {
    sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM read_passes) + (SELECT count(*) FROM spent_tokens)
              + (SELECT count(*) FROM free_tokens) + (SELECT count(*) FROM allowances)",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap()
}

/// Every member shows the same pass, and it opens that conversation's files
/// and no others. The server keeps nothing of it.
#[tokio::test]
async fn the_members_of_a_group_open_its_files_with_one_pass() {
    let (server, alice, mut a, _, mut b, space) = group_with_bob().await;
    let file = file_in(&server, space, b"a picture").await;
    let before = noted(&server).await;
    let pass = pass_of(&mut a, None).await.unwrap();
    assert_eq!(pass_of(&mut b, None).await.unwrap(), pass);
    assert_eq!(
        read(&server, &file, Some(&pass), 0).await,
        (200, b"a picture".to_vec())
    );
    // A download goes on where it stopped.
    assert_eq!(
        read(&server, &file, Some(&pass), 2).await,
        (206, b"picture".to_vec())
    );
    assert_eq!(noted(&server).await, before);

    for other in [None, Some("AAAA")] {
        assert_eq!(read(&server, &file, other, 0).await.0, 401);
    }
    // One with an input of its own could be known again.
    let marked = pass_of(&mut b, Some([7; 32])).await.unwrap();
    assert_eq!(read(&server, &file, Some(&marked), 0).await.0, 401);

    // Nor do a group and the community, or another group, share any.
    let communitys = file_in(&server, 0, b"a poster").await;
    assert_eq!(read(&server, &communitys, Some(&pass), 0).await.0, 401);
    let second = a.create_space(pb::SpaceKind::Group).await.unwrap();
    a.open_space(second).await.unwrap();
    a.submit(found_conversation(&alice, pb::SpaceKind::Group))
        .await
        .unwrap();
    let seconds = pass_of(&mut a, None).await.unwrap();
    assert_eq!(read(&server, &file, Some(&seconds), 0).await.0, 401);
    a.space = 0;
    let create = Change::CreateChannel(pb::CreateChannel {
        name: "general".into(),
        ..Default::default()
    });
    let entry = a.entry(alice.signer(), create).await;
    let channel = a.submit(entry).await.unwrap().sequence;
    let own = own_pass(&mut a, channel).await.unwrap();
    assert_eq!(read(&server, &file, Some(&own), 0).await.0, 401);
    assert_eq!(read(&server, &communitys, Some(&own), 0).await.0, 200);
}

/// A conversation gives that one pass and no other tokens.
#[tokio::test]
async fn a_conversation_gives_no_tokens_but_its_pass() {
    let (_server, _, mut a, _, _b, _) = group_with_bob().await;
    let batch = |class, channel, count| pb::TokenBatch {
        class,
        channel,
        blinded: moose_core::tokens::Blinded::new(count).blinded,
    };
    for batches in [
        vec![],
        vec![batch(1, 1, 1)],
        vec![batch(4, 0, 1)],
        vec![batch(5, 0, 1)],
        vec![batch(7, 0, 2)],
        vec![batch(7, 1, 1)],
        vec![batch(7, 0, 1), batch(7, 0, 1)],
    ] {
        let ask = Request::GetSendTokens(pb::GetSendTokens {
            batches,
            places: vec![],
        });
        let refused = a.request(ask).await.unwrap_err();
        assert_eq!(code(&refused), ErrorCode::Malformed);
    }
}

/// Who was removed from a group keeps the secret of each file they read, and
/// the pass they had. Neither opens one, and they get no other pass.
#[tokio::test]
async fn somebody_removed_from_a_group_opens_none_of_its_files() {
    let (server, alice, mut a, bob, mut b, space) = group_with_bob().await;
    let file = file_in(&server, space, b"a picture").await;
    let kept = pass_of(&mut b, None).await.unwrap();
    assert_eq!(read(&server, &file, Some(&kept), 0).await.0, 200);
    let kick = Change::Kick(pb::Kick {
        member: bob.id().to_vec(),
        ..Default::default()
    });
    let entry = a.entry(alice.signer(), kick).await;
    a.submit(entry).await.unwrap();
    assert_eq!(read(&server, &file, Some(&kept), 0).await.0, 401);
    assert_eq!(read(&server, &file, None, 0).await.0, 401);
    let refused = pass_of(&mut b, None).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotAMember);
    let next = pass_of(&mut a, None).await.unwrap();
    assert_eq!(read(&server, &file, Some(&next), 0).await.0, 200);
}

/// The same in a conversation of two for somebody whose account was suspended,
/// or deleted. The other is told that the pass ended, and gets the next.
#[tokio::test]
async fn somebody_shut_out_opens_no_files_of_a_conversation_of_two() {
    use moose_server::operator;
    for deleted in [false, true] {
        let (server, alice, mut a) = founded().await;
        make_home_account(&server, &alice, "alice").await;
        let space = a.create_space(pb::SpaceKind::Direct).await.unwrap();
        a.open_space(space).await.unwrap();
        a.submit(found_conversation(&alice, pb::SpaceKind::Direct))
            .await
            .unwrap();
        let bob = Person::new();
        make_home_account(&server, &bob, "bob").await;
        let entry = a.entry(alice.signer(), invite_for(b"for-bob", &bob)).await;
        a.submit(entry).await.unwrap();
        let mut b = Client::login(&server, &bob).await.0;
        b.open_space(space).await.unwrap();
        let entry = b.entry(bob.signer(), join(&bob, b"for-bob")).await;
        b.submit(entry).await.unwrap();

        let file = file_in(&server, space, b"a picture").await;
        let kept = pass_of(&mut b, None).await.unwrap();
        assert_eq!(read(&server, &file, Some(&kept), 0).await.0, 200);
        if deleted {
            let here = server.app.config.domain.clone();
            operator::delete(&server.pool, &here, "bob", false)
                .await
                .unwrap();
        } else {
            operator::suspend(&server.pool, "bob").await.unwrap();
        }
        assert_eq!(read(&server, &file, Some(&kept), 0).await.0, 401);
        assert!(b.closes().await, "his connection");
        // She is told of it for the community and for the conversation.
        let mut told = Vec::new();
        for _ in 0..2 {
            let number = a.event_where(|e| match e {
                pb::event::Event::TokensEnded(t) => Some(t.number),
                _ => None,
            });
            let within = std::time::Duration::from_secs(10);
            let number = tokio::time::timeout(within, number).await.expect("told");
            told.push((*a.frame_spaces.last().unwrap(), number));
        }
        let number = told[0].1;
        assert_eq!(told, [(0, number), (space, number)]);
        let next = pass_of(&mut a, None).await.unwrap();
        assert_eq!(read(&server, &file, Some(&next), 0).await.0, 200);
        let ready = a.open_space(space).await.unwrap();
        assert_eq!(ready.tokens_ended, number);
    }
}

type OldRow = (i64, i64, Vec<u8>, Option<Vec<u8>>);

/// What an earlier version stored, also one run for a while after this one:
/// cleared at the next start. Texts without a tag keep their sender, and so do
/// the community's.
#[tokio::test]
async fn senders_stored_before_are_forgotten_at_the_next_start() {
    let (mut server, alice, mut a, bob, _, space) = group_with_bob().await;
    let chat = text_channel(&mut a, &alice, 0).await;
    let slow = text_channel(&mut a, &alice, 3600).await;
    let db = server.pool.clone();
    let tag = moose_core::deletion::tag(&[1; 32]).to_vec();
    let his = bob.device.public().to_vec();
    let hers = alice.device.public().to_vec();
    // Id, space, channel, device, control, send id, tag, what it deletes.
    let rows = [
        (1i64, space, chat, &his, false, Some(1u8), true, false),
        // Another device's, with the same send id and tag.
        (2, space, chat, &hers, false, Some(1), true, false),
        (3, space, chat, &his, true, Some(3), false, false),
        (4, space, chat, &his, false, Some(4), false, true),
        (5, space, chat, &his, true, None, false, false),
        (6, space, chat, &his, false, Some(6), false, false),
        (7, space, slow, &his, false, Some(7), true, false),
        (8, 0, chat, &his, false, Some(8), true, false),
        // What carries keys in the community, two of them with one send id.
        (9, 0, chat, &his, true, Some(9), false, false),
        (10, 0, chat, &hers, true, Some(9), false, false),
        (11, 0, slow, &his, true, None, false, false),
    ];
    let start = async |round: u8| {
        let server = TestServer::start_on(db.clone()).await;
        let stored: Vec<OldRow> =
            sqlx::query_as("SELECT id, space, sender_device, send_id FROM messages ORDER BY id")
                .fetch_all(&db)
                .await
                .unwrap();
        let sealed = |id: u8, tag: &[u8]| {
            let all = [b"moose.v1 sealed-send-id", &[id; 16][..], tag].concat();
            Some(<sha2::Sha256 as sha2::Digest>::digest(all)[..16].to_vec())
        };
        let control = |id: u8, device: &[u8]| {
            let all = [b"moose.v1 control-send-id", &[id; 16][..], device].concat();
            Some(<sha2::Sha256 as sha2::Digest>::digest(all)[..16].to_vec())
        };
        let s = space as i64;
        let none = Vec::new;
        assert_eq!(
            stored,
            [
                (1, s, none(), sealed(1, &tag)),
                (2, s, none(), None),
                (3, s, none(), sealed(3, &[])),
                (4, s, none(), sealed(4, &[])),
                (5, s, none(), None),
                (6, s, his.clone(), Some(vec![6; 16])),
                (7, s, none(), sealed(7, &tag)),
                (8, 0, his.clone(), Some(vec![8; 16])),
                (9, 0, none(), control(9, &his)),
                (10, 0, none(), control(9, &hers)),
                (11, 0, none(), None),
            ],
            "round {round}"
        );
        let files: Vec<Vec<u8>> = sqlx::query_scalar("SELECT uploader FROM blobs ORDER BY id")
            .fetch_all(&db)
            .await
            .unwrap();
        // Sent in the conversation, waiting there, sent in the community.
        assert_eq!(files, [vec![], vec![9], vec![9]], "round {round}");
        let due: bool = sqlx::query_scalar("SELECT vacuum_due FROM senders_forgotten")
            .fetch_one(&db)
            .await
            .unwrap();
        assert!(!due, "round {round}");
        server
    };
    stop(&mut server);
    for (id, space, channel, device, control, send_id, tagged, deletes) in rows {
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control,
                                   send_id, delete_tag, deletes)
             VALUES ($1, $2, $3, $4, 1, '\\x01', extract(epoch FROM now())::bigint, $5, $6, $7, $8)",
        )
        .bind(id)
        .bind(space as i64)
        .bind(channel as i64)
        .bind(device)
        .bind(control)
        .bind(send_id.map(|n| vec![n; 16]))
        .bind(tagged.then_some(&tag))
        .bind(deletes.then_some(vec![1u8]))
        .execute(&db)
        .await
        .unwrap();
    }
    for (id, space, message) in [(1u8, space, Some(1i64)), (2, space, None), (3, 0, Some(8))] {
        sqlx::query(
            "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                                read_hash, complete, created_at, attached_at, message)
             VALUES ($1, $2, $3, '\\x09', 4, $1, 1, decode(repeat('00', 32), 'hex'), true,
                     extract(epoch FROM now())::bigint, $4, $5)",
        )
        .bind(vec![id; 16])
        .bind(space as i64)
        .bind(chat as i64)
        .bind(message.map(|_| 1i64))
        .bind(message)
        .execute(&db)
        .await
        .unwrap();
    }
    let mut server = start(1).await;
    stop(&mut server);
    // 0.9.2, run again for a while, names them again.
    for id in [3u8, 9] {
        sqlx::query("UPDATE messages SET sender_device = $1, send_id = $2 WHERE id = $3")
            .bind(&his)
            .bind(vec![id; 16])
            .bind(i64::from(id))
            .execute(&db)
            .await
            .unwrap();
    }
    start(2).await;
}

/// Stores `rows` messages of a device in `space` with ids from `first`, as
/// 0.9.2 does.
async fn named_messages(db: &sqlx::PgPool, space: u64, first: i64, rows: i64) {
    sqlx::query(
        "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
         SELECT n, $1, 5, '\\x07', 1, '\\x01', 1700000000, true
         FROM generate_series($2::bigint, $2 + $3 - 1) n",
    )
    .bind(space as i64)
    .bind(first)
    .bind(rows)
    .execute(db)
    .await
    .unwrap();
}

async fn still_named(db: &sqlx::PgPool, space: u64) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM messages WHERE space = $1 AND sender_device <> ''")
        .bind(space as i64)
        .fetch_one(db)
        .await
        .unwrap()
}

/// A large conversation is cleared in batches by id. A message in use is
/// passed over and found by the next run, and so is what a stopped one left.
#[tokio::test]
async fn a_large_conversation_s_senders_are_forgotten_in_batches_with_none_left() {
    let (server, .., space) = group_with_bob().await;
    let db = &server.pool;
    named_messages(db, space, 1, 12_000).await;
    let mut used = db.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM messages WHERE id = 7 FOR UPDATE")
        .execute(&mut *used)
        .await
        .unwrap();
    assert!(!moose_server::senders::forget(db).await.unwrap());
    assert_eq!(still_named(db, space).await, 1);
    used.commit().await.unwrap();
    // PostgreSQL is told what the table holds meanwhile, not only after.
    let started = std::time::Instant::now();
    while sqlx::query_scalar::<_, i64>(
        "SELECT analyze_count FROM pg_stat_user_tables WHERE relname = 'messages'",
    )
    .fetch_one(db)
    .await
    .unwrap()
        < 3
    {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "not analyzed"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    sqlx::query("UPDATE messages SET sender_device = '\\x07' WHERE id IN (3, 6000, 11999)")
        .execute(db)
        .await
        .unwrap();
    assert!(moose_server::senders::forget(db).await.unwrap());
    assert_eq!(still_named(db, space).await, 0);
}

/// Also of a conversation that can't be read.
#[tokio::test]
async fn an_unreadable_conversation_s_senders_are_forgotten_too() {
    let (mut server, _, mut a, .., space) = group_with_bob().await;
    a.space = 0;
    let broken = a.create_space(pb::SpaceKind::Group).await.unwrap();
    let db = server.pool.clone();
    stop(&mut server);
    named_messages(&db, space, 1, 3).await;
    named_messages(&db, broken, 11, 3).await;
    sqlx::query(
        "INSERT INTO governance_log (space, sequence, entry, hash) VALUES ($1, 0, '\\x00', decode(repeat('00', 32), 'hex'))",
    )
    .bind(broken as i64)
    .execute(&db)
    .await
    .unwrap();
    let server = TestServer::start_on(db.clone()).await;
    assert_eq!(still_named(&db, space).await, 0);
    assert_eq!(still_named(&db, broken).await, 0);
    let due: bool = sqlx::query_scalar("SELECT vacuum_due FROM senders_forgotten")
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(!due, "what was cleared is still in the table's files");
    drop(server);
}

/// Every table that holds something of a conversation, by the column naming
/// which one.
const STORED: [(&str, &str); 18] = [
    ("messages", "space"),
    ("slow_turns", "space"),
    ("deleted_sends", "space"),
    ("groups", "space"),
    ("group_segments", "space"),
    ("commit_leases", "space"),
    ("commit_pace", "space"),
    ("commit_senders", "space"),
    ("key_packages", "space"),
    ("attestations", "space"),
    ("lost_entries", "space"),
    ("log_names", "space"),
    ("member_presence", "space"),
    ("member_statuses", "space"),
    ("call_rooms", "space"),
    ("ban_prefixes", "space"),
    ("governance_log", "space"),
    ("spaces", "id"),
];

/// A row for `space` in each of [`STORED`] that founding it didn't fill
/// anyway.
async fn fill(pool: &PgPool, space: u64) {
    for insert in [
        "INSERT INTO slow_turns (mark, space, channel, wrote_at, ends_at)
             VALUES (decode(lpad(to_hex($1::bigint), 64, '0'), 'hex'), $1, 999, 0, 0)",
        "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time)
             VALUES ($1, 999, decode(repeat('07', 32), 'hex'), 0, '\\x01', 0)",
        "INSERT INTO deleted_sends (space, mark, message, server_time)
             VALUES ($1, decode(repeat('07', 32), 'hex'), 1, 0)",
        "INSERT INTO groups (space, channel, epoch, head_sequence) VALUES ($1, 999, 0, 0)",
        "INSERT INTO group_segments (space, channel, channel_start, group_name, group_start)
             VALUES ($1, 999, 0, 999, 0)",
        "INSERT INTO commit_leases (space, group_name, head_sequence, device_key, expires_at)
             VALUES ($1, 999, 0, decode(repeat('07', 32), 'hex'), 0)",
        "INSERT INTO commit_pace
             (space, group_name, identity, full_at, following_full_at, counted_at)
             VALUES ($1, 999, decode(repeat('07', 32), 'hex'), now(), now(), now())",
        "INSERT INTO commit_senders (space, group_name, epoch, identity)
             VALUES ($1, 999, 0, decode(repeat('07', 32), 'hex'))",
        "INSERT INTO key_packages (space, device_key, package)
             VALUES ($1, decode(repeat('07', 32), 'hex'), '\\x01')",
        "INSERT INTO attestations (space, signer, head_sequence, created_at, attestation)
             VALUES ($1, decode(repeat('07', 32), 'hex'), 0, 0, '\\x01')",
        "INSERT INTO lost_entries (space, hash, sequence, entry, giver)
             VALUES ($1, decode(repeat('07', 32), 'hex'), 1, '\\x01', '\\x01')",
        "INSERT INTO log_names (space, hash, place, sealed)
             VALUES ($1, decode(repeat('07', 32), 'hex'), 999, '\\x01')",
        "INSERT INTO member_presence (space, identity_key)
             VALUES ($1, decode(repeat('07', 32), 'hex'))",
        "INSERT INTO member_statuses (space, member, joined)
             VALUES ($1, decode(repeat('07', 32), 'hex'), 0)",
        "INSERT INTO call_rooms (room, space, channel, participants)
             VALUES ('room-' || $1::text, $1, 999, '[]')",
        "INSERT INTO ban_prefixes (space, prefix, ban_sequence, expires_at)
             SELECT $1, '192.0.2.0/24', min(sequence), now() + interval '1 day'
             FROM governance_log WHERE space = $1",
    ] {
        sqlx::query(insert)
            .bind(space as i64)
            .execute(pool)
            .await
            .unwrap();
    }
}

/// How many rows each of [`STORED`] holds for `space`.
async fn stored(pool: &PgPool, space: u64) -> Vec<(&'static str, i64)> {
    let mut held = Vec::new();
    for (table, column) in STORED {
        let count = format!("SELECT count(*) FROM {table} WHERE {column} = $1");
        let rows = sqlx::query_scalar(sqlx::AssertSqlSafe(count))
            .bind(space as i64)
            .fetch_one(pool)
            .await
            .unwrap();
        held.push((table, rows));
    }
    held
}

/// The tables of [`STORED`] that hold rows among `held`.
fn holding(held: &[(&'static str, i64)]) -> Vec<&'static str> {
    held.iter()
        .filter(|(_, rows)| *rows > 0)
        .map(|(table, _)| *table)
        .collect()
}

/// Two conversations with a row in every table: one Alice and Bob both left,
/// to delete, and one of Alice's to keep.
async fn two_filled() -> (TestServer, u64, u64) {
    let (server, alice, mut a, bob, mut b, gone) = group_with_bob().await;
    let leave = a.entry(alice.signer(), Change::Leave(pb::Leave {})).await;
    a.submit(leave).await.unwrap();
    let leave = b.entry(bob.signer(), Change::Leave(pb::Leave {})).await;
    b.submit(leave).await.unwrap();
    let kept = a.create_space(pb::SpaceKind::Group).await.unwrap();
    a.open_space(kept).await.unwrap();
    a.submit(found_conversation(&alice, pb::SpaceKind::Group))
        .await
        .unwrap();
    for space in [gone, kept] {
        fill(&server.pool, space).await;
        let all = STORED.map(|(table, _)| table);
        assert_eq!(holding(&stored(&server.pool, space).await), all);
    }
    (server, gone, kept)
}

#[tokio::test]
async fn deleting_an_unused_conversation_empties_every_table_of_it_alone() {
    let (server, gone, kept) = two_filled().await;
    let before = stored(&server.pool, kept).await;
    let service = server.app.spaces.get(gone).await.unwrap().unwrap();
    assert!(service.delete_if_unused(false).await.unwrap());
    assert!(holding(&stored(&server.pool, gone).await).is_empty());
    assert_eq!(stored(&server.pool, kept).await, before);
}
