//! How fast members may grow a log that is never pruned: by person, by
//! everyone who manages nothing together, and by the length of each field;
//! against a real server on a real PostgreSQL
//! (MOOSE_TEST_DATABASE_URL). Most entries go to the log's service
//! itself, past the 20 requests a second of a connection, by a clock the
//! test holds.

mod common;

use common::*;
use moose_core::names::{self, Field};
use moose_core::permissions::Permissions;
use moose_server::community::Failure;

/// Writes to a server's log as its members' devices would, in order, at
/// `now` by both clocks.
struct Writer<'a> {
    server: &'a TestServer,
    now: u64,
}

impl Writer<'_> {
    async fn signed(&self, by: &Person, made: u64, change: Change) -> Signed {
        let head = self.server.app.community.head().await.unwrap();
        let previous = head.hash.try_into().unwrap();
        let root = head.root_hash.try_into().unwrap();
        sign_by(by, &root, head.sequence + 1, Some(previous), made, change)
    }

    async fn submit(
        &self,
        person: &Person,
        device: &SigningKey,
        entry: &Signed,
        relay: Option<&pb::Relay>,
        names: &[Vec<u8>],
    ) -> Result<u64, ErrorCode> {
        let (id, device) = (person.id(), device.public());
        let log = &self.server.app.community;
        log.submit(&id, &device, entry, names, "", relay, None, None, self.now)
            .await
            .map(|a| a.sequence)
            .map_err(|e| match e {
                Failure::Refused(e) => e.code,
                Failure::Server(e) => panic!("{e}"),
            })
    }

    async fn write(&self, by: &Person, change: Change) -> Result<u64, ErrorCode> {
        self.write_named(by, change, &[]).await
    }

    /// The same, with the sealed names it holds the hashes of.
    async fn write_named(
        &self,
        by: &Person,
        change: Change,
        names: &[Vec<u8>],
    ) -> Result<u64, ErrorCode> {
        let entry = self.signed(by, self.now, change).await;
        self.submit(by, &by.device, &entry, None, names).await
    }

    /// Someone new, joined by an invite `owner` made them.
    async fn joined(&self, owner: &Person) -> Person {
        let person = Person::new();
        let code = person.id().to_vec();
        self.write(owner, invite(&code)).await.unwrap();
        self.write(&person, join(&person, &code)).await.unwrap();
        person
    }
}

/// The longest nickname there is, sealed.
fn nickname(of: &Person) -> Change {
    Change::SetNickname(pb::SetNickname {
        member: of.id().to_vec(),
        nickname: names::PLACEHOLDER.into(),
        sealed_nickname: names::seal(&[7; 32], Field::Nickname, "🦊".repeat(32).as_bytes()),
    })
}

/// A nickname change as the fault was found with: 16 KB.
fn overlong(of: &Person) -> Change {
    let Change::SetNickname(nickname) = nickname(of) else {
        unreachable!()
    };
    Change::SetNickname(pb::SetNickname {
        sealed_nickname: vec![7; 16_000],
        ..nickname
    })
}

/// Makes `person`'s account long: 7,500 bytes, with a dozen devices.
fn lengthen(person: &mut Person) {
    while person.state.devices().len() < 12 {
        person.add_device();
    }
    while person.account().encoded_len() < 7_500 {
        person.approved_step();
    }
}

/// The steps of `person`'s account from `after` on.
fn steps_after(person: &Person, after: &Person) -> Change {
    Change::Account(person.state.to_proto(after.state.steps().len()))
}

/// Writes what `change` does to `person`'s account: all of its steps, where
/// `whole`, or the new ones. Where that is refused, they are as they were.
async fn goes_on(
    writer: &Writer<'_>,
    person: &mut Person,
    whole: bool,
    change: impl FnOnce(&mut Person),
) -> Result<u64, ErrorCode> {
    let before = person.clone();
    change(person);
    let steps = match whole {
        true => person.steps(),
        false => steps_after(person, &before),
    };
    let done = writer.write(person, steps).await;
    if done.is_err() {
        *person = before;
    }
    done
}

/// Comes back on a new device by the recovery key.
fn comes_back(person: &mut Person) {
    person.come_back();
}

