//! Channel delivery end to end: real MLS groups from the shared core,
//! ordered and forwarded by the server, against a real PostgreSQL.
//!
//! Set COMVOIP_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use common::*;
use comvoip_core::encryption::{Device, Group, Head, Readers};

// -- Helpers ----------------------------------------------------------------

/// The person's device as the shared core holds it.
fn device(person: &Person) -> Device {
    Device::new(
        SigningKey::from_seed(&person.device.to_seed()),
        issue_device_certificate(&person.identity, person.device.public(), "Laptop", 1),
    )
    .unwrap()
}

/// Who may read `channel` at log sequence `through`, replayed from the
/// server's entries, as a client computes it.
fn readers_at(entries: &[Signed], channel: u64, through: u64) -> Readers {
    let upto = usize::try_from(through).unwrap() + 1;
    let state = Community::replay(&entries[..upto]).unwrap();
    Readers::of_channel(&state, channel, &|_| None)
}

fn text(body: &str) -> pb::Content {
    pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            body: body.into(),
            reply_to: vec![],
        })),
    }
}

fn body(opened: &comvoip_core::encryption::Opened) -> String {
    match &opened.content.kind {
        Some(pb::content::Kind::Text(t)) => t.body.clone(),
        other => panic!("expected text, got {other:?}"),
    }
}

impl Client {
    async fn publish_packages(&mut self, packages: Vec<Vec<u8>>) -> Result<(), pb::Error> {
        self.publish_with_last_resort(packages, vec![]).await
    }

