//! How fast members may grow a log that is never pruned: by person, by
//! everyone who manages nothing together, and by the length of each field;
//! against a real server on a real PostgreSQL
//! (MOOSE_TEST_DATABASE_URL). Most entries go to the log's service
//! itself, past the 20 requests a second of a connection, by a clock the
//! test holds.

mod common;

use common::*;
use moose_core::identity::{
    issue_device_certificate, rotate_identity, sign_recovery_change, sign_rotation,
};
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
        sign_entry(
            &by.identity,
            head.sequence + 1,
            Some(previous),
            made,
            change,
        )
    }

    async fn submit(
        &self,
        person: &Person,
        device: &SigningKey,
        entry: &Signed,
        relay: Option<&pb::Relay>,
    ) -> Result<u64, ErrorCode> {
        let (id, device) = (person.id(), device.public());
        let log = &self.server.app.community;
        log.submit(&id, &device, entry, "", relay, None, None, self.now)
            .await
            .map(|a| a.sequence)
            .map_err(|e| match e {
                Failure::Refused(e) => e.code,
                Failure::Server(e) => panic!("{e}"),
            })
    }

    async fn write(&self, by: &Person, change: Change) -> Result<u64, ErrorCode> {
        let entry = self.signed(by, self.now, change).await;
        self.submit(by, &by.device, &entry, None).await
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
fn nickname(of: &Person, n: usize) -> Change {
    Change::SetNickname(pb::SetNickname {
        member: of.id().to_vec(),
        nickname: format!("n{n}"),
        sealed_nickname: names::seal(&[7; 32], Field::Nickname, "🦊".repeat(32).as_bytes()),
    })
}

/// A nickname change as the fault was found with: 16 KB.
fn overlong(of: &Person, n: usize) -> Change {
    let Change::SetNickname(nickname) = nickname(of, n) else {
        unreachable!()
    };
    Change::SetNickname(pb::SetNickname {
        sealed_nickname: vec![7; 16_000],
        ..nickname
    })
}

/// A document near the longest there is (8 KiB).
fn long_document(person: &Person, version: u64) -> Signed {
    sign_document(
        &person.identity,
        &DocumentContent {
            recovery: person.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "x".repeat(7_500),
            devices: vec![],
            revoked: vec![],
            version,
        },
    )
}

/// `attester`'s vouch that `entry` is the log's entry at `sequence`.
fn vouch(attester: &Person, root: &[u8], sequence: u64, entry: &Signed) -> pb::Relay {
    let attestation = pb::Attestation {
        root_hash: root.to_vec(),
        head_sequence: sequence,
        head_hash: entry_hash(entry).to_vec(),
        created_at: now(),
    };
    let attestation = attester
        .identity
        .sign(Purpose::Vouch, attestation.encode_to_vec());
    pb::Relay {
        replaced: vec![],
        attester: attester.id().to_vec(),
        attestation: Some(attestation),
    }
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
    let entry = at_bob.entry(&bob.identity, overlong(&bob, 0)).await;
    let refused = at_bob.submit(entry.clone()).await;
    let refused = refused.expect_err("16 KB for a nickname was taken");
    assert_eq!(code(&refused), ErrorCode::EntryRefused);
    let longest = at_bob.entry(&bob.identity, nickname(&bob, 0)).await;
    at_bob.submit(longest).await.unwrap();

    // One taken before there was a limit still opens, here and for members.
    let root = entry_hash(&at_bob.entries().await.unwrap()[0]);
    let old = at_bob.entry(&bob.identity, overlong(&bob, 1)).await;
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
    let bob = writer.joined(&owner).await;
    let mallory = writer.joined(&owner).await;
    let mut devices = [bob.device.to_seed(), SigningKey::generate().to_seed()];
    let before = size(&server).await;
    for n in 0..300 {
        devices.reverse();
        let device = SigningKey::from_seed(&devices[0]);
        let entry = writer.signed(&bob, began, nickname(&bob, n)).await;
        if let Err(code) = writer.submit(&bob, &device, &entry, None).await {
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
        for n in 300..600 {
            let entry = later.signed(&bob, began, nickname(&bob, n)).await;
            let sequence = server.app.community.head().await.unwrap().sequence + 1;
            let relay = vouch(attester, &head.root_hash, sequence, &entry);
            let device = &attester.device;
            let done = later.submit(attester, device, &entry, Some(&relay)).await;
            taken += usize::from(done.is_ok());
        }
        assert!(taken <= most, "{taken} relayed entries taken, not {most}");
    }

    let server = server.restart().await;
    let writer = Writer {
        server: &server,
        now: began,
    };
    let refused = writer.write(&bob, nickname(&bob, 900)).await;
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
    for n in 1000..1100 {
        writer.write(&bob, nickname(&bob, n)).await.unwrap();
    }
}

/// Bytes count beside entries, for what an entry may hold much of; and a
/// new key goes on from what the old one spent.
#[tokio::test]
async fn one_person_grows_the_log_only_so_far_by_long_documents_and_new_keys() {
    let (server, owner, _client) = founded().await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let mut bob = writer.joined(&owner).await;
    let before = size(&server).await;
    for version in 2..60 {
        let change = Change::UpdateIdentity(pb::UpdateIdentity {
            document: Some(long_document(&bob, version)),
        });
        let _ = writer.write(&bob, change).await;
    }
    let wrote = size(&server).await.1 - before.1;
    assert!(
        (100_000..=140_000).contains(&wrote),
        "{wrote} bytes of documents taken"
    );

    // What a stolen key spent doesn't keep its owner from moving to a new
    // one, but no one moves over and over.
    let mut moves = 0;
    for version in 100..160 {
        let statement_by = &bob.recovery;
        let next = Person {
            identity: SigningKey::generate(),
            device: SigningKey::generate(),
            recovery: RecoveryKey::generate(),
        };
        let statement =
            moose_core::identity::sign_rotation(statement_by, bob.id(), next.id(), writer.now);
        // The recovery key stays the same person's.
        let next = Person {
            recovery: std::mem::replace(&mut bob.recovery, RecoveryKey::generate()),
            ..next
        };
        let change = Change::RotateIdentity(pb::RotateIdentity {
            statement: Some(statement),
            new_document: Some(long_document(&next, version)),
        });
        if writer.write(&next, change).await.is_err() {
            break;
        }
        (bob, moves) = (next, moves + 1);
    }
    assert!((1..=20).contains(&moves), "{moves} moves to a new key");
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
    for _ in 0..1_100 {
        last = Person::new();
        let change = Change::Join(pb::Join {
            identity_document: Some(long_document(&last, 1)),
            ..Default::default()
        });
        let previous = head.hash.try_into().unwrap();
        let at = head.sequence + 1;
        let entry = sign_entry(&last.identity, at, Some(previous), began, change);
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
        let create = Change::CreateChannel(pb::CreateChannel {
            name: names::PLACEHOLDER.into(),
            sealed_name: names::seal(&[7; 32], Field::ChannelName, b"general"),
            topic: names::PLACEHOLDER.into(),
            sealed_topic: names::seal(&[7; 32], Field::ChannelTopic, &[b't'; 1024]),
            position,
            ..Default::default()
        });
        channel = writer.write(&admin, create).await.unwrap();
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
    let renamed = writer.write(&moderator, nickname(&moderator, 0)).await;
    renamed.expect("clearing a channel left them nothing for themselves");
}

/// An event: a member invites a hundred people by name, then a thousand
/// join, each taking a nickname and listing another device.
#[tokio::test]
async fn a_thousand_newcomers_in_an_hour_meet_no_limit() {
    let (server, owner, _client) = founded().await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let host = writer.joined(&owner).await;
    for _ in 0..100 {
        writer.joined(&host).await;
    }
    writer.write(&host, invite(b"event")).await.unwrap();
    for n in 0..1_000 {
        let guest = Person::new();
        writer.write(&guest, join(&guest, b"event")).await.unwrap();
        writer.write(&guest, nickname(&guest, n)).await.unwrap();
        let listed = Change::UpdateIdentity(pb::UpdateIdentity {
            document: Some(guest.document(2, vec![])),
        });
        writer.write(&guest, listed).await.unwrap();
    }
}

/// The move of who held `old`, whose recovery key is `recovery`, to a new
/// key, its document's name `name_bytes` long; who holds the new key.
fn new_key(
    recovery: &RecoveryKey,
    old: PublicKey,
    version: u64,
    name_bytes: usize,
    at: u64,
) -> (Person, Change) {
    let next = Person::new();
    let document = DocumentContent {
        recovery: recovery.public(),
        address: Address::parse("someone@home.example").unwrap(),
        display_name: "x".repeat(name_bytes),
        devices: vec![],
        revoked: vec![],
        version,
    };
    let change = Change::RotateIdentity(pb::RotateIdentity {
        statement: Some(sign_rotation(recovery, old, next.id(), at)),
        new_document: Some(sign_document(&next.identity, &document)),
    });
    (next, change)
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
/// taken: long documents, short names, then moves to new keys. Who holds the
/// last key of each.
async fn spend_all(writer: &Writer<'_>, people: &[Person]) -> Vec<Person> {
    let mut left = Vec::new();
    for person in people {
        for version in 2..60 {
            let change = Change::UpdateIdentity(pb::UpdateIdentity {
                document: Some(long_document(person, version)),
            });
            if writer.write(person, change).await.is_err() {
                break;
            }
        }
        for n in 0..40 {
            if writer.write(person, nickname(person, n)).await.is_err() {
                break;
            }
        }
    }
    for person in people {
        let (mut holder, mut version) = (None, 100);
        for name_bytes in [7_500, 1] {
            loop {
                let old = holder.as_ref().unwrap_or(person).id();
                let (next, change) =
                    new_key(&person.recovery, old, version, name_bytes, writer.now);
                version += 1;
                if writer.write(&next, change).await.is_err() {
                    break;
                }
                holder = Some(next);
            }
        }
        left.extend(holder);
    }
    left
}

/// A flood of new identities, moving to new keys too, holds up nobody but
/// other newcomers.
#[tokio::test]
async fn new_identities_hold_up_only_other_newcomers() {
    let (server, owner, mut people, channel) = established(0).await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let joins_at_length = |person: &Person| {
        Change::Join(pb::Join {
            invite_code: b"all".to_vec(),
            identity_document: Some(long_document(person, 1)),
            ..Default::default()
        })
    };
    let (mut flood, mut refused) = (0, false);
    while !refused {
        assert!(flood < 200, "200 of them were taken");
        let person = Person::new();
        let joins = joins_at_length(&person);
        refused = writer.write(&person, joins).await.is_err();
        if !refused {
            spend_all(&writer, &[person]).await;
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

    let (moderator, member) = (people.pop().unwrap(), people.pop().unwrap());
    writer.write(&member, nickname(&member, 0)).await.unwrap();
    let (next, change) = new_key(&member.recovery, member.id(), 2, 1, writer.now);
    writer.write(&next, change).await.unwrap();
    // Whose old key was taken too disputes the move, at any length.
    let (next, change) = new_key(&member.recovery, member.id(), 3, 3_000, writer.now);
    writer.write(&next, change).await.unwrap();
    let delete = Change::DeleteMessage(pb::DeleteMessage {
        channel,
        message_id: 7u64.to_be_bytes().to_vec(),
    });
    writer.write(&moderator, delete).await.unwrap();
    let (next, change) = new_key(&owner.recovery, owner.id(), 2, 1, writer.now);
    writer.write(&next, change).await.unwrap();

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
    let waits = writer.write(&newcomer, joins_at_length(&newcomer)).await;
    assert!(waits.is_err(), "a restart left room");
    writer.write(&next, nickname(&next, 1)).await.unwrap();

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
    let (server, owner, mut people, channel) = established(90).await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let prepared = people.split_off(2);
    let before = size(&server).await;
    spend_all(&writer, &prepared).await;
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
    let (next, change) = new_key(&owner.recovery, owner.id(), 2, 1, writer.now);
    writer.write(&next, change).await.unwrap();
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
    let mut n = 0;
    while writer.write(&bob, nickname(&bob, n)).await.is_ok() {
        n += 1;
    }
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
    for n in 0..100 {
        writer.write(&bob, nickname(&bob, 1000 + n)).await.unwrap();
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
    let bob = writer.joined(&owner).await;
    for version in 2..60 {
        let change = Change::UpdateIdentity(pb::UpdateIdentity {
            document: Some(bob.document(version, vec![])),
        });
        writer.write(&bob, change).await.unwrap();
    }
    let mut n = 0;
    while writer.write(&bob, nickname(&bob, n)).await.is_ok() {
        n += 1;
    }
    let document = |revoked| {
        Change::UpdateIdentity(pb::UpdateIdentity {
            document: Some(bob.document(100, vec![revoked])),
        })
    };
    let other = document(SigningKey::generate().public());
    let refused = writer.write(&bob, other).await;
    assert_eq!(refused, Err(ErrorCode::RateLimited), "it was never listed");
    let removed = document(bob.device.public());
    writer.write(&bob, removed).await.unwrap();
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
    for (change, taken) in [(overlong(&bob, 0), false), (nickname(&bob, 1), true)] {
        let entry = later.signed(&bob, began, change).await;
        let relay = vouch(&bob, &head.root_hash, sequence, &entry);
        let done = later.submit(&bob, &bob.device, &entry, Some(&relay)).await;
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
    while n < 300 && writer.write(&bob, nickname(&bob, n)).await.is_ok() {
        n += 1;
    }
    other.app.community.sync().await.unwrap();
    let writer = Writer {
        server: &other,
        now: began,
    };
    let mut more = 0;
    while writer.write(&bob, nickname(&bob, 900 + more)).await.is_ok() {
        more += 1;
        assert!(more < 5, "he writes on at another process");
    }

    stored(13).await;
    late.app.community.sync().await.unwrap();
    let writer = Writer {
        server: &late,
        now: began,
    };
    for n in 1000..1100 {
        writer.write(&bob, nickname(&bob, n)).await.unwrap();
    }
}

/// A thief who took someone's keys and moved them to one of the thief's
/// can't keep them from disputing it by spending all they may.
#[tokio::test]
async fn a_move_by_a_thief_is_disputed_though_the_thief_spent_everything() {
    let (server, _owner, mut people, _channel) = established(0).await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let bob = people.remove(0);
    let thief = spend_all(&writer, std::slice::from_ref(&bob))
        .await
        .remove(0);
    let refused = writer.write(&thief, nickname(&thief, 900)).await;
    assert!(refused.is_err(), "the thief may write on");

    let (next, change) = new_key(&bob.recovery, bob.id(), 200, 1, writer.now);
    writer.write(&next, change).await.unwrap();
    let members = server.app.community.state().await.unwrap().members;
    assert!(!members.contains_key(&thief.id()), "the thief stays");
}

/// However many recoveries some accounts made ahead write, a member whose
/// key was stolen replaces it at once, though only once.
#[tokio::test]
async fn accounts_prepared_ahead_hold_up_no_one_s_recovery() {
    let (server, _owner, mut people, _channel) = established(80).await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let prepared = people.split_off(2);
    spend_all(&writer, &prepared).await;
    let member = &people[0];
    let (next, change) = new_key(&member.recovery, member.id(), 2, 1, writer.now);
    let moved = writer.write(&next, change).await.unwrap();

    // Another is no first one: not under the new key, nor once a restart
    // reads the log, nor days later. It is long, as room for a short one
    // comes back within a minute.
    let (again, change) = new_key(&member.recovery, next.id(), 3, 7_500, writer.now);
    let waits = writer.write(&again, change.clone()).await;
    assert!(waits.is_err(), "a second move found room");
    sqlx::query(
        "UPDATE governance_log SET appended_at = now() - interval '2 days' WHERE sequence = $1",
    )
    .bind(moved as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    let at = writer.now;
    let server = server.restart().await;
    let writer = Writer {
        server: &server,
        now: at,
    };
    let waits = writer.write(&again, change).await;
    assert!(waits.is_err(), "a restart made it a first one");
    // Somebody's first one as long as that is taken.
    let other = &people[1];
    let (next, change) = new_key(&other.recovery, other.id(), 2, 7_500, writer.now);
    writer.write(&next, change).await.unwrap();
}

/// Who holds someone's identity key can spend the room for removing devices
/// on ones they made up. The recovery key removes them all the same.
#[tokio::test]
async fn a_recovery_removes_devices_a_thief_listed_and_spent_the_room_to_remove() {
    let (server, owner, _client) = founded().await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let bob = writer.joined(&owner).await;
    let mut made_up: Vec<SigningKey> = (0..12).map(|_| SigningKey::generate()).collect();
    let mut revoked = Vec::new();
    let mut version = 2;
    let mut removed = 0;
    let document = |listed: &[SigningKey], revoked: &[PublicKey], version| {
        let listed = listed.iter().chain([&bob.device]);
        Change::UpdateIdentity(pb::UpdateIdentity {
            document: Some(sign_document(
                &bob.identity,
                &DocumentContent {
                    recovery: bob.recovery.public(),
                    address: Address::parse("bob@home.example").unwrap(),
                    display_name: "Bob".into(),
                    devices: listed
                        .map(|d| issue_device_certificate(&bob.identity, d.public(), "x", 1))
                        .collect(),
                    revoked: revoked.to_vec(),
                    version,
                },
            )),
        })
    };
    writer
        .write(&bob, document(&made_up, &revoked, version))
        .await
        .unwrap();
    let mut n = 0;
    while writer.write(&bob, nickname(&bob, n)).await.is_ok() {
        n += 1;
    }
    loop {
        version += 1;
        revoked.push(made_up.pop().expect("12 removals took room").public());
        let change = document(&made_up, &revoked, version);
        if writer.write(&bob, change).await.is_err() {
            break;
        }
        removed += 1;
    }
    assert_eq!(removed, 10, "removals past what the rest may take");

    let (next, change) = new_key(&bob.recovery, bob.id(), version + 1, 1, writer.now);
    writer.write(&next, change).await.unwrap();
    let members = server.app.community.state().await.unwrap().members;
    let listed = &members[&next.id()].identity.document().devices;
    assert!(listed.is_empty(), "{} devices left", listed.len());
}

/// Who holds someone's identity key can't spend the room for their recovery
/// on what another account's recovery key signed, as them or vouching.
#[tokio::test]
async fn a_thief_can_t_spend_someone_s_recoveries_on_another_account_s() {
    for vouching in [false, true] {
        let (server, owner, mut people, _channel) = established(1).await;
        let began = now();
        let later = Writer {
            server: &server,
            now: began + 301,
        };
        let other = people.pop().unwrap();
        let head = server.app.community.head().await.unwrap();
        let mut recovery = &other.recovery;
        let keys: Vec<RecoveryKey> = (0..30).map(|_| RecoveryKey::generate()).collect();
        for (n, next) in keys.iter().enumerate() {
            let statement = sign_recovery_change(recovery, other.id(), next.public(), began);
            let change = Change::ChangeRecovery(pb::ChangeRecovery {
                statement: Some(statement),
            });
            let done = if vouching {
                let entry = later.signed(&other, began, change).await;
                let sequence = head.sequence + 1 + n as u64;
                let relay = vouch(&owner, &head.root_hash, sequence, &entry);
                let device = &owner.device;
                later.submit(&owner, device, &entry, Some(&relay)).await
            } else {
                later.write(&owner, change).await
            };
            if done.is_err() {
                break;
            }
            recovery = next;
        }
        let (next, change) = new_key(&owner.recovery, owner.id(), 2, 1, later.now);
        let moved = later.write(&next, change).await;
        assert!(moved.is_ok(), "vouching: {vouching}: {moved:?}");
    }
}

/// Whoever holds someone's identity key can make their document long, which
/// the move by their recovery key carries on. It still is a first one.
#[tokio::test]
async fn a_thief_s_long_document_holds_up_no_one_s_recovery() {
    let (server, _owner, mut people, _channel) = established(80).await;
    let writer = Writer {
        server: &server,
        now: now(),
    };
    let prepared = people.split_off(2);
    let member = &people[0];
    let document = DocumentContent {
        recovery: member.recovery.public(),
        address: Address::parse("someone@home.example").unwrap(),
        display_name: "x".into(),
        devices: vec![],
        revoked: (0..100).map(|_| SigningKey::generate().public()).collect(),
        version: 2,
    };
    let document = sign_document(&member.identity, &document);
    let listed = Change::UpdateIdentity(pb::UpdateIdentity {
        document: Some(document.clone()),
    });
    writer.write(member, listed).await.unwrap();
    spend_all(&writer, &prepared).await;

    let next = Person::new();
    let certificate = issue_device_certificate(&next.identity, next.device.public(), "x", 1);
    let (statement, new) = rotate_identity(
        &member.recovery,
        &document,
        &next.identity,
        &certificate,
        writer.now,
    )
    .unwrap();
    let change = Change::RotateIdentity(pb::RotateIdentity {
        statement: Some(statement),
        new_document: Some(new),
    });
    let moved = writer.write(&next, change).await;
    assert!(moved.is_ok(), "{moved:?}");
}