/// The entries of the community's log and their bytes.
async fn size(server: &TestServer) -> (i64, i64) {
    let size = "SELECT count(*), sum(length(entry))::bigint FROM governance_log WHERE space = 0";
    sqlx::query_as(size).fetch_one(&server.pool).await.unwrap()
}

/// Stores `entries` from `sequence` on, as they are: as a release before
/// these limits did.
async fn store(server: &TestServer, sequence: u64, entries: &[Signed]) {
    let mut tx = server.pool.begin().await.unwrap();
    for (n, entry) in entries.iter().enumerate() {
        sqlx::query(
            "INSERT INTO governance_log (space, sequence, hash, entry) VALUES (0, $1, $2, $3)",
        )
        .bind((sequence + n as u64) as i64)
        .bind(entry_hash(entry).as_slice())
        .bind(entry.encode_to_vec())
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn a_field_longer_than_it_seals_is_refused_when_new_and_read_when_old() {
    let (server, owner, _client) = founded().await;
    let bob = Writer {
        server: &server,
        now: now(),
    }
    .joined(&owner)
    .await;
    let (mut at_bob, _) = Client::login(&server, &bob).await;
    let entry = at_bob.entry(bob.signer(), overlong(&bob)).await;
    let refused = at_bob.submit(entry.clone()).await;
    let refused = refused.expect_err("16 KB for a nickname was taken");
    assert_eq!(code(&refused), ErrorCode::EntryRefused);
    let longest = at_bob.entry(bob.signer(), nickname(&bob)).await;
    at_bob.submit(longest).await.unwrap();

    // One taken before there was a limit still opens, here and for members.
    let root = entry_hash(&at_bob.entries().await.unwrap()[0]);
    let old = at_bob.entry(bob.signer(), overlong(&bob)).await;
    let sequence = at_bob.head().await.sequence + 1;
    store(&server, sequence, std::slice::from_ref(&old)).await;
    let server = server.restart().await;
    let (mut at_owner, _) = Client::login(&server, &owner).await;
    assert_eq!(at_owner.entries().await.unwrap().last(), Some(&old));

    // And a server restored from a backup without it takes it back.
    sqlx::query("DELETE FROM governance_log WHERE space = 0 AND sequence = $1")
        .bind(sequence as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    let server = server.restart().await;
    let (mut at_owner, _) = Client::login(&server, &owner).await;
    let relay = vouch(&owner, &root, sequence, &old);
    at_owner.relay(old, relay).await.unwrap();
}

/// What one person may write is theirs, not a connection's or a device's,
/// and neither vouching for old entries nor a restart adds to it.
#[tokio::test]
async fn one_person_grows_the_log_only_so_fast_however_they_write() {
    let log = Log::of_all_threads();
    let (server, owner, _client) = founded().await;
    let began = now();
    let writer = Writer {
        server: &server,
        now: began,
    };
    let mut bob = writer.joined(&owner).await;
    let mallory = writer.joined(&owner).await;
    let mut devices = [bob.device.to_seed(), bob.add_device().to_seed()];
    writer.write(&bob, bob.steps()).await.unwrap();
    let before = size(&server).await;
    for _ in 0..300 {
        devices.reverse();
        let device = SigningKey::from_seed(&devices[0]);
        let there = bob.on(&device);
        let entry = writer.signed(&there, began, nickname(&bob)).await;
        if let Err(code) = writer.submit(&bob, &device, &entry, None, &[]).await {
            // The app offers it again, as it fits before it is too old.
            assert_eq!(code, ErrorCode::RateLimited);
        }
    }
    let wrote = size(&server).await.0 - before.0;
    assert!((100..=200).contains(&wrote), "{wrote} of 300 changes taken");
    // Named as the app names them, for the owner to find, and no further.
    let hex: String = bob
        .id()
        .to_vec()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let line = log.line(&format!("member=\"{}\"", &hex[..8])).await;
    assert!(line.contains("as one person may for now"), "{line}");
    assert!(!log.text().contains(&hex[..9]), "{line}");

    // Too old to be taken but by a member's vouch: his own adds nothing,
    // and another's costs them what it would have cost him.
    let later = Writer {
        server: &server,
        now: began + 301,
    };
    let head = server.app.community.head().await.unwrap();
    for (attester, most) in [(&bob, 2), (&mallory, 202)] {
        let mut taken = 0;
        for _ in 300..600 {
            let entry = later.signed(&bob, began, nickname(&bob)).await;
            let sequence = server.app.community.head().await.unwrap().sequence + 1;
            let relay = vouch(attester, &head.root_hash, sequence, &entry);
            let device = &attester.device;
            let done = later
                .submit(attester, device, &entry, Some(&relay), &[])
                .await;
            taken += usize::from(done.is_ok());
        }
        assert!(taken <= most, "{taken} relayed entries taken, not {most}");
    }

    let server = server.restart().await;
    let writer = Writer {
        server: &server,
        now: began,
    };
    let refused = writer.write(&bob, nickname(&bob)).await;
    assert_eq!(
        refused,
        Err(ErrorCode::RateLimited),
        "a restart refilled it"
    );
    // Half a day on, all of it is back.
    let writer = Writer {
        server: &server,
        now: began + 12 * 3600 + 301,
    };
    for _ in 1000..1100 {
        writer.write(&bob, nickname(&bob)).await.unwrap();
    }
}

/// Bytes count beside entries, for what an entry may hold much of, and
/// renewals have little room of their own.
#[tokio::test]
async fn one_person_grows_the_log_only_so_far_by_long_steps_and_renewals() {
    let (server, owner, _client) = founded().await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let mut bob = writer.joined(&owner).await;
    lengthen(&mut bob);
    let before = size(&server).await;
    for _ in 0..60 {
        let _ = goes_on(&writer, &mut bob, true, |person| {
            person.approved_step();
        })
        .await;
    }
    let wrote = size(&server).await.1 - before.1;
    assert!(
        (100_000..=140_000).contains(&wrote),
        "{wrote} bytes of steps taken"
    );

    // That doesn't keep them from renewing their account, but no one renews
    // it over and over.
    let mut renewals = 0;
    while goes_on(&writer, &mut bob, false, comes_back).await.is_ok() {
        renewals += 1;
        assert!(renewals < 60, "no end of renewals");
    }
    assert!((1..=20).contains(&renewals), "{renewals} renewals");
}

/// New identities cost nothing to make, so what everyone who manages
/// nothing writes together is limited too; that keeps no manager from
/// ending it, and no one from leaving.
#[tokio::test]
async fn many_accounts_together_grow_the_log_only_so_fast() {
    let (server, owner, _client) = founded().await;
    let began = now();
    let policy = |policy: pb::JoinPolicy| {
        Change::SetCommunity(pb::SetCommunity {
            join_policy: Some(policy.into()),
            ..Default::default()
        })
    };
    let writer = Writer {
        server: &server,
        now: began,
    };
    let open = policy(pb::JoinPolicy::Open);
    writer.write(&owner, open).await.unwrap();
    let mut head = server.app.community.head().await.unwrap();
    let first = head.sequence + 1;
    let (mut entries, mut last) = (Vec::new(), Person::new());
    for _ in 0..1_150 {
        last = Person::new();
        lengthen(&mut last);
        let change = Change::Join(pb::Join {
            steps: last.state.signed(),
            sealed_name: sealed_name(),
            ..Default::default()
        });
        let previous = head.hash.try_into().unwrap();
        let at = head.sequence + 1;
        let entry = sign_entry(last.signer(), at, Some(previous), began, change);
        (head.sequence, head.hash) = (at, entry_hash(&entry).to_vec());
        entries.push(entry);
    }
    store(&server, first, &entries).await;
    let server = server.restart().await;
    let writer = Writer {
        server: &server,
        now: began,
    };
    let newcomer = Person::new();
    let refused = writer.write(&newcomer, join(&newcomer, b"")).await;
    assert_eq!(refused, Err(ErrorCode::RateLimited));
    let close = policy(pb::JoinPolicy::InviteOnly);
    writer.write(&owner, close).await.unwrap();
    let leave = Change::Leave(pb::Leave {});
    writer.write(&last, leave).await.unwrap();
}

/// The most an admin and a moderator write in one sitting: the largest
/// community there is set up, and a channel cleared.
#[tokio::test]
async fn setting_up_and_moderating_a_large_community_meets_no_limit() {
    let (server, owner, _client) = founded().await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let admin = writer.joined(&owner).await;
    let role = Change::CreateRole(pb::CreateRole {
        name: "admin".into(),
        permissions: Permissions::ADMINISTRATOR.0,
        ..Default::default()
    });
    let role = writer.write(&owner, role).await.unwrap();
    let give = Change::SetMemberRoles(pb::SetMemberRoles {
        member: admin.id().to_vec(),
        roles: vec![role],
    });
    writer.write(&owner, give).await.unwrap();
    let allow = |channel, subject, allow: Permissions| {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(channel)),
            subject: Some(subject),
            allow: allow.0,
            deny: 0,
        })
    };
    let mut channel = 0;
    for position in 0..500 {
        let name = names::seal(&[7; 32], Field::ChannelName, b"general");
        let topic = names::seal(&[7; 32], Field::ChannelTopic, &[b't'; 1024]);
        let create = Change::CreateChannel(pb::CreateChannel {
            name: names::PLACEHOLDER.into(),
            name_hash: names::hash_of(&name).to_vec(),
            topic: names::PLACEHOLDER.into(),
            topic_hash: names::hash_of(&topic).to_vec(),
            position,
            ..Default::default()
        });
        channel = writer
            .write_named(&admin, create, &[name, topic])
            .await
            .unwrap();
        let subject = pb::set_overwrite::Subject::Role(0);
        let view = allow(channel, subject, Permissions::VIEW_CHANNEL);
        writer.write(&admin, view).await.unwrap();
    }
    // Moderates this channel alone, by no role.
    let moderator = writer.joined(&owner).await;
    let subject = pb::set_overwrite::Subject::Member(moderator.id().to_vec());
    let moderates = allow(channel, subject, Permissions::MANAGE_MESSAGES);
    writer.write(&owner, moderates).await.unwrap();
    for id in 1..=500u64 {
        let delete = Change::DeleteMessage(pb::DeleteMessage {
            channel,
            message_id: id.to_be_bytes().to_vec(),
        });
        writer.write(&moderator, delete).await.unwrap();
    }
    let renamed = writer.write(&moderator, nickname(&moderator)).await;
    renamed.expect("clearing a channel left them nothing for themselves");
}