    async fn publish_with_last_resort(
        &mut self,
        packages: Vec<Vec<u8>>,
        last_resort: Vec<u8>,
    ) -> Result<(), pb::Error> {
        let request = Request::PublishKeyPackages(pb::PublishKeyPackages {
            packages,
            last_resort,
            call: false,
        });
        self.request(request).await.map(|r| match r {
            Reply::Ok(_) => (),
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn claim_package(&mut self, device: &PublicKey) -> Result<Vec<u8>, pb::Error> {
        let request = Request::ClaimKeyPackage(pb::ClaimKeyPackage {
            device_key: device.to_vec(),
            call: false,
        });
        self.request(request).await.map(|r| match r {
            Reply::KeyPackage(p) => p.package,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn commit(&mut self, c: pb::SubmitCommit) -> Result<u64, pb::Error> {
        self.request(Request::SubmitCommit(c))
            .await
            .map(|r| match r {
                Reply::CommitAccepted(a) => a.epoch,
                other => panic!("unexpected reply {other:?}"),
            })
    }

    async fn commits(&mut self, channel: u64, from_epoch: u64) -> Result<pb::Commits, pb::Error> {
        let request = Request::GetCommits(pb::GetCommits {
            channel,
            from_epoch,
            limit: 0,
            call: false,
        });
        self.request(request).await.map(|r| match r {
            Reply::Commits(c) => c,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn send(
        &mut self,
        channel: u64,
        epoch: u64,
        envelope: Vec<u8>,
    ) -> Result<u64, pb::Error> {
        self.send_as(channel, epoch, envelope, false).await
    }

    /// Sends a keyring request or answer (`control`) or a text.
    async fn send_as(
        &mut self,
        channel: u64,
        epoch: u64,
        envelope: Vec<u8>,
        control: bool,
    ) -> Result<u64, pb::Error> {
        let request = Request::SendMessage(pb::SendMessage {
            channel,
            epoch,
            envelope,
            control,
            send_id: vec![],
        });
        self.request(request).await.map(|r| match r {
            Reply::MessageAccepted(m) => m.id,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    /// Sends a text with the id that makes its tries one message.
    async fn send_with_id(
        &mut self,
        channel: u64,
        epoch: u64,
        envelope: Vec<u8>,
        send_id: Vec<u8>,
    ) -> Result<pb::MessageAccepted, pb::Error> {
        let request = Request::SendMessage(pb::SendMessage {
            channel,
            epoch,
            envelope,
            control: false,
            send_id,
        });
        self.request(request).await.map(|r| match r {
            Reply::MessageAccepted(m) => m,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn welcome(&mut self, channel: u64, epoch: u64) -> Result<Vec<u8>, pb::Error> {
        let request = Request::GetWelcome(pb::GetWelcome {
            channel,
            epoch,
            call: false,
        });
        self.request(request).await.map(|r| match r {
            Reply::Welcome(w) => w.welcome,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn history(&mut self, channel: u64) -> Result<Vec<pb::StoredMessage>, pb::Error> {
        let request = Request::GetHistory(pb::GetHistory {
            channel,
            before: 0,
            limit: 0,
        });
        self.request(request).await.map(|r| match r {
            Reply::Messages(m) => m.messages,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn claim_keyring(&mut self, channel: u64, message_id: u64) -> Result<(), pb::Error> {
        let request = Request::ClaimKeyringRequest(pb::ClaimKeyringRequest {
            channel,
            message_id,
        });
        self.request(request).await.map(|r| match r {
            Reply::Ok(_) => (),
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn submit_change(&mut self, author: &SigningKey, change: Change) -> u64 {
        let entry = self.entry(author, change).await;
        self.submit(entry).await.unwrap().sequence
    }
}

/// A commit `group` could make at its current epoch, made and discarded,
/// for the server to judge.
fn spare_commit(me: &Device, group: &mut Group, readers: &Readers) -> Vec<u8> {
    let mut moved = readers.clone();
    moved.head.sequence += 1;
    let commit = me
        .reconcile(group, &moved, &|_| None, false)
        .unwrap()
        .unwrap();
    group.discard_own_commit(me).unwrap();
    commit.commit
}

/// Reconciles `group` to `readers`, has the server order the commit, and
/// merges it. Returns the commit as sent.
async fn commit_to(
    client: &mut Client,
    me: &Device,
    group: &mut Group,
    channel: u64,
    readers: &Readers,
    packages: &std::collections::BTreeMap<PublicKey, Vec<u8>>,
) -> pb::SubmitCommit {
    let commit = me
        .reconcile(group, readers, &|d| packages.get(d).cloned(), false)
        .unwrap()
        .expect("the group needs a commit");
    let submit = pb::SubmitCommit {
        channel,
        epoch: group.epoch(),
        commit: commit.commit,
        welcome: commit.welcome.unwrap_or_default(),
        head_sequence: readers.head.sequence,
        call: false,
    };
    let accepted = client.commit(submit.clone()).await.unwrap();
    group.merge_own_commit(me).unwrap();
    assert_eq!(accepted, group.epoch());
    submit
}

// -- Tests ----------------------------------------------------------------

#[tokio::test]
async fn members_exchange_sealed_messages_and_a_kick_holds_messages_until_the_group_follows() {
    let (server, owner, mut owner_client) = founded().await;
    let general = owner_client
        .submit_change(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "general".into(),
                ..Default::default()
            }),
        )
        .await;
    owner_client
        .submit_change(&owner.identity, invite(b"welcome"))
        .await;
    let (alice, carol, outsider) = (Person::new(), Person::new(), Person::new());
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let alice_join = alice_client
        .entry(&alice.identity, join(&alice, b"welcome"))
        .await;
    alice_client.submit(alice_join).await.unwrap();
    let (mut carol_client, _) = Client::login(&server, &carol).await;
    let carol_join = carol_client
        .entry(&carol.identity, join(&carol, b"welcome"))
        .await;
    carol_client.submit(carol_join).await.unwrap();
    let (mut outsider_client, _) = Client::login(&server, &outsider).await;

    let (owner_device, alice_device) = (device(&owner), device(&alice));
    // Carol is timed out: she may read but not send.
    owner_client
        .submit_change(
            &owner.identity,
            Change::Timeout(pb::Timeout {
                member: carol.id().to_vec(),
                until: now() + 600,
            }),
        )
        .await;
    let head = owner_client.head().await;

    // No group yet: nothing can be sent, and nothing was committed.
    let err = owner_client.send(general, 0, vec![1]).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::GroupBehind);
    assert_eq!(owner_client.commits(general, 0).await.unwrap().epoch, 0);

    // Key packages: only members publish; a claim takes one, then none.
    let err = outsider_client
        .publish_packages(vec![vec![1]])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotAMember);
    alice_client
        .publish_packages(vec![alice_device.key_package().unwrap()])
        .await
        .unwrap();
    let package = owner_client
        .claim_package(&alice.device.public())
        .await
        .unwrap();
    let err = owner_client
        .claim_package(&alice.device.public())
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);
    // Her last-resort package is handed out, and kept, once the rest are
    // gone; publishing another replaces it.
    for last in [vec![7], vec![8]] {
        alice_client
            .publish_with_last_resort(vec![], last.clone())
            .await
            .unwrap();
        for _ in 0..2 {
            let claimed = owner_client
                .claim_package(&alice.device.public())
                .await
                .unwrap();
            assert_eq!(claimed, last);
        }
    }
    let err = owner_client
        .claim_package(&outsider.device.public())
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);

    // The owner starts the group and adds Alice (Carol has no package yet).
    let entries = owner_client.entries().await.unwrap();
    let readers = readers_at(&entries, general, head.sequence);
    assert_eq!(readers.devices.len(), 3);
    let mut owner_group = owner_device.create_group(general, 0, readers.head).unwrap();
    let packages = [(alice.device.public(), package)].into_iter().collect();
    let first = commit_to(
        &mut owner_client,
        &owner_device,
        &mut owner_group,
        general,
        &readers,
        &packages,
    )
    .await;

    // A second commit at the same epoch lost the race.
    let err = owner_client.commit(first.clone()).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleEpoch);
    // Bytes whose framing doesn't name this group at the epoch given are
    // never ordered.
    let spare = spare_commit(&owner_device, &mut owner_group, &readers);
    for (commit, epoch, channel) in [
        (vec![0xAB; 64], 1, general),
        (first.commit.clone(), 1, general),
        (spare.clone(), 1, general + 1),
    ] {
        let wrong = pb::SubmitCommit {
            channel,
            epoch,
            commit,
            ..first.clone()
        };
        let err = owner_client.commit(wrong).await.unwrap_err();
        assert_eq!(code(&err), ErrorCode::Malformed);
    }
    // A commit under a head the server doesn't hold is refused.
    let ahead = pb::SubmitCommit {
        epoch: 1,
        commit: spare.clone(),
        head_sequence: head.sequence + 1,
        ..first.clone()
    };
    let err = owner_client.commit(ahead).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleHead);
    // Outsiders can neither commit nor read the group's commits.
    let err = outsider_client.commit(first.clone()).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let err = outsider_client.commits(general, 0).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let err = outsider_client.welcome(general, 0).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);

    // Alice hears of the commit and joins from its welcome.
    let event = alice_client
        .event_where(|e| match e {
            pb::event::Event::Commit(c) => Some(c),
            _ => None,
        })
        .await;
    assert_eq!(
        (event.channel, event.epoch, event.has_welcome),
        (general, 0, true)
    );
    let welcome = alice_client.welcome(general, 0).await.unwrap();
    let alice_group = alice_device
        .join(&welcome, |h: Head| {
            Ok(readers_at(&entries, general, h.sequence))
        })
        .unwrap();
    assert_eq!(alice_group.epoch(), 1);
    let fetched = alice_client.commits(general, 0).await.unwrap();
    assert_eq!(
        (fetched.commits.len(), fetched.epoch, fetched.head_sequence),
        (1, 1, head.sequence)
    );

    // The owner's message reaches Alice, who opens it.
    let sealed = owner_device
        .seal(&owner_group, text("hello"), None, now())
        .unwrap();
    let id = owner_client.send(general, 1, sealed.clone()).await.unwrap();
    let message = alice_client
        .event_where(|e| match e {
            pb::event::Event::Message(m) => Some(m),
            _ => None,
        })
        .await;
    assert_eq!(message.id, id);
    assert_eq!(message.sender_device, owner.device.public().to_vec());
    let opened = alice_group
        .open_live(&message.envelope, head.sequence)
        .unwrap();
    assert_eq!(body(&opened), "hello");
    // A message at an old epoch is refused; the outsider can't send or read.
    let err = owner_client
        .send(general, 0, sealed.clone())
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleEpoch);
    let err = outsider_client
        .send(general, 1, sealed.clone())
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let err = outsider_client.history(general).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let history = alice_client.history(general).await.unwrap();
    assert_eq!(history.iter().map(|m| m.id).collect::<Vec<_>>(), vec![id]);

    // Only keyring traffic is claimable: a text isn't.
    let err = owner_client.claim_keyring(general, id).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);
    let id = owner_client
        .send_as(general, 1, sealed.clone(), true)
        .await
        .unwrap();
    // One reader claims the answer to a keyring request; the next is told
    // it's taken.
    owner_client.claim_keyring(general, id).await.unwrap();
    owner_client.claim_keyring(general, id).await.unwrap();
    let err = carol_client.claim_keyring(general, id).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::AlreadyDone);
    let err = carol_client
        .claim_keyring(general, id + 1)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);
    // A claim left unanswered for 5 minutes may be taken over.
    sqlx::query("UPDATE keyring_answers SET claimed_at = now() - interval '6 minutes'")
        .execute(&server.pool)
        .await
        .unwrap();
    carol_client.claim_keyring(general, id).await.unwrap();
    let err = owner_client.claim_keyring(general, id).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::AlreadyDone);

    // A timed-out member reads on but can't move the group.
    let by_carol = pb::SubmitCommit {
        epoch: 1,
        commit: spare.clone(),
        ..first.clone()
    };
    let err = carol_client.commit(by_carol).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let history = carol_client.history(general).await.unwrap();
    assert_eq!(
        history.iter().map(|m| m.control).collect::<Vec<_>>(),
        [true, false]
    );
    // She may not send text, but she may still ask for keys: a control
    // message is accepted from any reader and reaches the others marked.
    let err = carol_client
        .send(general, 1, sealed.clone())
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let asked = carol_client
        .send_as(general, 1, sealed.clone(), true)
        .await
        .unwrap();
    let heard = alice_client
        .event_where(|e| match e {
            pb::event::Event::Message(m) if m.id == asked => Some(m),
            _ => None,
        })
        .await;
    assert!(heard.control);
    // An outsider may not, control or not.
    let err = outsider_client
        .send_as(general, 1, sealed.clone(), true)
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);

    // The owner kicks Alice: the channel's readers hear the group is
    // behind, and no message is accepted until a commit follows the kick.
    let kick = owner_client
        .submit_change(
            &owner.identity,
            Change::Kick(pb::Kick {
                member: alice.id().to_vec(),
            }),
        )
        .await;
    // The kick is the first entry after the group's head: the boundary.
    assert_eq!(kick, head.sequence + 1);
    // (Carol also heard of each join before it; the kick's comes last.)
    let behind = carol_client
        .event_where(|e| match e {
            pb::event::Event::GroupBehind(b) if b.head_sequence == kick => Some(b),
            _ => None,
        })
        .await;
    assert_eq!(behind.channel, general);
    let later = owner_device
        .seal(&owner_group, text("still there?"), None, now())
        .unwrap();
    let err = owner_client.send(general, 1, later).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::GroupBehind);
    let err = alice_client.history(general).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let err = alice_client
        .send(general, 1, sealed.clone())
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);

    // A commit made under a head older than the group's is refused (the
    // server reads only its epoch and head, never the commit itself).
    let old = pb::SubmitCommit {
        epoch: 1,
        commit: spare.clone(),
        head_sequence: head.sequence - 1,
        ..first.clone()
    };
    let err = owner_client.commit(old).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleHead);
    let entries = owner_client.entries().await.unwrap();

    // The owner removes Alice's device at the kick's head; sending works.
    let after_kick = readers_at(&entries, general, kick);
    assert!(!after_kick.devices.contains_key(&alice.device.public()));
    commit_to(
        &mut owner_client,
        &owner_device,
        &mut owner_group,
        general,
        &after_kick,
        &std::collections::BTreeMap::new(),
    )
    .await;
    let after = owner_device
        .seal(&owner_group, text("bye"), None, now())
        .unwrap();
    owner_client.send(general, 2, after).await.unwrap();
    let commits = owner_client.commits(general, 0).await.unwrap();
    assert_eq!(
        (commits.epoch, commits.head_sequence, commits.newest_change),
        (2, kick, kick)
    );
    // Without a limit, a page holds everything up to 100: both commits and
    // all four messages (two texts, two keyring messages).
    assert_eq!(commits.commits.len(), 2);
    assert_eq!(owner_client.history(general).await.unwrap().len(), 4);

    // Alice heard of her own kick. Back by invite, she receives nothing the
    // channel ordered while she was away: every event goes to those who
    // could receive it when it was ordered.
    let kick_entry = entries[usize::try_from(kick).unwrap()].clone();
    alice_client
        .event_where(|e| match e {
            pb::event::Event::EntryAppended(s) if s == kick_entry => Some(()),
            _ => None,
        })
        .await;
    let rejoin = alice_client
        .entry(&alice.identity, join(&alice, b"welcome"))
        .await;
    alice_client.submit(rejoin.clone()).await.unwrap();
    loop {
        match alice_client.event().await {
            pb::event::Event::EntryAppended(s) if s == rejoin => break,
            pb::event::Event::Message(_) | pb::event::Event::Commit(_) => {
                panic!("a removed member received the channel's traffic")
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn a_device_the_log_does_not_list_yet_can_neither_send_nor_read() {
    let (server, owner, mut owner_client) = founded().await;
    let general = owner_client
        .submit_change(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "general".into(),
                ..Default::default()
            }),
        )
        .await;
    let owner_device = device(&owner);
    let entries = owner_client.entries().await.unwrap();
    let readers = readers_at(&entries, general, general);
    // Started under the founding entry, so the first commit moves it on.
    let founding = readers_at(&entries, general, 0).head;
    let mut group = owner_device.create_group(general, 0, founding).unwrap();
    let commit = owner_device
        .reconcile(&mut group, &readers, &|_| None, false)
        .unwrap()
        .unwrap();
    owner_client
        .commit(pb::SubmitCommit {
            channel: general,
            epoch: 0,
            commit: commit.commit,
            welcome: vec![],
            head_sequence: general,
            call: false,
        })
        .await
        .unwrap();

    // The owner signs in on a new laptop, with a newer document listing it,
    // before the log's copy of the document lists it.
    let laptop = Person {
        identity: SigningKey::from_seed(&owner.identity.to_seed()),
        device: SigningKey::generate(),
        recovery: RecoveryKey::generate(),
    };
    let document = sign_document(
        &owner.identity,
        &DocumentContent {
            recovery: owner.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: [&owner.device, &laptop.device]
                .into_iter()
                .map(|d| issue_device_certificate(&owner.identity, d.public(), "Laptop", 1))
                .collect(),
            revoked: vec![],
            version: 2,
        },
    );
    let (mut laptop_client, ready) = Client::login_with(&server, &laptop, document).await;
    assert!(ready.unwrap().member);
    let err = laptop_client.send(general, 1, vec![1]).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let err = laptop_client.history(general).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    // The owner's listed device may send at the group's epoch.
    let sealed = owner_device.seal(&group_after(group, &owner_device), text("hi"), None, now());
    owner_client
        .send(general, 1, sealed.unwrap())
        .await
        .unwrap();
}

#[tokio::test]
async fn the_hourly_sweep_drops_deleted_channels_and_departed_devices_packages() {
    let (server, owner, mut owner_client) = founded().await;
    let mut channels = Vec::new();
    for name in ["general", "random"] {
        let channel = owner_client
            .submit_change(
                &owner.identity,
                Change::CreateChannel(pb::CreateChannel {
                    name: name.into(),
                    ..Default::default()
                }),
            )
            .await;
        channels.push(channel);
    }
    owner_client
        .submit_change(&owner.identity, invite(b"welcome"))
        .await;
    let carol = Person::new();
    let (mut carol_client, _) = Client::login(&server, &carol).await;
    let entry = carol_client
        .entry(&carol.identity, join(&carol, b"welcome"))
        .await;
    carol_client.submit(entry).await.unwrap();
    carol_client
        .publish_with_last_resort(vec![vec![1]], vec![4])
        .await
        .unwrap();
    owner_client.publish_packages(vec![vec![2]]).await.unwrap();

    // Each channel gets a group and a message (the server reads neither).
    let owner_device = device(&owner);
    let entries = owner_client.entries().await.unwrap();
    let head = owner_client.head().await.sequence;
    for &channel in &channels {
        let founding = readers_at(&entries, channel, 0).head;
        let mut group = owner_device.create_group(channel, 0, founding).unwrap();
        let readers = readers_at(&entries, channel, head);
        let commit = owner_device
            .reconcile(&mut group, &readers, &|_| None, false)
            .unwrap()
            .unwrap()
            .commit;
        let commit = pb::SubmitCommit {
            channel,
            epoch: 0,
            commit,
            welcome: vec![],
            head_sequence: head,
            call: false,
        };
        owner_client.commit(commit).await.unwrap();
        owner_client.send(channel, 1, vec![3]).await.unwrap();
    }
    let entry = carol_client
        .entry(&carol.identity, Change::Leave(pb::Leave {}))
        .await;
    carol_client.submit(entry).await.unwrap();
    owner_client
        .submit_change(
            &owner.identity,
            Change::DeleteChannel(pb::DeleteChannel {
                channel: channels[1],
            }),
        )
        .await;

    // A channel being created while the sweep runs: its group lands under
    // an id above the head the sweep read, and must survive.
    let next = owner_client.head().await.sequence + 1;
    sqlx::query("INSERT INTO groups (channel, epoch, head_sequence) VALUES ($1, 1, $1)")
        .bind(i64::try_from(next).unwrap())
        .execute(&server.pool)
        .await
        .unwrap();

    server
        .app
        .delivery
        .expire(&server.app.community)
        .await
        .unwrap();
    let count = |sql: &'static str, key: Vec<u8>| {
        let pool = server.pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(key)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let per_channel = |table: &str, c: u64| {
        let pool = server.pool.clone();
        let sql = format!("SELECT count(*) FROM {table} WHERE channel = $1");
        async move {
            sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql))
                .bind(i64::try_from(c).unwrap())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!(per_channel("groups", next).await, 1, "a new channel kept");
    for table in ["messages", "groups", "group_commits"] {
        assert_eq!(per_channel(table, channels[0]).await, 1, "{table} kept");
        assert_eq!(per_channel(table, channels[1]).await, 0, "{table} dropped");
    }
    let packages = "SELECT count(*) FROM key_packages WHERE device_key = $1";
    assert_eq!(count(packages, carol.device.public().to_vec()).await, 0);
    assert_eq!(count(packages, owner.device.public().to_vec()).await, 1);
}

/// A channel whose group the owner started, at epoch 1; returns the
/// channel, the owner's device and group, and the head it was made under.
async fn channel_with_group(owner: &Person, client: &mut Client) -> (u64, Device, Group, u64) {
    let channel = client
        .submit_change(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "general".into(),
                ..Default::default()
            }),
        )
        .await;
    let me = device(owner);
    let entries = client.entries().await.unwrap();
    let founding = readers_at(&entries, channel, 0).head;
    let mut group = me.create_group(channel, 0, founding).unwrap();
    let readers = readers_at(&entries, channel, channel);
    commit_to(
        client,
        &me,
        &mut group,
        channel,
        &readers,
        &Default::default(),
    )
    .await;
    (channel, me, group, channel)
}

/// Sends a request without waiting for its reply.
async fn send_only(client: &mut Client, request: Request) {
    let frame = pb::ClientFrame {
        request_id: 9_999,
        space: 0,
        request: Some(request),
    };
    client
        .socket
        .send(WsMessage::Binary(frame.encode_to_vec().into()))
        .await
        .unwrap();
}

#[tokio::test]
async fn connections_that_stop_reading_large_replies_hold_no_one_else_up() {
    let (server, owner, mut owner_client) = founded_with(|c| {
        c.large_reply_timeout = std::time::Duration::from_secs(2);
        c.slowest_link_bytes_per_second = u64::MAX;
    })
    .await;
    let (channel, me, mut group, head) = channel_with_group(&owner, &mut owner_client).await;
    // A commit whose welcome is large (the server never reads it).
    let commit = spare_commit(
        &me,
        &mut group,
        &readers_at(&owner_client.entries().await.unwrap(), channel, head),
    );
    owner_client
        .commit(pb::SubmitCommit {
            channel,
            epoch: 1,
            commit,
            welcome: vec![0; 14 * 1024 * 1024],
            head_sequence: head,
            call: false,
        })
        .await
        .unwrap();
    owner_client
        .submit_change(&owner.identity, invite(b"welcome"))
        .await;
    let carol = Person::new();
    let (mut carol_client, _) = Client::login(&server, &carol).await;
    let entry = carol_client
        .entry(&carol.identity, join(&carol, b"welcome"))
        .await;
    carol_client.submit(entry).await.unwrap();

    // The owner opens connections that ask for the welcome and never read.
    let welcome = || {
        Request::GetWelcome(pb::GetWelcome {
            channel,
            epoch: 1,
            call: false,
        })
    };
    let mut stalled = Vec::new();
    for _ in 0..16 {
        let (mut c, _) = Client::login(&server, &owner).await;
        send_only(&mut c, welcome()).await;
        stalled.push(c);
    }
    // Only the owner's share is held; the rest are told to wait.
    let (mut another, _) = Client::login(&server, &owner).await;
    let err = another.request(welcome()).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::RateLimited);
    // Another member is answered at once.
    let commits = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        carol_client.commits(channel, 0),
    )
    .await
    .expect("answered while the owner's connections stall")
    .unwrap();
    assert_eq!(commits.epoch, 2);
    // Connections that never take their reply are closed, and give back
    // their share.
    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
    assert_eq!(server.app.large_replies.available_permits(), 16);
    assert!(server.app.large_by_member.lock().unwrap().is_empty());
    drop(stalled);
}

#[tokio::test]
async fn someone_who_is_no_member_is_refused_without_waiting_for_a_large_reply_slot() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut owner_client).await;
    // Every slot is taken.
    let _all = server
        .app
        .large_replies
        .clone()
        .acquire_many_owned(16)
        .await
        .unwrap();
    let stranger = Person::new();
    let (mut stranger_client, _) = Client::login(&server, &stranger).await;
    let asked = stranger_client.request(Request::GetWelcome(pb::GetWelcome {
        channel,
        epoch: 0,
        call: false,
    }));
    let err = tokio::time::timeout(std::time::Duration::from_secs(5), asked)
        .await
        .expect("refused at once, not queued for a slot")
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
}

#[tokio::test]
async fn a_page_of_commits_stops_past_4_mib() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, ..) = channel_with_group(&owner, &mut owner_client).await;
    // Stored commits of 3 MiB each, as a member could store them.
    for epoch in 1..4i64 {
        sqlx::query(
            "INSERT INTO group_commits (channel, epoch, commit, head_sequence) VALUES ($1, $2, $3, $1)",
        )
        .bind(i64::try_from(channel).unwrap())
        .bind(epoch)
        .bind(vec![epoch as u8; 3 * 1024 * 1024])
        .execute(&server.pool)
        .await
        .unwrap();
    }
    let epochs = |c: &pb::Commits| c.commits.iter().map(|c| c.epoch).collect::<Vec<_>>();
    // The small first commit and one of 3 MiB fit; a second would pass 4 MiB.
    let page = owner_client.commits(channel, 0).await.unwrap();
    assert_eq!(epochs(&page), vec![0, 1]);
    let page = owner_client.commits(channel, 2).await.unwrap();
    assert_eq!(epochs(&page), vec![2]);
    assert_eq!(page.commits[0].commit, vec![2; 3 * 1024 * 1024]);
}

