//! How fast members may grow a log that is never pruned: by person, by
//! everyone who manages nothing together, and by the length of each field;
//! against a real server on a real PostgreSQL
//! (COMVOIP_TEST_DATABASE_URL). Most entries go to the log's service
//! itself, past the 20 requests a second of a connection, by a clock the
//! test holds.

mod common;

use common::*;
use comvoip_core::names::{self, Field};
use comvoip_core::permissions::Permissions;
use comvoip_server::community::Failure;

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
            comvoip_core::identity::sign_rotation(statement_by, bob.id(), next.id(), writer.now);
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
    for id in 0..500u64 {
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