/// An event: a member invites a hundred people by name, then a thousand
/// join by the owner's link, each taking a nickname and listing another device.
#[tokio::test]
async fn a_thousand_newcomers_in_an_hour_meet_no_limit() {
    let (server, owner, _client) = founded().await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let host = writer.joined(&owner).await;
    for n in 0..100_u8 {
        writer.write(&host, invite(&[b'n', n])).await.unwrap();
    }
    writer.write(&owner, invite(b"event")).await.unwrap();
    for _ in 0..1_000 {
        let mut guest = Person::new();
        writer.write(&guest, join(&guest, b"event")).await.unwrap();
        writer.write(&guest, nickname(&guest)).await.unwrap();
        guest.add_device();
        writer.write(&guest, guest.steps()).await.unwrap();
    }
}

/// A community with an established member, a moderator of one channel and
/// whoever else `prepared` of them is, all joined two days ago.
async fn established(prepared: usize) -> (TestServer, Person, Vec<Person>, u64) {
    let (server, owner, _client) = founded().await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    writer.write(&owner, invite(b"all")).await.unwrap();
    let create = Change::CreateChannel(pb::CreateChannel {
        name: "general".into(),
        ..Default::default()
    });
    let channel = writer.write(&owner, create).await.unwrap();
    let mut people = Vec::new();
    for _ in 0..2 + prepared {
        let person = Person::new();
        writer.write(&person, join(&person, b"all")).await.unwrap();
        people.push(person);
    }
    let moderates = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(pb::set_overwrite::Subject::Member(people[1].id().to_vec())),
        allow: Permissions::MANAGE_MESSAGES.0,
        deny: 0,
    });
    writer.write(&owner, moderates).await.unwrap();
    sqlx::query("UPDATE governance_log SET appended_at = now() - interval '2 days'")
        .execute(&server.pool)
        .await
        .unwrap();
    (server.restart().await, owner, people, channel)
}