#[tokio::test]
async fn a_member_stores_at_most_its_budget_of_commits_and_messages() {
    let (_server, owner, mut owner_client) = founded().await;
    let (channel, me, mut group, head) = channel_with_group(&owner, &mut owner_client).await;
    let readers = readers_at(&owner_client.entries().await.unwrap(), channel, head);
    let budget = comvoip_server::delivery::STORE_BUDGET_BYTES as usize;
    let mut used = 0;
    let mut last = None;
    // Commits up to about 200 KiB short of the 64 MiB budget.
    for n in 0..5u64 {
        let mut moved = readers.clone();
        moved.head.sequence += n + 1;
        let commit = me
            .reconcile(&mut group, &moved, &|_| None, false)
            .unwrap()
            .unwrap();
        let room = budget - used - 200 * 1024 - commit.commit.len();
        let welcome = vec![0; room.min(15 * 1024 * 1024 - commit.commit.len())];
        used += commit.commit.len() + welcome.len();
        let submit = pb::SubmitCommit {
            channel,
            epoch: group.epoch(),
            commit: commit.commit,
            welcome,
            head_sequence: head,
            call: false,
        };
        owner_client.commit(submit.clone()).await.unwrap();
        group.merge_own_commit(&me).unwrap();
        last = Some(submit);
    }
    // A commit that loses the race for its epoch is not charged.
    let err = owner_client.commit(last.unwrap()).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleEpoch);
    // Messages draw on the same budget: a few fit, then they wait.
    let mut accepted = 0;
    let refused = loop {
        let sealed = vec![0xAB; 66 * 1024];
        match owner_client.send(channel, group.epoch(), sealed).await {
            Ok(_) => accepted += 1,
            Err(e) => break code(&e),
        }
        assert!(accepted < 10, "messages are charged to the budget");
    };
    assert_eq!(refused, ErrorCode::RateLimited);
    assert!(accepted >= 2, "the stale commit cost nothing: {accepted}");
}