/// Writes as each of `people` in turn until nothing more of theirs is
/// taken: long steps, short names, then renewals.
async fn spend_all(writer: &Writer<'_>, people: &mut [Person]) {
    for person in people.iter_mut() {
        lengthen(person);
        for _ in 0..60 {
            let taken = goes_on(writer, person, true, |person| {
                person.approved_step();
            })
            .await;
            if taken.is_err() {
                break;
            }
        }
        for _ in 0..40 {
            if writer.write(person, nickname(person)).await.is_err() {
                break;
            }
        }
    }
    for person in people {
        for whole in [true, false] {
            while goes_on(writer, person, whole, comes_back).await.is_ok() {}
        }
    }
}

/// A flood of new identities, renewing their accounts too, holds up nobody but
/// other newcomers.
#[tokio::test]
async fn new_identities_hold_up_only_other_newcomers() {
    let (server, mut owner, mut people, channel) = established(0).await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let joins_at_length = |person: &Person| {
        Change::Join(pb::Join {
            invite_code: b"all".to_vec(),
            steps: person.state.signed(),
            sealed_name: sealed_name(),
            ..Default::default()
        })
    };
    let (mut flood, mut refused) = (0, false);
    while !refused {
        assert!(flood < 200, "200 of them were taken");
        let mut person = Person::new();
        lengthen(&mut person);
        let joins = joins_at_length(&person);
        refused = writer.write(&person, joins).await.is_err();
        if !refused {
            spend_all(&writer, &mut [person]).await;
            flood += 1;
        }
    }
    let mut newcomer = Person::new();
    for left in (0..100).rev() {
        let joins = join(&newcomer, b"all");
        if writer.write(&newcomer, joins).await.is_err() {
            break;
        }
        assert_ne!(left, 0, "the flood left room");
        newcomer = Person::new();
    }

    let (moderator, mut member) = (people.pop().unwrap(), people.pop().unwrap());
    writer.write(&member, nickname(&member)).await.unwrap();
    let back = goes_on(&writer, &mut member, true, comes_back).await;
    back.unwrap();
    let delete = Change::DeleteMessage(pb::DeleteMessage {
        channel,
        message_id: 7u64.to_be_bytes().to_vec(),
    });
    writer.write(&moderator, delete).await.unwrap();
    let back = goes_on(&writer, &mut owner, true, comes_back).await;
    back.unwrap();

    // A restart reads who is new back, and when they wrote: at the time
    // they were judged at, however long the test took since.
    let at = writer.now;
    sqlx::query("UPDATE governance_log SET appended_at = least(appended_at, to_timestamp($1))")
        .bind(at as f64)
        .execute(&server.pool)
        .await
        .unwrap();
    let server = server.restart().await;
    let writer = Writer {
        server: &server,
        now: at,
    };
    let mut long = newcomer.clone();
    lengthen(&mut long);
    let waits = writer.write(&long, joins_at_length(&long)).await;
    assert!(waits.is_err(), "a restart left room");
    writer.write(&owner, nickname(&owner)).await.unwrap();

    // Room comes back from then on, for few at a time: no one new is shut
    // out for the day.
    let writer = Writer {
        server: &server,
        now: writer.now + 600,
    };
    let joins = join(&newcomer, b"all");
    writer.write(&newcomer, joins).await.unwrap();
}

/// Identities made days ahead are bounded together, and can't keep those
/// who manage or moderate, or who come new, from writing.
#[tokio::test]
async fn identities_prepared_ahead_are_bounded_together() {
    let (server, mut owner, mut people, channel) = established(90).await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let mut prepared = people.split_off(2);
    let before = size(&server).await;
    spend_all(&writer, &mut prepared).await;
    let wrote = size(&server).await.1 - before.1;
    assert!(
        (8 << 20..=11 << 20).contains(&wrote),
        "{wrote} bytes by 90 prepared identities"
    );
    let delete = Change::DeleteMessage(pb::DeleteMessage {
        channel,
        message_id: 7u64.to_be_bytes().to_vec(),
    });
    writer.write(&people[1], delete).await.unwrap();
    writer.joined(&owner).await;
    let back = goes_on(&writer, &mut owner, true, comes_back).await;
    back.unwrap();
}

/// A role given to someone who spent all of a member's allowance is of use
/// to them at once.
#[tokio::test]
async fn someone_made_admin_may_write_as_one_at_once() {
    let (server, owner, _client) = founded().await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let bob = writer.joined(&owner).await;
    while writer.write(&bob, nickname(&bob)).await.is_ok() {}
    let role = Change::CreateRole(pb::CreateRole {
        name: "admin".into(),
        permissions: Permissions::ADMINISTRATOR.0,
        ..Default::default()
    });
    let role = writer.write(&owner, role).await.unwrap();
    let give = Change::SetMemberRoles(pb::SetMemberRoles {
        member: bob.id().to_vec(),
        roles: vec![role],
    });
    writer.write(&owner, give).await.unwrap();
    for _ in 0..100 {
        writer.write(&bob, nickname(&bob)).await.unwrap();
    }
}