fn group_after(mut group: Group, me: &Device) -> Group {
    group.merge_own_commit(me).unwrap();
    group
}

#[tokio::test]
async fn oversized_or_empty_deliveries_are_refused_before_anything_is_stored() {
    let (_server, owner, mut owner_client) = founded().await;
    let general = owner_client
        .submit_change(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "general".into(),
                ..Default::default()
            }),
        )
        .await;
    let max = comvoip_server::delivery::MAX_ENVELOPE_BYTES;
    let err = owner_client
        .send(general, 0, vec![0; max + 1])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooLarge);
    let err = owner_client.send(general, 0, vec![]).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let package_max = comvoip_server::delivery::MAX_KEY_PACKAGE_BYTES;
    let err = owner_client
        .publish_packages(vec![vec![0; package_max + 1]])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let err = owner_client
        .publish_packages(vec![vec![1]; 101])
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooLarge);

    // Publishing past 100 keeps the newest 100: the oldest goes first.
    for batch in 0..3u8 {
        let packages = (0..50u8).map(|n| vec![batch, n]).collect();
        owner_client.publish_packages(packages).await.unwrap();
    }
    let first = owner_client
        .claim_package(&owner.device.public())
        .await
        .unwrap();
    assert_eq!(first, vec![1, 0]);
}