/// Who holds a stolen device can't keep it from being removed by writing
/// all its owner may.
#[tokio::test]
async fn a_stolen_device_is_removed_though_it_spent_all_its_owner_may() {
    let (server, owner, _client) = founded().await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let mut bob = writer.joined(&owner).await;
    let stolen = bob.add_device();
    writer.write(&bob, bob.steps()).await.unwrap();
    let thief = bob.on(&stolen);
    while writer.write(&thief, nickname(&thief)).await.is_ok() {}
    let added = goes_on(&writer, &mut bob, false, |bob| {
        bob.add_device();
    });
    assert_eq!(added.await, Err(ErrorCode::RateLimited));
    let removed = goes_on(&writer, &mut bob, false, |bob| {
        bob.remove(&stolen.public());
    });
    removed.await.unwrap();
    let c = server.app.community.state().await.unwrap();
    assert!(!c.lists_device(&bob.id(), &stolen.public()));
}

/// Dating an entry back and vouching for it oneself gets round no length.
#[tokio::test]
async fn an_author_s_own_entry_dated_back_is_held_to_the_lengths() {
    let (server, owner, _client) = founded().await;
    let began = now();
    let writer = Writer {
        server: &server,
        now: began,
    };
    let bob = writer.joined(&owner).await;
    let later = Writer {
        server: &server,
        now: began + 600,
    };
    let head = server.app.community.head().await.unwrap();
    let sequence = head.sequence + 1;
    for (change, taken) in [(overlong(&bob), false), (nickname(&bob), true)] {
        let entry = later.signed(&bob, began, change).await;
        let relay = vouch(&bob, &head.root_hash, sequence, &entry);
        let done = later
            .submit(&bob, &bob.device, &entry, Some(&relay), &[])
            .await;
        assert_eq!(done.is_ok(), taken, "{done:?}");
    }
}

/// Several processes may serve one log: what one of them took counts at
/// the others, from when it was stored.
#[tokio::test]
async fn what_one_process_took_counts_at_another() {
    let (server, owner, _client) = founded().await;
    let began = now();
    let writer = Writer {
        server: &server,
        now: began,
    };
    let bob = writer.joined(&owner).await;
    let stored = async |hours: i32| {
        sqlx::query(
            "UPDATE governance_log SET appended_at = now() - make_interval(hours => $1)
             WHERE appended_at > now() - interval '1 hour'",
        )
        .bind(hours)
        .execute(&server.pool)
        .await
        .unwrap();
    };
    stored(14).await;
    let other = TestServer::start_on(server.pool.clone()).await;
    // Its hourly upkeep, which begins at start, reads the log too: ended
    // here, so it reads what is written below only where it says so.
    let mut late = TestServer::start_on(server.pool.clone()).await;
    late.stop.take().unwrap().send(()).unwrap();
    let _ = (&mut late.task).await;
    let mut n = 0;
    while n < 300 && writer.write(&bob, nickname(&bob)).await.is_ok() {
        n += 1;
    }
    other.app.community.sync().await.unwrap();
    let writer = Writer {
        server: &other,
        now: began,
    };
    let mut more = 0;
    while writer.write(&bob, nickname(&bob)).await.is_ok() {
        more += 1;
        assert!(more < 5, "he writes on at another process");
    }

    stored(13).await;
    late.app.community.sync().await.unwrap();
    let writer = Writer {
        server: &late,
        now: began,
    };
    for _ in 1000..1100 {
        writer.write(&bob, nickname(&bob)).await.unwrap();
    }
}