#[tokio::test]
async fn key_packages_sent_with_a_join_are_claimable_once_it_lands_and_only_then() {
    let (server, owner, mut owner_client) = founded().await;
    owner_client
        .submit_change(&owner.identity, invite(b"welcome"))
        .await;
    let alice = Person::new();
    let alice_device = device(&alice);
    let package = alice_device.key_package().unwrap();
    let packages = Some(pb::PublishKeyPackages {
        packages: vec![package.clone()],
        last_resort: vec![],
        call: false,
    });
    let (mut alice_client, _) = Client::login(&server, &alice).await;

    // A refused join stores nothing.
    let wrong = alice_client
        .entry(&alice.identity, join(&alice, b"guess"))
        .await;
    alice_client
        .request(Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(wrong),
            key_packages: packages.clone(),
            ..Default::default()
        }))
        .await
        .unwrap_err();
    let err = owner_client
        .claim_package(&alice.device.public())
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);

    // An accepted one stores them with the entry: a member told of the
    // join can claim one at once.
    let entry = alice_client
        .entry(&alice.identity, join(&alice, b"welcome"))
        .await;
    alice_client
        .request(Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(entry),
            key_packages: packages.clone(),
            ..Default::default()
        }))
        .await
        .unwrap();
    owner_client
        .event_where(|e| match e {
            pb::event::Event::EntryAppended(_) => Some(()),
            _ => None,
        })
        .await;
    let claimed = owner_client
        .claim_package(&alice.device.public())
        .await
        .unwrap();
    assert_eq!(claimed, package);

    // Oversized packages are refused before the entry is looked at.
    let next = alice_client
        .entry(
            &alice.identity,
            Change::SetNickname(pb::SetNickname {
                member: alice.id().to_vec(),
                nickname: "Al".into(),
            }),
        )
        .await;
    let err = alice_client
        .request(Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(next),
            key_packages: Some(pb::PublishKeyPackages {
                packages: vec![vec![1; 16 * 1024 + 1]],
                last_resort: vec![],
                call: false,
            }),
            ..Default::default()
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);

    // An entry that leaves its author no member stores none.
    let stored = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM key_packages WHERE device_key = $1")
            .bind(alice.device.public().as_bytes().as_slice())
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    let before = stored().await;
    let leave = alice_client
        .entry(&alice.identity, Change::Leave(pb::Leave {}))
        .await;
    alice_client
        .request(Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(leave),
            key_packages: Some(pb::PublishKeyPackages {
                packages: vec![vec![9; 64]],
                last_resort: vec![],
                call: false,
            }),
            ..Default::default()
        }))
        .await
        .unwrap();
    assert_eq!(stored().await, before);
}

#[tokio::test]
async fn only_a_devices_first_key_packages_are_announced_to_its_channels_readers() {
    let (server, owner, mut owner_client) = founded().await;
    let general = owner_client
        .submit_change(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "general".into(),
                ..Default::default()
            }),
        )
        .await;
    owner_client
        .submit_change(&owner.identity, invite(b"welcome"))
        .await;
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    owner_client.head().await;
    owner_client.events.clear();
    let entry = alice_client
        .entry(&alice.identity, join(&alice, b"welcome"))
        .await;
    alice_client.submit(entry).await.unwrap();
    let joined = owner_client
        .event_where(|e| match e {
            pb::event::Event::GroupBehind(b) => Some(b),
            _ => None,
        })
        .await;
    assert_eq!(joined.channel, general);

    let alice_device = device(&alice);
    let package = alice_device.key_package().unwrap();
    let last_resort = alice_device.last_resort_key_package().unwrap();

    // Packages without a last-resort one, published, claimed away and
    // published again, are never news: claims can empty that set at will.
    owner_client.head().await;
    owner_client.events.clear();
    for _ in 0..2 {
        alice_client
            .publish_packages(vec![package.clone()])
            .await
            .unwrap();
        alice_client
            .claim_package(&alice.device.public())
            .await
            .unwrap();
    }
    no_group_behind(&mut owner_client).await;

    // Her first last-resort package is: readers may add her device now.
    alice_client
        .publish_with_last_resort(vec![package.clone()], last_resort.clone())
        .await
        .unwrap();
    let announced = owner_client
        .event_where(|e| match e {
            pb::event::Event::GroupBehind(b) => Some(b),
            _ => None,
        })
        .await;
    assert_eq!(announced.channel, general);

    // Later ones are no news, even once the others are claimed away.
    owner_client.events.clear();
    alice_client
        .publish_with_last_resort(vec![package.clone()], last_resort)
        .await
        .unwrap();
    while alice_client
        .claim_package(&alice.device.public())
        .await
        .unwrap()
        == package
    {}
    alice_client
        .publish_packages(vec![package.clone()])
        .await
        .unwrap();
    no_group_behind(&mut owner_client).await;
}