/// However many renewals some accounts made ahead write, a member whose
/// device was stolen renews theirs at once, though only once.
#[tokio::test]
async fn accounts_prepared_ahead_hold_up_no_one_s_renewal() {
    let (server, _owner, mut people, _channel) = established(80).await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let mut prepared = people.split_off(2);
    spend_all(&writer, &mut prepared).await;
    let mut other = people.pop().unwrap();
    let mut member = people.pop().unwrap();
    let renewed = goes_on(&writer, &mut member, false, comes_back).await;
    let renewed = renewed.unwrap();

    // Another is no first one: not at once, nor once a restart reads the
    // log, nor days later. It is long, as room for a short one comes back
    // within a minute.
    lengthen(&mut member);
    let waits = goes_on(&writer, &mut member, true, comes_back).await;
    assert!(waits.is_err(), "a second renewal found room");
    sqlx::query(
        "UPDATE governance_log SET appended_at = now() - interval '2 days' WHERE sequence = $1",
    )
    .bind(renewed as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    let at = writer.now;
    let server = server.restart().await;
    let writer = Writer {
        server: &server,
        now: at,
    };
    let waits = goes_on(&writer, &mut member, true, comes_back).await;
    assert!(waits.is_err(), "a restart made it a first one");
    // Somebody's first one as long as that is taken.
    lengthen(&mut other);
    let first = goes_on(&writer, &mut other, true, comes_back).await;
    first.unwrap();
}

/// Nobody spends the room somebody has to renew their account by bringing, or
/// vouching for, another account's renewals.
#[tokio::test]
async fn another_account_s_renewals_don_t_spend_the_room_of_who_brings_them() {
    for vouching in [false, true] {
        let (server, mut owner, mut people, _channel) = established(1).await;
        let began = now();
        let later = Writer {
            server: &server,
            now: began + 301,
        };
        let mut other = people.pop().unwrap();
        let root = server.app.community.head().await.unwrap().root_hash;
        let mut brought = 0;
        for _ in 0..30 {
            let before = other.clone();
            other.come_back();
            let change = steps_after(&other, &before);
            let done = if vouching {
                let entry = later.signed(&other, began, change).await;
                let sequence = server.app.community.head().await.unwrap().sequence + 1;
                let relay = vouch(&owner, &root, sequence, &entry);
                let device = &owner.device;
                later
                    .submit(&owner, device, &entry, Some(&relay), &[])
                    .await
            } else {
                later.write(&owner, change).await
            };
            if done.is_err() {
                break;
            }
            brought += 1;
        }
        assert!(brought > 0, "vouching: {vouching}: none was taken");
        let renewed = goes_on(&later, &mut owner, false, comes_back).await;
        assert!(renewed.is_ok(), "vouching: {vouching}: {renewed:?}");
    }
}

/// Whoever holds a device of someone's can go on with their account by as many
/// steps as a day allows, which the renewal carries along. It still is a
/// first one.
#[tokio::test]
async fn what_a_thief_put_before_a_renewal_holds_it_up_no_more() {
    let (server, _owner, mut people, _channel) = established(80).await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let mut prepared = people.split_off(2);
    let mut member = people.remove(0);
    spend_all(&writer, &mut prepared).await;
    let renewed = goes_on(&writer, &mut member, false, |member| {
        member.step();
        while member.state.devices().len() < moose_core::chain::MAX_DEVICES {
            member.add_device();
        }
        // One of them signs out.
        member.step();
        member.come_back();
    });
    renewed.await.unwrap();
}