#[tokio::test]
async fn a_second_device_repeating_its_own_identity_update_still_publishes_its_key_packages() {
    let (server, owner, mut owner_client) = founded().await;
    let general = owner_client
        .submit_change(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "general".into(),
                ..Default::default()
            }),
        )
        .await;
    // A new laptop of the owner's, listed by a newer document.
    let laptop = Person {
        identity: SigningKey::from_seed(&owner.identity.to_seed()),
        device: SigningKey::generate(),
        recovery: RecoveryKey::generate(),
    };
    let document = sign_document(
        &owner.identity,
        &DocumentContent {
            recovery: owner.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: [&owner.device, &laptop.device]
                .into_iter()
                .map(|d| issue_device_certificate(&owner.identity, d.public(), "Laptop", 1))
                .collect(),
            revoked: vec![],
            version: 2,
        },
    );
    let (mut laptop_client, ready) = Client::login_with(&server, &laptop, document.clone()).await;
    assert!(ready.unwrap().member);

    // Both devices sign the same update on the same head in the same
    // second: the same entry. The old device's lands first, with no
    // packages of the laptop's.
    let update = owner_client
        .entry(
            &owner.identity,
            Change::UpdateIdentity(pb::UpdateIdentity {
                document: Some(document),
            }),
        )
        .await;
    owner_client.submit(update.clone()).await.unwrap();
    owner_client
        .event_where(|e| match e {
            pb::event::Event::EntryAppended(_) => Some(()),
            _ => None,
        })
        .await;
    owner_client.head().await;
    owner_client.events.clear();
    let err = owner_client
        .claim_package(&laptop.device.public())
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);

    // The laptop's repeat is accepted again, its packages stored, and the
    // channel's readers told they may add it now.
    let laptop_device = device(&laptop);
    let package = laptop_device.key_package().unwrap();
    let last_resort = laptop_device.last_resort_key_package().unwrap();
    let accepted = laptop_client
        .request(Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(update.clone()),
            key_packages: Some(pb::PublishKeyPackages {
                packages: vec![package.clone()],
                last_resort: last_resort.clone(),
                call: false,
            }),
            ..Default::default()
        }))
        .await
        .unwrap();
    assert!(matches!(accepted, Reply::EntryAccepted(_)), "{accepted:?}");
    let announced = owner_client
        .event_where(|e| match e {
            pb::event::Event::GroupBehind(b) => Some(b),
            _ => None,
        })
        .await;
    assert_eq!(announced.channel, general);
    let claimed = owner_client
        .claim_package(&laptop.device.public())
        .await
        .unwrap();
    assert_eq!(claimed, package);

    // A further repeat stores its packages but is no news.
    owner_client.events.clear();
    laptop_client
        .request(Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(update),
            key_packages: Some(pb::PublishKeyPackages {
                packages: vec![package.clone()],
                last_resort,
                call: false,
            }),
            ..Default::default()
        }))
        .await
        .unwrap();
    no_group_behind(&mut owner_client).await;
    let claimed = owner_client
        .claim_package(&laptop.device.public())
        .await
        .unwrap();
    assert_eq!(claimed, package);
}

#[tokio::test]
async fn a_text_sent_again_with_its_send_id_is_stored_once() {
    let (_server, owner, mut client) = founded().await;
    let (channel, _me, group, _) = channel_with_group(&owner, &mut client).await;
    let epoch = group.epoch();
    let texts = |history: &[pb::StoredMessage]| {
        let mut texts: Vec<Vec<u8>> = history
            .iter()
            .filter(|m| !m.control)
            .map(|m| m.envelope.clone())
            .collect();
        texts.sort();
        texts
    };

    let first = client
        .send_with_id(channel, epoch, vec![1; 32], vec![7; 16])
        .await
        .unwrap();
    // Sent again, its answer lost, sealed anew: the first one's acceptance,
    // and nothing more stored.
    let again = client
        .send_with_id(channel, epoch, vec![2; 32], vec![7; 16])
        .await
        .unwrap();
    assert_eq!(again, first);
    assert_eq!(
        texts(&client.history(channel).await.unwrap()),
        [vec![1; 32]]
    );

    // Another id is another message, as is each one sent without an id.
    let other = client
        .send_with_id(channel, epoch, vec![3; 32], vec![8; 16])
        .await
        .unwrap();
    assert_ne!(other.id, first.id);
    for _ in 0..2 {
        client
            .send_with_id(channel, epoch, vec![4; 32], vec![])
            .await
            .unwrap();
    }
    assert_eq!(
        texts(&client.history(channel).await.unwrap()),
        [vec![1; 32], vec![3; 32], vec![4; 32], vec![4; 32]]
    );

    // An id of any other length is refused, and stores nothing.
    for bad in [vec![7; 15], vec![7; 17]] {
        let err = client
            .send_with_id(channel, epoch, vec![5; 32], bad)
            .await
            .unwrap_err();
        assert_eq!(code(&err), ErrorCode::Malformed);
    }
    assert_eq!(texts(&client.history(channel).await.unwrap()).len(), 4);
}

/// Asserts that `client` holds and receives no GroupBehind (waiting 0.5 s
/// after a round trip).
async fn no_group_behind(client: &mut Client) {
    client.head().await;
    let next = tokio::time::timeout(std::time::Duration::from_millis(500), client.frame()).await;
    assert!(next.is_err(), "unexpected {next:?}");
    assert!(
        !client
            .events
            .iter()
            .any(|e| matches!(e.event, Some(pb::event::Event::GroupBehind(_))))
    );
}

#[tokio::test]
async fn a_group_is_replaced_only_by_a_new_group_starting_at_the_channels_epoch() {
    let (_server, owner, mut client) = founded().await;
    let (channel, me, mut old, _) = channel_with_group(&owner, &mut client).await;
    let entries = client.entries().await.unwrap();
    let readers = readers_at(&entries, channel, channel);
    let at = old.epoch();
    assert_eq!(at, 1);
    let first_commit = |start: u64| {
        let mut group = me.create_group(channel, start, readers.head).unwrap();
        let commit = me
            .reconcile(&mut group, &readers, &|_| None, true)
            .unwrap()
            .unwrap();
        (group, commit.commit)
    };
    let submit = |epoch: u64, commit: Vec<u8>| pb::SubmitCommit {
        channel,
        epoch,
        commit,
        welcome: vec![],
        head_sequence: readers.head.sequence,
        call: false,
    };

    // A new group must start at the epoch it is ordered at, and that must
    // be the channel's.
    let (_, ahead) = first_commit(at + 1);
    let err = client.commit(submit(at, ahead.clone())).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let err = client.commit(submit(at + 1, ahead)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleEpoch);

    let (mut replacing, commit) = first_commit(at);
    assert_eq!(client.commit(submit(at, commit)).await.unwrap(), at + 1);
    replacing.merge_own_commit(&me).unwrap();
    assert_eq!(replacing.epoch(), at + 1);

    // A device still in the replaced group, at the channel's epoch, is
    // told the channel moved on.
    let _ = me.reconcile(&mut old, &readers, &|_| None, true).unwrap();
    old.merge_own_commit(&me).unwrap();
    assert_eq!(old.epoch(), at + 1);
    let stale = spare_commit(&me, &mut old, &readers);
    let err = client.commit(submit(at + 1, stale)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleEpoch);

    // The new group goes on, and messages are taken at its epochs.
    let next = me
        .reconcile(&mut replacing, &readers, &|_| None, true)
        .unwrap()
        .unwrap();
    assert_eq!(
        client.commit(submit(at + 1, next.commit)).await.unwrap(),
        at + 2
    );
    replacing.merge_own_commit(&me).unwrap();
    let sealed = me.seal(&replacing, text("after"), None, 1).unwrap();
    client.send(channel, at + 2, sealed).await.unwrap();
}

#[tokio::test]
async fn a_message_waits_for_a_commit_another_process_is_storing_and_then_is_stale() {
    let (server, owner, mut owner_client) = founded().await;
    let (channel, _me, group, _head) = channel_with_group(&owner, &mut owner_client).await;
    let epoch = group.epoch();
    // Another process storing a commit holds the group's row until it
    // has moved the epoch on.
    let mut commit = server.pool.begin().await.unwrap();
    sqlx::query("SELECT epoch FROM groups WHERE channel = $1 FOR UPDATE")
        .bind(channel as i64)
        .execute(&mut *commit)
        .await
        .unwrap();
    let other_process = async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        sqlx::query("UPDATE groups SET epoch = epoch + 1 WHERE channel = $1")
            .bind(channel as i64)
            .execute(&mut *commit)
            .await
            .unwrap();
        commit.commit().await.unwrap();
    };
    let (sent, ()) = tokio::join!(
        owner_client.send(channel, epoch, vec![0xAB; 64]),
        other_process
    );
    assert_eq!(code(&sent.unwrap_err()), ErrorCode::StaleEpoch);
}
